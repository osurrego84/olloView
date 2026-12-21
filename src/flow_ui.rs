//! Flujos automatizados: lista en la barra lateral, editor de pasos y variables, y la
//! ejecución en vista isométrica con las respuestas de cada paso.
//! Es un submódulo de `app` para reutilizar sus tablas, editores y colores.

use super::*;
use crate::flow::{self, FlowHandle, FlowMsg, StepResult};
use std::sync::Arc;

const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const ICON: &str = "\u{E6EC}";
/// Ancho de la lista de pasos.
const LIST_W: f32 = 270.0;

#[derive(Default, PartialEq, Clone, Copy)]
enum FlowTab {
    #[default]
    Steps,
    Variables,
    Run,
}

#[derive(Default, PartialEq, Clone, Copy)]
enum StepTab {
    #[default]
    Body,
    Headers,
    Auth,
    Tests,
    Scripts,
}

#[derive(Default, PartialEq, Clone, Copy)]
enum RespTab {
    #[default]
    Body,
    Headers,
    Tests,
    Saved,
    Console,
}

#[derive(Clone, Copy, PartialEq)]
enum StepState {
    Pending,
    Running,
    /// Posición en `results`.
    Done(usize),
    Skipped,
}

/// Una ejecución (en curso o terminada) de un flujo.
struct FlowRun {
    flow: u64,
    /// Número de ejecución (para la caché del body).
    seq: u64,
    /// Ya se avisó con una tarjeta que terminó.
    notified: bool,
    /// (método, nombre) de cada paso al empezar.
    steps: Vec<(String, String)>,
    state: Vec<StepState>,
    results: Vec<StepResult>,
    handle: Option<FlowHandle>,
    /// Paso elegido (posición en el flujo).
    selected: Option<usize>,
    vars: Vec<KeyValue>,
    /// Some(cancelado) al terminar.
    finished: Option<bool>,
    started: Instant,
    took: Option<Duration>,
}

/// Body de la respuesta ya formateado (para no recalcularlo en cada cuadro).
struct BodyCache {
    key: (u64, usize, bool),
    galley: Arc<egui::Galley>,
}

#[derive(Default)]
pub struct FlowUi {
    sel: Option<u64>,
    step: Option<u64>,
    tab: FlowTab,
    step_tab: StepTab,
    resp_tab: RespTab,
    runs: Vec<FlowRun>,
    seq: u64,
    cache: Option<BodyCache>,
    save_at: Option<Instant>,
}

enum Act {
    NewFlow,
    Duplicate(u64),
    Select(u64),
    Delete(u64),
    Run(u64),
    Stop(u64),
    NewStep,
    NewBrowserStep,
    AddFrom(u64, u64),
    /// Mover un flujo a una carpeta ("" = sin carpeta).
    MoveToFolder(u64, String),
    DuplicateStep(u64),
    DeleteStep(u64),
    Move(u64, isize),
}

/// Variables usadas con {{nombre}} en un texto (sin las de la bóveda ni las dinámicas).
fn referenced(text: &str, out: &mut Vec<String>) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let name = after[..end].trim();
        if !name.is_empty() && !name.starts_with("vault:") && !name.starts_with('$') && !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
}

fn step_texts(r: &Request) -> Vec<&str> {
    let mut v = vec![r.url.as_str(), r.body.as_str()];
    v.extend(r.headers.iter().map(|h| h.value.as_str()));
    v.extend(r.urlencoded.iter().map(|h| h.value.as_str()));
    v
}

fn state_color(dark: bool, state: StepState, result: Option<&StepResult>) -> Color32 {
    match state {
        StepState::Pending => {
            if dark {
                Color32::from_rgb(78, 76, 72)
            } else {
                Color32::from_rgb(214, 212, 206)
            }
        }
        StepState::Skipped => {
            if dark {
                Color32::from_rgb(52, 51, 49)
            } else {
                Color32::from_rgb(236, 234, 230)
            }
        }
        StepState::Running => YELLOW,
        StepState::Done(_) => {
            if result.is_some_and(|r| r.passed()) {
                Color32::from_rgb(56, 168, 96)
            } else {
                Color32::from_rgb(226, 88, 74)
            }
        }
    }
}

fn shade(c: Color32, f: f32) -> Color32 {
    Color32::from_rgb((c.r() as f32 * f) as u8, (c.g() as f32 * f) as u8, (c.b() as f32 * f) as u8)
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max - 1).collect::<String>())
    } else {
        s.to_string()
    }
}

impl OlloViewApp {
    /// Cada cuadro: mensajes de las ejecuciones y guardado diferido.
    pub(super) fn flows_tick(&mut self) {
        for run in &mut self.flows.runs {
            let Some(h) = &run.handle else { continue };
            let mut done = false;
            while let Ok(msg) = h.rx.try_recv() {
                match msg {
                    FlowMsg::Running(i) => {
                        if let Some(s) = run.state.get_mut(i) {
                            *s = StepState::Running;
                        }
                    }
                    FlowMsg::Done(r) => {
                        let i = r.index;
                        run.results.push(r);
                        if let Some(s) = run.state.get_mut(i) {
                            *s = StepState::Done(run.results.len() - 1);
                        }
                        run.selected = Some(i);
                    }
                    FlowMsg::Skipped(i) => {
                        if let Some(s) = run.state.get_mut(i) {
                            *s = StepState::Skipped;
                        }
                    }
                    FlowMsg::Finished { cancelled, vars } => {
                        run.vars = vars;
                        run.finished = Some(cancelled);
                        run.took = Some(run.started.elapsed());
                        done = true;
                    }
                }
            }
            if done {
                run.handle = None;
            }
        }
        // Avisos al terminar (fuera del préstamo de `runs`).
        let finished: Vec<(usize, usize, bool)> = self
            .flows
            .runs
            .iter_mut()
            .filter(|r| r.finished.is_some() && !r.notified)
            .map(|r| {
                r.notified = true;
                let ok = r.results.iter().filter(|x| x.passed()).count();
                (ok, r.results.len(), r.finished == Some(true))
            })
            .collect();
        for (ok, total, cancelled) in finished {
            if cancelled {
                self.notify(false, "Flujo detenido", format!("{ok} de {total} pasos ejecutados bien."));
            } else if ok == total {
                self.notify(true, "Flujo terminado", format!("Los {total} pasos respondieron bien."));
            } else {
                self.notify(false, "Flujo con errores", format!("{} de {total} pasos fallaron. Elige un paso para ver su respuesta.", total - ok));
            }
        }
        if self.flows.save_at.is_some_and(|t| t.elapsed() > Duration::from_millis(800)) {
            self.flows.save_at = None;
            self.persist();
        }
    }

    /// Guarda ya los cambios pendientes de los flujos (Ctrl+S). true si había alguno.
    pub(super) fn flows_save_now(&mut self) -> bool {
        self.flows.save_at.take().is_some()
    }

    // ---------- Barra lateral ----------

