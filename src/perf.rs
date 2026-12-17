// Pruebas de rendimiento (carga): genera tráfico a un ritmo de TPS fijo durante un tiempo,
// mide cada respuesta y calcula las métricas, los criterios de aceptación y un análisis.
//
// Modelo de carga abierto: los requests salen al ritmo pedido aunque el servicio vaya lento
// (así se mide de verdad cuánto aguanta). Si todas las conexiones están ocupadas, el request
// no se puede enviar y se cuenta como «no enviado»: es señal de saturación.

use crate::http;
use crate::model::{Auth, Request};
use crate::prepare::{self, Vars};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_TPS: f64 = 5000.0;
pub const MAX_DURATION_S: u32 = 3600;
pub const MAX_CONCURRENCY: usize = 500;

#[derive(Debug, Clone, PartialEq)]
pub struct PerfConfig {
    /// Duración total de la prueba (incluye la rampa).
    pub duration_s: u32,
    /// Transacciones por segundo que se quieren sostener.
    pub target_tps: f64,
    /// Segundos para subir de 0 a las TPS objetivo (calentamiento).
    pub ramp_up_s: u32,
    /// Conexiones simultáneas como máximo (usuarios virtuales).
    pub max_concurrency: usize,
    /// Tiempo máximo de espera de cada request.
    pub timeout_s: u32,
    // Criterios de aceptación (SLA). 0 = no se evalúa.
    pub max_p95_ms: f64,
    pub max_p99_ms: f64,
    pub max_error_pct: f64,
    /// Porcentaje de las TPS objetivo que se deben lograr en la fase estable.
    pub min_tps_pct: f64,
    /// Códigos de estado que cuentan como éxito, p. ej. «200,201». Vacío = cualquier 2xx o 3xx.
    pub ok_statuses: String,
}

impl Default for PerfConfig {
    fn default() -> Self {
        Self {
            duration_s: 60,
            target_tps: 10.0,
            ramp_up_s: 10,
            max_concurrency: 50,
            timeout_s: 30,
            max_p95_ms: 1000.0,
            max_p99_ms: 0.0,
            max_error_pct: 1.0,
            min_tps_pct: 95.0,
            ok_statuses: String::new(),
        }
    }
}

impl PerfConfig {
    /// Ajusta los valores a rangos razonables.
    pub fn sanitized(&self) -> Self {
        let mut c = self.clone();
        c.duration_s = c.duration_s.clamp(1, MAX_DURATION_S);
        c.target_tps = c.target_tps.clamp(0.1, MAX_TPS);
        c.ramp_up_s = c.ramp_up_s.min(c.duration_s);
        c.max_concurrency = c.max_concurrency.clamp(1, MAX_CONCURRENCY);
        c.timeout_s = c.timeout_s.clamp(1, 300);
        c
    }

    /// TPS objetivo en el segundo `t` (con la rampa).
    pub fn rate_at(&self, t: f64) -> f64 {
        if self.ramp_up_s == 0 || t >= self.ramp_up_s as f64 {
            self.target_tps
        } else {
            self.target_tps * (t / self.ramp_up_s as f64)
        }
    }

    /// Requests que deberían haberse enviado hasta el segundo `t` (integral del ritmo).
    pub fn expected_until(&self, t: f64) -> f64 {
        let r = self.target_tps;
        let ramp = self.ramp_up_s as f64;
        if ramp == 0.0 {
            r * t
        } else if t < ramp {
            r * t * t / (2.0 * ramp)
        } else {
            r * ramp / 2.0 + r * (t - ramp)
        }
    }

    pub fn status_ok(&self, status: u16) -> bool {
        let list: Vec<u16> = self
            .ok_statuses
            .split([',', ' ', ';'])
            .filter_map(|s| s.trim().parse().ok())
            .collect();
        if list.is_empty() {
            (200..400).contains(&status)
        } else {
            list.contains(&status)
        }
    }
}

/// Un request medido.
#[derive(Debug, Clone)]
pub struct Sample {
    /// Momento de envío (ms desde el inicio de la prueba).
    pub start_ms: f64,
    pub latency_ms: f64,
    /// Tiempo que esperó en cola por una conexión libre (ms).
    pub queue_ms: f64,
    pub status: Option<u16>,
    pub bytes: u64,
    pub error: Option<String>,
}

