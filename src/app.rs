// Interfaz gráfica de olloView.

use crate::backup;
use crate::checks;

#[path = "mock_ui.rs"]
mod mock_ui;
#[path = "flow_ui.rs"]
mod flow_ui;
use crate::codegen;
use crate::curl;
use crate::format::{self, BodyFormat};
use crate::headers_json::HeadersJson;
use crate::history::{self, History};
use crate::http::{self, HttpResponse};
use crate::model::*;
use crate::postman;
use crate::prepare::{self, Prepared, Vars};
use crate::runner;
use crate::script::{self, ConsoleLine};
use crate::vault;
use crate::viewer;
use crate::{pdf, perf};
use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Align, Align2, Color32, Key, Layout, RichText, TextEdit, TextStyle, TextWrapMode,
};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

// Paleta de olloView: amarillo de los botones y casi negro del texto.
const YELLOW: Color32 = Color32::from_rgb(253, 218, 36);
const YELLOW_SOFT: Color32 = Color32::from_rgb(255, 249, 214);
const INK: Color32 = Color32::from_rgb(44, 42, 41);
/// Acento de gráficas y marcas (amarillo).
const ERROR_RED: Color32 = Color32::from_rgb(247, 120, 110);

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Params,
    Auth,
    Headers,
    Body,
    Scripts,
    Tests,
}

/// Pestaña del editor de scripts.
#[derive(PartialEq, Eq, Clone, Copy, Default, Hash, Debug)]
enum ScriptKind {
    #[default]
    Pre,
    Post,
}

#[derive(PartialEq, Clone, Copy)]
enum RespTab {
    Body,
    Headers,
    Cookies,
    Tests,
    Console,
}

/// Una pestaña abierta en el editor.
#[derive(Clone)]
struct TabState {
    opened: Opened,
    draft: Request,
    dirty: bool,
    shown: Option<u64>,
}

/// Ventana del Collection Runner.
struct RunnerState {
    col: u64,
    folder: Option<String>,
    title: String,
    total: usize,
    iterations: u32,
    delay_ms: u64,
    handle: Option<runner::RunHandle>,
    current: Option<String>,
    results: Vec<runner::RunResult>,
    vars_set: usize,
    finished: Option<bool>,
}

#[derive(PartialEq, Eq, Clone, Copy, Hash, Debug)]
enum ViewMode {
    Pretty,
    Raw,
    Preview,
}

#[derive(PartialEq, Clone, Copy)]
enum SideTab {
    Collections,
    Flows,
    History,
}

/// Qué hay abierto en el editor: un request de una colección o una entrada del historial.
#[derive(PartialEq, Eq, Hash, Clone, Copy, Debug)]
enum Opened {
    Saved(u64, u64),
    History(u64),
}

/// Envío en curso.
struct Pending {
    origin: Opened,
    source: Option<(u64, u64)>,
    request: Request,
    rx: Receiver<script::Exchange>,
    started: Instant,
}

/// Resultado ya calculado de la vista del body (para no reformatear en cada frame).
struct BodyView {
    /// (entrada, formato, vista, tema oscuro)
    key: (u64, BodyFormat, ViewMode, bool),
    text: String,
    job: Option<LayoutJob>,
    /// "1\n2\n3…" para la columna de números de línea.
    line_numbers: String,
    /// Bodies grandes: una línea coloreada por fila (se dibujan solo las visibles).
    rows: Vec<LayoutJob>,
    warning: Option<String>,
    json: Option<serde_json::Value>,
    html: Option<format::HtmlPreview>,
}

#[derive(Clone, PartialEq)]
enum NameAction {
    NewCollection,
    RenameCollection(u64),
    /// Colección y carpeta donde se crea.
    NewRequest(u64, String),
    RenameRequest(u64, u64),
    /// Colección y carpeta padre.
    NewFolder(u64, String),
    RenameFolder(u64, String),
}

enum ConfirmAction {
    DeleteCollection(u64),
    DeleteRequest(u64, u64),
    DeleteFolder(u64, String),
    CloseTab(usize),
    /// Cerrar todas las pestañas salvo la indicada (None = todas).
    CloseTabs(Option<Opened>),
    DeleteMockServer(u64),
    DeleteFlow(u64),
    ClearHistory,
    /// Reemplazar los datos por la exportación leída (en `pending_import`).
    ImportAll,
}

#[derive(PartialEq, Clone, Copy)]
enum Target {
    Existing(u64),
    New,
}

struct ImportState {
    text: String,
    target: Target,
    new_collection: String,
    name: String,
}

struct SaveAsState {
    request: Request,
    target: Target,
    new_collection: String,
    name: String,
    /// Si el request guardado pasa a ser el que está abierto en el editor.
    open_after: bool,
}

/// Edición de entornos y variables globales (se trabaja sobre una copia).
struct EnvState {
    envs: Vec<Environment>,
    globals: Vec<KeyValue>,
    /// None = variables globales.
    sel: Option<u64>,
    json: JsonEdit,
}

/// Edición de variables como texto JSON (alternativa a la tabla).
#[derive(Default)]
struct JsonEdit {
    on: bool,
    text: String,
    error: Option<String>,
    /// Selección (entorno o globales) a la que corresponde `text`.
    for_sel: Option<Option<u64>>,
}

/// Ajustes de una colección: variables y autenticación.
struct ColState {
    id: u64,
    name: String,
    variables: Vec<KeyValue>,
    auth: Auth,
    tab: ColTab,
    pre_request: String,
    post_response: String,
    script_kind: ScriptKind,
}

#[derive(PartialEq, Clone, Copy)]
enum ColTab {
    Variables,
    Auth,
    Scripts,
}

/// Editor de la bóveda: los valores nunca se muestran; solo se pueden reemplazar.
struct VaultState {
    rows: Vec<VaultRow>,
    sel: Option<usize>,
    error: String,
    /// Comprobante de la contraseña para exportar ("" = sin configurar).
    password: String,
    edit: PasswordEdit,
    current: String,
    new: String,
    repeat: String,
}

/// Qué se hace con la contraseña para exportar al guardar la bóveda.
#[derive(PartialEq, Clone, Copy)]
enum PasswordEdit {
    Keep,
    Change,
    Remove,
}

impl VaultState {
    /// Comprobante que queda guardado según lo escrito en el formulario.
    fn password_to_save(&self) -> Result<String, String> {
        let has_secrets = self.rows.iter().any(|r| !r.encrypted.is_empty());
        match self.edit {
            PasswordEdit::Keep => Ok(self.password.clone()),
            PasswordEdit::Change => vault::change_password(&self.password, has_secrets, &self.current, &self.new, &self.repeat),
            PasswordEdit::Remove => vault::remove_password(&self.password, has_secrets, &self.current).map(|()| String::new()),
        }
    }
}

/// Contraseña que se pide al exportar o importar la bóveda.
#[derive(Default)]
struct VaultPrompt {
    message: String,
    password: String,
    error: String,
    /// Seguir sin la bóveda.
    skip: bool,
}

struct VaultRow {
    id: u64,
    name: String,
    description: String,
    header: String,
    collection: Option<u64>,
    /// Valor cifrado que ya existía (vacío si es nuevo).
    encrypted: String,
    /// Valor nuevo escrito por el usuario (se cifra al guardar y se borra de memoria).
    new_value: String,
}

/// Editor de paquetes de scripts reutilizables.
struct PkgState {
    list: Vec<ScriptPackage>,
    sel: Option<usize>,
}

struct CodeState {
    prepared: Prepared,
    lang: codegen::Lang,
    code: String,
}

enum Dialog {
    Name {
        title: String,
        value: String,
        action: NameAction,
    },
    Confirm {
        message: String,
        action: ConfirmAction,
    },
    ImportCurl(ImportState),
    SaveAs(SaveAsState),
    Environments(EnvState),
    CollectionSettings(ColState),
    Code(CodeState),
    /// Mover un request a otra carpeta de su colección.
    MoveRequest {
        col: u64,
        req: u64,
        folder: String,
    },
    /// Scripts que corren en todos los requests de una carpeta.
    FolderScripts {
        col: u64,
        path: String,
        pre: String,
        post: String,
        kind: ScriptKind,
    },
    Packages(PkgState),
    About,
    Vault(VaultState),
    /// Exportar todo: pide la contraseña de la bóveda.
    ExportVault(VaultPrompt),
    /// Importar todo (en `pending_import`): pide la contraseña de la bóveda del archivo.
    ImportVault(VaultPrompt),
}

enum Action {
    Open(Opened),
    Show(Dialog),
    Run(u64, Option<String>),
    EditCollection(u64, ColTab),
    ExportCollection(u64),
    Duplicate(u64, u64),
    SaveHistory(u64),
    DeleteHistory(u64),
    /// Doble clic en un nombre del árbol: se edita en la misma fila.
    StartRename(NameAction),
    /// Fin de la edición en la fila: Some(nombre) para guardar, None para cancelar.
    FinishRename(Option<String>),
    /// Arrastrar un request junto a otro: (arrastrado, colección destino, request destino,
    /// después del destino).
    DropOnRequest(DragReq, u64, u64, bool),
    /// Arrastrar un request sobre una carpeta (o una colección, "" = raíz): destino.
    DropOnFolder(DragReq, u64, String),
}

/// Request que se está arrastrando en el árbol.
#[derive(Clone, Copy)]
struct DragReq {
    col: u64,
    req: u64,
}

/// Id de la memoria de egui con el texto de la edición en la fila.
fn rename_id() -> egui::Id {
    egui::Id::unique("olloview-inline-rename")
}

/// Campo para renombrar en la misma fila del árbol. Enter o clic fuera guarda; Esc cancela.
fn inline_rename(ui: &mut egui::Ui, current: &str, actions: &mut Vec<Action>) {
    let id = rename_id();
    let first = ui.data(|d| d.get_temp::<String>(id).is_none());
    let mut text = ui.data_mut(|d| d.get_temp_mut_or_insert_with(id, || current.to_string()).clone());
    let edit_id = id.with("edit");
    let r = ui.add(TextEdit::singleline(&mut text).id(edit_id).desired_width(ui.available_width().max(80.0)));
    ui.data_mut(|d| d.insert_temp(id, text.clone()));
    if first {
        r.request_focus();
        // Todo el texto seleccionado para escribir el nombre nuevo encima.
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit_id) {
            let n = text.chars().count();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(n))));
            state.store(ui.ctx(), edit_id);
        }
    }
    if r.lost_focus() || (!first && !r.has_focus()) {
        let cancel = ui.input(|i| i.key_pressed(Key::Escape));
        let name = text.trim().to_string();
        actions.push(Action::FinishRename((!cancel && !name.is_empty() && name != current).then_some(name)));
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

pub struct OlloViewApp {
    store: Store,
    path: PathBuf,
    history: History,
    history_path: PathBuf,
    opened: Option<Opened>,
    draft: Option<Request>,
    dirty: bool,
    filter: String,
    side_tab: SideTab,
    tab: Tab,
    /// Headers del request como JSON en vez de tabla.
    headers_as_json: bool,
    /// Texto JSON de los headers de cada pestaña abierta.
    headers_json: std::collections::HashMap<Opened, HeadersJson>,
    dialog: Option<Dialog>,
    status: String,
    /// Mensaje flotante de confirmación o error (p. ej. «Bóveda guardada»).
    toast: Option<Toast>,
    /// Entrada del historial cuya respuesta se muestra.
    shown: Option<u64>,
    pending: Option<Pending>,
    resp_tab: RespTab,
    view_mode: ViewMode,
    body_format: BodyFormat,
    body_view: Option<BodyView>,
    /// Expandir (true) o contraer (false) todo el árbol JSON en el próximo frame.
    tree_force: Option<bool>,
    dark: bool,
    /// Pestañas abiertas. La activa se edita en opened/draft/dirty/shown y se copia aquí al cambiar.
    tabs: Vec<TabState>,
    active: usize,
    /// Resultados de tests por entrada del historial.
    test_results: std::collections::HashMap<u64, Vec<checks::TestResult>>,
    runner: Option<RunnerState>,
    /// Salida de console.log de los scripts, por entrada del historial.
    console_logs: std::collections::HashMap<u64, Vec<ConsoleLine>>,
    script_kind: ScriptKind,
    perf: Option<PerfState>,
    /// Ventana y servidores de mocks.
    mocks: mock_ui::MockUi,
    flows: flow_ui::FlowUi,
    /// Nombre que se edita en la fila del árbol (doble clic).
    renaming: Option<NameAction>,
    /// Exportación leída que espera confirmación para reemplazar los datos.
    pending_import: Option<backup::Imported>,
    /// Última configuración de prueba de rendimiento (se reutiliza al abrir otra).
    perf_config: perf::PerfConfig,
}

/// Ventana de prueba de rendimiento.
struct PerfState {
    request: Request,
    auth: Auth,
    vars: Vars,
    /// Colección del request (para los secretos de la bóveda).
    col: Option<u64>,
    environment: String,
    config: perf::PerfConfig,
    handle: Option<perf::PerfHandle>,
    /// Configuración con la que se lanzó la prueba en curso o la última.
    running_config: perf::PerfConfig,
    started: Option<Instant>,
    started_at: String,
    samples: Vec<perf::Sample>,
    skipped: Vec<(f64, u64)>,
    /// Por segundo: (enviados, errores, suma de latencias en ms) para la vista en vivo.
    live: Vec<(u64, u64, f64)>,
    errors: u64,
    report: Option<perf::PerfReport>,
}

/// Ajustes de la app que se guardan junto a los datos.
#[derive(serde::Serialize, serde::Deserialize)]
struct Settings {
    #[serde(default = "default_dark")]
    dark: bool,
}

fn default_dark() -> bool {
    true
}

/// Tema claro y oscuro: superficies neutras, texto "negro CIB", controles redondeados y
/// el amarillo reservado para la acción principal y lo seleccionado.
fn apply_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_visuals_of(egui::Theme::Dark, theme_visuals(true));
    ctx.set_visuals_of(egui::Theme::Light, theme_visuals(false));
    ctx.set_theme(if dark {
        egui::ThemePreference::Dark
    } else {
        egui::ThemePreference::Light
    });
    ctx.global_style_mut(|s| {
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.interact_size.y = 24.0;
        s.spacing.menu_margin = egui::Margin::same(8);
        s.spacing.window_margin = egui::Margin::same(14);
    });
}

fn theme_visuals(dark: bool) -> egui::Visuals {
    use egui::{CornerRadius, Stroke};
    let rgb = Color32::from_rgb;
    let mut v = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let (text, weak, panel, window, field, faint, line) = if dark {
        (
            rgb(242, 242, 240),
            rgb(160, 158, 155),
            rgb(24, 23, 22),
            rgb(36, 34, 33),
            rgb(16, 15, 14),
            rgb(31, 30, 29),
            rgb(64, 62, 60),
        )
    } else {
        (
            INK,
            rgb(88, 89, 91),
            rgb(246, 246, 246),
            Color32::WHITE,
            Color32::WHITE,
            rgb(240, 240, 240),
            rgb(214, 214, 214),
        )
    };
    v.panel_fill = panel;
    v.window_fill = window;
    v.extreme_bg_color = field;
    v.faint_bg_color = faint;
    v.weak_text_color = Some(weak);
    v.hyperlink_color = if dark { YELLOW } else { INK };
    v.window_stroke = Stroke::new(1.0, line);
    v.window_corner_radius = CornerRadius::same(16);
    v.menu_corner_radius = CornerRadius::same(12);
    v.selection.bg_fill = if dark {
        YELLOW.gamma_multiply(0.85)
    } else {
        YELLOW
    };
    v.selection.stroke = Stroke::new(1.0, INK);
    v.text_cursor.stroke = Stroke::new(2.0, if dark { YELLOW } else { INK });

    let round = CornerRadius::same(12);
    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, line);
    w.noninteractive.fg_stroke = Stroke::new(1.0, text);
    w.noninteractive.corner_radius = round;
    // Botones secundarios: contorno fino, como los botones "pastilla" sin relleno.
    w.inactive.weak_bg_fill = if dark {
        rgb(44, 42, 41)
    } else {
        Color32::WHITE
    };
    w.inactive.bg_fill = if dark {
        rgb(52, 50, 48)
    } else {
        rgb(232, 232, 232)
    };
    w.inactive.bg_stroke = Stroke::new(1.0, line);
    w.inactive.fg_stroke = Stroke::new(1.0, text);
    w.inactive.corner_radius = round;
    w.hovered.weak_bg_fill = if dark { rgb(60, 57, 54) } else { YELLOW_SOFT };
    w.hovered.bg_fill = w.hovered.weak_bg_fill;
    w.hovered.bg_stroke = Stroke::new(1.0, if dark { YELLOW } else { INK });
    w.hovered.fg_stroke = Stroke::new(1.5, text);
    w.hovered.corner_radius = round;
    // egui usa el color de texto de «active» también para todo el texto en negrita (strong):
    // en oscuro debe ser claro o los títulos se pierden sobre el fondo.
    w.active.weak_bg_fill = if dark { rgb(78, 70, 30) } else { YELLOW };
    w.active.bg_fill = w.active.weak_bg_fill;
    w.active.bg_stroke = Stroke::new(1.0, if dark { YELLOW } else { INK });
    w.active.fg_stroke = Stroke::new(2.0, if dark { rgb(250, 250, 248) } else { INK });
    w.active.corner_radius = round;
    w.open.weak_bg_fill = if dark { rgb(60, 57, 54) } else { YELLOW_SOFT };
    w.open.bg_stroke = Stroke::new(1.0, if dark { YELLOW } else { INK });
    w.open.fg_stroke = Stroke::new(1.0, text);
    w.open.corner_radius = round;
    // Sensación de botón físico: al pasar el ratón crece un poco y al presionarlo se hunde
    // (se achica). La expansión no mueve el diseño: solo cambia lo que se pinta.
    w.inactive.expansion = 0.0;
    w.hovered.expansion = 1.0;
    w.active.expansion = -1.0;
    w.open.expansion = 0.0;
    v
}

/// Botón con color propio (`.fill`) que también se oscurece al presionarlo; los demás
/// botones lo hacen con los colores del tema.
struct Pressable<'a> {
    button: egui::Button<'a>,
    radius: u8,
}

impl egui::Widget for Pressable<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let response = ui.add(self.button);
        if response.is_pointer_button_down_on() && ui.is_enabled() {
            let r = response.rect.shrink(1.0);
            ui.painter().rect_filled(r, egui::CornerRadius::same(self.radius), Color32::from_black_alpha(46));
        } else if response.hovered() && ui.is_enabled() {
            let r = response.rect.expand(1.0);
            ui.painter().rect_filled(r, egui::CornerRadius::same(self.radius), Color32::from_white_alpha(18));
        }
        response
    }
}

/// Envuelve un botón con color propio para que reaccione al presionarlo.
fn pressable(button: egui::Button<'_>) -> Pressable<'_> {
    Pressable { button, radius: 12 }
}

/// Filas nombre → valor (headers, variables): el nombre en una columna fija a la izquierda y
/// el valor usa el resto del ancho, partido en varias líneas si hace falta.
fn kv_rows(ui: &mut egui::Ui, rows: &[(String, String)]) {
    let key_w = (ui.available_width() * 0.34).clamp(120.0, 300.0);
    for (i, (k, v)) in rows.iter().enumerate() {
        let fill = if i % 2 == 0 { ui.visuals().faint_bg_color } else { Color32::TRANSPARENT };
        egui::Frame::new().fill(fill).corner_radius(4.0).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(egui::vec2(key_w, 0.0), Layout::left_to_right(Align::Min), |ui| {
                    ui.set_width(key_w);
                    ui.add(egui::Label::new(RichText::new(k).monospace().strong()).truncate()).on_hover_text(k);
                });
                ui.add(egui::Label::new(RichText::new(v).monospace()).wrap().selectable(true));
            });
        });
    }
}

/// Botón de la acción principal: pastilla amarilla con texto oscuro (se hunde al presionarlo).
fn primary_button(text: impl Into<String>) -> Pressable<'static> {
    Pressable {
        button: egui::Button::new(RichText::new(text.into()).strong().color(INK))
            .fill(YELLOW)
            .stroke(egui::Stroke::NONE)
            .corner_radius(egui::CornerRadius::same(255))
            .min_size(egui::vec2(0.0, 28.0)),
        radius: 255,
    }
}

/// Color de acento para texto y trazos: el amarillo no se lee sobre fondo blanco.
fn accent_ink(dark: bool) -> Color32 {
    if dark {
        YELLOW
    } else {
        Color32::from_rgb(166, 124, 0)
    }
}

/// Fuentes: las de egui más los iconos de línea Phosphor (licencia MIT).
/// En Windows usa Segoe UI (la fuente del sistema, más cómoda de leer) y Cascadia Mono para el
/// código; se leen del sistema, no se distribuyen. Si no están, quedan las de egui.
fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let fonts_dir = std::env::var_os("WINDIR").map(|w| std::path::PathBuf::from(w).join("Fonts"));
    let mut load = |family: egui::FontFamily, key: &str, files: &[&str]| {
        let Some(dir) = &fonts_dir else { return };
        if let Some(bytes) = files.iter().find_map(|f| std::fs::read(dir.join(f)).ok()) {
            fonts
                .font_data
                .insert(key.into(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, key.into());
        }
    };
    load(
        egui::FontFamily::Proportional,
        "system-ui",
        &["segoeui.ttf"],
    );
    load(
        egui::FontFamily::Monospace,
        "system-mono",
        &["CascadiaMono.ttf", "consola.ttf"],
    );
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|s| {
        use egui::{FontFamily::*, FontId};
        s.text_styles = [
            (TextStyle::Small, FontId::new(11.5, Proportional)),
            (TextStyle::Body, FontId::new(14.0, Proportional)),
            (TextStyle::Button, FontId::new(14.0, Proportional)),
            (TextStyle::Heading, FontId::new(19.0, Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, Monospace)),
        ]
        .into();
    });
}

fn status_color(dark: bool, status: u16) -> Color32 {
    match (status, dark) {
        (200..=299, true) => Color32::from_rgb(107, 221, 154),
        (200..=299, false) => Color32::from_rgb(0, 140, 70),
        (300..=399, true) => Color32::from_rgb(116, 174, 246),
        (300..=399, false) => Color32::from_rgb(0, 90, 190),
        (400..=499, true) => Color32::from_rgb(255, 170, 80),
        (400..=499, false) => Color32::from_rgb(190, 100, 0),
        (_, true) => ERROR_RED,
        (_, false) => Color32::from_rgb(200, 40, 40),
    }
}

fn method_color(dark: bool, method: &str) -> Color32 {
    match (method, dark) {
        ("GET", true) => Color32::from_rgb(107, 221, 154),
        ("GET", false) => Color32::from_rgb(0, 140, 70),
        ("POST", true) => Color32::from_rgb(255, 228, 126),
        ("POST", false) => Color32::from_rgb(170, 115, 0),
        ("PUT", true) => Color32::from_rgb(116, 174, 246),
        ("PUT", false) => Color32::from_rgb(0, 90, 190),
        ("PATCH", true) => Color32::from_rgb(192, 168, 225),
        ("PATCH", false) => Color32::from_rgb(120, 70, 170),
        ("DELETE", true) => Color32::from_rgb(247, 154, 142),
        ("DELETE", false) => Color32::from_rgb(200, 40, 40),
        _ => Color32::GRAY,
    }
}

fn method_label(ui: &mut egui::Ui, method: &str) {
    let short = if method == "DELETE" { "DEL" } else { method };
    ui.add_sized(
        [44.0, 18.0],
        egui::Label::new(
            RichText::new(short)
                .small()
                .strong()
                .color(method_color(ui.visuals().dark_mode, method)),
        ),
    );
}

fn ensure_trailing(rows: &mut Vec<KeyValue>) {
    if rows.last().is_none_or(|r| !r.is_empty()) {
        rows.push(KeyValue::empty());
    }
}

/// URL sin esquema y recortada, para listas.
fn short_url(url: &str, max: usize) -> String {
    let s = url.split_once("://").map_or(url, |(_, r)| r);
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max).collect::<String>())
    } else if s.is_empty() {
        "(sin URL)".into()
    } else {
        s.to_string()
    }
}

fn build_body_view(
    id: u64,
    resp: &HttpResponse,
    fmt: BodyFormat,
    mode: ViewMode,
    font: egui::FontId,
    dark: bool,
) -> BodyView {
    let mut v = BodyView {
        key: (id, fmt, mode, dark),
        text: String::new(),
        job: None,
        line_numbers: String::new(),
        rows: vec![],
        warning: None,
        json: None,
        html: None,
    };
    let body = &resp.body;
    let pal = format::palette(dark);
    let pretty_into = |v: &mut BodyView| match format::pretty(fmt, body) {
        Ok(t) => {
            if t.len() <= format::MAX_HIGHLIGHT {
                v.job = Some(format::highlight(fmt, &t, font.clone(), pal));
                let lines = t.lines().count().max(1);
                let width = lines.to_string().len();
                v.line_numbers = (1..=lines)
                    .map(|n| format!("{n:>width$}"))
                    .collect::<Vec<_>>()
                    .join("\n");
            } else if t.len() <= format::MAX_COLORED {
                v.rows = format::split_lines(&format::highlight(fmt, &t, font.clone(), pal));
            }
            v.text = t;
        }
        Err(e) => {
            v.warning = Some(e);
            v.text = body.clone();
        }
    };
    match (mode, fmt) {
        (ViewMode::Raw, _) => v.text = body.clone(),
        (ViewMode::Pretty, _) | (ViewMode::Preview, BodyFormat::Xml) => pretty_into(&mut v),
        (ViewMode::Preview, BodyFormat::Json) => {
            v.text = body.clone();
            match serde_json::from_str(body) {
                Ok(json) => v.json = Some(json),
                Err(e) => v.warning = Some(format!("No es JSON válido: {e}")),
            }
        }
        (ViewMode::Preview, BodyFormat::Html) => {
            v.text = body.clone();
            v.html = Some(format::html_preview(body));
        }
        (ViewMode::Preview, _) => v.text = body.clone(),
    }
    v
}

/// Recuadro con fondo de "editor de código" que ocupa todo el espacio disponible.
fn code_block(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::canvas(ui.style())
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            add_contents(ui);
        });
}

/// Extensión de archivo para guardar un body binario.
fn binary_extension(content_type: &str) -> &'static str {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match ct.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/x-icon" | "image/vnd.microsoft.icon" => "ico",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "application/gzip" | "application/x-gzip" => "gz",
        _ => "bin",
    }
}

/// Variables en modo tabla o en modo JSON. Devuelve el nombre si el JSON pegado lo trae.
fn vars_editor(
    ui: &mut egui::Ui,
    id: &str,
    vars: &mut Vec<KeyValue>,
    json: &mut JsonEdit,
    sel: Option<u64>,
) -> Option<String> {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut json.on, false, "\u{E476} Tabla");
        ui.selectable_value(&mut json.on, true, "\u{E860} JSON");
    });
    ui.add_space(2.0);
    if !json.on {
        json.for_sel = None;
        kv_table(ui, id, vars);
        return None;
    }
    // Al entrar en modo JSON (o cambiar de entorno) se rellena con las variables actuales.
    if json.for_sel != Some(sel) {
        json.text = if vars.iter().any(|v| !v.key.trim().is_empty()) {
            vars_to_json(vars)
        } else {
            String::new()
        };
        json.error = None;
        json.for_sel = Some(sel);
    }
    ui.weak("Pega un objeto JSON con las variables. También vale un entorno exportado de Postman.");
    let r = ui.add(
        TextEdit::multiline(&mut json.text)
            .id_salt((id, "json"))
            .code_editor()
            .desired_rows(12)
            .desired_width(f32::INFINITY)
            .hint_text("{\n  \"base_url\": \"https://api.ejemplo.com\",\n  \"token\": \"abc123\",\n  \"timeout\": 30\n}"),
    );
    let mut name = None;
    if r.changed() {
        match vars_from_json(&json.text) {
            Ok((n, parsed)) => {
                // Conserva desactivadas las variables que ya lo estaban.
                let old = std::mem::take(vars);
                *vars = parsed
                    .into_iter()
                    .map(|mut kv| {
                        if old.iter().any(|o| o.key == kv.key && !o.enabled) {
                            kv.enabled = false;
                        }
                        kv
                    })
                    .collect();
                ensure_trailing(vars);
                json.error = None;
                name = n;
            }
            Err(e) => json.error = Some(e),
        }
    }
    match &json.error {
        Some(e) => {
            ui.colored_label(
                ERROR_RED,
                format!("\u{E4F8} {e}. Se conservan las últimas variables válidas."),
            );
        }
        None => {
            let n = vars.iter().filter(|v| !v.key.trim().is_empty()).count();
            ui.weak(format!("\u{E184} {n} variable(s)"));
        }
    }
    name
}