    pub(super) fn flows_list(&mut self, ui: &mut egui::Ui) {
        let mut acts = vec![];
        ui.horizontal(|ui| {
            if ui.button("\u{E3D4} Nuevo flujo").clicked() {
                acts.push(Act::NewFlow);
            }
        });
        ui.add(egui::Label::new(RichText::new("Varios requests en orden, con variables propias.").weak()).wrap());
        ui.add_space(4.0);
        let filter = self.filter.trim().to_lowercase();
        egui::ScrollArea::vertical().id_salt("flows-list").show(ui, |ui| {
            if self.store.flows.is_empty() {
                ui.add_space(8.0);
                ui.weak("Aún no hay flujos. Pulsa «+ Nuevo» para encadenar requests: por ejemplo, un login que guarda el token y los requests que lo usan.");
            }
            // Carpetas (en orden alfabético) y luego los flujos sin carpeta.
            let mut folders: Vec<String> = self.store.flows.iter().map(|f| f.folder.trim().to_string()).filter(|s| !s.is_empty()).collect();
            folders.sort_by_key(|s| s.to_lowercase());
            folders.dedup();
            let visible = |f: &Flow| filter.is_empty() || f.name.to_lowercase().contains(&filter) || f.folder.to_lowercase().contains(&filter);
            for folder in &folders {
                let n = self.store.flows.iter().filter(|f| f.folder.trim() == folder && visible(f)).count();
                if n == 0 {
                    continue;
                }
                let has_sel = self.flows.sel.is_some_and(|id| self.store.flows.iter().any(|f| f.id == id && f.folder.trim() == folder));
                egui::CollapsingHeader::new(RichText::new(format!("\u{E24A}  {folder}  ({n})")).strong())
                    .id_salt(("flow-folder", folder))
                    .default_open(true)
                    .open(if !filter.is_empty() || has_sel { Some(true) } else { None })
                    .show(ui, |ui| {
                        for f in self.store.flows.iter().filter(|f| f.folder.trim() == folder && visible(f)) {
                            self.flow_row(ui, f, &folders, &mut acts);
                        }
                    });
            }
            for f in self.store.flows.iter().filter(|f| f.folder.trim().is_empty() && visible(f)) {
                self.flow_row(ui, f, &folders, &mut acts);
            }
        });
        let ctx = ui.ctx().clone();
        self.flow_acts(acts, &ctx);
    }

    /// Una fila de la lista de flujos, con su menú contextual.
    fn flow_row(&self, ui: &mut egui::Ui, f: &Flow, folders: &[String], acts: &mut Vec<Act>) {
        let sel = self.flows.sel == Some(f.id);
        let running = self.flows.runs.iter().any(|r| r.flow == f.id && r.handle.is_some());
        let color = if sel { INK } else { ui.visuals().text_color() };
        let mut job = LayoutJob::default();
        let body = TextStyle::Body.resolve(ui.style());
        job.append(&format!("{ICON}  {}", f.name), 0.0, egui::TextFormat::simple(body, color));
        let small = TextStyle::Small.resolve(ui.style());
        let extra = if running { "  · ejecutando…".to_string() } else { format!("  · {} pasos", f.steps.len()) };
        job.append(&extra, 0.0, egui::TextFormat::simple(small, if sel { INK } else { ui.visuals().weak_text_color() }));
        let r = ui.add(egui::Button::selectable(sel, job).truncate());
        if r.clicked() {
            acts.push(Act::Select(f.id));
        }
        r.context_menu(|ui| {
            if ui.button("\u{E3D0} Ejecutar").clicked() {
                acts.push(Act::Run(f.id));
                ui.close();
            }
            if ui.button("\u{E1CA} Duplicar").clicked() {
                acts.push(Act::Duplicate(f.id));
                ui.close();
            }
            ui.menu_button("\u{E24A} Mover a carpeta", |ui| {
                for folder in folders.iter().filter(|x| x.as_str() != f.folder.trim()) {
                    if ui.button(format!("\u{E24A} {folder}")).clicked() {
                        acts.push(Act::MoveToFolder(f.id, folder.clone()));
                        ui.close();
                    }
                }
                if !f.folder.trim().is_empty() && ui.button("Sin carpeta").clicked() {
                    acts.push(Act::MoveToFolder(f.id, String::new()));
                    ui.close();
                }
                ui.separator();
                ui.weak("Para una carpeta nueva, escribe su nombre");
                ui.weak("en «Carpeta» al abrir el flujo.");
            });
            if ui.button("\u{E4A6} Eliminar").clicked() {
                acts.push(Act::Delete(f.id));
                ui.close();
            }
        });
    }

    fn flow_acts(&mut self, acts: Vec<Act>, ctx: &egui::Context) {
        for a in acts {
            match a {
                Act::NewFlow => {
                    let id = self.store.new_id();
                    let n = self.store.flows.len() + 1;
                    let mut f = Flow::new(id, format!("Flujo {n}"));
                    // Se crea en la carpeta del flujo abierto.
                    f.folder = self.flows.sel.and_then(|s| self.store.flows.iter().find(|x| x.id == s)).map(|x| x.folder.clone()).unwrap_or_default();
                    self.store.flows.push(f);
                    self.flows.sel = Some(id);
                    self.flows.step = None;
                    self.flows.tab = FlowTab::Steps;
                    self.persist();
                }
                Act::Duplicate(id) => {
                    let Some(mut f) = self.store.flows.iter().find(|f| f.id == id).cloned() else { continue };
                    f.id = self.store.new_id();
                    f.name = format!("{} (copia)", f.name);
                    for s in &mut f.steps {
                        s.id = self.store.new_id();
                    }
                    self.flows.sel = Some(f.id);
                    self.flows.step = f.steps.first().map(|s| s.id);
                    self.store.flows.push(f);
                    self.persist();
                }
                Act::Delete(id) => {
                    let name = self.store.flows.iter().find(|f| f.id == id).map(|f| f.name.clone()).unwrap_or_default();
                    self.dialog = Some(Dialog::Confirm {
                        message: format!("¿Eliminar el flujo «{name}» con todos sus pasos?"),
                        action: ConfirmAction::DeleteFlow(id),
                    });
                }
                Act::Run(id) => self.run_flow(id, ctx),
                Act::Select(id) => {
                    self.flows.sel = Some(id);
                    self.flows.step = self.store.flows.iter().find(|f| f.id == id).and_then(|f| f.steps.first()).map(|s| s.id);
                }
                Act::MoveToFolder(id, folder) => {
                    if let Some(f) = self.store.flows.iter_mut().find(|f| f.id == id) {
                        f.folder = folder;
                    }
                    self.persist();
                }
                Act::Stop(id) => {
                    for r in self.flows.runs.iter().filter(|r| r.flow == id) {
                        if let Some(h) = &r.handle {
                            h.cancel();
                        }
                    }
                }
                Act::NewStep | Act::NewBrowserStep | Act::AddFrom(..) | Act::DuplicateStep(_) | Act::DeleteStep(_) | Act::Move(..) => {
                    let Some(fid) = self.flows.sel else { continue };
                    let new_id = self.store.new_id();
                    let source = match &a {
                        Act::AddFrom(c, r) => self.store.request(*c, *r).cloned().map(|r| (Some(*c), r)),
                        _ => None,
                    };
                    let Some(flow) = self.store.flows.iter_mut().find(|f| f.id == fid) else { continue };
                    let pos = self.flows.step.and_then(|s| flow.steps.iter().position(|x| x.id == s));
                    match a {
                        Act::NewStep => {
                            let mut r = Request::new(new_id, format!("Paso {}", flow.steps.len() + 1));
                            r.body_mode = BodyMode::Raw;
                            r.raw_type = RawType::Json;
                            flow.steps.push(FlowStep { id: new_id, enabled: true, request: r, collection: None, kind: StepKind::Request, browser: String::new() });
                            self.flows.step = Some(new_id);
                        }
                        Act::NewBrowserStep => {
                            let r = Request::new(new_id, "Abrir en el navegador");
                            // Por defecto, el primer navegador instalado (o el predeterminado).
                            let browser = crate::browser::installed().get(1).map(|b| b.id.to_string()).unwrap_or_default();
                            flow.steps.push(FlowStep { id: new_id, enabled: true, request: r, collection: None, kind: StepKind::Browser, browser });
                            self.flows.step = Some(new_id);
                        }
                        Act::AddFrom(..) => {
                            let Some((col, mut r)) = source else { continue };
                            r.id = new_id;
                            flow.steps.push(FlowStep { id: new_id, enabled: true, request: r, collection: col, kind: StepKind::Request, browser: String::new() });
                            self.flows.step = Some(new_id);
                        }
                        Act::DuplicateStep(sid) => {
                            let Some(i) = flow.steps.iter().position(|s| s.id == sid) else { continue };
                            let mut s = flow.steps[i].clone();
                            s.id = new_id;
                            s.request.id = new_id;
                            s.request.name = format!("{} (copia)", s.request.name);
                            flow.steps.insert(i + 1, s);
                            self.flows.step = Some(new_id);
                        }
                        Act::DeleteStep(sid) => {
                            flow.steps.retain(|s| s.id != sid);
                            if self.flows.step == Some(sid) {
                                self.flows.step = pos.and_then(|p| flow.steps.get(p.min(flow.steps.len().saturating_sub(1)))).map(|s| s.id);
                            }
                        }
                        Act::Move(sid, d) => {
                            let Some(i) = flow.steps.iter().position(|s| s.id == sid) else { continue };
                            let j = i as isize + d;
                            if j >= 0 && (j as usize) < flow.steps.len() {
                                flow.steps.swap(i, j as usize);
                            }
                        }
                        _ => {}
                    }
                    self.persist();
                }
            }
        }
    }