pub enum PerfMsg {
    Sample(Sample),
    /// Requests que no se pudieron enviar porque todas las conexiones estaban ocupadas.
    Skipped {
        at_ms: f64,
        count: u64,
    },
    Finished {
        cancelled: bool,
        elapsed_s: f64,
    },
}

pub struct PerfHandle {
    pub rx: Receiver<PerfMsg>,
    cancel: Arc<AtomicBool>,
}

impl PerfHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Lanza la prueba en segundo plano.
pub fn start(
    cfg: PerfConfig,
    req: Request,
    auth: Auth,
    vars: Vars,
    secrets: crate::vault::Resolver,
    repaint: impl Fn() + Send + Sync + 'static,
) -> PerfHandle {
    let cfg = cfg.sanitized();
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let repaint = Arc::new(repaint);

    std::thread::spawn(move || {
        let agent = http::agent(
            Duration::from_secs(cfg.timeout_s as u64),
            cfg.max_concurrency,
        );
        let (job_tx, job_rx) = mpsc::sync_channel::<Instant>(cfg.max_concurrency);
        let job_rx = Arc::new(Mutex::new(job_rx));
        let begin = Instant::now();
        let req = Arc::new(req);
        let auth = Arc::new(auth);
        let vars = Arc::new(vars);

        let workers: Vec<_> = (0..cfg.max_concurrency)
            .map(|_| {
                let job_rx = job_rx.clone();
                let tx = tx.clone();
                let agent = agent.clone();
                let (req, auth, vars, secrets) =
                    (req.clone(), auth.clone(), vars.clone(), secrets.clone());
                std::thread::spawn(move || {
                    loop {
                        let scheduled = match job_rx.lock().map(|rx| rx.recv()) {
                            Ok(Ok(t)) => t,
                            _ => break,
                        };
                        // Se prepara en cada envío para que {{$guid}}, {{$timestamp}}… cambien.
                        let mut prepared = prepare::prepare(&req, &auth, &vars);
                        secrets.apply(&mut prepared);
                        let started = Instant::now();
                        let result = http::send_with(&agent, &prepared);
                        let latency_ms = started.elapsed().as_secs_f64() * 1000.0;
                        let sample = Sample {
                            start_ms: started.duration_since(begin).as_secs_f64() * 1000.0,
                            latency_ms,
                            queue_ms: started.duration_since(scheduled).as_secs_f64() * 1000.0,
                            status: result.as_ref().ok().map(|r| r.status),
                            bytes: result.as_ref().map(|r| r.size as u64).unwrap_or(0),
                            error: result.err().map(|e| secrets.mask(&e)),
                        };
                        if tx.send(PerfMsg::Sample(sample)).is_err() {
                            break;
                        }
                    }
                })
            })
            .collect();

        // Despachador: cada pocos ms envía los requests que «tocan» según el ritmo.
        let mut issued: u64 = 0;
        let mut last_repaint = Instant::now();
        let total_s = cfg.duration_s as f64;
        let mut cancelled = false;
        loop {
            if stop.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let t = begin.elapsed().as_secs_f64();
            if t >= total_s {
                break;
            }
            let due = cfg.expected_until(t).floor() as u64;
            let mut skipped = 0;
            while issued < due {
                issued += 1;
                match job_tx.try_send(Instant::now()) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => skipped += 1,
                    Err(TrySendError::Disconnected(_)) => break,
                }
            }
            if skipped > 0 {
                let _ = tx.send(PerfMsg::Skipped {
                    at_ms: t * 1000.0,
                    count: skipped,
                });
            }
            if last_repaint.elapsed() >= Duration::from_millis(200) {
                repaint();
                last_repaint = Instant::now();
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(job_tx);
        if cancelled {
            // Vacía la cola: lo que no salió no cuenta.
            if let Ok(rx) = job_rx.lock() {
                while rx.try_recv().is_ok() {}
            }
        }
        for w in workers {
            let _ = w.join();
        }
        let _ = tx.send(PerfMsg::Finished {
            cancelled,
            elapsed_s: begin.elapsed().as_secs_f64().min(total_s),
        });
        repaint();
    });

    PerfHandle { rx, cancel }
}

// ---------------------------------------------------------------------------
// Métricas e informe
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Percentiles {
    pub count: usize,
    pub min: f64,
    pub avg: f64,
    pub p50: f64,
    pub p75: f64,
    pub p90: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
    pub std_dev: f64,
}

impl Percentiles {
    pub fn of(values: &[f64]) -> Self {
        if values.is_empty() {
            return Self::default();
        }
        let mut v = values.to_vec();
        v.sort_by(|a, b| a.total_cmp(b));
        let n = v.len();
        let avg = v.iter().sum::<f64>() / n as f64;
        let var = v.iter().map(|x| (x - avg).powi(2)).sum::<f64>() / n as f64;
        // Percentil por rango más cercano.
        let p = |q: f64| v[((q / 100.0 * n as f64).ceil() as usize).clamp(1, n) - 1];
        Self {
            count: n,
            min: v[0],
            avg,
            p50: p(50.0),
            p75: p(75.0),
            p90: p(90.0),
            p95: p(95.0),
            p99: p(99.0),
            max: v[n - 1],
            std_dev: var.sqrt(),
        }
    }
}

/// Métricas de un segundo de la prueba.
#[derive(Debug, Clone, Default)]
pub struct SecondStats {
    pub second: usize,
    pub target_tps: f64,
    pub sent: u64,
    pub ok: u64,
    pub errors: u64,
    pub skipped: u64,
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    /// Conexiones ocupadas en promedio (ley de Little: suma de latencias / 1 s).
    pub concurrency: f64,
}

/// Tramo de la prueba (para la tabla de evolución).
#[derive(Debug, Clone, Default)]
pub struct Segment {
    pub from_s: usize,
    pub to_s: usize,
    pub target_tps: f64,
    pub tps: f64,
    pub p50: f64,
    pub p95: f64,
    pub error_pct: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Criterion {
    pub name: String,
    pub expected: String,
    pub actual: String,
    pub passed: bool,
}

#[derive(Debug, Clone)]
pub struct PerfReport {
    pub config: PerfConfig,
    pub request_name: String,
    pub method: String,
    pub url: String,
    pub environment: String,
    pub started_at: String,
    pub elapsed_s: f64,
    pub cancelled: bool,
    pub expected_total: u64,
    pub sent: u64,
    pub ok: u64,
    pub failed: u64,
    pub skipped: u64,
    pub error_pct: f64,
    /// TPS enviadas y exitosas en la fase estable (después de la rampa).
    pub steady_tps: f64,
    pub steady_ok_tps: f64,
    pub avg_tps: f64,
    pub max_tps_1s: f64,
    pub latency: Percentiles,
    pub steady_latency: Percentiles,
    pub queue: Percentiles,
    pub bytes: u64,
    pub throughput_kb_s: f64,
    pub max_concurrency_used: f64,
    pub per_second: Vec<SecondStats>,
    pub segments: Vec<Segment>,
    pub statuses: Vec<(String, u64)>,
    pub errors: Vec<(String, u64)>,
    /// (desde ms, hasta ms, cantidad)
    pub histogram: Vec<(f64, f64, u64)>,
    pub criteria: Vec<Criterion>,
    pub passed: bool,
    pub findings: Vec<String>,
    pub recommendations: Vec<String>,
    pub client: String,
}

pub struct ReportInput<'a> {
    pub config: &'a PerfConfig,
    pub samples: &'a [Sample],
    /// (ms, cantidad)
    pub skipped: &'a [(f64, u64)],
    pub elapsed_s: f64,
    pub cancelled: bool,
    pub request_name: &'a str,
    pub method: &'a str,
    pub url: &'a str,
    pub environment: &'a str,
    pub started_at: &'a str,
}

fn fmt_ms(ms: f64) -> String {
    if ms >= 10_000.0 {
        format!("{:.1} s", ms / 1000.0)
    } else if ms >= 100.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{ms:.1} ms")
    }
}