/// Fila del árbol de colecciones: contenido a la izquierda (recortado con «…» si no cabe)
/// y el botón «⋯» con las acciones a la derecha, como en Postman.
fn tree_row<R>(
    ui: &mut egui::Ui,
    content: impl FnOnce(&mut egui::Ui) -> R,
    menu: impl FnOnce(&mut egui::Ui),
) -> R {
    let hovered = ui.rect_contains_pointer(ui.max_rect());
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.scope(|ui| {
            let visuals = ui.visuals_mut();
            let color = if hovered {
                visuals.strong_text_color()
            } else {
                visuals.weak_text_color()
            };
            visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            visuals.widgets.inactive.bg_stroke = egui::Stroke::NONE;
            ui.menu_button(
                RichText::new("\u{E1FE}").strong().size(16.0).color(color),
                |ui| {
                    ui.set_min_width(200.0);
                    menu(ui);
                },
            )
            .response
            .on_hover_text("Más acciones");
        });
        ui.with_layout(Layout::left_to_right(Align::Center), content)
            .inner
    })
    .inner
}

/// Una carpeta o colección (folder "") recibe un request arrastrado (de esta u otra colección).
fn drop_target(label: &egui::Response, col: u64, folder: &str, actions: &mut Vec<Action>) {
    if label.dnd_hover_payload::<DragReq>().is_some() {
        {
            let dark = label.ctx.global_style().visuals.dark_mode;
            label.ctx.layer_painter(label.layer_id).rect_stroke(label.rect.expand(2.0), 6.0, egui::Stroke::new(2.0, accent_ink(dark)), egui::StrokeKind::Outside);
        }
    }
    if let Some(p) = label.dnd_release_payload::<DragReq>() {
        actions.push(Action::DropOnFolder(*p, col, folder.to_string()));
    }
}

fn collection_menu(ui: &mut egui::Ui, col: &Collection, actions: &mut Vec<Action>) {
    let mut item = |ui: &mut egui::Ui, label: &str, action: Action| {
        if ui.button(label).clicked() {
            actions.push(action);
            ui.close();
        }
    };
    item(
        ui,
        "\u{E3D4} Añadir request",
        new_request_dialog(col.id, ""),
    );
    item(ui, "\u{E256} Añadir carpeta", new_folder_dialog(col.id, ""));
    ui.separator();
    item(
        ui,
        "\u{E3D0} Ejecutar colección (Runner)",
        Action::Run(col.id, None),
    );
    item(
        ui,
        "\u{E272} Variables y autenticación",
        Action::EditCollection(col.id, ColTab::Variables),
    );
    item(
        ui,
        "\u{E1BC} Scripts de la colección",
        Action::EditCollection(col.id, ColTab::Scripts),
    );
    item(
        ui,
        "\u{E4C0} Exportar (Postman v2.1)",
        Action::ExportCollection(col.id),
    );
    ui.separator();
    item(
        ui,
        "\u{E3B4} Renombrar",
        Action::Show(Dialog::Name {
            title: "Renombrar colección".into(),
            value: col.name.clone(),
            action: NameAction::RenameCollection(col.id),
        }),
    );
    item(
        ui,
        "\u{E4A6} Eliminar",
        Action::Show(Dialog::Confirm {
            message: format!(
                "¿Eliminar la colección «{}» y sus {} request(s)?",
                col.name,
                col.requests.len()
            ),
            action: ConfirmAction::DeleteCollection(col.id),
        }),
    );
}

fn folder_menu(
    ui: &mut egui::Ui,
    col: &Collection,
    sub: &str,
    count: usize,
    actions: &mut Vec<Action>,
) {
    let mut item = |ui: &mut egui::Ui, label: &str, enabled: bool, action: Action| {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            actions.push(action);
            ui.close();
        }
    };
    item(
        ui,
        "\u{E3D4} Añadir request",
        true,
        new_request_dialog(col.id, sub),
    );
    item(
        ui,
        "\u{E256} Añadir subcarpeta",
        true,
        new_folder_dialog(col.id, sub),
    );
    ui.separator();
    item(
        ui,
        "\u{E3D0} Ejecutar carpeta (Runner)",
        count > 0,
        Action::Run(col.id, Some(sub.to_string())),
    );
    let scripts = col
        .folder_scripts
        .iter()
        .find(|s| s.path == sub)
        .cloned()
        .unwrap_or_default();
    item(
        ui,
        "\u{E1BC} Scripts de la carpeta",
        true,
        Action::Show(Dialog::FolderScripts {
            col: col.id,
            path: sub.to_string(),
            pre: scripts.pre_request,
            post: scripts.post_response,
            kind: ScriptKind::Pre,
        }),
    );
    ui.separator();
    item(
        ui,
        "\u{E3B4} Renombrar",
        true,
        Action::Show(Dialog::Name {
            title: "Renombrar carpeta".into(),
            value: folder_name(sub).to_string(),
            action: NameAction::RenameFolder(col.id, sub.to_string()),
        }),
    );
    item(
        ui,
        "\u{E4A6} Eliminar",
        true,
        Action::Show(Dialog::Confirm {
            message: format!(
                "¿Eliminar la carpeta «{}» y sus {count} request(s)?",
                folder_name(sub)
            ),
            action: ConfirmAction::DeleteFolder(col.id, sub.to_string()),
        }),
    );
}

fn request_menu(ui: &mut egui::Ui, col: &Collection, req: &Request, actions: &mut Vec<Action>) {
    let mut item = |ui: &mut egui::Ui, label: &str, action: Action| {
        if ui.button(label).clicked() {
            actions.push(action);
            ui.close();
        }
    };
    item(
        ui,
        "\u{E5DE} Abrir en una pestaña",
        Action::Open(Opened::Saved(col.id, req.id)),
    );
    item(ui, "\u{E1CC} Duplicar", Action::Duplicate(col.id, req.id));
    item(
        ui,
        "\u{E256} Mover a carpeta…",
        Action::Show(Dialog::MoveRequest {
            col: col.id,
            req: req.id,
            folder: normalize_folder(&req.folder),
        }),
    );
    ui.separator();
    item(
        ui,
        "\u{E3B4} Renombrar",
        Action::Show(Dialog::Name {
            title: "Renombrar request".into(),
            value: req.name.clone(),
            action: NameAction::RenameRequest(col.id, req.id),
        }),
    );
    item(
        ui,
        "\u{E4A6} Eliminar",
        Action::Show(Dialog::Confirm {
            message: format!("¿Eliminar el request «{}»?", req.name),
            action: ConfirmAction::DeleteRequest(col.id, req.id),
        }),
    );
}

fn new_request_dialog(col: u64, folder: &str) -> Action {
    Action::Show(Dialog::Name {
        title: if folder.is_empty() {
            "Nuevo request".into()
        } else {
            format!("Nuevo request en «{}»", folder.replace('/', " / "))
        },
        value: "Nuevo request".into(),
        action: NameAction::NewRequest(col, folder.to_string()),
    })
}

fn new_folder_dialog(col: u64, parent: &str) -> Action {
    Action::Show(Dialog::Name {
        title: if parent.is_empty() {
            "Nueva carpeta".into()
        } else {
            format!("Nueva subcarpeta en «{}»", parent.replace('/', " / "))
        },
        value: "Nueva carpeta".into(),
        action: NameAction::NewFolder(col, parent.to_string()),
    })
}

/// Nombre de archivo sin caracteres que Windows no admite.
fn safe_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    if s.trim().is_empty() {
        "coleccion".into()
    } else {
        s.trim().to_string()
    }
}

/// Cookies de las cabeceras Set-Cookie: (nombre, valor, atributos).
fn parse_cookies(headers: &[(String, String)]) -> Vec<(String, String, String)> {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, v)| {
            let mut parts = v.split(';');
            let first = parts.next().unwrap_or("");
            let (name, value) = first.split_once('=').unwrap_or((first, ""));
            let attrs = parts
                .map(str::trim)
                .filter(|a| !a.is_empty())
                .collect::<Vec<_>>()
                .join("; ");
            (name.trim().to_string(), value.trim().to_string(), attrs)
        })
        .collect()
}

/// Editor de autenticación. `id` distingue varios editores visibles a la vez.
fn auth_editor(
    ui: &mut egui::Ui,
    id: &str,
    auth: &mut Auth,
    allow_inherit: bool,
    inherited: Option<&Auth>,
) -> bool {
    let mut changed = false;
    let mut kinds = vec![];
    if allow_inherit {
        kinds.push(Auth::Inherit);
    }
    kinds.extend([
        Auth::None,
        Auth::Bearer {
            token: String::new(),
        },
        Auth::Basic {
            username: String::new(),
            password: String::new(),
        },
        Auth::ApiKey {
            key: String::new(),
            value: String::new(),
            in_query: false,
        },
    ]);
    ui.horizontal(|ui| {
        ui.label("Tipo:");
        egui::ComboBox::from_id_salt((id, "auth-type"))
            .width(200.0)
            .selected_text(auth.label())
            .show_ui(ui, |ui| {
                for k in kinds {
                    let same = std::mem::discriminant(auth) == std::mem::discriminant(&k);
                    if ui.selectable_label(same, k.label()).clicked() && !same {
                        *auth = k;
                        changed = true;
                    }
                }
            });
    });
    ui.add_space(6.0);
    let field = |ui: &mut egui::Ui, label: &str, value: &mut String, secret: bool| {
        ui.label(label);
        let r = ui.add(
            TextEdit::singleline(value)
                .password(secret)
                .desired_width(360.0)
                .font(TextStyle::Monospace),
        );
        ui.end_row();
        r.changed()
    };
    egui::Grid::new((id, "auth-grid"))
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| match auth {
            Auth::Inherit => {
                ui.weak(format!(
                    "Se usa la de la colección: {}",
                    inherited.map_or("Sin autenticación", Auth::label)
                ));
                ui.end_row();
            }
            Auth::None => {
                ui.weak("No se envía autenticación.");
                ui.end_row();
            }
            Auth::Bearer { token } => changed |= field(ui, "Token", token, false),
            Auth::Basic { username, password } => {
                changed |= field(ui, "Usuario", username, false);
                changed |= field(ui, "Contraseña", password, true);
            }
            Auth::ApiKey {
                key,
                value,
                in_query,
            } => {
                changed |= field(ui, "Key", key, false);
                changed |= field(ui, "Value", value, false);
                ui.label("Añadir en");
                egui::ComboBox::from_id_salt((id, "apikey-in"))
                    .selected_text(if *in_query { "Query params" } else { "Header" })
                    .show_ui(ui, |ui| {
                        changed |= ui.selectable_value(in_query, false, "Header").changed();
                        changed |= ui
                            .selectable_value(in_query, true, "Query params")
                            .changed();
                    });
                ui.end_row();
            }
        });
    if !matches!(auth, Auth::Inherit | Auth::None) {
        ui.add_space(4.0);
        ui.weak("Puedes usar variables, por ejemplo {{token}}.");
    }
    changed
}