    pub(super) fn delete_flow(&mut self, id: u64) {
        self.store.flows.retain(|f| f.id != id);
        self.flows.runs.retain(|r| r.flow != id || r.handle.is_some());
        if self.flows.sel == Some(id) {
            self.flows.sel = None;
            self.flows.step = None;
        }
        self.persist();
    }

    fn run_flow(&mut self, id: u64, ctx: &egui::Context) {
        if self.flows.runs.iter().any(|r| r.flow == id && r.handle.is_some()) {
            return;
        }
        let Some(flow) = self.store.flows.iter().find(|f| f.id == id).cloned() else { return };
        if !flow.steps.iter().any(|s| s.enabled) {
            self.notify(false, "El flujo no tiene pasos", "Añade al menos un paso activo para ejecutarlo.");
            return;
        }
        self.flows.seq += 1;
        let c = ctx.clone();
        let handle = flow::start(&self.store, flow.clone(), http::send, move || c.request_repaint());
        self.flows.runs.retain(|r| r.flow != id);
        self.flows.runs.push(FlowRun {
            flow: id,
            seq: self.flows.seq,
            notified: false,
            steps: flow.steps.iter().map(|s| (if s.kind == StepKind::Browser { "WEB".to_string() } else { s.request.method.clone() }, s.request.name.clone())).collect(),
            state: vec![StepState::Pending; flow.steps.len()],
            results: vec![],
            handle: Some(handle),
            selected: None,
            vars: vec![],
            finished: None,
            started: Instant::now(),
            took: None,
        });
        self.flows.sel = Some(id);
        self.flows.tab = FlowTab::Run;
        self.flows.cache = None;
    }

    // ---------- Área central ----------

