use super::{
    Radix, check_box, details, model, radio_value, segment_value, size_dialog::number, unit_options,
};
use crate::i18n::{Lang, Message};
use crate::workspace::{EditTarget, PreviewResult, Workspace};
use bineditor_tool_core::{
    AddressUnit, EDIT_LIMIT, EditMode, EditPreview, Error, checked_group_length, parse_hex_pattern,
};
use eframe::egui::{self, Key, Modifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditKind {
    Overwrite,
    Insert,
    Fill,
}
impl EditKind {
    pub(super) fn mode(self) -> EditMode {
        match self {
            Self::Overwrite | Self::Fill => EditMode::Overwrite,
            Self::Insert => EditMode::Insert,
        }
    }
    pub(super) fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Overwrite => lang.text("覆寫", "Overwrite"),
            Self::Insert => lang.text("插入", "Insert"),
            Self::Fill => lang.text("填滿選區", "Fill selection"),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Amount {
    Groups,
    Bytes,
}

// Keep the Core's structured range context, and explain the actionable
// distinction between extending an overwrite and using an insertion.
fn pattern_error(mode: EditMode, error: &Error, sparse: bool) -> Message {
    if sparse {
        return Message::error(error);
    }
    if mode == EditMode::Overwrite
        && let Error::OutOfBounds { requested, bounds } = error
        && requested.end() > bounds.end()
    {
        let eof = if bounds.is_empty() {
            msg!("空檔", "Empty file")
        } else {
            format!("0x{:X}", bounds.end() - 1).into()
        };
        msg!(
            lang,
            "請先擴大檔案，再覆寫：要求 0x{:X}～0x{:X}，檔尾 {}，還差 {} {}",
            "Expand file first before overwriting: Requested 0x{:X}～0x{:X}, EOF {}, Missing {} {}",
            requested.start(),
            requested.end() - 1,
            eof.get(lang),
            dual(requested.end() - bounds.end()),
            lang.bytes(requested.end() - bounds.end())
        )
    } else {
        Message::error(error)
    }
}

#[derive(Default)]
struct ParsedPattern(Option<Result<Vec<u8>, Error>>);
impl ParsedPattern {
    fn invalidate(&mut self) {
        self.0 = None;
    }
    fn ensure(&mut self, text: &str) {
        self.0.get_or_insert_with(|| parse_hex_pattern(text));
    }
    fn allocation_failed(&self) -> bool {
        matches!(self.0, Some(Err(Error::Allocation { .. })))
    }
    fn bytes(&self) -> Result<&[u8], Message> {
        self.0
            .as_ref()
            .expect("pattern refreshed after input")
            .as_deref()
            .map_err(Message::error)
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_NEXT_PATTERN_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(super) fn fail_next_pattern_copy() {
    FAIL_NEXT_PATTERN_COPY.set(true);
}

// Work owns its input after launch; retain the cached parse in the dialog
// for retry. Allocate only on preview launch or explicit submission.
fn copy_pattern(pattern: &[u8]) -> Result<Vec<u8>, Message> {
    let error = || {
        msg!(
            lang,
            "無法配置記憶體：{} {}",
            "Cannot allocate pattern: {} {}",
            pattern.len(),
            lang.bytes(pattern.len() as u64)
        )
    };
    #[cfg(test)]
    if FAIL_NEXT_PATTERN_COPY.replace(false) {
        return Err(error());
    }
    let mut owned = Vec::new();
    owned
        .try_reserve_exact(pattern.len())
        .map_err(|_| error())?;
    owned.extend_from_slice(pattern);
    Ok(owned)
}

pub(super) fn dual(n: u64) -> String {
    format!("0x{n:X} ({n})")
}
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
pub(super) fn fresh_key(ctx: &egui::Context, key: Key) -> bool {
    ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key:k, pressed:true, repeat:false, modifiers, .. } if *k == key && *modifiers == Modifiers::NONE)))
}
pub(super) fn repeated_confirmation(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Key {
                    key: Key::Enter | Key::Space,
                    pressed: true,
                    repeat: true,
                    ..
                }
            )
        })
    })
}
pub(super) fn singleline(ui: &mut egui::Ui, value: &mut String) -> egui::WidgetAtomResponse {
    super::transfer_dialog::show_field(ui, egui::TextEdit::singleline(value)).response
}

pub(super) fn input(ui: &mut egui::Ui, value: &mut String, enter: bool) -> (bool, bool) {
    let r = singleline(ui, value);
    (enter && (r.has_focus() || r.lost_focus()), r.changed())
}
fn pattern_input_id() -> egui::Id {
    egui::Id::unique("sequence-pattern-input")
}
fn quantity_input_id() -> egui::Id {
    egui::Id::unique("sequence-quantity-input")
}

fn restore_field_focus(
    ui: &mut egui::Ui,
    id: egui::Id,
    restore: &mut Option<egui::Id>,
    response: Option<&egui::Response>,
) {
    if *restore != Some(id) {
        return;
    }
    // A new in-window press supersedes automatic focus restoration.
    if ui.input(|i| i.pointer.any_pressed()) {
        *restore = None;
        return;
    }
    ui.memory_mut(|m| m.request_focus(id));
    if let Some(r) = response {
        r.scroll_to_me(Some(egui::Align::Center));
        if ui.is_visible() {
            *restore = None;
        }
    }
}