/// Abre el body en el navegador del sistema (vista previa completa de HTML).
fn open_in_browser(body: &str) -> Result<(), String> {
    let path = std::env::temp_dir().join("olloview-vista-previa.html");
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer")
        .arg(&path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

impl OlloViewApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let path = default_data_path();
        let history_path = path.with_file_name("historial.json");
        let dark = std::fs::read_to_string(path.with_file_name("ajustes.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Settings>(&t).ok())
            .map_or(true, |s| s.dark);
        install_fonts(&cc.egui_ctx);
        apply_theme(&cc.egui_ctx, dark);

        let vault_error = vault::init(&path).err();
        let (store, status) = match Store::load(&path) {
            Ok(store) => (store, String::new()),
            // Datos de otra versión: se repara lo que no se entiende (con copia del original).
            Err(_) if std::fs::read_to_string(&path).ok().and_then(|t| Store::from_json_lenient(&t).ok()).is_some() => {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let (store, repairs) = Store::from_json_lenient(&text).unwrap_or_default();
                let backup = path.with_extension("json.antes-de-reparar");
                let _ = std::fs::copy(&path, &backup);
                (
                    store,
                    format!("\u{E4E0} Se repararon {} dato(s) que no encajaban con esta versión (quedaron por defecto). Copia del original: {}", repairs.len(), backup.display()),
                )
            }
            Err(e) => {
                // No sobrescribimos un archivo dañado: se aparta con otro nombre.
                let backup = path.with_extension("json.corrupto");
                let _ = std::fs::rename(&path, &backup);
                (
                    Store::default(),
                    format!(
                        "No se pudo leer el archivo de datos ({e}). Se guardó una copia en {}",
                        backup.display()
                    ),
                )
            }
        };

        Self {
            store,
            path,
            history: History::load(&history_path),
            history_path,
            opened: None,
            draft: None,
            dirty: false,
            filter: String::new(),
            side_tab: SideTab::Collections,
            tab: Tab::Params,
            headers_as_json: false,
            headers_json: Default::default(),
            dialog: None,
            toast: None,
            status: match vault_error {
                Some(e) => format!("\u{E4E0} Bóveda de secretos no disponible: {e}"),
                None => status,
            },
            shown: None,
            pending: None,
            resp_tab: RespTab::Body,
            view_mode: ViewMode::Pretty,
            body_format: BodyFormat::Auto,
            body_view: None,
            tree_force: None,
            dark,
            tabs: vec![],
            active: 0,
            test_results: Default::default(),
            runner: None,
            console_logs: Default::default(),
            script_kind: ScriptKind::Pre,
            perf: None,
            perf_config: Default::default(),
            mocks: Default::default(),
            flows: Default::default(),
            pending_import: None,
            renaming: None,
        }
    }

    fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.dark = !self.dark;
        apply_theme(ctx, self.dark);
        let json = serde_json::to_string(&Settings { dark: self.dark }).unwrap_or_default();
        let _ = std::fs::write(self.path.with_file_name("ajustes.json"), json);
    }

    fn selected(&self) -> Option<(u64, u64)> {
        match self.opened {
            Some(Opened::Saved(c, r)) => Some((c, r)),
            _ => None,
        }
    }

    fn persist(&mut self) {
        if let Err(e) = self.store.save(&self.path) {
            self.status = format!("Error al guardar: {e}");
        }
    }

    fn persist_history(&mut self) {
        if let Err(e) = self.history.save(&self.history_path) {
            self.status = format!("Error al guardar el historial: {e}");
        }
    }

    // ---------- Envío HTTP ----------

    /// Colección de la que viene lo abierto (para sus variables y su auth).
    fn source_of(&self, origin: Opened) -> Option<(u64, u64)> {
        match origin {
            Opened::Saved(c, r) => Some((c, r)),
            Opened::History(h) => self.history.get(h).and_then(|e| e.source),
        }
    }

    /// Request listo para enviar: variables sustituidas y auth aplicada.
    fn prepared(&self, req: &Request, col: Option<u64>) -> Prepared {
        let collection = col.and_then(|c| self.store.collection(c));
        let auth = prepare::effective_auth(req, collection);
        let mut p = prepare::prepare(req, auth, &Vars::for_store(&self.store, col));
        // Para mostrar y generar código: los secretos quedan como {{vault:nombre}}.
        vault::Resolver::new(&self.store, col, false).apply(&mut p);
        p
    }

    fn start_send(&mut self, ctx: &egui::Context) {
        if self.pending.is_some() {
            self.status = "Espera a que termine el envío en curso (o cancélalo).".into();
            return;
        }
        let (Some(origin), Some(draft)) = (self.opened, self.draft.as_ref()) else {
            return;
        };
        let request = draft.cleaned();
        let source = self.source_of(origin);
        let prepared = self.prepared(&request, source.map(|(c, _)| c));
        self.status = if prepared.missing.is_empty() {
            String::new()
        } else {
            format!(
                "\u{E4E0} Variables sin definir (se envían tal cual): {}",
                prepared
                    .missing
                    .iter()
                    .map(|m| format!("{{{{{m}}}}}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        // Scripts pre-request → envío → post-response, en segundo plano.
        let ctx = ctx.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let store = self.store.clone();
        let req = request.clone();
        let col = source.map(|(c, _)| c);
        std::thread::spawn(move || {
            let _ = tx.send(script::exchange(&store, col, &req, (1, 1), http::send));
            ctx.request_repaint();
        });
        let _ = prepared;
        self.pending = Some(Pending {
            origin,
            source,
            request,
            rx,
            started: Instant::now(),
        });
    }

    fn open_code_dialog(&mut self) {
        let (Some(origin), Some(draft)) = (self.opened, self.draft.as_ref()) else {
            return;
        };
        let request = draft.cleaned();
        let prepared = self.prepared(&request, self.source_of(origin).map(|(c, _)| c));
        let lang = codegen::Lang::Curl;
        let code = codegen::generate(lang, &prepared);
        self.dialog = Some(Dialog::Code(CodeState {
            prepared,
            lang,
            code,
        }));
    }

    fn import_postman_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Importar colección o entorno de Postman")
            .add_filter("Postman (JSON)", &["json"])
            .pick_file()
        else {
            return;
        };
        let result = std::fs::read_to_string(&path)
            .map_err(|e| format!("No se pudo leer el archivo: {e}"))
            .and_then(|text| postman::import(&text, &mut || self.store.new_id()));
        match result {
            Ok(postman::Imported::Collection(c)) => {
                self.status = format!(
                    "Importada la colección «{}» ({} requests)",
                    c.name,
                    c.requests.len()
                );
                self.store.collections.push(c);
                self.side_tab = SideTab::Collections;
            }
            Ok(postman::Imported::Environment(e)) => {
                self.status = format!(
                    "Importado el entorno «{}» ({} variables). Actívalo arriba a la derecha.",
                    e.name,
                    e.values.len()
                );
                self.store.environments.push(e);
            }
            Err(e) => {
                self.status = e;
                return;
            }
        }
        self.persist();
    }

    fn export_collection(&mut self, id: u64) {
        let Some(col) = self.store.collection(id) else {
            return;
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Exportar colección (formato Postman v2.1)")
            .set_file_name(format!(
                "{}.postman_collection.json",
                safe_file_name(&col.name)
            ))
            .add_filter("Postman (JSON)", &["json"])
            .save_file()
        else {
            return;
        };
        self.status = match std::fs::write(&path, postman::export_collection(col)) {
            Ok(()) => format!("Colección exportada a {}", path.display()),
            Err(e) => format!("No se pudo exportar: {e}"),
        };
    }

    /// Exportar todo: si la bóveda tiene secretos y contraseña, la pide antes.
    fn export_all(&mut self) {
        if self.store.secrets.is_empty() || self.store.vault_password.is_empty() {
            self.export_all_to_file(None);
            return;
        }
        self.dialog = Some(Dialog::ExportVault(VaultPrompt {
            message: format!("La exportación incluirá los {} secreto(s) de la bóveda, cifrados con la contraseña que configuraste. Escríbela para continuar.", self.store.secrets.len()),
            ..Default::default()
        }));
    }

    /// Con `password` (ya comprobada) la exportación incluye la bóveda.
    fn export_all_to_file(&mut self, password: Option<&str>) {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M").to_string();
        let Some(path) = rfd::FileDialog::new()
            .set_title("Exportar todo olloView")
            .set_file_name(format!("olloView-{stamp}.olloview.json"))
            .add_filter("Exportación de olloView", &["json"])
            .save_file()
        else {
            return;
        };
        let written = backup::export(&self.store, &backup::ExportSettings { dark: self.dark }, password).and_then(|t| std::fs::write(&path, t).map_err(|e| e.to_string()));
        match written {
            Ok(()) => {
                let n = self.store.secrets.len();
                let secrets = if n == 0 {
                    String::new()
                } else if password.is_some() {
                    format!(" Incluye {n} secreto(s) de la bóveda cifrados: necesitarás la contraseña para importarlos.")
                } else if self.store.vault_password.is_empty() {
                    format!(" No incluye los {n} secreto(s) de la bóveda: para llevarlos, configura una contraseña en Herramientas → Bóveda de secretos.")
                } else {
                    format!(" No incluye los {n} secreto(s) de la bóveda.")
                };
                self.notify(true, "Exportación lista", format!("Se guardó en {}. Puede contener tokens o contraseñas de tus entornos: guárdala en un lugar seguro.{secrets}", path.display()));
            }
            Err(e) => self.notify(false, "No se pudo exportar", e),
        }
    }

    fn import_all(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Importar todo olloView")
            .add_filter("Exportación de olloView", &["json"])
            .pick_file()
        else {
            return;
        };
        let imported = std::fs::read_to_string(&path).map_err(|e| format!("No se pudo leer el archivo: {e}")).and_then(|t| backup::import(&t));
        match imported {
            Ok(imp) => {
                let s = &imp.store;
                let mut message = format!(
                    "Se reemplazarán tus datos por los del archivo: {} colecciones, {} entornos, {} flujos, {} mocks y {} paquetes.",
                    s.collections.len(),
                    s.environments.len(),
                    s.flows.len(),
                    s.mocks.len(),
                    s.packages.len()
                );
                if let Some(v) = &imp.from_version {
                    message.push_str(&format!(" Exportado con olloView {v}."));
                }
                if !imp.repairs.is_empty() {
                    message.push_str(&format!(" Se repararon {} dato(s) que no encajaban con esta versión (quedan por defecto).", imp.repairs.len()));
                }
                message.push_str(" El historial y los secretos de la bóveda de este equipo se conservan, y antes se guarda una copia de seguridad de tus datos actuales.");
                self.dialog = Some(if imp.vault.is_some() {
                    message.push_str("\n\nEl archivo trae una bóveda cifrada: escribe la contraseña con la que se exportó. Sus secretos se suman a los tuyos; si uno tiene el mismo nombre, queda el del archivo.");
                    Dialog::ImportVault(VaultPrompt { message, ..Default::default() })
                } else {
                    message.push_str(" ¿Continuar?");
                    Dialog::Confirm { message, action: ConfirmAction::ImportAll }
                });
                self.pending_import = Some(imp);
            }
            Err(e) => self.notify(false, "No se pudo importar", e),
        }
    }

    fn apply_import(&mut self, ctx: &egui::Context) {
        let Some(imp) = self.pending_import.take() else { return };
        // Copia de seguridad de los datos actuales.
        let backup_path = self.path.with_file_name(format!("colecciones-antes-de-importar-{}.json", chrono::Local::now().format("%Y%m%d-%H%M").to_string()));
        if let Err(e) = self.store.save(&backup_path) {
            self.notify(false, "No se importó", format!("No se pudo guardar la copia de seguridad: {e}"));
            return;
        }
        let mut secrets = std::mem::take(&mut self.store.secrets);
        let mut vault_password = std::mem::take(&mut self.store.vault_password);
        let mut vault_detail = String::new();
        if let Some(unlocked) = imp.unlocked {
            // Equipo sin contraseña: queda la del archivo, así la bóveda se puede volver a exportar.
            if vault_password.is_empty() {
                vault_password = unlocked.password.clone();
                vault_detail = " La contraseña del archivo queda como contraseña de tu bóveda.".into();
            }
            let (added, replaced) = backup::merge_secrets(&mut secrets, unlocked);
            vault_detail = format!(" Bóveda: {added} secreto(s) añadidos y {replaced} reemplazados.{vault_detail}");
        } else if imp.vault.is_some() {
            vault_detail = " La bóveda del archivo no se importó.".into();
        }
        self.store = imp.store;
        self.store.secrets = secrets;
        self.store.vault_password = vault_password;
        self.store.fix_ids();
        if let Some(env) = self.store.active_env {
            if !self.store.environments.iter().any(|e| e.id == env) {
                self.store.active_env = None;
            }
        }
        if let Some(s) = imp.settings {
            if s.dark != self.dark {
                self.toggle_theme(ctx);
            }
        }
        self.clear_editor();
        self.flows = Default::default();
        self.persist();
        let mut detail = format!("Copia de tus datos anteriores: {}.", backup_path.display());
        if !imp.repairs.is_empty() {
            detail = format!("Se repararon {} dato(s). {detail}", imp.repairs.len());
        }
        if imp.dropped_secrets > 0 {
            detail.push_str(&format!(" {} secreto(s) del archivo no se importaron (son de otro equipo).", imp.dropped_secrets));
        }
        detail.push_str(&vault_detail);
        self.notify(true, "Datos importados", detail);
    }

    fn env_dialog(&self) -> Dialog {
        Dialog::Environments(EnvState {
            envs: self.store.environments.clone(),
            globals: self.store.globals.clone(),
            sel: self
                .store
                .active_env
                .or_else(|| self.store.environments.first().map(|e| e.id)),
            json: JsonEdit::default(),
        })
    }

    fn poll_response(&mut self) {
        let Some(p) = &self.pending else { return };
        match p.rx.try_recv() {
            Ok(ex) => {
                let p = self.pending.take().unwrap();
                let col = p.source.map(|(c, _)| c);
                let result = ex.result;
                // Tests y variables a guardar, con las variables tal como estaban al enviar.
                let mut tests = vec![];
                let mut saved = vec![];
                if let Ok(resp) = &result {
                    tests = checks::run_tests(
                        &p.request.tests,
                        resp,
                        &Vars::for_store(&self.store, col),
                    );
                }
                tests.extend(ex.tests);
                for change in &ex.changes {
                    if let Some(place) = script::apply_change(&mut self.store, col, change) {
                        saved.push(match &change.value {
                            Some(_) => format!("{{{{{}}}}} → {place}", change.name),
                            None => format!("{{{{{}}}}} borrada de {place}", change.name),
                        });
                    }
                }
                if let Ok(resp) = &result {
                    for (scope, name, value) in checks::run_extractions(&p.request.extract, resp) {
                        let place = checks::set_var(&mut self.store, col, scope, &name, &value);
                        saved.push(format!("{{{{{name}}}}} → {place}"));
                    }
                }
                let id = self.history.push(p.source, p.request, result);
                let script_errors = ex.console.iter().filter(|c| c.level == "error").count();
                if !ex.console.is_empty() {
                    self.console_logs.insert(id, ex.console);
                }
                if !tests.is_empty() {
                    let failed = tests.iter().filter(|t| !t.passed).count();
                    self.status = if failed == 0 {
                        format!("\u{E184} {} test(s) correctos", tests.len())
                    } else {
                        format!("\u{E4F8} {failed} de {} test(s) fallaron", tests.len())
                    };
                    self.test_results.insert(id, tests);
                }
                if !saved.is_empty() {
                    self.status = format!(
                        "{}  ·  Variables guardadas: {}",
                        self.status,
                        saved.join(", ")
                    )
                    .trim_start_matches("  ·  ")
                    .to_string();
                    self.persist();
                }
                if script_errors > 0 {
                    self.status = format!(
                        "\u{E4E0} {script_errors} error(es) en los scripts: mira la pestaña Consola  ·  {}",
                        self.status
                    );
                    self.resp_tab = RespTab::Console;
                }
                if self.opened == Some(p.origin) {
                    self.shown = Some(id);
                }
                for t in self.tabs.iter_mut().filter(|t| t.opened == p.origin) {
                    t.shown = Some(id);
                }
                self.persist_history();
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.pending = None,
        }
    }

    // ---------- Panel de respuesta ----------

    fn response_view(&mut self, ui: &mut egui::Ui) {
        let sending = self
            .pending
            .as_ref()
            .filter(|p| Some(p.origin) == self.opened)
            .map(|p| p.started);
        let mut cancel = false;
        let mut make_mock = false;
        let entry = self.shown.and_then(|id| self.history.get(id)).cloned();

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.strong("Respuesta");
            ui.add_space(12.0);
            if let Some(started) = sending {
                ui.spinner();
                ui.weak(format!(
                    "Enviando… {:.1} s",
                    started.elapsed().as_secs_f32()
                ));
                if ui.button("Cancelar").clicked() {
                    cancel = true;
                }
                ui.ctx().request_repaint_after(Duration::from_millis(100));
            } else if let Some(e) = &entry {
                if let Some(r) = &e.response {
                    ui.label(
                        RichText::new(format!("{} {}", r.status, r.reason))
                            .strong()
                            .color(status_color(ui.visuals().dark_mode, r.status)),
                    );
                    ui.separator();
                    ui.weak(format!("{} ms", r.elapsed_ms));
                    ui.separator();
                    ui.weak(http::format_size(r.size));
                    ui.separator();
                }
                ui.weak(format!(
                    "{} {}",
                    history::day_label(e.timestamp),
                    history::time_label(e.timestamp)
                ));
                if e.response.is_some() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .small_button("\u{E1BC} Crear mock")
                            .on_hover_text("Convierte esta respuesta en un mock (Herramientas → Mocks)")
                            .clicked()
                        {
                            make_mock = true;
                        }
                    });
                }
            }
        });
        if make_mock {
            if let Some(e) = &entry {
                self.mock_from_entry(e);
            }
        }
        if cancel {
            self.pending = None; // el hilo termina solo; su resultado se descarta
        }
        ui.separator();

        if sending.is_some() {
            return;
        }
        let Some(entry) = entry else {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.weak("Pulsa Enviar (Ctrl+Enter) para ver aquí la respuesta.")
            });
            return;
        };
        let Some(resp) = entry.response else {
            ui.add_space(10.0);
            ui.colored_label(
                ERROR_RED,
                RichText::new(entry.error.unwrap_or_default()).size(15.0),
            );
            if let Some(lines) = self.console_logs.get(&entry.id) {
                ui.add_space(8.0);
                ui.strong("\u{EAE8} Consola de los scripts");
                console_view(ui, lines);
            }
            return;
        };

        // Pestañas Body / Headers
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.resp_tab, RespTab::Body, "Body");
            ui.selectable_value(
                &mut self.resp_tab,
                RespTab::Headers,
                format!("Headers ({})", resp.headers.len()),
            );
            let cookies = parse_cookies(&resp.headers);
            ui.selectable_value(
                &mut self.resp_tab,
                RespTab::Cookies,
                format!("Cookies ({})", cookies.len()),
            );
            if self.test_results.contains_key(&entry.id)
                || entry.request.tests.iter().any(|t| t.enabled)
            {
                let results = self.test_results.entry(entry.id).or_insert_with(|| {
                    checks::run_tests(
                        &entry.request.tests,
                        &resp,
                        &Vars::for_store(&self.store, entry.source.map(|(c, _)| c)),
                    )
                });
                let passed = results.iter().filter(|t| t.passed).count();
                let dark = ui.visuals().dark_mode;
                let color = if passed == results.len() {
                    status_color(dark, 200)
                } else {
                    status_color(dark, 500)
                };
                ui.selectable_value(
                    &mut self.resp_tab,
                    RespTab::Tests,
                    RichText::new(format!("Tests ({passed}/{})", results.len())).color(color),
                );
            }
            if let Some(lines) = self.console_logs.get(&entry.id) {
                let errors = lines.iter().any(|l| l.level == "error");
                let label = RichText::new(format!("\u{EAE8} Consola ({})", lines.len()));
                let label = if errors {
                    label.color(status_color(ui.visuals().dark_mode, 500))
                } else {
                    label
                };
                ui.selectable_value(&mut self.resp_tab, RespTab::Console, label);
            }
        });

        if self.resp_tab == RespTab::Console {
            match self.console_logs.get(&entry.id) {
                Some(lines) => console_view(ui, lines),
                None => {
                    ui.add_space(10.0);
                    ui.weak("Los scripts de este request no escribieron nada en la consola.");
                }
            }
            return;
        }

        if self.resp_tab == RespTab::Tests {
            let Some(results) = self.test_results.get(&entry.id) else {
                ui.add_space(10.0);
                ui.weak("Este request no tiene tests. Añádelos en la pestaña Tests (reglas) o con pm.test() en Scripts.");
                return;
            };
            let dark = ui.visuals().dark_mode;
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for t in results {
                        ui.horizontal(|ui| {
                            let (icon, color) = if t.passed {
                                ("\u{E184} PASA", status_color(dark, 200))
                            } else {
                                ("\u{E4F8} FALLA", status_color(dark, 500))
                            };
                            ui.add_sized(
                                [70.0, 18.0],
                                egui::Label::new(RichText::new(icon).strong().color(color)),
                            );
                            ui.label(&t.name);
                            ui.weak(format!("— {}", t.detail));
                        });
                    }
                });
            return;
        }

        if self.resp_tab == RespTab::Cookies {
            let cookies = parse_cookies(&resp.headers);
            if cookies.is_empty() {
                ui.add_space(10.0);
                ui.weak("La respuesta no trae cookies (cabecera Set-Cookie).");
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("resp-cookies")
                        .num_columns(3)
                        .striped(true)
                        .spacing([16.0, 4.0])
                        .show(ui, |ui| {
                            ui.strong("Nombre");
                            ui.strong("Valor");
                            ui.strong("Atributos");
                            ui.end_row();
                            for (name, value, attrs) in &cookies {
                                ui.strong(name);
                                ui.add(egui::Label::new(value.as_str()).selectable(true));
                                ui.weak(attrs);
                                ui.end_row();
                            }
                        });
                });
            return;
        }

        if self.resp_tab == RespTab::Headers {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("resp-headers")
                        .num_columns(2)
                        .striped(true)
                        .spacing([16.0, 4.0])
                        .show(ui, |ui| {
                            for (k, v) in &resp.headers {
                                ui.strong(k);
                                ui.add(egui::Label::new(v.as_str()).selectable(true));
                                ui.end_row();
                            }
                        });
                });
            return;
        }

        if let Some(bytes) = resp.bytes.clone() {
            self.binary_view(ui, entry.id, &resp, &bytes);
            return;
        }
        if resp.body.is_empty() && resp.size == 0 {
            ui.add_space(10.0);
            ui.weak("La respuesta no tiene body.");
            return;
        }
        if resp.body.is_empty() && resp.size > 0 {
            ui.add_space(10.0);
            ui.weak(format!(
                "Contenido binario ({}, {}). No se guarda en el historial: vuelve a enviar el request para verlo.",
                resp.header("content-type").unwrap_or("tipo desconocido"),
                http::format_size(resp.size)
            ));
            return;
        }

        // Barra: Pretty | Raw | Preview  ·  formato  ·  copiar
        let detected = format::detect(resp.header("content-type"), &resp.body);
        let effective = if self.body_format == BodyFormat::Auto {
            detected
        } else {
            self.body_format
        };
        let mut copy = false;
        let mut browser = false;
        let mut save_file = false;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view_mode, ViewMode::Pretty, "Pretty");
            ui.selectable_value(&mut self.view_mode, ViewMode::Raw, "Raw");
            ui.selectable_value(&mut self.view_mode, ViewMode::Preview, "Preview");
            ui.separator();
            let label = |f: BodyFormat| {
                if f == BodyFormat::Auto {
                    format!("Auto ({})", detected.label())
                } else {
                    f.label().to_string()
                }
            };
            egui::ComboBox::from_id_salt("body-format")
                .width(110.0)
                .selected_text(label(self.body_format))
                .show_ui(ui, |ui| {
                    for f in BodyFormat::ALL {
                        ui.selectable_value(&mut self.body_format, f, label(f));
                    }
                })
                .response
                .on_hover_text("Formato con el que se interpreta el body");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("\u{E248} Guardar")
                    .on_hover_text("Guardar la respuesta en un archivo")
                    .clicked()
                {
                    save_file = true;
                }
                if ui.button("\u{E1CA} Copiar").clicked() {
                    copy = true;
                }
                if effective == BodyFormat::Html
                    && ui.button("\u{E288} Abrir en el navegador").clicked()
                {
                    browser = true;
                }
                if effective == BodyFormat::Json && self.view_mode == ViewMode::Preview {
                    if ui.button("\u{ED4C} Contraer todo").clicked() {
                        self.tree_force = Some(false);
                    }
                    if ui.button("\u{ED4A} Expandir todo").clicked() {
                        self.tree_force = Some(true);
                    }
                }
            });
        });

        if resp.truncated {
            ui.colored_label(
                Color32::from_rgb(255, 170, 80),
                format!(
                    "\u{E4E0} Body recortado: el historial guarda solo los primeros {} (tamaño real {}). Vuelve a enviar para verlo completo.",
                    http::format_size(crate::history::MAX_STORED_BODY),
                    http::format_size(resp.size)
                ),
            );
        }

        // Calcula (o reutiliza) la vista del body
        let dark = ui.visuals().dark_mode;
        let key = (entry.id, effective, self.view_mode, dark);
        if self.body_view.as_ref().is_none_or(|v| v.key != key) {
            let font = TextStyle::Monospace.resolve(ui.style());
            self.body_view = Some(build_body_view(
                entry.id,
                &resp,
                effective,
                self.view_mode,
                font,
                dark,
            ));
        }
        let force = self.tree_force.take();
        let view = self.body_view.as_ref().unwrap();

        if copy {
            ui.ctx().copy_text(view.text.clone());
            self.status = "Copiado al portapapeles".into();
        }
        if save_file {
            let ext = match effective {
                BodyFormat::Json => "json",
                BodyFormat::Xml => "xml",
                BodyFormat::Html => "html",
                _ => "txt",
            };
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Guardar respuesta")
                .set_file_name(format!("respuesta.{ext}"))
                .save_file()
            {
                self.status = match std::fs::write(&path, &resp.body) {
                    Ok(()) => format!("Respuesta guardada en {}", path.display()),
                    Err(e) => format!("No se pudo guardar: {e}"),
                };
            }
        }
        if browser {
            self.status = match open_in_browser(&resp.body) {
                Ok(()) => "Abriendo la vista previa en el navegador…".into(),
                Err(e) => format!("No se pudo abrir el navegador: {e}"),
            };
        }
        if let Some(w) = &view.warning {
            let ct = resp.header("content-type").unwrap_or("desconocido");
            let hint = if detected != effective {
                format!(
                    " El servidor respondió con Content-Type «{ct}» (se detecta como {}).",
                    detected.label()
                )
            } else {
                String::new()
            };
            ui.colored_label(
                if dark {
                    Color32::from_rgb(255, 170, 80)
                } else {
                    Color32::from_rgb(190, 100, 0)
                },
                format!("\u{E4E0} {w}.{hint} Se muestra el body sin formato."),
            );
        }
        if resp.body.is_empty() {
            ui.add_space(10.0);
            ui.weak("La respuesta no tiene body.");
            return;
        }

        let read_only_text = |ui: &mut egui::Ui, text: &str, wrap: bool| {
            let mut t = text;
            let edit = TextEdit::multiline(&mut t)
                .code_editor()
                .desired_width(f32::INFINITY);
            if wrap {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| ui.add(edit));
            } else {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| ui.add(edit));
            }
        };

        // Cada respuesta tiene su propio scroll (si no, la siguiente se abre a media página).
        ui.push_id(("body-view", view.key.0), |ui| match (self.view_mode, effective) {
            (ViewMode::Raw, _) => read_only_text(ui, &view.text, true),
            (ViewMode::Preview, BodyFormat::Json) if view.json.is_some() => code_block(ui, |ui| {
                egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                    viewer::json_tree(ui, view.json.as_ref().unwrap(), force);
                });
            }),
            (ViewMode::Preview, BodyFormat::Html) => {
                ui.weak("Vista simplificada (solo texto). Usa «Abrir en el navegador» para verla completa.");
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    if let Some(h) = &view.html {
                        viewer::html(ui, h);
                    }
                });
            }
            (ViewMode::Preview, BodyFormat::Text) => {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::Label::new(view.text.as_str()).selectable(true).wrap_mode(TextWrapMode::Wrap));
                });
            }
            _ => match &view.job {
                Some(job) => code_block(ui, |ui| {
                    let gutter = format::palette(dark).gutter;
                    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.add(
                                egui::Label::new(RichText::new(&view.line_numbers).monospace().color(gutter))
                                    .selectable(false)
                                    .wrap_mode(TextWrapMode::Extend),
                            );
                            ui.add(egui::Label::new(job.clone()).selectable(true).wrap_mode(TextWrapMode::Extend));
                        });
                    });
                }),
                None if !view.rows.is_empty() => code_block(ui, |ui| {
                    // Body grande: solo se dibujan las filas visibles.
                    let gutter = format::palette(dark).gutter;
                    let font = TextStyle::Monospace.resolve(ui.style());
                    let row_h = ui.fonts_mut(|f| f.row_height(&font));
                    let width = view.rows.len().to_string().len();
                    egui::ScrollArea::both().auto_shrink([false, false]).show_rows(ui, row_h, view.rows.len(), |ui, range| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for i in range {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 12.0;
                                ui.add(
                                    egui::Label::new(RichText::new(format!("{:>width$}", i + 1)).monospace().color(gutter))
                                        .selectable(false),
                                );
                                ui.add(egui::Label::new(view.rows[i].clone()).selectable(true).wrap_mode(TextWrapMode::Extend));
                            });
                        }
                    });
                }),
                None => read_only_text(ui, &view.text, false),
            },
        });
    }

    /// Respuesta binaria: la imagen si lo es, y siempre la opción de guardarla.
    fn binary_view(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        resp: &HttpResponse,
        bytes: &std::sync::Arc<Vec<u8>>,
    ) {
        let ct = resp
            .header("content-type")
            .unwrap_or("application/octet-stream")
            .to_string();
        let image = resp.image_type();
        let mut save = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if image.is_some() {
                    "\u{E2CA} Imagen"
                } else {
                    "\u{E390} Contenido binario"
                })
                .strong(),
            );
            ui.weak(format!("{ct} · {}", http::format_size(bytes.len())));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("\u{E248} Guardar")
                    .on_hover_text("Guardar el archivo recibido")
                    .clicked()
                {
                    save = true;
                }
            });
        });
        ui.add_space(4.0);
        if save {
            let ext = binary_extension(&ct);
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Guardar respuesta")
                .set_file_name(format!("respuesta.{ext}"))
                .save_file()
            {
                self.status = match std::fs::write(&path, bytes.as_slice()) {
                    Ok(()) => format!("Archivo guardado en {}", path.display()),
                    Err(e) => format!("No se pudo guardar: {e}"),
                };
            }
        }
        match image {
            Some(kind) => code_block(ui, |ui| {
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let uri = format!(
                            "bytes://respuesta-{id}.{}",
                            kind.replace("x-icon", "ico")
                                .replace("vnd.microsoft.icon", "ico")
                        );
                        let img = egui::Image::from_bytes(
                            uri,
                            egui::load::Bytes::Shared(bytes.clone().as_slice().into()),
                        )
                        .max_size(ui.available_size())
                        .fit_to_original_size(1.0)
                        .show_loading_spinner(true);
                        ui.add(img);
                    });
            }),
            None => {
                ui.add_space(10.0);
                ui.weak("Esta respuesta no es texto ni una imagen. Usa «Guardar» para descargar el archivo y abrirlo con su programa.");
            }
        }
    }

    // ---------- Acciones ----------

    /// Copia el estado de la pestaña activa a la lista de pestañas.
    fn sync_active(&mut self) {
        if let (Some(opened), Some(draft)) = (self.opened, self.draft.as_ref()) {
            if let Some(t) = self.tabs.get_mut(self.active) {
                *t = TabState {
                    opened,
                    draft: draft.clone(),
                    dirty: self.dirty,
                    shown: self.shown,
                };
            }
        }
    }

    /// Carga la pestaña `i` en el editor (sin guardar la anterior).
    fn load_tab(&mut self, i: usize) {
        let Some(t) = self.tabs.get(i).cloned() else {
            return;
        };
        self.active = i;
        self.opened = Some(t.opened);
        self.draft = Some(t.draft);
        self.dirty = t.dirty;
        self.shown = t.shown;
    }

    fn activate(&mut self, i: usize) {
        if i != self.active {
            self.sync_active();
            self.load_tab(i);
        }
    }

    fn clear_editor(&mut self) {
        self.tabs.clear();
        self.headers_json.clear();
        self.active = 0;
        self.opened = None;
        self.draft = None;
        self.shown = None;
        self.dirty = false;
    }

    /// Cierra la pestaña `i`; si tiene cambios sin guardar, pregunta antes (salvo `force`).
    fn close_tab(&mut self, i: usize, force: bool) {
        self.sync_active();
        let Some(tab) = self.tabs.get(i) else { return };
        if tab.dirty && !force {
            self.dialog = Some(Dialog::Confirm {
                message: format!(
                    "«{}» tiene cambios sin guardar. ¿Cerrar y descartarlos?",
                    tab.draft.name
                ),
                action: ConfirmAction::CloseTab(i),
            });
            return;
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.clear_editor();
            return;
        }
        let next = if i < self.active || self.active >= self.tabs.len() {
            self.active.saturating_sub(1)
        } else {
            self.active
        };
        self.load_tab(next.min(self.tabs.len() - 1));
    }

    /// Cierra todas las pestañas salvo `keep` (None = todas). Si alguna de las que se cierran
    /// tiene cambios sin guardar, pregunta antes (salvo `force`).
    fn close_many(&mut self, keep: Option<Opened>, force: bool) {
        self.sync_active();
        let closing: Vec<_> = self.tabs.iter().filter(|t| Some(t.opened) != keep).collect();
        let n = closing.len();
        if n == 0 {
            return;
        }
        let dirty = closing.iter().filter(|t| t.dirty).count();
        if dirty > 0 && !force {
            self.dialog = Some(Dialog::Confirm {
                message: if dirty == 1 {
                    "Una de las pestañas tiene cambios sin guardar. ¿Cerrarlas y descartarlos?".to_string()
                } else {
                    format!("{dirty} pestañas tienen cambios sin guardar. ¿Cerrarlas y descartarlos?")
                },
                action: ConfirmAction::CloseTabs(keep),
            });
            return;
        }
        self.close_tabs_where(|o| Some(o) != keep);
        let detail = if n == 1 { "Se cerró 1 pestaña.".to_string() } else { format!("Se cerraron {n} pestañas.") };
        self.notify(true, if keep.is_some() { "Pestañas cerradas" } else { "Todas las pestañas cerradas" }, detail);
    }

    /// Cierra (sin preguntar) las pestañas que cumplan `pred`.
    fn close_tabs_where(&mut self, pred: impl Fn(Opened) -> bool) {
        self.sync_active();
        let active = self.opened;
        self.tabs.retain(|t| !pred(t.opened));
        if self.tabs.is_empty() {
            self.clear_editor();
            return;
        }
        let i = active
            .and_then(|o| self.tabs.iter().position(|t| t.opened == o))
            .unwrap_or(0);
        self.load_tab(i);
    }

    fn open(&mut self, target: Opened) {
        self.sync_active();
        if let Some(i) = self.tabs.iter().position(|t| t.opened == target) {
            self.load_tab(i);
            return;
        }
        let (request, shown) = match target {
            Opened::Saved(c, r) => match self.store.request(c, r) {
                Some(req) => (req.clone(), self.history.latest_for((c, r))),
                None => return,
            },
            Opened::History(h) => match self.history.get(h) {
                Some(e) => (e.request.clone(), Some(h)),
                None => return,
            },
        };
        let mut draft = request;
        if draft.params.iter().all(KeyValue::is_empty) {
            draft.params = params_from_url(&draft.url);
        }
        ensure_trailing(&mut draft.params);
        ensure_trailing(&mut draft.headers);
        ensure_trailing(&mut draft.urlencoded);
        self.tabs.push(TabState {
            opened: target,
            draft,
            dirty: false,
            shown,
        });
        self.load_tab(self.tabs.len() - 1);
    }

    fn save(&mut self) {
        let Some(draft) = self.draft.as_ref() else {
            return;
        };
        match self.opened {
            Some(Opened::Saved(col, req)) => {
                let clean = draft.cleaned();
                if let Some(stored) = self.store.request_mut(col, req) {
                    *stored = clean;
                }
                self.dirty = false;
                self.persist();
                self.notify(true, "Request guardado", "Los cambios se guardaron correctamente.");
            }
            Some(Opened::History(_)) => {
                let request = draft.cleaned();
                self.dialog = Some(self.save_as_dialog(request, true));
            }
            None => {}
        }
    }

    /// Ctrl+S: guarda todas las pestañas con cambios (y los flujos). Las que vienen del
    /// historial no tienen dónde guardarse: si es la activa, se pregunta dónde.
    fn save_all(&mut self) {
        self.sync_active();
        let mut saved = 0;
        for tab in self.tabs.iter_mut().filter(|t| t.dirty) {
            if let Opened::Saved(col, req) = tab.opened {
                if let Some(stored) = self.store.request_mut(col, req) {
                    *stored = tab.draft.cleaned();
                    tab.dirty = false;
                    saved += 1;
                }
            }
        }
        let pending_history = self.tabs.iter().filter(|t| t.dirty && matches!(t.opened, Opened::History(_))).count();
        if let Some(t) = self.tabs.get(self.active) {
            self.dirty = t.dirty;
        }
        let flows = self.flows_save_now();
        if saved > 0 || flows {
            self.persist();
        }
        let mut detail = match saved {
            0 => "No había requests con cambios.".to_string(),
            1 => "Se guardó 1 request.".to_string(),
            n => format!("Se guardaron {n} requests."),
        };
        if flows {
            detail.push_str(" Flujos guardados.");
        }
        if pending_history > 0 {
            detail.push_str(&format!(" {pending_history} del historial necesita(n) «Guardar en colección»."));
        }
        if self.side_tab != SideTab::Flows && self.opened.is_some_and(|o| matches!(o, Opened::History(_))) && self.dirty {
            self.save();
            return;
        }
        self.notify(true, if saved + usize::from(flows) > 0 { "Todo guardado" } else { "Nada que guardar" }, detail);
    }

    fn default_target(&self) -> Target {
        self.selected()
            .map(|(c, _)| c)
            .or_else(|| self.store.collections.first().map(|c| c.id))
            .map_or(Target::New, Target::Existing)
    }

    fn save_as_dialog(&self, request: Request, open_after: bool) -> Dialog {
        let name = if request.name.trim().is_empty() {
            suggest_name(&request.method, &request.url)
        } else {
            request.name.clone()
        };
        Dialog::SaveAs(SaveAsState {
            request,
            target: self.default_target(),
            new_collection: "Mi colección".into(),
            name,
            open_after,
        })
    }

    fn new_import_dialog(&self) -> Dialog {
        Dialog::ImportCurl(ImportState {
            text: String::new(),
            target: self.default_target(),
            new_collection: "Importados".into(),
            name: String::new(),
        })
    }

    /// Devuelve la colección elegida, creándola si es nueva.
    fn resolve_target(&mut self, target: Target, new_name: &str) -> u64 {
        match target {
            Target::Existing(id) => id,
            Target::New => {
                let id = self.store.new_id();
                self.store
                    .collections
                    .push(Collection::new(id, new_name.trim()));
                id
            }
        }
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Open(target) => self.open(target),
            Action::Show(d) => self.dialog = Some(d),
            Action::Run(col, folder) => self.open_runner(col, folder),
            Action::EditCollection(c, tab) => {
                if let Some(col) = self.store.collection(c) {
                    let mut variables = col.variables.clone();
                    ensure_trailing(&mut variables);
                    self.dialog = Some(Dialog::CollectionSettings(ColState {
                        id: c,
                        name: col.name.clone(),
                        variables,
                        auth: col.auth.clone(),
                        tab,
                        pre_request: col.pre_request.clone(),
                        post_response: col.post_response.clone(),
                        script_kind: ScriptKind::Pre,
                    }));
                }
            }
            Action::ExportCollection(c) => self.export_collection(c),
            Action::Duplicate(c, r) => {
                let id = self.store.new_id();
                if let Some(col) = self.store.collection_mut(c) {
                    if let Some(pos) = col.requests.iter().position(|x| x.id == r) {
                        let mut copy = col.requests[pos].clone();
                        copy.id = id;
                        copy.name.push_str(" (copia)");
                        col.requests.insert(pos + 1, copy);
                    }
                }
                self.persist();
            }
            Action::SaveHistory(h) => {
                if let Some(e) = self.history.get(h) {
                    let request = e.request.clone();
                    let open_after = self.opened == Some(Opened::History(h)) && !self.dirty;
                    self.dialog = Some(self.save_as_dialog(request, open_after));
                }
            }
            Action::StartRename(a) => self.renaming = Some(a),
            Action::FinishRename(name) => {
                if let (Some(a), Some(name)) = (self.renaming.take(), name) {
                    self.apply_name(a, name);
                }
            }
            Action::DropOnRequest(p, col, target, after) => self.drop_request(p, col, Some((target, after)), None),
            Action::DropOnFolder(p, col, folder) => self.drop_request(p, col, None, Some(folder)),
            Action::DeleteHistory(h) => {
                self.history.remove(h);
                self.close_tabs_where(|o| o == Opened::History(h));
                if self.shown == Some(h) {
                    self.shown = None;
                }
                for t in self.tabs.iter_mut().filter(|t| t.shown == Some(h)) {
                    t.shown = None;
                }
                self.persist_history();
            }
        }
    }

    fn apply_name(&mut self, action: NameAction, name: String) {
        match action {
            NameAction::NewCollection => {
                let id = self.store.new_id();
                self.store.collections.push(Collection::new(id, name));
            }
            NameAction::RenameCollection(c) => {
                if let Some(col) = self.store.collection_mut(c) {
                    col.name = name;
                }
            }
            NameAction::NewRequest(c, folder) => {
                let id = self.store.new_id();
                if let Some(col) = self.store.collection_mut(c) {
                    let mut req = Request::new(id, name);
                    req.folder = folder;
                    col.requests.push(req);
                    self.persist();
                    self.side_tab = SideTab::Collections;
                    self.open(Opened::Saved(c, id));
                }
                return;
            }
            NameAction::RenameRequest(c, r) => {
                if let Some(req) = self.store.request_mut(c, r) {
                    req.name = name.clone();
                }
                if self.selected() == Some((c, r)) {
                    if let Some(d) = self.draft.as_mut() {
                        d.name = name.clone();
                    }
                }
                for t in self
                    .tabs
                    .iter_mut()
                    .filter(|t| t.opened == Opened::Saved(c, r))
                {
                    t.draft.name = name.clone();
                }
            }
            NameAction::NewFolder(c, parent) => {
                let path = normalize_folder(&format!("{parent}/{}", name.replace('/', "-")));
                if let Some(col) = self.store.collection_mut(c) {
                    if !col.all_folders().contains(&path) {
                        col.folders.push(path);
                    }
                }
            }
            NameAction::RenameFolder(c, old) => {
                let new = normalize_folder(&format!(
                    "{}/{}",
                    folder_parent(&old),
                    name.replace('/', "-")
                ));
                let rename = |f: &str| -> String {
                    let f = normalize_folder(f);
                    if f == old {
                        new.clone()
                    } else if let Some(rest) = f.strip_prefix(&format!("{old}/")) {
                        format!("{new}/{rest}")
                    } else {
                        f
                    }
                };
                if let Some(col) = self.store.collection_mut(c) {
                    for r in &mut col.requests {
                        r.folder = rename(&r.folder);
                    }
                    for f in &mut col.folders {
                        *f = rename(f);
                    }
                    for s in &mut col.folder_scripts {
                        s.path = rename(&s.path);
                    }
                }
                // Las pestañas abiertas también cambian de carpeta.
                if let (Some(Opened::Saved(tc, _)), Some(d)) = (self.opened, self.draft.as_mut()) {
                    if tc == c {
                        d.folder = rename(&d.folder);
                    }
                }
                for t in self.tabs.iter_mut() {
                    if matches!(t.opened, Opened::Saved(tc, _) if tc == c) {
                        t.draft.folder = rename(&t.draft.folder);
                    }
                }
            }
        }
        self.persist();
    }

    /// Suelta un request arrastrado junto a otro (antes o después; toma su carpeta) o al final
    /// de una carpeta, en la misma colección o en otra.
    fn drop_request(&mut self, p: DragReq, to_col: u64, near: Option<(u64, bool)>, folder: Option<String>) {
        if near.is_some_and(|(t, _)| t == p.req) || self.store.collection(to_col).is_none() {
            return;
        }
        let Some(src) = self.store.collection_mut(p.col) else { return };
        let Some(from) = src.requests.iter().position(|r| r.id == p.req) else { return };
        let mut moving = src.requests.remove(from);
        let old_folder = normalize_folder(&moving.folder);
        let Some(dst) = self.store.collection_mut(to_col) else { return };
        let pos = match (near, folder) {
            (Some((target, after)), _) => match dst.requests.iter().position(|r| r.id == target) {
                Some(i) => {
                    moving.folder = dst.requests[i].folder.clone();
                    if after { i + 1 } else { i }
                }
                None => dst.requests.len(),
            },
            (None, Some(f)) => {
                let f = normalize_folder(&f);
                let last = dst.requests.iter().rposition(|r| normalize_folder(&r.folder) == f);
                moving.folder = f.clone();
                last.map_or(dst.requests.len(), |i| i + 1)
            }
            (None, None) => from.min(dst.requests.len()),
        };
        let name = moving.name.clone();
        let new_folder = normalize_folder(&moving.folder);
        let dst_name = dst.name.clone();
        dst.requests.insert(pos.min(dst.requests.len()), moving);

        if to_col != p.col {
            // Pestañas, editor e historial siguen al request en su nueva colección.
            let (old, new) = (Opened::Saved(p.col, p.req), Opened::Saved(to_col, p.req));
            if self.opened == Some(old) {
                self.opened = Some(new);
            }
            for t in self.tabs.iter_mut().filter(|t| t.opened == old) {
                t.opened = new;
            }
            for e in self.history.entries.iter_mut().filter(|e| e.source == Some((p.col, p.req))) {
                e.source = Some((to_col, p.req));
            }
            self.persist_history();
        }
        if new_folder != old_folder || to_col != p.col {
            if self.opened == Some(Opened::Saved(to_col, p.req)) {
                if let Some(d) = self.draft.as_mut() {
                    d.folder = new_folder.clone();
                }
            }
            for t in self.tabs.iter_mut().filter(|t| t.opened == Opened::Saved(to_col, p.req)) {
                t.draft.folder = new_folder.clone();
            }
        }
        self.persist();
        self.status = if to_col != p.col {
            format!("«{name}» movido a la colección «{dst_name}»")
        } else {
            format!("«{name}» movido")
        };
    }

    fn move_request(&mut self, col: u64, req: u64, folder: String) {
        let folder = normalize_folder(&folder);
        if let Some(r) = self.store.request_mut(col, req) {
            r.folder = folder.clone();
        }
        if self.selected() == Some((col, req)) {
            if let Some(d) = self.draft.as_mut() {
                d.folder = folder.clone();
            }
        }
        for t in self
            .tabs
            .iter_mut()
            .filter(|t| t.opened == Opened::Saved(col, req))
        {
            t.draft.folder = folder.clone();
        }
        self.persist();
        self.status = if folder.is_empty() {
            "Movido a la raíz de la colección".into()
        } else {
            format!("Movido a «{folder}»")
        };
    }

    fn open_runner(&mut self, col: u64, folder: Option<String>) {
        if self.runner.as_ref().is_some_and(|r| r.handle.is_some()) {
            self.status = "Ya hay una ejecución del Runner en curso.".into();
            return;
        }
        let Some(c) = self.store.collection(col) else {
            return;
        };
        let title = match &folder {
            Some(f) => format!("{} / {}", c.name, f.replace('/', " / ")),
            None => c.name.clone(),
        };
        let total = c.requests_in(folder.as_deref()).len();
        self.runner = Some(RunnerState {
            col,
            folder,
            title,
            total,
            iterations: 1,
            delay_ms: 0,
            handle: None,
            current: None,
            results: vec![],
            vars_set: 0,
            finished: None,
        });
    }

    fn apply_confirm(&mut self, action: ConfirmAction, ctx: &egui::Context) {
        match action {
            ConfirmAction::DeleteCollection(c) => {
                self.store.collections.retain(|x| x.id != c);
                self.close_tabs_where(|o| matches!(o, Opened::Saved(sc, _) if sc == c));
                self.persist();
            }
            ConfirmAction::DeleteRequest(c, r) => {
                if let Some(col) = self.store.collection_mut(c) {
                    col.requests.retain(|x| x.id != r);
                }
                self.close_tabs_where(|o| o == Opened::Saved(c, r));
                self.persist();
            }
            ConfirmAction::DeleteFolder(c, folder) => {
                let mut removed = vec![];
                if let Some(col) = self.store.collection_mut(c) {
                    removed = col
                        .requests
                        .iter()
                        .filter(|r| is_in_folder(&r.folder, &folder))
                        .map(|r| r.id)
                        .collect();
                    col.requests.retain(|r| !is_in_folder(&r.folder, &folder));
                    col.folders.retain(|f| !is_in_folder(f, &folder));
                    col.folder_scripts
                        .retain(|s| !is_in_folder(&s.path, &folder));
                }
                self.close_tabs_where(
                    |o| matches!(o, Opened::Saved(sc, r) if sc == c && removed.contains(&r)),
                );
                self.persist();
            }
            ConfirmAction::CloseTab(i) => self.close_tab(i, true),
            ConfirmAction::CloseTabs(keep) => self.close_many(keep, true),
            ConfirmAction::DeleteMockServer(id) => self.delete_mock_server(id),
            ConfirmAction::DeleteFlow(id) => self.delete_flow(id),
            ConfirmAction::ImportAll => self.apply_import(ctx),
            ConfirmAction::ClearHistory => {
                self.history.entries.clear();
                self.close_tabs_where(|o| matches!(o, Opened::History(_)));
                for t in self.tabs.iter_mut() {
                    t.shown = None;
                }
                self.shown = None;
                self.persist_history();
                self.status = "Historial vaciado".into();
            }
        }
    }

    fn import_curl(&mut self, st: ImportState) {
        let Ok(parsed) = curl::parse(&st.text) else {
            return;
        };
        let col_id = self.resolve_target(st.target, &st.new_collection);
        let name = if st.name.trim().is_empty() {
            suggest_name(&parsed.method, &parsed.url)
        } else {
            st.name.trim().to_string()
        };
        let req_id = self.store.new_id();
        let request = Request::from_curl(req_id, name.clone(), &parsed);
        if let Some(col) = self.store.collection_mut(col_id) {
            col.requests.push(request);
        }
        self.persist();
        self.status = format!("Importado «{name}»");
        self.side_tab = SideTab::Collections;
        self.open(Opened::Saved(col_id, req_id));
    }

    fn save_as(&mut self, st: SaveAsState) {
        let col_id = self.resolve_target(st.target, &st.new_collection);
        let req_id = self.store.new_id();
        let mut request = st.request;
        request.id = req_id;
        request.name = st.name.trim().to_string();
        let name = request.name.clone();
        if let Some(col) = self.store.collection_mut(col_id) {
            col.requests.push(request);
        }
        self.persist();
        self.notify(true, "Request guardado", format!("«{name}» quedó en la colección."));
        if st.open_after {
            // La pestaña del historial pasa a ser la del request guardado (conserva la respuesta).
            if let Some(mut draft) = self.store.request(col_id, req_id).cloned() {
                ensure_trailing(&mut draft.params);
                ensure_trailing(&mut draft.headers);
                ensure_trailing(&mut draft.urlencoded);
                self.opened = Some(Opened::Saved(col_id, req_id));
                self.draft = Some(draft);
                self.dirty = false;
                self.sync_active();
            }
        }
    }

    // ---------- Barra lateral ----------

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let mut actions: Vec<Action> = vec![];

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            // Negrita con color explícito: oscuro sobre la pastilla amarilla, normal si no está elegida.
            let tab = |ui: &egui::Ui, text: String, on: bool| {
                let t = RichText::new(text).strong();
                if on { t.color(INK) } else { t.color(ui.visuals().text_color()) }
            };
            let on = self.side_tab == SideTab::Collections;
            let t = tab(ui, "\u{E24A} Colecciones".into(), on);
            ui.selectable_value(&mut self.side_tab, SideTab::Collections, t);
            let on = self.side_tab == SideTab::Flows;
            let t = tab(ui, format!("\u{E6EC} Flujos ({})", self.store.flows.len()), on);
            ui.selectable_value(&mut self.side_tab, SideTab::Flows, t)
                .on_hover_text("Flujos automatizados: varios requests en orden con variables propias");
            let on = self.side_tab == SideTab::History;
            let t = tab(ui, format!("\u{E1A0} Historial ({})", self.history.entries.len()), on);
            ui.selectable_value(&mut self.side_tab, SideTab::History, t);
        });
        ui.add_space(4.0);
        ui.add(
            TextEdit::singleline(&mut self.filter)
                .hint_text("\u{E30C} Buscar…")
                .desired_width(f32::INFINITY),
        );
        ui.separator();

        match self.side_tab {
            SideTab::Collections => self.collections_list(ui, &mut actions),
            SideTab::Flows => self.flows_list(ui),
            SideTab::History => self.history_list(ui, &mut actions),
        }

        for a in actions {
            self.apply(a);
        }
    }

    fn collections_list(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button("\u{E3D4} Nueva")
                    .on_hover_text("Nueva colección")
                    .clicked()
                {
                    actions.push(Action::Show(Dialog::Name {
                        title: "Nueva colección".into(),
                        value: "Nueva colección".into(),
                        action: NameAction::NewCollection,
                    }));
                }
                // La pista se recorta si no cabe (no debe montarse sobre el botón).
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new("Usa \u{E1FE} para añadir y más opciones").weak()).truncate())
                        .on_hover_text("Usa \u{E1FE} en cada colección o carpeta para añadir requests y más opciones");
                });
            });
        });

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.store.collections.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.weak("Aún no tienes colecciones."));
                }
                let filter = self.filter.to_lowercase();

                for col in &self.store.collections {
                    let col_match = col.name.to_lowercase().contains(&filter);
                    let visible: Vec<u64> = col
                        .requests
                        .iter()
                        .filter(|r| {
                            col_match
                                || r.name.to_lowercase().contains(&filter)
                                || r.url.to_lowercase().contains(&filter)
                        })
                        .map(|r| r.id)
                        .collect();
                    if !filter.is_empty() && !col_match && visible.is_empty() {
                        continue;
                    }

                    let all = col.all_folders();
                    let id = ui.make_persistent_id(("col", col.id));
                    let mut state =
                        egui::collapsing_header::CollapsingState::load_with_default_open(
                            ui.ctx(),
                            id,
                            true,
                        );
                    if !filter.is_empty() {
                        state.set_open(true);
                    }
                    let mut label = None;
                    let mut inline = vec![];
                    let renaming = self.renaming == Some(NameAction::RenameCollection(col.id));
                    let mut header = state.show_header(ui, |ui| {
                        label = Some(tree_row(
                            ui,
                            |ui| {
                                if renaming {
                                    inline_rename(ui, &col.name, &mut inline);
                                    return ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover());
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("\u{E24A} {}", col.name)).strong(),
                                    )
                                    .truncate()
                                    .sense(egui::Sense::click()),
                                )
                                .on_hover_text("Doble clic para renombrar")
                            },
                            |ui| collection_menu(ui, col, actions),
                        ));
                    });
                    actions.append(&mut inline);
                    let label = label.unwrap();
                    label.context_menu(|ui| collection_menu(ui, col, actions));
                    if label.double_clicked() {
                        actions.push(Action::StartRename(NameAction::RenameCollection(col.id)));
                    } else if label.clicked() {
                        header.toggle();
                    }
                    drop_target(&label, col.id, "", actions);
                    header.body(|ui| {
                        self.folder_tree(
                            ui,
                            col,
                            "",
                            &all,
                            &visible,
                            filter.is_empty() || col_match,
                            actions,
                        );
                        if col.requests.is_empty() && all.is_empty() {
                            ui.weak("Colección vacía: usa \u{E1FE} → Añadir request.");
                        }
                    });
                }
            });
    }

    /// Contenido de una carpeta: sus subcarpetas (plegables) y luego sus requests.
    #[allow(clippy::too_many_arguments)]
    fn folder_tree(
        &self,
        ui: &mut egui::Ui,
        col: &Collection,
        folder: &str,
        all: &[String],
        visible: &[u64],
        show_empty: bool,
        actions: &mut Vec<Action>,
    ) {
        let filtering = !self.filter.is_empty();
        for sub in Collection::subfolders(folder, all) {
            let has_visible = col
                .requests
                .iter()
                .any(|r| visible.contains(&r.id) && is_in_folder(&r.folder, sub));
            if !has_visible && !show_empty {
                continue;
            }
            let count = col
                .requests
                .iter()
                .filter(|r| is_in_folder(&r.folder, sub))
                .count();
            let id = ui.make_persistent_id(("folder", col.id, sub.as_str()));
            let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
                ui.ctx(),
                id,
                false,
            );
            if filtering {
                state.set_open(true);
            }
            let mut label = None;
            let mut inline = vec![];
            let renaming = self.renaming == Some(NameAction::RenameFolder(col.id, sub.clone()));
            let mut header = state.show_header(ui, |ui| {
                label = Some(tree_row(
                    ui,
                    |ui| {
                        if renaming {
                            inline_rename(ui, folder_name(sub), &mut inline);
                            return ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover());
                        }
                        ui.add(
                            egui::Label::new(format!("\u{E256} {}", folder_name(sub)))
                                .truncate()
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_text(format!("{count} request(s) · doble clic para renombrar"))
                    },
                    |ui| folder_menu(ui, col, sub, count, actions),
                ));
            });
            actions.append(&mut inline);
            let label = label.unwrap();
            label.context_menu(|ui| folder_menu(ui, col, sub, count, actions));
            if label.double_clicked() {
                actions.push(Action::StartRename(NameAction::RenameFolder(col.id, sub.clone())));
            } else if label.clicked() {
                header.toggle();
            }
            drop_target(&label, col.id, sub, actions);
            header.body(|ui| {
                self.folder_tree(ui, col, sub, all, visible, show_empty, actions);
                if count == 0 {
                    ui.weak("Carpeta vacía.");
                }
            });
        }

        for req in col
            .requests
            .iter()
            .filter(|r| normalize_folder(&r.folder) == folder && visible.contains(&r.id))
        {
            let selected = self.selected() == Some((col.id, req.id));
            let open_tab = self
                .tabs
                .iter()
                .any(|t| t.opened == Opened::Saved(col.id, req.id));
            let renaming = self.renaming == Some(NameAction::RenameRequest(col.id, req.id));
            let mut inline = vec![];
            let r = ui
                .horizontal(|ui| {
                    tree_row(
                        ui,
                        |ui| {
                            method_label(ui, &req.method);
                            if renaming {
                                inline_rename(ui, &req.name, &mut inline);
                                return ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover());
                            }
                            let text = if open_tab && !selected {
                                RichText::new(&req.name).italics()
                            } else {
                                RichText::new(&req.name)
                            };
                            // Clic: abrir · doble clic: renombrar · clic sostenido: arrastrar.
                            let r = ui
                                .add(egui::Button::selectable(selected, text).truncate())
                                .interact(egui::Sense::click_and_drag());
                            let hint = if req.url.is_empty() { String::new() } else { format!("{}\n", req.url) };
                            r.on_hover_text(format!("{hint}Doble clic para renombrar · mantén pulsado y arrastra para moverlo"))
                        },
                        |ui| request_menu(ui, col, req, actions),
                    )
                })
                .inner;
            actions.append(&mut inline);
            if renaming {
                continue;
            }
            if r.double_clicked() {
                actions.push(Action::StartRename(NameAction::RenameRequest(col.id, req.id)));
            } else if r.clicked() {
                actions.push(Action::Open(Opened::Saved(col.id, req.id)));
            }
            r.context_menu(|ui| request_menu(ui, col, req, actions));
            // Arrastrar para reordenar.
            r.dnd_set_drag_payload(DragReq { col: col.id, req: req.id });
            if r.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                if let Some(pos) = ui.ctx().pointer_interact_pos() {
                    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("drag-req")));
                    let g = painter.layout_no_wrap(format!("{}  {}", req.method, req.name), TextStyle::Body.resolve(ui.style()), ui.visuals().strong_text_color());
                    let rect = egui::Rect::from_min_size(pos + egui::vec2(14.0, 4.0), g.size()).expand2(egui::vec2(8.0, 4.0));
                    painter.rect(rect, 8.0, ui.visuals().window_fill, ui.visuals().window_stroke, egui::StrokeKind::Outside);
                    painter.galley(rect.min + egui::vec2(8.0, 4.0), g, ui.visuals().strong_text_color());
                }
            }
            if let Some(p) = r.dnd_hover_payload::<DragReq>() {
                if p.req != req.id {
                    let after = ui.ctx().pointer_interact_pos().is_some_and(|pos| pos.y > r.rect.center().y);
                    let y = if after { r.rect.bottom() + 1.0 } else { r.rect.top() - 1.0 };
                    let x = ui.max_rect().x_range();
                    ui.painter().hline(x, y, egui::Stroke::new(2.5, accent_ink(ui.visuals().dark_mode)));
                }
            }
            if let Some(p) = r.dnd_release_payload::<DragReq>() {
                if p.req != req.id {
                    let after = ui.ctx().pointer_interact_pos().is_some_and(|pos| pos.y > r.rect.center().y);
                    actions.push(Action::DropOnRequest(*p, col.id, req.id, after));
                }
            }
        }
    }

    fn history_list(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.weak(format!("Últimos {} envíos", history::MAX_ENTRIES));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let clear = ui.add_enabled(
                    !self.history.entries.is_empty(),
                    egui::Button::new("\u{E4A6} Limpiar"),
                );
                if clear.clicked() {
                    actions.push(Action::Show(Dialog::Confirm {
                        message: "¿Borrar todo el historial de solicitudes?".into(),
                        action: ConfirmAction::ClearHistory,
                    }));
                }
            });
        });

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.history.entries.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.weak("Aún no has enviado solicitudes."));
                }
                let filter = self.filter.to_lowercase();
                let mut last_day = String::new();

                for e in &self.history.entries {
                    let req = &e.request;
                    if !filter.is_empty()
                        && !req.url.to_lowercase().contains(&filter)
                        && !req.name.to_lowercase().contains(&filter)
                        && !req.method.to_lowercase().contains(&filter)
                    {
                        continue;
                    }
                    let day = history::day_label(e.timestamp);
                    if day != last_day {
                        ui.add_space(4.0);
                        ui.label(RichText::new(&day).small().strong().color(Color32::GRAY));
                        last_day = day;
                    }

                    ui.horizontal(|ui| {
                        method_label(ui, &req.method);
                        match &e.response {
                            Some(r) => ui.label(
                                RichText::new(r.status.to_string())
                                    .small()
                                    .strong()
                                    .color(status_color(ui.visuals().dark_mode, r.status)),
                            ),
                            None => {
                                ui.label(RichText::new("ERR").small().strong().color(ERROR_RED))
                            }
                        };
                        let selected = self.opened == Some(Opened::History(e.id));
                        let tip = format!(
                            "{} {}\n{} {}{}",
                            req.method,
                            req.url,
                            history::day_label(e.timestamp),
                            history::time_label(e.timestamp),
                            match (&e.response, &e.error) {
                                (Some(r), _) => format!(
                                    " · {} ms · {}",
                                    r.elapsed_ms,
                                    http::format_size(r.size)
                                ),
                                (None, Some(err)) => format!("\n{err}"),
                                _ => String::new(),
                            }
                        );
                        let time = history::time_label(e.timestamp);
                        let r = ui
                            .with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.add_space(6.0);
                                ui.small(RichText::new(time).weak());
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add(egui::Button::selectable(selected, short_url(&req.url, 60)).truncate())
                                })
                                .inner
                            })
                            .inner
                            .on_hover_text(tip);
                        if r.clicked() {
                            actions.push(Action::Open(Opened::History(e.id)));
                        }
                        r.context_menu(|ui| {
                            if ui.button("\u{E248} Guardar en colección").clicked() {
                                actions.push(Action::SaveHistory(e.id));
                                ui.close();
                            }
                            if ui.button("\u{E4A6} Eliminar del historial").clicked() {
                                actions.push(Action::DeleteHistory(e.id));
                                ui.close();
                            }
                        });
                    });
                }
            });
    }

    // ---------- Editor ----------

    fn welcome(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.35);
            ui.heading(RichText::new("Bienvenido a olloView").size(28.0));
            ui.add_space(6.0);
            ui.weak("Crea una colección y añádele requests, o importa un comando cURL o una colección de Postman.");
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 470.0).max(0.0) / 2.0);
                if ui.add(primary_button("Crear colección")).clicked() {
                    self.dialog = Some(Dialog::Name {
                        title: "Nueva colección".into(),
                        value: "Nueva colección".into(),
                        action: NameAction::NewCollection,
                    });
                }
                if ui.button("\u{E20C} Importar cURL").clicked() {
                    self.dialog = Some(self.new_import_dialog());
                }
                if ui.button("\u{E20C} Importar de Postman").clicked() {
                    self.import_postman_file();
                }
            });
        });
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let Some(opened) = self.opened else { return };
        let location = match opened {
            Opened::Saved(c, _) => self
                .store
                .collection(c)
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            Opened::History(h) => match self.history.get(h) {
                Some(e) => format!(
                    "\u{E1A0} Historial · {} {}",
                    history::day_label(e.timestamp),
                    history::time_label(e.timestamp)
                ),
                None => "\u{E1A0} Historial".into(),
            },
        };
        let from_history = matches!(opened, Opened::History(_));
        let sending = self.pending.as_ref().is_some_and(|p| p.origin == opened);
        let col = self.source_of(opened).map(|(c, _)| c);
        let inherited = col
            .and_then(|c| self.store.collection(c))
            .map(|c| c.auth.clone());
        let resolved = self
            .draft
            .as_ref()
            .map(|d| self.prepared(&d.cleaned(), col));
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        let mut to_vault: Vec<usize> = Vec::new();
        let mut removed_header: Option<KeyValue> = None;
        let mut changed = false;
        let mut save = false;
        let mut send = false;
        let mut code = false;
        let mut load_test = false;

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.weak(&location);
            ui.weak("/");
            changed |= ui
                .add(TextEdit::singleline(&mut draft.name).font(TextStyle::Heading).desired_width((ui.available_width() - 400.0).clamp(120.0, 300.0)))
                .changed();
            if self.dirty {
                ui.colored_label(accent_ink(ui.visuals().dark_mode), "●").on_hover_text("Cambios sin guardar");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if from_history { "\u{E248} Guardar en colección" } else { "\u{E248} Guardar  (Ctrl+S)" };
                if ui.button(label).clicked() {
                    save = true;
                }
                if ui.button("\u{E1BC} Código").on_hover_text("Generar código: cURL, Python, JavaScript, PowerShell").clicked() {
                    code = true;
                }
                if ui
                    .button("\u{E2DE} Rendimiento")
                    .on_hover_text("Prueba de carga: envía este request a un ritmo de TPS durante un tiempo y genera un informe PDF")
                    .clicked()
                {
                    load_test = true;
                }
            });
        });
        ui.add_space(6.0);

        // Método + URL
        ui.horizontal(|ui| {
            let current = draft.method.clone();
            egui::ComboBox::from_id_salt("method")
                .width(90.0)
                .selected_text(
                    RichText::new(&current)
                        .strong()
                        .color(method_color(ui.visuals().dark_mode, &current)),
                )
                .show_ui(ui, |ui| {
                    for m in METHODS {
                        let label = RichText::new(m)
                            .strong()
                            .color(method_color(ui.visuals().dark_mode, m));
                        changed |= ui
                            .selectable_value(&mut draft.method, m.to_string(), label)
                            .changed();
                    }
                });
            let width = (ui.available_width() - 80.0).max(100.0);
            let url = ui.add(
                TextEdit::singleline(&mut draft.url)
                    .font(TextStyle::Monospace)
                    .hint_text("https://api.ejemplo.com/recurso  ·  usa {{variables}}")
                    .desired_width(width),
            );
            let url = match &resolved {
                Some(p) if draft.url.contains("{{") => {
                    let mut tip = format!("Se enviará a:\n{}", p.url);
                    if !p.missing.is_empty() {
                        tip.push_str(&format!(
                            "\n\n\u{E4E0} Sin definir: {}",
                            p.missing.join(", ")
                        ));
                    }
                    url.on_hover_text(tip)
                }
                _ => url,
            };
            if url.changed() {
                let disabled: Vec<KeyValue> = draft
                    .params
                    .iter()
                    .filter(|p| !p.enabled && !p.is_empty())
                    .cloned()
                    .collect();
                draft.params = params_from_url(&draft.url);
                draft.params.extend(disabled);
                ensure_trailing(&mut draft.params);
                changed = true;
            }
            let send_btn = primary_button(" Enviar ");
            if ui
                .add_enabled(!sending, send_btn)
                .on_hover_text("Ctrl+Enter")
                .clicked()
            {
                send = true;
            }
        });
        ui.add_space(4.0);
        if let Some(p) = &resolved {
            credential_badges(ui, &vault::loaded(&self.store, col, p));
        }
        ui.add_space(4.0);

        // Pestañas
        let count = |rows: &[KeyValue]| {
            rows.iter()
                .filter(|r| r.enabled && !r.key.is_empty())
                .count()
        };
        let label = |name: &str, n: usize| {
            if n > 0 {
                format!("{name} ({n})")
            } else {
                name.to_string()
            }
        };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Params, label("Params", count(&draft.params)));
            let auth_label = match &draft.auth {
                Auth::Inherit | Auth::None => "Auth".to_string(),
                a => format!("Auth ({})", a.label()),
            };
            ui.selectable_value(&mut self.tab, Tab::Auth, auth_label);
            ui.selectable_value(&mut self.tab, Tab::Headers, label("Headers", count(&draft.headers)));
            let body_label = match draft.body_mode {
                BodyMode::None => "Body".to_string(),
                BodyMode::Raw if draft.body.is_empty() => "Body".to_string(),
                BodyMode::Raw => format!("Body ({})", draft.raw_type.label()),
                m => format!("Body ({})", m.label()),
            };
            ui.selectable_value(&mut self.tab, Tab::Body, body_label);
            let scripts = [&draft.pre_request, &draft.post_response].iter().filter(|s| !s.trim().is_empty()).count();
            ui.selectable_value(&mut self.tab, Tab::Scripts, label("Scripts", scripts))
                .on_hover_text("JavaScript antes de enviar (pre-request) y al recibir la respuesta (post-response), con el objeto pm de Postman");
            let n = draft.tests.iter().filter(|t| t.enabled).count() + draft.extract.iter().filter(|e| e.enabled).count();
            ui.selectable_value(&mut self.tab, Tab::Tests, label("Tests", n)).on_hover_text("Tests y variables con reglas, sin escribir código");
        });
        ui.separator();

        match self.tab {
            Tab::Params => {
                if kv_table(ui, "params", &mut draft.params) {
                    draft.url = url_with_params(&draft.url, &draft.params);
                    changed = true;
                }
            }
            Tab::Scripts => {
                changed |= scripts_editor(
                    ui,
                    "request-scripts",
                    &mut draft.pre_request,
                    &mut draft.post_response,
                    &mut self.script_kind,
                );
            }
            Tab::Tests => {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    changed |= tests_editor(ui, &mut draft.tests, &mut draft.extract, false);
                });
            }
            Tab::Auth => {
                ui.add_space(4.0);
                changed |= auth_editor(
                    ui,
                    "request",
                    &mut draft.auth,
                    col.is_some(),
                    inherited.as_ref(),
                );
            }
            Tab::Headers => {
                self.headers_json.retain(|o, _| self.tabs.iter().any(|t| t.opened == *o));
                let json = self.headers_json.entry(opened).or_default();
                json.sync(&draft.headers);
                // Con el JSON a medio escribir no se cambian headers por fuera: se perdería el texto.
                let json_error = json.error.clone().filter(|_| self.headers_as_json);
                // Credenciales de la bóveda: cada request elige cuáles lleva.
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.headers_as_json, false, "Tabla");
                    ui.selectable_value(&mut self.headers_as_json, true, "JSON")
                        .on_hover_text("Edita los headers como JSON: los cambios se aplican al escribir. Una línea con // queda desactivada (no se envía).");
                    ui.separator();
                    let empty = self.store.secrets.is_empty();
                    ui.add_enabled_ui(!empty && json_error.is_none(), |ui| {
                        ui.menu_button("\u{E2FA} Añadir de la bóveda", |ui| {
                            for s in &self.store.secrets {
                                let key = if vault::valid_header_name(&s.header) { s.header.trim().to_string() } else { s.name.clone() };
                                if ui.button(format!("\u{E2FA} {}  →  {key}", s.name)).clicked() {
                                    let at = match draft.headers.last() {
                                        Some(r) if r.is_empty() => draft.headers.len() - 1,
                                        _ => draft.headers.len(),
                                    };
                                    draft.headers.insert(at, KeyValue::new(key, format!("{{{{vault:{}}}}}", s.name)));
                                    changed = true;
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text("Añade un header con una credencial cifrada; viaja descifrada al enviar")
                        .on_disabled_hover_text(if empty {
                            "La bóveda está vacía: crea secretos en Herramientas → Bóveda de secretos"
                        } else {
                            "Corrige primero el JSON de los headers"
                        });
                    });
                    if let Some(e) = &json_error {
                        let red = status_color(ui.visuals().dark_mode, 500);
                        ui.add(egui::Label::new(RichText::new(format!("\u{E4E0} Sin aplicar · {e}")).color(red)).truncate())
                            .on_hover_text(format!("{e}\n\nMientras no se corrija, el request conserva los últimos headers válidos."));
                    }
                });
                // Headers con datos privados escritos a la vista: una sola tarjeta encima de la tabla,
                // con un botón por header, en vez de una línea suelta por cada uno.
                let private: Vec<(usize, String)> = draft
                    .headers
                    .iter()
                    .enumerate()
                    .filter(|(_, h)| {
                        !h.key.trim().is_empty()
                            && !h.value.trim().is_empty()
                            && !h.value.contains("{{")
                            && vault::looks_private(&h.key)
                            && json_error.is_none()
                    })
                    .map(|(i, h)| (i, h.key.trim().to_string()))
                    .collect();
                if !private.is_empty() {
                    ui.add_space(6.0);
                    let dark = ui.visuals().dark_mode;
                    egui::Frame::new()
                        .stroke(egui::Stroke::new(1.0, YELLOW))
                        .fill(if dark { ui.visuals().faint_bg_color } else { YELLOW_SOFT })
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            // Una sola línea (se parte solo si no cabe) para no quitarle alto a la tabla.
                            ui.horizontal_wrapped(|ui| {
                                let n = private.len();
                                ui.label(egui::RichText::new("\u{E4E0}").size(16.0).color(accent_ink(dark)));
                                ui.label(if n == 1 {
                                    "1 header privado a la vista:".to_string()
                                } else {
                                    format!("{n} headers privados a la vista:")
                                })
                                .on_hover_text("Muévelos a la bóveda: se guardan cifrados (AES-256-GCM) y en el header queda {{vault:nombre}}.");
                                for (i, key) in &private {
                                    if ui
                                        .small_button(format!("\u{E2FA} {key}"))
                                        .on_hover_text(format!("Mover «{key}» a la bóveda"))
                                        .clicked()
                                    {
                                        to_vault = vec![*i];
                                    }
                                }
                                if n > 1
                                    && ui
                                        .add(pressable(egui::Button::new(egui::RichText::new("Mover todos a la bóveda").color(Color32::BLACK).small()).fill(YELLOW)))
                                        .on_hover_text("Mueve todos estos headers a la bóveda")
                                        .clicked()
                                {
                                    to_vault = private.iter().map(|(i, _)| *i).collect();
                                }
                            });
                        });
                    ui.add_space(4.0);
                }

                // Headers que se añaden solos (auth, colección…): una línea compacta al pie.
                let auto: Vec<(String, String)> = resolved
                    .as_ref()
                    .map(|p| {
                        p.headers
                            .iter()
                            .filter(|(k, _)| !draft.headers.iter().any(|h| h.enabled && h.key.trim().eq_ignore_ascii_case(k)))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                // Reserva el alto de esa línea para que la tabla no la empuje fuera del área.
                let reserve = if auto.is_empty() { 0.0 } else { 30.0 };
                let table_h = (ui.available_height() - reserve).max(80.0);
                ui.allocate_ui(egui::vec2(ui.available_width(), table_h), |ui| {
                    if self.headers_as_json {
                        // La bóveda pudo añadir una fila en este mismo cuadro.
                        json.sync(&draft.headers);
                        if body_code_editor(ui, &mut json.text, RawType::Json) {
                            changed |= json.apply(&mut draft.headers);
                        }
                    } else {
                        changed |= kv_table_vault(ui, "headers", &mut draft.headers, Some(&self.store), &mut removed_header);
                    }
                });
                if !auto.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.weak("Se añaden automáticamente:");
                        for (k, v) in &auto {
                            let tip = if v.contains("{{vault:") {
                                "De la bóveda, cifrado".to_string()
                            } else if k.eq_ignore_ascii_case("authorization") {
                                "••••••".to_string()
                            } else {
                                v.clone()
                            };
                            ui.weak(k.as_str()).on_hover_text(tip);
                        }
                    });
                }
            }
            Tab::Body => {
                ui.horizontal(|ui| {
                    for m in BodyMode::ALL {
                        changed |= ui.radio_value(&mut draft.body_mode, m, m.label()).changed();
                    }
                    if draft.body_mode == BodyMode::Raw {
                        ui.separator();
                        egui::ComboBox::from_id_salt("raw-type")
                            .width(100.0)
                            .selected_text(draft.raw_type.label())
                            .show_ui(ui, |ui| {
                                for t in RawType::ALL {
                                    changed |= ui
                                        .selectable_value(&mut draft.raw_type, t, t.label())
                                        .changed();
                                }
                            });
                        if ui.button("{ } Formatear JSON").clicked() {
                            match serde_json::from_str::<serde_json::Value>(&draft.body) {
                                Ok(v) => {
                                    draft.body =
                                        serde_json::to_string_pretty(&v).unwrap_or_default();
                                    draft.raw_type = RawType::Json;
                                    changed = true;
                                }
                                Err(e) => self.status = format!("El body no es JSON válido: {e}"),
                            }
                        }
                    }
                });
                if matches!(draft.method.as_str(), "GET" | "HEAD")
                    && draft.body_mode != BodyMode::None
                {
                    ui.weak("Nota: los requests GET y HEAD se envían sin body.");
                }
                ui.add_space(4.0);
                match draft.body_mode {
                    BodyMode::None => {
                        ui.weak("Este request no tiene body.");
                    }
                    BodyMode::Raw => {
                        changed |= body_code_editor(ui, &mut draft.body, draft.raw_type);
                    }
                    BodyMode::UrlEncoded => {
                        changed |= kv_table(ui, "urlencoded", &mut draft.urlencoded)
                    }
                    BodyMode::FormData => changed |= form_table(ui, &mut draft.form),
                }
            }
        }

        if !to_vault.is_empty() {
            let moved: Vec<String> = to_vault.iter().filter_map(|&i| self.move_header_to_vault(i)).collect();
            changed = true;
            if !moved.is_empty() {
                let list = moved.iter().map(|k| format!("«{k}»")).collect::<Vec<_>>().join(", ");
                self.notify(true, "Movido a la bóveda", format!("{list} {}. Guarda el request (Ctrl+S) para quitar el valor de la colección.", if moved.len() == 1 { "quedó cifrado" } else { "quedaron cifrados" }));
            }
        }
        if let Some(h) = removed_header {
            let name = if h.key.trim().is_empty() { "El header".to_string() } else { format!("«{}»", h.key.trim()) };
            self.notify(true, "Header eliminado", format!("{name} se quitó del request. Guarda (Ctrl+S) para conservar el cambio."));
        }
        if changed {
            self.dirty = true;
        }
        if code {
            self.open_code_dialog();
        }
        if load_test {
            self.open_perf_window();
        }
        if save {
            self.save();
        }
        if send {
            self.start_send(ui.ctx());
        }
    }

    // ---------- Diálogos ----------

    /// Selector de colección destino (existente o nueva), usado al importar y al guardar.
    fn target_picker(
        store: &Store,
        ui: &mut egui::Ui,
        id: &str,
        target: &mut Target,
        new_collection: &mut String,
    ) {
        ui.label("Colección:");
        let current = match *target {
            Target::Existing(id) => store
                .collection(id)
                .map(|c| c.name.clone())
                .unwrap_or_default(),
            Target::New => "\u{E3D4} Nueva colección".into(),
        };
        egui::ComboBox::from_id_salt(id)
            .width(300.0)
            .selected_text(current)
            .show_ui(ui, |ui| {
                for c in &store.collections {
                    ui.selectable_value(target, Target::Existing(c.id), &c.name);
                }
                ui.selectable_value(target, Target::New, "\u{E3D4} Nueva colección");
            });
        ui.end_row();
        if *target == Target::New {
            ui.label("Nombre colección:");
            ui.add(TextEdit::singleline(new_collection).desired_width(300.0));
            ui.end_row();
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut accepted = false;
        let mut closed = false;

        let primary = |text: &str| primary_button(text);

        let modal = egui::Modal::new(egui::Id::unique("olloview-dialog")).show(ctx, |ui| match &mut dialog {
            Dialog::Name { title, value, .. } => {
                ui.set_width(dialog_w(ui, 340.0));
                ui.heading(title.as_str());
                ui.add_space(6.0);
                let r = ui.add(TextEdit::singleline(value).desired_width(f32::INFINITY));
                if !r.has_focus() && !r.lost_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let ok = ui.add_enabled(!value.trim().is_empty(), primary("Aceptar"));
                    if ok.clicked() || (enter && !value.trim().is_empty()) {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::Confirm { message, .. } => {
                ui.set_width(dialog_w(ui, 340.0));
                ui.label(message.as_str());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Sí")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::SaveAs(st) => {
                ui.set_width(dialog_w(ui, 460.0));
                ui.heading("Guardar en colección");
                ui.horizontal(|ui| {
                    method_label(ui, &st.request.method);
                    ui.monospace(short_url(&st.request.url, 50));
                });
                ui.add_space(6.0);
                egui::Grid::new("saveas-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    Self::target_picker(&self.store, ui, "saveas-target", &mut st.target, &mut st.new_collection);
                    ui.label("Nombre request:");
                    ui.add(TextEdit::singleline(&mut st.name).desired_width(300.0));
                    ui.end_row();
                });
                ui.add_space(8.0);
                let ok = !st.name.trim().is_empty() && (st.target != Target::New || !st.new_collection.trim().is_empty());
                ui.horizontal(|ui| {
                    if ui.add_enabled(ok, primary("Guardar")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::Environments(st) => {
                // Tamaño fijo (ajustado a la ventana): si no, el separador vertical ocupa todo
                // el alto disponible y el diálogo crece sin parar al añadir entornos.
                let screen = ui.ctx().content_rect().size();
                let width = 760.0_f32.min(screen.x - 60.0).max(420.0);
                let body_h = 340.0_f32.min(screen.y - 220.0).max(160.0);
                ui.set_width(width);
                ui.set_max_width(width);
                ui.heading("Entornos y variables");
                ui.weak("Usa {{nombre}} en la URL, headers, body o auth. Prioridad: entorno activo > colección > globales.");
                ui.add_space(6.0);
                let mut delete = None;
                let list_w = 190.0;
                ui.allocate_ui_with_layout(egui::vec2(width, body_h), Layout::left_to_right(Align::Min), |ui| {
                    ui.set_height(body_h);
                    ui.allocate_ui_with_layout(egui::vec2(list_w, body_h), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(list_w);
                        egui::ScrollArea::vertical().id_salt("env-list").max_height(body_h).auto_shrink([false, true]).show(ui, |ui| {
                            ui.selectable_value(&mut st.sel, None, "\u{E288} Globales");
                            ui.separator();
                            for e in &st.envs {
                                let active = self.store.active_env == Some(e.id);
                                let text = if active { format!("\u{E184} {}", e.name) } else { e.name.clone() };
                                ui.add(egui::Button::selectable(st.sel == Some(e.id), text).truncate())
                                    .clicked()
                                    .then(|| st.sel = Some(e.id));
                            }
                            ui.add_space(6.0);
                            if ui
                                .button("\u{E3D4} Nuevo entorno")
                                .on_hover_text("Luego eliges cómo cargar las variables: en la tabla o pegando un JSON")
                                .clicked()
                            {
                                let id = self.store.new_id();
                                let mut values = vec![];
                                ensure_trailing(&mut values);
                                st.envs.push(Environment { id, name: format!("Entorno {}", st.envs.len() + 1), values });
                                st.sel = Some(id);
                                st.json.for_sel = None;
                            }
                        });
                    });
                    ui.separator();
                    let right_w = ui.available_width();
                    ui.allocate_ui_with_layout(egui::vec2(right_w, body_h), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(right_w);
                        egui::ScrollArea::vertical().id_salt("env-values-scroll").max_height(body_h).auto_shrink([false, false]).show(ui, |ui| {
                        match st.sel.and_then(|id| st.envs.iter_mut().find(|e| e.id == id)) {
                            Some(env) => {
                                ui.horizontal(|ui| {
                                    ui.label("Nombre:");
                                    ui.add(TextEdit::singleline(&mut env.name).desired_width(220.0));
                                    if ui.button("\u{E4C0} Exportar").on_hover_text("Exportar en formato Postman").clicked() {
                                        if let Some(path) = rfd::FileDialog::new()
                                            .set_file_name(format!("{}.postman_environment.json", safe_file_name(&env.name)))
                                            .add_filter("Postman (JSON)", &["json"])
                                            .save_file()
                                        {
                                            self.status = match std::fs::write(&path, postman::export_environment(env)) {
                                                Ok(()) => format!("Entorno exportado a {}", path.display()),
                                                Err(e) => format!("No se pudo exportar: {e}"),
                                            };
                                        }
                                    }
                                    if ui.button("\u{E4A6} Eliminar").clicked() {
                                        delete = Some(env.id);
                                    }
                                });
                                ui.add_space(4.0);
                                if let Some(name) = vars_editor(ui, "env-values", &mut env.values, &mut st.json, Some(env.id)) {
                                    // Un entorno de Postman trae su nombre: se usa si aún tiene el nombre por defecto.
                                    if env.name.starts_with("Entorno ") {
                                        env.name = name;
                                    }
                                }
                            }
                            None => {
                                ui.label("Variables globales: valen para todas las colecciones y entornos.");
                                ui.add_space(4.0);
                                vars_editor(ui, "global-values", &mut st.globals, &mut st.json, None);
                            }
                        }
                        });
                    });
                });
                if let Some(id) = delete {
                    st.envs.retain(|e| e.id != id);
                    st.sel = None;
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Guardar")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::CollectionSettings(st) => {
                ui.set_width(dialog_w(ui, 620.0));
                ui.heading(format!("Colección «{}»", st.name));
                if st.tab == ColTab::Scripts {
                    ui.set_width(dialog_w(ui, 860.0));
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut st.tab, ColTab::Variables, "Variables");
                    ui.selectable_value(&mut st.tab, ColTab::Auth, format!("Autenticación ({})", st.auth.label()));
                    let n = [&st.pre_request, &st.post_response].iter().filter(|s| !s.trim().is_empty()).count();
                    ui.selectable_value(&mut st.tab, ColTab::Scripts, if n > 0 { format!("Scripts ({n})") } else { "Scripts".into() });
                });
                ui.separator();
                let size = if st.tab == ColTab::Scripts {
                    egui::vec2(dialog_w(ui, 840.0), dialog_h(ui, 380.0))
                } else {
                    egui::vec2(dialog_w(ui, 600.0), dialog_h(ui, 260.0))
                };
                ui.allocate_ui(size, |ui| {
                    ui.set_min_height(size.y - 20.0);
                    match st.tab {
                        ColTab::Auth => {
                            ui.weak("La usan los requests de la colección que tengan «Heredar de la colección».");
                            ui.add_space(4.0);
                            auth_editor(ui, "collection", &mut st.auth, false, None);
                        }
                        ColTab::Variables => {
                            ui.weak("Disponibles como {{nombre}} en todos los requests de esta colección.");
                            ui.add_space(4.0);
                            kv_table(ui, "col-vars", &mut st.variables);
                        }
                        ColTab::Scripts => {
                            ui.weak("Corren en cada request de la colección, antes que los de sus carpetas y del propio request.");
                            ui.add_space(4.0);
                            scripts_editor(ui, "col-scripts", &mut st.pre_request, &mut st.post_response, &mut st.script_kind);
                        }
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Guardar")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::FolderScripts { path, pre, post, kind, .. } => {
                ui.set_width(dialog_w(ui, 860.0));
                ui.heading(format!("\u{E1BC} Scripts de la carpeta «{}»", path.replace('/', " / ")));
                ui.weak("Corren en cada request de la carpeta (y sus subcarpetas), después de los de la colección.");
                ui.add_space(4.0);
                let size = egui::vec2(dialog_w(ui, 840.0), dialog_h(ui, 380.0));
                ui.allocate_ui(size, |ui| {
                    ui.set_min_height(size.y - 20.0);
                    scripts_editor(ui, "folder-scripts", pre, post, kind);
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Guardar")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::Packages(st) => {
                ui.set_width(dialog_w(ui, 860.0));
                ui.heading("\u{E390} Paquetes de scripts");
                ui.weak("Código reutilizable entre scripts. Exporta funciones con module.exports y úsalas con pm.require('@olloview/nombre').");
                ui.add_space(6.0);
                let body_h = dialog_h(ui, 380.0);
                let size = egui::vec2(ui.available_width(), body_h);
                ui.allocate_ui(size, |ui| ui.horizontal_top(|ui| {
                    ui.set_min_height(body_h);
                    ui.vertical(|ui| {
                        ui.set_width(200.0);
                        egui::ScrollArea::vertical().id_salt("pkg-list").max_height(body_h - 40.0).show(ui, |ui| {
                            for (i, p) in st.list.iter().enumerate() {
                                let name = if p.name.trim().is_empty() { "(sin nombre)".to_string() } else { p.name.clone() };
                                if ui.selectable_label(st.sel == Some(i), format!("\u{E390} {name}")).clicked() {
                                    st.sel = Some(i);
                                }
                            }
                        });
                        ui.add_space(6.0);
                        if ui.button("\u{E3D4} Nuevo paquete").clicked() {
                            let n = st.list.len() + 1;
                            let id = st.list.iter().map(|p| p.id).max().unwrap_or(0) + 1;
                            st.list.push(ScriptPackage {
                                id,
                                name: format!("paquete-{n}"),
                                description: String::new(),
                                code: "// Lo que exportes aquí queda disponible con pm.require().\nfunction saludar(nombre) {\n    return `Hola, ${nombre}`;\n}\n\nmodule.exports = { saludar };\n".into(),
                            });
                            st.sel = Some(st.list.len() - 1);
                        }
                    });
                    ui.separator();
                    ui.vertical(|ui| {
                        let mut delete = None;
                        match st.sel.and_then(|i| st.list.get_mut(i).map(|p| (i, p))) {
                            None => {
                                ui.add_space(40.0);
                                ui.weak("Crea un paquete o elige uno de la lista.");
                            }
                            Some((i, p)) => {
                                ui.horizontal(|ui| {
                                    ui.label("Nombre:");
                                    ui.add(TextEdit::singleline(&mut p.name).desired_width(200.0));
                                    if ui.button("\u{E4A6} Eliminar").clicked() {
                                        delete = Some(i);
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Descripción:");
                                    ui.add(TextEdit::singleline(&mut p.description).desired_width(f32::INFINITY));
                                });
                                let usage = format!("const {} = pm.require(\"@olloview/{}\");", js_ident(&p.name), package_name(&p.name));
                                ui.horizontal(|ui| {
                                    ui.weak("Uso:");
                                    ui.label(RichText::new(&usage).monospace());
                                    if ui.small_button("\u{E1CA}").on_hover_text("Copiar").clicked() {
                                        ui.ctx().copy_text(usage.clone());
                                    }
                                });
                                let dark = ui.visuals().dark_mode;
                                let base = ui.visuals().text_color();
                                let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                                    let mut job = js_highlight(text.as_str(), TextStyle::Monospace.resolve(ui.style()), dark, base);
                                    job.wrap.max_width = wrap;
                                    ui.ctx().fonts_mut(|f| f.layout_job(job))
                                };
                                let code_h = ui.available_height().max(80.0);
                                egui::ScrollArea::vertical().id_salt(("pkg-code", p.id)).max_height(code_h).show(ui, |ui| {
                                    ui.add(
                                        TextEdit::multiline(&mut p.code)
                                            .code_editor()
                                            .lock_focus(true)
                                            .desired_width(f32::INFINITY)
                                            .desired_rows((code_h / 18.0) as usize)
                                            .layouter(&mut layouter),
                                    );
                                });
                            }
                        }
                        if let Some(i) = delete {
                            st.list.remove(i);
                            st.sel = None;
                        }
                    });
                }));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Guardar")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                    ui.weak("Incluidos sin instalar nada: crypto-js, uuid y chai.");
                });
            }
            Dialog::Vault(st) => {
                ui.set_width(dialog_w(ui, 820.0));
                ui.heading("\u{E2FA} Bóveda de secretos");
                ui.weak("Para client-id, client-secret, tokens y claves. Se guardan cifrados (AES-256-GCM, resistente a ataques cuánticos) y nunca se muestran: solo se descifran al enviar.");
                ui.weak("Añádelos en cada request desde Headers → «Añadir de la bóveda», o escribe {{vault:nombre}} en la URL, headers, body o auth.");
                if !vault::ready() {
                    ui.colored_label(ERROR_RED, "La bóveda no está disponible: no se pudo abrir la clave de cifrado (boveda.clave).");
                }
                ui.add_space(6.0);
                // Alto fijo para el formulario completo: no crece, así que no necesita scroll.
                let body_h = dialog_h(ui, 380.0);
                ui.allocate_ui(egui::vec2(ui.available_width(), body_h), |ui| ui.horizontal_top(|ui| {
                    ui.set_min_height(body_h);
                    ui.vertical(|ui| {
                        ui.set_width(210.0);
                        egui::ScrollArea::vertical().id_salt("vault-list").max_height(body_h - 40.0).show(ui, |ui| {
                            for (i, r) in st.rows.iter().enumerate() {
                                let name = if r.name.trim().is_empty() { "(sin nombre)".to_string() } else { r.name.clone() };
                                if ui.selectable_label(st.sel == Some(i), format!("\u{E2FA} {name}")).clicked() {
                                    st.sel = Some(i);
                                }
                            }
                        });
                        ui.add_space(6.0);
                        if ui.button("\u{E3D4} Nuevo secreto").clicked() {
                            let id = st.rows.iter().map(|r| r.id).max().unwrap_or(0) + 1;
                            st.rows.push(VaultRow {
                                id,
                                name: format!("secreto-{}", st.rows.len() + 1),
                                description: String::new(),
                                header: String::new(),
                                collection: None,
                                encrypted: String::new(),
                                new_value: String::new(),
                            });
                            st.sel = Some(st.rows.len() - 1);
                        }
                    });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        let mut delete = None;
                        match st.sel.and_then(|i| st.rows.get_mut(i).map(|r| (i, r))) {
                            None => {
                                ui.add_space(40.0);
                                ui.weak("Crea un secreto o elige uno de la lista.");
                            }
                            Some((i, r)) => {
                                // Formulario apilado: etiqueta, campo y una línea de ayuda o estado
                                // debajo de cada campo, todos con el mismo ancho.
                                let w = ui.available_width().clamp(260.0, 440.0);
                                let dark = ui.visuals().dark_mode;
                                ui.vertical(|ui| {
                                    ui.set_width(w);
                                    form_label(ui, "Nombre");
                                    ui.horizontal(|ui| {
                                        let del_w = 96.0;
                                        ui.add(TextEdit::singleline(&mut r.name).desired_width(w - del_w - 8.0));
                                        if ui.add_sized([del_w, ui.spacing().interact_size.y], egui::Button::new("\u{E4A6} Eliminar")).clicked() {
                                            delete = Some(i);
                                        }
                                    });
                                    let usage = format!("{{{{vault:{}}}}}", vault::clean_name(&r.name));
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Úsalo como").small().weak());
                                        ui.label(RichText::new(&usage).small().monospace());
                                        if ui.small_button("\u{E1CA}").on_hover_text("Copiar").clicked() {
                                            ui.ctx().copy_text(usage.clone());
                                        }
                                    });
                                    form_gap(ui);

                                    form_label(ui, "Valor");
                                    let hint = if r.encrypted.is_empty() { "Escribe el valor (no se volverá a mostrar)" } else { "Escribe solo si quieres reemplazarlo" };
                                    ui.add(TextEdit::singleline(&mut r.new_value).password(true).hint_text(hint).desired_width(w));
                                    if !r.new_value.is_empty() {
                                        form_help(ui, "\u{E2FA} Se cifrará al guardar", accent_ink(dark));
                                    } else if r.encrypted.is_empty() {
                                        form_help(ui, "\u{E4E0} Sin valor todavía", status_color(dark, 400));
                                    } else {
                                        form_help(ui, "\u{E184} Guardado cifrado · AES-256-GCM · clave protegida con DPAPI", status_color(dark, 200));
                                    }
                                    form_gap(ui);

                                    form_label(ui, "Header sugerido");
                                    ui.add(TextEdit::singleline(&mut r.header).hint_text("p. ej. client-id").desired_width(w));
                                    if !r.header.trim().is_empty() && !vault::valid_header_name(&r.header) {
                                        form_help(ui, "\u{E4E0} Solo el nombre del header, sin espacios ni comillas", ERROR_RED);
                                    } else {
                                        form_help(ui, "Se usa al añadirlo a un request (Headers → Añadir de la bóveda)", ui.visuals().weak_text_color());
                                    }
                                    form_gap(ui);

                                    form_label(ui, "Descripción (opcional)");
                                    ui.add(TextEdit::singleline(&mut r.description).hint_text("p. ej. Cliente de pruebas del API de pagos").desired_width(w));
                                    form_help(ui, "Solo para ti; no se envía", ui.visuals().weak_text_color());
                                });
                            }
                        }
                        if let Some(i) = delete {
                            st.rows.remove(i);
                            st.sel = None;
                        }
                    });
                }));
                ui.separator();
                vault_password_form(ui, st);
                if !st.error.is_empty() {
                    ui.colored_label(ERROR_RED, &st.error);
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Guardar")).clicked() {
                        let mut names: Vec<String> = st.rows.iter().map(|r| vault::clean_name(&r.name)).collect();
                        names.sort();
                        if names.windows(2).any(|w| w[0] == w[1]) {
                            st.error = "Hay dos secretos con el mismo nombre.".into();
                        } else {
                            match st.password_to_save() {
                                Ok(p) => {
                                    st.password = p;
                                    accepted = true;
                                }
                                Err(e) => st.error = e,
                            }
                        }
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::ExportVault(st) => {
                let check = |pw: &str| vault::check_password(&self.store.vault_password, pw);
                vault_prompt(ui, "\u{E2FA} Exportar con la bóveda", "Exportar", "Exportar sin la bóveda", st, check, &mut accepted, &mut closed);
            }
            Dialog::ImportVault(st) => {
                let pending = &mut self.pending_import;
                let unlock = |pw: &str| pending.as_mut().map_or(Ok(()), |imp| imp.unlock(pw));
                vault_prompt(ui, "\u{E2FA} Importar con la bóveda", "Importar", "Importar sin la bóveda", st, unlock, &mut accepted, &mut closed);
            }
            Dialog::About => {
                ui.set_width(dialog_w(ui, 420.0));
                ui.horizontal(|ui| {
                    let dark = ui.visuals().dark_mode;
                    paint_logo(ui, 40.0);
                    ui.label(RichText::new("ollo").strong().size(26.0));
                    ui.add_space(-ui.spacing().item_spacing.x);
                    ui.label(RichText::new("View").strong().size(26.0).color(accent_ink(dark)));
                });
                ui.weak(format!("Versión {}", env!("CARGO_PKG_VERSION")));
                ui.add_space(6.0);
                ui.label("Cliente de APIs de escritorio: colecciones, entornos, scripts, Runner y pruebas de rendimiento.");
                ui.add_space(8.0);
                ui.strong("Atajos de teclado");
                egui::Grid::new("shortcuts").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                    for (k, v) in [
                        ("Ctrl+Enter", "Enviar el request"),
                        ("Ctrl+S", "Guardar el request"),
                        ("Ctrl+W", "Cerrar la pestaña"),
                        ("Ctrl+N", "Nueva colección"),
                        ("Ctrl+I", "Importar comando cURL"),
                    ] {
                        ui.label(RichText::new(k).monospace());
                        ui.label(v);
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                ui.weak("Íconos: Phosphor Icons (MIT). Motor de scripts: QuickJS (MIT).");
                ui.add_space(8.0);
                if ui.add(primary("Cerrar")).clicked() {
                    closed = true;
                }
            }
            Dialog::MoveRequest { col, folder, .. } => {
                ui.set_width(dialog_w(ui, 380.0));
                ui.heading("Mover a carpeta");
                ui.add_space(6.0);
                let folders = self.store.collection(*col).map(Collection::all_folders).unwrap_or_default();
                let shown = |f: &str| if f.is_empty() { "(raíz de la colección)".to_string() } else { f.replace('/', " / ") };
                egui::ComboBox::from_id_salt("move-folder").width(340.0).selected_text(shown(folder)).show_ui(ui, |ui| {
                    ui.selectable_value(folder, String::new(), shown(""));
                    for f in &folders {
                        ui.selectable_value(folder, f.clone(), shown(f));
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("Mover")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::Code(st) => {
                ui.set_width(dialog_w(ui, 720.0));
                ui.heading("Código del request");
                ui.horizontal(|ui| {
                    ui.label("Lenguaje:");
                    let before = st.lang;
                    egui::ComboBox::from_id_salt("code-lang").width(180.0).selected_text(st.lang.label()).show_ui(ui, |ui| {
                        for l in codegen::Lang::ALL {
                            ui.selectable_value(&mut st.lang, l, l.label());
                        }
                    });
                    if st.lang != before {
                        st.code = codegen::generate(st.lang, &st.prepared);
                    }
                });
                if !st.prepared.missing.is_empty() {
                    ui.colored_label(Color32::from_rgb(255, 170, 80), format!("\u{E4E0} Variables sin definir: {}", st.prepared.missing.join(", ")));
                }
                ui.weak("Las variables ya están sustituidas. Ojo: el código incluye tus tokens o contraseñas.");
                ui.add_space(4.0);
                egui::ScrollArea::both().max_height(380.0).show(ui, |ui| {
                    let mut text = st.code.as_str();
                    ui.add(TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY).desired_rows(14));
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary("\u{E1CA} Copiar")).clicked() {
                        ui.ctx().copy_text(st.code.clone());
                        self.status = "Código copiado al portapapeles".into();
                        closed = true;
                    }
                    if ui.button("Cerrar").clicked() {
                        closed = true;
                    }
                });
            }
            Dialog::ImportCurl(st) => {
                // Ancho fijo: un cURL con una URL o un token larguísimo no debe agrandar el diálogo.
                let width = 620.0_f32.min(ui.ctx().content_rect().width() - 80.0);
                ui.set_width(width);
                ui.set_max_width(width);
                ui.heading("Importar cURL");
                ui.weak("Pega un comando cURL (formato bash, cmd de Windows o PowerShell).");
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    let r = ui.add(
                        TextEdit::multiline(&mut st.text)
                            .code_editor()
                            .desired_rows(8)
                            .desired_width(width)
                            .hint_text("curl -X POST https://api.ejemplo.com/users \\\n  -H 'Content-Type: application/json' \\\n  -d '{\"nombre\":\"Ana\"}'"),
                    );
                    if st.text.is_empty() && ui.memory(|m| m.focused().is_none()) {
                        r.request_focus();
                    }
                });
                ui.add_space(6.0);

                let parsed = if st.text.trim().is_empty() { None } else { Some(curl::parse(&st.text)) };
                match &parsed {
                    Some(Ok(p)) => {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&p.method).strong().color(method_color(ui.visuals().dark_mode, &p.method)));
                                // Se recorta con «…»; al pasar el ratón se ve completa.
                                ui.add(egui::Label::new(RichText::new(&p.url).monospace()).truncate());
                            });
                            ui.weak(format!(
                                "{} header(s) · body: {}",
                                p.headers.len(),
                                if p.body.is_empty() { "vacío".to_string() } else { format!("{} caracteres", p.body.chars().count()) }
                            ));
                            if !p.ignored.is_empty() {
                                ui.weak(format!("Opciones ignoradas: {}", p.ignored.join(", ")));
                            }
                        });
                    }
                    Some(Err(e)) => {
                        ui.colored_label(ERROR_RED, e);
                    }
                    None => {}
                }
                ui.add_space(6.0);

                let suggested = match &parsed {
                    Some(Ok(p)) => suggest_name(&p.method, &p.url),
                    _ => "Nombre del request".into(),
                };
                let suggested: String = suggested.chars().take(45).collect();
                egui::Grid::new("import-grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    Self::target_picker(&self.store, ui, "import-target", &mut st.target, &mut st.new_collection);
                    ui.label("Nombre request:");
                    ui.add(TextEdit::singleline(&mut st.name).hint_text(suggested).desired_width(300.0));
                    ui.end_row();
                });
                ui.add_space(8.0);

                let can_import =
                    matches!(parsed, Some(Ok(_))) && (st.target != Target::New || !st.new_collection.trim().is_empty());
                ui.horizontal(|ui| {
                    if ui.add_enabled(can_import, primary("Importar")).clicked() {
                        accepted = true;
                    }
                    if ui.button("Cancelar").clicked() {
                        closed = true;
                    }
                });
            }
        });

        if modal.should_close() && !accepted {
            closed = true;
        }

        if accepted {
            match dialog {
                Dialog::Name { value, action, .. } => {
                    self.apply_name(action, value.trim().to_string())
                }
                Dialog::Confirm { action, .. } => self.apply_confirm(action, ctx),
                Dialog::ImportCurl(st) => self.import_curl(st),
                Dialog::SaveAs(st) => self.save_as(st),
                Dialog::Environments(mut st) => {
                    for e in &mut st.envs {
                        e.values.retain(|v| !v.is_empty());
                    }
                    st.globals.retain(|v| !v.is_empty());
                    if self
                        .store
                        .active_env
                        .is_some_and(|id| !st.envs.iter().any(|e| e.id == id))
                    {
                        self.store.active_env = None;
                    }
                    self.store.environments = st.envs;
                    self.store.globals = st.globals;
                    self.persist();
                    self.notify(true, "Entornos guardados", "Las variables se guardaron correctamente.");
                }
                Dialog::CollectionSettings(mut st) => {
                    st.variables.retain(|v| !v.is_empty());
                    if let Some(col) = self.store.collection_mut(st.id) {
                        col.variables = st.variables;
                        col.auth = st.auth;
                        col.pre_request = st.pre_request;
                        col.post_response = st.post_response;
                    }
                    self.persist();
                    self.notify(true, "Colección guardada", "Variables, autenticación y scripts actualizados.");
                }
                Dialog::Code(_) | Dialog::About => {}
                Dialog::ExportVault(st) => self.export_all_to_file((!st.skip).then_some(st.password.as_str())),
                Dialog::ImportVault(_) => self.apply_import(ctx),
                Dialog::Vault(st) => {
                    let mut secrets = vec![];
                    let mut errors = vec![];
                    for mut row in st.rows {
                        let name = vault::clean_name(&row.name);
                        if name.is_empty() {
                            continue;
                        }
                        let value = if row.new_value.is_empty() {
                            row.encrypted.clone()
                        } else {
                            match vault::encrypt(&row.new_value) {
                                Ok(v) => v,
                                Err(e) => {
                                    errors.push(format!("{name}: {e}"));
                                    row.encrypted.clone()
                                }
                            }
                        };
                        row.new_value.clear();
                        if value.is_empty() {
                            continue;
                        }
                        let mut header = row.header.trim().to_string();
                        if !header.is_empty() && !vault::valid_header_name(&header) {
                            errors.push(format!(
                                "{name}: el nombre del header no es válido y se quitó"
                            ));
                            header.clear();
                        }
                        secrets.push(Secret {
                            id: row.id,
                            name,
                            description: row.description,
                            value,
                            header,
                            collection: row.collection,
                        });
                    }
                    self.store.secrets = secrets;
                    self.store.vault_password = st.password;
                    self.persist();
                    if errors.is_empty() {
                        let n = self.store.secrets.len();
                        self.notify(true, "Bóveda guardada correctamente", format!("{n} secreto(s) cifrados con AES-256-GCM."));
                    } else {
                        self.notify(false, "No se pudo guardar todo", errors.join(" · "));
                    }
                }
                Dialog::MoveRequest { col, req, folder } => self.move_request(col, req, folder),
                Dialog::FolderScripts {
                    col,
                    path,
                    pre,
                    post,
                    ..
                } => {
                    if let Some(c) = self.store.collection_mut(col) {
                        c.folder_scripts.retain(|s| s.path != path);
                        if !pre.trim().is_empty() || !post.trim().is_empty() {
                            c.folder_scripts.push(FolderScripts {
                                path,
                                pre_request: pre,
                                post_response: post,
                            });
                        }
                    }
                    self.persist();
                    self.notify(true, "Scripts guardados", "Los scripts de la carpeta se guardaron correctamente.");
                }
                Dialog::Packages(st) => {
                    let mut list = st.list;
                    for p in &mut list {
                        p.name = package_name(&p.name);
                    }
                    list.retain(|p| !p.name.is_empty());
                    self.store.packages = list;
                    self.persist();
                    self.notify(true, "Paquetes guardados", format!("{} paquete(s) disponibles para tus scripts.", self.store.packages.len()));
                }
            }
        } else if !closed && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }
}