    pub(super) fn flow_workspace(&mut self, ui: &mut egui::Ui) {
        let Some(fid) = self.flows.sel.filter(|id| self.store.flows.iter().any(|f| f.id == *id)) else {
            self.flows_welcome(ui);
            return;
        };
        let ctx = ui.ctx().clone();
        let mut acts = vec![];
        let idx = self.store.flows.iter().position(|f| f.id == fid).unwrap_or(0);
        let mut flow = self.store.flows[idx].clone();
        let mut changed = false;
        let running = self.flows.runs.iter().any(|r| r.flow == fid && r.handle.is_some());

        // ----- Cabecera -----
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(ICON).size(20.0).color(accent_ink(ui.visuals().dark_mode)));
            changed |= ui
                .add(TextEdit::singleline(&mut flow.name).font(TextStyle::Heading).desired_width(260.0).hint_text("Nombre del flujo"))
                .changed();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("\u{E4A6}").on_hover_text("Eliminar flujo").clicked() {
                    acts.push(Act::Delete(fid));
                }
                if running {
                    if ui.button("\u{E46C} Detener").clicked() {
                        acts.push(Act::Stop(fid));
                    }
                    ui.spinner();
                } else if ui.add(primary_button("\u{E3D0} Ejecutar flujo")).on_hover_text("Ejecuta los pasos activos en orden").clicked() {
                    acts.push(Act::Run(fid));
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .add(TextEdit::singleline(&mut flow.description).hint_text("Para qué sirve este flujo (opcional)").desired_width((ui.available_width() * 0.36).clamp(160.0, 420.0)))
                .changed();
            ui.label("\u{E24A}").on_hover_text("Carpeta");
            changed |= ui
                .add(TextEdit::singleline(&mut flow.folder).hint_text("Carpeta").desired_width(110.0))
                .on_hover_text("Carpeta donde se agrupa en la barra lateral. Escribe un nombre nuevo para crearla.")
                .changed();
            let folders: Vec<String> = {
                let mut v: Vec<String> = self.store.flows.iter().map(|f| f.folder.trim().to_string()).filter(|s| !s.is_empty()).collect();
                v.sort_by_key(|s| s.to_lowercase());
                v.dedup();
                v
            };
            if !folders.is_empty() {
                ui.menu_button("\u{E136}", |ui| {
                    for f in &folders {
                        if ui.button(format!("\u{E24A} {f}")).clicked() {
                            flow.folder = f.clone();
                            changed = true;
                            ui.close();
                        }
                    }
                    if ui.button("Sin carpeta").clicked() {
                        flow.folder.clear();
                        changed = true;
                        ui.close();
                    }
                })
                .response
                .on_hover_text("Elegir una carpeta existente");
            }
            changed |= ui.checkbox(&mut flow.stop_on_error, "Detener si un paso falla").on_hover_text("Un paso falla si no hay respuesta, si falla un test o, si no tiene tests, si responde 400 o más").changed();
            ui.weak("Espera entre pasos");
            changed |= ui.add(egui::DragValue::new(&mut flow.delay_ms).range(0..=60_000).suffix(" ms").speed(10.0)).changed();
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let pill = |ui: &mut egui::Ui, on: bool, text: String| {
                let t = RichText::new(text).strong();
                ui.add(egui::Button::selectable(on, if on { t.color(INK) } else { t }))
            };
            let n_vars = flow.variables.iter().filter(|v| !v.key.trim().is_empty()).count();
            for (tab, text) in [
                (FlowTab::Steps, format!("Pasos ({})", flow.steps.len())),
                (FlowTab::Variables, format!("Variables ({n_vars})")),
                (FlowTab::Run, "\u{E3D0} Ejecución".to_string()),
            ] {
                if pill(ui, self.flows.tab == tab, text).clicked() {
                    self.flows.tab = tab;
                }
            }
        });
        ui.separator();

        match self.flows.tab {
            FlowTab::Steps => changed |= self.steps_view(ui, &mut flow, &mut acts),
            FlowTab::Variables => changed |= self.variables_view(ui, &mut flow),
            FlowTab::Run => self.run_view(ui, &flow),
        }

        if changed && self.store.flows.get(idx).is_some_and(|f| f.id == fid) {
            self.store.flows[idx] = flow;
            self.flows.save_at = Some(Instant::now());
        }
        self.flow_acts(acts, &ctx);
    }

    fn flows_welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(RichText::new(ICON).size(40.0).color(accent_ink(ui.visuals().dark_mode)));
            ui.heading(RichText::new("Flujos automatizados").size(26.0));
            ui.add_space(6.0);
            ui.weak("Encadena requests: cada paso puede guardar datos de su respuesta (un token, un id…)");
            ui.weak("en variables del flujo y los siguientes los usan con {{nombre}}.");
            ui.add_space(14.0);
            if ui.add(primary_button("\u{E3D4} Crear flujo")).clicked() {
                let ctx = ui.ctx().clone();
                self.flow_acts(vec![Act::NewFlow], &ctx);
            }
        });
    }

    // ----- Pasos -----

    fn steps_view(&mut self, ui: &mut egui::Ui, flow: &mut Flow, acts: &mut Vec<Act>) -> bool {
        let mut changed = false;
        let dark = ui.visuals().dark_mode;
        let avail = ui.available_size();
        if self.flows.step.is_none_or(|s| !flow.steps.iter().any(|x| x.id == s)) {
            self.flows.step = flow.steps.first().map(|s| s.id);
        }
        ui.horizontal_top(|ui| {
            // Lista de pasos.
            ui.allocate_ui_with_layout(egui::vec2(LIST_W, avail.y), Layout::top_down(Align::Min), |ui| {
                ui.set_min_height(avail.y);
                ui.set_width(LIST_W);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("\u{E3D4} Paso").on_hover_text("Request nuevo en blanco").clicked() {
                        acts.push(Act::NewStep);
                    }
                    if ui.button("\u{E288} Navegador").on_hover_text("Paso que arma un enlace con los datos del flujo y te deja abrirlo en el navegador con un botón").clicked() {
                        acts.push(Act::NewBrowserStep);
                    }
                    ui.menu_button("\u{E24A} Desde colección", |ui| {
                        if self.store.collections.is_empty() {
                            ui.weak("No hay colecciones.");
                        }
                        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
                            for c in &self.store.collections {
                                ui.menu_button(format!("\u{E24A} {}", c.name), |ui| {
                                    if c.requests.is_empty() {
                                        ui.weak("Sin requests.");
                                    }
                                    for r in &c.requests {
                                        let label = if r.folder.is_empty() { format!("{}  {}", r.method, r.name) } else { format!("{}  {} / {}", r.method, r.folder, r.name) };
                                        if ui.button(label).clicked() {
                                            acts.push(Act::AddFrom(c.id, r.id));
                                            ui.close();
                                        }
                                    }
                                });
                            }
                        });
                    });
                });
                ui.weak("Se ejecutan de arriba abajo.");
                ui.separator();
                egui::ScrollArea::vertical().id_salt("flow-steps").show(ui, |ui| {
                    if flow.steps.is_empty() {
                        ui.weak("Sin pasos. Añade uno en blanco o cópialo de una colección.");
                    }
                    let n = flow.steps.len();
                    for (i, s) in flow.steps.iter_mut().enumerate() {
                        let sel = self.flows.step == Some(s.id);
                        ui.horizontal(|ui| {
                            changed |= ui.checkbox(&mut s.enabled, "").on_hover_text("Activo (los desactivados se saltan)").changed();
                            let mut job = LayoutJob::default();
                            let small = TextStyle::Small.resolve(ui.style());
                            let body = TextStyle::Body.resolve(ui.style());
                            let fg = if sel { INK } else { ui.visuals().text_color() };
                            job.append(&format!("{}. ", i + 1), 0.0, egui::TextFormat::simple(body.clone(), fg));
                            let m = if s.kind == StepKind::Browser { "WEB" } else if s.request.method == "DELETE" { "DEL" } else { s.request.method.as_str() };
                            let mc = if s.kind == StepKind::Browser { accent_ink(dark) } else { method_color(dark, &s.request.method) };
                            job.append(m, 0.0, egui::TextFormat::simple(small, if sel { INK } else { mc }));
                            job.append(&s.request.name, 6.0, egui::TextFormat::simple(body, fg));
                            let r = ui.scope(|ui| {
                                if !s.enabled {
                                    ui.multiply_opacity(0.45);
                                }
                                let w = (LIST_W - 96.0).max(60.0);
                                ui.allocate_ui_with_layout(egui::vec2(w, 22.0), Layout::left_to_right(Align::Center), |ui| {
                                    ui.set_width(w);
                                    ui.add(egui::Button::selectable(sel, job).truncate())
                                })
                                .inner
                            });
                            if r.inner.clicked() {
                                self.flows.step = Some(s.id);
                            }
                            r.inner.context_menu(|ui| {
                                if ui.button("\u{E1CA} Duplicar").clicked() {
                                    acts.push(Act::DuplicateStep(s.id));
                                    ui.close();
                                }
                                if ui.button("\u{E4A6} Eliminar").clicked() {
                                    acts.push(Act::DeleteStep(s.id));
                                    ui.close();
                                }
                            });
                            ui.add_enabled_ui(i > 0, |ui| {
                                if ui.small_button("\u{E08E}").on_hover_text("Subir").clicked() {
                                    acts.push(Act::Move(s.id, -1));
                                }
                            });
                            ui.add_enabled_ui(i + 1 < n, |ui| {
                                if ui.small_button("\u{E03E}").on_hover_text("Bajar").clicked() {
                                    acts.push(Act::Move(s.id, 1));
                                }
                            });
                        });
                    }
                });
            });
            ui.separator();
            // Editor del paso elegido.
            ui.vertical(|ui| {
                let Some(step) = self.flows.step.and_then(|id| flow.steps.iter_mut().find(|s| s.id == id)) else {
                    ui.add_space(20.0);
                    ui.weak("Elige un paso de la lista para editarlo.");
                    return;
                };
                changed |= self.step_editor(ui, step, acts);
            });
        });
        changed
    }

    fn step_editor(&mut self, ui: &mut egui::Ui, step: &mut FlowStep, acts: &mut Vec<Act>) -> bool {
        let mut changed = false;
        let sid = step.id;
        let col = step.collection.and_then(|c| self.store.collection(c));
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("\u{E4A6}").on_hover_text("Eliminar paso").clicked() {
                    acts.push(Act::DeleteStep(sid));
                }
                changed |= ui
                    .add(TextEdit::singleline(&mut step.request.name).desired_width(ui.available_width()).hint_text("Nombre del paso"))
                    .changed();
            });
        });
        let origin = match col {
            Some(c) => format!("Copiado de «{}»: hereda su auth y sus variables.", c.name),
            None if step.collection.is_some() => "La colección de origen ya no existe.".to_string(),
            None => "Paso propio del flujo.".to_string(),
        };
        if step.kind == StepKind::Browser {
            return changed | browser_step_editor(ui, step);
        }
        ui.add(egui::Label::new(RichText::new(origin).weak().small()).truncate());
        let r = &mut step.request;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("flow-method", sid))
                .width(92.0)
                .selected_text(RichText::new(&r.method).strong().color(method_color(ui.visuals().dark_mode, &r.method)))
                .show_ui(ui, |ui| {
                    for m in METHODS {
                        changed |= ui.selectable_value(&mut r.method, m.to_string(), m).changed();
                    }
                });
            changed |= ui
                .add(TextEdit::singleline(&mut r.url).font(TextStyle::Monospace).desired_width(f32::INFINITY).hint_text("{{base}}/api/recurso"))
                .changed();
        });
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            let n_h = r.headers.iter().filter(|h| !h.is_empty()).count();
            let n_t = r.tests.len() + r.extract.iter().filter(|e| !e.variable.trim().is_empty()).count();
            for (tab, text) in [
                (StepTab::Body, "Body".to_string()),
                (StepTab::Headers, format!("Headers ({n_h})")),
                (StepTab::Auth, "Auth".to_string()),
                (StepTab::Tests, format!("Tests y variables ({n_t})")),
                (StepTab::Scripts, "Scripts".to_string()),
            ] {
                let on = self.flows.step_tab == tab;
                let t = if on { RichText::new(text).color(INK) } else { RichText::new(text) };
                if ui.add(egui::Button::selectable(on, t)).clicked() {
                    self.flows.step_tab = tab;
                }
            }
        });
        ui.separator();
        match self.flows.step_tab {
            StepTab::Body => {
                ui.horizontal_wrapped(|ui| {
                    for m in BodyMode::ALL {
                        changed |= ui.radio_value(&mut r.body_mode, m, m.label()).changed();
                    }
                    if r.body_mode == BodyMode::Raw {
                        egui::ComboBox::from_id_salt(("flow-raw", sid)).width(100.0).selected_text(r.raw_type.label()).show_ui(ui, |ui| {
                            for t in RawType::ALL {
                                changed |= ui.selectable_value(&mut r.raw_type, t, t.label()).changed();
                            }
                        });
                    }
                });
                match r.body_mode {
                    BodyMode::None => {
                        ui.weak("Este paso no envía body.");
                    }
                    BodyMode::Raw => {
                        ui.add(egui::Label::new(RichText::new("Usa {{variable}} del flujo. Lo que va después de // es un comentario: no se envía.").weak()).wrap());
                        if matches!(r.method.as_str(), "GET" | "HEAD") && !r.body.trim().is_empty() {
                            ui.colored_label(ERROR_RED, "\u{E4E0} Con GET o HEAD el body no se envía.");
                        }
                        changed |= body_code_editor(ui, &mut r.body, r.raw_type);
                    }
                    BodyMode::UrlEncoded => changed |= kv_table(ui, &format!("flow-urlenc-{sid}"), &mut r.urlencoded),
                    BodyMode::FormData => changed |= form_table(ui, &mut r.form),
                }
            }
            StepTab::Headers => {
                ui.weak("Ejemplo: Authorization → Bearer {{token}} (el token lo guarda un paso anterior).");
                egui::ScrollArea::vertical().id_salt(("flow-headers", sid)).show(ui, |ui| {
                    changed |= kv_table(ui, &format!("flow-headers-{sid}"), &mut r.headers);
                });
            }
            StepTab::Auth => {
                let inherited = col.map(|c| c.auth.clone());
                changed |= auth_editor(ui, &format!("flow-auth-{sid}"), &mut r.auth, col.is_some(), inherited.as_ref());
            }
            StepTab::Tests => {
                egui::ScrollArea::vertical().id_salt(("flow-tests", sid)).show(ui, |ui| {
                    changed |= tests_editor(ui, &mut r.tests, &mut r.extract, true);
                });
            }
            StepTab::Scripts => {
                ui.weak("En un flujo, pm.environment son las variables del flujo.");
                changed |= scripts_editor(ui, &format!("flow-scripts-{sid}"), &mut r.pre_request, &mut r.post_response, &mut self.script_kind);
            }
        }
        changed
    }

    // ----- Variables -----

    fn variables_view(&mut self, ui: &mut egui::Ui, flow: &mut Flow) -> bool {
        ui.add_space(4.0);
        ui.strong("Variables del flujo");
        ui.weak("Valores iniciales de cada ejecución. Ganan a las del entorno, la colección y las globales, y un flujo nunca cambia esas.");
        ui.add_space(4.0);
        let changed = kv_table(ui, &format!("flow-vars-{}", flow.id), &mut flow.variables);

        // Qué variables usan los pasos y de dónde sale cada una.
        let mut used = vec![];
        for s in flow.steps.iter().filter(|s| s.enabled) {
            for t in step_texts(&s.request) {
                referenced(t, &mut used);
            }
        }
        ui.add_space(10.0);
        ui.strong("Usadas en los pasos");
        if used.is_empty() {
            ui.weak("Ningún paso usa {{variables}} todavía.");
            return changed;
        }
        let vars = prepare::Vars::for_store(&self.store, None);
        egui::Grid::new(("flow-used", flow.id)).num_columns(2).spacing([16.0, 4.0]).striped(true).show(ui, |ui| {
            for name in &used {
                ui.label(RichText::new(format!("{{{{{name}}}}}")).monospace());
                let defined = flow.variables.iter().any(|v| v.enabled && v.key.trim() == name);
                let saved_by = flow.steps.iter().position(|s| s.enabled && s.request.extract.iter().any(|e| e.enabled && e.variable.trim() == name));
                if defined {
                    ui.label("definida aquí");
                } else if let Some(i) = saved_by {
                    ui.label(format!("la guarda el paso {} «{}»", i + 1, flow.steps[i].request.name));
                } else if vars.get(name).is_some() {
                    ui.weak("del entorno activo, la colección o las globales");
                } else {
                    ui.colored_label(ERROR_RED, "\u{E4E0} sin definir");
                }
                ui.end_row();
            }
        });
        changed
    }

    // ----- Ejecución -----

    fn run_view(&mut self, ui: &mut egui::Ui, flow: &Flow) {
        let dark = ui.visuals().dark_mode;
        let Some(ri) = self.flows.runs.iter().position(|r| r.flow == flow.id) else {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.weak("Aún no has ejecutado este flujo.");
                ui.add_space(6.0);
                if ui.add(primary_button("\u{E3D0} Ejecutar flujo")).clicked() {
                    let ctx = ui.ctx().clone();
                    self.run_flow(flow.id, &ctx);
                }
            });
            return;
        };
        // Resumen.
        {
            let run = &self.flows.runs[ri];
            let ok = run.results.iter().filter(|r| r.passed()).count();
            let failed = run.results.len() - ok;
            let skipped = run.state.iter().filter(|s| **s == StepState::Skipped).count();
            ui.horizontal(|ui| {
                match (run.finished, run.took) {
                    (None, _) => {
                        ui.spinner();
                        let current = run.state.iter().position(|s| *s == StepState::Running).map(|i| i + 1).unwrap_or(0);
                        ui.label(format!("Ejecutando paso {current} de {}…", run.steps.len()));
                    }
                    (Some(cancelled), took) => {
                        let (icon, color) = if failed == 0 && !cancelled { ("\u{E184}", Color32::from_rgb(56, 168, 96)) } else { ("\u{E4F8}", ERROR_RED) };
                        ui.label(RichText::new(icon).size(18.0).color(color));
                        let mut text = format!("{ok} bien · {failed} con error · {skipped} sin ejecutar");
                        if let Some(t) = took {
                            text.push_str(&format!(" · {:.1} s", t.as_secs_f32()));
                        }
                        if cancelled {
                            text.push_str(" · detenido");
                        }
                        ui.strong(text);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.weak("Pulsa un bloque para ver su respuesta");
                });
            });
        }
        // Vista isométrica (arriba) y respuesta elegida (abajo).
        let iso_h = (ui.available_height() * 0.52).max(200.0);
        let mut clicked = None;
        egui::ScrollArea::both().id_salt(("flow-iso", flow.id)).max_height(iso_h).auto_shrink([false, true]).show(ui, |ui| {
            clicked = iso_canvas(ui, dark, &self.flows.runs[ri], iso_h);
        });
        if let Some(i) = clicked {
            ui.ctx().request_repaint();
            self.flows.runs[ri].selected = Some(i);
        }
        ui.separator();
        self.response_panel(ui, ri);
    }

    fn response_panel(&mut self, ui: &mut egui::Ui, ri: usize) {
        let dark = ui.visuals().dark_mode;
        // Selector de respuestas de todos los pasos.
        let mut pick = None;
        {
            let run = &self.flows.runs[ri];
            ui.horizontal_wrapped(|ui| {
                ui.weak("Respuestas:");
                for (i, (_, name)) in run.steps.iter().enumerate() {
                    let state = run.state[i];
                    let result = match state {
                        StepState::Done(k) => run.results.get(k),
                        _ => None,
                    };
                    let on = run.selected == Some(i);
                    let status = match (state, result) {
                        (StepState::Done(_), Some(r)) if r.link.is_some() => if r.error.is_some() { "error".into() } else { "enlace".into() },
                        (StepState::Done(_), Some(r)) => r.status.map_or("error".to_string(), |s| s.to_string()),
                        (StepState::Running, _) => "…".into(),
                        (StepState::Skipped, _) => "—".into(),
                        _ => "".into(),
                    };
                    let color = state_color(dark, state, result);
                    let mut job = LayoutJob::default();
                    let small = TextStyle::Small.resolve(ui.style());
                    job.append("● ", 0.0, egui::TextFormat::simple(small.clone(), color));
                    let fg = if on { INK } else { ui.visuals().text_color() };
                    job.append(&format!("{} {}  {status}", i + 1, short(name, 18)), 0.0, egui::TextFormat::simple(small, fg));
                    if ui.add_enabled(result.is_some(), egui::Button::selectable(on, job)).clicked() {
                        pick = Some(i);
                    }
                }
            });
        }
        if let Some(i) = pick {
            ui.ctx().request_repaint();
            self.flows.runs[ri].selected = Some(i);
        }
        let run = &self.flows.runs[ri];
        let Some(sel) = run.selected else {
            ui.weak("Aquí verás la respuesta del paso que elijas.");
            return;
        };
        let Some(result) = (match run.state.get(sel) {
            Some(StepState::Done(k)) => run.results.get(*k),
            _ => None,
        }) else {
            ui.weak(match run.state.get(sel) {
                Some(StepState::Skipped) => "Este paso no se ejecutó (estaba desactivado o el flujo se detuvo antes).",
                Some(StepState::Running) => "Ejecutando este paso…",
                _ => "Este paso aún no se ha ejecutado.",
            });
            return;
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}.", sel + 1)).strong());
            ui.strong(&result.name);
            ui.label(RichText::new(&result.method).strong().color(method_color(dark, &result.method)));
            ui.add(egui::Label::new(RichText::new(&result.url).monospace()).truncate());
        });
        if result.link.is_none() { ui.horizontal(|ui| {
            match result.status {
                Some(s) => {
                    let reason = result.response.as_ref().map(|r| r.reason.clone()).unwrap_or_default();
                    ui.label(RichText::new(format!("{s} {reason}")).strong().color(status_color(dark, s)));
                }
                None => {
                    ui.colored_label(ERROR_RED, "Sin respuesta");
                }
            }
            ui.weak(format!("{} ms", result.elapsed_ms));
            if let Some(r) = &result.response {
                ui.weak(format!("{:.1} KB", r.size as f32 / 1024.0));
            }
            if !result.missing.is_empty() {
                ui.colored_label(ERROR_RED, format!("\u{E4E0} Sin definir: {}", result.missing.iter().map(|m| format!("{{{{{m}}}}}")).collect::<Vec<_>>().join(", ")));
            }
        }); }
        if let Some(e) = &result.error {
            ui.colored_label(ERROR_RED, e);
        }
        if let Some((url, browser)) = result.link.clone() {
            if let Some((ok, title, detail)) = link_card(ui, &url, &browser) {
                self.notify(ok, title, detail);
            }
            return;
        }
        ui.horizontal(|ui| {
            let n_h = result.response.as_ref().map_or(0, |r| r.headers.len());
            let failed = result.tests.iter().filter(|t| !t.passed).count();
            for (tab, text) in [
                (RespTab::Body, "Body".to_string()),
                (RespTab::Headers, format!("Headers ({n_h})")),
                (RespTab::Tests, if failed > 0 { format!("Tests ({failed} fallan)") } else { format!("Tests ({})", result.tests.len()) }),
                (RespTab::Saved, format!("Variables guardadas ({})", result.saved.len())),
                (RespTab::Console, format!("Consola ({})", result.console.len())),
            ] {
                let on = self.flows.resp_tab == tab;
                let t = if on { RichText::new(text).color(INK) } else { RichText::new(text) };
                if ui.add(egui::Button::selectable(on, t)).clicked() {
                    self.flows.resp_tab = tab;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some(r) = &result.response {
                    if ui.small_button("\u{E1CA} Copiar body").clicked() {
                        ui.ctx().copy_text(r.body.clone());
                    }
                }
            });
        });
        let key = (run.seq, sel, dark);
        match self.flows.resp_tab {
            RespTab::Body => {
                let Some(resp) = &result.response else {
                    ui.weak("Sin body.");
                    return;
                };
                if resp.bytes.is_some() {
                    ui.weak("Respuesta binaria (imagen, PDF…): ábrela enviando el request desde una colección.");
                    return;
                }
                if self.flows.cache.as_ref().is_none_or(|c| c.key != key) {
                    let ct = resp.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.as_str());
                    let fmt = format::detect(ct, &resp.body);
                    let text = format::pretty(fmt, &resp.body).unwrap_or_else(|_| resp.body.clone());
                    let font = TextStyle::Monospace.resolve(ui.style());
                    let mut job = format::highlight(fmt, &text, font, format::palette(dark));
                    job.wrap.max_width = f32::INFINITY;
                    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
                    self.flows.cache = Some(BodyCache { key, galley });
                }
                let galley = self.flows.cache.as_ref().map(|c| c.galley.clone());
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .corner_radius(10.0)
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::both().id_salt("flow-resp-body").auto_shrink([false, false]).show(ui, |ui| {
                            if let Some(g) = galley {
                                ui.add(egui::Label::new(g).selectable(true));
                            }
                        });
                    });
            }
            RespTab::Headers => {
                let headers: Vec<(String, String)> = result.response.iter().flat_map(|r| r.headers.iter().cloned()).collect();
                if headers.is_empty() {
                    ui.weak("Sin headers.");
                    return;
                }
                ui.horizontal(|ui| {
                    ui.weak(format!("{} headers de la respuesta", headers.len()));
                    if ui.small_button("\u{E1CA} Copiar headers").clicked() {
                        ui.ctx().copy_text(headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect());
                    }
                });
                egui::ScrollArea::vertical().id_salt(("flow-resp-headers", run.seq, sel)).auto_shrink([false, false]).show(ui, |ui| {
                    kv_rows(ui, &headers);
                });
            }
            RespTab::Tests => {
                if result.tests.is_empty() {
                    ui.weak("Este paso no tiene tests. Sin tests, falla si responde 400 o más.");
                }
                for t in &result.tests {
                    let (icon, color) = if t.passed { ("\u{E184}", Color32::from_rgb(56, 168, 96)) } else { ("\u{E4F8}", ERROR_RED) };
                    ui.horizontal(|ui| {
                        ui.colored_label(color, icon);
                        ui.label(&t.name);
                        if !t.passed && !t.detail.is_empty() {
                            ui.weak(&t.detail);
                        }
                    });
                }
            }
            RespTab::Saved => {
                if result.saved.is_empty() {
                    ui.weak("Este paso no guardó variables. Añádelas en Pasos → Tests y variables.");
                }
                egui::ScrollArea::vertical().id_salt(("flow-saved", run.seq, sel)).auto_shrink([false, false]).show(ui, |ui| {
                    let saved: Vec<(String, String)> = result.saved.iter().map(|(k, v)| (format!("{{{{{k}}}}}"), short(v, 300))).collect();
                    kv_rows(ui, &saved);
                    if run.finished.is_some() && !run.vars.is_empty() {
                        ui.add_space(8.0);
                        ui.strong("Variables del flujo al terminar");
                        let vars: Vec<(String, String)> = run.vars.iter().map(|kv| (kv.key.clone(), short(&kv.value, 300))).collect();
                        kv_rows(ui, &vars);
                    }
                });
            }
            RespTab::Console => {
                if result.console.is_empty() {
                    ui.weak("Sin mensajes de console.log.");
                }
                egui::ScrollArea::vertical().id_salt("flow-console").show(ui, |ui| {
                    for l in &result.console {
                        ui.label(RichText::new(&l.text).monospace());
                    }
                });
            }
        }
    }
}

