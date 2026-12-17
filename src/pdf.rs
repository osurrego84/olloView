// Informe de rendimiento en PDF (A4), con tablas y gráficas dibujadas a mano.

use crate::perf::{Percentiles, PerfReport};
use printpdf::{
    Color, IndirectFontRef, Line, LineDashPattern, Mm, PdfDocument, PdfDocumentReference,
    PdfLayerReference, Point, Rect, Rgb, TextRenderingMode, path::PaintMode,
};

const PAGE_W: f32 = 210.0;
const PAGE_H: f32 = 297.0;
const MARGIN: f32 = 16.0;
const CONTENT_W: f32 = PAGE_W - 2.0 * MARGIN;
/// Puntos tipográficos a milímetros.
const PT: f32 = 0.3528;

type Rgb3 = (f32, f32, f32);
const INK: Rgb3 = (0.13, 0.15, 0.20);
const MUTED: Rgb3 = (0.42, 0.45, 0.52);
const GRID: Rgb3 = (0.86, 0.88, 0.91);
const ACCENT: Rgb3 = (0.94, 0.42, 0.22);
const BAND: Rgb3 = (0.11, 0.15, 0.27);
const GREEN: Rgb3 = (0.13, 0.60, 0.33);
const RED: Rgb3 = (0.82, 0.20, 0.20);
const ORANGE: Rgb3 = (0.93, 0.55, 0.13);
const BLUE: Rgb3 = (0.20, 0.45, 0.85);
const PURPLE: Rgb3 = (0.52, 0.32, 0.78);
const LIGHT_ROW: Rgb3 = (0.96, 0.97, 0.98);

fn color((r, g, b): Rgb3) -> Color {
    Color::Rgb(Rgb::new(r, g, b, None))
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Right,
}

struct Writer {
    doc: PdfDocumentReference,
    font: IndirectFontRef,
    face: ttf_parser::Face<'static>,
    layer: PdfLayerReference,
    /// Posición vertical desde arriba (mm).
    y: f32,
    page: usize,
    title: String,
}

impl Writer {
    fn new(title: &str) -> Result<Self, String> {
        let (doc, page, layer) = PdfDocument::new(title, Mm(PAGE_W), Mm(PAGE_H), "contenido");
        let font = doc
            .add_external_font(epaint_default_fonts::UBUNTU_LIGHT)
            .map_err(|e| e.to_string())?;
        let face = ttf_parser::Face::parse(epaint_default_fonts::UBUNTU_LIGHT, 0)
            .map_err(|e| e.to_string())?;
        let layer = doc.get_page(page).get_layer(layer);
        let w = Self {
            doc,
            font,
            face,
            layer,
            y: MARGIN,
            page: 1,
            title: title.to_string(),
        };
        w.footer();
        Ok(w)
    }

    fn width(&self, text: &str, size: f32) -> f32 {
        let upem = self.face.units_per_em() as f32;
        let units: f32 = text
            .chars()
            .map(|c| {
                self.face
                    .glyph_index(c)
                    .and_then(|g| self.face.glyph_hor_advance(g))
                    .unwrap_or((upem * 0.5) as u16) as f32
            })
            .sum();
        units / upem * size * PT
    }

    /// Texto en (x, y desde arriba = línea base).
    fn text_at(&self, x: f32, y: f32, size: f32, text: &str, c: Rgb3, bold: bool) {
        self.layer.set_fill_color(color(c));
        if bold {
            self.layer.set_outline_color(color(c));
            self.layer.set_outline_thickness(0.35);
            self.layer
                .set_text_rendering_mode(TextRenderingMode::FillStroke);
        }
        self.layer
            .use_text(text, size, Mm(x), Mm(PAGE_H - y), &self.font);
        if bold {
            self.layer.set_text_rendering_mode(TextRenderingMode::Fill);
        }
    }

    fn text_aligned(
        &self,
        x: f32,
        w: f32,
        y: f32,
        size: f32,
        text: &str,
        c: Rgb3,
        bold: bool,
        align: Align,
    ) {
        let text = self.fit(text, size, w);
        let x = if align == Align::Right {
            x + w - self.width(&text, size)
        } else {
            x
        };
        self.text_at(x, y, size, &text, c, bold);
    }

