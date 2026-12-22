// Bóveda de secretos: valores privados (client-id, client-secret, tokens…) que no se muestran
// nunca en la interfaz y se guardan cifrados en disco.
//
// - Cifrado: AES-256-GCM (autenticado). Con clave de 256 bits conserva 128 bits de seguridad
//   frente a un computador cuántico (algoritmo de Grover), el nivel que piden NIST y CNSA 2.0.
// - La clave se genera al azar la primera vez y se guarda en `boveda.clave` protegida con DPAPI
//   de Windows: solo la puede abrir el mismo usuario de Windows.
// - Los secretos se descifran solo al enviar; se usan con {{vault:nombre}} en la URL, los headers,
//   el body o la auth, o se añaden solos como header.

use crate::model::Store;
use crate::prepare::{Prepared, PreparedBody};
use aes_gcm::aead::{Aead, AeadCore, OsRng, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

const PREFIX: &str = "v1:";
/// Datos asociados: atan cada texto cifrado a olloView y a esta versión del formato.
const AAD: &[u8] = b"olloView-boveda-v1";
/// Lo que se muestra en lugar de un secreto.
pub const MASK: &str = "••••••";

static KEY: OnceLock<[u8; 32]> = OnceLock::new();

fn b64() -> base64::engine::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// Carga (o crea) la clave maestra que está junto a los datos. Se llama al arrancar.
pub fn init(data_file: &Path) -> Result<(), String> {
    if KEY.get().is_some() {
        return Ok(());
    }
    let path = data_file.with_file_name("boveda.clave");
    let key = match std::fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.trim();
            let blob = text
                .strip_prefix("dpapi:")
                .ok_or("El archivo boveda.clave no tiene un formato válido.")?;
            let protected = b64()
                .decode(blob)
                .map_err(|e| format!("boveda.clave dañado: {e}"))?;
            let raw = unprotect(&protected)?;
            <[u8; 32]>::try_from(raw.as_slice())
                .map_err(|_| "boveda.clave no contiene una clave de 256 bits.".to_string())?
        }
        Err(_) => {
            let key: [u8; 32] = Aes256Gcm::generate_key(&mut OsRng).into();
            let protected = protect(&key)?;
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            std::fs::write(&path, format!("dpapi:{}", b64().encode(protected)))
                .map_err(|e| format!("No se pudo guardar la clave: {e}"))?;
            key
        }
    };
    let _ = KEY.set(key);
    Ok(())
}

fn key() -> Result<&'static [u8; 32], String> {
    KEY.get()
        .ok_or_else(|| "La bóveda no está disponible (no se pudo abrir boveda.clave).".to_string())
}

pub fn ready() -> bool {
    KEY.get().is_some()
}

/// Cifra un valor: "v1:" + base64(nonce de 96 bits + texto cifrado con su etiqueta).
pub fn encrypt(plain: &str) -> Result<String, String> {
    let cipher = Aes256Gcm::new(key()?.into());
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ct = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plain.as_bytes(),
                aad: AAD,
            },
        )
        .map_err(|_| "No se pudo cifrar el secreto.".to_string())?;
    let mut out = nonce.to_vec();
    out.extend(ct);
    Ok(format!("{PREFIX}{}", b64().encode(out)))
}

pub fn decrypt(enc: &str) -> Result<String, String> {
    let data = enc
        .strip_prefix(PREFIX)
        .ok_or("Formato de secreto desconocido.")?;
    let data = b64()
        .decode(data)
        .map_err(|_| "Secreto dañado.".to_string())?;
    if data.len() < 12 + 16 {
        return Err("Secreto dañado.".into());
    }
    let (nonce, ct) = data.split_at(12);
    let cipher = Aes256Gcm::new(key()?.into());
    let plain = cipher
        .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: AAD })
        .map_err(|_| {
            "No se pudo descifrar (la clave de la bóveda es de otro usuario o equipo).".to_string()
        })?;
    String::from_utf8(plain).map_err(|_| "Secreto dañado.".to_string())
}

