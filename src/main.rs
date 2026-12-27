#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod audio;
mod automix;
mod config;
mod library;
mod ui;
mod video;

use eframe::egui;

fn load_app_icon() -> egui::IconData {
    egui::IconData {
        rgba: include_bytes!("../assets/rustdj_icon_64.rgba").to_vec(),
        width: 64,
        height: 64,
    }
}

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("RustDJ — Studio Dark • Key Lock • ASIO • HD")
            .with_icon(load_app_icon())
            .with_inner_size([1240.0, 680.0])
            .with_min_inner_size([1024.0, 640.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        "RustDJ",
        native_options,
        Box::new(|cc| Ok(Box::new(ui::RustDjApp::new(cc)))),
    )
}