/// Editor de un paso «Abrir en el navegador»: navegador y enlace con variables del flujo.
fn browser_step_editor(ui: &mut egui::Ui, step: &mut FlowStep) -> bool {
    let mut changed = false;
    ui.add(egui::Label::new(RichText::new("Arma un enlace con los datos de los pasos anteriores. No se abre solo: al ejecutar el flujo aparece un botón para abrirlo.").weak()).wrap());
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("Navegador");
        egui::ComboBox::from_id_salt(("flow-browser", step.id))
            .width(220.0)
            .selected_text(crate::browser::name_of(&step.browser))
            .show_ui(ui, |ui| {
                for b in crate::browser::installed() {
                    changed |= ui.selectable_value(&mut step.browser, b.id.to_string(), b.name).changed();
                }
            });
        let n = crate::browser::installed().len() - 1;
        ui.weak(match n {
            0 => "No se encontraron navegadores: se usará el predeterminado.".to_string(),
            1 => "1 navegador encontrado en este equipo.".to_string(),
            n => format!("{n} navegadores encontrados en este equipo."),
        });
    });
    ui.add_space(4.0);
    ui.label("Enlace");
    changed |= ui
        .add(
            TextEdit::multiline(&mut step.request.url)
                .font(TextStyle::Monospace)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("https://portal.ejemplo.com/entrar?token={{token}}&cliente={{cliente_id}}"),
        )
        .changed();
    // El enlace va en una sola línea aunque se escriba en varias.
    if step.request.url.contains('\n') {
        step.request.url = step.request.url.replace(['\r', '\n'], "");
        changed = true;
    }
    ui.add(egui::Label::new(RichText::new("Usa {{variable}} con lo que guardaron los pasos anteriores o las variables del flujo. Debe empezar por https:// o http://.").weak().small()).wrap());
    changed
}

