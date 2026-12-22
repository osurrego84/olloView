// Modelo de datos: colecciones, requests y su persistencia en disco (JSON).

use crate::curl::ParsedCurl;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl KeyValue {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            enabled: true,
        }
    }
    pub fn empty() -> Self {
        Self::new("", "")
    }
    pub fn is_empty(&self) -> bool {
        self.key.trim().is_empty() && self.value.trim().is_empty()
    }
}

/// Autenticación de un request o de una colección.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    /// Usa la auth de la colección (solo en requests).
    #[default]
    Inherit,
    None,
    Bearer {
        token: String,
    },
    Basic {
        username: String,
        password: String,
    },
    ApiKey {
        key: String,
        value: String,
        in_query: bool,
    },
}

impl Auth {
    pub fn label(&self) -> &'static str {
        match self {
            Auth::Inherit => "Heredar de la colección",
            Auth::None => "Sin autenticación",
            Auth::Bearer { .. } => "Bearer Token",
            Auth::Basic { .. } => "Basic Auth",
            Auth::ApiKey { .. } => "API Key",
        }
    }
}

/// Tipo de body, como en Postman.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BodyMode {
    None,
    #[default]
    Raw,
    UrlEncoded,
    FormData,
}

impl BodyMode {
    pub const ALL: [BodyMode; 4] = [
        BodyMode::None,
        BodyMode::Raw,
        BodyMode::UrlEncoded,
        BodyMode::FormData,
    ];
    pub fn label(self) -> &'static str {
        match self {
            BodyMode::None => "none",
            BodyMode::Raw => "raw",
            BodyMode::UrlEncoded => "x-www-form-urlencoded",
            BodyMode::FormData => "form-data",
        }
    }
}

/// Lenguaje del body raw: decide el Content-Type si no se puso a mano.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RawType {
    #[default]
    Text,
    Json,
    Xml,
    Html,
    JavaScript,
}

impl RawType {
    pub const ALL: [RawType; 5] = [
        RawType::Text,
        RawType::Json,
        RawType::Xml,
        RawType::Html,
        RawType::JavaScript,
    ];
    pub fn label(self) -> &'static str {
        match self {
            RawType::Text => "Text",
            RawType::Json => "JSON",
            RawType::Xml => "XML",
            RawType::Html => "HTML",
            RawType::JavaScript => "JavaScript",
        }
    }
    pub fn content_type(self) -> &'static str {
        match self {
            RawType::Text => "text/plain",
            RawType::Json => "application/json",
            RawType::Xml => "application/xml",
            RawType::Html => "text/html",
            RawType::JavaScript => "application/javascript",
        }
    }
    pub fn from_content_type(ct: &str) -> RawType {
        let ct = ct.to_ascii_lowercase();
        if ct.contains("json") {
            RawType::Json
        } else if ct.contains("xml") {
            RawType::Xml
        } else if ct.contains("html") {
            RawType::Html
        } else if ct.contains("javascript") {
            RawType::JavaScript
        } else {
            RawType::Text
        }
    }
}

/// Campo de un body form-data: texto o archivo (ruta en disco).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct FormField {
    pub key: String,
    pub value: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub is_file: bool,
}

impl FormField {
    pub fn is_empty(&self) -> bool {
        self.key.trim().is_empty() && self.value.trim().is_empty()
    }
}

/// Qué parte de la respuesta mira un test o una extracción.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TestTarget {
    #[default]
    Status,
    Time,
    Header,
    Body,
    Json,
}

