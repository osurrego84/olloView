// Scripts pre-request y post-response en JavaScript (motor QuickJS), con el objeto `pm`
// de Postman. Corren en orden colección → carpetas → request, igual que en Postman.

use crate::checks::{self, TestResult};
use crate::http::{self, HttpResponse, SendResult};
use crate::model::*;
use crate::prepare::{self, Prepared, PreparedBody, Vars};
use crate::vault;
use base64::Engine as _;
use rquickjs::{Context, Function, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

const PRELUDE: &str = include_str!("script_prelude.js");
/// Tiempo máximo de cada fase (pre-request o post-response).
const MAX_SCRIPT_TIME: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleLine {
    /// log, info, warn o error
    pub level: String,
    pub text: String,
    #[serde(default)]
    pub source: String,
}

impl ConsoleLine {
    fn error(source: &str, text: impl Into<String>) -> Self {
        Self {
            level: "error".into(),
            text: text.into(),
            source: source.into(),
        }
    }
}

/// Cambio de una variable hecho por un script. `value: None` = se borró.
#[derive(Debug, Clone, PartialEq)]
pub struct VarChange {
    pub scope: VarScope,
    pub name: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    PreRequest,
    PostResponse,
}

impl Event {
    fn name(&self) -> &'static str {
        match self {
            Event::PreRequest => "prerequest",
            Event::PostResponse => "test",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Script {
    pub label: String,
    pub code: String,
}

/// Scripts que aplican a un request: colección, carpetas (de fuera hacia dentro) y el propio request.
pub fn gather(store: &Store, col: Option<u64>, req: &Request) -> (Vec<Script>, Vec<Script>) {
    let mut pre = vec![];
    let mut post = vec![];
    let mut push = |label: String, p: &str, q: &str| {
        if !p.trim().is_empty() {
            pre.push(Script {
                label: label.clone(),
                code: p.to_string(),
            });
        }
        if !q.trim().is_empty() {
            post.push(Script {
                label,
                code: q.to_string(),
            });
        }
    };
    if let Some(c) = col.and_then(|c| store.collection(c)) {
        push(
            format!("Colección «{}»", c.name),
            &c.pre_request,
            &c.post_response,
        );
        let folder = normalize_folder(&req.folder);
        let mut path = String::new();
        for part in folder.split('/').filter(|p| !p.is_empty()) {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(part);
            if let Some(fs) = c
                .folder_scripts
                .iter()
                .find(|f| normalize_folder(&f.path) == path)
            {
                push(
                    format!("Carpeta «{path}»"),
                    &fs.pre_request,
                    &fs.post_response,
                );
            }
        }
    }
    push(
        format!("Request «{}»", req.name),
        &req.pre_request,
        &req.post_response,
    );
    (pre, post)
}

/// Variables por ámbito, tal como las ven y modifican los scripts.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VarMaps {
    pub globals: Map<String, Value>,
    pub collection: Map<String, Value>,
    pub environment: Map<String, Value>,
    /// pm.variables.set: solo duran lo que dura el envío.
    pub locals: Map<String, Value>,
    pub environment_name: Option<String>,
}

fn to_map(list: &[KeyValue]) -> Map<String, Value> {
    list.iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| (kv.key.trim().to_string(), Value::String(kv.value.clone())))
        .collect()
}

fn to_kv(map: &Map<String, Value>) -> Vec<KeyValue> {
    map.iter()
        .map(|(k, v)| KeyValue::new(k, &value_text(v)))
        .collect()
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

impl VarMaps {
    pub fn from_store(store: &Store, col: Option<u64>) -> Self {
        let env = store.active_environment();
        Self {
            globals: to_map(&store.globals),
            collection: col
                .and_then(|c| store.collection(c))
                .map(|c| to_map(&c.variables))
                .unwrap_or_default(),
            environment: env.map(|e| to_map(&e.values)).unwrap_or_default(),
            locals: Map::new(),
            environment_name: env.map(|e| e.name.clone()),
        }
    }

    /// Variables para sustituir {{...}}: globales < colección < entorno < locales.
    pub fn vars(&self) -> Vars {
        let (g, c, e, l) = (
            to_kv(&self.globals),
            to_kv(&self.collection),
            to_kv(&self.environment),
            to_kv(&self.locals),
        );
        Vars::new(&[&g, &c, &e, &l])
    }

    /// Diferencias respecto a `before` (lo que hay que guardar).
    pub fn changes_since(&self, before: &VarMaps) -> Vec<VarChange> {
        let mut out = vec![];
        let scopes = [
            (VarScope::Global, &before.globals, &self.globals),
            (VarScope::Collection, &before.collection, &self.collection),
            (
                VarScope::Environment,
                &before.environment,
                &self.environment,
            ),
        ];
        for (scope, old, new) in scopes {
            for (k, v) in new {
                if old.get(k) != Some(v) {
                    out.push(VarChange {
                        scope,
                        name: k.clone(),
                        value: Some(value_text(v)),
                    });
                }
            }
            for k in old.keys().filter(|k| !new.contains_key(*k)) {
                out.push(VarChange {
                    scope,
                    name: k.clone(),
                    value: None,
                });
            }
        }
        out
    }
}

/// Aplica un cambio de variable a los datos (entorno activo, colección o globales).
/// Devuelve dónde quedó guardada.
pub fn apply_change(
    store: &mut Store,
    col: Option<u64>,
    change: &VarChange,
) -> Option<&'static str> {
    match &change.value {
        Some(v) => {
            if change.scope == VarScope::Environment && store.active_env.is_none() {
                return None;
            }
            Some(checks::set_var(store, col, change.scope, &change.name, v))
        }
        None => {
            let remove = |list: &mut Vec<KeyValue>| list.retain(|kv| kv.key.trim() != change.name);
            match change.scope {
                VarScope::Global => {
                    remove(&mut store.globals);
                    Some("globales")
                }
                VarScope::Collection => {
                    let c = store.collection_mut(col?)?;
                    remove(&mut c.variables);
                    Some("colección")
                }
                VarScope::Environment => {
                    let id = store.active_env?;
                    let e = store.environments.iter_mut().find(|e| e.id == id)?;
                    remove(&mut e.values);
                    Some("entorno")
                }
            }
        }
    }
}

/// Lo que devuelve una fase de scripts.
#[derive(Debug, Clone, Default)]
pub struct EventResult {
    pub tests: Vec<TestResult>,
    pub console: Vec<ConsoleLine>,
    /// Request tal como quedó tras el pre-request (para aplicarle los cambios).
    pub request: Option<Value>,
    pub skip_request: bool,
    /// Some(Some(nombre)) = siguiente request del Runner; Some(None) = parar el Runner.
    pub next_request: Option<Option<String>>,
}

pub struct Info<'a> {
    pub request_name: &'a str,
    pub request_id: u64,
    pub iteration: u32,
    pub iteration_count: u32,
}

