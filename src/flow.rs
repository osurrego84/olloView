//! Flujos automatizados: ejecutan varios requests en orden con variables propias del flujo.
//!
//! Cada ejecución trabaja sobre una copia de los datos: las variables del flujo se ponen en
//! un entorno temporal (encima del entorno activo, así que ganan a todo lo demás) y lo que un
//! paso guarda de su respuesta queda ahí para los pasos siguientes. Un flujo nunca cambia tus
//! entornos, colecciones ni variables globales.

use crate::checks::{self, TestResult};
use crate::http::{self, HttpResponse};
use crate::model::*;
use crate::script::{self, ConsoleLine};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

/// Id del entorno temporal con las variables del flujo (no choca con ids reales).
const FLOW_ENV: u64 = u64::MAX - 7;

#[derive(Debug, Clone)]
pub struct StepResult {
    /// Posición del paso en el flujo.
    pub index: usize,
    pub name: String,
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub error: Option<String>,
    pub elapsed_ms: u64,
    pub response: Option<HttpResponse>,
    pub tests: Vec<TestResult>,
    pub console: Vec<ConsoleLine>,
    /// Variables del flujo que guardó este paso: (nombre, valor).
    pub saved: Vec<(String, String)>,
    /// Variables usadas que no estaban definidas.
    pub missing: Vec<String>,
    /// Paso de navegador: enlace armado con las variables del flujo y navegador elegido.
    pub link: Option<(String, String)>,
}

impl StepResult {
    /// Un paso falla si no hubo respuesta, si falla un test o, cuando no tiene tests,
    /// si el status es 400 o mayor.
    pub fn passed(&self) -> bool {
        if self.link.is_some() {
            return self.error.is_none();
        }
        if self.error.is_some() || self.tests.iter().any(|t| !t.passed) {
            return false;
        }
        !self.tests.is_empty() || self.status.is_some_and(|s| s < 400)
    }
}

pub enum FlowMsg {
    Running(usize),
    Done(StepResult),
    /// Paso que no se ejecutó (desactivado o porque el flujo se detuvo antes).
    Skipped(usize),
    Finished {
        cancelled: bool,
        /// Variables del flujo al terminar.
        vars: Vec<KeyValue>,
    },
}

pub struct FlowHandle {
    pub rx: Receiver<FlowMsg>,
    cancel: Arc<AtomicBool>,
}

impl FlowHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// Copia de los datos lista para ejecutar el flujo: entorno temporal = entorno activo +
/// variables del flujo (estas ganan).
pub fn working_store(store: &Store, flow: &Flow) -> Store {
    let mut work = store.clone();
    let mut values: Vec<KeyValue> = store.active_environment().map(|e| e.values.clone()).unwrap_or_default();
    for kv in flow.variables.iter().filter(|kv| kv.enabled && !kv.key.trim().is_empty()) {
        upsert(&mut values, kv.key.trim(), &kv.value);
    }
    work.environments.retain(|e| e.id != FLOW_ENV);
    work.environments.push(Environment {
        id: FLOW_ENV,
        name: format!("Flujo: {}", flow.name),
        values,
    });
    work.active_env = Some(FLOW_ENV);
    work
}

fn upsert(list: &mut Vec<KeyValue>, name: &str, value: &str) {
    match list.iter_mut().find(|kv| kv.key.trim() == name) {
        Some(kv) => {
            kv.value = value.to_string();
            kv.enabled = true;
        }
        None => list.push(KeyValue::new(name, value)),
    }
}

