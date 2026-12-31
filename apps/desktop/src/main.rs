#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use eframe::egui;
use std::{cell::Cell, process::ExitCode, rc::Rc};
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
use i18n::Lang;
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
#[derive(Clone, Copy)]
enum Failure {
    Icon,
    Window,
    Graphics,
    Application,
}

impl Failure {
    fn message(self, lang: Lang) -> &'static str {
        match self {
            Self::Icon => lang.text(
                "無法讀取程式圖示。請重新完整解壓縮 ZIP 檔。",
                "Cannot decode the application icon. Extract the entire ZIP again.",
            ),
            Self::Window => lang.text(
                "無法建立或維持視窗（Winit）。請確認 Windows 桌面工作階段可用。",
                "Window or event loop failure (Winit). Check that your Windows desktop session is available.",
            ),
            Self::Graphics => lang.text(
                "圖形顯示失敗（WGPU）。請檢查顯示驅動程式是否可用。",
                "Graphics failure (WGPU). Check that a compatible display driver is available.",
            ),
            Self::Application => lang.text(
                "無法建立編輯器。請從完整解壓縮的資料夾重新開啟程式。",
                "Cannot initialize the editor. Reopen it from the fully extracted folder.",
            ),
        }
    }
}

fn finish(result: Result<(), Failure>, lang: Lang, notify: impl FnOnce(&str, &str)) -> ExitCode {
    let Err(failure) = result else {
        return ExitCode::SUCCESS;
    };
    notify(
        lang.text(
            "BinEditor Tool 無法繼續執行",
            "BinEditor Tool cannot continue",
        ),
        failure.message(lang),
    );
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let lang = Rc::new(Cell::new(Lang::detect(sys_locale::get_locale().as_deref())));
    let result = run(lang.clone());
    finish(result, lang.get(), |title, message| {
        if cfg!(all(windows, not(debug_assertions))) {
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Error)
                .set_title(title)
                .set_description(message)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        }
    })
}

fn run(lang: Rc<Cell<Lang>>) -> Result<(), Failure> {
    let icon = window_icon().map_err(|error| {
        if !cfg!(all(windows, not(debug_assertions))) {
            eprintln!("{TITLE}: icon decoding failed: {error}");
        }
        Failure::Icon
    })?;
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

    eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, layout, lang)))),
    )
    .map_err(classify)
}

fn classify(error: eframe::Error) -> Failure {
    if !cfg!(all(windows, not(debug_assertions))) {
        eprintln!("{TITLE}: {error}");
    }
    match error {
        eframe::Error::Winit(_) | eframe::Error::WinitEventLoop(_) => Failure::Window,
        eframe::Error::Wgpu(_) => Failure::Graphics,
        eframe::Error::AppCreation(_) => Failure::Application,
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn native_errors_do_not_expose_arbitrary_details_in_dialogs() {
        for error in [
            eframe::Error::Wgpu(
                eframe::egui_wgpu::WgpuError::CustomNativeAdapterSelectionError("private".into()),
            ),
            eframe::Error::AppCreation("private".into()),
        ] {
            let graphics = matches!(error, eframe::Error::Wgpu(_));
            let stage = classify(error);
            assert!(matches!(
                (graphics, stage),
                (true, Failure::Graphics) | (false, Failure::Application)
            ));
            for lang in [Lang::Zh, Lang::En] {
                assert!(!stage.message(lang).contains("private"));
            }
        }
    }

    #[test]
    fn normal_exit_is_silent() {
        assert_eq!(
            finish(Ok(()), Lang::En, |_, _| panic!("unexpected dialog")),
            ExitCode::SUCCESS
        );
    }

    #[test]
    fn failures_report_the_stage_once_in_the_selected_language() {
        for (stage, zh, en) in [
            (Failure::Icon, "圖示", "icon"),
            (Failure::Window, "桌面", "desktop"),
            (Failure::Graphics, "驅動", "driver"),
            (Failure::Application, "編輯器", "editor"),
        ] {
            for (lang, keyword) in [(Lang::Zh, zh), (Lang::En, en)] {
                let mut count = 0;
                let code = finish(Err(stage), lang, |title, message| {
                    count += 1;
                    assert!(title.contains(TITLE));
                    assert!(message.contains(keyword));
                });
                assert_eq!(count, 1);
                assert_eq!(code, ExitCode::FAILURE);
            }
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