/// Tabla editable clave/valor. Devuelve true si algo cambió.
fn kv_table(ui: &mut egui::Ui, id: &str, rows: &mut Vec<KeyValue>) -> bool {
    kv_table_vault(ui, id, rows, None, &mut None)
}

/// Nombre del secreto si el valor es exactamente {{vault:nombre}}.
fn vault_ref(value: &str) -> Option<&str> {
    value.trim().strip_prefix("{{vault:")?.strip_suffix("}}").map(str::trim).filter(|n| !n.is_empty())
}

/// Tabla Key/Value. Las filas con el check apagado se ven atenuadas (no se envían).
/// Con `store`, las filas cuyo valor es {{vault:nombre}} muestran la etiqueta de la credencial
/// en lugar del valor (que nunca se ve).
fn kv_table_vault(
    ui: &mut egui::Ui,
    id: &str,
    rows: &mut Vec<KeyValue>,
    store: Option<&Store>,
    removed: &mut Option<KeyValue>,
) -> bool {
    ensure_trailing(rows);
    let mut changed = false;
    let mut remove = None;
    let last = rows.len() - 1;
    let row_h = ui.spacing().interact_size.y;
    // Columnas fijas para el check y el botón de quitar; Key y Value se reparten el resto
    // (descontando el espaciado y la barra de desplazamiento) para que nada se salga.
    const CHECK_W: f32 = 22.0;
    const DEL_W: f32 = 28.0;
    let s = ui.spacing().scroll;
    let gaps = 3.0 * 8.0 + s.bar_width + s.bar_inner_margin + s.bar_outer_margin + 12.0;
    // Con la ventana maximizada las columnas no crecen sin límite: así la papelera queda junto
    // al Value y no pegada al borde derecho.
    let col_width = ((ui.available_width() - CHECK_W - DEL_W - gaps) / 2.0).clamp(120.0, 440.0);

    // Sin altura mínima: si hay poco espacio la tabla se desplaza en vez de salirse del área.
    // Ancho completo: la barra de desplazamiento queda en el margen derecho reservado.
    egui::ScrollArea::vertical().auto_shrink([false, true]).min_scrolled_height(0.0).max_height(ui.available_height()).show(ui, |ui| {
        egui::Grid::new(id).num_columns(4).striped(true).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("");
            ui.strong("Key");
            ui.strong("Value");
            ui.label("");
            ui.end_row();
            for (i, row) in rows.iter_mut().enumerate() {
                if i == last {
                    ui.label("");
                } else {
                    changed |= ui.checkbox(&mut row.enabled, "").on_hover_text(if row.enabled { "Se envía" } else { "No se envía" }).changed();
                }
                // Check apagado: la fila se ve atenuada y no se envía.
                let dim = i != last && !row.enabled;
                ui.scope(|ui| {
                    if dim {
                        ui.multiply_opacity(0.35);
                    }
                    changed |= ui.add_sized([col_width, row_h], TextEdit::singleline(&mut row.key).hint_text("Key")).changed();
                });
                ui.scope(|ui| {
                    if dim {
                        ui.multiply_opacity(0.35);
                    }
                    let credential = store.filter(|_| i != last).and_then(|s| vault_ref(&row.value).map(|name| (s, name.to_string())));
                    match credential {
                        // Credencial de la bóveda: se ve la etiqueta, nunca el valor.
                        Some((s, name)) => {
                            let problem = if !s.secrets.iter().any(|x| x.name == name) {
                                Some("no existe en la bóveda".to_string())
                            } else if !vault::ready() {
                                Some("la bóveda no tiene la clave de cifrado".to_string())
                            } else {
                                None
                            };
                            let l = vault::Loaded { name, header: Some(row.key.trim().to_string()), problem };
                            ui.allocate_ui_with_layout(egui::vec2(col_width, row_h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                credential_badge(ui, &l);
                            });
                        }
                        None => {
                            changed |= ui.add_sized([col_width, row_h], TextEdit::singleline(&mut row.value).hint_text("Value")).changed();
                        }
                    }
                });
                if i == last {
                    ui.label("");
                } else if ui
                    .add_sized([DEL_W, row_h], egui::Button::new("\u{E4A6}").frame_when_inactive(false))
                    .on_hover_text("Quitar")
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    });

    if let Some(i) = remove {
        *removed = Some(rows.remove(i));
        changed = true;
    }
    changed
}

/// Editor de tests (comprobaciones) y de variables a guardar desde la respuesta.
/// `in_flow`: en un flujo las variables siempre se guardan en las del flujo (sin elegir ámbito).
fn tests_editor(
    ui: &mut egui::Ui,
    tests: &mut Vec<TestRule>,
    extract: &mut Vec<Extraction>,
    in_flow: bool,
) -> bool {
    let mut changed = false;
    ui.add_space(4.0);
    ui.strong("Comprobaciones");
    ui.weak("Se evalúan al recibir la respuesta. Ejemplo: Status code es igual a 200. En los valores puedes usar {{variables}}.");
    ui.add_space(4.0);
    let mut remove = None;
    egui::Grid::new("tests-grid")
        .num_columns(6)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            for (i, t) in tests.iter_mut().enumerate() {
                changed |= ui.checkbox(&mut t.enabled, "").changed();
                egui::ComboBox::from_id_salt(("test-target", i))
                    .width(110.0)
                    .selected_text(t.target.label())
                    .show_ui(ui, |ui| {
                        for target in TestTarget::ALL {
                            changed |= ui
                                .selectable_value(&mut t.target, target, target.label())
                                .changed();
                        }
                    });
                if t.target.needs_path() {
                    let hint = if t.target == TestTarget::Json {
                        "ruta, p. ej. data.items[0].id"
                    } else {
                        "nombre del header"
                    };
                    changed |= ui
                        .add_sized(
                            [180.0, 20.0],
                            TextEdit::singleline(&mut t.path).hint_text(hint),
                        )
                        .changed();
                } else {
                    ui.label("");
                }
                egui::ComboBox::from_id_salt(("test-op", i))
                    .width(110.0)
                    .selected_text(t.op.label())
                    .show_ui(ui, |ui| {
                        for op in TestOp::ALL {
                            changed |= ui.selectable_value(&mut t.op, op, op.label()).changed();
                        }
                    });
                if t.op.needs_value() {
                    changed |= ui
                        .add_sized(
                            [140.0, 20.0],
                            TextEdit::singleline(&mut t.expected).hint_text("valor esperado"),
                        )
                        .changed();
                } else {
                    ui.label("");
                }
                if ui
                    .small_button("\u{E4A6}")
                    .on_hover_text("Quitar")
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        tests.remove(i);
        changed = true;
    }
    ui.horizontal(|ui| {
        if ui.button("\u{E3D4} Añadir comprobación").clicked() {
            tests.push(TestRule::default());
            changed = true;
        }
        if ui
            .button("\u{E3D4} JSON existe")
            .on_hover_text("Comprobar que un campo del JSON existe")
            .clicked()
        {
            tests.push(TestRule {
                target: TestTarget::Json,
                op: TestOp::Exists,
                expected: String::new(),
                ..Default::default()
            });
            changed = true;
        }
        if ui.button("\u{E3D4} Tiempo < 1000 ms").clicked() {
            tests.push(TestRule {
                target: TestTarget::Time,
                op: TestOp::Less,
                expected: "1000".into(),
                ..Default::default()
            });
            changed = true;
        }
    });

    ui.add_space(10.0);
    ui.separator();
    if in_flow {
        ui.strong("Guardar en variables del flujo");
        ui.weak("Toma un dato de la respuesta para los pasos siguientes. Ejemplo: token ← JSON data.token, y luego usa {{token}}.");
    } else {
        ui.strong("Guardar en variables");
        ui.weak("Toma un dato de la respuesta y lo guarda como variable. Ejemplo: el token del login, para usarlo luego como {{token}}.");
    }
    ui.add_space(4.0);
    let mut remove = None;
    egui::Grid::new("extract-grid")
        .num_columns(6)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            for (i, e) in extract.iter_mut().enumerate() {
                changed |= ui.checkbox(&mut e.enabled, "").changed();
                changed |= ui
                    .add_sized(
                        [120.0, 20.0],
                        TextEdit::singleline(&mut e.variable).hint_text("variable"),
                    )
                    .changed();
                ui.label("←");
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("extract-source", i))
                        .width(110.0)
                        .selected_text(e.source.label())
                        .show_ui(ui, |ui| {
                            for source in TestTarget::ALL {
                                changed |= ui
                                    .selectable_value(&mut e.source, source, source.label())
                                    .changed();
                            }
                        });
                    if e.source.needs_path() {
                        let hint = if e.source == TestTarget::Json {
                            "ruta, p. ej. data.token"
                        } else {
                            "nombre del header"
                        };
                        changed |= ui
                            .add_sized(
                                [180.0, 20.0],
                                TextEdit::singleline(&mut e.path).hint_text(hint),
                            )
                            .changed();
                    }
                });
                if in_flow {
                    ui.weak("→ flujo");
                } else {
                    egui::ComboBox::from_id_salt(("extract-scope", i))
                        .width(120.0)
                        .selected_text(e.scope.label())
                        .show_ui(ui, |ui| {
                            for scope in VarScope::ALL {
                                changed |= ui
                                    .selectable_value(&mut e.scope, scope, scope.label())
                                    .changed();
                            }
                        });
                }
                if ui
                    .small_button("\u{E4A6}")
                    .on_hover_text("Quitar")
                    .clicked()
                {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
    if let Some(i) = remove {
        extract.remove(i);
        changed = true;
    }
    if ui.button("\u{E3D4} Añadir variable").clicked() {
        extract.push(Extraction::default());
        changed = true;
    }
    changed
}