pub fn build_report(input: &ReportInput) -> PerfReport {
    let cfg = input.config;
    let samples = input.samples;
    let elapsed = input.elapsed_s.max(0.001);
    let seconds = (elapsed.ceil() as usize).max(1);
    let ramp = (cfg.ramp_up_s as f64).min(elapsed);

    let is_ok = |s: &Sample| s.error.is_none() && s.status.is_some_and(|st| cfg.status_ok(st));
    let sent = samples.len() as u64;
    let ok = samples.iter().filter(|s| is_ok(s)).count() as u64;
    let failed = sent - ok;
    let skipped: u64 = input.skipped.iter().map(|(_, n)| n).sum();
    // Lo no enviado por falta de conexiones también es un fallo para el usuario final.
    let error_pct = if sent + skipped == 0 {
        0.0
    } else {
        (failed + skipped) as f64 * 100.0 / (sent + skipped) as f64
    };

    // Latencias: solo de los requests que obtuvieron respuesta HTTP.
    let answered: Vec<&Sample> = samples.iter().filter(|s| s.status.is_some()).collect();
    let latency = Percentiles::of(&answered.iter().map(|s| s.latency_ms).collect::<Vec<_>>());
    let steady_from_ms = ramp * 1000.0;
    let steady_dur = (elapsed - ramp).max(0.0);
    let steady: Vec<&&Sample> = answered
        .iter()
        .filter(|s| s.start_ms >= steady_from_ms)
        .collect();
    let steady_latency = if steady.is_empty() {
        latency
    } else {
        Percentiles::of(&steady.iter().map(|s| s.latency_ms).collect::<Vec<_>>())
    };
    let queue = Percentiles::of(&samples.iter().map(|s| s.queue_ms).collect::<Vec<_>>());
    let (steady_sent, steady_ok, steady_secs) = if steady_dur >= 1.0 {
        let in_steady = samples.iter().filter(|s| s.start_ms >= steady_from_ms);
        let (n, k) = in_steady.fold((0u64, 0u64), |(n, k), s| (n + 1, k + is_ok(s) as u64));
        (n, k, steady_dur)
    } else {
        (sent, ok, elapsed)
    };
    let steady_tps = steady_sent as f64 / steady_secs;
    let steady_ok_tps = steady_ok as f64 / steady_secs;
    let bytes: u64 = samples.iter().map(|s| s.bytes).sum();

    // Por segundo
    let mut per_second: Vec<SecondStats> = (0..seconds)
        .map(|s| SecondStats {
            second: s,
            target_tps: cfg.rate_at(s as f64 + 0.5),
            ..Default::default()
        })
        .collect();
    let mut lat_by_sec: Vec<Vec<f64>> = vec![vec![]; seconds];
    for s in samples {
        let i = ((s.start_ms / 1000.0) as usize).min(seconds - 1);
        let ps = &mut per_second[i];
        ps.sent += 1;
        if is_ok(s) {
            ps.ok += 1
        } else {
            ps.errors += 1
        }
        ps.concurrency += s.latency_ms / 1000.0;
        if s.status.is_some() {
            lat_by_sec[i].push(s.latency_ms);
        }
    }
    for (at, n) in input.skipped {
        let i = ((at / 1000.0) as usize).min(seconds - 1);
        per_second[i].skipped += n;
    }
    for (ps, lats) in per_second.iter_mut().zip(&lat_by_sec) {
        let p = Percentiles::of(lats);
        ps.p50 = p.p50;
        ps.p95 = p.p95;
        ps.p99 = p.p99;
    }
    // El último segundo puede estar incompleto: no cuenta para el máximo.
    let full_secs = (elapsed.floor() as usize).max(1).min(per_second.len());
    let max_tps_1s = per_second[..full_secs]
        .iter()
        .map(|p| p.sent)
        .max()
        .unwrap_or(0) as f64;
    let max_concurrency_used = per_second.iter().map(|p| p.concurrency).fold(0.0, f64::max);

    // Tramos (10 como máximo)
    let n_seg = seconds.clamp(1, 10);
    let segments = (0..n_seg)
        .map(|k| {
            let from = k * seconds / n_seg;
            let to = ((k + 1) * seconds / n_seg).max(from + 1);
            let secs = &per_second[from..to.min(seconds)];
            let lats: Vec<f64> = lat_by_sec[from..to.min(seconds)]
                .iter()
                .flatten()
                .copied()
                .collect();
            let p = Percentiles::of(&lats);
            let sent: u64 = secs.iter().map(|s| s.sent).sum();
            let bad: u64 = secs.iter().map(|s| s.errors + s.skipped).sum();
            let span = ((to.min(seconds) - from) as f64)
                .min(elapsed - from as f64)
                .max(0.001);
            Segment {
                from_s: from,
                to_s: to.min(seconds),
                target_tps: secs.iter().map(|s| s.target_tps).sum::<f64>()
                    / secs.len().max(1) as f64,
                tps: sent as f64 / span,
                p50: p.p50,
                p95: p.p95,
                error_pct: if sent + secs.iter().map(|s| s.skipped).sum::<u64>() == 0 {
                    0.0
                } else {
                    bad as f64 * 100.0 / (sent + secs.iter().map(|s| s.skipped).sum::<u64>()) as f64
                },
            }
        })
        .collect();

    // Códigos y errores
    let mut statuses: BTreeMap<String, u64> = BTreeMap::new();
    let mut errors: BTreeMap<String, u64> = BTreeMap::new();
    for s in samples {
        match (&s.status, &s.error) {
            (Some(st), _) => *statuses.entry(st.to_string()).or_default() += 1,
            (None, Some(e)) => *errors.entry(e.clone()).or_default() += 1,
            _ => {}
        }
        if let Some(st) = s.status.filter(|st| !cfg.status_ok(*st)) {
            *errors.entry(format!("HTTP {st}")).or_default() += 1;
        }
    }
    if skipped > 0 {
        errors.insert("No enviados: todas las conexiones ocupadas".into(), skipped);
    }
    let mut statuses: Vec<_> = statuses.into_iter().collect();
    statuses.sort_by(|a, b| b.1.cmp(&a.1));
    let mut errors: Vec<_> = errors.into_iter().collect();
    errors.sort_by(|a, b| b.1.cmp(&a.1));

    let histogram = histogram(&answered.iter().map(|s| s.latency_ms).collect::<Vec<_>>());

    // Criterios
    let mut criteria = vec![];
    if cfg.min_tps_pct > 0.0 {
        let need = cfg.target_tps * cfg.min_tps_pct / 100.0;
        criteria.push(Criterion {
            name: "TPS sostenidas (fase estable)".into(),
            expected: format!(
                ">= {need:.1} TPS ({:.0}% de {})",
                cfg.min_tps_pct, cfg.target_tps
            ),
            actual: format!("{steady_ok_tps:.1} TPS exitosas"),
            passed: steady_ok_tps >= need,
        });
    }
    if cfg.max_p95_ms > 0.0 {
        criteria.push(Criterion {
            name: "Latencia p95".into(),
            expected: format!("<= {}", fmt_ms(cfg.max_p95_ms)),
            actual: fmt_ms(steady_latency.p95),
            passed: steady_latency.count > 0 && steady_latency.p95 <= cfg.max_p95_ms,
        });
    }
    if cfg.max_p99_ms > 0.0 {
        criteria.push(Criterion {
            name: "Latencia p99".into(),
            expected: format!("<= {}", fmt_ms(cfg.max_p99_ms)),
            actual: fmt_ms(steady_latency.p99),
            passed: steady_latency.count > 0 && steady_latency.p99 <= cfg.max_p99_ms,
        });
    }
    if cfg.max_error_pct >= 0.0 {
        criteria.push(Criterion {
            name: "Tasa de error".into(),
            expected: format!("<= {:.2}%", cfg.max_error_pct),
            actual: format!("{error_pct:.2}%"),
            passed: error_pct <= cfg.max_error_pct,
        });
    }
    let passed = !input.cancelled && sent > 0 && criteria.iter().all(|c| c.passed);

    let mut report = PerfReport {
        config: cfg.clone(),
        request_name: input.request_name.to_string(),
        method: input.method.to_string(),
        url: input.url.to_string(),
        environment: input.environment.to_string(),
        started_at: input.started_at.to_string(),
        elapsed_s: elapsed,
        cancelled: input.cancelled,
        expected_total: cfg.expected_until(elapsed).floor() as u64,
        sent,
        ok,
        failed,
        skipped,
        error_pct,
        steady_tps,
        steady_ok_tps,
        avg_tps: sent as f64 / elapsed,
        max_tps_1s,
        latency,
        steady_latency,
        queue,
        bytes,
        throughput_kb_s: bytes as f64 / 1024.0 / elapsed,
        max_concurrency_used,
        per_second,
        segments,
        statuses,
        errors,
        histogram,
        criteria,
        passed,
        findings: vec![],
        recommendations: vec![],
        client: format!(
            "{} {} · {} núcleos lógicos · olloView {}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
            env!("CARGO_PKG_VERSION")
        ),
    };
    analyze(&mut report);
    report
}

