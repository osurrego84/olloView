//! Ventana de Mocks: servidores, rutas, reglas, registro de llamadas y túnel público.
//! Es un submódulo de `app` para reutilizar sus tablas, editores y colores.

use super::*;
use crate::history::HistoryEntry;
use crate::mock::{self, Running, TunnelState};
use std::collections::{HashMap, HashSet};

const METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "DELETE", "ANY"];
const QUICK_STATUS: [u16; 7] = [200, 201, 204, 400, 401, 404, 500];

/// Estado de la ventana y de los servidores en marcha.
#[derive(Default)]
pub struct MockUi {
    pub open: bool,
    server: Option<u64>,
    route: Option<u64>,
    show_log: bool,
    /// Llamada elegida en el registro (para ver sus headers y body).
    log_sel: Option<u64>,
    running: HashMap<u64, Running>,
    /// Servidores cuyo enlace público ya se avisó con una tarjeta.
    announced: HashSet<u64>,
    /// Hay cambios sin escribir a disco (se guardan un momento después de dejar de escribir).
    save_at: Option<Instant>,
}

enum Act {
    NewServer,
    DeleteServer(u64),
    Start(u64),
    Stop(u64),
    Tunnel(u64),
    CloseTunnel(u64),
    NewRoute(u64),
    DeleteRoute(u64, u64),
    Announce(u64, String),
}

impl OlloViewApp {
    /// Abre la ventana de mocks.
    pub(super) fn open_mocks(&mut self) {
        self.mocks.open = true;
        if self.mocks.server.is_none() {
            self.mocks.server = self.store.mocks.first().map(|s| s.id);
        }
    }

    /// Convierte la respuesta de un request en un mock (método, ruta, status, Content-Type y body).
    pub(super) fn mock_from_entry(&mut self, e: &HistoryEntry) {
        let Some(resp) = &e.response else { return };
        let url = e.request.url.trim();
        let after = url.split_once("://").map(|x| x.1).unwrap_or(url);
        let mut path = after.find('/').map(|i| &after[i..]).unwrap_or("/").to_string();
        if let Some(i) = path.find(['?', '#']) {
            path.truncate(i);
        }
        let mut headers: Vec<KeyValue> = resp
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
            .map(|(k, v)| KeyValue::new(k.clone(), v.clone()))
            .collect();
        headers.truncate(1);
        let body = serde_json::from_str::<serde_json::Value>(&resp.body)
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or_else(|| resp.body.clone());

        let server_id = match self.mocks.server.filter(|id| self.store.mocks.iter().any(|s| s.id == *id)) {
            Some(id) => id,
            None => match self.store.mocks.first() {
                Some(s) => s.id,
                None => self.new_mock_server(),
            },
        };
        let id = self.store.new_id();
        let method = if e.request.method.is_empty() { "GET".to_string() } else { e.request.method.to_uppercase() };
        let label = format!("{method} {path} → {}", resp.status);
        if let Some(s) = self.store.mocks.iter_mut().find(|s| s.id == server_id) {
            s.routes.push(MockRoute {
                id,
                enabled: true,
                method,
                path,
                response: MockResponse { status: resp.status, headers, body, delay_ms: 0 },
                rules: vec![],
            });
        }
        self.persist();
        self.mocks.server = Some(server_id);
        self.mocks.route = Some(id);
        self.mocks.show_log = false;
        self.mocks.open = true;
        self.notify(true, "Mock creado", format!("{label}. Inícialo en la ventana de Mocks para usarlo."));
    }

    fn new_mock_server(&mut self) -> u64 {
        let id = self.store.new_id();
        let used: Vec<u16> = self.store.mocks.iter().map(|s| s.port).collect();
        let port = (3000..4000).find(|p| !used.contains(p)).unwrap_or(3000);
        let n = self.store.mocks.len() + 1;
        self.store.mocks.push(MockServer {
            id,
            name: if n == 1 { "Mis mocks".into() } else { format!("Mocks {n}") },
            port,
            routes: vec![],
        });
        id
    }