/// Tabla del body form-data: cada campo es texto o un archivo. Devuelve true si algo cambió.
fn form_table(ui: &mut egui::Ui, rows: &mut Vec<FormField>) -> bool {
    if rows.last().is_none_or(|r| !r.is_empty()) {
        rows.push(FormField {
            enabled: true,
            ..Default::default()
        });
    }
    let mut changed = false;
    let mut remove = None;
    let last = rows.len() - 1;
    let col_width = ((ui.available_width() - 200.0) / 2.0).max(120.0);
    let row_h = ui.spacing().interact_size.y;

    egui::ScrollArea::vertical().show(ui, |ui| {
        egui::Grid::new("form-data")
            .num_columns(5)
            .striped(true)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label("");
                ui.strong("Key");
                ui.strong("Tipo");
                ui.strong("Value");
                ui.label("");
                ui.end_row();
                for (i, row) in rows.iter_mut().enumerate() {
                    if i == last {
                        ui.label("");
                    } else {
                        changed |= ui.checkbox(&mut row.enabled, "").changed();
                    }
                    changed |= ui
                        .add_sized(
                            [col_width, row_h],
                            TextEdit::singleline(&mut row.key).hint_text("Key"),
                        )
                        .changed();
                    egui::ComboBox::from_id_salt(("form-type", i))
                        .width(70.0)
                        .selected_text(if row.is_file { "Archivo" } else { "Texto" })
                        .show_ui(ui, |ui| {
                            changed |= ui
                                .selectable_value(&mut row.is_file, false, "Texto")
                                .changed();
                            changed |= ui
                                .selectable_value(&mut row.is_file, true, "Archivo")
                                .changed();
                        });
                    if row.is_file {
                        ui.horizontal(|ui| {
                            let name = std::path::Path::new(&row.value).file_name().map_or_else(
                                || "(ningún archivo)".to_string(),
                                |n| n.to_string_lossy().into_owned(),
                            );
                            if ui.button("\u{E256} Elegir…").clicked() {
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_title("Elegir archivo para enviar")
                                    .pick_file()
                                {
                                    row.value = path.display().to_string();
                                    changed = true;
                                }
                            }
                            ui.label(name).on_hover_text(&row.value);
                        });
                    } else {
                        changed |= ui
                            .add_sized(
                                [col_width, row_h],
                                TextEdit::singleline(&mut row.value).hint_text("Value"),
                            )
                            .changed();
                    }
                    if i == last {
                        ui.label("");
                    } else if ui
                        .small_button("\u{E4A6}")
                        .on_hover_text("Quitar")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
    });

    if let Some(i) = remove {
        rows.remove(i);
        changed = true;
    }
    changed
}

impl eframe::App for OlloViewApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_response();
        if self.dialog.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::S))
        {
            self.save_all();
        }
        if self.dialog.is_none()
            && self.pending.is_none()
            && self.draft.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter))
        {
            self.start_send(&ctx);
        }
        if self.dialog.is_none()
            && !self.tabs.is_empty()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, Key::W))
        {
            self.close_many(None, false);
        }
        if self.dialog.is_none()
            && !self.tabs.is_empty()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::W))
        {
            self.close_tab(self.active, false);
        }
        if self.dialog.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::N))
        {
            self.dialog = Some(new_collection_dialog());
        }
        if self.dialog.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::I))
        {
            self.dialog = Some(self.new_import_dialog());
        }
        self.poll_runner();
        self.poll_perf();
        self.flows_tick();

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let dark = ui.visuals().dark_mode;
                paint_logo(ui, 26.0);
                ui.label(RichText::new("ollo").strong().size(18.0));
                ui.add_space(-ui.spacing().item_spacing.x);
                ui.label(
                    RichText::new("View")
                        .strong()
                        .size(18.0)
                        .color(accent_ink(dark)),
                );
                ui.add_space(10.0);
                self.menu_bar(ui, &ctx);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let current = self
                        .store
                        .active_environment()
                        .map_or_else(|| "Sin entorno".to_string(), |e| e.name.clone());
                    let mut env_changed = false;
                    egui::ComboBox::from_id_salt("active-env")
                        .width(160.0)
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            env_changed |= ui
                                .selectable_value(&mut self.store.active_env, None, "Sin entorno")
                                .changed();
                            for e in &self.store.environments {
                                env_changed |= ui
                                    .selectable_value(
                                        &mut self.store.active_env,
                                        Some(e.id),
                                        &e.name,
                                    )
                                    .changed();
                            }
                        });
                    if env_changed {
                        self.persist();
                    }
                    ui.weak("\u{E288} Entorno:");
                });
            });
            ui.add_space(4.0);
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.small(&self.status);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.small(RichText::new(self.path.display().to_string()).weak());
                });
            });
        });

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| self.sidebar(ui));

        egui::CentralPanel::default().show(ui, |ui| {
            if self.side_tab == SideTab::Flows {
                self.flow_workspace(ui);
            } else if self.draft.is_some() {
                egui::Panel::top("tab-bar").show(ui, |ui| self.tab_bar(ui));
                let h = ui.available_height();
                egui::Panel::bottom("response")
                    .resizable(true)
                    .default_size((h * 0.55).max(200.0))
                    .min_size((h * 0.3).max(160.0))
                    // Deja al menos 380 px para el editor del request (URL, pestañas, avisos y varias filas).
                    .max_size((h - 380.0).max(160.0))
                    .show(ui, |ui| {
                        // Sin esto el panel se encoge al contenido (p. ej. «Pulsa Enviar…») y se queda pequeño.
                        ui.set_min_height(ui.max_rect().height());
                        self.response_view(ui)
                    });
                // Nada del editor se dibuja encima del panel de respuesta.
                let area = ui.max_rect().intersect(ui.clip_rect());
                ui.set_clip_rect(area);
                self.editor(ui);
            } else {
                self.welcome(ui);
            }
        });

        self.runner_window(&ctx);
        self.perf_window(&ctx);
        self.mocks_window(&ctx);
        self.dialogs(&ctx);
        self.toast_view(&ctx);
    }
}

