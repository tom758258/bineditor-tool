//! Exact Byte deletion and file-size operations. Core owns every edit plan;
//! this dialog owns only input representation, preview and confirmation.
use super::{
    Radix, check_box, details,
    edit_dialog::{
        DialogAction, dual, edit_color, fresh_key, repeated_confirmation, sample, sparse_info,
        sparse_sample,
    },
    model, radio_value, segment_value,
};
use crate::i18n::{Lang, Message};
use crate::workspace::{EditTarget, PreviewResult, Workspace};
use bineditor_tool_core::{
    AddressUnit, ByteRange, EDIT_LIMIT, EditOperation, EditPreview, EditRequest, Error,
};
use eframe::egui::{self, Key};

enum Form {
    Delete {
        start: String,
        second: String,
        by_length: bool,
    },
    Resize {
        value: String,
        end_address: bool,
        expand: bool,
        fill: String,
        alternate: String,
    },
}
// Preview snippets are bounded; keep metadata inline to avoid another allocation.
#[allow(
    clippy::large_enum_variant,
    reason = "bounded preview metadata; no extra heap allocation"
)]
enum Preview {
    Idle,
    Ready(EditPreview, EditRequest),
    Pending(u64, EditRequest),
    Error(Message),
}
pub(super) struct SizeDialog {
    pub target: EditTarget,
    pub name: Message,
    form: Form,
    radix: Radix,
    state: Preview,
    outside_confirmed: bool,
    clear_confirmed: bool,
    fresh: bool,
    conversion_hint: Option<&'static str>,
    error: Option<Message>,
}
pub(super) fn number(n: u64, radix: Radix) -> String {
    if radix == Radix::Hex {
        format!("{n:X}")
    } else {
        n.to_string()
    }
}
fn convert(text: &mut String, before: Radix, after: Radix) {
    if let Ok(n) = model::parse(text, before) {
        *text = number(n, after);
    }
}
fn operation_label(lang: Lang, op: EditOperation) -> &'static str {
    match op {
        EditOperation::Delete => lang.text("刪除", "Delete"),
        EditOperation::Expand => lang.text("擴充", "Expand"),
        EditOperation::Crop => lang.text("裁切", "Crop"),
        _ => unreachable!("size dialog only handles removal and resize"),
    }
}
fn delete_range(
    start: &str,
    second: &str,
    by_length: bool,
    radix: Radix,
) -> Result<ByteRange, Message> {
    let start = model::parse(start, radix)?;
    let second = model::parse(second, radix)?;
    let r = if by_length {
        ByteRange::from_len(start, second)
    } else {
        ByteRange::inclusive(start, second)
    }
    .map_err(|e| byte_range_error(&e))?;
    if r.is_empty() {
        return Err(msg!("刪除長度必須大於零", "Delete length must be positive"));
    }
    Ok(r)
}
fn target_size(
    value: &str,
    end_address: bool,
    unit: AddressUnit,
    radix: Radix,
) -> Result<u64, Message> {
    let n = model::parse(value, radix)?;
    if end_address {
        unit.inclusive_end_length(n)
            .map_err(|_| msg!("數值溢位", "Number overflow"))
    } else {
        Ok(n)
    }
}
fn exact_fill(text: &str) -> Result<u8, Message> {
    let text = text.trim();
    if text.len() != 2 || !text.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(msg!(
            "填值須為一個完整 HEX 位元組",
            "Fill requires exactly one HEX Byte"
        ));
    }
    u8::from_str_radix(text, 16).map_err(|_| msg!("填值無效", "Invalid fill"))
}
fn range_label(lang: Lang, range: ByteRange) -> String {
    if range.is_empty() {
        return lang.text("無", "None").into();
    }
    format!("0x{:X}～0x{:X}", range.start(), range.end() - 1)
}
fn byte_range_error(error: &Error) -> Message {
    if let Error::OutOfBounds { requested, bounds } = error {
        msg!(
            lang,
            "範圍超界：{} · 可用 {}",
            "Range outside document: {} · Available {}",
            range_label(lang, *requested),
            range_label(lang, *bounds)
        )
    } else {
        match error {
            Error::Overflow => msg!("數值溢位", "Number overflow"),
            Error::InvalidRange => msg!("起訖無效", "Invalid range"),
            Error::StaleEdit => msg!("目標已變更", "Target changed"),
            Error::Allocation { requested } => msg!(
                lang,
                "無法配置記憶體：{} {}",
                "Cannot allocate {} {}",
                dual(*requested),
                lang.bytes(*requested)
            ),
            _ => Message::error(error),
        }
    }
}
impl SizeDialog {
    pub(super) fn delete(target: EditTarget, name: Message) -> Self {
        let range = target.selection.map(|s| s.range());
        Self::new(
            target,
            name,
            Radix::Hex,
            Form::Delete {
                start: range.map_or_else(String::new, |r| number(r.start(), Radix::Hex)),
                second: range.map_or_else(String::new, |r| number(r.end() - 1, Radix::Hex)),
                by_length: false,
            },
        )
    }
    pub(super) fn resize(target: EditTarget, name: Message) -> Self {
        Self::new(
            target,
            name,
            Radix::Dec,
            Form::Resize {
                value: target.len.to_string(),
                end_address: false,
                expand: true,
                fill: "FF".into(),
                alternate: String::new(),
            },
        )
    }
    fn new(target: EditTarget, name: Message, radix: Radix, form: Form) -> Self {
        Self {
            target,
            name,
            form,
            radix,
            state: Preview::Idle,
            outside_confirmed: false,
            clear_confirmed: false,
            fresh: true,
            conversion_hint: None,
            error: None,
        }
    }
    pub(super) fn is_delete(&self) -> bool {
        matches!(self.form, Form::Delete { .. })
    }
    pub(super) fn cancel_work(&mut self, ws: &mut Workspace) {
        if let Preview::Pending(serial, _) = self.state {
            ws.cancel_preview(serial);
        }
        self.cancel();
    }
    pub(super) fn cancel(&mut self) {
        self.state = Preview::Idle;
        self.outside_confirmed = false;
        self.clear_confirmed = false;
    }
    pub(super) fn retry(&mut self, error: Message) {
        self.cancel();
        self.error = Some(error);
    }
    fn request(&self) -> Result<EditRequest, Message> {
        match &self.form {
            Form::Delete {
                start,
                second,
                by_length,
            } => {
                let r = delete_range(start, second, *by_length, self.radix)?;
                if r.end() > self.target.bounds.end() || r.start() < self.target.bounds.start() {
                    return Err(byte_range_error(&Error::OutOfBounds {
                        requested: r,
                        bounds: self.target.bounds,
                    }));
                }
                Ok(EditRequest::Delete(r))
            }
            Form::Resize {
                value,
                end_address,
                expand,
                fill,
                ..
            } => {
                let n = target_size(value, *end_address, self.target.unit, self.radix)?;
                if n > EDIT_LIMIT {
                    return Err(msg!(
                        "大小無效：0 … {EDIT_LIMIT} 位元組",
                        "Invalid size: 0 … {EDIT_LIMIT} Bytes"
                    ));
                }
                if *expand {
                    if n < self.target.len {
                        return Err(msg!(
                            lang,
                            "擴充不可縮小：{} {}",
                            "Expand cannot reduce size: {} {}",
                            dual(self.target.len),
                            lang.bytes(self.target.len)
                        ));
                    }
                    // Same size is a no-op; a valid single-Byte value is still
                    // required for the selected Expand mode.
                    Ok(EditRequest::Expand {
                        target: n,
                        fill: exact_fill(fill)?,
                    })
                } else {
                    if n > self.target.len {
                        return Err(msg!(
                            lang,
                            "裁切不可增大：{} {}",
                            "Crop cannot increase size: {} {}",
                            dual(self.target.len),
                            lang.bytes(self.target.len)
                        ));
                    }
                    Ok(EditRequest::Crop { target: n })
                }
            }
        }
    }
    fn controls(&mut self, lang: Lang, ui: &mut egui::Ui, enter: bool) -> (bool, bool) {
        let before_radix = self.radix;
        ui.horizontal(|ui| {
            segment_value(ui, &mut self.radix, Radix::Hex, "HEX");
            segment_value(ui, &mut self.radix, Radix::Dec, "DEC");
        });
        let mut move_focus = false;
        let mut field_changed = false;
        let mut mode_changed = before_radix != self.radix;
        let mut field = |ui: &mut egui::Ui, value: &mut String, fresh: bool| {
            let r = super::edit_dialog::singleline(ui, value);
            if fresh {
                r.request_focus();
            }
            field_changed |= r.changed();
            move_focus |= enter && (r.has_focus() || r.lost_focus());
            r.changed()
        };
        match &mut self.form {
            Form::Delete {
                start,
                second,
                by_length,
            } => {
                if before_radix != self.radix {
                    convert(start, before_radix, self.radix);
                    convert(second, before_radix, self.radix);
                }
                let old = *by_length;
                ui.horizontal_wrapped(|ui| {
                    radio_value(
                        ui,
                        by_length,
                        false,
                        lang.text("結束位址（含）", "End address (inclusive)"),
                    );
                    radio_value(
                        ui,
                        by_length,
                        true,
                        lang.text("起點＋長度", "Start + length"),
                    );
                });
                if old != *by_length {
                    mode_changed = true;
                    if let Ok(r) = delete_range(start, second, old, self.radix) {
                        *second =
                            number(if *by_length { r.len() } else { r.end() - 1 }, self.radix);
                        self.conversion_hint = None;
                    } else {
                        *by_length = old;
                        self.conversion_hint = Some(
                            lang.text("先修正範圍，再切換", "Correct the range before switching"),
                        );
                    }
                }
                details::field(ui,lang.text("起點（位元組）", "Start (Byte)"),lang.text("起點和終點都會刪除。從 2 到 4 共刪除 3 Bytes，後段前移 3 Bytes。","Both endpoints are deleted. Removing 2 through 4 shifts later bytes back by 3."));
                field(ui, start, std::mem::take(&mut self.fresh));
                ui.label(if *by_length {
                    lang.text("長度（位元組）", "Length (Bytes)")
                } else {
                    lang.text("結束位址（含）（位元組）", "End address (inclusive) (Byte)")
                });
                field(ui, second, false);
            }
            Form::Resize {
                value,
                end_address,
                expand,
                fill,
                alternate,
            } => {
                if before_radix != self.radix {
                    convert(value, before_radix, self.radix);
                    convert(alternate, before_radix, self.radix);
                }
                let was_expand = *expand;
                ui.horizontal_wrapped(|ui| {
                    radio_value(ui, expand, true, lang.text("擴充", "Expand"));
                    radio_value(ui, expand, false, lang.text("裁切", "Crop"));
                    details::hint(ui, lang.text(
                        "最後位址以整組計算。保留不完整尾組時請指定精確位元組數。",
                        "Last address counts full units. Use exact bytes for a partial final group.",
                    ));
                });
                if !*expand {
                    ui.label(lang.text(
                        "移除超過目標大小的尾端資料。",
                        "Remove trailing data beyond the target size.",
                    ));
                }
                mode_changed |= was_expand != *expand;
                let old = *end_address;
                ui.horizontal_wrapped(|ui| {
                    radio_value(
                        ui,
                        end_address,
                        false,
                        lang.text("目標大小（位元組）", "Target size (Bytes)"),
                    );
                    radio_value(
                        ui,
                        end_address,
                        true,
                        lang.text("最後一個位址", "Last address"),
                    );
                });
                if old != *end_address {
                    mode_changed = true;
                    // Representation switches leave the numeric field ready for
                    // explicit input, including when no exact conversion exists.
                    self.fresh = true;
                    let n = target_size(value, old, self.target.unit, self.radix);
                    let converted = n.as_ref().ok().copied().and_then(|n| {
                        if !*end_address {
                            Some(n)
                        } else if n > 0 && n.is_multiple_of(self.target.unit.bytes()) {
                            Some(n / self.target.unit.bytes() - 1)
                        } else {
                            None
                        }
                    });
                    if let Some(n) = converted {
                        *value = number(n, self.radix);
                        alternate.clear();
                        self.conversion_hint = None;
                    } else if n.is_ok() {
                        // A partial group (or size zero) has no exact final
                        // display address. Do not resurrect another draft
                        // or silently round it: require explicit input.
                        *alternate = std::mem::take(value);
                        self.conversion_hint = Some(lang.text(
                            "無法精確換算，請輸入數字",
                            "Cannot convert exactly. Enter a number.",
                        ));
                    } else if value.is_empty() {
                        // Returning from the still-blank unrepresentable
                        // target preserves the user's previous exact amount.
                        *value = std::mem::take(alternate);
                        self.conversion_hint = None;
                    } else {
                        *end_address = old;
                        self.conversion_hint = Some(
                            lang.text("先修正數字，再切換", "Correct the number before switching"),
                        );
                    }
                }
                if *end_address {
                    ui.label(tr!(
                        lang,
                        "每位址位元組數：{}",
                        "Bytes per address: {}",
                        self.target.unit.bytes()
                    ));
                } else {
                    ui.label(lang.text("精確位元組數", "Exact Bytes"));
                }
                if field(ui, value, std::mem::take(&mut self.fresh)) {
                    alternate.clear();
                }
                if *expand {
                    details::field(
                        ui,
                        lang.text("填值（HEX 位元組）", "Fill value (HEX Byte)"),
                        lang.text(
                            "輸入兩位 HEX，例如 FF，重複填滿新增部分。",
                            "Enter two hex digits such as FF to repeat over the added bytes.",
                        ),
                    );
                    field(ui, fill, false);
                }
            }
        }
        if field_changed {
            self.conversion_hint = None;
        }
        if let Some(hint) = self.conversion_hint {
            ui.label(hint);
        }
        (move_focus, field_changed || mode_changed)
    }
    fn observe(
        &mut self,
        ws: &mut Workspace,
        changed: bool,
        allow_submit: bool,
        ctx: &egui::Context,
    ) {
        if changed {
            self.cancel_work(ws);
            self.error = None;
        }
        if !ws.target_valid(self.target) {
            self.cancel_work(ws);
            self.state = Preview::Error(msg!("目標已變更", "Target changed"));
        }
        if let Preview::Pending(serial, request) = self.state
            && let Some(result) = ws.take_preview(serial)
        {
            self.state = match result {
                Ok(p) => Preview::Ready(p, request),
                Err(e) => Preview::Error(byte_range_error(&e)),
            };
        }
        if allow_submit && matches!(self.state, Preview::Idle) && !ws.editing() {
            self.state = match self.request() {
                Err(e) => Preview::Error(e),
                Ok(request) => match ws.request_resize_preview(self.target, request, ctx) {
                    Ok(PreviewResult::Ready(p)) => Preview::Ready(p, request),
                    Ok(PreviewResult::Pending(serial)) => Preview::Pending(serial, request),
                    Err(e) => Preview::Error(byte_range_error(&e)),
                },
            };
        }
    }
    fn risks(&self, p: &EditPreview) -> (u64, bool) {
        let outside = if p.operation == EditOperation::Delete {
            self.target.selection.map_or(p.range.len(), |s| {
                let old = s.range();
                let inside = p
                    .range
                    .end()
                    .min(old.end())
                    .saturating_sub(p.range.start().max(old.start()));
                p.range.len() - inside
            })
        } else {
            0
        };
        (outside, p.old_len > 0 && p.new_len == 0)
    }
    #[cfg(test)]
    pub(super) fn ready_preview(&self) -> Option<&EditPreview> {
        match &self.state {
            Preview::Ready(preview, _) => Some(preview),
            _ => None,
        }
    }
    pub(super) fn work(&self) -> Option<u64> {
        if let Preview::Pending(id, _) = self.state {
            Some(id)
        } else {
            None
        }
    }
    fn preview_ui(&self, lang: Lang, ui: &mut egui::Ui, ws: &Workspace) {
        if let Some(id) = self.work()
            && let Some(r) = ws.progress().filter(|r| r.serial == Some(id))
        {
            super::progress_label(ui, lang, r);
        }
        ui.label(tr!(lang, "目標：{}", "Target: {}", self.name.get(lang)));
        ui.label(tr!(
            lang,
            "目前大小：{} {}",
            "Current size: {} {}",
            dual(self.target.len),
            lang.bytes(self.target.len)
        ));
        match &self.state {
            Preview::Idle | Preview::Pending(..) => {
                ui.label(lang.text("等待預覽", "Waiting for preview"));
            }
            Preview::Error(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
            }
            Preview::Ready(p, _) => {
                ui.label(tr!(
                    lang,
                    "長度：{} → {} {}",
                    "Length: {} → {} {}",
                    dual(p.old_len),
                    dual(p.new_len),
                    lang.bytes(p.new_len)
                ));
                sparse_info(lang, ui, p);
                if p.range.is_empty() {
                    ui.label(lang.text("無變更", "No change"));
                } else {
                    let removing =
                        matches!(p.operation, EditOperation::Delete | EditOperation::Crop);
                    let color = if removing {
                        if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(255, 135, 135)
                        } else {
                            egui::Color32::from_rgb(155, 21, 21)
                        }
                    } else {
                        edit_color(ui, true)
                    };
                    ui.colored_label(
                        color,
                        format!(
                            "{}: {} · {} {}",
                            operation_label(lang, p.operation),
                            range_label(lang, p.range),
                            dual(p.range.len()),
                            lang.bytes(p.range.len())
                        ),
                    );
                    if let Some(r) = p.moved_range {
                        let dest =
                            ByteRange::new(r.start() - p.range.len(), r.end() - p.range.len())
                                .expect("validated move");
                        let color = if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(118, 176, 255)
                        } else {
                            egui::Color32::from_rgb(25, 80, 164)
                        };
                        ui.colored_label(
                            color,
                            tr!(
                                lang,
                                "前移：{} → {}，{} {}，位移：{} {}",
                                "Move toward start: {} → {}, {} {}, Shift: {} {}",
                                range_label(lang, r),
                                range_label(lang, dest),
                                dual(p.moved_bytes),
                                lang.bytes(p.moved_bytes),
                                dual(p.range.len()),
                                lang.bytes(p.range.len())
                            ),
                        );
                    } else {
                        ui.label(lang.text("搬移：0 位元組", "Move: 0 Bytes"));
                    }
                    ui.label(lang.text("修改前", "Before"));
                    if let Some(s) = &p.sparse {
                        sparse_sample(ui, &s.before_cells, &s.before_tail, p.before_omitted, color);
                    } else if p.before_first.is_empty() {
                        ui.label(lang.text("無原值", "No previous Bytes"));
                    } else {
                        sample(ui, &p.before_first, &p.before_last, p.before_omitted, color);
                    }
                    ui.label(lang.text("修改後", "After"));
                    if let Some(s) = &p.sparse
                        && !s.after_cells.is_empty()
                    {
                        sparse_sample(
                            ui,
                            &s.after_cells,
                            &s.after_tail,
                            s.after_omitted,
                            ui.visuals().text_color(),
                        );
                    } else if p.first.is_empty() {
                        ui.label(lang.text("檔尾", "EOF"));
                    } else {
                        sample(
                            ui,
                            &p.first,
                            &p.last,
                            p.omitted,
                            if removing {
                                ui.visuals().text_color()
                            } else {
                                color
                            },
                        );
                    }
                    let prefix = if let Some(s) = &p.sparse {
                        let start = s.new_bounds.start();
                        let end = p.range.start().min(s.new_bounds.end()).max(start);
                        ByteRange::new(start, end).expect("clipped prefix")
                    } else {
                        ByteRange::new(self.target.bounds.start(), p.range.start())
                            .expect("validated prefix")
                    };
                    ui.label(tr!(
                        lang,
                        "保留前段：{}",
                        "Retained prefix: {}",
                        range_label(lang, prefix)
                    ));
                }
                ui.label(tr!(
                    lang,
                    "歷史資料：{} {}，提交時檢查完整用量",
                    "History payload: {} {}, full charge checked at commit",
                    dual(p.history_payload_bytes),
                    lang.bytes(p.history_payload_bytes)
                ));
            }
        }
    }
    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ws: &mut Workspace,
        ime: bool,
        allow_submit: bool,
    ) -> DialogAction {
        let lang = ws.lang;
        let ctx = ui.ctx().clone();
        let enter = fresh_key(&ctx, Key::Enter);
        let mut move_focus = false;

        let wide = ui.available_width() >= 780.;
        let footer = 110. + if self.error.is_some() { 52. } else { 0. };
        let height = (ctx.content_rect().height() * 0.51)
            .min((ui.available_height() - footer).max(64.))
            .clamp(64., 360.);
        egui::ScrollArea::vertical()
            .max_height(height)
            .show(ui, |ui| {
                let mut body = |controls: &mut egui::Ui, preview: &mut egui::Ui| {
                    let changed;
                    (move_focus, changed) = self.controls(lang, controls, enter);
                    self.observe(ws, changed, allow_submit, &ctx);
                    self.preview_ui(lang, preview, ws);
                };
                if wide {
                    ui.columns(2, |cols| {
                        let (left, right) = cols.split_at_mut(1);
                        body(&mut left[0], &mut right[0]);
                    });
                } else {
                    let changed;
                    (move_focus, changed) = self.controls(lang, ui, enter);
                    self.observe(ws, changed, allow_submit, &ctx);
                    ui.separator();
                    self.preview_ui(lang, ui, ws);
                }
            });
        let (outside, clear) = match &self.state {
            Preview::Ready(p, _) => self.risks(p),
            _ => (0, false),
        };
        if ws.field_submit_blocked {
            self.outside_confirmed = false;
            self.clear_confirmed = false;
        }
        if outside > 0 {
            ui.add_enabled(
                !ws.field_submit_blocked,
                check_box(
                    &mut self.outside_confirmed,
                    tr!(
                        lang,
                        "確認額外刪除：{outside} {}",
                        "Confirm outside selection: {outside} {}",
                        lang.bytes(outside)
                    ),
                ),
            );
        }
        if clear {
            ui.add_enabled(
                !ws.field_submit_blocked,
                check_box(
                    &mut self.clear_confirmed,
                    lang.text("確認清空整份文件", "Confirm clearing the entire document"),
                ),
            );
        }
        if let Some(e) = &self.error {
            egui::ScrollArea::vertical()
                .id_salt("size-error")
                .max_height(42.)
                .show(ui, |ui| {
                    ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
                });
        }
        let mut action = DialogAction::Keep;
        super::dialog_actions(ui, |ui| {
            let enabled = allow_submit
                && !ws.field_submit_blocked
                && !ime
                && !ws.editing()
                && matches!(self.state, Preview::Ready(..))
                && (outside == 0 || self.outside_confirmed)
                && (!clear || self.clear_confirmed);
            let label = match &self.state {
                Preview::Ready(p, _) => {
                    format!(
                        "{} {} {}",
                        operation_label(lang, p.operation),
                        p.range.len(),
                        lang.bytes(p.range.len())
                    )
                }
                _ => lang.text("套用", "Apply").into(),
            };
            let response = ui.add_enabled(enabled, egui::Button::new(label));
            if move_focus && enabled {
                response.request_focus();
            }
            if response.clicked()
                && enabled
                && !move_focus
                && !repeated_confirmation(&ctx)
                && let Preview::Ready(p, r) = &self.state
            {
                match ws.submit_resize(self.target, p, *r, &ctx) {
                    Ok(()) => {
                        action = if ws.completion_pending() {
                            DialogAction::Pending
                        } else {
                            DialogAction::Close
                        }
                    }
                    Err(e) => {
                        self.cancel_work(ws);
                        self.error = Some(byte_range_error(&e));
                    }
                }
            }
            if matches!(self.state, Preview::Error(_))
                && ui.button(lang.text("重試預覽", "Retry preview")).clicked()
            {
                self.cancel();
                self.error = None;
                ctx.request_repaint();
            }
            if ui.button(lang.text("取消", "Cancel")).clicked() {
                self.cancel_work(ws);
                action = DialogAction::Close;
            }
        });
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phase3c_delete_and_size_parse_checked() {
        assert_eq!(
            delete_range("1", "3", false, Radix::Dec).unwrap(),
            ByteRange::new(1, 4).unwrap()
        );
        assert_eq!(
            delete_range("1", "3", true, Radix::Dec).unwrap(),
            ByteRange::new(1, 4).unwrap()
        );
        for (a, b, len) in [
            ("5", "1", false),
            ("0", "0", true),
            ("-1", "3", false),
            ("0", "", false),
            ("0", "GG", false),
            ("FFFFFFFFFFFFFFFF", "1", true),
            ("0", "FFFFFFFFFFFFFFFF", false),
        ] {
            assert!(delete_range(a, b, len, Radix::Hex).is_err());
        }
        assert_eq!(
            target_size("5", false, AddressUnit::FourBytes, Radix::Dec).unwrap(),
            5
        );
        assert_eq!(
            target_size("0", true, AddressUnit::FourBytes, Radix::Dec).unwrap(),
            4
        );
        assert_eq!(
            target_size("2", true, AddressUnit::FourBytes, Radix::Dec).unwrap(),
            12
        );
        assert_eq!(
            target_size("FF", true, AddressUnit::TwoBytes, Radix::Hex).unwrap(),
            512
        );
        assert!(target_size("FFFFFFFFFFFFFFFF", true, AddressUnit::Byte, Radix::Hex).is_err());
        assert!(target_size("4000000000000000", true, AddressUnit::FourBytes, Radix::Hex).is_err());
        for (s, b) in [("FF", 0xff), (" 00 ", 0), ("a5", 0xa5)] {
            assert_eq!(exact_fill(s).unwrap(), b);
        }
        for s in ["", "A", "GG", "FF 03", "+1", "0xFF", "F F"] {
            assert!(exact_fill(s).is_err());
        }
    }
}
