#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod audio;
mod automix;
mod config;
mod library;
mod ui;
mod video;

use eframe::egui;

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("StagePlay — Console Pro • Live Playback • Tom • LUFS • VH • ASIO")
            .with_inner_size([1340.0, 820.0])
            .with_min_inner_size([1024.0, 660.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "StagePlay",
        native_options,
        Box::new(|cc| Ok(Box::new(ui::RustDjApp::new(cc)))),
    )
}