impl TestTarget {
    pub const ALL: [TestTarget; 5] = [
        TestTarget::Status,
        TestTarget::Time,
        TestTarget::Header,
        TestTarget::Body,
        TestTarget::Json,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TestTarget::Status => "Status code",
            TestTarget::Time => "Tiempo (ms)",
            TestTarget::Header => "Header",
            TestTarget::Body => "Body (texto)",
            TestTarget::Json => "JSON",
        }
    }
    /// true si necesita un dato extra (nombre del header o ruta JSON).
    pub fn needs_path(self) -> bool {
        matches!(self, TestTarget::Header | TestTarget::Json)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TestOp {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NotContains,
    Greater,
    Less,
    Exists,
    NotExists,
}

impl TestOp {
    pub const ALL: [TestOp; 8] = [
        TestOp::Equals,
        TestOp::NotEquals,
        TestOp::Contains,
        TestOp::NotContains,
        TestOp::Greater,
        TestOp::Less,
        TestOp::Exists,
        TestOp::NotExists,
    ];
    pub fn label(self) -> &'static str {
        match self {
            TestOp::Equals => "es igual a",
            TestOp::NotEquals => "no es igual a",
            TestOp::Contains => "contiene",
            TestOp::NotContains => "no contiene",
            TestOp::Greater => "es mayor que",
            TestOp::Less => "es menor que",
            TestOp::Exists => "existe",
            TestOp::NotExists => "no existe",
        }
    }
    pub fn needs_value(self) -> bool {
        !matches!(self, TestOp::Exists | TestOp::NotExists)
    }
}

/// Comprobación sobre la respuesta, p. ej. «Status code es igual a 200».
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TestRule {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub target: TestTarget,
    /// Nombre del header o ruta JSON (p. ej. `data.items[0].id`).
    #[serde(default)]
    pub path: String,
    pub op: TestOp,
    #[serde(default)]
    pub expected: String,
}

impl Default for TestRule {
    fn default() -> Self {
        Self {
            enabled: true,
            target: TestTarget::Status,
            path: String::new(),
            op: TestOp::Equals,
            expected: "200".into(),
        }
    }
}

/// Dónde se guarda una variable extraída de la respuesta.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum VarScope {
    #[default]
    Environment,
    Collection,
    Global,
}

impl VarScope {
    pub const ALL: [VarScope; 3] = [
        VarScope::Environment,
        VarScope::Collection,
        VarScope::Global,
    ];
    pub fn label(self) -> &'static str {
        match self {
            VarScope::Environment => "Entorno activo",
            VarScope::Collection => "Colección",
            VarScope::Global => "Globales",
        }
    }
}

/// Guarda un dato de la respuesta en una variable (p. ej. el token del login).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Extraction {
    #[serde(default = "yes")]
    pub enabled: bool,
    pub variable: String,
    pub source: TestTarget,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub scope: VarScope,
}

