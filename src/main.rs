#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod audio;
mod automix;
mod config;
mod library;
mod ui;

use eframe::egui;

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustDJ — Leve • Key Lock • ASIO")
            .with_inner_size([1240.0, 740.0])
            .with_min_inner_size([980.0, 620.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "RustDJ",
        native_options,
        Box::new(|cc| Ok(Box::new(ui::RustDjApp::new(cc)))),
    )
}