/// Histograma de latencias con cubetas «redondas» (hasta 20).
fn histogram(values: &[f64]) -> Vec<(f64, f64, u64)> {
    if values.is_empty() {
        return vec![];
    }
    let p = Percentiles::of(values);
    // Hasta el p99 (los atípicos van a la última cubeta) para que se vea la forma.
    let top = p.p99.max(p.min + 1.0);
    let raw = (top - p.min) / 20.0;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * mag)
        .find(|s| *s >= raw)
        .unwrap_or(10.0 * mag)
        .max(0.1);
    let start = (p.min / step).floor() * step;
    let buckets = (((top - start) / step).ceil() as usize).clamp(1, 25);
    let mut out: Vec<(f64, f64, u64)> = (0..buckets)
        .map(|i| (start + i as f64 * step, start + (i + 1) as f64 * step, 0))
        .collect();
    for v in values {
        let i = (((v - start) / step).floor().max(0.0) as usize).min(buckets - 1);
        out[i].2 += 1;
    }
    out
}

/// Conclusiones y recomendaciones automáticas, como las daría un analista de rendimiento.
fn analyze(r: &mut PerfReport) {
    let cfg = r.config.clone();
    let mut f = vec![];
    let mut rec = vec![];
    let lat = r.steady_latency;

    if r.sent == 0 {
        r.findings =
            vec!["No se llegó a enviar ningún request. Revisa la URL y la configuración.".into()];
        return;
    }
    if r.cancelled {
        f.push(format!(
            "La prueba se detuvo manualmente a los {:.0} s de {} s: los resultados son parciales.",
            r.elapsed_s, cfg.duration_s
        ));
    }

    // 1. Capacidad: ¿se sostuvo el ritmo?
    let ratio = r.steady_ok_tps / cfg.target_tps;
    if ratio >= cfg.min_tps_pct.max(1.0) / 100.0 {
        f.push(format!(
            "El servicio sostuvo {:.1} TPS exitosas de {} objetivo ({:.0}%) durante la fase estable.",
            r.steady_ok_tps,
            cfg.target_tps,
            ratio * 100.0
        ));
    } else {
        f.push(format!(
            "El servicio NO sostuvo la carga: logró {:.1} TPS exitosas de {} objetivo ({:.0}%).",
            r.steady_ok_tps,
            cfg.target_tps,
            ratio * 100.0
        ));
    }

    // 2. Ley de Little: conexiones necesarias para el ritmo pedido.
    let needed = cfg.target_tps * lat.avg / 1000.0;
    if r.skipped > 0 {
        f.push(format!(
            "{} requests no se pudieron enviar porque las {} conexiones estaban ocupadas: el servicio responde más despacio de lo que llega la carga.",
            r.skipped, cfg.max_concurrency
        ));
        if needed > cfg.max_concurrency as f64 * 0.8 {
            rec.push(format!(
                "Con una latencia media de {} y {} TPS se necesitan unas {:.0} conexiones simultáneas (ley de Little). Sube la concurrencia máxima a {} o más, o reduce la latencia del servicio.",
                fmt_ms(lat.avg),
                cfg.target_tps,
                needed.ceil(),
                ((needed * 1.3).ceil() as usize).min(MAX_CONCURRENCY)
            ));
        }
    } else if needed > cfg.max_concurrency as f64 * 0.8 {
        rec.push(format!(
            "La concurrencia está al límite (se usan ~{:.0} de {} conexiones). Para subir de TPS habrá que aumentarla.",
            needed, cfg.max_concurrency
        ));
    }
    if r.queue.p95 > 50.0 {
        f.push(format!(
            "Los requests esperaron hasta {} (p95) por una conexión libre en el generador: parte de la latencia que vería un usuario es espera en cola.",
            fmt_ms(r.queue.p95)
        ));
    }

    // 3. Punto de quiebre en la rampa: cuando la p95 se dispara respecto al inicio.
    let active: Vec<&SecondStats> = r
        .per_second
        .iter()
        .filter(|s| s.sent >= 3 && s.p95 > 0.0)
        .collect();
    if active.len() >= 5 {
        let base_n = (active.len() / 5).max(2);
        let mut base: Vec<f64> = active[..base_n].iter().map(|s| s.p95).collect();
        base.sort_by(|a, b| a.total_cmp(b));
        let baseline = base[base.len() / 2];
        if let Some(knee) = active
            .iter()
            .skip(base_n)
            .find(|s| s.p95 > baseline * 2.0 && s.p95 > baseline + 50.0)
        {
            f.push(format!(
                "Punto de quiebre: desde el segundo {} (~{:.0} TPS) la latencia p95 pasa de {} a {}. La capacidad cómoda del servicio está por debajo de ese ritmo.",
                knee.second,
                knee.target_tps,
                fmt_ms(baseline),
                fmt_ms(knee.p95)
            ));
        }
    }

    // 4. Degradación en el tiempo dentro de la fase estable.
    let steady: Vec<&SecondStats> = r
        .per_second
        .iter()
        .filter(|s| {
            s.second >= cfg.ramp_up_s as usize
                && s.p95 > 0.0
                && (s.second as f64) < r.elapsed_s.floor()
        })
        .collect();
    if steady.len() >= 9 {
        let third = steady.len() / 3;
        let avg = |xs: &[&SecondStats]| xs.iter().map(|s| s.p95).sum::<f64>() / xs.len() as f64;
        let (first, last) = (avg(&steady[..third]), avg(&steady[steady.len() - third..]));
        if last > first * 1.5 && last - first > 50.0 {
            f.push(format!(
                "La latencia empeora con el tiempo a carga constante (p95 de {} al principio y {} al final): posible acumulación en colas, agotamiento de conexiones a base de datos o fuga de memoria.",
                fmt_ms(first),
                fmt_ms(last)
            ));
            rec.push("Repite la prueba con más duración (prueba de resistencia) y revisa memoria, hilos y pools de conexiones del servidor.".into());
        }
        let tps: Vec<f64> = steady.iter().map(|s| s.sent as f64).collect();
        let mean = tps.iter().sum::<f64>() / tps.len() as f64;
        let cv = (tps.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / tps.len() as f64).sqrt()
            / mean.max(0.001);
        if cv > 0.2 && mean >= 5.0 {
            f.push(format!(
                "El throughput es inestable: varía un {:.0}% de un segundo a otro.",
                cv * 100.0
            ));
        }
    }

    // 5. Latencias: dispersión y colas largas.
    if lat.count > 0 {
        f.push(format!(
            "Latencia en fase estable: mediana {}, p95 {}, p99 {}, máxima {}.",
            fmt_ms(lat.p50),
            fmt_ms(lat.p95),
            fmt_ms(lat.p99),
            fmt_ms(lat.max)
        ));
        if lat.p50 > 0.0 && lat.p99 / lat.p50 > 5.0 {
            f.push(format!(
                "Hay una «cola larga»: el 1% más lento tarda {:.0} veces la mediana. Suele deberse a pausas del recolector de basura, bloqueos o dependencias lentas.",
                lat.p99 / lat.p50
            ));
        }
        if cfg.max_p95_ms > 0.0 && lat.p95 > cfg.max_p95_ms {
            rec.push(format!(
                "La p95 ({}) supera el objetivo de {}. Perfila el servicio bajo carga (consultas a base de datos, llamadas externas, serialización).",
                fmt_ms(lat.p95),
                fmt_ms(cfg.max_p95_ms)
            ));
        }
    }

    // 6. Errores
    if r.error_pct > 0.0 {
        let top = r
            .errors
            .first()
            .map(|(e, n)| format!("{e} ({n})"))
            .unwrap_or_default();
        f.push(format!(
            "Tasa de error {:.2}%. Error más frecuente: {top}.",
            r.error_pct
        ));
        let has = |p: &str| r.errors.iter().any(|(e, _)| e.contains(p));
        if has("HTTP 429") {
            rec.push("El servicio responde 429 (demasiadas peticiones): hay un límite de tasa (rate limit). Pide que lo amplíen para la prueba o prueba por debajo de ese límite.".into());
        }
        if r.errors.iter().any(|(e, _)| e.starts_with("HTTP 5")) {
            rec.push("Hay errores 5xx bajo carga: revisa los logs del servidor en esos segundos (gráfica de errores) para encontrar la causa.".into());
        }
        if has("tiempo") {
            rec.push(format!("Hay requests que superaron el timeout de {} s: el servicio se satura o alguna dependencia no responde.", cfg.timeout_s));
        }
        if has("rechazó") || has("No se encontró") {
            rec.push("Hay errores de conexión: verifica que el servicio esté disponible y que no haya un firewall o balanceador limitando conexiones.".into());
        }
    } else {
        f.push("No hubo errores durante la prueba.".into());
    }

    if r.passed {
        rec.push(format!(
            "Cumple los criterios. Para conocer el límite real, repite la prueba subiendo las TPS (p. ej. {:.0} y {:.0} TPS) hasta que deje de cumplirlos.",
            cfg.target_tps * 1.5,
            cfg.target_tps * 2.0
        ));
    }
    rec.push("Las métricas se miden desde este equipo: incluyen la red y el TLS. Si el equipo generador va al 100% de CPU, los resultados subestiman al servicio; para cargas altas usa una máquina cercana al servidor.".into());
    r.findings = f;
    r.recommendations = rec;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(start_ms: f64, latency_ms: f64, status: u16) -> Sample {
        Sample {
            start_ms,
            latency_ms,
            queue_ms: 0.0,
            status: Some(status),
            bytes: 100,
            error: None,
        }
    }

    #[test]
    fn percentiles_basicos() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        let p = Percentiles::of(&v);
        assert_eq!(
            (p.min, p.p50, p.p95, p.p99, p.max),
            (1.0, 50.0, 95.0, 99.0, 100.0)
        );
        assert!((p.avg - 50.5).abs() < 1e-9);
        assert_eq!(Percentiles::of(&[]).count, 0);
    }

    #[test]
    fn ritmo_con_rampa() {
        let c = PerfConfig {
            target_tps: 10.0,
            ramp_up_s: 10,
            duration_s: 30,
            ..Default::default()
        };
        assert_eq!(c.rate_at(5.0), 5.0);
        assert_eq!(c.rate_at(20.0), 10.0);
        assert!((c.expected_until(10.0) - 50.0).abs() < 1e-9);
        assert!((c.expected_until(30.0) - 250.0).abs() < 1e-9);
    }

    #[test]
    fn informe_y_criterios() {
        let cfg = PerfConfig {
            target_tps: 10.0,
            ramp_up_s: 0,
            duration_s: 10,
            max_p95_ms: 200.0,
            ..Default::default()
        };
        let mut samples = vec![];
        for i in 0..100 {
            let status = if i % 50 == 0 { 500 } else { 200 };
            samples.push(sample(i as f64 * 100.0, 50.0 + (i % 10) as f64, status));
        }
        let r = build_report(&ReportInput {
            config: &cfg,
            samples: &samples,
            skipped: &[],
            elapsed_s: 10.0,
            cancelled: false,
            request_name: "x",
            method: "GET",
            url: "http://x",
            environment: "",
            started_at: "",
        });
        assert_eq!((r.sent, r.ok, r.failed), (100, 98, 2));
        assert!((r.error_pct - 2.0).abs() < 1e-9);
        assert_eq!(r.per_second.len(), 10);
        assert_eq!(r.per_second[3].sent, 10);
        // 2% de errores supera el 1% permitido.
        assert!(!r.passed);
        assert!(
            r.criteria
                .iter()
                .any(|c| c.name == "Tasa de error" && !c.passed)
        );
        assert!(
            r.criteria
                .iter()
                .any(|c| c.name == "Latencia p95" && c.passed)
        );
        assert_eq!(r.histogram.iter().map(|h| h.2).sum::<u64>(), 100);
        assert!(!r.findings.is_empty());
    }

    #[test]
    fn codigos_de_exito_personalizados() {
        let c = PerfConfig {
            ok_statuses: "201, 202".into(),
            ..Default::default()
        };
        assert!(c.status_ok(201) && !c.status_ok(200));
        assert!(PerfConfig::default().status_ok(302) && !PerfConfig::default().status_ok(404));
    }
}
