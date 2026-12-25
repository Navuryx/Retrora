#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod client;
mod config;
mod models;

fn main() -> eframe::Result<()> {
    let icon = eframe::egui::IconData {
        rgba: include_bytes!("icon_64.rgba").to_vec(),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([860.0, 580.0])
            .with_title("Retrora Admin")
            .with_icon(icon),
        ..Default::default()
    };
    eframe::run_native(
        "Retrora Admin",
        options,
        Box::new(|cc| Ok(Box::new(app::AdminApp::new(&cc.egui_ctx)))),
    )
}