    pub(super) fn mocks_window(&mut self, ctx: &egui::Context) {
        // Los servidores en marcha toman los cambios en caliente.
        for s in &self.store.mocks {
            if let Some(r) = self.mocks.running.get(&s.id) {
                r.update(s);
            }
        }
        if self.mocks.save_at.is_some_and(|t| t.elapsed() > Duration::from_millis(800)) {
            self.mocks.save_at = None;
            self.persist();
        }
        if !self.mocks.open {
            return;
        }
        if self.mocks.running.values().any(|r| r.tunnel.is_some()) || !self.mocks.running.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(700));
        }

        let screen = ctx.content_rect();
        let size = egui::vec2((screen.width() - 40.0).clamp(480.0, 1080.0), (screen.height() - 70.0).clamp(360.0, 740.0));
        let mut open = true;
        let mut acts: Vec<Act> = vec![];
        let mut changed = false;
        let dark = ctx.global_style().visuals.dark_mode;
        let st = &mut self.mocks;
        let servers = &mut self.store.mocks;

        egui::Window::new("\u{E1BC} Mocks")
            .id(egui::Id::unique("mocks-window"))
            .open(&mut open)
            .default_size(size)
            .max_size(size)
            .constrain(true)
            .collapsible(false)
            .resizable(true)
            .show(ctx, |ui| {
                // ----- Servidor -----
                ui.horizontal(|ui| {
                    ui.label("Servidor:");
                    let current = servers.iter().find(|s| Some(s.id) == st.server).map(|s| s.name.clone()).unwrap_or_else(|| "—".into());
                    egui::ComboBox::from_id_salt("mock-server").width(180.0).selected_text(current).show_ui(ui, |ui| {
                        for s in servers.iter() {
                            let on = if st.running.contains_key(&s.id) { "  ●" } else { "" };
                            if ui.selectable_label(st.server == Some(s.id), format!("{}{on}", s.name)).clicked() {
                                st.server = Some(s.id);
                                st.route = None;
                            }
                        }
                    });
                    if ui.button("\u{E3D4} Nuevo servidor").clicked() {
                        acts.push(Act::NewServer);
                    }
                });
                let Some(server) = servers.iter_mut().find(|s| Some(s.id) == st.server) else {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        ui.heading("Crea respuestas falsas de una API");
                        ui.weak("Un mock responde como la API real (status, headers y body) para probar sin depender de ella.");
                        ui.weak("Puedes crear uno desde cualquier respuesta con el botón «Crear mock».");
                        ui.add_space(10.0);
                        if ui.add(primary_button("\u{E3D4} Crear servidor de mocks")).clicked() {
                            acts.push(Act::NewServer);
                        }
                    });
                    return;
                };
                let sid = server.id;
                let running = st.running.get_mut(&sid);
                let is_running = running.is_some();
                ui.horizontal(|ui| {
                    ui.label("Nombre:");
                    changed |= ui.add(TextEdit::singleline(&mut server.name).desired_width(150.0)).changed();
                    ui.label("Puerto:");
                    ui.add_enabled_ui(!is_running, |ui| {
                        changed |= ui
                            .add(egui::DragValue::new(&mut server.port).range(1024..=65535))
                            .on_disabled_hover_text("Detén el servidor para cambiar el puerto")
                            .changed();
                    });
                    if is_running {
                        if ui.button("\u{E46C} Detener").clicked() {
                            acts.push(Act::Stop(sid));
                        }
                    } else if ui.add(primary_button("\u{E3D0} Iniciar")).clicked() {
                        acts.push(Act::Start(sid));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add_enabled(!is_running, egui::Button::new("\u{E4A6} Eliminar servidor"))
                            .on_disabled_hover_text("Detén el servidor para eliminarlo")
                            .clicked()
                        {
                            acts.push(Act::DeleteServer(sid));
                        }
                    });
                });

                // ----- Puertos, como el panel de VS Code: local y enlace público -----
                let mut base = None;
                match running {
                    None => {
                        ui.weak("Detenido. Pulsa Iniciar para usarlo en este equipo o compartirlo por internet.");
                    }
                    Some(run) => {
                        let local = run.local_url();
                        base = Some(local.clone());
                        let port = run.port.to_string();
                        let tunnel = run.tunnel.as_mut().map(|t| (t.provider, t.state()));
                        egui::Frame::new()
                            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                egui::Grid::new(("mock-ports", sid)).num_columns(5).spacing([18.0, 6.0]).show(ui, |ui| {
                                    for h in ["Puerto", "Dirección", "Visibilidad", "Origen", ""] {
                                        ui.weak(h);
                                    }
                                    ui.end_row();

                                    ui.label(RichText::new(&port).monospace());
                                    ui.label(RichText::new(&local).monospace());
                                    ui.label("\u{E2FA} Solo este equipo");
                                    ui.colored_label(status_color(dark, 200), "● olloView");
                                    ui.horizontal(|ui| url_actions(ui, &local));
                                    ui.end_row();

                                    ui.label(RichText::new(&port).monospace());
                                    match &tunnel {
                                        None => {
                                            ui.weak("Sin compartir");
                                            ui.weak("—");
                                            ui.weak("—");
                                            if ui
                                                .add(primary_button("\u{E288} Compartir por internet"))
                                                .on_hover_text("Crea un enlace https público con el ssh de Windows (localhost.run), sin instalar nada ni crear cuenta")
                                                .clicked()
                                            {
                                                acts.push(Act::Tunnel(sid));
                                            }
                                        }
                                        Some((prov, TunnelState::Starting)) => {
                                            ui.horizontal(|ui| {
                                                ui.spinner();
                                                ui.weak("Creando el enlace público…");
                                            });
                                            ui.label("\u{E288} Pública");
                                            ui.weak(*prov);
                                            if ui.small_button("Cancelar").clicked() {
                                                acts.push(Act::CloseTunnel(sid));
                                            }
                                        }
                                        Some((prov, TunnelState::Ready(url))) => {
                                            ui.label(RichText::new(url).monospace().color(accent_ink(dark)));
                                            ui.label("\u{E288} Pública");
                                            ui.weak(*prov);
                                            ui.horizontal(|ui| {
                                                url_actions(ui, url);
                                                if ui.small_button("\u{E4F6}").on_hover_text("Dejar de compartir").clicked() {
                                                    acts.push(Act::CloseTunnel(sid));
                                                }
                                            });
                                            if !st.announced.contains(&sid) {
                                                acts.push(Act::Announce(sid, url.clone()));
                                            }
                                            base = Some(url.clone());
                                        }
                                        Some((prov, TunnelState::Failed(msg))) => {
                                            ui.add(egui::Label::new(RichText::new(format!("\u{E4E0} {msg}")).color(ERROR_RED)).truncate()).on_hover_text(msg);
                                            ui.weak("—");
                                            ui.weak(*prov);
                                            if ui.small_button("Reintentar").clicked() {
                                                acts.push(Act::Tunnel(sid));
                                            }
                                        }
                                    }
                                    ui.end_row();
                                });
                            });
                        if tunnel.is_some() {
                            ui.weak("\u{E4E0} Cualquiera con el enlace puede usar estos mocks mientras olloView esté abierto. No pongas datos reales.");
                        }
                    }
                }
                ui.separator();

                // ----- Rutas (izquierda) y editor (derecha) -----
                let avail = ui.available_size();
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(230.0, avail.y), Layout::top_down(Align::Min), |ui| {
                        ui.set_min_height(avail.y);
                        ui.horizontal(|ui| {
                            ui.strong(format!("Rutas ({})", server.routes.len()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("\u{E3D4} Ruta").clicked() {
                                    acts.push(Act::NewRoute(sid));
                                }
                            });
                        });
                        let log_n = st.running.get(&sid).map(|r| r.log.lock().map(|l| l.len()).unwrap_or(0)).unwrap_or(0);
                        if ui.add(egui::Button::selectable(st.show_log, format!("\u{E1A0} Registro de llamadas ({log_n})"))).clicked() {
                            st.show_log = !st.show_log;
                        }
                        ui.separator();
                        egui::ScrollArea::vertical().id_salt("mock-routes").show(ui, |ui| {
                            if server.routes.is_empty() {
                                ui.weak("Sin rutas. Pulsa «+ Ruta» o crea un mock desde una respuesta.");
                            }
                            for r in &server.routes {
                                let mut job = LayoutJob::default();
                                let sel = st.route == Some(r.id) && !st.show_log;
                                let m = if r.method == "DELETE" { "DEL" } else { r.method.as_str() };
                                let small = TextStyle::Small.resolve(ui.style());
                                let color = if sel { INK } else { method_color(dark, &r.method) };
                                job.append(m, 0.0, egui::TextFormat::simple(small, color));
                                let text = if sel { INK } else { ui.visuals().text_color() };
                                job.append(&r.path, 6.0, egui::TextFormat::simple(TextStyle::Body.resolve(ui.style()), text));
                                let resp = ui.scope(|ui| {
                                    if !r.enabled {
                                        ui.multiply_opacity(0.4);
                                    }
                                    ui.add(egui::Button::selectable(sel, job).truncate())
                                });
                                if resp.inner.on_hover_text(format!("{} {} → {}", r.method, r.path, r.response.status)).clicked() {
                                    st.route = Some(r.id);
                                    st.show_log = false;
                                }
                            }
                        });
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        if st.show_log {
                            log_view(ui, dark, st.running.get(&sid), &mut st.log_sel);
                            return;
                        }
                        let Some(route) = server.routes.iter_mut().find(|r| Some(r.id) == st.route) else {
                            ui.add_space(20.0);
                            ui.weak("Elige una ruta a la izquierda para editarla.");
                            return;
                        };
                        egui::ScrollArea::vertical().id_salt(("mock-route", route.id)).show(ui, |ui| {
                            changed |= route_editor(ui, dark, route, base.as_deref(), &mut acts, sid);
                        });
                    });
                });
            });

        // ----- Acciones -----
        if !open {
            self.mocks.open = false;
        }
        if changed {
            self.mocks.save_at = Some(Instant::now());
        }
        for a in acts {
            match a {
                Act::NewServer => {
                    let id = self.new_mock_server();
                    self.mocks.server = Some(id);
                    self.mocks.route = None;
                    self.persist();
                }
                Act::DeleteServer(id) => {
                    let name = self.store.mocks.iter().find(|s| s.id == id).map(|s| s.name.clone()).unwrap_or_default();
                    self.dialog = Some(Dialog::Confirm {
                        message: format!("¿Eliminar el servidor de mocks «{name}» y todas sus rutas?"),
                        action: ConfirmAction::DeleteMockServer(id),
                    });
                }
                Act::Start(id) => {
                    let Some(s) = self.store.mocks.iter().find(|s| s.id == id) else { continue };
                    match mock::start(s) {
                        Ok(run) => {
                            let url = run.local_url();
                            self.mocks.running.insert(id, run);
                            self.notify(true, "Servidor de mocks en marcha", format!("{url} · pulsa «Compartir por internet» para tener un enlace público."));
                        }
                        Err(e) => self.notify(false, "No se pudo iniciar", e),
                    }
                }
                Act::Stop(id) => {
                    self.mocks.running.remove(&id);
                    self.mocks.announced.remove(&id);
                    self.notify(true, "Servidor detenido", "Los mocks ya no responden.".to_string());
                }
                Act::Tunnel(id) => {
                    let Some(run) = self.mocks.running.get_mut(&id) else { continue };
                    // Un enlace a la vez: se cierra el anterior antes de abrir otro.
                    run.tunnel = None;
                    match mock::start_tunnel(run.port) {
                        Ok(t) => run.tunnel = Some(t),
                        Err(e) => self.notify(false, "No se pudo compartir", e),
                    }
                    self.mocks.announced.remove(&id);
                }
                Act::CloseTunnel(id) => {
                    if let Some(run) = self.mocks.running.get_mut(&id) {
                        run.tunnel = None;
                    }
                    self.mocks.announced.remove(&id);
                    self.notify(true, "Enlace público cerrado", "Los mocks solo responden en este equipo.".to_string());
                }
                Act::NewRoute(sid) => {
                    let id = self.store.new_id();
                    if let Some(s) = self.store.mocks.iter_mut().find(|s| s.id == sid) {
                        s.routes.push(MockRoute { id, enabled: true, method: "GET".into(), path: "/nueva".into(), response: MockResponse::default(), rules: vec![] });
                    }
                    self.mocks.route = Some(id);
                    self.mocks.show_log = false;
                    self.persist();
                }
                Act::DeleteRoute(sid, rid) => {
                    if let Some(s) = self.store.mocks.iter_mut().find(|s| s.id == sid) {
                        if let Some(i) = s.routes.iter().position(|r| r.id == rid) {
                            let r = s.routes.remove(i);
                            self.notify(true, "Ruta eliminada", format!("{} {} se quitó del servidor.", r.method, r.path));
                        }
                    }
                    self.mocks.route = None;
                    self.persist();
                }
                Act::Announce(id, url) => {
                    self.mocks.announced.insert(id);
                    self.notify(true, "Enlace público listo", format!("{url} · cópialo con el botón junto al enlace."));
                }
            }
        }
    }

    /// Tras confirmar: elimina un servidor de mocks.
    pub(super) fn delete_mock_server(&mut self, id: u64) {
        self.mocks.running.remove(&id);
        self.store.mocks.retain(|s| s.id != id);
        if self.mocks.server == Some(id) {
            self.mocks.server = self.store.mocks.first().map(|s| s.id);
            self.mocks.route = None;
        }
        self.persist();
        self.notify(true, "Servidor eliminado", "Se borraron sus rutas.".to_string());
    }
}