impl OlloViewApp {
    /// Barra de pestañas de requests abiertos.
    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut activate = None;
        let mut close = None;
        // Cerrar varias: Some(None) = todas; Some(Some(o)) = todas menos `o`.
        let mut close_many: Option<Option<Opened>> = None;
        let dark = ui.visuals().dark_mode;
        let many = self.tabs.len() > 1;
        ui.horizontal(|ui| {
        // Botón fijo a la derecha (no se va con el scroll de las pestañas).
        if many {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .small_button(format!("\u{E4F6} Cerrar todas ({})", self.tabs.len()))
                    .on_hover_text("Cierra todas las pestañas (Ctrl+Shift+W). Si alguna tiene cambios sin guardar, te pregunta antes.")
                    .clicked()
                {
                    close_many = Some(None);
                }
                ui.separator();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    self.tab_strip(ui, dark, &mut activate, &mut close, &mut close_many);
                });
            });
        } else {
            self.tab_strip(ui, dark, &mut activate, &mut close, &mut close_many);
        }
        });
        if let Some(keep) = close_many {
            self.close_many(keep, false);
        } else if let Some(i) = activate {
            self.activate(i);
        }
        if close_many.is_none() {
            if let Some(i) = close {
                self.close_tab(i, false);
            }
        }
    }

    /// Las pestañas en sí, con scroll horizontal si no caben.
    fn tab_strip(
        &self,
        ui: &mut egui::Ui,
        dark: bool,
        activate: &mut Option<usize>,
        close: &mut Option<usize>,
        close_many: &mut Option<Option<Opened>>,
    ) {
        let many = self.tabs.len() > 1;
        egui::ScrollArea::horizontal()
            .id_salt("tabs-scroll")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, t) in self.tabs.iter().enumerate() {
                        let is_active = i == self.active;
                        let (draft, dirty) = match (&self.draft, is_active) {
                            (Some(d), true) => (d, self.dirty),
                            _ => (&t.draft, t.dirty),
                        };
                        let mut job = LayoutJob::default();
                        let font = TextStyle::Small.resolve(ui.style());
                        let short = if draft.method == "DELETE" {
                            "DEL"
                        } else {
                            draft.method.as_str()
                        };
                        job.append(
                            short,
                            0.0,
                            egui::TextFormat::simple(
                                font.clone(),
                                // Sobre la pastilla amarilla el verde/azul del método no se lee.
                                if is_active { INK } else { method_color(dark, &draft.method) },
                            ),
                        );
                        let mut name: String = draft.name.chars().take(28).collect();
                        if draft.name.chars().count() > 28 {
                            name.push('…');
                        }
                        if matches!(t.opened, Opened::History(_)) {
                            name = format!("\u{E1A0} {name}");
                        }
                        if dirty {
                            name.push_str(" ●");
                        }
                        job.append(
                            &name,
                            6.0,
                            egui::TextFormat::simple(
                                TextStyle::Body.resolve(ui.style()),
                                if is_active { INK } else { ui.visuals().text_color() },
                            ),
                        );
                        let r = ui.selectable_label(is_active, job).on_hover_text(
                            if draft.url.is_empty() {
                                "(sin URL)"
                            } else {
                                draft.url.as_str()
                            },
                        );
                        if r.clicked() {
                            *activate = Some(i);
                        }
                        if r.middle_clicked() {
                            *close = Some(i);
                        }
                        r.context_menu(|ui| {
                            if ui.button("\u{E4F6} Cerrar").clicked() {
                                *close = Some(i);
                                ui.close();
                            }
                            if ui.add_enabled(many, egui::Button::new("Cerrar las demás")).clicked() {
                                *close_many = Some(Some(t.opened));
                                ui.close();
                            }
                            if ui.add_enabled(many, egui::Button::new("Cerrar todas").shortcut_text("Ctrl+Shift+W")).clicked() {
                                *close_many = Some(None);
                                ui.close();
                            }
                        });
                        if ui
                            .small_button("\u{E4F6}")
                            .on_hover_text("Cerrar (Ctrl+W) · clic derecho en la pestaña para cerrar varias")
                            .clicked()
                        {
                            *close = Some(i);
                        }
                        ui.separator();
                    }
                });
            });
    }

    // ---------- Pruebas de rendimiento ----------

    fn vault_dialog(&self) -> Dialog {
        let rows: Vec<VaultRow> = self
            .store
            .secrets
            .iter()
            .map(|s| VaultRow {
                id: s.id,
                name: s.name.clone(),
                description: s.description.clone(),
                header: s.header.clone(),
                collection: s.collection,
                encrypted: s.value.clone(),
                new_value: String::new(),
            })
            .collect();
        let sel = if rows.is_empty() { None } else { Some(0) };
        Dialog::Vault(VaultState {
            rows,
            sel,
            error: String::new(),
            password: self.store.vault_password.clone(),
            edit: if self.store.vault_password.is_empty() { PasswordEdit::Change } else { PasswordEdit::Keep },
            current: String::new(),
            new: String::new(),
            repeat: String::new(),
        })
    }

    /// Pasa el valor de un header del request abierto a la bóveda (cifrado) y deja {{vault:nombre}}.
    /// Cifra el valor del header `i` en la bóveda y deja `{{vault:nombre}}`; devuelve el header movido.
    fn move_header_to_vault(&mut self, i: usize) -> Option<String> {
        let h = self.draft.as_ref().and_then(|d| d.headers.get(i)).cloned()?;
        let encrypted = match vault::encrypt(h.value.trim()) {
            Ok(v) => v,
            Err(e) => {
                self.notify(false, "No se pudo mover a la bóveda", e.to_string());
                return None;
            }
        };
        let base = vault::clean_name(h.key.trim());
        let mut name = base.clone();
        let mut n = 2;
        while self.store.secrets.iter().any(|s| s.name == name) {
            name = format!("{base}-{n}");
            n += 1;
        }
        let id = self.store.secrets.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.store.secrets.push(Secret {
            id,
            name: name.clone(),
            description: format!("Header {}", h.key.trim()),
            value: encrypted,
            header: if vault::valid_header_name(&h.key) { h.key.trim().to_string() } else { String::new() },
            collection: None,
        });
        if let Some(d) = self.draft.as_mut() {
            d.headers[i].value = format!("{{{{vault:{name}}}}}");
        }
        self.persist();
        Some(h.key.trim().to_string())
    }

    /// Menú principal: Archivo, Ver, Herramientas y Ayuda.
    fn menu_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let has_draft = self.draft.is_some();
        let collections: Vec<(u64, String)> = self
            .store
            .collections
            .iter()
            .map(|c| (c.id, c.name.clone()))
            .collect();
        let mut import_postman = false;
        let mut export: Option<u64> = None;
        let mut run: Option<u64> = None;
        let mut save = false;
        let mut save_all = false;
        let mut export_all = false;
        let mut import_all = false;
        let mut close_tab = false;
        let mut close_all = false;
        let mut theme = false;
        let mut perf = false;
        let mut code = false;
        let shortcut = |ui: &mut egui::Ui, label: &str, keys: &str, enabled: bool| {
            ui.add_enabled(enabled, egui::Button::new(label).shortcut_text(keys))
                .clicked()
        };
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Archivo", |ui| {
                if shortcut(ui, "\u{E3D4} Nueva colección…", "Ctrl+N", true) {
                    self.dialog = Some(new_collection_dialog());
                    ui.close();
                }
                ui.separator();
                if shortcut(ui, "\u{E20C} Importar comando cURL…", "Ctrl+I", true) {
                    self.dialog = Some(self.new_import_dialog());
                    ui.close();
                }
                if ui
                    .button("\u{E20C} Importar de Postman (colección o entorno)…")
                    .clicked()
                {
                    import_postman = true;
                    ui.close();
                }
                ui.add_enabled_ui(!collections.is_empty(), |ui| {
                    ui.menu_button("\u{E4C0} Exportar colección (Postman v2.1)", |ui| {
                        for (id, name) in &collections {
                            if ui.button(name).clicked() {
                                export = Some(*id);
                                ui.close();
                            }
                        }
                    });
                });
                ui.separator();
                if ui.add_enabled(has_draft, egui::Button::new("\u{E248} Guardar request")).clicked() {
                    save = true;
                    ui.close();
                }
                if shortcut(ui, "\u{E248} Guardar todo", "Ctrl+S", true) {
                    save_all = true;
                    ui.close();
                }
                ui.separator();
                if ui.button("\u{EAF0} Exportar todo olloView…").on_hover_text("Ajustes, colecciones, entornos, globales, flujos, mocks y paquetes, sin historial. La bóveda se incluye, cifrada, si le configuraste una contraseña").clicked() {
                    export_all = true;
                    ui.close();
                }
                if ui.button("\u{E20C} Importar todo olloView…").on_hover_text("Reemplaza tus datos por los de una exportación (se guarda una copia de seguridad antes)").clicked() {
                    import_all = true;
                    ui.close();
                }
                if shortcut(
                    ui,
                    "\u{E4F6} Cerrar pestaña",
                    "Ctrl+W",
                    !self.tabs.is_empty(),
                ) {
                    close_tab = true;
                    ui.close();
                }
                if shortcut(ui, "\u{E4F6} Cerrar todas las pestañas", "Ctrl+Shift+W", !self.tabs.is_empty()) {
                    close_all = true;
                    ui.close();
                }
                ui.separator();
                if ui.button("Salir").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Ver", |ui| {
                let label = if self.dark {
                    "\u{E472} Tema claro"
                } else {
                    "\u{E330} Tema oscuro"
                };
                if ui.button(label).clicked() {
                    theme = true;
                    ui.close();
                }
                ui.separator();
                if ui
                    .radio(
                        self.side_tab == SideTab::Collections,
                        "\u{E24A} Colecciones",
                    )
                    .clicked()
                {
                    self.side_tab = SideTab::Collections;
                    ui.close();
                }
                if ui
                    .radio(self.side_tab == SideTab::Flows, "\u{E6EC} Flujos")
                    .clicked()
                {
                    self.side_tab = SideTab::Flows;
                    ui.close();
                }
                if ui
                    .radio(self.side_tab == SideTab::History, "\u{E1A0} Historial")
                    .clicked()
                {
                    self.side_tab = SideTab::History;
                    ui.close();
                }
            });
            ui.menu_button("Herramientas", |ui| {
                if ui
                    .button("\u{E272} Entornos y variables globales…")
                    .clicked()
                {
                    self.dialog = Some(self.env_dialog());
                    ui.close();
                }
                if ui
                    .button(format!(
                        "\u{E2FA} Bóveda de secretos ({})…",
                        self.store.secrets.len()
                    ))
                    .clicked()
                {
                    self.dialog = Some(self.vault_dialog());
                    ui.close();
                }
                if ui
                    .button(format!("\u{E1BC} Mocks ({})…", self.store.mocks.iter().map(|s| s.routes.len()).sum::<usize>()))
                    .on_hover_text("Respuestas falsas de una API, en tu equipo o compartidas por internet")
                    .clicked()
                {
                    self.open_mocks();
                    ui.close();
                }
                if ui
                    .button(format!(
                        "\u{E390} Paquetes de scripts ({})…",
                        self.store.packages.len()
                    ))
                    .clicked()
                {
                    let list = self.store.packages.clone();
                    let sel = if list.is_empty() { None } else { Some(0) };
                    self.dialog = Some(Dialog::Packages(PkgState { list, sel }));
                    ui.close();
                }
                ui.separator();
                ui.add_enabled_ui(!collections.is_empty(), |ui| {
                    ui.menu_button("\u{E3D0} Collection Runner", |ui| {
                        for (id, name) in &collections {
                            if ui.button(name).clicked() {
                                run = Some(*id);
                                ui.close();
                            }
                        }
                    });
                });
                if ui
                    .add_enabled(
                        has_draft,
                        egui::Button::new("\u{E2DE} Prueba de rendimiento…"),
                    )
                    .on_disabled_hover_text("Abre un request primero")
                    .clicked()
                {
                    perf = true;
                    ui.close();
                }
                if ui
                    .add_enabled(has_draft, egui::Button::new("\u{E1BC} Generar código…"))
                    .on_disabled_hover_text("Abre un request primero")
                    .clicked()
                {
                    code = true;
                    ui.close();
                }
            });
            ui.menu_button("Ayuda", |ui| {
                if ui.button("\u{E0E6} Acerca de olloView y atajos").clicked() {
                    self.dialog = Some(Dialog::About);
                    ui.close();
                }
            });
        });
        if import_postman {
            self.import_postman_file();
        }
        if let Some(id) = export {
            self.export_collection(id);
        }
        if let Some(id) = run {
            self.open_runner(id, None);
        }
        if save {
            self.save();
        }
        if save_all {
            self.save_all();
        }
        if export_all {
            self.export_all();
        }
        if import_all {
            self.import_all();
        }
        if close_all {
            self.close_many(None, false);
        }
        if close_tab {
            self.close_tab(self.active, false);
        }
        if theme {
            self.toggle_theme(ctx);
        }
        if perf {
            self.open_perf_window();
        }
        if code {
            self.open_code_dialog();
        }
    }

    fn open_perf_window(&mut self) {
        let (Some(origin), Some(draft)) = (self.opened, self.draft.as_ref()) else {
            return;
        };
        if self.perf.as_ref().is_some_and(|p| p.handle.is_some()) {
            self.status = "Ya hay una prueba de rendimiento en curso.".into();
            return;
        }
        let request = draft.cleaned();
        let col = self.source_of(origin).map(|(c, _)| c);
        let auth =
            prepare::effective_auth(&request, col.and_then(|c| self.store.collection(c))).clone();
        let vars = Vars::for_store(&self.store, col);
        let environment = self
            .store
            .active_environment()
            .map(|e| e.name.clone())
            .unwrap_or_default();
        self.perf = Some(PerfState {
            request,
            auth,
            vars,
            col,
            environment,
            config: self.perf_config.clone(),
            handle: None,
            running_config: self.perf_config.clone(),
            started: None,
            started_at: String::new(),
            samples: vec![],
            skipped: vec![],
            live: vec![],
            errors: 0,
            report: None,
        });
    }

    fn poll_perf(&mut self) {
        let Some(p) = self.perf.as_mut() else { return };
        let Some(handle) = &p.handle else { return };
        let mut finished = None;
        while let Ok(msg) = handle.rx.try_recv() {
            match msg {
                perf::PerfMsg::Sample(s) => {
                    let sec = (s.start_ms / 1000.0) as usize;
                    if p.live.len() <= sec {
                        p.live.resize(sec + 1, (0, 0, 0.0));
                    }
                    let bad = s.error.is_some()
                        || !s.status.is_some_and(|st| p.running_config.status_ok(st));
                    p.live[sec].0 += 1;
                    p.live[sec].1 += bad as u64;
                    p.live[sec].2 += s.latency_ms;
                    p.errors += bad as u64;
                    p.samples.push(s);
                }
                perf::PerfMsg::Skipped { at_ms, count } => p.skipped.push((at_ms, count)),
                perf::PerfMsg::Finished {
                    cancelled,
                    elapsed_s,
                } => finished = Some((cancelled, elapsed_s)),
            }
        }
        if let Some((cancelled, elapsed_s)) = finished {
            p.handle = None;
            let report = perf::build_report(&perf::ReportInput {
                config: &p.running_config,
                samples: &p.samples,
                skipped: &p.skipped,
                elapsed_s,
                cancelled,
                request_name: &p.request.name,
                method: &p.request.method,
                url: &p.request.url,
                environment: &p.environment,
                started_at: &p.started_at,
            });
            self.status = format!(
                "Prueba de rendimiento {}: {:.1} TPS exitosas, p95 {:.0} ms, {:.2}% de errores",
                if report.passed {
                    "aprobada"
                } else if cancelled {
                    "detenida"
                } else {
                    "no aprobada"
                },
                report.steady_ok_tps,
                report.steady_latency.p95,
                report.error_pct
            );
            p.report = Some(report);
        }
    }

    fn perf_window(&mut self, ctx: &egui::Context) {
        let Some(p) = self.perf.as_mut() else { return };
        let mut open = true;
        let mut start = false;
        let mut export = false;
        let dark = ctx.global_style().visuals.dark_mode;
        let screen = ctx.content_rect();
        egui::Window::new(format!("\u{E2DE} Rendimiento · {}", p.request.name))
            .id(egui::Id::unique("perf-window"))
            .open(&mut open)
            .default_size([(screen.width() - 80.0).min(760.0), (screen.height() - 120.0).min(640.0)])
            .max_height(screen.height() - 60.0)
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                let running = p.handle.is_some();
                ui.horizontal(|ui| {
                    method_label(ui, &p.request.method);
                    ui.add(egui::Label::new(RichText::new(&p.request.url).monospace()).truncate());
                });
                if !p.environment.is_empty() {
                    ui.weak(format!("Entorno: {}", p.environment));
                }
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add_enabled_ui(!running, |ui| perf_config_ui(ui, &mut p.config));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if running {
                            let btn = egui::Button::new(RichText::new("\u{E46C} Detener").color(Color32::WHITE)).fill(status_color(dark, 500));
                            if ui.add(pressable(btn)).clicked() {
                                if let Some(h) = &p.handle {
                                    h.cancel();
                                }
                            }
                        } else {
                            let label = if p.report.is_some() { "\u{E2DE} Ejecutar de nuevo" } else { "\u{E2DE} Iniciar prueba" };
                            let btn = primary_button(label);
                            if ui.add_enabled(!p.request.url.trim().is_empty(), btn).clicked() {
                                start = true;
                            }
                            if p.report.is_some() && ui.button("\u{E702} Exportar informe PDF").clicked() {
                                export = true;
                            }
                        }
                    });
                    ui.colored_label(
                        Color32::from_rgb(230, 170, 60),
                        "\u{E4E0} Prueba solo servicios propios o con autorización: una carga alta puede degradar o tumbar el servicio.",
                    );

                    if running || !p.samples.is_empty() {
                        ui.separator();
                        perf_live_ui(ui, p, dark);
                    }
                    if let Some(r) = &p.report {
                        ui.separator();
                        perf_report_ui(ui, r, dark);
                    }
                });
            });

        if start {
            let cfg = p.config.sanitized();
            p.config = cfg.clone();
            p.running_config = cfg.clone();
            p.samples.clear();
            p.skipped.clear();
            p.live.clear();
            p.errors = 0;
            p.report = None;
            p.started = Some(Instant::now());
            p.started_at = chrono::Local::now().format("%d/%m/%Y %H:%M:%S").to_string();
            let repaint = ctx.clone();
            let secrets = vault::Resolver::new(&self.store, p.col, true);
            p.handle = Some(perf::start(
                cfg.clone(),
                p.request.clone(),
                p.auth.clone(),
                p.vars.clone(),
                secrets,
                move || repaint.request_repaint(),
            ));
            self.perf_config = cfg;
            self.status = "Prueba de rendimiento en curso…".into();
        }
        if export {
            if let Some(r) = &p.report {
                let name: String = r
                    .request_name
                    .split(|c: char| !(c.is_alphanumeric() || c == '-'))
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("_")
                    .chars()
                    .take(40)
                    .collect();
                let file = format!(
                    "informe-rendimiento-{name}-{}.pdf",
                    chrono::Local::now().format("%Y%m%d-%H%M")
                );
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Guardar informe PDF")
                    .set_file_name(file)
                    .add_filter("PDF", &["pdf"])
                    .save_file()
                {
                    match pdf::performance_report(r)
                        .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
                    {
                        Ok(()) => {
                            self.status = format!("Informe guardado en {}", path.display());
                            #[cfg(windows)]
                            let _ = std::process::Command::new("explorer").arg(&path).spawn();
                        }
                        Err(e) => self.status = format!("No se pudo generar el informe: {e}"),
                    }
                }
            }
        }
        if !open {
            if let Some(h) = p.handle.as_ref() {
                h.cancel();
            }
            self.perf = None;
        }
    }

    fn poll_runner(&mut self) {
        let Some(run) = self.runner.as_mut() else {
            return;
        };
        let Some(handle) = &run.handle else { return };
        let mut sets = vec![];
        let mut finished = None;
        while let Ok(msg) = handle.rx.try_recv() {
            match msg {
                runner::RunMsg::Running {
                    iteration,
                    index,
                    name,
                } => {
                    run.current = Some(format!(
                        "Iteración {iteration} · {}/{} · {name}",
                        index + 1,
                        run.total
                    ));
                }
                runner::RunMsg::Done(r) => run.results.push(r),
                runner::RunMsg::Var(change) => sets.push(change),
                runner::RunMsg::Finished { cancelled } => finished = Some(cancelled),
            }
        }
        let col = run.col;
        run.vars_set += sets.len();
        if let Some(cancelled) = finished {
            run.handle = None;
            run.current = None;
            run.finished = Some(cancelled);
        }
        for change in &sets {
            script::apply_change(&mut self.store, Some(col), change);
        }
        if !sets.is_empty() {
            self.persist();
        }
    }

    fn runner_window(&mut self, ctx: &egui::Context) {
        let Some(run) = self.runner.as_mut() else {
            return;
        };
        let mut open = true;
        let mut start = false;
        let dark = ctx.global_style().visuals.dark_mode;
        egui::Window::new(format!("\u{E3D0} Runner · {}", run.title))
            .id(egui::Id::unique("runner-window"))
            .open(&mut open)
            .default_size([640.0, 480.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                let running = run.handle.is_some();
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!running, |ui| {
                        ui.label("Iteraciones:");
                        ui.add(egui::DragValue::new(&mut run.iterations).range(1..=100));
                        ui.label("Espera entre requests (ms):");
                        ui.add(
                            egui::DragValue::new(&mut run.delay_ms)
                                .range(0..=60_000)
                                .speed(10),
                        );
                    });
                });
                ui.horizontal(|ui| {
                    if running {
                        ui.spinner();
                        ui.label(run.current.clone().unwrap_or_default());
                        if ui.button("\u{E46C} Detener").clicked() {
                            if let Some(h) = &run.handle {
                                h.cancel();
                            }
                        }
                    } else {
                        let label = if run.results.is_empty() {
                            "\u{E3D0} Ejecutar"
                        } else {
                            "\u{E3D0} Ejecutar de nuevo"
                        };
                        let btn = primary_button(label);
                        if ui.add_enabled(run.total > 0, btn).clicked() {
                            start = true;
                        }
                        ui.weak(format!(
                            "{} request(s) en orden; las variables guardadas pasan al siguiente.",
                            run.total
                        ));
                    }
                });
                if run.total == 0 {
                    ui.weak("No hay requests que ejecutar.");
                }

                if !run.results.is_empty() {
                    let ok = run.results.iter().filter(|r| r.passed()).count();
                    let tests: usize = run.results.iter().map(|r| r.tests.len()).sum();
                    let tests_ok: usize = run
                        .results
                        .iter()
                        .map(|r| r.tests.iter().filter(|t| t.passed).count())
                        .sum();
                    let total_ms: u64 = run.results.iter().map(|r| r.elapsed_ms).sum();
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("\u{E184} {ok} correctos"))
                                .strong()
                                .color(status_color(dark, 200)),
                        );
                        let failed = run.results.len() - ok;
                        if failed > 0 {
                            ui.label(
                                RichText::new(format!("\u{E4F8} {failed} con fallos"))
                                    .strong()
                                    .color(status_color(dark, 500)),
                            );
                        }
                        ui.weak(format!(
                            "· tests {tests_ok}/{tests} · {total_ms} ms en total"
                        ));
                        if run.vars_set > 0 {
                            ui.weak(format!("· {} variable(s) guardadas", run.vars_set));
                        }
                        match run.finished {
                            Some(true) => {
                                ui.weak("· detenido");
                            }
                            Some(false) => {
                                ui.weak("· terminado");
                            }
                            None => {}
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(running)
                        .show(ui, |ui| {
                            for (n, r) in run.results.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let (icon, color) = if r.passed() {
                                        ("\u{E184}", status_color(dark, 200))
                                    } else {
                                        ("\u{E4F8}", status_color(dark, 500))
                                    };
                                    ui.label(RichText::new(icon).strong().color(color));
                                    ui.weak(format!("{}.", n + 1));
                                    method_label(ui, &r.method);
                                    ui.label(RichText::new(&r.name).strong())
                                        .on_hover_text(&r.url);
                                    match (r.status, &r.error) {
                                        (Some(s), _) => {
                                            ui.label(
                                                RichText::new(s.to_string())
                                                    .strong()
                                                    .color(status_color(dark, s)),
                                            );
                                            ui.weak(format!("{} ms", r.elapsed_ms));
                                        }
                                        (None, Some(e)) => {
                                            ui.colored_label(ERROR_RED, e);
                                        }
                                        _ => {}
                                    }
                                    if run.iterations > 1 {
                                        ui.weak(format!("(iteración {})", r.iteration));
                                    }
                                });
                                for t in &r.tests {
                                    ui.horizontal(|ui| {
                                        ui.add_space(28.0);
                                        let color = if t.passed {
                                            status_color(dark, 200)
                                        } else {
                                            status_color(dark, 500)
                                        };
                                        ui.label(
                                            RichText::new(if t.passed {
                                                "\u{E184}"
                                            } else {
                                                "\u{E4F8}"
                                            })
                                            .color(color),
                                        );
                                        ui.label(RichText::new(&t.name).small());
                                        if !t.passed {
                                            ui.weak(
                                                RichText::new(format!("— {}", t.detail)).small(),
                                            );
                                        }
                                    });
                                }
                                if !r.console.is_empty() {
                                    ui.horizontal(|ui| {
                                        ui.add_space(28.0);
                                        egui::CollapsingHeader::new(
                                            RichText::new(format!(
                                                "\u{EAE8} Consola ({})",
                                                r.console.len()
                                            ))
                                            .small(),
                                        )
                                        .id_salt((
                                            "runner-console",
                                            r.iteration,
                                            &r.name,
                                            r.elapsed_ms,
                                        ))
                                        .show(ui, |ui| console_view(ui, &r.console));
                                    });
                                }
                            }
                        });
                }
            });

        if start {
            run.results.clear();
            run.vars_set = 0;
            run.finished = None;
            let repaint = ctx.clone();
            run.handle = Some(runner::start(
                self.store.clone(),
                run.col,
                run.folder.clone(),
                run.iterations,
                run.delay_ms,
                move || repaint.request_repaint(),
            ));
        }
        if !open {
            if let Some(h) = run.handle.as_ref() {
                h.cancel();
            }
            self.runner = None;
        }
    }
}

