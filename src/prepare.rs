// Prepara un request para enviarlo: sustituye variables {{...}}, aplica la
// autenticación y arma el body según su tipo (raw, urlencoded, form-data).

use crate::http::normalize_url;
use crate::model::*;
use base64::Engine as _;
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

/// Body ya resuelto, todavía sin convertir a bytes (lo usan el envío y el generador de código).
#[derive(Debug, Clone, PartialEq)]
pub enum PreparedBody {
    None,
    Text(String),
    UrlEncoded(Vec<(String, String)>),
    Multipart(Vec<Part>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub name: String,
    pub value: String,
    /// true: `value` es la ruta de un archivo en disco.
    pub is_file: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: PreparedBody,
    /// Variables usadas que no están definidas en ningún sitio.
    pub missing: Vec<String>,
}

impl Prepared {
    pub fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case(name))
    }
}

/// Body raw sin los comentarios `//`: siempre en JSON; en Text solo si así queda un JSON
/// válido (para no tocar textos con «//» que no son comentarios). XML, HTML y JavaScript
/// se envían tal cual.
fn body_without_comments(req: &Request, vars: &Vars) -> String {
    let stripped = match req.raw_type {
        RawType::Json | RawType::Text => crate::format::strip_comments(&req.body),
        _ => None,
    };
    match stripped {
        Some(s) if req.raw_type == RawType::Json => s,
        Some(s) if serde_json::from_str::<serde_json::Value>(&vars.apply(&s, &mut vec![])).is_ok() => s,
        _ => req.body.clone(),
    }
}

/// Variables disponibles: globales < colección < entorno (gana la más concreta, como en Postman).
#[derive(Default, Debug, Clone)]
pub struct Vars {
    map: HashMap<String, String>,
}

impl Vars {
    pub fn new(layers: &[&[KeyValue]]) -> Self {
        let mut map = HashMap::new();
        for layer in layers {
            for kv in layer
                .iter()
                .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
            {
                map.insert(kv.key.trim().to_string(), kv.value.clone());
            }
        }
        Self { map }
    }

    /// Variables de la colección `col` más el entorno activo y las globales.
    pub fn for_store(store: &Store, col: Option<u64>) -> Self {
        let empty: &[KeyValue] = &[];
        let col_vars = col
            .and_then(|c| store.collection(c))
            .map_or(empty, |c| c.variables.as_slice());
        let env_vars = store
            .active_environment()
            .map_or(empty, |e| e.values.as_slice());
        Self::new(&[&store.globals, col_vars, env_vars])
    }

    pub fn get(&self, name: &str) -> Option<String> {
        if let Some(v) = self.map.get(name) {
            return Some(v.clone());
        }
        dynamic(name)
    }

    /// Sustituye {{nombre}} en `s`. Los nombres sin definir se dejan tal cual y se anotan en `missing`.
    pub fn apply(&self, s: &str, missing: &mut Vec<String>) -> String {
        let mut text = s.to_string();
        // Varias pasadas por si una variable contiene otra.
        for _ in 0..5 {
            let mut out = String::with_capacity(text.len());
            let mut rest = text.as_str();
            let mut changed = false;
            while let Some(start) = rest.find("{{") {
                out.push_str(&rest[..start]);
                let after = &rest[start + 2..];
                match after.find("}}") {
                    Some(end) => {
                        let name = after[..end].trim();
                        match self.get(name) {
                            Some(v) if !name.is_empty() => {
                                out.push_str(&v);
                                changed = true;
                            }
                            _ => {
                                // {{vault:…}} los resuelve después la bóveda (vault.rs).
                                if !name.is_empty()
                                    && !name.starts_with("vault:")
                                    && !missing.iter().any(|m| m == name)
                                {
                                    missing.push(name.to_string());
                                }
                                out.push_str(&rest[start..start + 2 + end + 2]);
                            }
                        }
                        rest = &after[end + 2..];
                    }
                    None => {
                        out.push_str(&rest[start..]);
                        rest = "";
                    }
                }
            }
            out.push_str(rest);
            text = out;
            if !changed {
                break;
            }
        }
        text
    }
}

fn random_u64() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64),
    );
    h.finish()
}

