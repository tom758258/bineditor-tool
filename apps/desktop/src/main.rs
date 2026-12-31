#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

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

fn window_icon() -> Result<egui::IconData, image::ImageError> {
    let rgba = image::load_from_memory_with_format(
        include_bytes!("../assets/bineditor-icon.png"),
        image::ImageFormat::Png,
    )?
    .resize(256, 256, image::imageops::FilterType::Lanczos3)
    .to_rgba8();
    Ok(egui::IconData {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}
fn main() -> ExitCode {
    let icon = match window_icon() {
        Ok(icon) => icon,
        Err(error) => {
            eprintln!("{TITLE}: icon decoding failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    let layout = layout::Layout::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_icon(icon)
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

#[cfg(test)]
mod icon_tests {
    #[test]
    fn embedded_window_icon_preserves_transparency_and_dimensions() {
        let icon = super::window_icon().unwrap();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        assert_eq!(icon.rgba[3], 0);
        assert!(icon.rgba.as_chunks::<4>().0.iter().any(|px| px[3] == 255));
    }
}
