use std::process::ExitCode;

use bineditor_tool_core::AddressUnit;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId, ThemePreference};

const TITLE: &str = "BinEditor Tool";
const APP_ID: &str = "io.github.tom758258.bineditor-tool";
const DEMO_BYTES: [u8; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    fonts.font_data.insert(
        "demo-ui".into(),
        FontData::from_static(include_bytes!("../assets/BinEditorDemoSansTC-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "demo-data".into(),
        FontData::from_static(include_bytes!("../assets/BinEditorDemoMono-Regular.ttf")).into(),
    );
    fonts
        .families
        .insert(FontFamily::Proportional, vec!["demo-ui".into()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec!["demo-data".into()]);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        for font in style.text_styles.values_mut() {
            font.size = 14.0;
        }
    });
}

// The byte slice's length is independent of the selected display unit.
fn format_bytes(bytes: &[u8], unit: AddressUnit) -> String {
    bytes
        .chunks(unit.bytes() as usize)
        .map(|chunk| {
            chunk
                .iter()
                .map(|byte| format!("{byte:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("  ")
}

#[derive(Default)]
struct DemoApp {
    unit: AddressUnit,
    theme: ThemePreference,
}

impl DemoApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_fonts(&cc.egui_ctx);
        for (theme, background, panel, accent, selected_text) in [
            (
                egui::Theme::Dark,
                [0x17, 0x19, 0x1A],
                [0x21, 0x23, 0x25],
                [0x66, 0xAA, 0xF3],
                egui::Color32::BLACK,
            ),
            (
                egui::Theme::Light,
                [0xF2, 0xF3, 0xF7],
                [0xFF, 0xFF, 0xFF],
                [0x1C, 0x70, 0xBC],
                egui::Color32::WHITE,
            ),
        ] {
            let color = |[r, g, b]: [u8; 3]| egui::Color32::from_rgb(r, g, b);
            cc.egui_ctx.style_mut_of(theme, |style| {
                style.visuals.panel_fill = color(background);
                style.visuals.widgets.inactive.bg_fill = color(panel);
                style.visuals.selection.bg_fill = color(accent);
                style.visuals.selection.stroke.color = selected_text;
            });
        }
        cc.egui_ctx.set_theme(ThemePreference::System);
        if let Some(render_state) = &cc.wgpu_render_state {
            let info = render_state.adapter.get_info();
            eprintln!(
                "{TITLE}: WGPU adapter: {} ({:?}, {:?})",
                info.name, info.backend, info.device_type
            );
        }
        Self::default()
    }
}

impl eframe::App for DemoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::both().show(ui, |ui| {
                ui.heading(TITLE);
                ui.label("階段 0 示範資料 / Phase 0 demo data");
                ui.label("唯讀示範，未開啟檔案 / Read-only demo, no file opened");
                ui.separator();
                ui.label("顯示單位 / Bytes per address");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.unit, AddressUnit::Byte, "1 Byte");
                    ui.selectable_value(&mut self.unit, AddressUnit::TwoBytes, "2 Bytes");
                    ui.selectable_value(&mut self.unit, AddressUnit::FourBytes, "4 Bytes");
                });
                ui.label("主題 / Theme");
                let old_theme = self.theme;
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.theme, ThemePreference::System, "系統 / System");
                    ui.selectable_value(&mut self.theme, ThemePreference::Light, "淺色 / Light");
                    ui.selectable_value(&mut self.theme, ThemePreference::Dark, "深色 / Dark");
                });
                if self.theme != old_theme {
                    ui.ctx().set_theme(self.theme);
                }
                ui.separator();
                ui.label("資料 / Data (10 Bytes)");
                ui.label(
                    egui::RichText::new(format_bytes(&DEMO_BYTES, self.unit))
                        .font(FontId::monospace(14.0)),
                );
                ui.add_space(8.0);
                ui.label("Byte / 位址 / 組內偏移 / First Byte / Value");
                for byte in [9_u64, 5] {
                    let display = self.unit.display_address(byte);
                    let first = self
                        .unit
                        .group_start(display.address)
                        .expect("small demo address");
                    ui.label(
                        egui::RichText::new(format!(
                            "0x{byte:02X} / 0x{:02X} / +{} / 0x{first:02X} / {:02X}",
                            display.address, display.offset, DEMO_BYTES[byte as usize]
                        ))
                        .font(FontId::monospace(14.0)),
                    );
                }
                ui.separator();
                ui.label("繁體中文 / Traditional Chinese");
                ui.label(egui::RichText::new("00 11 88 AA FF").font(FontId::monospace(14.0)));
            });
        });
    }
}

fn main() -> ExitCode {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_inner_size([680.0, 440.0]),
        renderer: eframe::Renderer::Wgpu,
        persist_window: false,
        system_font_fallback: false,
        ..Default::default()
    };

    match eframe::run_native(
        TITLE,
        options,
        Box::new(|cc| Ok(Box::new(DemoApp::new(cc)))),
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
mod tests {
    use super::*;

    #[test]
    fn embedded_ui_font_supports_demo_text_and_punctuation() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let font = FontId::proportional(14.0);
        ctx.fonts_mut(|fonts| {
            assert!(fonts.has_glyphs(
                &font,
                "唯讀示範，未開啟檔案 / Read-only demo, no file opened"
            ));
            assert!(fonts.has_glyphs(&font, "位址 / 組內偏移 / 繁體中文"));
        });
    }

    #[test]
    fn demo_format_preserves_every_byte_and_partial_last_group() {
        for (unit, expected) in [
            (AddressUnit::Byte, "00  01  02  03  04  05  06  07  08  09"),
            (AddressUnit::TwoBytes, "00 01  02 03  04 05  06 07  08 09"),
            (AddressUnit::FourBytes, "00 01 02 03  04 05 06 07  08 09"),
            (AddressUnit::Byte, "00  01  02  03  04  05  06  07  08  09"),
        ] {
            assert_eq!(format_bytes(&DEMO_BYTES, unit), expected);
            assert_eq!(
                format_bytes(&[0x35, 0x46, 0xf7], unit)
                    .split_whitespace()
                    .collect::<Vec<_>>(),
                ["35", "46", "F7"]
            );
        }
    }
}
