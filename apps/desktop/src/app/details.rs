use super::*;
use std::path::Path;

pub(super) fn hint(ui: &mut egui::Ui, text: &str) {
    let button = ui.small_button("?");
    if egui::Popup::from_toggle_button_response(&button)
        .width(260.)
        .show(|ui| {
            ui.label(text);
        })
        .is_none()
    {
        if button.has_focus() {
            button.show_tooltip_text(text);
        } else {
            button.on_hover_text(text);
        }
    }
}

pub(super) fn option(ui: &mut egui::Ui, value: &mut bool, label: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.add(check_box(value, label));
        hint(ui, text);
    });
}

pub(super) fn order(ui: &mut egui::Ui, l: Lang, big: &mut bool) {
    ui.horizontal_wrapped(|ui|{
        ui.label(l.text("位元組順序","Byte order"));
        hint(ui,l.text("以 16 位元數值 0x1234 為例，低位元組在前（Little Endian）時，檔案順序是 34 12。高位元組在前（Big Endian）時，檔案順序是 12 34。切換選項只改變數值的解讀方式，不會重新排列檔案資料。","For 0x1234, Little Endian stores 34 12 and Big Endian stores 12 34 in ascending address order. Switching changes only the interpretation, never the file bytes."));
    });
    ui.horizontal_wrapped(|ui| {
        radio_value(ui, big, false, l.text("低位元組在前", "Little Endian"));
        radio_value(ui, big, true, l.text("高位元組在前", "Big Endian"));
    });
}

pub(super) fn location(ui: &mut egui::Ui, l: Lang, path: &Path) {
    ui.collapsing(l.text("位置", "Location"), |ui| {
        let text = source_text(path);
        let mut value = text.as_str();
        ui.add(
            egui::TextEdit::multiline(&mut value)
                .desired_rows(1)
                .desired_width(f32::INFINITY),
        );
    });
}

pub(super) fn source(ui: &mut egui::Ui, l: Lang, label: &str, path: &Path) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        ui.strong(source_text(path.file_name().map(Path::new).unwrap_or(path)));
    });
    ui.push_id((label, path), |ui| location(ui, l, path));
}

pub(super) fn compact(path: &Path) -> String {
    let full = source_text(path);
    let parts = path.components().collect::<Vec<_>>();
    if full.chars().count() < 42 || parts.len() < 4 {
        return full;
    }
    let mut result = parts
        .iter()
        .take_while(|c| {
            matches!(
                c,
                std::path::Component::Prefix(_) | std::path::Component::RootDir
            )
        })
        .collect::<std::path::PathBuf>();
    result.push("…");
    for part in &parts[parts.len() - 2..] {
        result.push(part);
    }
    source_text(&result)
}