impl Default for Extraction {
    fn default() -> Self {
        Self {
            enabled: true,
            variable: String::new(),
            source: TestTarget::Json,
            path: String::new(),
            scope: VarScope::Environment,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Request {
    pub id: u64,
    pub name: String,
    /// Carpeta dentro de la colección ("" = raíz; "Usuarios/Admin" = subcarpeta).
    #[serde(default)]
    pub folder: String,
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub params: Vec<KeyValue>,
    #[serde(default)]
    pub headers: Vec<KeyValue>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub body_mode: BodyMode,
    #[serde(default)]
    pub raw_type: RawType,
    #[serde(default)]
    pub urlencoded: Vec<KeyValue>,
    #[serde(default)]
    pub form: Vec<FormField>,
    #[serde(default)]
    pub tests: Vec<TestRule>,
    #[serde(default)]
    pub extract: Vec<Extraction>,
    /// Script JavaScript que corre antes de enviar (como el Pre-request de Postman).
    #[serde(default)]
    pub pre_request: String,
    /// Script JavaScript que corre al recibir la respuesta (Post-response / Tests de Postman).
    #[serde(default)]
    pub post_response: String,
}

impl Request {
    pub fn new(id: u64, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            method: "GET".into(),
            url: String::new(),
            params: vec![],
            headers: vec![],
            body: String::new(),
            auth: Auth::Inherit,
            body_mode: BodyMode::Raw,
            raw_type: RawType::Text,
            urlencoded: vec![],
            form: vec![],
            folder: String::new(),
            tests: vec![],
            extract: vec![],
            pre_request: String::new(),
            post_response: String::new(),
        }
    }

    pub fn from_curl(id: u64, name: impl Into<String>, p: &ParsedCurl) -> Self {
        let mut r = Self::new(id, name);
        r.method = p.method.clone();
        r.url = p.url.clone();
        r.params = params_from_url(&p.url);
        r.headers = p.headers.iter().map(|(k, v)| KeyValue::new(k, v)).collect();
        r.body = p.body.clone();
        r.body_mode = if p.body.is_empty() {
            BodyMode::None
        } else {
            BodyMode::Raw
        };
        if let Some((_, ct)) = p
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        {
            r.raw_type = RawType::from_content_type(ct);
        }
        r
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.enabled && h.key.trim().eq_ignore_ascii_case(name))
            .map(|h| h.value.as_str())
    }

    /// Copia sin las filas vacías de params/headers (las que deja el editor).
    pub fn cleaned(&self) -> Self {
        let mut r = self.clone();
        r.params.retain(|p| !p.is_empty());
        r.headers.retain(|h| !h.is_empty());
        r.urlencoded.retain(|p| !p.is_empty());
        r.form.retain(|f| !f.is_empty());
        r.extract.retain(|e| !e.variable.trim().is_empty());
        r
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Collection {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub requests: Vec<Request>,
    /// Variables de colección ({{nombre}}).
    #[serde(default)]
    pub variables: Vec<KeyValue>,
    /// Auth que heredan los requests con "Heredar de la colección".
    #[serde(default = "no_auth")]
    pub auth: Auth,
    /// Carpetas creadas a mano (pueden estar vacías). Rutas con "/".
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub pre_request: String,
    #[serde(default)]
    pub post_response: String,
    /// Scripts de carpetas (por ruta).
    #[serde(default)]
    pub folder_scripts: Vec<FolderScripts>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct FolderScripts {
    pub path: String,
    #[serde(default)]
    pub pre_request: String,
    #[serde(default)]
    pub post_response: String,
}

/// Paso de un flujo: una copia propia de un request y, si vino de una colección, cuál
/// (para heredar su auth, sus variables y sus scripts).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FlowStep {
    pub id: u64,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub request: Request,
    #[serde(default)]
    pub collection: Option<u64>,
    /// Qué hace el paso: enviar el request o preparar un enlace para el navegador.
    #[serde(default)]
    pub kind: StepKind,
    /// Navegador con que se abre el enlace (id de `browser::installed`; vacío = el predeterminado).
    #[serde(default)]
    pub browser: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    /// Envía el request.
    #[default]
    Request,
    /// Arma un enlace (la URL del request, con las variables del flujo) para abrirlo en un
    /// navegador con un botón; nunca se abre solo.
    Browser,
}

/// Flujo automatizado: varios requests que se ejecutan en orden y comparten sus propias
/// variables (un paso puede guardar datos de su respuesta para usarlos en los siguientes).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Flow {
    pub id: u64,
    pub name: String,
    /// Carpeta donde se muestra en la barra lateral (vacío = sin carpeta).
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub description: String,
    /// Variables del flujo ({{nombre}}): valores iniciales de cada ejecución.
    #[serde(default)]
    pub variables: Vec<KeyValue>,
    #[serde(default)]
    pub steps: Vec<FlowStep>,
    /// Detener la ejecución cuando un paso falla.
    #[serde(default = "yes")]
    pub stop_on_error: bool,
    /// Espera entre pasos (ms).
    #[serde(default)]
    pub delay_ms: u64,
}

impl Flow {
    pub fn new(id: u64, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            folder: String::new(),
            description: String::new(),
            variables: vec![],
            steps: vec![],
            stop_on_error: true,
            delay_ms: 0,
        }
    }
}

/// Respuesta de un mock: status, headers, body y retardo.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MockResponse {
    pub status: u16,
    #[serde(default)]
    pub headers: Vec<KeyValue>,
    #[serde(default)]
    pub body: String,
    /// Retardo antes de responder, en milisegundos.
    #[serde(default)]
    pub delay_ms: u64,
}

