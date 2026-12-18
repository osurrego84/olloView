//! Servidor de mocks: responde en 127.0.0.1 con las rutas definidas en olloView y, si se pide,
//! abre un túnel público para usarlos desde internet, como el reenvío de puertos de VS Code:
//! - con el `ssh` que ya trae Windows hacia localhost.run (sin instalar nada ni crear cuenta), o
//! - con `cloudflared` (trycloudflare) si está instalado.
//!
//! olloView no descarga ningún programa.

use crate::checks::json_path;
use crate::model::{MockResponse, MockRoute, MockRule, MockServer, RuleOp, RuleSource};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Cuerpo máximo que se lee de una petición (5 MB).
const MAX_BODY: u64 = 5 * 1024 * 1024;
/// Llamadas que se guardan en el registro.
const LOG_MAX: usize = 200;

/// Petición recibida, ya leída.
#[derive(Debug, Default, Clone)]
pub struct Incoming {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Incoming {
    /// Separa la ruta y el query de una URL relativa (`/a/b?x=1`).
    pub fn from_url(method: &str, url: &str) -> Self {
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        Self {
            method: method.to_uppercase(),
            path: path.to_string(),
            query: parse_query(query),
            ..Default::default()
        }
    }
}

fn parse_query(q: &str) -> Vec<(String, String)> {
    q.split('&')
        .filter(|s| !s.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (decode(k), decode(v))
        })
        .collect()
}

/// Decodifica `%XX` y `+` de un query.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                match std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()).ok_or(()) {
                    Ok(b) => {
                        out.push(b);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Compara una ruta con un patrón: `:nombre` toma un segmento y `*` el resto.
/// Devuelve los parámetros si coincide.
pub fn match_path(pattern: &str, path: &str) -> Option<Vec<(String, String)>> {
    let segs = |s: &str| -> Vec<String> { s.trim_matches('/').split('/').filter(|x| !x.is_empty()).map(String::from).collect() };
    let pat = segs(pattern);
    let got = segs(path);
    let mut params = vec![];
    for (i, p) in pat.iter().enumerate() {
        if p == "*" {
            return Some(params);
        }
        let g = got.get(i)?;
        if let Some(name) = p.strip_prefix(':') {
            params.push((name.to_string(), decode(g)));
        } else if !p.eq_ignore_ascii_case(g) {
            return None;
        }
    }
    (pat.len() == got.len()).then_some(params)
}

/// Primera ruta activa que coincide con el método y la ruta.
pub fn find_route<'a>(server: &'a MockServer, req: &Incoming) -> Option<(&'a MockRoute, Vec<(String, String)>)> {
    server.routes.iter().filter(|r| r.enabled).find_map(|r| {
        let method_ok = r.method.eq_ignore_ascii_case("ANY") || r.method.eq_ignore_ascii_case(&req.method);
        if !method_ok {
            return None;
        }
        match_path(&r.path, &req.path).map(|p| (r, p))
    })
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// ¿Se cumple la regla para esta petición?
pub fn rule_matches(rule: &MockRule, req: &Incoming, params: &[(String, String)], body: Option<&Value>) -> bool {
    let field = rule.field.trim();
    let actual: Option<String> = match rule.source {
        RuleSource::Body => body.and_then(|b| if field.is_empty() { Some(b) } else { json_path(b, field) }).map(value_text),
        RuleSource::Query => req.query.iter().find(|(k, _)| k == field).map(|(_, v)| v.clone()),
        RuleSource::Header => req.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(field)).map(|(_, v)| v.clone()),
        RuleSource::Path => params.iter().find(|(k, _)| k == field).map(|(_, v)| v.clone()),
    };
    let want = rule.value.trim();
    match rule.op {
        RuleOp::Exists => actual.is_some(),
        RuleOp::NotExists => actual.is_none(),
        RuleOp::Equals => actual.is_some_and(|a| a == want),
        RuleOp::NotEquals => actual.is_none_or(|a| a != want),
        RuleOp::Contains => actual.is_some_and(|a| a.contains(want)),
    }
}

/// Respuesta que toca: la de la primera regla que se cumpla o la estándar.
/// Devuelve también el número de la regla (desde 1) si fue una regla.
pub fn choose<'a>(route: &'a MockRoute, req: &Incoming, params: &[(String, String)]) -> (&'a MockResponse, Option<usize>) {
    let body: Option<Value> = serde_json::from_str(&req.body).ok();
    for (i, rule) in route.rules.iter().enumerate() {
        if rule.enabled && rule_matches(rule, req, params, body.as_ref()) {
            return (&rule.response, Some(i + 1));
        }
    }
    (&route.response, None)
}

