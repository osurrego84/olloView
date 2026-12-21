//! Exportar e importar todo olloView (ajustes, colecciones, entornos, globales, paquetes,
//! mocks y flujos; nunca el historial) para llevarlo a otro equipo o a otra versión.
//!
//! Los secretos de la bóveda no se exportan: están cifrados con una clave de este equipo
//! (DPAPI) y en otro no se podrían leer. Al importar se conservan los de este equipo.

use crate::model::{Store, lenient};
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

pub struct Imported {
    pub store: Store,
    pub settings: Option<ExportSettings>,
    /// Versión de olloView que lo exportó (si se sabe).
    pub from_version: Option<String>,
    /// Lo que se reparó o se dejó por defecto.
    pub repairs: Vec<String>,
    /// Secretos que venían en el archivo y no se importaron.
    pub dropped_secrets: usize,
}

/// Texto JSON con todo lo exportable.
pub fn export(store: &Store, settings: &ExportSettings) -> String {
    let mut data = store.clone();
    data.secrets.clear();
    let value = json!({
        "format": FORMAT,
        "format_version": 1,
        "app_version": env!("CARGO_PKG_VERSION"),
        "exported_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "settings": settings,
        "data": data,
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

/// Lee una exportación (o directamente un colecciones.json) reparando lo que no encaje.
pub fn import(text: &str) -> Result<Imported, String> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("El archivo no es JSON válido: {e}"))?;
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
    let (mut store, repairs) = lenient::<Store>(data)?;
    let dropped_secrets = store.secrets.len();
    store.secrets.clear();
    store.fix_ids();
    Ok(Imported { store, settings, from_version, repairs, dropped_secrets })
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
        let text = export(&store, &ExportSettings { dark: false });
        assert!(!text.contains("cifrado"));
        let imp = import(&text).unwrap();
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
}