impl Default for MockResponse {
    fn default() -> Self {
        Self {
            status: 200,
            headers: vec![KeyValue::new("Content-Type", "application/json")],
            body: "{\n  \"ok\": true\n}".into(),
            delay_ms: 0,
        }
    }
}

/// De dónde sale el dato que revisa una regla.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub enum RuleSource {
    /// Campo del body JSON (ruta tipo `usuario.tipo` o `items[0].id`).
    #[default]
    Body,
    Query,
    Header,
    /// Parámetro de la ruta (`:id`).
    Path,
}

impl RuleSource {
    pub const ALL: [RuleSource; 4] = [Self::Body, Self::Query, Self::Header, Self::Path];
    pub fn label(self) -> &'static str {
        match self {
            Self::Body => "Body (JSON)",
            Self::Query => "Query param",
            Self::Header => "Header",
            Self::Path => "Parámetro de ruta",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub enum RuleOp {
    #[default]
    Equals,
    NotEquals,
    Contains,
    Exists,
    NotExists,
}

impl RuleOp {
    pub const ALL: [RuleOp; 5] = [Self::Equals, Self::NotEquals, Self::Contains, Self::Exists, Self::NotExists];
    pub fn label(self) -> &'static str {
        match self {
            Self::Equals => "es igual a",
            Self::NotEquals => "es distinto de",
            Self::Contains => "contiene",
            Self::Exists => "existe",
            Self::NotExists => "no existe",
        }
    }
    pub fn needs_value(self) -> bool {
        !matches!(self, Self::Exists | Self::NotExists)
    }
}

/// Regla de un mock: si el dato cumple la condición, se responde con `response`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct MockRule {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub source: RuleSource,
    #[serde(default)]
    pub field: String,
    #[serde(default)]
    pub op: RuleOp,
    #[serde(default)]
    pub value: String,
    pub response: MockResponse,
}

/// Ruta de un mock: método + ruta (con `:param` y `*`), respuesta estándar y reglas.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct MockRoute {
    pub id: u64,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// GET, POST… o ANY (cualquiera).
    pub method: String,
    pub path: String,
    pub response: MockResponse,
    #[serde(default)]
    pub rules: Vec<MockRule>,
}

/// Servidor de mocks: un puerto local con sus rutas.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct MockServer {
    pub id: u64,
    pub name: String,
    pub port: u16,
    #[serde(default)]
    pub routes: Vec<MockRoute>,
}

/// Secreto de la bóveda (client-id, client-secret, tokens…). `value` va siempre cifrado
/// (AES-256-GCM, ver vault.rs); nunca se guarda ni se muestra en claro.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Secret {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub value: String,
    /// Si no está vacío, se envía solo como header con este nombre.
    #[serde(default)]
    pub header: String,
    /// Colección a la que se añade el header automático (None = todas).
    #[serde(default)]
    pub collection: Option<u64>,
}

/// Paquete de scripts reutilizable: se usa con `pm.require('@olloview/nombre')`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct ScriptPackage {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub code: String,
}

fn no_auth() -> Auth {
    Auth::None
}