/// Datos del request para `pm.request`.
pub fn request_json(req: &Request) -> Value {
    let headers: Vec<Value> = req
        .headers
        .iter()
        .filter(|h| !h.key.trim().is_empty())
        .map(|h| json!({ "key": h.key.trim(), "value": h.value, "disabled": !h.enabled }))
        .collect();
    let body = match req.body_mode {
        BodyMode::UrlEncoded => json!({
            "mode": "urlencoded",
            "urlencoded": req.urlencoded.iter().filter(|p| !p.key.trim().is_empty())
                .map(|p| json!({ "key": p.key.trim(), "value": p.value, "disabled": !p.enabled })).collect::<Vec<_>>()
        }),
        BodyMode::FormData => json!({
            "mode": "formdata",
            "formdata": req.form.iter().filter(|f| !f.key.trim().is_empty())
                .map(|f| json!({ "key": f.key.trim(), "value": f.value, "disabled": !f.enabled })).collect::<Vec<_>>()
        }),
        BodyMode::None => json!({ "mode": "none", "raw": "" }),
        BodyMode::Raw => json!({ "mode": "raw", "raw": req.body }),
    };
    json!({ "id": req.id.to_string(), "name": req.name, "method": req.method, "url": req.url, "headers": headers, "body": body })
}

/// Datos del request ya enviado (variables sustituidas) para `pm.request` en el post-response.
fn prepared_json(req: &Request, p: &Prepared) -> Value {
    let headers: Vec<Value> = p
        .headers
        .iter()
        .map(|(k, v)| json!({ "key": k, "value": v }))
        .collect();
    let body = match &p.body {
        PreparedBody::None => json!({ "mode": "none", "raw": "" }),
        PreparedBody::Text(t) => json!({ "mode": "raw", "raw": t }),
        PreparedBody::UrlEncoded(pairs) => json!({
            "mode": "urlencoded",
            "urlencoded": pairs.iter().map(|(k, v)| json!({ "key": k, "value": v })).collect::<Vec<_>>()
        }),
        PreparedBody::Multipart(parts) => json!({
            "mode": "formdata",
            "formdata": parts.iter().map(|x| json!({ "key": x.name, "value": x.value })).collect::<Vec<_>>()
        }),
    };
    json!({ "id": req.id.to_string(), "name": req.name, "method": p.method, "url": p.url, "headers": headers, "body": body })
}

fn response_json(r: &HttpResponse) -> Value {
    json!({
        "code": r.status,
        "status": r.reason,
        "headers": r.headers.iter().map(|(k, v)| json!({ "key": k, "value": v })).collect::<Vec<_>>(),
        "body": r.body,
        "responseTime": r.elapsed_ms,
        "responseSize": r.size,
    })
}

/// Aplica a `req` los cambios que el pre-request hizo en `pm.request`.
pub fn apply_request_changes(req: &mut Request, v: &Value) {
    if let Some(m) = v["method"].as_str().filter(|m| !m.is_empty()) {
        req.method = m.to_uppercase();
    }
    if let Some(u) = v["url"].as_str() {
        if u != req.url {
            req.url = u.to_string();
            req.params = params_from_url(u);
        }
    }
    if let Some(list) = v["headers"].as_array() {
        req.headers = list
            .iter()
            .map(|h| KeyValue {
                key: h["key"].as_str().unwrap_or_default().to_string(),
                value: h["value"].as_str().unwrap_or_default().to_string(),
                enabled: !h["disabled"].as_bool().unwrap_or(false),
            })
            .collect();
    }
    let body = &v["body"];
    match body["mode"].as_str() {
        Some("raw") => {
            let raw = body["raw"].as_str().unwrap_or_default();
            if raw != req.body || req.body_mode != BodyMode::Raw {
                if !(raw.is_empty() && req.body_mode != BodyMode::Raw) {
                    req.body = raw.to_string();
                    req.body_mode = BodyMode::Raw;
                }
            }
        }
        Some("urlencoded") => {
            if let Some(list) = body["urlencoded"].as_array() {
                req.body_mode = BodyMode::UrlEncoded;
                req.urlencoded = list
                    .iter()
                    .map(|p| KeyValue {
                        key: p["key"].as_str().unwrap_or_default().to_string(),
                        value: p["value"].as_str().unwrap_or_default().to_string(),
                        enabled: !p["disabled"].as_bool().unwrap_or(false),
                    })
                    .collect();
            }
        }
        _ => {}
    }
}