/// Una llamada recibida, para el registro de la ventana de mocks.
#[derive(Clone, Debug)]
pub struct LogEntry {
    /// Identificador único dentro de la sesión, para elegir la llamada en la ventana.
    pub id: u64,
    pub time: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    /// "estándar", "regla 2", "sin mock"…
    pub matched: String,
    /// Headers con los que llegó la solicitud, en el orden recibido.
    pub headers: Vec<(String, String)>,
    /// Body recibido (recortado a LOG_BODY_MAX para no llenar la memoria).
    pub body: String,
}

/// Tamaño máximo del body que se guarda en el registro de cada llamada.
const LOG_BODY_MAX: usize = 64 * 1024;

/// Lo que se responde a una petición (status, headers, body, retardo y cómo se eligió).
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
    pub delay: Duration,
    pub matched: String,
}

/// Decide la respuesta para una petición (sin red: se usa también en las pruebas).
pub fn respond(server: &MockServer, req: &Incoming) -> Reply {
    let cors = |mut h: Vec<(String, String)>| {
        let has = |h: &Vec<(String, String)>, k: &str| h.iter().any(|(x, _)| x.eq_ignore_ascii_case(k));
        if !has(&h, "Access-Control-Allow-Origin") {
            h.push(("Access-Control-Allow-Origin".into(), "*".into()));
        }
        h
    };
    match find_route(server, req) {
        Some((route, params)) => {
            let (resp, rule) = choose(route, req, &params);
            let mut headers: Vec<(String, String)> = resp
                .headers
                .iter()
                .filter(|h| h.enabled && !h.key.trim().is_empty())
                .map(|h| (h.key.trim().to_string(), h.value.clone()))
                .collect();
            let trimmed = resp.body.trim_start();
            if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("Content-Type")) && (trimmed.starts_with('{') || trimmed.starts_with('[')) {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            Reply {
                status: resp.status,
                headers: cors(headers),
                body: resp.body.clone(),
                delay: Duration::from_millis(resp.delay_ms.min(120_000)),
                matched: rule.map(|n| format!("regla {n}")).unwrap_or_else(|| "estándar".into()),
            }
        }
        // Preflight CORS de navegadores: se acepta aunque no haya ruta OPTIONS.
        None if req.method == "OPTIONS" => Reply {
            status: 204,
            headers: cors(vec![
                ("Access-Control-Allow-Methods".into(), "GET, POST, PUT, PATCH, DELETE, OPTIONS".into()),
                ("Access-Control-Allow-Headers".into(), "*".into()),
            ]),
            body: String::new(),
            delay: Duration::ZERO,
            matched: "preflight".into(),
        },
        None => {
            let routes: Vec<String> = server.routes.iter().filter(|r| r.enabled).map(|r| format!("{} {}", r.method, r.path)).collect();
            let body = serde_json::json!({
                "error": format!("No hay mock para {} {}", req.method, req.path),
                "rutas": routes,
            });
            Reply {
                status: 404,
                headers: cors(vec![("Content-Type".into(), "application/json".into())]),
                body: serde_json::to_string_pretty(&body).unwrap_or_default(),
                delay: Duration::ZERO,
                matched: "sin mock".into(),
            }
        }
    }
}

/// Servidor de mocks en marcha. Al soltarlo se detiene (y cierra el túnel).
pub struct Running {
    pub port: u16,
    shared: Arc<RwLock<MockServer>>,
    pub log: Arc<Mutex<VecDeque<LogEntry>>>,
    server: Arc<tiny_http::Server>,
    pub tunnel: Option<Tunnel>,
}

impl Running {
    /// Aplica los cambios hechos en la ventana sin reiniciar el servidor.
    pub fn update(&self, server: &MockServer) {
        if let Ok(mut s) = self.shared.write() {
            if *s != *server {
                *s = server.clone();
            }
        }
    }

    pub fn local_url(&self) -> String {
        format!("http://localhost:{}", self.port)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.tunnel = None;
        self.server.unblock();
    }
}

