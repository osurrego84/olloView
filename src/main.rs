// olloView: cliente de APIs escrito en Rust (egui/eframe).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod backup;
mod browser;
mod checks;
mod codegen;
mod curl;
mod format;
mod headers_json;
mod history;
mod http;
mod logo_raster;
mod flow;
mod mock;
mod model;
mod pdf;
mod perf;
mod postman;
mod prepare;
mod runner;
mod script;
mod vault;
mod viewer;

use eframe::egui;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("olloView")
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([800.0, 500.0])
            .with_icon(egui::IconData {
                rgba: logo_raster::rgba(64, true),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    eframe::run_native(
        "olloView",
        options,
        Box::new(|cc| {
            // Para mostrar respuestas que son imágenes (PNG, JPEG, GIF, WebP…).
            egui_extras::install_image_loaders(&cc.egui_ctx);
            Ok(Box::new(app::OlloViewApp::new(cc)))
        }),
    )
}