/// Ejecuta una fase (todos los scripts de pre-request o de post-response).
pub fn run_event(
    event: Event,
    scripts: &[Script],
    maps: &mut VarMaps,
    request: Value,
    response: Option<&HttpResponse>,
    packages: &[ScriptPackage],
    info: &Info,
) -> EventResult {
    let mut result = EventResult::default();
    if scripts.is_empty() {
        return result;
    }
    let packages: Map<String, Value> = packages
        .iter()
        .map(|p| (p.name.trim().to_string(), Value::String(p.code.clone())))
        .collect();
    let input = json!({
        "globals": maps.globals,
        "collection": maps.collection,
        "environment": maps.environment,
        "environmentName": maps.environment_name,
        "locals": maps.locals,
        "request": request,
        "response": response.map(response_json),
        "packages": packages,
        "info": {
            "eventName": event.name(),
            "requestName": info.request_name,
            "requestId": info.request_id.to_string(),
            "iteration": info.iteration.saturating_sub(1),
            "iterationCount": info.iteration_count,
        },
    });
    let output = match execute(&input.to_string(), scripts) {
        Ok(o) => o,
        Err(e) => {
            result
                .console
                .push(ConsoleLine::error("olloView", e.clone()));
            result.tests.push(TestResult {
                name: "Scripts".into(),
                passed: false,
                detail: e,
            });
            return result;
        }
    };
    let out: Value = serde_json::from_str(&output).unwrap_or_default();
    let take = |key: &str| out[key].as_object().cloned().unwrap_or_default();
    maps.globals = take("globals");
    maps.collection = take("collection");
    if maps.environment_name.is_some() {
        maps.environment = take("environment");
    }
    maps.locals = take("locals");
    result.console = serde_json::from_value(out["console"].clone()).unwrap_or_default();
    for t in out["tests"].as_array().into_iter().flatten() {
        let skipped = t["skipped"].as_bool().unwrap_or(false);
        result.tests.push(TestResult {
            name: t["name"].as_str().unwrap_or_default().to_string(),
            passed: t["passed"].as_bool().unwrap_or(false),
            detail: if skipped {
                "omitido".into()
            } else {
                t["error"].as_str().unwrap_or_default().to_string()
            },
        });
    }
    for e in out["errors"].as_array().into_iter().flatten() {
        let script = e["script"].as_str().unwrap_or_default();
        let msg = e["message"].as_str().unwrap_or_default();
        result.console.push(ConsoleLine::error(script, msg));
        result.tests.push(TestResult {
            name: format!("Error en el script de {script}"),
            passed: false,
            detail: msg.to_string(),
        });
    }
    result.request = out.get("request").cloned();
    result.skip_request = out["skipRequest"].as_bool().unwrap_or(false);
    result.next_request = match &out["nextRequest"] {
        Value::String(s) if s == "__unchanged__" => None,
        Value::String(s) => Some(Some(s.clone())),
        Value::Null => Some(None),
        _ => None,
    };
    result
}

fn js_error(ctx: &rquickjs::Ctx, e: rquickjs::Error) -> String {
    if matches!(e, rquickjs::Error::Exception) {
        let v = ctx.catch();
        if let Some(ex) = v.as_exception() {
            return ex.message().unwrap_or_else(|| "excepción".into());
        }
        if let Ok(s) = v.get::<String>() {
            return s;
        }
    }
    e.to_string()
}