/// Arranca el servidor en 127.0.0.1 (solo este equipo; para compartir se usa el túnel).
pub fn start(server: &MockServer) -> Result<Running, String> {
    let http = tiny_http::Server::http(("127.0.0.1", server.port)).map_err(|e| {
        format!("No se pudo abrir el puerto {}: {e}. Prueba con otro puerto.", server.port)
    })?;
    let port = http.server_addr().to_ip().map(|a| a.port()).unwrap_or(server.port);
    let http = Arc::new(http);
    let shared = Arc::new(RwLock::new(server.clone()));
    let log: Arc<Mutex<VecDeque<LogEntry>>> = Default::default();
    {
        let (http, shared, log) = (http.clone(), shared.clone(), log.clone());
        std::thread::spawn(move || {
            // recv() devuelve error cuando se llama a unblock(): ahí termina el hilo.
            while let Ok(req) = http.recv() {
                let (shared, log) = (shared.clone(), log.clone());
                // Un hilo por petición: el retardo de un mock no frena a los demás.
                std::thread::spawn(move || handle(req, &shared, &log));
            }
        });
    }
    Ok(Running { port, shared, log, server: http, tunnel: None })
}

fn handle(mut req: tiny_http::Request, shared: &RwLock<MockServer>, log: &Mutex<VecDeque<LogEntry>>) {
    let mut incoming = Incoming::from_url(req.method().as_str(), req.url());
    incoming.headers = req.headers().iter().map(|h| (h.field.as_str().to_string(), h.value.as_str().to_string())).collect();
    let mut body = String::new();
    let _ = req.as_reader().take(MAX_BODY).read_to_string(&mut body);
    incoming.body = body;

    let reply = match shared.read() {
        Ok(s) => respond(&s, &incoming),
        Err(_) => return,
    };
    if let Ok(mut l) = log.lock() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut body = incoming.body.clone();
        if body.len() > LOG_BODY_MAX {
            let mut cut = LOG_BODY_MAX;
            while !body.is_char_boundary(cut) {
                cut -= 1;
            }
            body.truncate(cut);
            body.push_str("\n… (recortado)");
        }
        l.push_front(LogEntry {
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            headers: incoming.headers.clone(),
            body,
            time: chrono::Local::now().format("%H:%M:%S").to_string(),
            method: incoming.method.clone(),
            path: req.url().to_string(),
            status: reply.status,
            matched: reply.matched.clone(),
        });
        l.truncate(LOG_MAX);
    }
    if !reply.delay.is_zero() {
        std::thread::sleep(reply.delay);
    }
    let mut resp = tiny_http::Response::from_string(reply.body).with_status_code(reply.status);
    for (k, v) in reply.headers {
        if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
            resp.add_header(h);
        }
    }
    let _ = req.respond(resp);
}

// ---------- Túnel público con cloudflared ----------

/// Túnel en marcha. Al soltarlo se cierra el proceso (ssh o cloudflared).
pub struct Tunnel {
    child: Child,
    /// Quién publica el enlace: «localhost.run (ssh)» o «Cloudflare».
    pub provider: &'static str,
    started: Instant,
    url: Arc<Mutex<Option<String>>>,
    last_line: Arc<Mutex<String>>,
}

pub enum TunnelState {
    Starting,
    Ready(String),
    Failed(String),
}

impl Tunnel {
    pub fn state(&mut self) -> TunnelState {
        if let Some(u) = self.url.lock().ok().and_then(|u| u.clone()) {
            return TunnelState::Ready(u);
        }
        let last = self.last_line.lock().map(|l| l.clone()).unwrap_or_default();
        match self.child.try_wait() {
            Ok(Some(_)) => TunnelState::Failed(if last.is_empty() { format!("El túnel ({}) se cerró sin dar un enlace. Revisa tu conexión a internet.", self.provider) } else { last }),
            _ if self.started.elapsed() > Duration::from_secs(45) => {
                TunnelState::Failed(format!("{} no dio un enlace en 45 s. Revisa tu conexión a internet.", self.provider))
            }
            _ => TunnelState::Starting,
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Ata el proceso del túnel a olloView (job object de Windows con «matar al cerrar»): si
/// olloView termina de cualquier forma, incluso forzado, Windows cierra también el túnel.
#[cfg(windows)]
fn tie_to_app(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // Un solo job para toda la vida de olloView; su handle se cierra al terminar el proceso.
    static JOB: OnceLock<usize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return 0;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        job as usize
    });
    if job != 0 {
        unsafe {
            AssignProcessToJobObject(job as _, child.as_raw_handle() as _);
        }
    }
}

#[cfg(not(windows))]
fn tie_to_app(_child: &Child) {}

/// Busca cloudflared: junto al .exe, en el PATH o donde lo deja el instalador.
pub fn find_cloudflared() -> Option<PathBuf> {
    let exe = "cloudflared.exe";
    let mut candidates: Vec<PathBuf> = vec![];
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) {
        candidates.push(dir.join(exe));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join(exe)));
    }
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(d) = std::env::var_os(var) {
            candidates.push(PathBuf::from(d).join("cloudflared").join(exe));
        }
    }
    if let Some(d) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(d).join("Microsoft").join("WinGet").join("Links").join(exe));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Busca el enlace público (https://….trycloudflare.com o https://….lhr.life) en una línea
/// de salida del túnel; ignora otros enlaces (documentación, administración…).
pub fn tunnel_url(line: &str) -> Option<String> {
    line.match_indices("https://").find_map(|(start, _)| {
        let rest = &line[start..];
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '|' | '"' | ',' | ']')).unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches('/');
        (url.ends_with(".trycloudflare.com") || url.ends_with(".lhr.life")).then(|| url.to_string())
    })
}

