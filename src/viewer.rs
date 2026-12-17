// Vistas "Preview" de la respuesta: árbol JSON y HTML simplificado.

use crate::format::{Block, HtmlPreview, palette};
use eframe::egui::{self, RichText, TextWrapMode};
use serde_json::Value;

/// Máximo de hijos que se muestran por nodo (para respuestas enormes).
const MAX_CHILDREN: usize = 500;

/// Árbol JSON plegable. `force_open`: Some(true/false) expande o contrae todo en este frame.
pub fn json_tree(ui: &mut egui::Ui, value: &Value, force_open: Option<bool>) {
    match value {
        Value::Object(_) | Value::Array(_) => children(ui, value, "$", 0, force_open),
        _ => leaf(ui, None, value),
    }
}

fn node(
    ui: &mut egui::Ui,
    key: &str,
    value: &Value,
    path: &str,
    depth: usize,
    force_open: Option<bool>,
) {
    let pal = palette(ui.visuals().dark_mode);
    let summary = match value {
        Value::Object(m) => format!("{key}  {{{}}}", m.len()),
        Value::Array(a) => format!("{key}  [{}]", a.len()),
        _ => return leaf(ui, Some(key), value),
    };
    egui::CollapsingHeader::new(RichText::new(summary).monospace().color(pal.key))
        .id_salt(path)
        .default_open(depth < 2)
        .open(force_open)
        .show(ui, |ui| children(ui, value, path, depth + 1, force_open));
}

fn children(ui: &mut egui::Ui, value: &Value, path: &str, depth: usize, force_open: Option<bool>) {
    let total = match value {
        Value::Object(m) => {
            for (k, v) in m.iter().take(MAX_CHILDREN) {
                node(ui, k, v, &format!("{path}.{k}"), depth, force_open);
            }
            m.len()
        }
        Value::Array(a) => {
            for (i, v) in a.iter().take(MAX_CHILDREN).enumerate() {
                node(
                    ui,
                    &format!("[{i}]"),
                    v,
                    &format!("{path}[{i}]"),
                    depth,
                    force_open,
                );
            }
            a.len()
        }
        _ => 0,
    };
    if total > MAX_CHILDREN {
        ui.weak(format!(
            "… y {} elementos más (usa Pretty o Raw para verlos)",
            total - MAX_CHILDREN
        ));
    }
}

fn leaf(ui: &mut egui::Ui, key: Option<&str>, value: &Value) {
    let pal = palette(ui.visuals().dark_mode);
    let (text, color) = match value {
        Value::String(s) => (format!("\"{s}\""), pal.string),
        Value::Number(n) => (n.to_string(), pal.number),
        Value::Bool(b) => (b.to_string(), pal.keyword),
        _ => ("null".to_string(), pal.keyword),
    };
    ui.horizontal_wrapped(|ui| {
        if let Some(k) = key {
            ui.label(RichText::new(format!("{k}:")).monospace().color(pal.key));
        }
        ui.add(egui::Label::new(RichText::new(text).monospace().color(color)).selectable(true));
    });
}

pub fn html(ui: &mut egui::Ui, preview: &HtmlPreview) {
    if let Some(title) = &preview.title {
        ui.label(RichText::new(title).size(20.0).strong());
        ui.separator();
    }
    if preview.blocks.is_empty() {
        ui.weak("La página no tiene texto visible.");
    }
    for block in &preview.blocks {
        match block {
            Block::Heading(level, text) => {
                ui.add_space(6.0);
                let size = match level {
                    1 => 22.0,
                    2 => 19.0,
                    3 => 17.0,
                    _ => 15.0,
                };
                ui.add(
                    egui::Label::new(RichText::new(text).strong().size(size))
                        .wrap_mode(TextWrapMode::Wrap),
                );
            }
            Block::Para(text) => {
                ui.add(
                    egui::Label::new(text.as_str())
                        .selectable(true)
                        .wrap_mode(TextWrapMode::Wrap),
                );
                ui.add_space(4.0);
            }
            Block::Item(text) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label("  •");
                    ui.add(
                        egui::Label::new(text.as_str())
                            .selectable(true)
                            .wrap_mode(TextWrapMode::Wrap),
                    );
                });
            }
            Block::Pre(text) => {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true));
                });
            }
            Block::Rule => {
                ui.separator();
            }
        }
    }
}
