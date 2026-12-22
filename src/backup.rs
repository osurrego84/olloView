//! Exportar e importar todo olloView (ajustes, colecciones, entornos, globales, paquetes,
//! mocks y flujos; nunca el historial) para llevarlo a otro equipo o a otra versión.
//!
//! Los secretos de la bóveda están cifrados con una clave de este equipo (DPAPI) y en otro no se
//! podrían leer: solo se exportan si la bóveda tiene contraseña, vueltos a cifrar con ella.
//! Al importar se suman a los de este equipo.

use crate::model::{Secret, Store, lenient};
use crate::vault;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FORMAT: &str = "olloview-export";

/// Ajustes de la app que viajan en la exportación.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ExportSettings {
    #[serde(default = "dark")]
    pub dark: bool,
}

fn dark() -> bool {
    true
}

/// Un secreto descifrado: solo existe en memoria, entre el bloque cifrado y la bóveda.
#[derive(Serialize, Deserialize)]
struct PlainSecret {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    header: String,
    #[serde(default)]
    collection: Option<u64>,
    value: String,
}

/// Secretos de una exportación, ya cifrados con la clave de este equipo.
pub struct Unlocked {
    secrets: Vec<Secret>,
    /// Comprobante de la contraseña usada, para configurarla si este equipo no tenía.
    pub password: String,
}

pub struct Imported {
    pub store: Store,
    pub settings: Option<ExportSettings>,
    /// Versión de olloView que lo exportó (si se sabe).
    pub from_version: Option<String>,
    /// Lo que se reparó o se dejó por defecto.
    pub repairs: Vec<String>,
    /// Secretos que venían en el archivo y no se importaron.
    pub dropped_secrets: usize,
    /// Bóveda cifrada con contraseña, si el archivo la trae.
    pub vault: Option<vault::Sealed>,
    /// La bóveda del archivo, una vez abierta con `unlock`.
    pub unlocked: Option<Unlocked>,
}

impl Imported {
    /// Abre la bóveda del archivo con su contraseña y la cifra con la clave de este equipo.
    pub fn unlock(&mut self, password: &str) -> Result<(), String> {
        let Some(sealed) = &self.vault else { return Ok(()) };
        let plain: Vec<PlainSecret> = serde_json::from_str(&sealed.open(password)?).map_err(|e| format!("La bóveda del archivo no se entiende: {e}"))?;
        let secrets = plain
            .into_iter()
            .map(|p| Ok(Secret { id: 0, name: vault::clean_name(&p.name), description: p.description, value: vault::encrypt(&p.value)?, header: p.header, collection: p.collection }))
            .collect::<Result<Vec<_>, String>>()?;
        self.unlocked = Some(Unlocked { secrets, password: vault::password_check_value(password)? });
        Ok(())
    }
}

/// Suma los secretos importados a los de este equipo; con el mismo nombre queda el importado.
/// Devuelve cuántos se añadieron y cuántos se reemplazaron.
pub fn merge_secrets(current: &mut Vec<Secret>, unlocked: Unlocked) -> (usize, usize) {
    let (mut added, mut replaced) = (0, 0);
    for mut s in unlocked.secrets {
        if let Some(old) = current.iter_mut().find(|o| o.name == s.name) {
            s.id = old.id;
            *old = s;
            replaced += 1;
        } else {
            s.id = current.iter().map(|o| o.id).max().unwrap_or(0) + 1;
            current.push(s);
            added += 1;
        }
    }
    (added, replaced)
}

/// Texto JSON con todo lo exportable. Con `password` incluye la bóveda cifrada con ella; si algún
/// secreto no se puede leer, falla en vez de dejarlo fuera en silencio.
pub fn export(store: &Store, settings: &ExportSettings, password: Option<&str>) -> Result<String, String> {
    let mut data = store.clone();
    data.secrets.clear();
    data.vault_password.clear();
    let sealed = match password {
        None => None,
        Some(pw) => {
            let plain = store
                .secrets
                .iter()
                .map(|s| {
                    let value = vault::decrypt(&s.value).map_err(|e| format!("Secreto «{}»: {e}", s.name))?;
                    Ok(PlainSecret { name: s.name.clone(), description: s.description.clone(), header: s.header.clone(), collection: s.collection, value })
                })
                .collect::<Result<Vec<_>, String>>()?;
            Some(vault::seal(&serde_json::to_string(&plain).map_err(|e| e.to_string())?, pw)?)
        }
    };
    let mut value = json!({
        "format": FORMAT,
        "format_version": 1,
        "app_version": env!("CARGO_PKG_VERSION"),
        "exported_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "settings": settings,
        "data": data,
    });
    if let Some(s) = sealed {
        value["vault"] = serde_json::to_value(s).map_err(|e| e.to_string())?;
    }
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}