/// UUID v4 aleatorio.
pub fn guid() -> String {
    let (a, b) = (random_u64(), random_u64());
    let bytes: Vec<u8> = a.to_be_bytes().into_iter().chain(b.to_be_bytes()).collect();
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-4{}-{:x}{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        (bytes[8] & 0x3) | 0x8,
        &hex[17..20],
        &hex[20..32]
    )
}
/// Variables dinámicas de Postman: {{$guid}}, {{$timestamp}}, {{$isoTimestamp}}, {{$randomInt}}.
fn dynamic(name: &str) -> Option<String> {
    match name {
        "$guid" | "$randomUUID" => Some(guid()),
        "$timestamp" => Some(chrono::Utc::now().timestamp().to_string()),
        "$isoTimestamp" => {
            Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        }
        "$randomInt" => Some((random_u64() % 1001).to_string()),
        _ => None,
    }
}

/// Auth efectiva: si el request hereda, se usa la de la colección.
pub fn effective_auth<'a>(req: &'a Request, collection: Option<&'a Collection>) -> &'a Auth {
    match (&req.auth, collection) {
        (Auth::Inherit, Some(c)) => &c.auth,
        (Auth::Inherit, None) => &Auth::None,
        (a, _) => a,
    }
}

pub fn prepare(req: &Request, auth: &Auth, vars: &Vars) -> Prepared {
    let mut missing = vec![];
    let mut v = |s: &str| vars.apply(s, &mut missing);

    let mut url = normalize_url(&v(&req.url));
    let mut headers: Vec<(String, String)> = req
        .headers
        .iter()
        .filter(|h| h.enabled && !h.key.trim().is_empty())
        .map(|h| (v(h.key.trim()), v(h.value.trim())))
        .collect();
    let has = |headers: &[(String, String)], name: &str| {
        headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
    };

    match auth {
        Auth::Bearer { token } if !has(&headers, "authorization") => {
            headers.push((
                "Authorization".into(),
                format!("Bearer {}", v(token).trim()),
            ));
        }
        Auth::Basic { username, password } if !has(&headers, "authorization") => {
            let creds = base64::engine::general_purpose::STANDARD.encode(format!(
                "{}:{}",
                v(username),
                v(password)
            ));
            headers.push(("Authorization".into(), format!("Basic {creds}")));
        }
        Auth::ApiKey {
            key,
            value,
            in_query,
        } if !key.trim().is_empty() => {
            let (k, val) = (v(key.trim()), v(value));
            if *in_query {
                let sep = if url.contains('?') { '&' } else { '?' };
                url = format!(
                    "{url}{sep}{}={}",
                    encode_component(&k),
                    encode_component(&val)
                );
            } else if !has(&headers, &k) {
                headers.push((k, val));
            }
        }
        _ => {}
    }

    let body = if matches!(req.method.as_str(), "GET" | "HEAD") {
        PreparedBody::None
    } else {
        match req.body_mode {
            BodyMode::None => PreparedBody::None,
            BodyMode::Raw if req.body.is_empty() => PreparedBody::None,
            BodyMode::Raw => {
                if !has(&headers, "content-type") {
                    headers.push(("Content-Type".into(), req.raw_type.content_type().into()));
                }
                PreparedBody::Text(v(&body_without_comments(req, vars)))
            }
            BodyMode::UrlEncoded => {
                if !has(&headers, "content-type") {
                    headers.push((
                        "Content-Type".into(),
                        "application/x-www-form-urlencoded".into(),
                    ));
                }
                PreparedBody::UrlEncoded(
                    req.urlencoded
                        .iter()
                        .filter(|p| p.enabled && !p.key.trim().is_empty())
                        .map(|p| (v(p.key.trim()), v(&p.value)))
                        .collect(),
                )
            }
            BodyMode::FormData => PreparedBody::Multipart(
                req.form
                    .iter()
                    .filter(|f| f.enabled && !f.key.trim().is_empty())
                    .map(|f| Part {
                        name: v(f.key.trim()),
                        value: if f.is_file {
                            f.value.clone()
                        } else {
                            v(&f.value)
                        },
                        is_file: f.is_file,
                    })
                    .collect(),
            ),
        }
    };

    Prepared {
        method: req.method.clone(),
        url,
        headers,
        body,
        missing,
    }
}

