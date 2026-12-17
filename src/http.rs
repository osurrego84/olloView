// Envío de requests HTTP (se ejecuta en un hilo aparte para no congelar la interfaz).

use crate::prepare::{self, Prepared};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// Tamaño máximo de respuesta que se lee (50 MB).
const MAX_BODY: u64 = 50 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Tamaño real del body en bytes.
    pub size: usize,
    pub elapsed_ms: u64,
    /// true si el body se recortó al guardarlo en el historial.
    #[serde(default)]
    pub truncated: bool,
    /// Body binario (imagen, PDF, zip…): los bytes tal cual. `body` queda vacío.
    /// No se guarda en el historial en disco.
    #[serde(skip)]
    pub bytes: Option<Arc<Vec<u8>>>,
}

/// true si el Content-Type corresponde a contenido binario (no texto).
pub fn is_binary_type(content_type: &str) -> bool {
    let ct = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if ct.contains("svg") || ct.contains("json") || ct.contains("xml") || ct.contains("javascript")
    {
        return false;
    }
    ct.starts_with("image/")
        || ct.starts_with("audio/")
        || ct.starts_with("video/")
        || ct.starts_with("font/")
        || matches!(
            ct.as_str(),
            "application/octet-stream"
                | "application/pdf"
                | "application/zip"
                | "application/gzip"
                | "application/x-gzip"
                | "application/x-7z-compressed"
                | "application/x-tar"
                | "application/vnd.ms-excel"
                | "application/msword"
                | "application/wasm"
        )
        || ct.starts_with("application/vnd.openxmlformats")
}

/// Separa un body en texto o binario según su Content-Type y su contenido.
fn split_body(content_type: &str, bytes: Vec<u8>) -> (String, Option<Arc<Vec<u8>>>) {
    if bytes.is_empty() {
        return (String::new(), None);
    }
    if is_binary_type(content_type) {
        return (String::new(), Some(Arc::new(bytes)));
    }
    match String::from_utf8(bytes) {
        Ok(text) => (text, None),
        Err(e) => {
            let bytes = e.into_bytes();
            // Un byte nulo al principio delata un binario sin Content-Type; si no, es texto
            // con otra codificación (p. ej. Latin-1) y se muestra tal cual.
            if bytes.iter().take(8192).any(|&b| b == 0) {
                (String::new(), Some(Arc::new(bytes)))
            } else {
                (String::from_utf8_lossy(&bytes).into_owned(), None)
            }
        }
    }
}