impl Collection {
    pub fn new(id: u64, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            requests: vec![],
            variables: vec![],
            auth: Auth::None,
            folders: vec![],
            pre_request: String::new(),
            post_response: String::new(),
            folder_scripts: vec![],
        }
    }

    /// Todas las carpetas (las creadas, las usadas por requests y sus padres), ordenadas.
    pub fn all_folders(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for f in self
            .folders
            .iter()
            .chain(self.requests.iter().map(|r| &r.folder))
        {
            let mut path = String::new();
            for part in f.split('/').map(str::trim).filter(|p| !p.is_empty()) {
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(part);
                set.insert(path.clone());
            }
        }
        set.into_iter().collect()
    }

    /// Requests de una carpeta y sus subcarpetas, en el orden del árbol (para el Runner).
    pub fn requests_in(&self, folder: Option<&str>) -> Vec<&Request> {
        let all = self.all_folders();
        let mut out = vec![];
        self.collect_requests(&normalize_folder(folder.unwrap_or("")), &all, &mut out);
        out
    }

    /// Subcarpetas directas de `folder`, en orden alfabético.
    pub fn subfolders<'a>(folder: &str, all: &'a [String]) -> Vec<&'a String> {
        let mut subs: Vec<&String> = all.iter().filter(|p| folder_parent(p) == folder).collect();
        subs.sort_by_key(|p| p.to_lowercase());
        subs
    }

    // Mismo orden que la barra lateral: primero las subcarpetas y luego los requests.
    fn collect_requests<'a>(&'a self, folder: &str, all: &[String], out: &mut Vec<&'a Request>) {
        for sub in Self::subfolders(folder, all) {
            self.collect_requests(sub, all, out);
        }
        out.extend(
            self.requests
                .iter()
                .filter(|r| normalize_folder(&r.folder) == folder),
        );
    }
}

/// "a / b/" → "a/b"
pub fn normalize_folder(path: &str) -> String {
    path.split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// true si `path` es `folder` o una subcarpeta suya.
pub fn is_in_folder(path: &str, folder: &str) -> bool {
    let (path, folder) = (normalize_folder(path), normalize_folder(folder));
    folder.is_empty() || path == folder || path.starts_with(&format!("{folder}/"))
}

/// Último tramo de la ruta: "Usuarios/Admin" → "Admin".
pub fn folder_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Carpeta padre: "Usuarios/Admin" → "Usuarios"; "Usuarios" → "".
pub fn folder_parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(p, _)| p)
}

/// Entorno: conjunto de variables que se activa desde la barra superior.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Environment {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub values: Vec<KeyValue>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Store {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    pub collections: Vec<Collection>,
    #[serde(default)]
    pub environments: Vec<Environment>,
    /// Variables globales (valen para todo).
    #[serde(default)]
    pub globals: Vec<KeyValue>,
    #[serde(default)]
    pub active_env: Option<u64>,
    /// Biblioteca de paquetes de scripts.
    #[serde(default)]
    pub packages: Vec<ScriptPackage>,
    /// Bóveda de secretos (valores cifrados).
    #[serde(default)]
    pub secrets: Vec<Secret>,
    /// Comprobante cifrado de la contraseña con la que se exporta la bóveda ("" = sin configurar).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub vault_password: String,
    /// Servidores de mocks.
    #[serde(default)]
    pub mocks: Vec<MockServer>,
    /// Flujos automatizados.
    #[serde(default)]
    pub flows: Vec<Flow>,
}

impl Store {
    pub fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn collection(&self, id: u64) -> Option<&Collection> {
        self.collections.iter().find(|c| c.id == id)
    }

