use std::process::ExitCode;

use bineditor_tool_core::AddressUnit;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId, ThemePreference};

#[cfg(target_os = "linux")]
mod linux_theme;

const TITLE: &str = "BinEditor Tool";
const APP_ID: &str = "io.github.tom758258.bineditor-tool";
const DEMO_BYTES: [u8; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

#[repr(usize)]
enum Label {
    Phase,
    ReadOnly,
    DisplayUnit,
    Theme,
    Data,
    AddressColumns,
    TraditionalChinese,
    Count,
}

const LABELS: [&str; Label::Count as usize] = [
    "階段 0 示範資料 / Phase 0 demo data",
    "唯讀示範，未開啟檔案 / Read-only demo, no file opened",
    "顯示單位 / Bytes per address",
    "主題 / Theme",
    "資料 / Data (10 Bytes)",
    "Byte / 位址 / 組內偏移 / First Byte / Value",
    "繁體中文 / Traditional Chinese",
];

impl Label {
    fn text(self) -> &'static str {
        LABELS[self as usize]
    }
}

const UNIT_OPTIONS: [(AddressUnit, &str); 3] = [
    (AddressUnit::Byte, "1 Byte"),
    (AddressUnit::TwoBytes, "2 Bytes"),
    (AddressUnit::FourBytes, "4 Bytes"),
];
const THEME_OPTIONS: [(ThemePreference, &str); 3] = [
    (ThemePreference::System, "系統 / System"),
    (ThemePreference::Light, "淺色 / Light"),
    (ThemePreference::Dark, "深色 / Dark"),
];
const HEX_SAMPLE: &str = "00 11 88 AA FF";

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

struct DemoApp {
    unit: AddressUnit,
    theme: ThemePreference,
    #[cfg(target_os = "linux")]
    system_theme: linux_theme::SystemTheme,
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
        #[cfg(not(target_os = "linux"))]
        cc.egui_ctx.set_theme(ThemePreference::System);
        if let Some(render_state) = &cc.wgpu_render_state {
            let info = render_state.adapter.get_info();
            eprintln!(
                "{TITLE}: WGPU adapter: {} ({:?}, {:?})",
                info.name, info.backend, info.device_type
            );
        }
        Self {
            unit: AddressUnit::default(),
            theme: ThemePreference::System,
            #[cfg(target_os = "linux")]
            system_theme: linux_theme::SystemTheme::new(&cc.egui_ctx),
        }
    }
}

impl eframe::App for DemoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::both().show(ui, |ui| {
                ui.heading(TITLE);
                ui.label(Label::Phase.text());
                ui.label(Label::ReadOnly.text());
                ui.separator();
                ui.label(Label::DisplayUnit.text());
                ui.horizontal(|ui| {
                    for (unit, label) in UNIT_OPTIONS {
                        ui.selectable_value(&mut self.unit, unit, label);
                    }
                });
                ui.label(Label::Theme.text());
                let old_theme = self.theme;
                ui.horizontal(|ui| {
                    for (theme, label) in THEME_OPTIONS {
                        ui.selectable_value(&mut self.theme, theme, label);
                    }
                });
                let theme_changed = self.theme != old_theme;
                #[cfg(target_os = "linux")]
                self.system_theme
                    .update(ui.ctx(), self.theme, theme_changed);
                #[cfg(not(target_os = "linux"))]
                if theme_changed {
                    ui.ctx().set_theme(self.theme);
                }
                ui.separator();
                ui.label(Label::Data.text());
                ui.label(
                    egui::RichText::new(format_bytes(&DEMO_BYTES, self.unit))
                        .font(FontId::monospace(14.0)),
                );
                ui.add_space(8.0);
                ui.label(Label::AddressColumns.text());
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
                ui.label(Label::TraditionalChinese.text());
                ui.label(egui::RichText::new(HEX_SAMPLE).font(FontId::monospace(14.0)));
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
    fn embedded_fonts_support_actual_demo_labels_and_fixed_width_data() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let proportional = FontId::proportional(14.0);
        let mono = FontId::monospace(14.0);
        ctx.fonts_mut(|fonts| {
            for label in LABELS
                .into_iter()
                .chain([TITLE])
                .chain(UNIT_OPTIONS.map(|(_, label)| label))
                .chain(THEME_OPTIONS.map(|(_, label)| label))
            {
                assert!(
                    fonts.has_glyphs(&proportional, label),
                    "missing UI glyph: {label}"
                );
            }
            let width = fonts.glyph_width(&mono, '0');
            assert!(width > 0.0);
            for byte in b' '..=b'~' {
                let character = char::from(byte);
                assert!(
                    fonts.has_glyph(&mono, character),
                    "missing data glyph: {character:?}"
                );
                assert!(
                    (fonts.glyph_width(&mono, character) - width).abs() < 0.001,
                    "non-monospace data glyph: {character:?}"
                );
            }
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