// ---------- Vistas de la prueba de rendimiento ----------

fn perf_config_ui(ui: &mut egui::Ui, c: &mut perf::PerfConfig) {
    ui.label(RichText::new("Carga").strong());
    egui::Grid::new("perf-cfg").num_columns(4).spacing([14.0, 6.0]).show(ui, |ui| {
        ui.label("Duración (s)").on_hover_text("Tiempo total de la prueba, incluida la rampa.");
        ui.add(egui::DragValue::new(&mut c.duration_s).range(1..=perf::MAX_DURATION_S).speed(1));
        ui.label("TPS objetivo").on_hover_text("Transacciones (requests) por segundo que se quieren sostener.");
        ui.add(egui::DragValue::new(&mut c.target_tps).range(0.1..=perf::MAX_TPS).speed(0.5).max_decimals(1));
        ui.end_row();
        ui.label("Rampa de subida (s)").on_hover_text("Segundos para pasar de 0 a las TPS objetivo. Calienta el servicio y deja ver en qué punto se degrada.");
        ui.add(egui::DragValue::new(&mut c.ramp_up_s).range(0..=c.duration_s).speed(1));
        ui.label("Concurrencia máx.").on_hover_text("Conexiones simultáneas como máximo (usuarios virtuales). Si se llenan, los requests que tocaban no se envían y cuentan como error.");
        ui.add(egui::DragValue::new(&mut c.max_concurrency).range(1..=perf::MAX_CONCURRENCY).speed(1));
        ui.end_row();
        ui.label("Timeout por request (s)");
        ui.add(egui::DragValue::new(&mut c.timeout_s).range(1..=300).speed(1));
        ui.end_row();
    });
    ui.add_space(4.0);
    ui.label(RichText::new("Criterios de aceptación").strong())
        .on_hover_text("Con qué valores la prueba se considera aprobada. 0 = no se evalúa.");
    egui::Grid::new("perf-sla")
        .num_columns(4)
        .spacing([14.0, 6.0])
        .show(ui, |ui| {
            ui.label("p95 máximo (ms)")
                .on_hover_text("El 95% de los requests debe responder en este tiempo o menos.");
            ui.add(
                egui::DragValue::new(&mut c.max_p95_ms)
                    .range(0.0..=600_000.0)
                    .speed(10),
            );
            ui.label("p99 máximo (ms)");
            ui.add(
                egui::DragValue::new(&mut c.max_p99_ms)
                    .range(0.0..=600_000.0)
                    .speed(10),
            );
            ui.end_row();
            ui.label("Errores máx. (%)");
            ui.add(
                egui::DragValue::new(&mut c.max_error_pct)
                    .range(0.0..=100.0)
                    .speed(0.1)
                    .max_decimals(2),
            );
            ui.label("TPS mínimas (% objetivo)").on_hover_text(
                "Porcentaje de las TPS objetivo que se deben lograr con éxito en la fase estable.",
            );
            ui.add(
                egui::DragValue::new(&mut c.min_tps_pct)
                    .range(0.0..=100.0)
                    .speed(1),
            );
            ui.end_row();
            ui.label("Códigos de éxito")
                .on_hover_text("Separados por comas, p. ej. 200,201. Vacío = cualquier 2xx o 3xx.");
            ui.add(
                TextEdit::singleline(&mut c.ok_statuses)
                    .hint_text("2xx y 3xx")
                    .desired_width(160.0),
            );
            ui.end_row();
        });
    let s = c.sanitized();
    ui.weak(format!(
        "≈ {:.0} requests en total · fase estable de {} s a {} TPS",
        s.expected_until(s.duration_s as f64),
        s.duration_s - s.ramp_up_s,
        s.target_tps
    ));
}