/// Editor de una ruta: método, ruta, respuesta estándar y reglas.
fn route_editor(ui: &mut egui::Ui, dark: bool, route: &mut MockRoute, base: Option<&str>, acts: &mut Vec<Act>, sid: u64) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui.checkbox(&mut route.enabled, "Activa").changed();
        egui::ComboBox::from_id_salt(("mock-method", route.id)).width(86.0).selected_text(RichText::new(&route.method).color(method_color(dark, &route.method))).show_ui(ui, |ui| {
            for m in METHODS {
                changed |= ui.selectable_value(&mut route.method, m.to_string(), RichText::new(m).color(method_color(dark, m))).changed();
            }
        });
        changed |= ui
            .add(TextEdit::singleline(&mut route.path).font(TextStyle::Monospace).hint_text("/clientes/:id").desired_width((ui.available_width() - 110.0).max(120.0)))
            .changed();
        if ui.button("\u{E4A6} Eliminar").clicked() {
            acts.push(Act::DeleteRoute(sid, route.id));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak("Usa :nombre para partes variables (/clientes/:id) y * para «todo lo que sigue».");
        if let Some(b) = base {
            let full = format!("{}{}", b.trim_end_matches('/'), route.path);
            ui.weak("URL:");
            ui.label(RichText::new(&full).monospace());
            if ui.small_button("\u{E1CA}").on_hover_text("Copiar URL").clicked() {
                ui.ctx().copy_text(full);
            }
        }
    });

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.strong("Respuesta estándar");
        ui.weak("· la que se envía si ninguna regla se cumple");
    });
    changed |= response_editor(ui, dark, &mut route.response, ("std", route.id, 0), 8);

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.strong(format!("Reglas ({})", route.rules.len()));
        ui.weak("· se revisan en orden; responde la primera que se cumpla");
    });
    let mut remove = None;
    let n = route.rules.len();
    for (i, rule) in route.rules.iter_mut().enumerate() {
        ui.add_space(4.0);
        egui::Frame::new()
            .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
            .corner_radius(10.0)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    changed |= ui.checkbox(&mut rule.enabled, "").on_hover_text("Activa").changed();
                    ui.strong(format!("{}.", i + 1));
                    ui.label("Si");
                    egui::ComboBox::from_id_salt(("rule-src", route.id, i)).width(130.0).selected_text(rule.source.label()).show_ui(ui, |ui| {
                        for s in RuleSource::ALL {
                            changed |= ui.selectable_value(&mut rule.source, s, s.label()).changed();
                        }
                    });
                    let hint = match rule.source {
                        RuleSource::Body => "cliente.tipo",
                        RuleSource::Query => "nombre",
                        RuleSource::Header => "Authorization",
                        RuleSource::Path => "id",
                    };
                    changed |= ui.add(TextEdit::singleline(&mut rule.field).hint_text(hint).desired_width(130.0)).changed();
                    egui::ComboBox::from_id_salt(("rule-op", route.id, i)).width(110.0).selected_text(rule.op.label()).show_ui(ui, |ui| {
                        for o in RuleOp::ALL {
                            changed |= ui.selectable_value(&mut rule.op, o, o.label()).changed();
                        }
                    });
                    if rule.op.needs_value() {
                        changed |= ui.add(TextEdit::singleline(&mut rule.value).hint_text("valor").desired_width(120.0)).changed();
                    }
                    ui.label("→ responde");
                    ui.label(RichText::new(rule.response.status.to_string()).strong().color(status_color(dark, rule.response.status)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("\u{E4A6}").on_hover_text("Quitar regla").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                if rule.source == RuleSource::Body {
                    ui.weak("Campo del JSON que llega en el body: usuario.tipo, items[0].id… Vacío = el body completo.");
                }
                ui.add_space(4.0);
                changed |= response_editor(ui, dark, &mut rule.response, ("rule", route.id, i + 1), 5);
            });
    }
    if let Some(i) = remove {
        route.rules.remove(i);
        changed = true;
    }
    ui.add_space(6.0);
    if ui
        .button("\u{E3D4} Añadir regla")
        .on_hover_text("Ejemplo: si en el body llega cliente.tipo = vip, responder 201 con otro body")
        .clicked()
    {
        let mut response = route.response.clone();
        response.status = 400;
        response.body = "{\n  \"error\": \"Datos inválidos\"\n}".into();
        route.rules.push(MockRule { enabled: true, response, ..Default::default() });
        changed = true;
    }
    if n == 0 {
        ui.weak("Sin reglas: siempre se envía la respuesta estándar.");
    }
    changed
}

