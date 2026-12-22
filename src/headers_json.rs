//! Vista JSON de los headers de un request: `{ "Nombre": "valor" }`.
//! Los headers con el check apagado se escriben como una línea comentada (`// "Nombre": "valor",`)
//! y los nombres repetidos se conservan, así que pasar de tabla a JSON y volver no pierde nada.

use crate::format::strip_comments;
use crate::model::KeyValue;
use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;

/// Texto en edición de un request y los headers con los que cuadra.
#[derive(Default)]
pub struct HeadersJson {
    pub text: String,
    /// Por qué el texto no se puede aplicar (mientras tanto quedan los últimos headers válidos).
    pub error: Option<String>,
    synced: Option<Vec<KeyValue>>,
}

impl HeadersJson {
    /// Si los headers cambiaron por fuera (tabla, bóveda…), vuelve a escribir el texto.
    /// Si no, lo deja como está: conserva el formato y lo que esté a medio escribir.
    pub fn sync(&mut self, rows: &[KeyValue]) {
        let rows = filled(rows);
        if self.synced.as_ref() != Some(&rows) {
            self.text = to_text(&rows);
            self.error = None;
            self.synced = Some(rows);
        }
    }

    /// Pasa el texto a `rows` si es válido. Devuelve true si los headers cambiaron.
    pub fn apply(&mut self, rows: &mut Vec<KeyValue>) -> bool {
        match parse(&self.text) {
            Ok(new) => {
                self.error = None;
                let new = filled(&new);
                let changed = new != filled(rows);
                if changed {
                    *rows = new.clone();
                }
                self.synced = Some(new);
                changed
            }
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }
}

fn filled(rows: &[KeyValue]) -> Vec<KeyValue> {
    rows.iter().filter(|r| !r.is_empty()).cloned().collect()
}

pub fn to_text(rows: &[KeyValue]) -> String {
    let quote = |s: &str| Value::from(s).to_string();
    let rows = filled(rows);
    let mut out = String::from("{\n");
    for (i, r) in rows.iter().enumerate() {
        let off = if r.enabled { "" } else { "// " };
        // La coma va también antes de una línea comentada: así basta con quitar el `//`.
        let comma = if i + 1 < rows.len() { "," } else { "" };
        out += &format!("  {off}{}: {}{comma}\n", quote(&r.key), quote(&r.value));
    }
    out + "}"
}

pub fn parse(text: &str) -> Result<Vec<KeyValue>, String> {
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let clean = clean(text);
    // Todo borrado o comentado sin llaves: no hay headers activos.
    let mut rows = if clean.trim().is_empty() { vec![] } else { pairs(&clean).map_err(|e| explain(text, &e))? };

    // Líneas comentadas que son un header: van apagadas, en el lugar donde están escritas.
    let mut off = vec![];
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if let Some(rest) = line.trim().strip_prefix("//") {
            let rest = rest.trim().trim_end_matches(',');
            if let Ok(found) = pairs(&format!("{{{rest}}}")) {
                let before = clean_prefix(&text[..start]).unwrap_or(rows.len());
                off.extend(found.into_iter().map(|r| (before, r)));
            }
        }
        start += line.len();
    }
    for (n, (at, mut row)) in off.into_iter().enumerate() {
        row.enabled = false;
        rows.insert((at + n).min(rows.len()), row);
    }
    Ok(rows)
}

/// Sin comentarios ni comas colgantes (el comentario añadido hace que siempre se limpien).
fn clean(text: &str) -> String {
    strip_comments(&format!("{text}\n//")).unwrap_or_default()
}

/// Cuántos headers activos hay antes de una línea comentada.
fn clean_prefix(prefix: &str) -> Option<usize> {
    let c = clean(prefix);
    if c.trim().is_empty() {
        return Some(0);
    }
    pairs(&format!("{}}}", c.trim_end().trim_end_matches(','))).ok().map(|p| p.len())
}

fn pairs(json: &str) -> Result<Vec<KeyValue>, serde_json::Error> {
    serde_json::from_str::<Pairs>(json).map(|p| p.0)
}