    pub fn collection_mut(&mut self, id: u64) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|c| c.id == id)
    }

    pub fn request_mut(&mut self, col: u64, req: u64) -> Option<&mut Request> {
        self.collection_mut(col)?
            .requests
            .iter_mut()
            .find(|r| r.id == req)
    }

    pub fn request(&self, col: u64, req: u64) -> Option<&Request> {
        self.collection(col)?.requests.iter().find(|r| r.id == req)
    }

    pub fn active_environment(&self) -> Option<&Environment> {
        self.active_env
            .and_then(|id| self.environments.iter().find(|e| e.id == id))
    }

    pub fn load(path: &Path) -> Result<Store, String> {
        if !path.exists() {
            return Ok(Store::default());
        }
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut store: Store = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        store.fix_ids();
        Ok(store)
    }

    /// Lee los datos aunque vengan de otra versión: lo que no se entiende se quita para que
    /// tome su valor por defecto. Devuelve los datos y la lista de reparaciones hechas.
    pub fn from_json_lenient(text: &str) -> Result<(Store, Vec<String>), String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("El archivo no es JSON válido: {e}"))?;
        let (mut store, repairs) = lenient::<Store>(value)?;
        store.fix_ids();
        Ok((store, repairs))
    }

    /// Asegura que los ids nuevos no choquen con ninguno de los existentes.
    pub fn fix_ids(&mut self) {
        fn max_id(v: &serde_json::Value) -> u64 {
            match v {
                serde_json::Value::Object(m) => m
                    .iter()
                    .map(|(k, v)| if k == "id" { v.as_u64().unwrap_or(0) } else { max_id(v) })
                    .max()
                    .unwrap_or(0),
                serde_json::Value::Array(a) => a.iter().map(max_id).max().unwrap_or(0),
                _ => 0,
            }
        }
        let max = serde_json::to_value(&*self).map(|v| max_id(&v)).unwrap_or(0);
        self.next_id = self.next_id.max(max);
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Escritura atómica: primero a un temporal y luego se renombra.
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

/// Convierte `value` en `T` reparando lo que no encaja: busca el campo que falla, lo quita
/// (así toma su valor por defecto; si era obligatorio, se quita el elemento que lo contiene)
/// y vuelve a intentar. Devuelve también qué se reparó.
pub fn lenient<T: serde::de::DeserializeOwned>(mut value: serde_json::Value) -> Result<(T, Vec<String>), String> {
    let mut repairs = vec![];
    for _ in 0..2000 {
        let err = match serde_path_to_error::deserialize::<_, T>(value.clone()) {
            Ok(t) => return Ok((t, repairs)),
            Err(e) => e,
        };
        let path: Vec<String> = err
            .path()
            .iter()
            .filter_map(|s| match s {
                serde_path_to_error::Segment::Seq { index } => Some(format!("[{index}]")),
                serde_path_to_error::Segment::Map { key } => Some(key.clone()),
                serde_path_to_error::Segment::Enum { variant } => Some(variant.clone()),
                serde_path_to_error::Segment::Unknown => None,
            })
            .collect();
        if path.is_empty() || !remove_at(&mut value, &path) {
            return Err(format!("No se pudo reparar: {}", err.inner()));
        }
        let shown = path.iter().fold(String::new(), |acc, s| {
            if s.starts_with('[') || acc.is_empty() { acc + s } else { acc + "." + s }
        });
        repairs.push(format!("{shown}: {} (se dejó por defecto)", err.inner()));
    }
    Err("Los datos tienen demasiados errores para repararlos.".into())
}

/// Quita el valor en `path` (claves de objeto o «[n]» de listas). false si no existe.
fn remove_at(value: &mut serde_json::Value, path: &[String]) -> bool {
    let Some((last, parents)) = path.split_last() else { return false };
    let mut cur = value;
    for seg in parents {
        let next = match (seg.strip_prefix('[').and_then(|s| s.strip_suffix(']')).and_then(|n| n.parse::<usize>().ok()), cur) {
            (Some(i), serde_json::Value::Array(a)) => a.get_mut(i),
            (None, serde_json::Value::Object(m)) => m.get_mut(seg),
            _ => None,
        };
        match next {
            Some(n) => cur = n,
            None => return false,
        }
    }
    match (last.strip_prefix('[').and_then(|s| s.strip_suffix(']')).and_then(|n| n.parse::<usize>().ok()), cur) {
        (Some(i), serde_json::Value::Array(a)) if i < a.len() => {
            a.remove(i);
            true
        }
        (None, serde_json::Value::Object(m)) => m.remove(last).is_some(),
        _ => false,
    }
}

/// Modo portable: los datos viven en la carpeta `datos` junto al ejecutable,
/// así la app se puede llevar en un USB. Si esa carpeta no se puede escribir
/// (p. ej. dentro de Archivos de programa), se usa la carpeta de datos del usuario.
pub fn default_data_path() -> PathBuf {
    let portable = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("datos")))
        .filter(|dir| is_writable(dir));
    portable
        .unwrap_or_else(|| {
            let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
            // Antes la app se llamaba Banconautas: si solo existe esa carpeta, se sigue usando.
            let old = base.join("Banconautas");
            let new = base.join("olloView");
            if !new.exists() && old.join("colecciones.json").exists() {
                old
            } else {
                new
            }
        })
        .join("colecciones.json")
}

