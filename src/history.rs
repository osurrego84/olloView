// Historial de solicitudes enviadas (se guarda en datos/historial.json).

use crate::http::{HttpResponse, SendResult};
use crate::model::Request;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Número máximo de entradas que se conservan.
pub const MAX_ENTRIES: usize = 100;
/// Del body de cada respuesta solo se guardan en disco los primeros 256 KB.
pub const MAX_STORED_BODY: usize = 256 * 1024;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HistoryEntry {
    pub id: u64,
    /// Momento del envío (segundos Unix).
    pub timestamp: i64,
    /// Request de la colección de donde salió, si lo hay: (colección, request).
    #[serde(default)]
    pub source: Option<(u64, u64)>,
    pub request: Request,
    #[serde(default)]
    pub response: Option<HttpResponse>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct History {
    #[serde(default)]
    next_id: u64,
    /// La más reciente primero.
    #[serde(default)]
    pub entries: Vec<HistoryEntry>,
}

impl History {
    pub fn load(path: &Path) -> History {
        let Ok(text) = fs::read_to_string(path) else {
            return History::default();
        };
        let mut h: History = serde_json::from_str(&text).unwrap_or_default();
        h.next_id = h
            .next_id
            .max(h.entries.iter().map(|e| e.id).max().unwrap_or(0));
        h
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        // En disco se guarda una copia con los bodies recortados.
        let mut copy = self.clone();
        for e in &mut copy.entries {
            if let Some(r) = &mut e.response {
                if r.body.len() > MAX_STORED_BODY {
                    let mut cut = MAX_STORED_BODY;
                    while !r.body.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    r.body.truncate(cut);
                    r.truncated = true;
                }
            }
        }
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string(&copy).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn push(
        &mut self,
        source: Option<(u64, u64)>,
        request: Request,
        result: SendResult,
    ) -> u64 {
        self.next_id += 1;
        let (response, error) = match result {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        };
        let entry = HistoryEntry {
            id: self.next_id,
            timestamp: chrono::Local::now().timestamp(),
            source,
            request,
            response,
            error,
        };
        self.entries.insert(0, entry);
        self.entries.truncate(MAX_ENTRIES);
        self.next_id
    }

    pub fn get(&self, id: u64) -> Option<&HistoryEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Última respuesta registrada para un request de una colección.
    pub fn latest_for(&self, source: (u64, u64)) -> Option<u64> {
        self.entries
            .iter()
            .find(|e| e.source == Some(source))
            .map(|e| e.id)
    }

    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
    }
}

/// "Hoy", "Ayer" o la fecha, para agrupar el historial por día.
pub fn day_label(timestamp: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(t) = Local.timestamp_opt(timestamp, 0).single() else {
        return String::new();
    };
    let today = Local::now().date_naive();
    let d = t.date_naive();
    if d == today {
        "Hoy".into()
    } else if Some(d) == today.pred_opt() {
        "Ayer".into()
    } else {
        format!("{:02}/{:02}/{}", d.day(), d.month(), d.year())
    }
}

pub fn time_label(timestamp: i64) -> String {
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(timestamp, 0)
        .single()
        .map(|t| t.format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(body: &str) -> HttpResponse {
        HttpResponse {
            status: 200,
            reason: "OK".into(),
            headers: vec![],
            body: body.into(),
            size: body.len(),
            elapsed_ms: 5,
            truncated: false,
            bytes: None,
        }
    }

    #[test]
    fn push_orders_and_caps() {
        let mut h = History::default();
        for i in 0..(MAX_ENTRIES + 5) {
            h.push(Some((1, 2)), Request::new(i as u64, "r"), Ok(resp("x")));
        }
        assert_eq!(h.entries.len(), MAX_ENTRIES);
        assert_eq!(h.entries[0].id, (MAX_ENTRIES + 5) as u64);
        assert_eq!(h.latest_for((1, 2)), Some(h.entries[0].id));
        assert_eq!(h.latest_for((9, 9)), None);
    }

    #[test]
    fn save_truncates_big_bodies_and_reloads() {
        let dir = std::env::temp_dir().join(format!("olloview-test-{}", std::process::id()));
        let path = dir.join("historial.json");
        let mut h = History::default();
        let big = "ñ".repeat(MAX_STORED_BODY); // 2 bytes por carácter
        let id = h.push(None, Request::new(1, "big"), Ok(resp(&big)));
        h.push(None, Request::new(2, "err"), Err("fallo".into()));
        h.save(&path).unwrap();
        // En memoria sigue completo
        assert_eq!(
            h.get(id).unwrap().response.as_ref().unwrap().body.len(),
            big.len()
        );

        let loaded = History::load(&path);
        let r = loaded.get(id).unwrap().response.as_ref().unwrap();
        assert!(r.truncated);
        assert!(r.body.len() <= MAX_STORED_BODY);
        assert_eq!(r.size, big.len());
        assert_eq!(loaded.entries[0].error.as_deref(), Some("fallo"));
        let _ = fs::remove_dir_all(dir);
    }
}