/// Mensaje con la línea del texto original (serde cuenta sin las líneas de solo comentario).
fn explain(text: &str, e: &serde_json::Error) -> String {
    let full = e.to_string();
    let msg = full.split(" at line ").next().unwrap_or(&full);
    let line = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().starts_with("//"))
        .nth(e.line().saturating_sub(1))
        .map_or_else(|| text.lines().count(), |(i, _)| i + 1);
    format!("Línea {line}: {msg}")
}

/// Objeto JSON que conserva el orden y los nombres repetidos.
struct Pairs(Vec<KeyValue>);

impl<'de> Deserialize<'de> for Pairs {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Pairs;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("un objeto { \"Header\": \"valor\" }")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Pairs, A::Error> {
                let mut rows = vec![];
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    let value = match value {
                        Value::String(s) => s,
                        Value::Null => String::new(),
                        Value::Array(_) | Value::Object(_) => {
                            return Err(serde::de::Error::custom(format!("el valor de «{key}» debe ser un texto")));
                        }
                        other => other.to_string(),
                    };
                    rows.push(KeyValue::new(key, value));
                }
                Ok(Pairs(rows))
            }
        }
        d.deserialize_map(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn off(k: &str, v: &str) -> KeyValue {
        KeyValue { enabled: false, ..KeyValue::new(k, v) }
    }

    #[test]
    fn ida_y_vuelta_sin_perder_nada() {
        let on = KeyValue::new;
        for rows in [
            vec![],
            vec![on("Accept", "*/*")],
            vec![off("X-Solo", "1")],
            vec![off("A", "1"), on("B", "https://x.com//y"), off("C", "di \"hola\""), off("D", "a\\b"), on("Cookie", "a=1"), on("Cookie", "b=2"), off("E", "")],
            vec![on("Authorization", "Bearer {{token}}"), on("client-id", "{{vault:id}}"), off("Z", "fin,")],
        ] {
            assert_eq!(parse(&to_text(&rows)).unwrap(), rows, "{}", to_text(&rows));
        }
    }

    #[test]
    fn descomentar_activa_y_se_toleran_comas_y_valores_simples() {
        let text = to_text(&[KeyValue::new("A", "1"), off("B", "2")]).replace("// ", "");
        assert_eq!(parse(&text).unwrap(), vec![KeyValue::new("A", "1"), KeyValue::new("B", "2")]);
        assert_eq!(
            parse("{\"n\": 5, \"b\": true, \"v\": null,\n // una nota\n}").unwrap(),
            vec![KeyValue::new("n", "5"), KeyValue::new("b", "true"), KeyValue::new("v", "")]
        );
        assert_eq!(parse("  ").unwrap(), vec![]);
    }

    #[test]
    fn errores_con_la_linea_original() {
        let e = parse("{\n  // \"X\": \"1\",\n  \"A\": \"1\"\n  \"B\": \"2\"\n}").unwrap_err();
        assert!(e.starts_with("Línea 4:"), "{e}");
        assert!(parse("[1]").unwrap_err().contains("un objeto"));
        assert!(parse("{\"A\": {}}").unwrap_err().contains("«A»"));
    }

    #[test]
    fn el_texto_invalido_no_toca_los_headers() {
        let mut rows = vec![KeyValue::new("A", "1"), KeyValue::empty()];
        let mut j = HeadersJson::default();
        j.sync(&rows);
        j.text = "{ \"A\": ".into();
        assert!(!j.apply(&mut rows));
        assert!(j.error.is_some());
        j.sync(&rows);
        assert_eq!(j.text, "{ \"A\": ", "lo que está a medio escribir se conserva");
        assert_eq!(rows[0].value, "1");

        j.text = "{\"A\":\"2\"}".into();
        assert!(j.apply(&mut rows) && j.error.is_none());
        assert_eq!(rows, vec![KeyValue::new("A", "2")]);
        assert!(!j.apply(&mut rows), "aplicar lo mismo no marca cambios");
        j.sync(&rows);
        assert_eq!(j.text, "{\"A\":\"2\"}", "conserva el formato propio");

        rows[0].enabled = false;
        j.sync(&rows);
        assert_eq!(j.text, "{\n  // \"A\": \"2\"\n}");
    }
}