fn is_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".escritura");
    let ok = fs::write(&probe, b"ok").is_ok();
    let _ = fs::remove_file(&probe);
    ok
}

/// Extrae los parámetros de la query string de una URL.
pub fn params_from_url(url: &str) -> Vec<KeyValue> {
    let Some((_, query)) = url.split_once('?') else {
        return vec![];
    };
    let query = query.split('#').next().unwrap_or("");
    query
        .split('&')
        .filter(|s| !s.is_empty())
        .map(|pair| match pair.split_once('=') {
            Some((k, v)) => KeyValue::new(k, v),
            None => KeyValue::new(pair, ""),
        })
        .collect()
}

/// Reconstruye la URL con los parámetros activos.
pub fn url_with_params(url: &str, params: &[KeyValue]) -> String {
    let base = url.split('?').next().unwrap_or("");
    let query: Vec<String> = params
        .iter()
        .filter(|p| p.enabled && !p.key.is_empty())
        .map(|p| {
            if p.value.is_empty() {
                p.key.clone()
            } else {
                format!("{}={}", p.key, p.value)
            }
        })
        .collect();
    if query.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", query.join("&"))
    }
}

/// Nombre sugerido para un request: "GET /users/1" o "GET api.ejemplo.com".
pub fn suggest_name(method: &str, url: &str) -> String {
    let no_scheme = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let no_query = no_scheme.split(['?', '#']).next().unwrap_or("");
    let (host, path) = match no_query.find('/') {
        Some(i) => (&no_query[..i], &no_query[i..]),
        None => (no_query, ""),
    };
    let target = if path.is_empty() || path == "/" {
        host
    } else {
        path
    };
    format!("{method} {target}")
}

/// Variables como objeto JSON `{"clave": "valor"}` (para editarlas como texto).
pub fn vars_to_json(vars: &[KeyValue]) -> String {
    let mut map = serde_json::Map::new();
    for v in vars.iter().filter(|v| !v.key.trim().is_empty()) {
        map.insert(v.key.clone(), serde_json::Value::String(v.value.clone()));
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(map)).unwrap_or_else(|_| "{}".into())
}