impl HttpResponse {
    /// Tipo MIME de una respuesta binaria que es una imagen que se puede mostrar.
    pub fn image_type(&self) -> Option<&'static str> {
        self.bytes.as_ref()?;
        let ct = self
            .header("content-type")
            .unwrap_or("")
            .to_ascii_lowercase();
        [
            "png",
            "jpeg",
            "jpg",
            "gif",
            "webp",
            "bmp",
            "x-icon",
            "vnd.microsoft.icon",
        ]
        .into_iter()
        .find(|t| ct.starts_with(&format!("image/{t}")))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

pub type SendResult = Result<HttpResponse, String>;

/// Añade http:// si la URL no trae esquema (como hace Postman).
pub fn normalize_url(url: &str) -> String {
    let url = url.trim();
    if url.contains("://") {
        url.to_string()
    } else {
        format!("http://{url}")
    }
}

/// Cliente HTTP. Reutilizarlo entre requests mantiene las conexiones abiertas (keep-alive).
pub fn agent(timeout: Duration, max_connections: usize) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .timeout_global(Some(timeout))
        .max_idle_connections(max_connections.max(1))
        .max_idle_connections_per_host(max_connections.max(1))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

pub fn send(req: &Prepared) -> SendResult {
    send_with(&agent(Duration::from_secs(60), 3), req)
}

pub fn send_with(agent: &ureq::Agent, req: &Prepared) -> SendResult {
    let url = req.url.trim();
    if url.is_empty() || url == "http://" {
        return Err("Escribe una URL.".into());
    }

    let mut builder = ureq::http::Request::builder()
        .method(req.method.as_str())
        .uri(url);
    for (k, v) in &req.headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    if !req.has_header("user-agent") {
        builder = builder.header(
            "User-Agent",
            concat!("olloView/", env!("CARGO_PKG_VERSION")),
        );
    }
    let (body, content_type) = prepare::body_bytes(&req.body)?;
    if let Some(ct) = content_type.filter(|_| !req.has_header("content-type")) {
        builder = builder.header("Content-Type", ct);
    }
    let request = builder
        .body(body)
        .map_err(|e| format!("Request no válido: {e}"))?;

    let start = Instant::now();
    let mut response = agent.run(request).map_err(describe_error)?;
    let status = response.status();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect();
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(describe_error)?;
    let elapsed = start.elapsed();
    let size = bytes.len();
    let content_type = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let (body, bytes) = split_body(&content_type, bytes);

    Ok(HttpResponse {
        status: status.as_u16(),
        reason: status.canonical_reason().unwrap_or("").to_string(),
        headers,
        body,
        size,
        elapsed_ms: elapsed.as_millis() as u64,
        truncated: false,
        bytes,
    })
}

fn describe_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => "Se agotó el tiempo de espera.".into(),
        ureq::Error::HostNotFound => {
            "No se encontró el servidor (revisa la URL o tu conexión).".into()
        }
        // En Windows los fallos de DNS y de conexión llegan como errores del sistema.
        ureq::Error::Io(io) => match io.raw_os_error() {
            Some(11001 | 11002 | 11004) => {
                "No se encontró el servidor (revisa la URL o tu conexión).".into()
            }
            Some(10061) => {
                "El servidor rechazó la conexión (¿está encendido y en ese puerto?).".into()
            }
            Some(10060) => "El servidor no respondió a tiempo.".into(),
            _ => format!("Error de conexión: {io}"),
        },
        other => format!("Error: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{KeyValue, Request};
    use crate::prepare::{Vars, prepare as prep};

    #[test]
    fn separa_texto_y_binario() {
        let png = vec![0x89, b'P', b'N', b'G', 0, 0, 0, 13];
        assert!(split_body("image/png", png.clone()).1.is_some());
        assert!(
            split_body("", png).1.is_some(),
            "binario sin Content-Type (bytes nulos)"
        );
        assert!(
            split_body("application/pdf", b"%PDF-1.7".to_vec())
                .1
                .is_some()
        );
        let (text, bin) = split_body("application/json; charset=utf-8", b"{\"a\":1}".to_vec());
        assert_eq!((text.as_str(), bin.is_none()), ("{\"a\":1}", true));
        assert!(split_body("image/svg+xml", b"<svg/>".to_vec()).1.is_none());
        // Latin-1 sin bytes nulos: se muestra como texto.
        let (text, bin) = split_body("text/html; charset=iso-8859-1", vec![b'a', 0xF1, b'o']);
        assert!(bin.is_none() && text.starts_with('a'));
    }

    fn send(req: &Request) -> SendResult {
        super::send(&prep(req, &crate::model::Auth::None, &Vars::default()))
    }

    #[test]
    fn adds_scheme() {
        assert_eq!(normalize_url("localhost:8080/a"), "http://localhost:8080/a");
        assert_eq!(normalize_url("https://x.com"), "https://x.com");
        assert_eq!(format_size(2048), "2.0 KB");
    }

    #[test]
    fn empty_url_is_error() {
        assert!(send(&Request::new(1, "x")).is_err());
    }

    // Requiere Internet: cargo test -- --ignored
    #[test]
    #[ignore]
    fn real_get_and_post() {
        let mut get = Request::new(1, "get");
        get.url = "https://jsonplaceholder.typicode.com/todos/1".into();
        let r = send(&get).unwrap();
        assert_eq!(r.status, 200);
        assert!(r.header("content-type").unwrap().contains("json"));

        let mut post = Request::new(2, "post");
        post.method = "POST".into();
        post.url = "https://jsonplaceholder.typicode.com/posts".into();
        post.headers = vec![KeyValue::new("Content-Type", "application/json")];
        post.body = r#"{"title":"hola"}"#.into();
        post.body_mode = crate::model::BodyMode::Raw;
        let r = send(&post).unwrap();
        assert_eq!(r.status, 201);
        assert!(r.body.contains("hola"));

        // HTML y XML reales: detectar, formatear, resaltar y previsualizar sin errores.
        use crate::format::{self, BodyFormat};
        for (url, expected) in [
            ("https://example.com/", BodyFormat::Html),
            ("https://www.w3schools.com/xml/note.xml", BodyFormat::Xml),
            (
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                BodyFormat::Html,
            ),
        ] {
            let mut req = Request::new(9, "x");
            req.url = url.into();
            let r = send(&req).unwrap();
            let fmt = format::detect(r.header("content-type"), &r.body);
            assert_eq!(fmt, expected, "{url}");
            let pretty = format::pretty(fmt, &r.body).unwrap();
            let job = format::highlight(
                fmt,
                &pretty,
                eframe::egui::FontId::monospace(12.0),
                format::palette(true),
            );
            assert_eq!(job.text, pretty);
            if fmt == BodyFormat::Html {
                let p = format::html_preview(&r.body);
                assert!(!p.blocks.is_empty(), "{url}");
            }
        }

        let mut missing = Request::new(3, "404");
        missing.url = "https://jsonplaceholder.typicode.com/no-existe".into();
        assert_eq!(send(&missing).unwrap().status, 404);
    }
}

pub fn format_size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}
