use eframe::egui;
use std::process::ExitCode;
#[macro_use]
mod i18n;
mod app;
mod compare_grid;
mod grid;
mod layout;
#[cfg(target_os = "linux")]
mod linux_theme;
mod model;
mod workspace;
use app::App;
const TITLE: &str = "BinEditor Tool";
const APP_ID: &str = "io.github.tom758258.bineditor-tool";

fn main() -> ExitCode {
    let layout = layout::Layout::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_inner_size([
                layout.state.width.min(1920.),
                layout.state.height.min(1080.),
            ]),
        renderer: eframe::Renderer::Wgpu,
        // Keep repeat and read errors observable for grid shortcuts.
        clipboard_shortcuts: false,
        persist_window: false,
        system_font_fallback: true,
        ..Default::default()
    };

    match eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, layout)))),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let stage = match &error {
                eframe::Error::Winit(_) | eframe::Error::WinitEventLoop(_) => {
                    "native window/display initialization"
                }
                eframe::Error::Wgpu(_) => "WGPU initialization/rendering",
                eframe::Error::AppCreation(_) => "application initialization",
            };
            eprintln!("{TITLE}: {stage} failed: {error}");
            ExitCode::FAILURE
        }
    }
}