/// Tarjeta del enlace de un paso de navegador: el enlace y los botones para abrirlo.
/// Devuelve un aviso para mostrar (ok, título, detalle) si se pulsó algo.
fn link_card(ui: &mut egui::Ui, url: &str, browser: &str) -> Option<(bool, String, String)> {
    let mut note = None;
    ui.add_space(6.0);
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(12.0)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("\u{E2E2}  Enlace armado con los datos del flujo").strong());
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(url).monospace()).wrap().selectable(true));
            ui.add_space(8.0);
            let ok = url.starts_with("http://") || url.starts_with("https://");
            ui.horizontal_wrapped(|ui| {
                let label = format!("\u{E5DE} Abrir en {}", crate::browser::name_of(browser).replace(" (no instalado)", ""));
                let open = |id: &str| match crate::browser::open(id, url) {
                    Ok(()) => Some((true, "Enlace abierto".to_string(), format!("Se abrió en {}.", crate::browser::name_of(id)))),
                    Err(e) => Some((false, "No se pudo abrir".to_string(), e)),
                };
                if ui.add_enabled(ok, primary_button(label)).on_hover_text("Abre el enlace en el navegador del paso").clicked() {
                    note = open(browser);
                }
                ui.add_enabled_ui(ok, |ui| {
                    ui.menu_button("Abrir con…", |ui| {
                        for b in crate::browser::installed() {
                            if ui.button(b.name).clicked() {
                                note = open(b.id);
                                ui.close();
                            }
                        }
                    });
                });
                if ui.button("\u{E1CA} Copiar enlace").clicked() {
                    ui.ctx().copy_text(url.to_string());
                    note = Some((true, "Enlace copiado".to_string(), "Pégalo donde lo necesites.".to_string()));
                }
            });
        });
    note
}

