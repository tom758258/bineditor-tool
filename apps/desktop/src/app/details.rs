use super::*;
use std::path::Path;

pub(super) fn hint(ui: &mut egui::Ui, text: &str) {
    let button = ui.small_button("?");
    let popup = egui::Popup::from_toggle_button_response(&button);
    // Docked controls draw before their owning dialog handles Escape.
    if popup.is_open() && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        egui::Popup::close_id(ui.ctx(), popup.get_id());
        return;
    }
    if popup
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

pub(super) fn format_hint(ui: &mut egui::Ui, l: Lang) {
    hint(ui,l.text("自動辨識 .bin 與 .hex，其餘須指定格式。指定 Intel HEX 時若解析失敗會停止。","Auto recognizes .bin and .hex. Choose a format for other extensions. Invalid Intel HEX is rejected when selected."));
}

pub(super) fn output_hint(ui: &mut egui::Ui, l: Lang) {
    hint(ui,l.text("BIN 將內部空缺填為實際資料，不保留位址。Intel HEX 保留空缺，起點留空保留原址，輸入 0 則從零開始。","BIN fills internal gaps with real bytes and omits addresses. Intel HEX keeps gaps. Leave the start blank to keep addresses or enter 0 to relocate to zero."));
}

pub(super) fn field(ui: &mut egui::Ui, label: &str, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        hint(ui, text);
    });
}

pub(super) fn option(ui: &mut egui::Ui, value: &mut bool, label: &str, text: &str) -> bool {
    ui.horizontal_wrapped(|ui| {
        let changed = ui.add(check_box(value, label)).changed();
        hint(ui, text);
        changed
    })
    .inner
}

pub(super) fn verify_option(ui: &mut egui::Ui, l: Lang, verify: &mut bool) -> bool {
    option(
        ui,
        verify,
        l.text("寫入後驗證", "Verify after writing"),
        l.text(
            "在輸出檔案就位前再讀取並核對暫存內容，需多一點時間。",
            "Reread and check the temporary output before moving it into place. This takes extra time.",
        ),
    )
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