    /// Recorta con «…» para que quepa en `w`.
    fn fit(&self, text: &str, size: f32, w: f32) -> String {
        if self.width(text, size) <= w {
            return text.to_string();
        }
        let mut s: String = text.to_string();
        while !s.is_empty() && self.width(&format!("{s}…"), size) > w {
            s.pop();
        }
        format!("{s}…")
    }

    fn line(&self, x1: f32, y1: f32, x2: f32, y2: f32, c: Rgb3, width: f32, dashed: bool) {
        self.polyline(&[(x1, y1), (x2, y2)], c, width, dashed);
    }

    fn polyline(&self, pts: &[(f32, f32)], c: Rgb3, width: f32, dashed: bool) {
        if pts.len() < 2 {
            return;
        }
        self.layer.set_outline_color(color(c));
        self.layer.set_outline_thickness(width);
        if dashed {
            self.layer.set_line_dash_pattern(LineDashPattern {
                dash_1: Some(3),
                gap_1: Some(2),
                ..Default::default()
            });
        }
        self.layer.add_line(Line {
            points: pts
                .iter()
                .map(|(x, y)| (Point::new(Mm(*x), Mm(PAGE_H - *y)), false))
                .collect(),
            is_closed: false,
        });
        if dashed {
            self.layer.set_line_dash_pattern(LineDashPattern::default());
        }
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32, c: Rgb3) {
        self.layer.set_fill_color(color(c));
        self.layer.add_rect(
            Rect::new(Mm(x), Mm(PAGE_H - y - h), Mm(x + w), Mm(PAGE_H - y))
                .with_mode(PaintMode::Fill),
        );
    }

    fn footer(&self) {
        let y = PAGE_H - 9.0;
        self.line(MARGIN, y - 4.0, PAGE_W - MARGIN, y - 4.0, GRID, 0.4, false);
        self.text_at(
            MARGIN,
            y,
            7.5,
            &format!("olloView · {}", self.title),
            MUTED,
            false,
        );
        let p = format!("Página {}", self.page);
        self.text_at(
            PAGE_W - MARGIN - self.width(&p, 7.5),
            y,
            7.5,
            &p,
            MUTED,
            false,
        );
    }

    fn new_page(&mut self) {
        let (page, layer) = self.doc.add_page(Mm(PAGE_W), Mm(PAGE_H), "contenido");
        self.layer = self.doc.get_page(page).get_layer(layer);
        self.page += 1;
        self.y = MARGIN;
        self.footer();
    }

    /// Salta de página si no caben `h` mm más.
    fn ensure(&mut self, h: f32) {
        if self.y + h > PAGE_H - MARGIN - 8.0 {
            self.new_page();
        }
    }

    fn heading(&mut self, text: &str) {
        self.ensure(22.0);
        self.y += 6.0;
        self.text_at(MARGIN, self.y + 4.5, 13.0, text, BAND, true);
        self.y += 7.0;
        self.line(MARGIN, self.y, MARGIN + 30.0, self.y, ACCENT, 1.2, false);
        self.y += 4.0;
    }

    fn wrap(&self, text: &str, size: f32, w: f32) -> Vec<String> {
        let mut lines = vec![];
        let mut line = String::new();
        for word in text.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if self.width(&candidate, size) > w && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                line = word.to_string();
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    }

    fn paragraph(&mut self, text: &str, size: f32, c: Rgb3) {
        let lh = size * PT * 1.5;
        for l in self.wrap(text, size, CONTENT_W) {
            self.ensure(lh);
            self.text_at(MARGIN, self.y + lh * 0.75, size, &l, c, false);
            self.y += lh;
        }
        self.y += 1.5;
    }

    fn bullet(&mut self, text: &str, c: Rgb3) {
        let size = 9.5;
        let lh = size * PT * 1.5;
        let lines = self.wrap(text, size, CONTENT_W - 6.0);
        self.ensure(lh * lines.len().min(3) as f32);
        for (i, l) in lines.iter().enumerate() {
            self.ensure(lh);
            if i == 0 {
                self.rect(MARGIN + 1.0, self.y + lh * 0.75 - 1.9, 1.6, 1.6, c);
            }
            self.text_at(MARGIN + 6.0, self.y + lh * 0.75, size, l, INK, false);
            self.y += lh;
        }
        self.y += 1.2;
    }