/// Lanza la ejecución en segundo plano. `send` hace el envío HTTP (en tests se cambia).
pub fn start(
    store: &Store,
    flow: Flow,
    send: fn(&crate::prepare::Prepared) -> http::SendResult,
    repaint: impl Fn() + Send + 'static,
) -> FlowHandle {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let mut work = working_store(store, &flow);
    std::thread::spawn(move || {
        let emit = |msg| {
            let _ = tx.send(msg);
            repaint();
        };
        // Nombres que se muestran como «variables del flujo» al terminar.
        let mut names: Vec<String> = flow
            .variables
            .iter()
            .filter(|kv| !kv.key.trim().is_empty())
            .map(|kv| kv.key.trim().to_string())
            .collect();
        let mut cancelled = false;
        let mut halted = false;
        for (index, step) in flow.steps.iter().enumerate() {
            if halted || !step.enabled {
                emit(FlowMsg::Skipped(index));
                continue;
            }
            if stop.load(Ordering::Relaxed) {
                cancelled = true;
                emit(FlowMsg::Skipped(index));
                halted = true;
                continue;
            }
            emit(FlowMsg::Running(index));
            let col = step.collection.filter(|c| work.collection(*c).is_some());
            if step.kind == StepKind::Browser {
                // No se envía nada: solo se arma el enlace para abrirlo luego con un botón.
                let vars = script::VarMaps::from_store(&work, col).vars();
                let mut missing = vec![];
                let url = vars.apply(step.request.url.trim(), &mut missing);
                let error = if url.is_empty() {
                    Some("El paso no tiene enlace.".to_string())
                } else if !(url.starts_with("http://") || url.starts_with("https://")) {
                    Some("El enlace debe empezar por http:// o https://.".to_string())
                } else if !missing.is_empty() {
                    Some(format!("Faltan variables: {}", missing.iter().map(|m| format!("{{{{{m}}}}}")).collect::<Vec<_>>().join(", ")))
                } else {
                    None
                };
                let failed = error.is_some();
                emit(FlowMsg::Done(StepResult {
                    index,
                    name: step.request.name.clone(),
                    method: "WEB".into(),
                    url: url.clone(),
                    status: None,
                    error,
                    elapsed_ms: 0,
                    response: None,
                    tests: vec![],
                    console: vec![],
                    saved: vec![],
                    missing,
                    link: Some((url, step.browser.clone())),
                }));
                if failed && flow.stop_on_error {
                    halted = true;
                }
                continue;
            }
            let req = step.request.cleaned();
            let vars = script::VarMaps::from_store(&work, col).vars();
            let mut missing = vec![];
            for text in std::iter::once(&req.url).chain(req.headers.iter().map(|h| &h.value)).chain(std::iter::once(&req.body)) {
                vars.apply(text, &mut missing);
            }
            let ex = script::exchange(&work, col, &req, (1, 1), send);
            let mut result = StepResult {
                index,
                name: req.name.clone(),
                method: ex.request.method.clone(),
                // URL ya con las variables (sin descifrar secretos: quedan como {{vault:…}}).
                url: crate::prepare::prepare(&ex.request, &Auth::None, &vars).url,
                status: None,
                error: None,
                elapsed_ms: 0,
                response: None,
                tests: ex.tests.clone(),
                console: ex.console.clone(),
                saved: vec![],
                missing,
                link: None,
            };
            // Lo que cambian los scripts queda en la copia (pm.environment = variables del flujo).
            for change in &ex.changes {
                script::apply_change(&mut work, col, change);
                if change.scope == VarScope::Environment && !names.contains(&change.name) {
                    names.push(change.name.clone());
                }
            }
            match &ex.result {
                Ok(resp) => {
                    result.status = Some(resp.status);
                    result.elapsed_ms = resp.elapsed_ms;
                    let vars = script::VarMaps::from_store(&work, col).vars();
                    let mut rules = checks::run_tests(&req.tests, resp, &vars);
                    rules.append(&mut result.tests);
                    result.tests = rules;
                    // «Guardar en variables»: siempre en las variables del flujo.
                    for (_, name, value) in checks::run_extractions(&req.extract, resp) {
                        checks::set_var(&mut work, col, VarScope::Environment, &name, &value);
                        if !names.contains(&name) {
                            names.push(name.clone());
                        }
                        result.saved.push((name, value));
                    }
                    result.response = Some(resp.clone());
                }
                Err(e) => result.error = Some(e.clone()),
            }
            let failed = !result.passed();
            emit(FlowMsg::Done(result));
            if failed && flow.stop_on_error {
                halted = true;
                continue;
            }
            if flow.delay_ms > 0 && index + 1 < flow.steps.len() {
                std::thread::sleep(Duration::from_millis(flow.delay_ms));
            }
        }
        let env = work.environments.iter().find(|e| e.id == FLOW_ENV);
        let vars = names
            .iter()
            .map(|n| {
                let value = env
                    .and_then(|e| e.values.iter().find(|kv| kv.key.trim() == n))
                    .map(|kv| kv.value.clone())
                    .unwrap_or_default();
                KeyValue::new(n, &value)
            })
            .collect();
        emit(FlowMsg::Finished { cancelled, vars });
    });
    FlowHandle { rx, cancel }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepare::{Prepared, PreparedBody};

    /// Servidor falso: /login devuelve un token; /cuenta responde 200 solo si llega ese token.
    fn fake(p: &Prepared) -> http::SendResult {
        let (status, body) = if p.url.ends_with("/login") {
            let ok = matches!(&p.body, PreparedBody::Text(b) if serde_json::from_str::<serde_json::Value>(b).is_ok());
            (if ok { 200 } else { 400 }, r#"{"token":"abc123"}"#.to_string())
        } else if p.headers.iter().any(|(k, v)| k == "Authorization" && v == "Bearer abc123") {
            (200, r#"{"saldo":10}"#.to_string())
        } else {
            (401, "{}".to_string())
        };
        Ok(HttpResponse {
            status,
            reason: String::new(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            size: body.len(),
            body,
            elapsed_ms: 5,
            truncated: false,
            bytes: None,
        })
    }

    fn step(id: u64, name: &str, method: &str, url: &str) -> FlowStep {
        let mut r = Request::new(id, name);
        r.method = method.into();
        r.url = url.into();
        FlowStep { id, enabled: true, request: r, collection: None, kind: StepKind::Request, browser: String::new() }
    }

    fn run(store: &Store, flow: Flow) -> (Vec<StepResult>, Vec<usize>, Vec<KeyValue>) {
        let h = start(store, flow, fake, || {});
        let (mut done, mut skipped) = (vec![], vec![]);
        loop {
            match h.rx.recv().unwrap() {
                FlowMsg::Done(r) => done.push(r),
                FlowMsg::Skipped(i) => skipped.push(i),
                FlowMsg::Running(_) => {}
                FlowMsg::Finished { vars, .. } => return (done, skipped, vars),
            }
        }
    }

    #[test]
    fn un_paso_usa_lo_que_guardo_el_anterior() {
        let mut store = Store::default();
        let mut flow = Flow::new(1, "Login y saldo");
        flow.variables.push(KeyValue::new("base", "https://api.test"));
        let mut login = step(2, "Login", "POST", "{{base}}/login");
        login.request.raw_type = RawType::Json;
        login.request.body = "{\n  // usuario de pruebas\n  \"user\": \"ana\", // comentario al final\n}".into();
        login.request.extract.push(Extraction {
            variable: "token".into(),
            path: "token".into(),
            ..Default::default()
        });
        let mut cuenta = step(3, "Cuenta", "GET", "{{base}}/cuenta");
        cuenta.request.headers.push(KeyValue::new("Authorization", "Bearer {{token}}"));
        flow.steps = vec![login, cuenta];
        let (done, skipped, vars) = run(&store, flow.clone());
        assert_eq!(done.iter().map(|r| r.status).collect::<Vec<_>>(), vec![Some(200), Some(200)], "{done:?}");
        assert!(skipped.is_empty());
        assert_eq!(done[0].saved, vec![("token".to_string(), "abc123".to_string())]);
        assert!(vars.iter().any(|kv| kv.key == "token" && kv.value == "abc123"));
        // El flujo no toca los datos de la app.
        assert!(store.environments.is_empty() && store.globals.is_empty());

        // Sin el paso de login la cuenta responde 401 y, con «detener si falla», se para.
        flow.steps[0].enabled = false;
        flow.steps.push(step(4, "Otro", "GET", "{{base}}/cuenta"));
        store.globals.push(KeyValue::new("x", "1"));
        let (done, skipped, _) = run(&store, flow);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].status, Some(401));
        assert!(!done[0].passed());
        assert_eq!(skipped, vec![0, 2]);
    }

    #[test]
    fn el_paso_de_navegador_arma_el_enlace_sin_enviar() {
        let store = Store::default();
        let mut flow = Flow::new(1, "Portal");
        flow.variables.push(KeyValue::new("base", "https://api.test"));
        let mut login = step(2, "Login", "POST", "{{base}}/login");
        login.request.raw_type = RawType::Json;
        login.request.body = "{}".into();
        login.request.extract.push(Extraction { variable: "token".into(), path: "token".into(), ..Default::default() });
        let mut web = step(3, "Abrir portal", "GET", "https://portal.test/entrar?t={{token}}");
        web.kind = StepKind::Browser;
        web.browser = "edge".into();
        let mut bad = step(4, "Sin variable", "GET", "https://portal.test/{{no_existe}}");
        bad.kind = StepKind::Browser;
        flow.steps = vec![login, web, bad];
        flow.stop_on_error = false;
        let (done, _, _) = run(&store, flow);
        assert_eq!(done[1].link, Some(("https://portal.test/entrar?t=abc123".to_string(), "edge".to_string())));
        assert!(done[1].passed() && done[1].response.is_none());
        assert!(!done[2].passed(), "{:?}", done[2].error);
    }
}