fn pattern_field(
    ui: &mut egui::Ui,
    text: &mut String,
    fresh: bool,
    stable: bool,
    restore: &mut Option<egui::Id>,
) -> bool {
    let edit = egui::TextEdit::multiline(text)
        .desired_rows(2)
        .desired_width(f32::INFINITY);
    let edit = if stable {
        edit.id(pattern_input_id())
    } else {
        edit
    };
    if stable {
        restore_field_focus(ui, pattern_input_id(), restore, None);
    }
    let mut output = super::transfer_dialog::show_field(ui, edit);
    if stable {
        restore_field_focus(ui, pattern_input_id(), restore, Some(&output.response));
    }
    if fresh {
        output.response.request_focus();
        // The first grid nibble is already in the field, not a replayed
        // Text event. Place the caret after it.
        output
            .state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(text.chars().count()),
            )));
        output.state.store(ui.ctx(), output.response.id);
    }
    output.response.changed()
}
pub(super) fn edit_color(ui: &egui::Ui, insert: bool) -> egui::Color32 {
    match (ui.visuals().dark_mode, insert) {
        (true, true) => egui::Color32::from_rgb(92, 213, 173),
        (false, true) => egui::Color32::from_rgb(0, 105, 76),
        (true, false) => egui::Color32::from_rgb(255, 172, 92),
        (false, false) => egui::Color32::from_rgb(154, 65, 0),
    }
}
pub(super) fn sample(
    ui: &mut egui::Ui,
    first: &[u8],
    last: &[u8],
    omitted: u64,
    color: egui::Color32,
) {
    ui.colored_label(color, hex(first));
    if omitted > 0 {
        ui.label(format!("… {} B", dual(omitted)));
    }
    if !last.is_empty() {
        ui.colored_label(color, hex(last));
    }
}
pub(super) fn sparse_sample(
    ui: &mut egui::Ui,
    first: &[Option<u8>],
    last: &[Option<u8>],
    omitted: u64,
    color: egui::Color32,
) {
    let format = |cells: &[Option<u8>]| {
        cells
            .iter()
            .map(|v| v.map_or_else(|| "—".into(), |b| format!("{b:02X}")))
            .collect::<Vec<_>>()
            .join(" ")
    };
    ui.colored_label(color, format(first));
    if omitted > 0 {
        ui.label(format!("… {} B", dual(omitted)));
    }
    if !last.is_empty() {
        ui.colored_label(color, format(last));
    }
}
pub(super) fn hex_shift_warning(lang: Lang) -> &'static str {
    lang.text(
        "位移不修正指標、跳址目標或 03/05 起始記錄",
        "Shift does not update pointers, jump targets or 03/05 start records",
    )
}
pub(super) fn sparse_info(lang: Lang, ui: &mut egui::Ui, p: &EditPreview) {
    if let Some(s) = &p.sparse {
        ui.label(tr!(
            lang,
            "有效資料：{} → {} {}",
            "Defined: {} → {} {}",
            dual(s.old_defined),
            dual(s.new_defined),
            lang.bytes(s.new_defined)
        ));
        if s.moved_segments > 0 {
            ui.label(tr!(
                lang,
                "移動區段：{} · 位移：{} {}",
                "Moved segments: {} · Shift: {} {}",
                s.moved_segments,
                dual(s.shift_bytes),
                lang.bytes(s.shift_bytes)
            ));
            ui.label(hex_shift_warning(lang));
        } else if p.operation != bineditor_tool_core::EditOperation::Overwrite {
            ui.label(tr!(
                lang,
                "處理長度：{} {} · 無搬移",
                "Operation length: {} {} · No movement",
                dual(p.range.len()),
                lang.bytes(p.range.len())
            ));
        }
        if p.operation == bineditor_tool_core::EditOperation::Delete {
            ui.label(tr!(
                lang,
                "移除：{} {} · 未定義：{}",
                "Removed: {} {} · Gaps: {}",
                dual(s.removed_defined),
                lang.bytes(s.removed_defined),
                dual(p.range.len() - s.removed_defined)
            ));
        } else {
            ui.label(tr!(
                lang,
                "新增有效資料：{} {}",
                "Newly defined: {} {}",
                dual(s.new_defined - s.old_defined),
                lang.bytes(s.new_defined - s.old_defined)
            ));
        }
        for (label, r) in [
            (lang.text("修改前", "Before"), s.old_bounds),
            (lang.text("修改後", "After"), s.new_bounds),
        ] {
            ui.label(if r.is_empty() {
                format!("{label}: 0 {}", lang.bytes(0))
            } else {
                format!("{label}: 0x{:X}–0x{:X}", r.start(), r.end() - 1)
            });
        }
    }
}
fn pattern_sample(len: u64, pattern: &[u8]) -> (Vec<u8>, Vec<u8>, u64) {
    let first_len = len.min(8);
    let last_len = (len - first_len).min(8);
    let at = |i: u64| pattern[(i % pattern.len() as u64) as usize];
    (
        (0..first_len).map(at).collect(),
        ((len - last_len)..len).map(at).collect(),
        len - first_len - last_len,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogAction {
    Keep,
    Close,
    Pending,
}
pub(super) struct NewDialog {
    pub size: String,
    pattern: String,
    parsed: ParsedPattern,
    pub unit: AddressUnit,
    pub inclusive_end: bool,
    radix: Radix,
    fresh: bool,
    error: Option<Message>,
}
impl Default for NewDialog {
    fn default() -> Self {
        Self {
            size: "1".into(),
            pattern: "20".into(),
            parsed: ParsedPattern::default(),
            unit: AddressUnit::Byte,
            inclusive_end: false,
            radix: Radix::Dec,
            fresh: true,
            error: None,
        }
    }
}
impl NewDialog {
    pub(super) fn set_pattern(&mut self, text: &str) {
        self.pattern = text.to_owned();
        self.parsed.invalidate();
        self.error = None;
    }
    pub(super) fn retry(&mut self, error: Message) {
        self.error = Some(error);
    }
    fn calculate(&self) -> Result<(u64, &[u8]), Message> {
        let v = model::parse(&self.size, self.radix)?;
        let n = if self.inclusive_end {
            self.unit
                .inclusive_end_length(v)
                .map_err(|_| msg!("數值溢位", "Number overflow"))?
        } else {
            v
        };
        if n == 0 || n > EDIT_LIMIT {
            return Err(msg!(
                "大小無效：1 … {EDIT_LIMIT} 位元組",
                "Invalid size: 1 … {EDIT_LIMIT} Bytes"
            ));
        }
        let pattern = self.parsed.bytes()?;
        Ok((n, pattern))
    }
    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ws: &mut Workspace,
        ime: bool,
        allow_submit: bool,
    ) -> DialogAction {
        let lang = ws.lang;
        let enter = fresh_key(ui.ctx(), Key::Enter);
        let mut move_focus = false;
        let old_radix = self.radix;
        let old_value = model::parse(&self.size, old_radix).ok();
        let before = (self.inclusive_end, self.unit, self.radix);
        let mut input_changed = false;
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() * 0.62).clamp(100., 400.))
            .show(ui, |ui| {
                let mut fields = |ui: &mut egui::Ui, d: &mut Self| {
                    ui.horizontal_wrapped(|ui| {
                        radio_value(
                            ui,
                            &mut d.inclusive_end,
                            false,
                            lang.text("大小（位元組）", "Size (Bytes)"),
                        );
                        radio_value(
                            ui,
                            &mut d.inclusive_end,
                            true,
                            lang.text("最後一個位址", "Last address"),
                        );
                    });
                    ui.horizontal(|ui| {
                        segment_value(ui, &mut d.radix, Radix::Dec, "DEC");
                        segment_value(ui, &mut d.radix, Radix::Hex, "HEX");
                        details::hint(ui, lang.text(
                            "大小 =（最後位址 + 1）× 每位址位元組數。",
                            "Size is the last address plus one, multiplied by bytes per address.",
                        ));
                        if d.inclusive_end {
                            egui::ComboBox::from_id_salt("new-unit")
                                .selected_text(
                                    unit_options(lang)
                                        .iter()
                                        .find(|(u, _)| *u == d.unit)
                                        .unwrap()
                                        .1,
                                )
                                .show_ui(ui, |ui| {
                                    for (u, label) in unit_options(lang) {
                                        ui.selectable_value(&mut d.unit, u, label);
                                    }
                                });
                        }
                    });
                    if old_radix != d.radix
                        && let Some(v) = old_value
                    {
                        d.size = if d.radix == Radix::Hex {
                            format!("{v:X}")
                        } else {
                            v.to_string()
                        };
                    }
                    let r = singleline(ui, &mut d.size);
                    if std::mem::take(&mut d.fresh) {
                        r.request_focus();
                    }
                    let field_enter = enter && (r.has_focus() || r.lost_focus());
                    details::field(ui,lang.text("初始填值 (HEX)", "Initial pattern (HEX)"),lang.text("循環填入完整 HEX 位元組，最後一組只取需要的部分。","Repeat complete hex bytes and use only as much of the final group as fits."));
                    let pattern_changed =
                        pattern_field(ui, &mut d.pattern, false, false, &mut None);
                    if pattern_changed {
                        d.parsed.invalidate();
                    }
                    input_changed |= r.changed() || pattern_changed;
                    d.parsed.ensure(&d.pattern);

                    field_enter
                };
                let preview = |ui: &mut egui::Ui, d: &Self| match d.calculate() {
                    Ok((n, pattern)) => {
                        ui.label(tr!(
                            lang,
                            "結果大小：{} {}",
                            "Result size: {} {}",
                            dual(n),
                            lang.bytes(n)
                        ));
                        ui.label(tr!(
                            lang,
                            "新增：位元組 0x0～0x{:X}",
                            "Added: Byte 0x0～0x{:X}",
                            n - 1
                        ));
                        let (first, last, omitted) = pattern_sample(n, pattern);
                        sample(ui, &first, &last, omitted, edit_color(ui, true));
                    }
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
                    }
                };
                if ui.available_width() >= 580. {
                    ui.columns(2, |cols| {
                        move_focus = fields(&mut cols[0], self);
                        preview(&mut cols[1], self);
                    });
                } else {
                    move_focus = fields(ui, self);
                    ui.separator();
                    preview(ui, self);
                }
            });
        if input_changed || before != (self.inclusive_end, self.unit, self.radix) {
            self.error = None;
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
        }
        let valid = self.calculate().is_ok();
        let mut action = DialogAction::Keep;
        super::dialog_actions(ui, |ui| {
            let able = valid && !ime && !ws.editing() && allow_submit && !ws.field_submit_blocked;
            let submit = ui.add_enabled(able, egui::Button::new(lang.text("建立", "Create")));
            if move_focus && able {
                submit.request_focus();
            }
            if submit.clicked() && able && !move_focus && !repeated_confirmation(ui.ctx()) {
                let result = self
                    .calculate()
                    .and_then(|(n, p)| Ok((n, copy_pattern(p)?)));
                match result.and_then(|(n, p)| {
                    ws.new_bin(n, p, self.unit, ui.ctx())
                        .map_err(|e| Message::error(&e))
                }) {
                    Ok(()) => {
                        action = if ws.completion_pending() {
                            DialogAction::Pending
                        } else {
                            DialogAction::Close
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            if self.parsed.allocation_failed()
                && ui.button(lang.text("重試預覽", "Retry preview")).clicked()
            {
                self.parsed.invalidate();
                self.error = None;
                ui.ctx().request_repaint();
            }
            if ui.button(lang.text("取消", "Cancel")).clicked() {
                action = DialogAction::Close;
            }
        });
        action
    }
}

struct Params {
    pattern: String,
    quantity: String,
    radix: Radix,
    amount: Amount,
    kind: EditKind,
    append: bool,
}
struct Request<'a> {
    start: u64,
    length: u64,
    pattern: &'a [u8],
}
// Preview metadata is bounded; keep it inline rather than add an infallible
// heap allocation on the allocation-failure-sensitive preview path.
#[allow(
    clippy::large_enum_variant,
    reason = "bounded preview metadata; no extra heap allocation"
)]
enum State {
    Idle,
    Pending(u64),
    Ready(EditPreview),
    Error(Message),
}
pub(super) struct PatternDialog {
    pub target: EditTarget,
    pub name: Message,
    pub inline: bool,
    pub sequence: bool,
    params: Params,
    parsed: ParsedPattern,
    state: State,
    confirmed: bool,
    fresh: bool,
    restore_focus: Option<egui::Id>,
    rounding: Option<(u64, u64, u64)>,
    error: Option<Message>,
}
impl PatternDialog {
    pub(super) fn new(
        target: EditTarget,
        name: Message,
        kind: EditKind,
        inline: bool,
        append: bool,
        initial: String,
    ) -> Self {
        Self {
            target,
            name,
            inline,
            sequence: inline,
            params: Params {
                pattern: initial,
                quantity: "1".into(),
                radix: Radix::Dec,
                amount: Amount::Groups,
                kind,
                append,
            },
            parsed: ParsedPattern::default(),
            state: State::Idle,
            confirmed: false,
            fresh: true,
            restore_focus: None,
            rounding: None,
            error: None,
        }
    }
    pub(super) fn restore_field_after_help(&mut self, id: egui::Id) {
        if id == pattern_input_id() || id == quantity_input_id() {
            self.restore_focus = Some(id);
        }
    }
    #[cfg(test)]
    pub(super) fn pattern_for_test(&self) -> &str {
        &self.params.pattern
    }
    pub(super) fn float(&mut self, ctx: &egui::Context) {
        self.inline = false;
        self.restore_focus = ctx
            .memory(|m| m.focused())
            .filter(|id| *id == pattern_input_id() || *id == quantity_input_id());
    }