// ---------- Contraseña para exportar ----------
//
// Para llevar la bóveda a otro equipo no sirve la clave local (DPAPI): el archivo se cifra con una
// clave derivada de una contraseña con Argon2id, que hace lento y caro probar contraseñas.

const EXPORT_AAD: &[u8] = b"olloView-export-boveda-v1";
pub const MIN_PASSWORD: usize = 8;

/// Texto cifrado con una contraseña, con lo necesario para volver a derivar la clave.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Sealed {
    kdf: String,
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
    salt: String,
    /// base64(nonce + texto cifrado con su etiqueta).
    data: String,
}

impl Sealed {
    fn cipher(&self, password: &str) -> Result<Aes256Gcm, String> {
        let bad = || "El bloque de la bóveda está dañado o es de una versión más nueva de olloView.".to_string();
        // Límites: un archivo manipulado no debe poder agotar la memoria ni colgar la app.
        if self.kdf != "argon2id" || self.memory_kib > 256 * 1024 || self.iterations > 10 || self.parallelism > 4 {
            return Err(bad());
        }
        let salt = b64().decode(&self.salt).map_err(|_| bad())?;
        let params = argon2::Params::new(self.memory_kib, self.iterations, self.parallelism, Some(32)).map_err(|_| bad())?;
        let mut key = [0u8; 32];
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(password.as_bytes(), &salt, &mut key)
            .map_err(|_| bad())?;
        Ok(Aes256Gcm::new(&key.into()))
    }

    pub fn open(&self, password: &str) -> Result<String, String> {
        let cipher = self.cipher(password)?;
        let data = b64().decode(&self.data).unwrap_or_default();
        if data.len() < 12 + 16 {
            return Err("El bloque de la bóveda está dañado.".into());
        }
        let (nonce, ct) = data.split_at(12);
        let plain = cipher
            .decrypt(Nonce::from_slice(nonce), Payload { msg: ct, aad: EXPORT_AAD })
            .map_err(|_| "La contraseña no es correcta.".to_string())?;
        String::from_utf8(plain).map_err(|_| "El bloque de la bóveda está dañado.".to_string())
    }
}

/// Cifra `plain` con una contraseña (sal y nonce nuevos cada vez).
pub fn seal(plain: &str, password: &str) -> Result<Sealed, String> {
    let salt: [u8; 32] = Aes256Gcm::generate_key(&mut OsRng).into();
    let mut sealed = Sealed {
        kdf: "argon2id".into(),
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
        salt: b64().encode(&salt[..16]),
        data: String::new(),
    };
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ct = sealed
        .cipher(password)?
        .encrypt(&nonce, Payload { msg: plain.as_bytes(), aad: EXPORT_AAD })
        .map_err(|_| "No se pudo cifrar la bóveda.".to_string())?;
    let mut out = nonce.to_vec();
    out.extend(ct);
    sealed.data = b64().encode(out);
    Ok(sealed)
}

/// Lo que se guarda para comprobar la contraseña. Nunca la contraseña, y va cifrado además con la
/// clave de este equipo para que no se pueda adivinar a partir del archivo de datos.
pub fn password_check_value(password: &str) -> Result<String, String> {
    let sealed = seal("olloView", password)?;
    encrypt(&serde_json::to_string(&sealed).map_err(|e| e.to_string())?)
}

pub fn check_password(stored: &str, password: &str) -> Result<(), String> {
    let sealed: Sealed = serde_json::from_str(&decrypt(stored)?).map_err(|_| "La contraseña guardada está dañada.".to_string())?;
    sealed.open(password).map(|_| ())
}