/// Codifica un valor para URL / x-www-form-urlencoded.
pub fn encode_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Convierte el body en bytes. Devuelve también el Content-Type que hay que añadir (multipart).
pub fn body_bytes(body: &PreparedBody) -> Result<(Vec<u8>, Option<String>), String> {
    match body {
        PreparedBody::None => Ok((vec![], None)),
        PreparedBody::Text(t) => Ok((t.clone().into_bytes(), None)),
        PreparedBody::UrlEncoded(pairs) => Ok((
            pairs
                .iter()
                .map(|(k, v)| format!("{}={}", encode_component(k), encode_component(v)))
                .collect::<Vec<_>>()
                .join("&")
                .into_bytes(),
            None,
        )),
        PreparedBody::Multipart(parts) => {
            let boundary = format!("----olloViewBoundary{:016x}", random_u64());
            let mut out = Vec::new();
            for p in parts {
                out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                let name = p.name.replace('"', "%22");
                if p.is_file {
                    let path = std::path::Path::new(p.value.trim());
                    let data = std::fs::read(path)
                        .map_err(|e| format!("No se pudo leer el archivo «{}»: {e}", p.value))?;
                    let file_name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().replace('"', "%22"))
                        .unwrap_or_default();
                    out.extend_from_slice(
                        format!(
                            "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {}\r\n\r\n",
                            guess_mime(&file_name)
                        )
                        .as_bytes(),
                    );
                    out.extend_from_slice(&data);
                } else {
                    out.extend_from_slice(
                        format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n")
                            .as_bytes(),
                    );
                    out.extend_from_slice(p.value.as_bytes());
                }
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            Ok((
                out,
                Some(format!("multipart/form-data; boundary={boundary}")),
            ))
        }
    }
}

fn guess_mime(file: &str) -> &'static str {
    let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "json" => "application/json",
        "txt" => "text/plain",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitutes_variables_with_precedence() {
        let globals = vec![
            KeyValue::new("base", "https://global"),
            KeyValue::new("id", "1"),
        ];
        let env = vec![
            KeyValue::new("base", "https://env.com"),
            KeyValue::new("full", "{{base}}/x"),
        ];
        let vars = Vars::new(&[&globals, &env]);
        let mut missing = vec![];
        assert_eq!(
            vars.apply("{{base}}/users/{{id}}?q={{nada}}", &mut missing),
            "https://env.com/users/1?q={{nada}}"
        );
        assert_eq!(missing, vec!["nada".to_string()]);
        assert_eq!(vars.apply("{{ full }}", &mut missing), "https://env.com/x");
        assert_eq!(vars.get("$guid").unwrap().len(), 36);
    }

    #[test]
    fn applies_auth_and_body_modes() {
        let vars = Vars::new(&[&[KeyValue::new("token", "abc")]]);
        let mut req = Request::new(1, "x");
        req.method = "POST".into();
        req.url = "api.x.com/a".into();
        req.body = "{\"a\":1}".into();
        req.raw_type = RawType::Json;
        let p = prepare(
            &req,
            &Auth::Bearer {
                token: "{{token}}".into(),
            },
            &vars,
        );
        assert_eq!(p.url, "http://api.x.com/a");
        assert!(
            p.headers
                .contains(&("Authorization".into(), "Bearer abc".into()))
        );
        assert!(
            p.headers
                .contains(&("Content-Type".into(), "application/json".into()))
        );

        let p = prepare(
            &req,
            &Auth::ApiKey {
                key: "k".into(),
                value: "v 1".into(),
                in_query: true,
            },
            &vars,
        );
        assert_eq!(p.url, "http://api.x.com/a?k=v+1");

        let p = prepare(
            &req,
            &Auth::Basic {
                username: "ana".into(),
                password: "pw".into(),
            },
            &vars,
        );
        assert!(
            p.headers
                .contains(&("Authorization".into(), "Basic YW5hOnB3".into()))
        );

        req.body_mode = BodyMode::UrlEncoded;
        req.urlencoded = vec![
            KeyValue::new("nombre", "Ana María"),
            KeyValue::new("t", "{{token}}"),
        ];
        let p = prepare(&req, &Auth::None, &vars);
        assert_eq!(
            body_bytes(&p.body).unwrap().0,
            b"nombre=Ana+Mar%C3%ADa&t=abc"
        );

        req.body_mode = BodyMode::FormData;
        req.form = vec![FormField {
            key: "campo".into(),
            value: "valor".into(),
            enabled: true,
            is_file: false,
        }];
        let p = prepare(&req, &Auth::None, &vars);
        let (bytes, ct) = body_bytes(&p.body).unwrap();
        assert!(ct.unwrap().starts_with("multipart/form-data; boundary="));
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains("name=\"campo\"\r\n\r\nvalor\r\n")
        );
    }

    #[test]
    fn inherits_collection_auth() {
        let mut col = Collection::new(1, "c");
        col.auth = Auth::Bearer { token: "t".into() };
        let req = Request::new(2, "r");
        assert_eq!(effective_auth(&req, Some(&col)), &col.auth);
        assert_eq!(effective_auth(&req, None), &Auth::None);
    }
}