/// Lee variables de un JSON. Acepta:
/// - un objeto simple `{"base_url": "https://…", "timeout": 30}`,
/// - un entorno exportado de Postman (`{"name": …, "values": [{"key", "value", "enabled"}]}`),
/// - una lista `[{"key": …, "value": …}]`.
///
/// Devuelve el nombre (si el JSON lo trae) y las variables.
pub fn vars_from_json(text: &str) -> Result<(Option<String>, Vec<KeyValue>), String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok((None, vec![]));
    }
    let json: serde_json::Value = serde_json::from_str(text).map_err(|e| match e.classify() {
        serde_json::error::Category::Eof => {
            "El JSON está incompleto (falta cerrar una llave, un corchete o unas comillas)"
                .to_string()
        }
        _ => format!(
            "JSON no válido en la línea {}, columna {}",
            e.line(),
            e.column()
        ),
    })?;
    let as_text = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    };
    let from_list = |items: &[serde_json::Value]| -> Result<Vec<KeyValue>, String> {
        items
            .iter()
            .map(|item| {
                let key = item
                    .get("key")
                    .ok_or("Cada elemento de la lista necesita \"key\" y \"value\"")?;
                Ok(KeyValue {
                    key: as_text(key),
                    value: item.get("value").map(as_text).unwrap_or_default(),
                    enabled: item
                        .get("enabled")
                        .and_then(|e| e.as_bool())
                        .unwrap_or(true),
                })
            })
            .collect()
    };
    match &json {
        serde_json::Value::Array(items) => Ok((None, from_list(items)?)),
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Array(items)) = map.get("values") {
                let name = map.get("name").and_then(|n| n.as_str()).map(str::to_string);
                return Ok((name, from_list(items)?));
            }
            Ok((
                None,
                map.iter()
                    .map(|(k, v)| KeyValue::new(k.clone(), as_text(v)))
                    .collect(),
            ))
        }
        _ => Err(
            "Escribe un objeto JSON, por ejemplo {\"base_url\": \"https://api.ejemplo.com\"}"
                .into(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vars_json_formatos() {
        let (name, v) =
            vars_from_json(r#"{"base_url": "https://x.com", "timeout": 30, "debug": true}"#)
                .unwrap();
        assert_eq!(name, None);
        assert_eq!(
            v,
            vec![
                KeyValue::new("base_url", "https://x.com"),
                KeyValue::new("timeout", "30"),
                KeyValue::new("debug", "true")
            ]
        );
        let (name, v) = vars_from_json(
            r#"{"name": "Prod", "values": [{"key": "token", "value": "abc", "enabled": false}]}"#,
        )
        .unwrap();
        assert_eq!(name.as_deref(), Some("Prod"));
        assert_eq!(
            v,
            vec![KeyValue {
                key: "token".into(),
                value: "abc".into(),
                enabled: false
            }]
        );
        assert_eq!(
            vars_from_json(r#"[{"key": "a", "value": "1"}]"#).unwrap().1,
            vec![KeyValue::new("a", "1")]
        );
        assert!(vars_from_json("{ roto").is_err());
        assert!(vars_from_json("42").is_err());
        // Ida y vuelta
        let back = vars_from_json(&vars_to_json(&v)).unwrap().1;
        assert_eq!(back[0].key, "token");
    }

    #[test]
    fn params_roundtrip() {
        let p = params_from_url("https://x.com/a?page=2&limit=10&flag");
        assert_eq!(
            p,
            vec![
                KeyValue::new("page", "2"),
                KeyValue::new("limit", "10"),
                KeyValue::new("flag", "")
            ]
        );
        assert_eq!(
            url_with_params("https://x.com/a?old=1", &p),
            "https://x.com/a?page=2&limit=10&flag"
        );
        assert_eq!(
            url_with_params("https://x.com/a?old=1", &[]),
            "https://x.com/a"
        );
    }

    #[test]
    fn suggested_names() {
        assert_eq!(
            suggest_name("GET", "https://api.x.com/users/1?a=b"),
            "GET /users/1"
        );
        assert_eq!(suggest_name("POST", "https://api.x.com"), "POST api.x.com");
    }
}

#[cfg(test)]
mod lenient_tests {
    use super::*;

    #[test]
    fn repara_datos_de_otra_version() {
        // Un request con un tipo de body desconocido, un header roto, un request sin id,
        // un campo que no existe y un flujo de esta versión.
        let text = r#"{
            "collections": [{
                "id": 5, "name": "API",
                "requests": [
                    {"id": 6, "name": "Uno", "method": "GET", "url": "https://x", "raw_type": "yaml", "campo_nuevo": 1,
                     "headers": [{"key": "A", "value": "1", "enabled": "quizás"}]},
                    {"name": "Sin id", "method": "GET", "url": "https://y"}
                ]
            }],
            "flows": [{"id": 90, "name": "F", "folder": "Pagos", "steps": []}],
            "active_env": "no es un número"
        }"#;
        let (store, repairs) = Store::from_json_lenient(text).unwrap();
        let c = &store.collections[0];
        assert_eq!(c.requests.len(), 1);
        assert_eq!(c.requests[0].raw_type, RawType::default());
        assert_eq!(store.flows[0].folder, "Pagos");
        assert_eq!(store.active_env, None);
        assert!(repairs.len() >= 3, "{repairs:?}");
        // Los ids nuevos no chocan con los importados.
        let mut s = store;
        assert!(s.new_id() > 90);
    }
}