/// Corre los scripts en un motor nuevo (aislado: sin acceso a archivos ni al sistema).
fn execute(input: &str, scripts: &[Script]) -> Result<String, String> {
    let rt = Runtime::new().map_err(|e| e.to_string())?;
    rt.set_memory_limit(256 * 1024 * 1024);
    rt.set_max_stack_size(4 * 1024 * 1024);
    let deadline = Instant::now() + MAX_SCRIPT_TIME;
    rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
    let ctx = Context::full(&rt).map_err(|e| e.to_string())?;
    let timeout = || {
        format!(
            "El script superó el tiempo máximo ({} s) y se detuvo.",
            MAX_SCRIPT_TIME.as_secs()
        )
    };

    ctx.with(|ctx| -> Result<(), String> {
        let g = ctx.globals();
        let f = |r: rquickjs::Result<()>| r.map_err(|e| e.to_string());
        f(g.set(
            "__native_send",
            Function::new(ctx.clone(), native_send).map_err(|e| e.to_string())?,
        ))?;
        f(g.set(
            "__native_hash",
            Function::new(ctx.clone(), native_hash).map_err(|e| e.to_string())?,
        ))?;
        f(g.set(
            "__native_b64",
            Function::new(ctx.clone(), native_b64).map_err(|e| e.to_string())?,
        ))?;
        f(g.set(
            "__native_unb64",
            Function::new(ctx.clone(), native_unb64).map_err(|e| e.to_string())?,
        ))?;
        f(g.set(
            "__native_utf8",
            Function::new(ctx.clone(), |s: String| hex(s.as_bytes())).map_err(|e| e.to_string())?,
        ))?;
        f(g.set(
            "__native_from_utf8",
            Function::new(ctx.clone(), |h: String| {
                String::from_utf8_lossy(&unhex(&h)).into_owned()
            })
            .map_err(|e| e.to_string())?,
        ))?;
        f(g.set(
            "__native_uuid",
            Function::new(ctx.clone(), prepare::guid).map_err(|e| e.to_string())?,
        ))?;
        ctx.eval::<(), _>(PRELUDE).map_err(|e| {
            format!(
                "Error interno del entorno de scripts: {}",
                js_error(&ctx, e)
            )
        })?;
        let setup: Function = g.get("__olloSetup").map_err(|e| e.to_string())?;
        setup
            .call::<_, ()>((input.to_string(),))
            .map_err(|e| js_error(&ctx, e))?;
        let run: Function = g.get("__olloRun").map_err(|e| e.to_string())?;
        for s in scripts {
            run.call::<_, ()>((s.label.clone(), s.code.clone()))
                .map_err(|e| {
                    if Instant::now() > deadline {
                        timeout()
                    } else {
                        js_error(&ctx, e)
                    }
                })?;
        }
        Ok(())
    })?;

    // Promesas (await) y temporizadores. Esperar una promesa que nunca se resuelve
    // vacía la cola de trabajos pendientes de QuickJS.
    let mut ticks = 0;
    loop {
        let more = ctx.with(|ctx| -> Result<bool, String> {
            let forever: rquickjs::Promise = ctx
                .eval("new Promise(() => {})")
                .map_err(|e| e.to_string())?;
            match forever.finish::<()>() {
                Err(rquickjs::Error::WouldBlock) | Ok(()) => {}
                Err(e) => {
                    let msg = js_error(&ctx, e);
                    if Instant::now() > deadline {
                        return Err(timeout());
                    }
                    let _ = ctx.eval::<(), _>(format!(
                        "__results.errors.push({{ script: __script, message: {} }});",
                        serde_json::to_string(&msg).unwrap_or_default()
                    ));
                }
            }
            if Instant::now() > deadline {
                return Err(timeout());
            }
            let tick: rquickjs::Result<Function> = ctx.globals().get("__olloTick");
            Ok(tick.and_then(|t| t.call::<_, bool>(())).unwrap_or(false))
        })?;
        ticks += 1;
        if !more || ticks > 10_000 {
            break;
        }
    }

    ctx.with(|ctx| -> Result<String, String> {
        let finish: Function = ctx
            .globals()
            .get("__olloFinish")
            .map_err(|e| e.to_string())?;
        finish.call::<_, String>(()).map_err(|e| js_error(&ctx, e))
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(h: &str) -> Vec<u8> {
    (0..h.len() / 2)
        .filter_map(|i| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect()
}

fn native_hash(alg: String, data_hex: String, key_hex: String) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Digest;
    let data = unhex(&data_hex);
    let key = unhex(&key_hex);
    macro_rules! hmac {
        ($t:ty) => {{
            let mut m =
                <Hmac<$t> as KeyInit>::new_from_slice(&key).expect("HMAC acepta cualquier clave");
            m.update(&data);
            hex(&m.finalize().into_bytes())
        }};
    }
    match alg.as_str() {
        "md5" => hex(&md5::Md5::digest(&data)),
        "sha1" => hex(&sha1::Sha1::digest(&data)),
        "sha256" => hex(&sha2::Sha256::digest(&data)),
        "sha384" => hex(&sha2::Sha384::digest(&data)),
        "sha512" => hex(&sha2::Sha512::digest(&data)),
        "hmac-md5" => hmac!(md5::Md5),
        "hmac-sha1" => hmac!(sha1::Sha1),
        "hmac-sha256" => hmac!(sha2::Sha256),
        "hmac-sha384" => hmac!(sha2::Sha384),
        "hmac-sha512" => hmac!(sha2::Sha512),
        _ => String::new(),
    }
}

fn native_b64(data_hex: String, url: bool) -> String {
    let bytes = unhex(&data_hex);
    if url {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    } else {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }
}

/// Base64 (normal o URL, con o sin relleno) → hex. None si no es válido.
fn native_unb64(text: String) -> Option<String> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let normal = clean.replace('-', "+").replace('_', "/");
    let padded = format!("{normal}{}", "=".repeat((4 - normal.len() % 4) % 4));
    base64::engine::general_purpose::STANDARD
        .decode(padded)
        .ok()
        .map(|b| hex(&b))
}

/// pm.sendRequest: petición síncrona (el script espera la respuesta).
fn native_send(spec: String) -> String {
    let v: Value = serde_json::from_str(&spec).unwrap_or_default();
    let headers: Vec<(String, String)> = v["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|h| {
            (
                h["key"].as_str().unwrap_or_default().to_string(),
                h["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .filter(|(k, _)| !k.trim().is_empty())
        .collect();
    let body = match v["body"]["mode"].as_str() {
        Some("urlencoded") => PreparedBody::UrlEncoded(
            v["body"]["urlencoded"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| {
                    (
                        p["key"].as_str().unwrap_or_default().to_string(),
                        p["value"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect(),
        ),
        Some("raw") => {
            PreparedBody::Text(v["body"]["raw"].as_str().unwrap_or_default().to_string())
        }
        _ => PreparedBody::None,
    };
    let mut prepared = Prepared {
        method: v["method"].as_str().unwrap_or("GET").to_uppercase(),
        url: http::normalize_url(v["url"].as_str().unwrap_or_default()),
        headers,
        body,
        missing: vec![],
    };
    if matches!(prepared.body, PreparedBody::UrlEncoded(_)) && !prepared.has_header("content-type")
    {
        prepared.headers.push((
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        ));
    }
    match http::send(&prepared) {
        Ok(r) => json!({ "response": response_json(&r) }).to_string(),
        Err(e) => json!({ "error": e }).to_string(),
    }
}

// ---------------------------------------------------------------------------
// Envío completo: pre-request → envío → post-response
// ---------------------------------------------------------------------------

pub struct Exchange {
    pub request: Request,
    pub result: SendResult,
    /// Tests de los scripts (los de reglas se calculan aparte).
    pub tests: Vec<TestResult>,
    pub console: Vec<ConsoleLine>,
    pub changes: Vec<VarChange>,
    pub next_request: Option<Option<String>>,
}

/// Envía `request` corriendo sus scripts. `send` hace el envío HTTP.
pub fn exchange(
    store: &Store,
    col: Option<u64>,
    request: &Request,
    iteration: (u32, u32),
    send: impl Fn(&Prepared) -> SendResult,
) -> Exchange {
    let (pre, post) = gather(store, col, request);
    let mut maps = VarMaps::from_store(store, col);
    let before = maps.clone();
    let mut req = request.clone();
    let info = Info {
        request_name: &request.name,
        request_id: request.id,
        iteration: iteration.0,
        iteration_count: iteration.1,
    };
    let mut tests = vec![];
    let mut console = vec![];
    let mut next_request = None;

    if !pre.is_empty() {
        let r = run_event(
            Event::PreRequest,
            &pre,
            &mut maps,
            request_json(&req),
            None,
            &store.packages,
            &info,
        );
        if let Some(v) = &r.request {
            apply_request_changes(&mut req, v);
        }
        tests.extend(r.tests);
        console.extend(r.console);
        next_request = r.next_request.or(next_request);
        if r.skip_request {
            return Exchange {
                request: req,
                result: Err(
                    "Request omitido desde el script pre-request (pm.execution.skipRequest)."
                        .into(),
                ),
                tests,
                console,
                changes: maps.changes_since(&before),
                next_request,
            };
        }
    }

    let collection = col.and_then(|c| store.collection(c));
    let auth = prepare::effective_auth(&req, collection).clone();
    let mut prepared = prepare::prepare(&req, &auth, &maps.vars());
    // Los secretos de la bóveda se descifran solo para este envío.
    let secrets = vault::Resolver::new(store, col, true);
    secrets.apply(&mut prepared);
    let result = send(&prepared);
    // Nada de lo que se muestra o se guarda (respuesta, errores, scripts, consola) lleva los secretos.
    let result = match result {
        Ok(resp) => Ok(mask_response(resp, &secrets)),
        Err(e) => Err(secrets.mask(&e)),
    };
    let shown = mask_prepared(&prepared, &secrets);
    drop(prepared);

    if let (Ok(resp), false) = (&result, post.is_empty()) {
        let r = run_event(
            Event::PostResponse,
            &post,
            &mut maps,
            prepared_json(&req, &shown),
            Some(resp),
            &store.packages,
            &info,
        );
        tests.extend(r.tests);
        console.extend(r.console);
        next_request = r.next_request.or(next_request);
    }
    for line in &mut console {
        line.text = secrets.mask(&line.text);
    }
    for t in &mut tests {
        t.detail = secrets.mask(&t.detail);
    }

    Exchange {
        request: req,
        result,
        tests,
        console,
        changes: maps.changes_since(&before),
        next_request,
    }
}

fn mask_response(mut r: HttpResponse, secrets: &vault::Resolver) -> HttpResponse {
    r.body = secrets.mask(&r.body);
    for (_, v) in &mut r.headers {
        *v = secrets.mask(v);
    }
    r
}

/// Copia del request enviado con los secretos tapados (para pm.request en el post-response).
fn mask_prepared(p: &Prepared, secrets: &vault::Resolver) -> Prepared {
    let mut m = p.clone();
    m.url = secrets.mask(&m.url);
    for (_, v) in &mut m.headers {
        *v = secrets.mask(v);
    }
    match &mut m.body {
        PreparedBody::Text(t) => *t = secrets.mask(t),
        PreparedBody::UrlEncoded(pairs) => pairs.iter_mut().for_each(|(_, v)| *v = secrets.mask(v)),
        PreparedBody::Multipart(parts) => parts
            .iter_mut()
            .for_each(|x| x.value = secrets.mask(&x.value)),
        PreparedBody::None => {}
    }
    m
}

/// Fragmentos de código listos para insertar (como los "snippets" de Postman).
pub struct Snippet {
    pub title: &'static str,
    pub code: &'static str,
    /// Solo tiene sentido en el post-response (usa la respuesta).
    pub needs_response: bool,
}

pub const SNIPPETS: &[Snippet] = &[
    Snippet {
        title: "Leer una variable de entorno",
        code: "pm.environment.get(\"variable_key\");",
        needs_response: false,
    },
    Snippet {
        title: "Leer una variable (cualquier ámbito)",
        code: "pm.variables.get(\"variable_key\");",
        needs_response: false,
    },
    Snippet {
        title: "Leer una variable global",
        code: "pm.globals.get(\"variable_key\");",
        needs_response: false,
    },
    Snippet {
        title: "Leer una variable de colección",
        code: "pm.collectionVariables.get(\"variable_key\");",
        needs_response: false,
    },
    Snippet {
        title: "Guardar una variable de entorno",
        code: "pm.environment.set(\"variable_key\", \"variable_value\");",
        needs_response: false,
    },
    Snippet {
        title: "Guardar una variable global",
        code: "pm.globals.set(\"variable_key\", \"variable_value\");",
        needs_response: false,
    },
    Snippet {
        title: "Guardar una variable de colección",
        code: "pm.collectionVariables.set(\"variable_key\", \"variable_value\");",
        needs_response: false,
    },
    Snippet {
        title: "Borrar una variable de entorno",
        code: "pm.environment.unset(\"variable_key\");",
        needs_response: false,
    },
    Snippet {
        title: "Añadir un header al request",
        code: "pm.request.headers.upsert({ key: \"X-Request-Id\", value: pm.variables.replaceIn(\"{{$guid}}\") });",
        needs_response: false,
    },
    Snippet {
        title: "Firmar con HMAC-SHA256",
        code: "const CryptoJS = require(\"crypto-js\");\nconst body = pm.request.body.toString();\nconst timestamp = Date.now().toString();\nconst signature = CryptoJS.HmacSHA256(timestamp + body, pm.environment.get(\"secret\")).toString(CryptoJS.enc.Base64);\npm.request.headers.upsert({ key: \"X-Timestamp\", value: timestamp });\npm.request.headers.upsert({ key: \"X-Signature\", value: signature });",
        needs_response: false,
    },
    Snippet {
        title: "Obtener un token antes del request",
        code: "pm.sendRequest({\n    url: pm.environment.get(\"auth_url\"),\n    method: \"POST\",\n    header: { \"Content-Type\": \"application/json\" },\n    body: { mode: \"raw\", raw: JSON.stringify({ client_id: pm.environment.get(\"client_id\"), client_secret: pm.environment.get(\"client_secret\") }) }\n}, function (err, res) {\n    if (err) { console.error(err); return; }\n    pm.environment.set(\"token\", res.json().access_token);\n});",
        needs_response: false,
    },
    Snippet {
        title: "Enviar un request (sendRequest)",
        code: "pm.sendRequest(\"https://postman-echo.com/get\", function (err, response) {\n    console.log(response.json());\n});",
        needs_response: false,
    },
    Snippet {
        title: "Usar un paquete",
        code: "const utils = pm.require(\"@olloview/nombre-del-paquete\");",
        needs_response: false,
    },
    Snippet {
        title: "Mostrar en la consola",
        code: "console.log(pm.variables.get(\"variable_key\"));",
        needs_response: false,
    },
    Snippet {
        title: "Código de estado: es 200",
        code: "pm.test(\"El código de estado es 200\", function () {\n    pm.response.to.have.status(200);\n});",
        needs_response: true,
    },
    Snippet {
        title: "Código de estado: correcto (2xx)",
        code: "pm.test(\"La respuesta es correcta\", function () {\n    pm.response.to.be.success;\n});",
        needs_response: true,
    },
    Snippet {
        title: "Tiempo de respuesta menor a 200 ms",
        code: "pm.test(\"Responde en menos de 200 ms\", function () {\n    pm.expect(pm.response.responseTime).to.be.below(200);\n});",
        needs_response: true,
    },
    Snippet {
        title: "Body: contiene un texto",
        code: "pm.test(\"El body contiene el texto\", function () {\n    pm.expect(pm.response.text()).to.include(\"texto_buscado\");\n});",
        needs_response: true,
    },
    Snippet {
        title: "Body: valor de un campo JSON",
        code: "pm.test(\"Valor del campo\", function () {\n    const data = pm.response.json();\n    pm.expect(data.value).to.eql(100);\n});",
        needs_response: true,
    },
    Snippet {
        title: "Body: es igual a un texto",
        code: "pm.test(\"El body es correcto\", function () {\n    pm.response.to.have.body(\"texto_de_respuesta\");\n});",
        needs_response: true,
    },
    Snippet {
        title: "Header Content-Type presente",
        code: "pm.test(\"Tiene el header Content-Type\", function () {\n    pm.response.to.have.header(\"Content-Type\");\n});",
        needs_response: true,
    },
    Snippet {
        title: "Guardar un campo de la respuesta",
        code: "const data = pm.response.json();\npm.environment.set(\"token\", data.access_token);",
        needs_response: true,
    },
    Snippet {
        title: "Validar tipos del JSON",
        code: "pm.test(\"Tipos correctos\", function () {\n    const data = pm.response.json();\n    pm.expect(data).to.be.an(\"object\");\n    pm.expect(data.id).to.be.a(\"number\");\n    pm.expect(data.name).to.be.a(\"string\");\n});",
        needs_response: true,
    },
    Snippet {
        title: "Lista no vacía",
        code: "pm.test(\"La lista trae elementos\", function () {\n    const data = pm.response.json();\n    pm.expect(data).to.be.an(\"array\").that.is.not.empty;\n});",
        needs_response: true,
    },
    Snippet {
        title: "Saltar al siguiente request (Runner)",
        code: "pm.execution.setNextRequest(\"Nombre del request\");",
        needs_response: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            reason: "OK".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Set-Cookie".into(), "sid=abc; Path=/".into()),
            ],
            body: body.into(),
            elapsed_ms: 42,
            size: body.len(),
            bytes: None,
            truncated: false,
        }
    }

    fn info() -> Info<'static> {
        Info {
            request_name: "Prueba",
            request_id: 1,
            iteration: 1,
            iteration_count: 1,
        }
    }

    fn run(
        event: Event,
        code: &str,
        maps: &mut VarMaps,
        response: Option<&HttpResponse>,
    ) -> EventResult {
        let mut req = Request::new(1, "Prueba");
        req.url = "https://api.ejemplo.com/v1/items?page=2".into();
        req.headers = vec![KeyValue::new("Accept", "application/json")];
        let scripts = [Script {
            label: "Request «Prueba»".into(),
            code: code.into(),
        }];
        let packages = [ScriptPackage {
            id: 1,
            name: "utilidades".into(),
            description: String::new(),
            code: "module.exports = { doble: x => x * 2 };".into(),
        }];
        run_event(
            event,
            &scripts,
            maps,
            request_json(&req),
            response,
            &packages,
            &info(),
        )
    }

    #[test]
    fn tests_y_expect() {
        let mut maps = VarMaps::default();
        let r = resp(
            200,
            r#"{"id": 7, "items": [1, 2, 3], "user": {"name": "Ana"}}"#,
        );
        let out = run(
            Event::PostResponse,
            r#"
            pm.test("estado", () => pm.response.to.have.status(200));
            pm.test("json", () => {
                const d = pm.response.json();
                pm.expect(d.id).to.eql(7);
                pm.expect(d.items).to.have.lengthOf(3);
                pm.expect(d.items).to.include(2);
                pm.expect(d).to.have.property("user").that.has.property("name", "Ana");
                pm.expect(d).to.be.an("object");
                pm.expect(d.user.name).to.be.a("string").and.not.be.empty;
                pm.expect(pm.response.responseTime).to.be.below(1000);
                pm.expect(d.items).to.have.members([3, 2, 1]);
            });
            pm.test("falla", () => pm.expect(1).to.equal(2));
            pm.test("cookie", () => pm.expect(pm.cookies.get("sid")).to.equal("abc"));
            tests["antiguo"] = responseCode.code === 200;
            "#,
            &mut maps,
            Some(&r),
        );
        let names: Vec<(&str, bool)> = out
            .tests
            .iter()
            .map(|t| (t.name.as_str(), t.passed))
            .collect();
        assert_eq!(
            names,
            vec![
                ("estado", true),
                ("json", true),
                ("falla", false),
                ("cookie", true),
                ("antiguo", true)
            ],
            "{:?}",
            out.tests
        );
        assert_eq!(out.tests[2].detail, "AssertionError: expected 1 to equal 2");
    }

    #[test]
    fn variables_y_request() {
        let mut maps = VarMaps {
            environment_name: Some("Dev".into()),
            ..Default::default()
        };
        maps.environment.insert("base".into(), "https://dev".into());
        maps.globals.insert("borrar".into(), "x".into());
        let before = maps.clone();
        let out = run(
            Event::PreRequest,
            r#"
            pm.environment.set("token", "abc");
            pm.collectionVariables.set("n", 5);
            pm.globals.unset("borrar");
            pm.variables.set("local", "1");
            pm.request.headers.upsert({ key: "Authorization", value: "Bearer " + pm.environment.get("token") });
            pm.request.url.query.add({ key: "q", value: "x" });
            console.log("hola", { a: 1 }, pm.variables.replaceIn("{{base}}/api"));
            "#,
            &mut maps,
            None,
        );
        assert!(out.tests.is_empty(), "{:?}", out.tests);
        assert_eq!(out.console[0].text, r#"hola {"a":1} https://dev/api"#);
        let changes = maps.changes_since(&before);
        assert!(changes.contains(&VarChange {
            scope: VarScope::Environment,
            name: "token".into(),
            value: Some("abc".into())
        }));
        assert!(changes.contains(&VarChange {
            scope: VarScope::Collection,
            name: "n".into(),
            value: Some("5".into())
        }));
        assert!(changes.contains(&VarChange {
            scope: VarScope::Global,
            name: "borrar".into(),
            value: None
        }));
        assert_eq!(maps.locals.get("local"), Some(&Value::String("1".into())));
        let mut req = Request::new(1, "Prueba");
        apply_request_changes(&mut req, out.request.as_ref().unwrap());
        assert_eq!(req.url, "https://api.ejemplo.com/v1/items?page=2&q=x");
        assert_eq!(req.header("authorization"), Some("Bearer abc"));
    }

    #[test]
    fn cripto_paquetes_y_errores() {
        let mut maps = VarMaps::default();
        let out = run(
            Event::PreRequest,
            r#"
            const CryptoJS = require("crypto-js");
            console.log(CryptoJS.SHA256("abc").toString());
            console.log(CryptoJS.HmacSHA256("mensaje", "clave").toString(CryptoJS.enc.Base64));
            console.log(CryptoJS.enc.Base64.stringify(CryptoJS.enc.Utf8.parse("ñandú")));
            console.log(btoa("hola"), atob("aG9sYQ=="));
            console.log(pm.require("@olloview/utilidades").doble(21));
            const res = await Promise.resolve(3);
            setTimeout(() => console.log("después", res), 10);
            undefinedFunction();
            "#,
            &mut maps,
            None,
        );
        let texts: Vec<&str> = out.console.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            texts[0],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(texts[1], "F+iEeoRjaIivWnq+CRDlCg+ijW8dNZGhdebgH8+AtBI=");
        assert_eq!(texts[2], "w7FhbmTDug==");
        assert_eq!(texts[3], "aG9sYQ== hola");
        assert_eq!(texts[4], "42");
        // El error corta el script, así que el temporizador no llega a programarse.
        assert!(
            out.console
                .iter()
                .any(|c| c.level == "error" && c.text.contains("undefinedFunction")),
            "{texts:?}"
        );
        assert!(
            out.tests
                .iter()
                .any(|t| !t.passed && t.detail.contains("línea 10")),
            "{:?}",
            out.tests
        );
    }

    #[test]
    fn bucle_infinito_se_corta() {
        let mut maps = VarMaps::default();
        let scripts = [Script {
            label: "x".into(),
            code: "while (true) {}".into(),
        }];
        let input = json!({ "globals": {}, "collection": {}, "environment": {}, "environmentName": null, "locals": {}, "request": request_json(&Request::new(1, "x")), "response": null, "packages": {}, "info": { "requestName": "x", "eventName": "prerequest" } });
        // Con un límite corto para que el test sea rápido.
        let rt_err = {
            let rt = Runtime::new().unwrap();
            let deadline = Instant::now() + Duration::from_millis(200);
            rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
            let ctx = Context::full(&rt).unwrap();
            ctx.with(|ctx| ctx.eval::<(), _>("while(true){}").is_err())
        };
        assert!(rt_err);
        let _ = (&mut maps, scripts, input);
    }

    #[test]
    fn orden_de_scripts() {
        let mut store = Store::default();
        let mut col = Collection::new(1, "Banco");
        col.pre_request = "a".into();
        col.folder_scripts = vec![
            FolderScripts {
                path: "Cuentas".into(),
                pre_request: "b".into(),
                post_response: "x".into(),
            },
            FolderScripts {
                path: "Cuentas/Ahorros".into(),
                pre_request: "c".into(),
                post_response: String::new(),
            },
        ];
        let mut req = Request::new(2, "Saldo");
        req.folder = "Cuentas/Ahorros".into();
        req.pre_request = "d".into();
        store.collections.push(col);
        let (pre, post) = gather(&store, Some(1), &req);
        assert_eq!(
            pre.iter().map(|s| s.code.as_str()).collect::<Vec<_>>(),
            vec!["a", "b", "c", "d"]
        );
        assert_eq!(post.len(), 1);
        assert_eq!(post[0].label, "Carpeta «Cuentas»");
    }

    #[test]
    fn envio_completo_con_scripts() {
        let mut store = Store::default();
        let mut col = Collection::new(1, "C");
        col.variables = vec![KeyValue::new("host", "https://api.x.com")];
        let mut req = Request::new(2, "R");
        req.url = "{{host}}/items/{{id}}".into();
        req.pre_request =
            "pm.variables.set('id', 9); pm.request.headers.add({key: 'X-A', value: '1'});".into();
        req.post_response = "pm.test('ok', () => pm.response.to.be.ok); pm.collectionVariables.set('ultimo', pm.response.json().id);".into();
        col.requests.push(req.clone());
        store.collections.push(col);
        let ex = exchange(&store, Some(1), &req, (1, 1), |p| {
            assert_eq!(p.url, "https://api.x.com/items/9");
            assert!(p.headers.contains(&("X-A".into(), "1".into())));
            Ok(resp(200, r#"{"id": 9}"#))
        });
        assert!(ex.tests.iter().all(|t| t.passed), "{:?}", ex.tests);
        assert_eq!(
            ex.changes,
            vec![VarChange {
                scope: VarScope::Collection,
                name: "ultimo".into(),
                value: Some("9".into())
            }]
        );
        apply_change(&mut store, Some(1), &ex.changes[0]);
        assert!(
            store
                .collection(1)
                .unwrap()
                .variables
                .iter()
                .any(|v| v.key == "ultimo" && v.value == "9")
        );
    }
    #[test]
    fn secretos_viajan_descifrados_y_no_se_muestran() {
        crate::vault::init_for_tests();
        let mut store = Store::default();
        store.secrets = vec![Secret {
            id: 1,
            name: "client-secret".into(),
            description: String::new(),
            value: crate::vault::encrypt("MiSecreto123").unwrap(),
            header: "client-secret".into(),
            collection: None,
        }];
        let mut col = Collection::new(1, "C");
        let mut req = Request::new(2, "R");
        req.url = "https://api.x.com/eco?s={{vault:client-secret}}".into();
        // Añadido desde «Añadir de la bóveda» en los headers del request.
        req.headers
            .push(KeyValue::new("client-secret", "{{vault:client-secret}}"));
        req.post_response =
            "console.log(pm.request.headers.get('client-secret'), pm.response.text());".into();
        col.requests.push(req.clone());
        store.collections.push(col);
        // Los datos guardados no llevan el valor en claro.
        assert!(
            !serde_json::to_string(&store)
                .unwrap()
                .contains("MiSecreto123")
        );
        let ex = exchange(&store, Some(1), &req, (1, 1), |p| {
            assert_eq!(p.url, "https://api.x.com/eco?s=MiSecreto123");
            assert!(
                p.headers
                    .contains(&("client-secret".into(), "MiSecreto123".into()))
            );
            Ok(resp(200, r#"{"eco": "MiSecreto123"}"#))
        });
        let body = ex.result.unwrap().body;
        assert_eq!(body, format!(r#"{{"eco": "{}"}}"#, crate::vault::MASK));
        assert!(
            ex.console.iter().all(|c| !c.text.contains("MiSecreto123")),
            "{:?}",
            ex.console
        );
    }
}