    /// Tabla con cabecera. `widths` en fracción del ancho; `aligns` por columna.
    fn table(
        &mut self,
        headers: &[&str],
        rows: &[Vec<(String, Rgb3)>],
        widths: &[f32],
        aligns: &[Align],
    ) {
        let size = 8.8;
        let row_h = 6.2;
        let cols: Vec<(f32, f32)> = {
            let mut x = MARGIN;
            widths
                .iter()
                .map(|w| {
                    let cw = w * CONTENT_W;
                    let r = (x, cw);
                    x += cw;
                    r
                })
                .collect()
        };
        let draw_header = |w: &mut Writer| {
            w.rect(MARGIN, w.y, CONTENT_W, row_h, BAND);
            for (i, h) in headers.iter().enumerate() {
                let (x, cw) = cols[i];
                w.text_aligned(
                    x + 2.0,
                    cw - 4.0,
                    w.y + 4.3,
                    size,
                    h,
                    (1.0, 1.0, 1.0),
                    true,
                    aligns[i],
                );
            }
            w.y += row_h;
        };
        self.ensure(row_h * 3.0);
        draw_header(self);
        for (n, row) in rows.iter().enumerate() {
            if self.y + row_h > PAGE_H - MARGIN - 8.0 {
                self.new_page();
                draw_header(self);
            }
            if n % 2 == 1 {
                self.rect(MARGIN, self.y, CONTENT_W, row_h, LIGHT_ROW);
            }
            for (i, (cell, c)) in row.iter().enumerate() {
                let (x, cw) = cols[i];
                let bold = *c == GREEN || *c == RED;
                self.text_aligned(
                    x + 2.0,
                    cw - 4.0,
                    self.y + 4.3,
                    size,
                    cell,
                    *c,
                    bold,
                    aligns[i],
                );
            }
            self.y += row_h;
        }
        self.line(MARGIN, self.y, MARGIN + CONTENT_W, self.y, GRID, 0.4, false);
        self.y += 4.0;
    }

    /// Gráfica de líneas. Cada serie: (nombre, color, discontinua, puntos (x, y)).
    fn line_chart(
        &mut self,
        title: &str,
        unit: &str,
        x_max: f32,
        series: &[(&str, Rgb3, bool, Vec<(f32, f32)>)],
    ) {
        let h = 52.0;
        self.ensure(h + 18.0);
        self.text_at(MARGIN, self.y + 4.0, 10.0, title, INK, true);
        // Leyenda
        let mut lx = MARGIN + CONTENT_W;
        for (name, c, dashed, _) in series.iter().rev() {
            let w = self.width(name, 8.0);
            lx -= w + 12.0;
            self.line(lx, self.y + 2.8, lx + 6.0, self.y + 2.8, *c, 1.4, *dashed);
            self.text_at(lx + 8.0, self.y + 4.0, 8.0, name, MUTED, false);
        }
        self.y += 11.0;
        let (x0, y0, w) = (MARGIN + 14.0, self.y, CONTENT_W - 16.0);
        let y_max_raw = series
            .iter()
            .flat_map(|s| s.3.iter().map(|p| p.1))
            .fold(0.0f32, f32::max);
        let y_max = nice_ceil(y_max_raw.max(1e-3) * 1.1);
        let x_max = x_max.max(1.0);
        // Rejilla y ejes
        for i in 0..=4 {
            let v = y_max * i as f32 / 4.0;
            let y = y0 + h - h * i as f32 / 4.0;
            self.line(x0, y, x0 + w, y, GRID, 0.3, false);
            let label = format_axis(v);
            self.text_at(
                x0 - 2.0 - self.width(&label, 7.0),
                y + 1.0,
                7.0,
                &label,
                MUTED,
                false,
            );
        }
        for i in 0..=5 {
            let v = x_max * i as f32 / 5.0;
            let x = x0 + w * i as f32 / 5.0;
            let label = format!("{v:.0} s");
            self.text_at(
                x - self.width(&label, 7.0) / 2.0,
                y0 + h + 4.5,
                7.0,
                &label,
                MUTED,
                false,
            );
        }
        self.text_at(MARGIN, y0 - 2.5, 7.0, unit, MUTED, false);
        for (_, c, dashed, pts) in series {
            let mapped: Vec<(f32, f32)> = pts
                .iter()
                .map(|(x, y)| {
                    (
                        x0 + w * (x / x_max).min(1.0),
                        y0 + h - h * (y / y_max).min(1.0),
                    )
                })
                .collect();
            self.polyline(&mapped, *c, if *dashed { 0.8 } else { 1.1 }, *dashed);
        }
        self.line(x0, y0 + h, x0 + w, y0 + h, MUTED, 0.5, false);
        self.y = y0 + h + 10.0;
    }