    pub(super) fn first_frame_digit(&mut self, n: u8) {
        if self.fresh && self.sequence {
            self.params
                .pattern
                .push(char::from_digit(n as u32, 16).unwrap().to_ascii_uppercase());
            self.parsed.invalidate();
        }
    }
    pub(super) fn cancel(&mut self, ws: &mut Workspace) {
        if let State::Pending(serial) = self.state {
            ws.cancel_preview(serial);
        }
        self.state = State::Idle;
        self.confirmed = false;
    }
    pub(super) fn retry(&mut self, ws: &mut Workspace, error: Message) {
        self.cancel(ws);
        self.fresh = true;
        self.error = Some(error);
    }
    fn request(&self) -> Result<Request<'_>, Message> {
        let pattern = self.parsed.bytes()?;
        let start = if self.params.append && self.params.kind == EditKind::Insert {
            self.target.append
        } else if let Some(s) = self.target.selection {
            s.range().start()
        } else if self.params.kind == EditKind::Insert
            && self.target.format == bineditor_tool_core::Format::Binary
        {
            self.target.append
        } else {
            return Err(msg!("無選區", "No selection"));
        };
        let length = if self.params.kind == EditKind::Fill {
            self.target
                .selection
                .map(|s| s.range().len())
                .ok_or(msg!("無選區", "No selection"))?
        } else {
            match self.params.amount {
                Amount::Groups => checked_group_length(
                    model::parse(&self.params.quantity, self.params.radix)?,
                    pattern.len() as u64,
                )
                .map_err(|_| msg!("數值溢位", "Number overflow"))?,
                Amount::Bytes => model::parse(&self.params.quantity, self.params.radix)?,
            }
        };
        if length == 0 || length > EDIT_LIMIT {
            return Err(msg!(
                "長度無效：1 … {EDIT_LIMIT} 位元組",
                "Invalid length: 1 … {EDIT_LIMIT} Bytes"
            ));
        }
        Ok(Request {
            start,
            length,
            pattern,
        })
    }
    fn outside(&self, preview: &EditPreview) -> u64 {
        self.target
            .selection
            .filter(|s| s.range().len() > 1)
            .map_or(0, |s| {
                let r = s.range();
                let overlap = preview
                    .range
                    .end()
                    .min(r.end())
                    .saturating_sub(preview.range.start().max(r.start()));
                preview.range.len() - overlap
            })
    }
    fn observe(&mut self, ws: &mut Workspace, changed: bool) {
        if changed {
            self.cancel(ws);
            self.error = None;
        }
        if let State::Pending(serial) = self.state
            && let Some(r) = ws.take_preview(serial)
        {
            self.state = match r {
                Ok(p) => State::Ready(p),
                Err(e) => State::Error(pattern_error(
                    self.params.kind.mode(),
                    &e,
                    self.target.format == bineditor_tool_core::Format::IntelHex,
                )),
            };
        }
        if !ws.target_valid(self.target) {
            self.cancel(ws);
            self.state = State::Error(msg!("目標已變更", "Target changed"));
        }
    }
    fn update_preview(&mut self, ws: &mut Workspace, ctx: &egui::Context) {
        if !matches!(self.state, State::Idle) || ws.editing() || self.rounding.is_some() {
            return;
        }
        self.state = match self
            .request()
            .and_then(|r| Ok((r.start, r.length, copy_pattern(r.pattern)?)))
        {
            Err(e) => State::Error(e),
            Ok((start, length, pattern)) => match ws.request_preview(
                self.target,
                start,
                pattern,
                length,
                self.params.kind.mode(),
                ctx,
            ) {
                Ok(PreviewResult::Ready(p)) => State::Ready(p),
                Ok(PreviewResult::Pending(serial)) => State::Pending(serial),
                Err(e) => State::Error(pattern_error(
                    self.params.kind.mode(),
                    &e,
                    self.target.format == bineditor_tool_core::Format::IntelHex,
                )),
            },
        };
    }
    fn controls(&mut self, lang: Lang, ui: &mut egui::Ui, enter: bool) -> (bool, bool) {
        let before = (
            self.params.kind,
            self.params.append,
            self.params.amount,
            self.params.radix,
            self.rounding,
        );
        let mut quantity_changed = false;
        ui.horizontal_wrapped(|ui| {
            for kind in [EditKind::Overwrite, EditKind::Insert, EditKind::Fill] {
                segment_value(ui,&mut self.params.kind, kind, kind.label(lang));
            }
            details::hint(ui, lang.text(
                "插入從選區起點開始，追加則從最後一個 Byte 之後開始。填滿 3 Bytes 時，37 84 會寫成 37 84 37。",
                "Insert starts at the selection. Append starts after the last byte. Filling 3 bytes with 37 84 writes 37 84 37.",
            ));
            if self.params.kind == EditKind::Insert {
                ui.add(check_box(&mut self.params.append,lang.text("檔尾追加","Append at EOF")));
            } else { self.params.append=false; }
        });
        ui.label(match self.params.kind {
            EditKind::Overwrite => lang.text(
                "覆寫原有資料，長度不變。",
                "Overwrite without changing length.",
            ),
            EditKind::Insert if self.params.append => lang.text(
                "從最後一個 Byte 之後開始寫入。",
                "Write after the last byte.",
            ),
            EditKind::Insert => lang.text(
                "插入後，後續資料向後移動。",
                "Insert and shift following bytes forward.",
            ),
            EditKind::Fill => lang.text(
                "循環寫入，只覆寫目前選區。",
                "Repeat the pattern over the selection only.",
            ),
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(lang.text("HEX 序列", "HEX pattern"));
            details::hint(
                ui,
                lang.text(
                    "每兩位 HEX 表示一個 Byte。",
                    "Two hex digits form one byte.",
                ),
            );
            ui.weak(lang.text("例如 3784 或 37 84", "e.g. 3784 or 37 84"));
        });
        let pattern_changed = pattern_field(
            ui,
            &mut self.params.pattern,
            std::mem::take(&mut self.fresh),
            true,
            &mut self.restore_focus,
        );
        if self.params.kind == EditKind::Fill && self.restore_focus == Some(quantity_input_id()) {
            self.restore_focus = None;
        }
        if pattern_changed {
            self.rounding = None;
            self.parsed.invalidate();
        }
        self.parsed.ensure(&self.params.pattern);
        let mut move_focus = false;
        let group_size = self
            .parsed
            .bytes()
            .ok()
            .map(|p| p.len() as u64)
            .filter(|&n| n > 0);
        if self.params.kind != EditKind::Fill {
            let old_radix = self.params.radix;
            ui.horizontal_wrapped(|ui|{
                ui.label(lang.text("寫入長度","Write length"));
                details::hint(ui, lang.text(
                    "組數只寫完整序列。總長度可寫入部分尾組，例如 37 84 指定 5 Bytes 得到 37 84 37 84 37。",
                    "Groups repeat the entire pattern. Total Bytes can end partway through a group. For 5 bytes, 37 84 becomes 37 84 37 84 37.",
                ));
                segment_value(ui,&mut self.params.radix,Radix::Dec,"DEC");
                segment_value(ui,&mut self.params.radix,Radix::Hex,"HEX");
                if let Some(n)=group_size {ui.label(tr!(lang,"每組 {n} B","{n} B/group"));}
            });
            let radix = self.params.radix;
            if radix != old_radix
                && let Ok(v) = model::parse(&self.params.quantity, old_radix)
            {
                self.params.quantity = number(v, radix);
            }
            let mut choice = self.params.amount;
            for (amount, label) in [
                (Amount::Groups, lang.text("指定組數", "Groups")),
                (Amount::Bytes, lang.text("指定總長度", "Total Bytes")),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.allocate_ui(egui::vec2(140., ui.spacing().interact_size.y), |ui| {
                        ui.set_min_width(126.);
                        radio_value(ui, &mut choice, amount, label);
                    });
                    if amount == self.params.amount {
                        let id = quantity_input_id();
                        restore_field_focus(ui, id, &mut self.restore_focus, None);
                        let response = super::transfer_dialog::show_field(
                            ui,
                            egui::TextEdit::singleline(&mut self.params.quantity)
                                .desired_width(188.)
                                .id(id),
                        )
                        .response;
                        restore_field_focus(ui, id, &mut self.restore_focus, Some(&response));
                        move_focus = enter && (response.has_focus() || response.lost_focus());
                        quantity_changed = response.changed();
                        if quantity_changed {
                            self.rounding = None;
                        }
                    } else {
                        let v = model::parse(&self.params.quantity, radix).ok();
                        let converted = group_size.zip(v).and_then(|(n, v)| match amount {
                            Amount::Groups => (v % n == 0).then_some(v / n),
                            Amount::Bytes => checked_group_length(v, n).ok(),
                        });
                        let mut text = converted
                            .map(|v| number(v, radix))
                            .unwrap_or_else(|| "—".into());
                        ui.add(
                            egui::TextEdit::singleline(&mut text)
                                .desired_width(188.)
                                .interactive(false),
                        );
                    }
                });
            }
            if choice != self.params.amount {
                self.rounding = None;
                let value = model::parse(&self.params.quantity, radix).ok();
                if let Some((n, v)) = group_size.zip(value) {
                    if choice == Amount::Groups && v % n != 0 {
                        let lower = v / n;
                        if let Some(upper) = (lower + 1).checked_mul(n) {
                            self.rounding = Some((lower, lower * n, upper));
                        }
                    } else {
                        let next = if choice == Amount::Bytes {
                            checked_group_length(v, n).ok()
                        } else {
                            Some(v / n)
                        };
                        if let Some(next) = next {
                            self.params.amount = choice;
                            self.params.quantity = number(next, radix);
                        }
                    }
                } else {
                    self.params.amount = choice;
                }
                ui.ctx().request_repaint();
            }
            if let Some((lower, lower_bytes, upper_bytes)) = self.rounding {
                ui.label(lang.text(
                    "選擇組數，不自動調整長度",
                    "Choose groups. Length is not rounded automatically.",
                ));
                ui.horizontal_wrapped(|ui| {
                    let display = |v| {
                        if radix == Radix::Hex {
                            format!("0x{v:X}")
                        } else {
                            number(v, radix)
                        }
                    };
                    for (g, n) in [(lower, lower_bytes), (lower + 1, upper_bytes)] {
                        if ui
                            .add_enabled(
                                g > 0 && n <= EDIT_LIMIT,
                                egui::Button::new(tr!(
                                    lang,
                                    "{} {} = {} {}",
                                    "{} {} = {} {}",
                                    display(g),
                                    lang.text("組", if g == 1 { "group" } else { "groups" }),
                                    display(n),
                                    lang.bytes(n)
                                )),
                            )
                            .clicked()
                        {
                            self.params.amount = Amount::Groups;
                            self.params.quantity = number(g, radix);
                            self.rounding = None;
                        }
                    }
                    if ui
                        .button(lang.text("保留總長度", "Keep total Bytes"))
                        .clicked()
                    {
                        self.rounding = None;
                    }
                });
            }
        } else {
            self.rounding = None;
            if let Some(s) = self.target.selection {
                let n = s.range().len();
                ui.label(tr!(lang, "選區長度：{n} B", "Selection length: {n} B"));
            }
        }
        (
            move_focus,
            quantity_changed
                || pattern_changed
                || before
                    != (
                        self.params.kind,
                        self.params.append,
                        self.params.amount,
                        self.params.radix,
                        self.rounding,
                    ),
        )
    }
    #[cfg(test)]
    pub(super) fn ready_preview(&self) -> Option<&EditPreview> {
        match &self.state {
            State::Ready(preview) => Some(preview),
            _ => None,
        }
    }
    pub(super) fn work(&self) -> Option<u64> {
        if let State::Pending(id) = self.state {
            Some(id)
        } else {
            None
        }
    }
    fn preview_ui(&self, lang: Lang, ui: &mut egui::Ui, ws: &Workspace) {
        ui.label(tr!(lang, "目標：{}", "Target: {}", self.name.get(lang)));
        match &self.state {
            State::Idle => {
                ui.label(lang.text("等待預覽", "Waiting for preview"));
            }
            State::Pending(_) => {
                ui.label(lang.text("等待預覽", "Waiting for preview"));
                if let Some(report) = ws.progress().filter(|r| r.serial == self.work()) {
                    super::progress_label(ui, lang, report);
                }
            }
            State::Error(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
            }
            State::Ready(p) => {
                if let Ok(bytes) = self.parsed.bytes() {
                    let n = bytes.len() as u64;
                    let groups = p.range.len() / n;
                    let tail = p.range.len() % n;
                    ui.label(tr!(
                        lang,
                        "每組 {n} B × {groups} 組 + {tail} B",
                        "{n} B × {groups} + {tail} B"
                    ));
                }
                ui.label(format!(
                    "{} · {} 0x{:X}～0x{:X}",
                    self.params.kind.label(lang),
                    lang.text("位元組", "Byte"),
                    p.range.start(),
                    p.range.end() - 1
                ));
                ui.label(tr!(
                    lang,
                    "寫入：{} {} · 改值：{}",
                    "Write: {} {} · Changed: {}",
                    dual(p.range.len()),
                    lang.bytes(p.range.len()),
                    dual(p.changed_bytes)
                ));
                ui.label(tr!(
                    lang,
                    "長度：{} → {} {}",
                    "Length: {} → {} {}",
                    dual(p.old_len),
                    dual(p.new_len),
                    lang.bytes(p.new_len)
                ));
                sparse_info(lang, ui, p);
                if let Some(r) = p.moved_range {
                    ui.colored_label(
                        if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(118, 176, 255)
                        } else {
                            egui::Color32::from_rgb(25, 80, 164)
                        },
                        tr!(
                            lang,
                            "移動：0x{:X}～0x{:X} → 0x{:X}～0x{:X}，{} {}",
                            "Move: 0x{:X}～0x{:X} → 0x{:X}～0x{:X}, {} {}",
                            r.start(),
                            r.end() - 1,
                            r.start() + p.range.len(),
                            r.end() - 1 + p.range.len(),
                            dual(p.moved_bytes),
                            lang.bytes(p.moved_bytes)
                        ),
                    );
                }
                if self.target.selection.is_some_and(|s| s.range().len() > 1) {
                    ui.label(tr!(
                        lang,
                        "選區外：{} {}",
                        "Outside selection: {} {}",
                        dual(self.outside(p)),
                        lang.bytes(self.outside(p))
                    ));
                } else {
                    ui.label(if self.params.append {
                        lang.text("檔尾起點", "Starting at EOF")
                    } else {
                        lang.text("游標起點", "Starting at cursor")
                    });
                }
                if p.changed_bytes == 0 && p.mode == EditMode::Overwrite {
                    ui.label(lang.text("無變更", "No change"));
                }
                ui.label(lang.text("修改前", "Before"));
                if let Some(s) = &p.sparse
                    && !s.before_cells.is_empty()
                {
                    sparse_sample(
                        ui,
                        &s.before_cells,
                        &s.before_tail,
                        p.before_omitted,
                        ui.visuals().text_color(),
                    );
                } else if p.before_first.is_empty() {
                    ui.label(lang.text("無原值", "No previous Bytes"));
                } else {
                    sample(
                        ui,
                        &p.before_first,
                        &p.before_last,
                        p.before_omitted,
                        ui.visuals().text_color(),
                    );
                }
                ui.label(lang.text("修改後", "After"));
                let color = edit_color(ui, p.mode == EditMode::Insert);
                sample(ui, &p.first, &p.last, p.omitted, color);
                ui.label(lang.text(
                    "保留：寫入及移動範圍外不變",
                    "Retained: unchanged outside write or moved range",
                ));
                ui.label(tr!(
                    lang,
                    "歷史資料：{} {}，提交時檢查配置",
                    "History payload: {} {}, allocation checked at commit",
                    dual(p.history_payload_bytes),
                    lang.bytes(p.history_payload_bytes)
                ));
                if let Some(sel) = self.target.selection {
                    ui.label(tr!(
                        lang,
                        "原選區：0x{:X}～0x{:X}",
                        "Original selection: 0x{:X}～0x{:X}",
                        sel.range().start(),
                        sel.range().end() - 1
                    ));
                }
            }
        }
    }
    // Keep one stable docked height for all ordinary modes. The largest
    // normal form contains the mode, append, pattern label, two-line editor,
    // impact, radix and two quantity rows. Long preview/error/rounding text scrolls.
    pub(super) fn minimum_docked_height(ui: &egui::Ui) -> f32 {
        let body = ui.text_style_height(&egui::TextStyle::Body);
        let row = body.max(ui.spacing().interact_size.y) + ui.spacing().item_spacing.y;
        let editor = body * 2. + ui.spacing().button_padding.y * 2. + ui.spacing().item_spacing.y;
        let heading = ui.text_style_height(&egui::TextStyle::Heading) + ui.spacing().item_spacing.y;
        let preview = if ui.available_width() < 800. {
            row * 2.
        } else {
            0.
        };
        heading + row * 9. + editor + preview + 24.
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
        if self.inline {
            ui.heading(if self.sequence {
                lang.text("序列寫入", "Sequence write")
            } else {
                lang.text("重複寫入", "Repeat write")
            });
        }
        let available = ui.available_width();
        // Keep the bottom confirmation and actions visible even when the
        // two excerpts fill the scroll area, a retry adds an error, or the
        // original multi-Byte selection needs an outside-range confirmation.
        let row = ui
            .text_style_height(&egui::TextStyle::Body)
            .max(ui.spacing().interact_size.y)
            + ui.spacing().item_spacing.y;
        let footer =
            // Include dialog_actions padding. Otherwise a one-point overflow
            // per frame can grow a resizable bottom panel up to its maximum.
            4. + row + if self.error.is_some() {
                42. + ui.spacing().item_spacing.y
            } else {
                0.
            } + if self.target.selection.is_some_and(|s| s.range().len() > 1) {
                row
            } else {
                0.
            } + ui.spacing().item_spacing.y;
        let height = if self.inline {
            (ui.available_height() - footer).max(36.)
        } else {
            (ctx.content_rect().height() * 0.51)
                .min((ui.available_height() - footer).max(64.))
                .clamp(64., 360.)
        };
        if available >= 780. {
            ui.columns(2, |cols| {
                egui::ScrollArea::vertical()
                    .id_salt("sequence-controls")
                    .auto_shrink([false, false])
                    .max_height(height)
                    .show(&mut cols[0], |ui| {
                        let changed;
                        (move_focus, changed) = self.controls(lang, ui, enter);
                        self.observe(ws, changed);
                        if allow_submit {
                            self.update_preview(ws, &ctx);
                        }
                    });
                egui::ScrollArea::vertical()
                    .id_salt("sequence-preview")
                    .auto_shrink([false, false])
                    .max_height(height)
                    .show(&mut cols[1], |ui| self.preview_ui(lang, ui, ws));
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("sequence-controls-preview")
                .max_height(height)
                .show(ui, |ui| {
                    let changed;
                    (move_focus, changed) = self.controls(lang, ui, enter);
                    self.observe(ws, changed);
                    if allow_submit {
                        self.update_preview(ws, &ctx);
                    }
                    ui.separator();
                    self.preview_ui(lang, ui, ws);
                });
        }
        let outside = match &self.state {
            State::Ready(p) => self.outside(p),
            _ => 0,
        };
        if ws.field_submit_blocked {
            self.confirmed = false;
        }
        if outside > 0 {
            ui.add_enabled(
                !ws.field_submit_blocked,
                check_box(
                    &mut self.confirmed,
                    tr!(
                        lang,
                        "確認額外寫入：{outside} {}",
                        "Confirm outside selection: {outside} {}",
                        lang.bytes(outside)
                    ),
                ),
            );
        }
        if let Some(e) = &self.error {
            egui::ScrollArea::vertical()
                .id_salt("pattern-error")
                .max_height(42.)
                .show(ui, |ui| {
                    ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
                });
        }
        let mut action = DialogAction::Keep;
        super::dialog_actions(ui, |ui| {
            let enabled = !ws.field_submit_blocked
                && matches!(self.state, State::Ready(_))
                && self.rounding.is_none()
                && (outside == 0 || self.confirmed)
                && !ime
                && !ws.editing()
                && allow_submit;
            let label = match &self.state {
                State::Ready(p) => format!(
                    "{} {} {}",
                    self.params.kind.label(lang),
                    p.range.len(),
                    lang.bytes(p.range.len())
                ),
                _ => lang.text("套用", "Apply").into(),
            };
            let response = ui.add_enabled(enabled, egui::Button::new(label));
            if move_focus && enabled {
                response.request_focus();
            }
            if response.clicked()
                && !move_focus
                && !repeated_confirmation(&ctx)
                && enabled
                && let State::Ready(p) = &self.state
            {
                let result = self.request().and_then(|r| copy_pattern(r.pattern));
                match result.and_then(|pattern| {
                    ws.submit(self.target, p, pattern, &ctx).map_err(|e| {
                        pattern_error(
                            self.params.kind.mode(),
                            &e,
                            self.target.format == bineditor_tool_core::Format::IntelHex,
                        )
                    })
                }) {
                    Ok(()) => {
                        action = if ws.completion_pending() {
                            DialogAction::Pending
                        } else {
                            DialogAction::Close
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            if matches!(self.state, State::Error(_))
                && ui.button(lang.text("重試預覽", "Retry preview")).clicked()
            {
                self.cancel(ws);
                if self.parsed.bytes().is_err() {
                    self.parsed.invalidate();
                }
                self.error = None;
                ctx.request_repaint();
            }
            if ui.button(lang.text("取消", "Cancel")).clicked() {
                self.cancel(ws);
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
    fn phase3b_overwrite_error_guidance_is_specific() {
        let error = Error::OutOfBounds {
            requested: bineditor_tool_core::ByteRange::new(3, 5).unwrap(),
            bounds: bineditor_tool_core::ByteRange::new(0, 4).unwrap(),
        };
        let hint = pattern_error(EditMode::Overwrite, &error, false);
        assert!(hint.en.contains("Expand file first"));
        assert!(hint.en.contains("0x3～0x4"));
        assert!(hint.en.contains("EOF 0x3"));
        assert!(hint.en.contains("Missing 0x1 (1) Byte"));
        assert!(!hint.en.contains("ByteRange"));
        assert_eq!(
            pattern_error(EditMode::Insert, &error, false),
            Message::error(&error)
        );
        for error in [
            Error::StaleEdit,
            Error::Cancelled,
            Error::Overflow,
            Error::InvalidPattern,
            Error::EditUnavailable,
            Error::ResourceLimit {
                requested: EDIT_LIMIT + 1,
                limit: EDIT_LIMIT,
            },
        ] {
            assert_eq!(
                pattern_error(EditMode::Overwrite, &error, false),
                Message::error(&error)
            );
        }
    }
    #[test]
    fn phase3b_new_size_preview_checks_inclusive_end_overflow_and_partial_unit() {
        let mut d = NewDialog {
            radix: Radix::Hex,
            inclusive_end: true,
            unit: AddressUnit::TwoBytes,
            size: "FF".into(),
            ..NewDialog::default()
        };
        d.parsed.ensure(&d.pattern);
        assert_eq!(d.calculate().unwrap().0, 512);
        d.unit = AddressUnit::FourBytes;
        d.size = "0".into();
        assert_eq!(d.calculate().unwrap().0, 4);
        d.inclusive_end = false;
        d.size = "5".into();
        d.pattern = "FF 03".into();
        d.parsed.invalidate();
        d.parsed.ensure(&d.pattern);
        let (len, p) = d.calculate().unwrap();
        assert_eq!(len, 5);
        assert_eq!(
            pattern_sample(len, p),
            (vec![0xff, 3, 0xff, 3, 0xff], vec![], 0)
        );
        d.size = "0".into();
        assert!(d.calculate().is_err());
        d.size = "-1".into();
        assert!(d.calculate().is_err());
        d.radix = Radix::Dec;
        d.size = (EDIT_LIMIT + 1).to_string();
        assert!(d.calculate().is_err());
        d.inclusive_end = true;
        d.size = u64::MAX.to_string();
        assert!(d.calculate().is_err());
        d.size = (u64::MAX / 2).to_string();
        assert!(d.calculate().is_err());
        d.size = "1".into();
        d.pattern = "A B".into();
        d.parsed.invalidate();
        d.parsed.ensure(&d.pattern);
        assert!(d.calculate().is_err());
    }
    #[test]
    fn phase3b_pattern_cache_reuses_parse_and_preserves_input_after_copy_failure() {
        let text = "AA 55 ".repeat(65_536);
        let mut cache = ParsedPattern::default();
        cache.ensure(&text);
        let ptr = cache.bytes().unwrap().as_ptr();
        assert_eq!(cache.bytes().unwrap().len(), 131_072);
        // Idle frames must neither reparse nor copy the parsed input.
        for _ in 0..10 {
            cache.ensure(&text);
            assert_eq!(cache.bytes().unwrap().as_ptr(), ptr);
        }
        fail_next_pattern_copy();
        assert!(
            copy_pattern(cache.bytes().unwrap())
                .unwrap_err()
                .get(Lang::En)
                .contains("Cannot allocate pattern")
        );
        assert_eq!(cache.bytes().unwrap().as_ptr(), ptr);
        assert_eq!(
            copy_pattern(cache.bytes().unwrap()).unwrap(),
            cache.bytes().unwrap()
        );
        cache.invalidate();
        cache.ensure("AA 5");
        assert!(cache.bytes().is_err());
        cache.invalidate();
        cache.ensure("55 AA");
        assert_eq!(cache.bytes().unwrap(), [0x55, 0xaa]);
    }
    #[test]
    fn phase3b_bounded_preview_sample_has_no_overlap() {
        for len in [1, 8, 9, 16, 17, 302, EDIT_LIMIT] {
            let pattern = [0x35, 0x46, 0xf7];
            let (first, last, omitted) = pattern_sample(len, &pattern);
            assert_eq!(first.len() as u64 + last.len() as u64 + omitted, len);
            for (i, b) in first.iter().enumerate() {
                assert_eq!(*b, pattern[i % 3]);
            }
            for (i, b) in last.iter().enumerate() {
                assert_eq!(
                    *b,
                    pattern[((len - last.len() as u64 + i as u64) % 3) as usize]
                );
            }
        }
    }
}