/// Status (con atajos), retardo, headers y body de una respuesta.
fn response_editor(ui: &mut egui::Ui, dark: bool, r: &mut MockResponse, id: (&str, u64, usize), rows: usize) -> bool {
    let mut changed = false;
    ui.push_id(id, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label("Status");
            changed |= ui.add(egui::DragValue::new(&mut r.status).range(100..=599)).changed();
            for s in QUICK_STATUS {
                let text = RichText::new(s.to_string()).small().color(if r.status == s { INK } else { status_color(dark, s) });
                if ui.add(egui::Button::selectable(r.status == s, text)).clicked() {
                    r.status = s;
                    changed = true;
                }
            }
            ui.separator();
            ui.label("Retardo");
            changed |= ui.add(egui::DragValue::new(&mut r.delay_ms).range(0..=120_000).speed(10).suffix(" ms")).changed();
        });
        let n = r.headers.iter().filter(|h| !h.key.trim().is_empty()).count();
        egui::CollapsingHeader::new(format!("Headers ({n})")).id_salt("headers").show(ui, |ui| {
            changed |= kv_table(ui, &format!("mock-h-{}-{}-{}", id.0, id.1, id.2), &mut r.headers);
        });
        let line = ui.text_style_height(&TextStyle::Monospace);
        let h = rows as f32 * line + 22.0;
        ui.allocate_ui(egui::vec2(ui.available_width(), h), |ui| {
            ui.set_min_height(h);
            changed |= body_code_editor(ui, &mut r.body, RawType::Text);
        });
    });
    changed
}