    fn histogram(&mut self, title: &str, buckets: &[(f64, f64, u64)]) {
        let h = 48.0;
        self.ensure(h + 18.0);
        self.text_at(MARGIN, self.y + 4.0, 10.0, title, INK, true);
        self.y += 11.0;
        let (x0, y0, w) = (MARGIN + 14.0, self.y, CONTENT_W - 16.0);
        let max = buckets.iter().map(|b| b.2).max().unwrap_or(1).max(1) as f32;
        let y_max = nice_ceil(max * 1.1);
        for i in 0..=4 {
            let v = y_max * i as f32 / 4.0;
            let y = y0 + h - h * i as f32 / 4.0;
            self.line(x0, y, x0 + w, y, GRID, 0.3, false);
            let label = format_axis(v);
            self.text_at(
                x0 - 2.0 - self.width(&label, 7.0),
                y + 1.0,
                7.0,
                &label,
                MUTED,
                false,
            );
        }
        let n = buckets.len().max(1) as f32;
        let bw = w / n;
        for (i, (lo, _hi, count)) in buckets.iter().enumerate() {
            let bh = h * (*count as f32 / y_max);
            let x = x0 + i as f32 * bw;
            self.rect(x + bw * 0.12, y0 + h - bh, bw * 0.76, bh, BLUE);
            if buckets.len() <= 12 || i % 2 == 0 {
                let label = format_ms_short(*lo);
                self.text_at(
                    x + bw / 2.0 - self.width(&label, 6.5) / 2.0,
                    y0 + h + 4.5,
                    6.5,
                    &label,
                    MUTED,
                    false,
                );
            }
        }
        self.text_at(MARGIN, y0 - 2.5, 7.0, "requests", MUTED, false);
        self.line(x0, y0 + h, x0 + w, y0 + h, MUTED, 0.5, false);
        self.y = y0 + h + 10.0;
    }
}

/// Máximo del eje para 4 divisiones con paso «redondo» (1, 2 o 5 × 10^n).
fn nice_ceil(v: f32) -> f32 {
    let raw = v / 4.0;
    let mag = 10f32.powf(raw.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * mag)
        .find(|x| *x >= raw)
        .unwrap_or(10.0 * mag);
    let step = if v <= 4.0 { step.max(1.0) } else { step };
    step * 4.0
}

fn format_axis(v: f32) -> String {
    if v >= 1000.0 {
        format!("{:.1}k", v / 1000.0)
    } else if v >= 10.0 || v == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

fn format_ms_short(ms: f64) -> String {
    if ms >= 1000.0 {
        format!("{:.1}s", ms / 1000.0)
    } else {
        format!("{ms:.0}")
    }
}

fn ms(v: f64) -> String {
    if v >= 10_000.0 {
        format!("{:.2} s", v / 1000.0)
    } else if v >= 100.0 {
        format!("{v:.0} ms")
    } else {
        format!("{v:.1} ms")
    }
}

fn num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.2} MB", b / 1024.0 / 1024.0)
    } else if b >= 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn plain(text: &str) -> (String, Rgb3) {
    (text.to_string(), INK)
}