/// Gráfica sencilla: series de valores por segundo.
fn perf_chart(ui: &mut egui::Ui, title: &str, x_len: usize, series: &[(Color32, Vec<f32>, bool)]) {
    ui.label(RichText::new(title).small().strong());
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().min(680.0), 90.0),
        egui::Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let vis = ui.visuals();
    painter.rect_filled(rect, 4.0, vis.extreme_bg_color);
    let max = series
        .iter()
        .flat_map(|s| s.1.iter().copied())
        .fold(0.0f32, f32::max)
        .max(1.0)
        * 1.15;
    let grid = vis.weak_text_color().gamma_multiply(0.3);
    for i in 1..4 {
        let y = rect.bottom() - rect.height() * i as f32 / 4.0;
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            (0.5, grid),
        );
    }
    painter.text(
        rect.left_top() + egui::vec2(4.0, 2.0),
        Align2::LEFT_TOP,
        format!("{max:.0}"),
        egui::FontId::proportional(10.0),
        vis.weak_text_color(),
    );
    let n = x_len.max(2) as f32;
    for (color, values, dashed) in series {
        let pts: Vec<egui::Pos2> = values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                egui::pos2(
                    rect.left() + rect.width() * (i as f32 + 0.5) / n,
                    rect.bottom() - rect.height() * (v / max),
                )
            })
            .collect();
        if *dashed {
            painter.add(egui::Shape::dashed_line(&pts, (1.0, *color), 4.0, 3.0));
        } else {
            painter.add(egui::Shape::line(pts, (1.6, *color)));
        }
    }
}

fn perf_live_ui(ui: &mut egui::Ui, p: &PerfState, dark: bool) {
    let cfg = &p.running_config;
    let elapsed = p.started.map_or(0.0, |s| s.elapsed().as_secs_f64());
    let running = p.handle.is_some();
    let shown = if running {
        elapsed.min(cfg.duration_s as f64)
    } else {
        p.report.as_ref().map_or(elapsed, |r| r.elapsed_s)
    };
    let skipped: u64 = p.skipped.iter().map(|s| s.1).sum();
    ui.horizontal(|ui| {
        if running {
            ui.spinner();
        }
        ui.add(
            egui::ProgressBar::new((shown / cfg.duration_s as f64) as f32)
                .desired_width(260.0)
                .text(format!("{:.0} / {} s", shown, cfg.duration_s)),
        );
        let now = shown as usize;
        let last = now
            .checked_sub(1)
            .and_then(|i| p.live.get(i))
            .map_or(0, |s| s.0);
        ui.label(format!("{last} TPS ahora"));
        ui.weak(format!("· objetivo {:.1}", cfg.rate_at(shown)));
    });
    ui.horizontal(|ui| {
        ui.label(format!("{} enviados", p.samples.len()));
        let ok = p.samples.len() as u64 - p.errors;
        ui.label(RichText::new(format!("\u{E184} {ok}")).color(status_color(dark, 200)));
        if p.errors > 0 {
            ui.label(RichText::new(format!("\u{E4F8} {} errores", p.errors)).color(status_color(dark, 500)));
        }
        if skipped > 0 {
            ui.label(RichText::new(format!("⏸ {skipped} no enviados (conexiones ocupadas)")).color(status_color(dark, 400)))
                .on_hover_text("El servicio responde más despacio de lo que llega la carga. Sube la concurrencia máxima o baja las TPS.");
        }
        // Latencia de los últimos requests
        let recent: Vec<f64> = p.samples.iter().rev().take(500).filter(|s| s.status.is_some()).map(|s| s.latency_ms).collect();
        if !recent.is_empty() {
            let pc = perf::Percentiles::of(&recent);
            ui.weak(format!("· p50 {:.0} ms · p95 {:.0} ms (últimos {})", pc.p50, pc.p95, recent.len()));
        }
    });
    let secs = (cfg.duration_s as usize).max(p.live.len());
    let complete = if running {
        (shown as usize).min(p.live.len())
    } else {
        p.live.len()
    };
    let live = &p.live[..complete];
    let target: Vec<f32> = (0..secs)
        .map(|s| cfg.rate_at(s as f64 + 0.5) as f32)
        .collect();
    let blue = Color32::from_rgb(90, 150, 240);
    perf_chart(
        ui,
        "Transacciones por segundo (enviadas, errores y objetivo)",
        secs,
        &[
            (ui.visuals().weak_text_color(), target, true),
            (blue, live.iter().map(|s| s.0 as f32).collect(), false),
            (
                status_color(dark, 500),
                live.iter().map(|s| s.1 as f32).collect(),
                false,
            ),
        ],
    );
    perf_chart(
        ui,
        "Latencia media por segundo (ms)",
        secs,
        &[(
            accent_ink(dark),
            live.iter()
                .map(|s| {
                    if s.0 == 0 {
                        0.0
                    } else {
                        (s.2 / s.0 as f64) as f32
                    }
                })
                .collect(),
            false,
        )],
    );
}

fn perf_report_ui(ui: &mut egui::Ui, r: &perf::PerfReport, dark: bool) {
    let (text, color) = if r.cancelled {
        (
            "\u{E46C} PRUEBA DETENIDA (resultados parciales)",
            status_color(dark, 400),
        )
    } else if r.passed {
        ("\u{E184} APROBADA", status_color(dark, 200))
    } else {
        ("\u{E4F8} NO APROBADA", status_color(dark, 500))
    };
    ui.label(RichText::new(text).heading().strong().color(color));
    egui::Grid::new("perf-criteria")
        .striped(true)
        .num_columns(4)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            ui.strong("Criterio");
            ui.strong("Objetivo");
            ui.strong("Resultado");
            ui.strong("");
            ui.end_row();
            for c in &r.criteria {
                ui.label(&c.name);
                ui.label(&c.expected);
                ui.label(&c.actual);
                if c.passed {
                    ui.colored_label(status_color(dark, 200), "\u{E184} Cumple");
                } else {
                    ui.colored_label(status_color(dark, 500), "\u{E4F8} No cumple");
                }
                ui.end_row();
            }
        });
    ui.add_space(6.0);
    let l = &r.steady_latency;
    egui::Grid::new("perf-summary")
        .num_columns(4)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            ui.weak("TPS exitosas (estable)");
            ui.strong(format!("{:.2}", r.steady_ok_tps));
            ui.weak("Requests");
            ui.strong(format!("{} ({} ok)", r.sent, r.ok));
            ui.end_row();
            ui.weak("Latencia p50 / p95 / p99");
            ui.strong(format!("{:.0} / {:.0} / {:.0} ms", l.p50, l.p95, l.p99));
            ui.weak("Errores");
            ui.strong(format!("{:.2}%", r.error_pct));
            ui.end_row();
            ui.weak("Latencia mín / media / máx");
            ui.strong(format!("{:.0} / {:.0} / {:.0} ms", l.min, l.avg, l.max));
            ui.weak("TPS máx. en 1 s");
            ui.strong(format!("{:.0}", r.max_tps_1s));
            ui.end_row();
        });
    ui.add_space(6.0);
    ui.label(RichText::new("Análisis").strong());
    for f in &r.findings {
        ui.horizontal_wrapped(|ui| {
            ui.label("•");
            ui.label(f);
        });
    }
    ui.label(RichText::new("Recomendaciones").strong());
    for f in &r.recommendations {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(accent_ink(ui.visuals().dark_mode), "•");
            ui.label(f);
        });
    }
    ui.weak("El informe PDF incluye además gráficas por segundo, histograma, evolución por tramos, códigos y errores.");
}
/// Salida de console.log / warn / error de los scripts.
fn console_view(ui: &mut egui::Ui, lines: &[ConsoleLine]) {
    let dark = ui.visuals().dark_mode;
    egui::ScrollArea::vertical()
        .id_salt("script-console")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut last_source = "";
            for l in lines {
                if l.source != last_source && !l.source.is_empty() {
                    ui.add_space(4.0);
                    ui.weak(RichText::new(&l.source).small());
                    last_source = &l.source;
                }
                let (icon, color) = match l.level.as_str() {
                    "error" => ("\u{E4F8}", status_color(dark, 500)),
                    "warn" => ("\u{E4E0}", status_color(dark, 400)),
                    "info" => ("\u{E1BC}", status_color(dark, 300)),
                    _ => ("\u{E13A}", ui.visuals().weak_text_color()),
                };
                ui.horizontal_top(|ui| {
                    ui.label(RichText::new(icon).color(color));
                    let text = RichText::new(&l.text).monospace();
                    let text = if l.level == "error" {
                        text.color(color)
                    } else {
                        text
                    };
                    ui.add(egui::Label::new(text).selectable(true).wrap());
                });
            }
        });
}
/// Editor de scripts pre-request / post-response con el panel de snippets.
fn scripts_editor(
    ui: &mut egui::Ui,
    id: &str,
    pre: &mut String,
    post: &mut String,
    kind: &mut ScriptKind,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        let mark = |s: &str| {
            if s.trim().is_empty() {
                ""
            } else {
                "  \u{25CF}"
            }
        };
        ui.selectable_value(kind, ScriptKind::Pre, format!("Pre-request{}", mark(pre)));
        ui.selectable_value(
            kind,
            ScriptKind::Post,
            format!("Post-response{}", mark(post)),
        );
        ui.separator();
        ui.weak(match kind {
            ScriptKind::Pre => "Corre antes de enviar: variables, headers, firmas o tokens.",
            ScriptKind::Post => {
                "Corre al recibir la respuesta: pm.test(), validaciones y guardar datos."
            }
        });
    });
    ui.add_space(4.0);
    let current = *kind;
    let code = match current {
        ScriptKind::Pre => pre,
        ScriptKind::Post => post,
    };
    let cursor_id = ui.scope_id().with((id, "cursor", current));
    let snip_w = 250.0_f32.min(ui.available_width() * 0.38);
    let mut insert: Option<&str> = None;
    // Solo el alto que queda: si el panel es bajo, el código y los snippets se desplazan con scroll.
    let height = ui.available_height().max(60.0);
    let area = egui::vec2(ui.available_width(), height);
    ui.allocate_ui(area, |ui| ui.horizontal_top(|ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
        let editor_w = (ui.available_width() - snip_w - 16.0).max(200.0);
        ui.allocate_ui_with_layout(egui::vec2(editor_w, height), Layout::top_down(Align::LEFT), |ui| {
            egui::ScrollArea::vertical().id_salt((id, "code", current)).auto_shrink([false, false]).show(ui, |ui| {
                let dark = ui.visuals().dark_mode;
                let base = ui.visuals().text_color();
                let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, wrap: f32| {
                    let mut job = js_highlight(text.as_str(), TextStyle::Monospace.resolve(ui.style()), dark, base);
                    job.wrap.max_width = wrap;
                    ui.ctx().fonts_mut(|f| f.layout_job(job))
                };
                let hint = match current {
                    ScriptKind::Pre => "// Ejemplo:\n// pm.environment.set(\"timestamp\", Date.now());\n// pm.request.headers.upsert({ key: \"X-Id\", value: pm.variables.replaceIn(\"{{$guid}}\") });",
                    ScriptKind::Post => "// Ejemplo:\n// pm.test(\"El código es 200\", () => pm.response.to.have.status(200));\n// pm.environment.set(\"token\", pm.response.json().token);",
                };
                let out = TextEdit::multiline(code)
                    .id_salt((id, "editor", current))
                    .code_editor()
                    .lock_focus(true)
                    .desired_width(f32::INFINITY)
                    .desired_rows(((height / 16.0) as usize).max(8))
                    .hint_text(hint)
                    .layouter(&mut layouter)
                    .show(ui);
                changed |= out.response.changed();
                if let Some(r) = out.cursor_range {
                    ui.data_mut(|d| d.insert_temp(cursor_id, r.primary.index.0));
                }
            });
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.set_width(snip_w);
            ui.strong("Snippets");
            ui.weak(RichText::new("Clic para insertarlo donde está el cursor").small());
            ui.add_space(2.0);
            let list_h = ui.available_height().min(height - 40.0).max(20.0);
            egui::ScrollArea::vertical().id_salt((id, "snippets", current)).max_height(list_h).show(ui, |ui| {
                for s in script::SNIPPETS.iter().filter(|s| current == ScriptKind::Post || !s.needs_response) {
                    let r = ui.add(egui::Button::new(RichText::new(format!("\u{E1BC}  {}", s.title)).small()).frame(false));
                    if r.on_hover_text(RichText::new(s.code).monospace()).clicked() {
                        insert = Some(s.code);
                    }
                }
            });
        });
    }));
    if let Some(snippet) = insert {
        let chars = code.chars().count();
        let idx = ui
            .data(|d| d.get_temp::<usize>(cursor_id))
            .unwrap_or(chars)
            .min(chars);
        let byte = code.char_indices().nth(idx).map_or(code.len(), |(b, _)| b);
        let mut text = String::new();
        if byte > 0 && !code[..byte].ends_with('\n') {
            text.push('\n');
        }
        text.push_str(snippet);
        text.push('\n');
        code.insert_str(byte, &text);
        ui.data_mut(|d| d.insert_temp(cursor_id, idx + text.chars().count()));
        changed = true;
    }
    changed
}

/// Colorea JavaScript: palabras clave, textos, números, comentarios y `pm` / `console`.
/// Editor del body en modo Raw: colores como en la respuesta (JSON, XML, HTML, JavaScript)
/// y números de línea a la izquierda. Las líneas no se parten, así el número siempre cuadra.
fn body_code_editor(ui: &mut egui::Ui, body: &mut String, raw: RawType) -> bool {
    let dark = ui.visuals().dark_mode;
    let pal = format::palette(dark);
    let font = TextStyle::Monospace.resolve(ui.style());
    let fmt = match raw {
        RawType::Json => Some(format::BodyFormat::Json),
        RawType::Xml => Some(format::BodyFormat::Xml),
        RawType::Html => Some(format::BodyFormat::Html),
        RawType::JavaScript => None,
        // Texto: si parece JSON o XML se colorea igual.
        RawType::Text => Some(format::detect(None, body)),
    };
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
        let mut job = match fmt {
            Some(f) => format::highlight(f, text.as_str(), font.clone(), pal),
            None => js_highlight(text.as_str(), font.clone(), dark, pal.text),
        };
        job.wrap.max_width = f32::INFINITY;
        ui.ctx().fonts_mut(|f| f.layout_job(job))
    };
    let lines = body.split('\n').count().max(1);
    let gutter: String = (1..=lines).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
    let mut changed = false;
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink([false, false]).min_scrolled_height(0.0).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    // Mismo margen superior que el TextEdit para que los números cuadren con las líneas.
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(RichText::new(gutter).font(font.clone()).color(pal.gutter))
                                .selectable(false)
                                .halign(Align::Max),
                        );
                    });
                    ui.separator();
                    changed |= ui
                        .add(
                            TextEdit::multiline(body)
                                .code_editor()
                                .frame(egui::Frame::NONE)
                                .hint_text("{ \"clave\": \"valor\" }")
                                .desired_rows(18)
                                .lock_focus(true)
                                .desired_width(f32::INFINITY)
                                .layouter(&mut layouter),
                        )
                        .changed();
                });
            });
        });
    changed
}

fn js_highlight(code: &str, font: egui::FontId, dark: bool, base: Color32) -> LayoutJob {
    const KEYWORDS: &[&str] = &[
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "function",
        "if",
        "import",
        "in",
        "instanceof",
        "let",
        "new",
        "null",
        "of",
        "return",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
    ];
    let rgb = Color32::from_rgb;
    let (kw, string, number, comment, api) = if dark {
        (
            YELLOW,
            rgb(152, 205, 130),
            rgb(230, 160, 100),
            rgb(125, 125, 120),
            rgb(120, 180, 255),
        )
    } else {
        (
            rgb(150, 105, 0),
            rgb(0, 125, 60),
            rgb(180, 80, 0),
            rgb(130, 130, 125),
            rgb(0, 90, 190),
        )
    };
    let mut job = LayoutJob::default();
    let fmt = |c: Color32, italic: bool| egui::TextFormat {
        font_id: font.clone(),
        color: c,
        italics: italic,
        ..Default::default()
    };
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let c = bytes[i];
        let (end, color, italic) = if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let e = code[i..].find('\n').map_or(code.len(), |n| i + n);
            (e, comment, true)
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let e = code[i + 2..]
                .find("*/")
                .map_or(code.len(), |n| i + 2 + n + 2);
            (e, comment, true)
        } else if c == b'"' || c == b'\'' || c == b'`' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != c {
                if bytes[j] == b'\\' {
                    j += 1;
                } else if bytes[j] == b'\n' && c != b'`' {
                    break;
                }
                j += 1;
            }
            ((j + 1).min(bytes.len()), string, false)
        } else if c.is_ascii_digit() {
            let mut j = i;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.' || bytes[j] == b'_')
            {
                j += 1;
            }
            (j, number, false)
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            let mut j = i;
            while j < bytes.len()
                && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] == b'$')
            {
                j += 1;
            }
            let word = &code[i..j];
            let color = if KEYWORDS.contains(&word) {
                kw
            } else if matches!(
                word,
                "pm" | "console" | "require" | "CryptoJS" | "JSON" | "postman"
            ) {
                api
            } else {
                base
            };
            (j, color, false)
        } else {
            // Un carácter cualquiera (respetando UTF-8).
            let len = code[i..].chars().next().map_or(1, char::len_utf8);
            (i + len, base, false)
        };
        let end = end.max(start + 1).min(code.len());
        // Asegura cortes en límites de carácter.
        let end = (end..=code.len())
            .find(|e| code.is_char_boundary(*e))
            .unwrap_or(code.len());
        job.append(&code[start..end], 0.0, fmt(color, italic));
        i = end;
    }
    job
}
/// Nombre de paquete válido: minúsculas, números y guiones (sin el prefijo @olloview/).
fn package_name(name: &str) -> String {
    let name = name.trim();
    let name = name.rsplit('/').next().unwrap_or(name);
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Nombre de variable JavaScript a partir del nombre del paquete (mi-paquete → miPaquete).
fn js_ident(name: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in package_name(name).chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            if upper && !out.is_empty() {
                out.extend(c.to_uppercase());
            } else {
                out.push(c);
            }
            upper = false;
        } else {
            upper = true;
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert_str(0, "pkg");
    }
    out
}
/// Ancho de un diálogo: el deseado, sin pasarse de la ventana (para que no se salga de la pantalla).
fn dialog_w(ui: &egui::Ui, want: f32) -> f32 {
    want.min(ui.ctx().content_rect().width() - 80.0).max(260.0)
}

/// Alto del cuerpo de un diálogo, dejando sitio al título y a los botones.
fn dialog_h(ui: &egui::Ui, want: f32) -> f32 {
    want.min(ui.ctx().content_rect().height() - 220.0)
        .max(140.0)
}
fn new_collection_dialog() -> Dialog {
    Dialog::Name {
        title: "Nueva colección".into(),
        value: "Nueva colección".into(),
        action: NameAction::NewCollection,
    }
}
/// Logo de olloView («doble o»): aro + «o» amarilla con pupila. Ver logo_raster.rs.
fn paint_logo(ui: &mut egui::Ui, size: f32) -> egui::Response {
    use crate::logo_raster::{DISC, PUPIL, RING};
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let s = size / 64.0;
    let at = |x: f32, y: f32| rect.min + egui::vec2(x * s, y * s);
    let ring = if ui.visuals().dark_mode {
        Color32::from_rgb(242, 242, 240)
    } else {
        INK
    };
    let p = ui.painter();
    p.circle_stroke(
        at(RING.0, RING.1),
        RING.2 * s,
        egui::Stroke::new(RING.3 * s, ring),
    );
    p.circle_filled(at(DISC.0, DISC.1), DISC.2 * s, YELLOW);
    p.circle_filled(at(DISC.0, DISC.1), PUPIL * s, INK);
    resp
}
/// Marcas (sin acción) de las credenciales de la bóveda que lleva el request:
/// «Credencial cargada · nombre». En rojo si no se va a poder enviar.
fn credential_badges(ui: &mut egui::Ui, loaded: &[vault::Loaded]) {
    if loaded.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for l in loaded {
            credential_badge(ui, l);
        }
    });
}

/// Etiqueta con borde (sin acción) de una credencial de la bóveda.
fn credential_badge(ui: &mut egui::Ui, l: &vault::Loaded) {
    let dark = ui.visuals().dark_mode;
    {
        let (color, text, tip) = match &l.problem {
            None => (
                accent_ink(dark),
                format!("\u{E2FA} Credencial cargada · {}", l.name),
                match &l.header {
                    Some(h) => format!(
                        "Se envía descifrada en el header «{h}». En olloView sigue cifrada."
                    ),
                    None => {
                        "Se envía descifrada en el request. En olloView sigue cifrada.".to_string()
                    }
                },
            ),
            Some(why) => (
                ERROR_RED,
                format!("\u{E4E0} Credencial sin cargar · {}", l.name),
                format!("No se enviará: {why}. Revísala en Herramientas → Bóveda de secretos."),
            ),
        };
        egui::Frame::new()
            .stroke(egui::Stroke::new(
                1.0,
                if l.problem.is_none() {
                    YELLOW
                } else {
                    ERROR_RED
                },
            ))
            .fill(if l.problem.is_none() && !dark {
                YELLOW_SOFT
            } else {
                Color32::TRANSPARENT
            })
            .corner_radius(10.0)
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.label(RichText::new(text).small().strong().color(color))
            })
            .response
            .on_hover_text(tip);
    }
}

/// Contraseña para exportar, al pie de la ventana de la bóveda.
fn vault_password_form(ui: &mut egui::Ui, st: &mut VaultState) {
    let configured = !st.password.is_empty();
    let dark = ui.visuals().dark_mode;
    let field = |ui: &mut egui::Ui, text: &mut String, hint: &str| {
        ui.add(TextEdit::singleline(text).password(true).hint_text(hint).desired_width(170.0));
    };
    ui.horizontal(|ui| {
        ui.strong("Contraseña para exportar");
        if !configured {
            ui.weak("(opcional)");
        }
        match st.edit {
            PasswordEdit::Keep => {
                ui.colored_label(status_color(dark, 200), "\u{E184} Configurada");
                if ui.small_button("Cambiar").clicked() {
                    st.edit = PasswordEdit::Change;
                }
                if ui.small_button("Quitar").clicked() {
                    st.edit = PasswordEdit::Remove;
                }
            }
            edit => {
                if configured {
                    field(ui, &mut st.current, "Actual");
                }
                if edit == PasswordEdit::Change {
                    field(ui, &mut st.new, "Nueva");
                    field(ui, &mut st.repeat, "Repítela");
                } else {
                    ui.weak("Se quitará al guardar.");
                }
            }
        }
    });
    if configured && st.edit != PasswordEdit::Keep && ui.small_button("Dejar la contraseña como está").clicked() {
        st.edit = PasswordEdit::Keep;
        for s in [&mut st.current, &mut st.new, &mut st.repeat] {
            s.clear();
        }
        st.error.clear();
    }
    form_help(
        ui,
        "Con ella, «Exportar todo olloView» incluye la bóveda cifrada; se pide al exportar y al importar. Si la olvidas no se puede recuperar.",
        ui.visuals().weak_text_color(),
    );
}

/// Pide la contraseña de la bóveda. Solo acepta si `check` la da por buena, o si se elige seguir
/// sin la bóveda.
#[allow(clippy::too_many_arguments)]
fn vault_prompt(
    ui: &mut egui::Ui,
    title: &str,
    ok: &str,
    skip: &str,
    st: &mut VaultPrompt,
    check: impl FnOnce(&str) -> Result<(), String>,
    accepted: &mut bool,
    closed: &mut bool,
) {
    ui.set_width(dialog_w(ui, 460.0));
    ui.heading(title);
    ui.add_space(4.0);
    ui.label(st.message.as_str());
    ui.add_space(8.0);
    let r = ui.add(TextEdit::singleline(&mut st.password).password(true).hint_text("Contraseña de la bóveda").desired_width(f32::INFINITY));
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if r.changed() {
        st.error.clear();
    }
    if enter || ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    if !st.error.is_empty() {
        ui.colored_label(status_color(ui.visuals().dark_mode, 500), &st.error);
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let ready = !st.password.is_empty();
        if ui.add_enabled(ready, primary_button(ok)).clicked() || (enter && ready) {
            match check(&st.password) {
                Ok(()) => *accepted = true,
                Err(e) => st.error = e,
            }
        }
        if ui.button(skip).clicked() {
            st.skip = true;
            *accepted = true;
        }
        if ui.button("Cancelar").clicked() {
            *closed = true;
        }
    });
}

/// Etiqueta de un campo de formulario (encima del campo).
fn form_label(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).strong());
    ui.add_space(2.0);
}

/// Línea de ayuda o de estado debajo de un campo (siempre una línea, para que todo quede alineado).
fn form_help(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add_space(2.0);
    ui.add(egui::Label::new(RichText::new(text).small().color(color)).truncate());
}

fn form_gap(ui: &mut egui::Ui) {
    ui.add_space(12.0);
}

/// Mensaje flotante al guardar (como las confirmaciones de las apps bancarias).
struct Toast {
    ok: bool,
    title: String,
    detail: String,
    at: Instant,
}

const TOAST_SECS: f32 = 4.0;

impl OlloViewApp {
    /// Muestra una confirmación (`ok`) o un error en una tarjeta flotante y en la barra de estado.
    fn notify(&mut self, ok: bool, title: impl Into<String>, detail: impl Into<String>) {
        let (title, detail) = (title.into(), detail.into());
        let icon = if ok { "\u{E184}" } else { "\u{E4E0}" };
        self.status = format!("{icon} {title}. {detail}");
        self.toast = Some(Toast { ok, title, detail, at: Instant::now() });
    }

    fn toast_view(&mut self, ctx: &egui::Context) {
        let Some(t) = &self.toast else { return };
        let age = t.at.elapsed().as_secs_f32();
        if age > TOAST_SECS {
            self.toast = None;
            return;
        }
        // Aparece y se desvanece suavemente.
        let alpha = (age / 0.18).min(1.0) * ((TOAST_SECS - age) / 0.5).min(1.0);
        let dark = ctx.global_style().visuals.dark_mode;
        let (icon, tint) = if t.ok { ("\u{E184}", status_color(dark, 200)) } else { ("\u{E4E0}", ERROR_RED) };
        let mut close = false;
        egui::Area::new(egui::Id::unique("olloview-toast"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 64.0 + (1.0 - alpha) * -12.0))
            .interactable(true)
            .show(ctx, |ui| {
                ui.multiply_opacity(alpha);
                let visuals = ui.visuals().clone();
                egui::Frame::new()
                    .fill(visuals.window_fill)
                    .stroke(egui::Stroke::new(1.0, visuals.window_stroke.color))
                    .corner_radius(14.0)
                    .shadow(visuals.popup_shadow)
                    .inner_margin(egui::Margin { left: 14, right: 10, top: 12, bottom: 12 })
                    .show(ui, |ui| {
                        ui.set_max_width(420.0);
                        ui.horizontal(|ui| {
                            // Barra de color a la izquierda e icono grande.
                            let (bar, _) = ui.allocate_exact_size(egui::vec2(4.0, 40.0), egui::Sense::hover());
                            ui.painter().rect_filled(bar, 2.0, tint);
                            ui.add_space(6.0);
                            ui.label(RichText::new(icon).size(28.0).color(tint));
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.label(RichText::new(&t.title).strong().size(15.0));
                                ui.add(egui::Label::new(RichText::new(&t.detail).weak()).wrap());
                            });
                            ui.add_space(8.0);
                            if ui.small_button("\u{E4F6}").on_hover_text("Cerrar").clicked() {
                                close = true;
                            }
                        });
                    });
            });
        if close {
            self.toast = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }
}