/// Dibuja los pasos como bloques isométricos sobre un camino en zigzag. Devuelve el paso pulsado.
/// `max_h`: alto disponible; si el flujo no cabe, los bloques se achican (hasta un 60 %).
fn iso_canvas(ui: &mut egui::Ui, dark: bool, run: &FlowRun, max_h: f32) -> Option<usize> {
    let n = run.steps.len();
    if n == 0 {
        ui.weak("El flujo no tiene pasos.");
        return None;
    }
    let (w0, h0, d0, label0) = (104.0_f32, 52.0_f32, 18.0_f32, 42.0_f32);
    let (w, h, d) = (w0, h0, d0);
    let gap = 1.85; // distancia entre bloques, en baldosas
    let pad = 20.0;
    // Pasos por tramo según el ancho disponible.
    let avail_w = ui.available_width().max(w * 3.0);
    let per = (((avail_w - 2.0 * pad - w) / (gap * w / 2.0)).floor() as usize).clamp(1, 3);
    // Posición en la cuadrícula: tramos que alternan entre +x y +y.
    let mut grid = Vec::with_capacity(n);
    let (mut gx, mut gy) = (0.0_f32, 0.0_f32);
    for i in 0..n {
        grid.push((gx, gy));
        let seg = i / per;
        if seg % 2 == 0 {
            gx += gap;
        } else {
            gy += gap;
        }
        // Al cambiar de tramo se baja en vertical (sin tapar los textos del tramo anterior).
        if (i + 1) % per == 0 {
            if seg % 2 == 0 {
                gx -= gap;
            } else {
                gy -= gap;
            }
            let drop = gap + 0.55;
            gx += drop;
            gy += drop;
        }
    }
    // Escala para que todo quepa en el alto disponible.
    let deepest = grid.iter().map(|(x, y)| x + y).fold(0.0_f32, f32::max);
    let natural_h = deepest * h0 / 2.0 + h0 + d0 + label0 + 2.0 * pad;
    let s = (max_h / natural_h).clamp(0.6, 1.0);
    let (w, h, d, label_h) = (w * s, h * s, d * s, label0 * s);
    let sx: Vec<f32> = grid.iter().map(|(x, y)| (x - y) * w / 2.0).collect();
    let sy: Vec<f32> = grid.iter().map(|(x, y)| (x + y) * h / 2.0).collect();
    let min_x = sx.iter().cloned().fold(f32::MAX, f32::min);
    let max_x = sx.iter().cloned().fold(f32::MIN, f32::max);
    let max_y = sy.iter().cloned().fold(f32::MIN, f32::max);
    let size = egui::vec2((max_x - min_x + w + 2.0 * pad).max(avail_w), max_y + h + d + label_h + 2.0 * pad);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let origin = egui::pos2(rect.left() + pad + w / 2.0 - min_x + (size.x - (max_x - min_x + w + 2.0 * pad)) / 2.0, rect.top() + pad + h / 2.0);
    let center = |i: usize| origin + egui::vec2(sx[i], sy[i]);
    let time = ui.input(|i| i.time) as f32;
    let mut clicked = None;
    let mut animate = false;
    let mut labels: Vec<(egui::Pos2, String, f32, Color32)> = vec![];

    // Camino entre bloques (debajo de todo).
    let road = if dark { Color32::from_rgba_unmultiplied(255, 255, 255, 28) } else { Color32::from_rgba_unmultiplied(44, 42, 41, 30) };
    for i in 0..n.saturating_sub(1) {
        let (a, b) = (center(i) + egui::vec2(0.0, d / 2.0), center(i + 1) + egui::vec2(0.0, d / 2.0));
        painter.line_segment([a, b], egui::Stroke::new(h * 0.42, road));
        let done = matches!(run.state[i], StepState::Done(_));
        let dash = if done { accent_ink(dark) } else { road.gamma_multiply(2.5) };
        painter.line_segment([a, b], egui::Stroke::new(2.0, dash));
    }

    for i in 0..n {
        let state = run.state[i];
        let result = match state {
            StepState::Done(k) => run.results.get(k),
            _ => None,
        };
        let mut c = center(i);
        if state == StepState::Running {
            c.y -= 4.0 + (time * 5.0).sin().abs() * 6.0;
            animate = true;
        }
        let base = state_color(dark, state, result);
        let hit = egui::Rect::from_min_max(c - egui::vec2(w / 2.0, h / 2.0), c + egui::vec2(w / 2.0, h / 2.0 + d + label_h));
        let resp = ui.interact(hit, ui.scope_id().with(("iso", i)), egui::Sense::click());
        let hovered = resp.hovered();
        let selected = run.selected == Some(i);
        let top = if hovered { shade(base, 1.08) } else { base };
        let (pt, pr, pb, pl) = (c + egui::vec2(0.0, -h / 2.0), c + egui::vec2(w / 2.0, 0.0), c + egui::vec2(0.0, h / 2.0), c + egui::vec2(-w / 2.0, 0.0));
        let down = egui::vec2(0.0, d);
        // Sombra en el suelo.
        painter.add(egui::Shape::convex_polygon(
            vec![pt + down * 1.6, pr + down * 1.6, pb + down * 1.6, pl + down * 1.6],
            Color32::from_black_alpha(if dark { 60 } else { 22 }),
            egui::Stroke::NONE,
        ));
        painter.add(egui::Shape::convex_polygon(vec![pl, pb, pb + down, pl + down], shade(base, 0.78), egui::Stroke::NONE));
        painter.add(egui::Shape::convex_polygon(vec![pb, pr, pr + down, pb + down], shade(base, 0.62), egui::Stroke::NONE));
        let outline = if selected { egui::Stroke::new(3.0, if dark { Color32::WHITE } else { INK }) } else { egui::Stroke::new(1.0, shade(base, 0.55)) };
        painter.add(egui::Shape::convex_polygon(vec![pt, pr, pb, pl], top, outline));
        if selected {
            painter.add(egui::Shape::closed_line(vec![pl, pb, pr, pr + down, pb + down, pl + down], outline));
        }
        // Número y método sobre la cara de arriba.
        let on_block = if matches!(state, StepState::Pending | StepState::Skipped) {
            ui.visuals().text_color()
        } else {
            INK
        };
        painter.text(c + egui::vec2(0.0, -7.0 * s), Align2::CENTER_CENTER, format!("{}", i + 1), egui::FontId::proportional(17.0 * s), on_block);
        let (method, name) = &run.steps[i];
        painter.text(c + egui::vec2(0.0, 11.0 * s), Align2::CENTER_CENTER, method, egui::FontId::monospace((10.5 * s).max(8.0)), on_block);
        // Nombre y resultado debajo del bloque.
        let below = pb + down + egui::vec2(0.0, 6.0);
        labels.push((below, short(name, 20), 12.5 * s, ui.visuals().text_color()));
        let detail = match (state, result) {
            (StepState::Done(_), Some(r)) if r.link.is_some() => if r.error.is_some() { "enlace con errores".into() } else { "enlace listo".into() },
            (StepState::Done(_), Some(r)) => match r.status {
                Some(s) => format!("{s} · {} ms", r.elapsed_ms),
                None => "sin respuesta".into(),
            },
            (StepState::Running, _) => "ejecutando…".into(),
            (StepState::Skipped, _) => "sin ejecutar".into(),
            _ => "en espera".into(),
        };
        let detail_color = match (state, result) {
            (StepState::Done(_), Some(r)) if r.link.is_some() => if r.error.is_some() { ERROR_RED } else { status_color(dark, 200) },
            (StepState::Done(_), Some(r)) => r.status.map_or(ERROR_RED, |s| status_color(dark, s)),
            _ => ui.visuals().weak_text_color(),
        };
        labels.push((below + egui::vec2(0.0, 16.0 * s), detail, 11.5 * s, detail_color));
        if resp.clicked() && result.is_some() {
            clicked = Some(i);
        }
        if hovered {
            resp.on_hover_text(match result {
                Some(_) => format!("{}. {method} {name}\nPulsa para ver la respuesta", i + 1),
                None => format!("{}. {method} {name}", i + 1),
            });
        }
    }
    // Textos al final (encima de los bloques), con un fondo suave para que nada los tape.
    let plate = ui.visuals().panel_fill.gamma_multiply(0.92);
    for (pos, text, size, color) in labels {
        let g = painter.layout_no_wrap(text, egui::FontId::proportional(size.max(9.0)), color);
        let r = egui::Rect::from_min_size(pos - egui::vec2(g.size().x / 2.0, 0.0), g.size()).expand2(egui::vec2(4.0, 1.0));
        painter.rect_filled(r, 4.0, plate);
        painter.galley(r.min + egui::vec2(4.0, 1.0), g, color);
    }
    if animate {
        ui.ctx().request_repaint_after(Duration::from_millis(30));
    }
    clicked
}