/// Genera el PDF del informe.
pub fn performance_report(r: &PerfReport) -> Result<Vec<u8>, String> {
    let title = "Informe de prueba de rendimiento";
    let mut w = Writer::new(title)?;
    let cfg = &r.config;

    // ---------- Portada: banda, servicio y veredicto ----------
    w.rect(0.0, 0.0, PAGE_W, 34.0, BAND);
    w.rect(0.0, 34.0, PAGE_W, 1.2, ACCENT);
    w.text_at(MARGIN, 15.0, 20.0, title, (1.0, 1.0, 1.0), true);
    let sub = w.fit(
        &format!("{} · {}", r.request_name, r.started_at),
        10.5,
        CONTENT_W,
    );
    w.text_at(MARGIN, 25.0, 10.5, &sub, (0.85, 0.88, 0.95), false);
    w.y = 44.0;

    let (verdict, vcolor) = if r.cancelled {
        ("PRUEBA INCOMPLETA (detenida manualmente)", ORANGE)
    } else if r.passed {
        ("RESULTADO: APROBADA", GREEN)
    } else {
        ("RESULTADO: NO APROBADA", RED)
    };
    w.rect(MARGIN, w.y, CONTENT_W, 22.0, vcolor);
    w.text_at(
        MARGIN + 5.0,
        w.y + 9.0,
        15.0,
        verdict,
        (1.0, 1.0, 1.0),
        true,
    );
    let failed: Vec<&str> = r
        .criteria
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.name.as_str())
        .collect();
    let summary = if failed.is_empty() {
        format!(
            "{:.1} TPS exitosas · p95 {} · {:.2}% de errores · {} requests",
            r.steady_ok_tps,
            ms(r.steady_latency.p95),
            r.error_pct,
            num(r.sent)
        )
    } else {
        format!("No cumple: {}", failed.join(", "))
    };
    let summary = w.fit(&summary, 10.0, CONTENT_W - 10.0);
    w.text_at(
        MARGIN + 5.0,
        w.y + 17.0,
        10.0,
        &summary,
        (1.0, 1.0, 1.0),
        false,
    );
    w.y += 28.0;

    // Indicadores clave
    let kpis = [
        (
            "TPS exitosas (estable)",
            format!("{:.1}", r.steady_ok_tps),
            format!("objetivo {}", cfg.target_tps),
        ),
        (
            "Latencia p95",
            ms(r.steady_latency.p95),
            format!("mediana {}", ms(r.steady_latency.p50)),
        ),
        (
            "Errores",
            format!("{:.2}%", r.error_pct),
            format!(
                "{} de {}",
                num(r.failed + r.skipped),
                num(r.sent + r.skipped)
            ),
        ),
        ("Requests", num(r.sent), format!("en {:.0} s", r.elapsed_s)),
    ];
    let kw = (CONTENT_W - 3.0 * 4.0) / 4.0;
    for (i, (label, value, note)) in kpis.iter().enumerate() {
        let x = MARGIN + i as f32 * (kw + 4.0);
        w.rect(x, w.y, kw, 22.0, LIGHT_ROW);
        w.rect(x, w.y, 1.2, 22.0, ACCENT);
        w.text_aligned(
            x + 4.0,
            kw - 6.0,
            w.y + 6.0,
            8.0,
            label,
            MUTED,
            false,
            Align::Left,
        );
        w.text_aligned(
            x + 4.0,
            kw - 6.0,
            w.y + 14.0,
            15.0,
            value,
            INK,
            true,
            Align::Left,
        );
        w.text_aligned(
            x + 4.0,
            kw - 6.0,
            w.y + 19.5,
            7.5,
            note,
            MUTED,
            false,
            Align::Left,
        );
    }
    w.y += 28.0;

    // ---------- 1. Datos de la prueba ----------
    w.heading("1. Datos de la prueba");
    let success = if cfg.ok_statuses.trim().is_empty() {
        "2xx y 3xx".to_string()
    } else {
        cfg.ok_statuses.clone()
    };
    let rows = vec![
        vec![plain("Servicio (request)"), plain(&r.request_name)],
        vec![
            plain("Método y URL"),
            plain(&format!("{} {}", r.method, r.url)),
        ],
        vec![
            plain("Entorno"),
            plain(if r.environment.is_empty() {
                "Sin entorno"
            } else {
                &r.environment
            }),
        ],
        vec![plain("Fecha de ejecución"), plain(&r.started_at)],
        vec![
            plain("Duración planificada / real"),
            plain(&format!("{} s / {:.1} s", cfg.duration_s, r.elapsed_s)),
        ],
        vec![
            plain("TPS objetivo"),
            plain(&format!("{} transacciones por segundo", cfg.target_tps)),
        ],
        vec![
            plain("Rampa de subida"),
            plain(&format!(
                "{} s (de 0 a {} TPS)",
                cfg.ramp_up_s, cfg.target_tps
            )),
        ],
        vec![
            plain("Concurrencia máxima"),
            plain(&format!("{} conexiones simultáneas", cfg.max_concurrency)),
        ],
        vec![
            plain("Timeout por request"),
            plain(&format!("{} s", cfg.timeout_s)),
        ],
        vec![plain("Códigos de éxito"), plain(&success)],
        vec![
            plain("Modelo de carga"),
            plain("Abierto: ritmo constante de llegada, independiente de la latencia"),
        ],
        vec![plain("Equipo generador"), plain(&r.client)],
    ];
    w.table(
        &["Parámetro", "Valor"],
        &rows,
        &[0.32, 0.68],
        &[Align::Left, Align::Left],
    );

    // ---------- 2. Criterios ----------
    w.heading("2. Criterios de aceptación");
    let rows: Vec<Vec<(String, Rgb3)>> = r
        .criteria
        .iter()
        .map(|c| {
            vec![
                plain(&c.name),
                plain(&c.expected),
                plain(&c.actual),
                if c.passed {
                    ("CUMPLE".to_string(), GREEN)
                } else {
                    ("NO CUMPLE".to_string(), RED)
                },
            ]
        })
        .collect();
    if rows.is_empty() {
        w.paragraph("No se definieron criterios de aceptación.", 9.5, MUTED);
    } else {
        w.table(
            &["Criterio", "Objetivo", "Resultado", "Estado"],
            &rows,
            &[0.32, 0.28, 0.24, 0.16],
            &[Align::Left, Align::Left, Align::Left, Align::Left],
        );
    }
    w.paragraph(
        "Las latencias y las TPS de los criterios se miden en la fase estable (después de la rampa). La tasa de error incluye los requests que no se pudieron enviar por falta de conexiones.",
        8.5,
        MUTED,
    );

    // ---------- 3. Resumen ----------
    w.heading("3. Resumen de resultados");
    let pct = |a: u64, b: u64| {
        if b == 0 {
            0.0
        } else {
            a as f64 * 100.0 / b as f64
        }
    };
    let rows = vec![
        vec![
            plain("Requests planificados"),
            plain(&num(r.expected_total)),
        ],
        vec![plain("Requests enviados"), plain(&num(r.sent))],
        vec![
            plain("Exitosos"),
            (
                format!("{} ({:.2}%)", num(r.ok), pct(r.ok, r.sent)),
                if r.ok == r.sent { GREEN } else { INK },
            ),
        ],
        vec![
            plain("Fallidos"),
            (
                format!("{} ({:.2}%)", num(r.failed), pct(r.failed, r.sent)),
                if r.failed > 0 { RED } else { INK },
            ),
        ],
        vec![
            plain("No enviados (conexiones ocupadas)"),
            (num(r.skipped), if r.skipped > 0 { RED } else { INK }),
        ],
        vec![
            plain("TPS medias (toda la prueba)"),
            plain(&format!("{:.2}", r.avg_tps)),
        ],
        vec![
            plain("TPS en fase estable (enviadas / exitosas)"),
            plain(&format!("{:.2} / {:.2}", r.steady_tps, r.steady_ok_tps)),
        ],
        vec![
            plain("TPS máximas en un segundo"),
            plain(&format!("{:.0}", r.max_tps_1s)),
        ],
        vec![
            plain("Datos recibidos"),
            plain(&format!(
                "{} ({:.1} KB/s)",
                size(r.bytes),
                r.throughput_kb_s
            )),
        ],
        vec![
            plain("Concurrencia máxima usada (media por segundo)"),
            plain(&format!(
                "{:.1} de {}",
                r.max_concurrency_used, cfg.max_concurrency
            )),
        ],
        vec![
            plain("Espera por conexión libre (p95)"),
            plain(&ms(r.queue.p95)),
        ],
    ];
    w.table(
        &["Métrica", "Valor"],
        &rows,
        &[0.6, 0.4],
        &[Align::Left, Align::Right],
    );

    // ---------- 4. Latencia ----------
    w.heading("4. Tiempos de respuesta");
    let lat_row = |name: &str, p: &Percentiles| -> Vec<(String, Rgb3)> {
        vec![
            plain(name),
            plain(&ms(p.min)),
            plain(&ms(p.avg)),
            plain(&ms(p.p50)),
            plain(&ms(p.p90)),
            plain(&ms(p.p95)),
            plain(&ms(p.p99)),
            plain(&ms(p.max)),
            plain(&ms(p.std_dev)),
        ]
    };
    w.table(
        &[
            "Fase", "Mín", "Media", "p50", "p90", "p95", "p99", "Máx", "Desv.",
        ],
        &[
            lat_row("Fase estable", &r.steady_latency),
            lat_row("Toda la prueba", &r.latency),
        ],
        &[0.18, 0.1, 0.1, 0.1, 0.1, 0.11, 0.11, 0.1, 0.1],
        &[
            Align::Left,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
        ],
    );
    w.paragraph(
        "p95 = el 95% de los requests respondió en ese tiempo o menos. Es la métrica habitual para acuerdos de nivel de servicio porque refleja la experiencia de casi todos los usuarios sin depender de casos aislados.",
        8.5,
        MUTED,
    );

    // ---------- 5. Gráficas ----------
    w.heading("5. Gráficas");
    let x_max = r.elapsed_s as f32;
    let at = |s: usize| s as f32 + 0.5;
    let full = r
        .per_second
        .iter()
        .filter(|s| (s.second as f64) < r.elapsed_s.floor().max(1.0));
    let secs: Vec<_> = full.collect();
    w.line_chart(
        "Transacciones por segundo",
        "TPS",
        x_max,
        &[
            (
                "Objetivo",
                MUTED,
                true,
                secs.iter()
                    .map(|s| (at(s.second), s.target_tps as f32))
                    .collect(),
            ),
            (
                "Enviadas",
                BLUE,
                false,
                secs.iter().map(|s| (at(s.second), s.sent as f32)).collect(),
            ),
            (
                "Exitosas",
                GREEN,
                false,
                secs.iter().map(|s| (at(s.second), s.ok as f32)).collect(),
            ),
        ],
    );
    let lat_pts = |f: fn(&crate::perf::SecondStats) -> f64| -> Vec<(f32, f32)> {
        secs.iter()
            .filter(|s| s.p50 > 0.0)
            .map(|s| (at(s.second), f(s) as f32))
            .collect()
    };
    let mut lat_series = vec![
        ("p50", GREEN, false, lat_pts(|s| s.p50)),
        ("p95", ORANGE, false, lat_pts(|s| s.p95)),
        ("p99", RED, false, lat_pts(|s| s.p99)),
    ];
    let top = secs.iter().map(|s| s.p99).fold(0.0, f64::max);
    // Si el límite queda muy por encima, se omite para no aplastar las líneas.
    if cfg.max_p95_ms > 0.0 && cfg.max_p95_ms <= top * 3.0 {
        lat_series.push((
            "Límite p95",
            MUTED,
            true,
            vec![(0.0, cfg.max_p95_ms as f32), (x_max, cfg.max_p95_ms as f32)],
        ));
    }
    w.line_chart("Tiempo de respuesta por segundo", "ms", x_max, &lat_series);
    w.line_chart(
        "Errores por segundo",
        "requests",
        x_max,
        &[
            (
                "Fallidos",
                RED,
                false,
                secs.iter()
                    .map(|s| (at(s.second), s.errors as f32))
                    .collect(),
            ),
            (
                "No enviados",
                ORANGE,
                false,
                secs.iter()
                    .map(|s| (at(s.second), s.skipped as f32))
                    .collect(),
            ),
        ],
    );
    w.line_chart(
        "Conexiones ocupadas (media por segundo)",
        "conexiones",
        x_max,
        &[
            (
                "En uso",
                PURPLE,
                false,
                secs.iter()
                    .map(|s| (at(s.second), s.concurrency as f32))
                    .collect(),
            ),
            (
                "Máximo configurado",
                MUTED,
                true,
                vec![
                    (0.0, cfg.max_concurrency as f32),
                    (x_max, cfg.max_concurrency as f32),
                ],
            ),
        ],
    );
    if !r.histogram.is_empty() {
        w.histogram(
            "Distribución de los tiempos de respuesta (ms)",
            &r.histogram,
        );
    }

    // ---------- 6. Evolución ----------
    w.heading("6. Evolución por tramos");
    let rows: Vec<Vec<(String, Rgb3)>> = r
        .segments
        .iter()
        .map(|s| {
            vec![
                plain(&format!("{} - {} s", s.from_s, s.to_s)),
                plain(&format!("{:.1}", s.target_tps)),
                plain(&format!("{:.1}", s.tps)),
                plain(&ms(s.p50)),
                (
                    ms(s.p95),
                    if cfg.max_p95_ms > 0.0 && s.p95 > cfg.max_p95_ms {
                        RED
                    } else {
                        INK
                    },
                ),
                (
                    format!("{:.2}%", s.error_pct),
                    if s.error_pct > cfg.max_error_pct {
                        RED
                    } else {
                        INK
                    },
                ),
            ]
        })
        .collect();
    w.table(
        &[
            "Tramo",
            "TPS objetivo",
            "TPS reales",
            "p50",
            "p95",
            "Errores",
        ],
        &rows,
        &[0.2, 0.16, 0.16, 0.16, 0.16, 0.16],
        &[
            Align::Left,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
            Align::Right,
        ],
    );

    // ---------- 7. Códigos y errores ----------
    w.heading("7. Códigos de respuesta y errores");
    let answered: u64 = r.statuses.iter().map(|s| s.1).sum();
    let rows: Vec<Vec<(String, Rgb3)>> = r
        .statuses
        .iter()
        .map(|(code, n)| {
            let ok = code.parse::<u16>().is_ok_and(|c| (200..400).contains(&c));
            vec![
                (format!("HTTP {code}"), if ok { GREEN } else { RED }),
                plain(&num(*n)),
                plain(&format!("{:.2}%", pct(*n, answered))),
            ]
        })
        .collect();
    if rows.is_empty() {
        w.paragraph("Ningún request obtuvo respuesta HTTP.", 9.5, MUTED);
    } else {
        w.table(
            &["Código", "Cantidad", "Porcentaje"],
            &rows,
            &[0.5, 0.25, 0.25],
            &[Align::Left, Align::Right, Align::Right],
        );
    }
    if r.errors.is_empty() {
        w.paragraph("Sin errores.", 9.5, GREEN);
    } else {
        let rows: Vec<Vec<(String, Rgb3)>> = r
            .errors
            .iter()
            .take(15)
            .map(|(e, n)| vec![plain(e), plain(&num(*n))])
            .collect();
        w.table(
            &["Error", "Cantidad"],
            &rows,
            &[0.8, 0.2],
            &[Align::Left, Align::Right],
        );
    }

    // ---------- 8. Análisis ----------
    w.heading("8. Análisis");
    for f in &r.findings {
        w.bullet(f, BLUE);
    }
    w.heading("9. Recomendaciones");
    for rec in &r.recommendations {
        w.bullet(rec, ACCENT);
    }

    // ---------- 10. Glosario ----------
    w.heading("10. Glosario");
    for (term, def) in [
        (
            "TPS",
            "Transacciones (requests) por segundo que se envían o se completan.",
        ),
        (
            "Rampa",
            "Tiempo en que la carga sube de 0 a las TPS objetivo, para calentar el servicio y ver cómo responde al aumento.",
        ),
        (
            "Fase estable",
            "Parte de la prueba después de la rampa, con la carga completa. Es la que se usa para evaluar los criterios.",
        ),
        (
            "p50 / p95 / p99",
            "Percentiles: tiempo por debajo del cual responde el 50%, 95% o 99% de los requests.",
        ),
        (
            "Concurrencia",
            "Requests en curso al mismo tiempo. Por la ley de Little, concurrencia = TPS x latencia media (en segundos).",
        ),
        (
            "No enviados",
            "Requests que tocaba enviar pero no había conexiones libres: el servicio responde más despacio de lo que llega la carga.",
        ),
    ] {
        w.bullet(&format!("{term}: {def}"), MUTED);
    }

    w.doc.save_to_bytes().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf::{PerfConfig, ReportInput, Sample, build_report};

    #[test]
    fn genera_un_pdf_valido() {
        let cfg = PerfConfig {
            duration_s: 30,
            target_tps: 20.0,
            ramp_up_s: 10,
            ..Default::default()
        };
        let mut samples = vec![];
        let mut t = 0.0;
        while t < 30_000.0 {
            let lat = 40.0 + (t / 300.0) % 60.0;
            samples.push(Sample {
                start_ms: t,
                latency_ms: lat,
                queue_ms: 0.0,
                status: Some(if t as u64 % 97 == 0 { 503 } else { 200 }),
                bytes: 512,
                error: None,
            });
            t += 50.0;
        }
        let r = build_report(&ReportInput {
            config: &cfg,
            samples: &samples,
            skipped: &[(15_000.0, 3)],
            elapsed_s: 30.0,
            cancelled: false,
            request_name: "Consulta de saldo — cuentas ñandú",
            method: "GET",
            url: "https://api.ejemplo.com/v1/cuentas/123/saldo?incluir=movimientos",
            environment: "Pruebas",
            started_at: "11/12/2026 16:00:00",
        });
        let pdf = performance_report(&r).unwrap();
        assert!(pdf.starts_with(b"%PDF"));
        assert!(pdf.len() > 10_000);
        if let Ok(path) = std::env::var("OLLOVIEW_PDF_DEMO") {
            std::fs::write(path, &pdf).unwrap();
        }
    }
}