/// Valida y configura una contraseña nueva. Si ya había una y la bóveda tiene secretos, exige la
/// actual: si no, cualquiera con la app abierta podría cambiarla y llevarse los valores.
/// Devuelve lo que hay que guardar ("" si no había contraseña y no se escribió ninguna).
pub fn change_password(stored: &str, has_secrets: bool, current: &str, new: &str, repeat: &str) -> Result<String, String> {
    if stored.is_empty() && new.is_empty() && repeat.is_empty() {
        return Ok(String::new());
    }
    if new.chars().count() < MIN_PASSWORD {
        return Err(format!("La contraseña para exportar debe tener al menos {MIN_PASSWORD} caracteres."));
    }
    if new != repeat {
        return Err("Las dos contraseñas no coinciden.".into());
    }
    remove_password(stored, has_secrets, current)?;
    password_check_value(new)
}

/// Comprueba que se puede quitar (o reemplazar) la contraseña configurada.
pub fn remove_password(stored: &str, has_secrets: bool, current: &str) -> Result<(), String> {
    if stored.is_empty() || !has_secrets {
        return Ok(());
    }
    check_password(stored, current).map_err(|e| format!("Contraseña actual: {e}"))
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    const ENTROPY: &[u8] = b"olloView boveda de secretos";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr() as *mut u8,
        }
    }

    pub fn run(data: &[u8], protect: bool) -> Result<Vec<u8>, String> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: los punteros apuntan a datos vivos durante la llamada; `out` lo reserva Windows
        // y se libera con LocalFree después de copiarlo.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    std::ptr::null(),
                    &entropy,
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    std::ptr::null_mut(),
                    &entropy,
                    std::ptr::null(),
                    std::ptr::null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            }
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(if protect {
                "Windows no pudo proteger la clave de la bóveda.".into()
            } else {
                "No se pudo abrir la clave de la bóveda: se creó con otro usuario de Windows o en otro equipo.".into()
            });
        }
        // SAFETY: Windows devolvió `cbData` bytes válidos en `pbData`.
        let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        Ok(bytes)
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi::run(data, true)
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    dpapi::run(data, false)
}

// Fuera de Windows no hay DPAPI: la clave queda en el archivo (protegido solo por los permisos).
#[cfg(not(windows))]
fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

/// Nombre válido para un secreto: letras, números, guiones, puntos y guion bajo.
pub fn clean_name(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect()
}

/// Headers que suelen llevar datos privados.
pub fn looks_private(header: &str) -> bool {
    let h = header.to_ascii_lowercase().replace('_', "-");
    [
        "secret",
        "client-id",
        "clientid",
        "api-key",
        "apikey",
        "x-api-key",
        "token",
        "password",
        "passwd",
        "authorization",
        "private",
        "key",
    ]
    .iter()
    .any(|w| h.contains(w))
}

/// ¿Es un nombre de header HTTP válido? (letras, números y !#$%&'*+-.^_`|~, sin espacios).
pub fn valid_header_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Una credencial de la bóveda que usa un request (para mostrarla como «Credencial cargada»).
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    pub name: String,
    /// Header en el que viaja (si va en un header).
    pub header: Option<String>,
    /// Por qué NO se enviará (secreto inexistente, nombre de header inválido, bóveda sin clave…).
    pub problem: Option<String>,
}

/// Credenciales que lleva un request ya preparado con `Resolver::new(.., reveal = false)`:
/// busca los marcadores {{vault:nombre}} y los secretos de la colección con header inválido.
pub fn loaded(store: &Store, _col: Option<u64>, p: &Prepared) -> Vec<Loaded> {
    let mut out: Vec<Loaded> = vec![];
    let mut add = |text: &str, header: Option<&str>| {
        let mut rest = text;
        while let Some(i) = rest.find("{{vault:") {
            let after = &rest[i + 8..];
            let Some(end) = after.find("}}") else { break };
            let name = after[..end].trim().to_string();
            rest = &after[end + 2..];
            if out.iter().any(|l| l.name == name) {
                continue;
            }
            let problem = match store.secrets.iter().find(|s| s.name == name) {
                None => Some("no existe en la bóveda".to_string()),
                Some(_) if !ready() => Some("la bóveda no tiene la clave de cifrado".to_string()),
                Some(_) => None,
            };
            out.push(Loaded {
                name,
                header: header.map(|h| h.to_string()),
                problem,
            });
        }
    };
    add(&p.url, None);
    for (k, v) in &p.headers {
        add(v, Some(k));
        add(k, None);
    }
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Text(t) => add(t, None),
        PreparedBody::UrlEncoded(pairs) => pairs.iter().for_each(|(k, v)| {
            add(k, None);
            add(v, None);
        }),
        PreparedBody::Multipart(parts) => parts
            .iter()
            .filter(|x| !x.is_file)
            .for_each(|x| add(&x.value, None)),
    }
    out
}