/// El ssh de Windows (C:\Windows\System32\OpenSSH) o el del PATH.
pub fn find_ssh() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = vec![];
    if let Some(w) = std::env::var_os("WINDIR") {
        candidates.push(PathBuf::from(w).join("System32").join("OpenSSH").join("ssh.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join("ssh.exe")));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Abre un túnel público (sin cuenta) hacia el puerto local: cloudflared si está instalado;
/// si no, el ssh de Windows hacia localhost.run.
pub fn start_tunnel(port: u16) -> Result<Tunnel, String> {
    let local = format!("127.0.0.1:{port}");
    let (exe, args, provider): (PathBuf, Vec<String>, &'static str) = if let Some(cf) = find_cloudflared() {
        (cf, vec!["tunnel".into(), "--no-autoupdate".into(), "--url".into(), format!("http://{local}")], "Cloudflare")
    } else if let Some(ssh) = find_ssh() {
        // Huella del servidor en un archivo propio: no se toca ~/.ssh/known_hosts del usuario.
        let known = std::env::temp_dir().join("olloview_known_hosts");
        (
            ssh,
            vec![
                "-T".into(),
                "-o".into(),
                "StrictHostKeyChecking=accept-new".into(),
                "-o".into(),
                format!("UserKnownHostsFile={}", known.display()),
                "-o".into(),
                "ServerAliveInterval=30".into(),
                "-o".into(),
                "ExitOnForwardFailure=yes".into(),
                "-R".into(),
                format!("80:{local}"),
                "nokey@localhost.run".into(),
            ],
            "localhost.run (ssh)",
        )
    } else {
        return Err("No se encontró ssh (viene con Windows 10/11: Configuración → Aplicaciones → Características opcionales → Cliente OpenSSH) ni cloudflared.".into());
    };
    let mut cmd = Command::new(exe);
    cmd.args(&args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("No se pudo abrir el túnel ({provider}): {e}"))?;
    tie_to_app(&child);
    let url: Arc<Mutex<Option<String>>> = Default::default();
    let last_line: Arc<Mutex<String>> = Default::default();
    // El enlace sale por stdout (ssh) o stderr (cloudflared): se leen los dos.
    let readers: Vec<Box<dyn Read + Send>> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .collect();
    for r in readers {
        let (url, last_line) = (url.clone(), last_line.clone());
        std::thread::spawn(move || {
            for line in BufReader::new(r).lines().map_while(Result::ok) {
                if let Some(u) = tunnel_url(&line) {
                    if let Ok(mut slot) = url.lock() {
                        slot.get_or_insert(u);
                    }
                }
                let l = line.to_ascii_lowercase();
                if line.contains("ERR") || l.contains("permission denied") || l.contains("could not resolve") || l.contains("connection refused") || l.contains("timed out") {
                    if let Ok(mut last) = last_line.lock() {
                        *last = line.trim().to_string();
                    }
                }
            }
        });
    }
    Ok(Tunnel { child, provider, started: Instant::now(), url, last_line })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::KeyValue;

    fn server() -> MockServer {
        let mut vip = MockResponse::default();
        vip.status = 201;
        vip.body = r#"{"tipo":"vip"}"#.into();
        let mut bloqueado = MockResponse::default();
        bloqueado.status = 403;
        bloqueado.body = r#"{"error":"bloqueado"}"#.into();
        MockServer {
            id: 1,
            name: "Pruebas".into(),
            port: 0,
            routes: vec![
                MockRoute {
                    id: 1,
                    enabled: true,
                    method: "POST".into(),
                    path: "/clientes".into(),
                    response: MockResponse::default(),
                    rules: vec![
                        MockRule { enabled: true, source: RuleSource::Body, field: "cliente.tipo".into(), op: RuleOp::Equals, value: "vip".into(), response: vip },
                        MockRule { enabled: true, source: RuleSource::Header, field: "x-bloqueo".into(), op: RuleOp::Exists, value: String::new(), response: bloqueado },
                    ],
                },
                MockRoute {
                    id: 2,
                    enabled: true,
                    method: "GET".into(),
                    path: "/clientes/:id".into(),
                    response: MockResponse { status: 200, headers: vec![KeyValue::new("X-Mock", "si")], body: "[]".into(), delay_ms: 0 },
                    rules: vec![MockRule {
                        enabled: true,
                        source: RuleSource::Path,
                        field: "id".into(),
                        op: RuleOp::Equals,
                        value: "0".into(),
                        response: MockResponse { status: 404, ..Default::default() },
                    }],
                },
            ],
        }
    }

    #[test]
    fn rutas_con_parametros() {
        assert_eq!(match_path("/a/:id", "/a/7"), Some(vec![("id".into(), "7".into())]));
        assert_eq!(match_path("/a/:id", "/a/7/b"), None);
        assert_eq!(match_path("/a/*", "/a/7/b"), Some(vec![]));
        assert_eq!(match_path("/", "/"), Some(vec![]));
        assert_eq!(match_path("/A", "/a/"), Some(vec![]));
    }

    #[test]
    fn reglas_por_body_header_y_ruta() {
        let s = server();
        let mut req = Incoming::from_url("POST", "/clientes");
        req.body = r#"{"cliente":{"tipo":"vip"}}"#.into();
        let r = respond(&s, &req);
        assert_eq!((r.status, r.matched.as_str()), (201, "regla 1"));

        req.body = r#"{"cliente":{"tipo":"normal"}}"#.into();
        assert_eq!(respond(&s, &req).status, 200, "sin regla: respuesta estándar");

        req.headers.push(("X-Bloqueo".into(), "1".into()));
        assert_eq!(respond(&s, &req).status, 403);

        let r = respond(&s, &Incoming::from_url("GET", "/clientes/0"));
        assert_eq!(r.status, 404);
        let r = respond(&s, &Incoming::from_url("GET", "/clientes/5?x=1"));
        assert_eq!(r.status, 200);
        assert!(r.headers.iter().any(|(k, v)| k == "X-Mock" && v == "si"));
        assert!(r.headers.iter().any(|(k, _)| k == "Access-Control-Allow-Origin"));
    }

    #[test]
    fn sin_mock_y_preflight() {
        let s = server();
        let r = respond(&s, &Incoming::from_url("DELETE", "/nada"));
        assert_eq!(r.status, 404);
        assert!(r.body.contains("POST /clientes"));
        assert_eq!(respond(&s, &Incoming::from_url("OPTIONS", "/nada")).status, 204);
    }

    #[test]
    fn query_decodificado() {
        let req = Incoming::from_url("GET", "/x?nombre=Ana%20Mar%C3%ADa&plan=pro+max");
        assert_eq!(req.query, vec![("nombre".into(), "Ana María".into()), ("plan".into(), "pro max".into())]);
    }

    #[test]
    fn url_del_tunel() {
        let l = "2026-12-17T10:00:00Z INF |  https://algo-raro-123.trycloudflare.com                    |";
        assert_eq!(tunnel_url(l).as_deref(), Some("https://algo-raro-123.trycloudflare.com"));
        assert_eq!(tunnel_url("INF Visit https://developers.cloudflare.com/x"), None);
        let ssh = "2b61caa70a6cb5.app.lhr.life tunneled with tls termination, https://2b61caa70a6cb5.app.lhr.life";
        assert_eq!(tunnel_url(ssh).as_deref(), Some("https://2b61caa70a6cb5.app.lhr.life"));
        assert_eq!(tunnel_url("To set up custom domains go to https://admin.localhost.run/"), None);
    }

    #[test]
    fn servidor_real_responde() {
        let s = server();
        let run = start(&s).expect("arranca");
        let base = run.local_url();
        let resp = ureq::post(&format!("{base}/clientes")).send(r#"{"cliente":{"tipo":"vip"}}"#).expect("responde");
        assert_eq!(resp.status().as_u16(), 201);
        let body = resp.into_body().read_to_string().unwrap();
        assert!(body.contains("vip"));
        assert_eq!(run.log.lock().unwrap().front().map(|e| e.status), Some(201));
        // El registro guarda los headers con los que llegó la solicitud.
        let first = run.log.lock().unwrap().front().cloned().unwrap();
        assert!(first.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")), "{:?}", first.headers);
        // Los cambios se aplican en caliente.
        let mut s2 = s.clone();
        s2.routes[0].rules.clear();
        run.update(&s2);
        let resp = ureq::post(&format!("{base}/clientes")).send(r#"{"cliente":{"tipo":"vip"}}"#).unwrap();
        assert_eq!(resp.status().as_u16(), 200);
    }
}