/// Lee una exportación (o directamente un colecciones.json) reparando lo que no encaje.
pub fn import(text: &str) -> Result<Imported, String> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("El archivo no es JSON válido: {e}"))?;
    let vault_block = value.get("vault").filter(|v| !v.is_null()).cloned();
    let (data, settings, from_version) = if value.get("format").and_then(Value::as_str) == Some(FORMAT) {
        let settings = value.get("settings").cloned().map(|s| lenient::<ExportSettings>(s).map(|(s, _)| s).unwrap_or(ExportSettings { dark: true }));
        let version = value.get("app_version").and_then(Value::as_str).map(str::to_string);
        (value.get("data").cloned().unwrap_or(Value::Null), settings, version)
    } else if value.get("collections").is_some() || value.get("flows").is_some() || value.get("environments").is_some() {
        (value, None, None)
    } else {
        return Err("El archivo no es una exportación de olloView.".into());
    };
    if !data.is_object() {
        return Err("La exportación no tiene datos.".into());
    }
    let (mut store, mut repairs) = lenient::<Store>(data)?;
    let dropped_secrets = store.secrets.len();
    store.secrets.clear();
    store.vault_password.clear();
    store.fix_ids();
    let vault = vault_block.and_then(|v| serde_json::from_value(v).map_err(|e| repairs.push(format!("bóveda: {e}"))).ok());
    Ok(Imported { store, settings, from_version, repairs, dropped_secrets, vault, unlocked: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    #[test]
    fn exporta_e_importa_sin_secretos_ni_historial() {
        let mut store = Store::default();
        let id = store.new_id();
        store.collections.push(Collection::new(id, "API"));
        let fid = store.new_id();
        let mut f = Flow::new(fid, "Pagos");
        f.folder = "Banco".into();
        store.flows.push(f);
        store.secrets.push(Secret { id: 99, name: "clave".into(), description: String::new(), value: "cifrado".into(), header: String::new(), collection: None });
        let text = export(&store, &ExportSettings { dark: false }, None).unwrap();
        assert!(!text.contains("cifrado"));
        let imp = import(&text).unwrap();
        assert!(imp.vault.is_none());
        assert_eq!(imp.store.collections[0].name, "API");
        assert_eq!(imp.store.flows[0].folder, "Banco");
        assert_eq!(imp.settings, Some(ExportSettings { dark: false }));
        assert!(imp.repairs.is_empty(), "{:?}", imp.repairs);
        assert_eq!(imp.from_version.as_deref(), Some(env!("CARGO_PKG_VERSION")));

        // Un archivo de otra versión con un ajuste y un flujo dañados se repara.
        let old = text.replace("\"dark\": false", "\"dark\": \"no\"").replace("\"stop_on_error\": true", "\"stop_on_error\": 3");
        let imp = import(&old).unwrap();
        assert_eq!(imp.settings, Some(ExportSettings { dark: true }));
        assert!(imp.store.flows[0].stop_on_error);
        assert_eq!(imp.repairs.len(), 1);
        assert!(import("{\"hola\": 1}").is_err());
    }

    #[test]
    fn exporta_e_importa_la_boveda_con_contrasena() {
        vault::init_for_tests();
        let secret = |id, name: &str, value: &str| Secret { id, name: name.into(), description: "d".into(), value: vault::encrypt(value).unwrap(), header: "X-K".into(), collection: Some(4) };
        let mut store = Store::default();
        store.secrets = vec![secret(1, "token", "valor-ñ-1"), secret(2, "otro", "valor-2")];
        store.vault_password = vault::password_check_value("clave-larga").unwrap();
        let settings = ExportSettings { dark: true };
        let text = export(&store, &settings, Some("clave-larga")).unwrap();
        for private in ["valor-ñ-1", "valor-2", "clave-larga", "\"token\"", "vault_password", store.secrets[0].value.as_str()] {
            assert!(!text.contains(private), "{private}");
        }

        let mut imp = import(&text).unwrap();
        assert!(imp.unlock("equivocada").is_err() && imp.unlocked.is_none());
        imp.unlock("clave-larga").unwrap();
        let unlocked = imp.unlocked.unwrap();
        assert!(vault::check_password(&unlocked.password, "clave-larga").is_ok());
        // Se conservan los de este equipo; con el mismo nombre gana el importado.
        let mut here = vec![secret(7, "otro", "viejo"), secret(8, "local", "mio")];
        assert_eq!(merge_secrets(&mut here, unlocked), (1, 1));
        let got: Vec<_> = here.iter().map(|s| (s.id, s.name.as_str(), vault::decrypt(&s.value).unwrap())).collect();
        assert_eq!(got, vec![(7, "otro", "valor-2".to_string()), (8, "local", "mio".into()), (9, "token", "valor-ñ-1".into())]);
        assert_eq!((here[2].header.as_str(), here[2].collection), ("X-K", Some(4)));

        // Un secreto ilegible hace fallar la exportación; un bloque dañado no impide importar el resto.
        store.secrets[0].value = "v1:AAAA".into();
        assert!(export(&store, &settings, Some("clave-larga")).unwrap_err().contains("token"));
        let imp = import(&text.replace("\"kdf\"", "\"kdx\"")).unwrap();
        assert!(imp.vault.is_none() && imp.repairs.len() == 1);
    }
}