/// Aplica los secretos a un request preparado: sustituye {{vault:nombre}} donde el request lo use
/// (URL, headers, body, auth). Nada se añade solo: cada request elige sus credenciales.
/// Con `reveal = false` deja los marcadores (para generar código o mostrar).
#[derive(Clone, Default)]
pub struct Resolver {
    values: HashMap<String, Result<String, String>>,
    reveal: bool,
}

impl Resolver {
    pub fn new(store: &Store, _col: Option<u64>, reveal: bool) -> Self {
        let values = if reveal {
            store
                .secrets
                .iter()
                .map(|s| (s.name.clone(), decrypt(&s.value)))
                .collect()
        } else {
            store
                .secrets
                .iter()
                .map(|s| (s.name.clone(), Ok(format!("{{{{vault:{}}}}}", s.name))))
                .collect()
        };
        Self { values, reveal }
    }

    fn replace(&self, text: &str, missing: &mut Vec<String>) -> String {
        if !text.contains("{{vault:") {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find("{{vault:") {
            out.push_str(&rest[..i]);
            let after = &rest[i + 8..];
            let Some(end) = after.find("}}") else {
                out.push_str(&rest[i..]);
                rest = "";
                break;
            };
            let name = after[..end].trim();
            match self.values.get(name) {
                Some(Ok(v)) => out.push_str(v),
                other => {
                    let why = match other {
                        Some(Err(e)) => format!("vault:{name} ({e})"),
                        _ => format!("vault:{name} (no existe en la bóveda)"),
                    };
                    if !missing.contains(&why) {
                        missing.push(why);
                    }
                    out.push_str(&rest[i..i + 8 + end + 2]);
                }
            }
            rest = &after[end + 2..];
        }
        out.push_str(rest);
        out
    }

    pub fn apply(&self, p: &mut Prepared) {
        let mut missing = std::mem::take(&mut p.missing);
        p.url = self.replace(&p.url, &mut missing);
        for (k, v) in &mut p.headers {
            *k = self.replace(k, &mut missing);
            *v = self.replace(v, &mut missing);
        }
        match &mut p.body {
            PreparedBody::None => {}
            PreparedBody::Text(t) => *t = self.replace(t, &mut missing),
            PreparedBody::UrlEncoded(pairs) => {
                for (k, v) in pairs {
                    *k = self.replace(k, &mut missing);
                    *v = self.replace(v, &mut missing);
                }
            }
            PreparedBody::Multipart(parts) => {
                for part in parts.iter_mut().filter(|x| !x.is_file) {
                    part.value = self.replace(&part.value, &mut missing);
                }
            }
        }
        p.missing = missing;
    }

    /// Oculta los valores de los secretos en un texto (respuestas que los devuelven, errores, consola…).
    pub fn mask(&self, text: &str) -> String {
        if !self.reveal {
            return text.to_string();
        }
        let mut out = text.to_string();
        for v in self
            .values
            .values()
            .flatten()
            .filter(|v| v.chars().count() >= 4)
        {
            if out.contains(v.as_str()) {
                out = out.replace(v.as_str(), MASK);
            }
        }
        out
    }
}

#[cfg(test)]
pub fn init_for_tests() {
    let _ = KEY.set([7u8; 32]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    fn store() -> Store {
        init_for_tests();
        let mut s = Store::default();
        s.secrets = vec![
            Secret {
                id: 1,
                name: "client-id".into(),
                description: String::new(),
                value: encrypt("abc-123").unwrap(),
                header: "client-id".into(),
                collection: None,
            },
            Secret {
                id: 2,
                name: "client-secret".into(),
                description: String::new(),
                value: encrypt("s3cr3t!").unwrap(),
                header: String::new(),
                collection: None,
            },
            Secret {
                id: 3,
                name: "solo-c9".into(),
                description: String::new(),
                value: encrypt("zzz9").unwrap(),
                header: "X-C9".into(),
                collection: Some(9),
            },
        ];
        s
    }

    #[test]
    fn cifra_y_descifra() {
        init_for_tests();
        let a = encrypt("valor secreto ñ").unwrap();
        let b = encrypt("valor secreto ñ").unwrap();
        assert!(
            a.starts_with("v1:") && a != b,
            "cada cifrado usa un nonce nuevo"
        );
        assert!(!a.contains("valor"));
        assert_eq!(decrypt(&a).unwrap(), "valor secreto ñ");
        // Alterar un byte hace fallar la etiqueta de autenticación.
        let mut raw = b64().decode(&a[3..]).unwrap();
        raw[20] ^= 1;
        assert!(decrypt(&format!("v1:{}", b64().encode(raw))).is_err());
    }

    #[test]
    fn contrasena_para_exportar() {
        init_for_tests();
        let a = seal("hola ñ", "clave-larga").unwrap();
        assert_ne!(a, seal("hola ñ", "clave-larga").unwrap(), "sal y nonce nuevos");
        assert_eq!(a.open("clave-larga").unwrap(), "hola ñ");
        assert!(a.open("clave-largA").unwrap_err().contains("no es correcta"));
        // Parámetros abusivos de un archivo manipulado: se rechazan sin intentar derivar.
        assert!(Sealed { memory_kib: u32::MAX, ..a.clone() }.open("clave-larga").is_err());
        assert!(Sealed { data: "AAAA".into(), ..a }.open("clave-larga").is_err());

        assert_eq!(change_password("", true, "", "", "").unwrap(), "");
        assert!(change_password("", true, "", "corta", "corta").is_err());
        assert!(change_password("", true, "", "clave-larga", "otra-clave").is_err());
        let stored = change_password("", true, "", "clave-larga", "clave-larga").unwrap();
        assert!(!stored.contains("clave-larga") && !stored.contains("argon2"));
        assert!(check_password(&stored, "clave-larga").is_ok() && check_password(&stored, "nope").is_err());
        // Cambiarla o quitarla pide la actual, salvo que la bóveda esté vacía.
        assert!(change_password(&stored, true, "mal", "nueva-clave", "nueva-clave").is_err());
        assert!(change_password(&stored, true, "clave-larga", "nueva-clave", "nueva-clave").is_ok());
        assert!(remove_password(&stored, true, "").is_err());
        assert!(remove_password(&stored, false, "").is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_protege_la_clave() {
        let key = [42u8; 32];
        let blob = protect(&key).unwrap();
        assert!(
            !blob.windows(32).any(|w| w == key),
            "la clave no queda en claro"
        );
        assert_eq!(unprotect(&blob).unwrap(), key);
        let mut bad = blob.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1;
        assert!(unprotect(&bad).is_err());
    }

    #[test]
    fn nada_se_anade_solo() {
        init_for_tests();
        assert!(valid_header_name("client-id"));
        assert!(!valid_header_name("{ \"token\": \"x\" }"));
        assert!(!valid_header_name("client id"));
        let mut store = Store::default();
        store.secrets.push(Secret {
            id: 1,
            name: "malo".into(),
            description: String::new(),
            value: encrypt("xyz1").unwrap(),
            header: "{ \"a\": 1 }".into(),
            collection: None,
        });
        let mut p = Prepared {
            method: "GET".into(),
            url: "https://x.test/a".into(),
            headers: vec![],
            body: PreparedBody::None,
            missing: vec![],
        };
        Resolver::new(&store, None, true).apply(&mut p);
        assert!(
            p.headers.is_empty(),
            "la bóveda no añade headers por su cuenta"
        );
        assert!(p.missing.is_empty());
    }

    #[test]
    fn credenciales_cargadas_y_enviadas() {
        init_for_tests();
        let mut store = Store::default();
        let secret = |id, name: &str, header: &str| Secret {
            id,
            name: name.into(),
            description: String::new(),
            value: encrypt("valor-secreto-1").unwrap(),
            header: header.into(),
            collection: None,
        };
        store.secrets.push(secret(1, "cid", "client-id"));
        store.secrets.push(secret(2, "malo", "con espacio"));
        let base = || Prepared {
            method: "GET".into(),
            url: "https://x.test/a?k={{vault:clave}}".into(),
            headers: vec![("X-Otro".into(), "{{vault:cid}}".into())],
            body: PreparedBody::None,
            missing: vec![],
        };
        // Lo que se muestra: marcadores y la lista de credenciales cargadas.
        let mut shown = base();
        Resolver::new(&store, None, false).apply(&mut shown);
        let l = loaded(&store, None, &shown);
        assert_eq!(l.len(), 2, "{l:?}");
        assert_eq!(
            l[0],
            Loaded {
                name: "clave".into(),
                header: None,
                problem: Some("no existe en la bóveda".into())
            }
        );
        assert_eq!(
            l[1],
            Loaded {
                name: "cid".into(),
                header: Some("X-Otro".into()),
                problem: None
            }
        );
        // Lo que se envía: descifrado solo donde el request lo pide.
        let mut sent = base();
        Resolver::new(&store, None, true).apply(&mut sent);
        assert!(
            sent.headers
                .contains(&("X-Otro".into(), "valor-secreto-1".into()))
        );
        assert_eq!(sent.headers.len(), 1, "{:?}", sent.headers);
    }

    #[test]
    fn nombres_y_headers_privados() {
        assert_eq!(clean_name(" client secret "), "client-secret");
        assert!(
            looks_private("Client-Secret")
                && looks_private("client_id")
                && looks_private("X-API-Key")
        );
        assert!(!looks_private("Content-Type") && !looks_private("Accept"));
    }

    #[test]
    fn aplica_y_oculta() {
        let s = store();
        let mut p = Prepared {
            method: "POST".into(),
            url: "https://x.com/?k={{vault:client-secret}}".into(),
            headers: vec![(
                "Authorization".into(),
                "Basic {{vault:client-secret}}".into(),
            )],
            body: PreparedBody::Text("{\"s\":\"{{vault:no-existe}}\"}".into()),
            missing: vec![],
        };
        let r = Resolver::new(&s, Some(1), true);
        r.apply(&mut p);
        assert_eq!(p.url, "https://x.com/?k=s3cr3t!");
        assert_eq!(
            p.headers,
            vec![("Authorization".into(), "Basic s3cr3t!".into())]
        );
        assert_eq!(
            p.missing,
            vec!["vault:no-existe (no existe en la bóveda)".to_string()]
        );
        assert_eq!(
            r.mask("eco: abc-123 y s3cr3t!"),
            format!("eco: {MASK} y {MASK}")
        );

        // Sin revelar (código generado): quedan los marcadores.
        let mut q = Prepared {
            method: "GET".into(),
            url: "u".into(),
            headers: vec![],
            body: PreparedBody::None,
            missing: vec![],
        };
        q.headers.push(("client-id".into(), "{{vault:client-id}}".into()));
        Resolver::new(&s, Some(9), false).apply(&mut q);
        assert_eq!(
            q.headers,
            vec![("client-id".into(), "{{vault:client-id}}".into())]
        );
    }
}