/// Copiar y abrir en el navegador, como en el panel de puertos de VS Code.
fn url_actions(ui: &mut egui::Ui, url: &str) {
    if ui.small_button("\u{E1CA}").on_hover_text("Copiar").clicked() {
        ui.ctx().copy_text(url.to_string());
    }
    // Solo enlaces que genera olloView (http://localhost… o https://…).
    if (url.starts_with("http://localhost:") || url.starts_with("https://")) && ui.small_button("\u{E288}").on_hover_text("Abrir en el navegador").clicked() {
        let _ = std::process::Command::new("explorer").arg(url).spawn();
    }
}

/// Últimas llamadas recibidas por el servidor; al elegir una se ven sus headers y su body.
fn log_view(ui: &mut egui::Ui, dark: bool, run: Option<&Running>, sel: &mut Option<u64>) {
    ui.strong("Registro de llamadas");
    let Some(run) = run else {
        ui.weak("Inicia el servidor para ver aquí las llamadas que recibe.");
        return;
    };
    let entries: Vec<mock::LogEntry> = run.log.lock().map(|l| l.iter().cloned().collect()).unwrap_or_default();
    if entries.is_empty() {
        ui.weak("Aún no llegan llamadas. Prueba la URL desde olloView, el navegador u otra app.");
        return;
    }
    let chosen = sel.and_then(|id| entries.iter().find(|e| e.id == id)).cloned();
    if chosen.is_none() {
        *sel = None;
    }
    let list_h = if chosen.is_some() { (ui.available_height() * 0.35).max(90.0) } else { ui.available_height() };
    egui::ScrollArea::vertical().id_salt("mock-log").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
        egui::Grid::new("mock-log-grid").striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
            for e in &entries {
                let on = *sel == Some(e.id);
                let time = if on { RichText::new(&e.time).color(INK) } else { RichText::new(&e.time) };
                if ui.add(egui::Button::selectable(on, time)).on_hover_text("Ver headers y body de esta llamada").clicked() {
                    *sel = if on { None } else { Some(e.id) };
                }
                ui.label(RichText::new(&e.method).small().strong().color(method_color(dark, &e.method)));
                ui.label(RichText::new(&e.path).monospace());
                ui.label(RichText::new(e.status.to_string()).strong().color(status_color(dark, e.status)));
                ui.weak(&e.matched);
                ui.weak(format!("{} headers", e.headers.len()));
                ui.end_row();
            }
        });
    });
    let Some(e) = chosen else {
        ui.add_space(4.0);
        ui.weak("Pulsa la hora de una llamada para ver los headers y el body con que llegó.");
        return;
    };
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(&e.method).strong().color(method_color(dark, &e.method)));
        ui.label(RichText::new(&e.path).monospace());
        ui.weak(format!("· {} · {}", e.time, e.matched));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("\u{E4F6}").on_hover_text("Cerrar detalle").clicked() {
                *sel = None;
            }
            if ui.small_button("\u{E1CA} Copiar headers").clicked() {
                let text: String = e.headers.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
                ui.ctx().copy_text(text);
            }
        });
    });
    egui::ScrollArea::vertical().id_salt(("mock-log-detail", e.id)).auto_shrink([false, false]).show(ui, |ui| {
        ui.label(RichText::new(format!("Headers recibidos ({})", e.headers.len())).strong());
        // Nombre a la izquierda (ancho fijo) y valor usando el resto del ancho.
        let key_w = (ui.available_width() * 0.3).clamp(120.0, 220.0);
        for (i, (k, v)) in e.headers.iter().enumerate() {
            let fill = if i % 2 == 0 { ui.visuals().faint_bg_color } else { egui::Color32::TRANSPARENT };
            egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(6, 2)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(key_w, 0.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                        ui.set_width(key_w);
                        ui.add(egui::Label::new(RichText::new(k).monospace().strong()).truncate()).on_hover_text(k);
                    });
                    ui.add(egui::Label::new(RichText::new(v).monospace()).wrap());
                });
            });
        }
        ui.add_space(6.0);
        if e.body.is_empty() {
            ui.weak("Sin body.");
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Body recibido").strong());
                if ui.small_button("\u{E1CA}").on_hover_text("Copiar body").clicked() {
                    ui.ctx().copy_text(e.body.clone());
                }
            });
            let pretty = serde_json::from_str::<serde_json::Value>(&e.body)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok())
                .unwrap_or_else(|| e.body.clone());
            ui.add(egui::Label::new(RichText::new(pretty).monospace()).wrap());
        }
    });
}
