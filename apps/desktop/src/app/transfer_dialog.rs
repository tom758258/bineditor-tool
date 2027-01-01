use super::*;
use crate::workspace::{
    TransferInput, TransferOutcome, TransferReady, transfer_error, transfer_failure,
};
use bineditor_tool_core::{Error, SourceInfo, TransferPlan, TransferSource};
use edit_dialog::{edit_color, fresh_key, input, repeated_confirmation};
use std::{path::PathBuf, sync::Arc};

fn field_shortcut(event: &egui::Event) -> Option<Key> {
    let egui::Event::Key {
        key,
        pressed: true,
        modifiers,
        ..
    } = *event
    else {
        return None;
    };
    let ctrl = modifiers.ctrl && !modifiers.shift && !modifiers.alt;
    match key {
        Key::Copy | Key::Cut | Key::Paste => Some(key),
        Key::C if ctrl => Some(Key::Copy),
        Key::X if ctrl => Some(Key::Cut),
        Key::V if ctrl => Some(Key::Paste),
        Key::Insert if cfg!(windows) && ctrl => Some(Key::Copy),
        Key::Insert if cfg!(windows) && modifiers.shift => Some(Key::Paste),
        Key::Delete if cfg!(windows) && modifiers.shift => Some(Key::Cut),
        _ => None,
    }
}

fn endpoints(range: egui::text::CCursorRange) -> (egui::text::CCursor, egui::text::CCursor) {
    (range.primary, range.secondary)
}

// A pointer gesture is resolved by TextEdit after its keyboard input.
#[derive(Clone)]
struct HeldPaste {
    text: Option<String>,
    pointer: Option<egui::Pos2>,
}

pub(super) fn show_field(
    ui: &mut egui::Ui,
    field: egui::TextEdit<'_>,
) -> egui::text_edit::TextEditOutput {
    let out = field.show(ui);
    let id = out.response.id;
    if let Some(mut held) = ui.data_mut(|d| d.remove_temp::<Vec<HeldPaste>>(id)) {
        let dragged = ui.is_being_dragged(id);
        let after = out.state.cursor.char_range().map(endpoints);
        held.retain(|paste| {
            // No preceding motion: compare the keyboard selection even on a
            // stationary auto-scroll pass. A preceding drag uses egui's own
            // character, word or line selection rules on a copy of the cursor.
            let mut at_request = out.cursor_range.map(endpoints);
            if let Some(pos) = paste.pointer
                && let Some(end) = out.response.interact_pointer_pos()
            {
                if pos == end {
                    return true;
                }
                let mut cursor = out.state.cursor;
                if cursor.pointer_interaction(
                    ui,
                    &out.response,
                    out.galley.cursor_from_pos(pos - out.galley_pos),
                    &out.galley,
                    dragged,
                ) {
                    at_request = cursor.char_range().map(endpoints);
                }
            }
            at_request == after
        });
        ui.data_mut(|d| d.insert_temp(id, held));
    }
    out
}

impl App {
    pub(super) fn transfer_target(&mut self) -> Option<EditTarget> {
        if !self.settings_available() {
            return None;
        }
        if self.ws.open_incumbent() || self.ws.queued.is_some() {
            self.ws.record_failure(msg!(
                "工作進行中，請稍後再試",
                "Work in progress. Retry when complete."
            ));
            return None;
        }
        self.ws.edit_target()
    }
    pub(super) fn open_paste(
        &mut self,
        target: EditTarget,
        text: Option<String>,
        ctx: &egui::Context,
    ) {
        let mut dialog = TransferDialog::new(target);
        let input = text.map_or(TransferInput::Clipboard, TransferInput::Text);
        match self.ws.request_transfer(target, input, ctx) {
            Ok(serial) => dialog.pending = Some(serial),
            Err(Error::Cancelled) => return,
            Err(error) => dialog.work_error(&error),
        }
        self.transfer = Some(dialog);
        ctx.request_repaint();
    }

    // Drop repeats before they can interrupt a pending field read.
    pub(super) fn check_field_focus(&mut self, ctx: &egui::Context) {
        if (self.modal() || self.owns_search(ctx)) && ctx.egui_wants_keyboard_input() {
            ctx.input_mut(|i| {
                i.events.retain_mut(|e| {
                    let Some(shortcut) = field_shortcut(e) else {
                        return true;
                    };
                    if let egui::Event::Key { key, repeat, .. } = e {
                        if *repeat {
                            return false;
                        }
                        // A fresh paste continues a pending read in the same field.
                        if shortcut == Key::Paste {
                            *key = Key::Paste;
                        }
                    }
                    true
                })
            });
        }
        self.ws.check_field_focus(ctx);
    }

    pub(super) fn route_text_clipboard(&mut self, ctx: &egui::Context) {
        self.route_text_clipboard_with_focus_claim(ctx, None);
    }

    // Only the actual press that acquires a new comparison field is part
    // of that frame's owner decision. Subsequent selection gestures still
    // interrupt earlier requests, as in the ordinary editor.
    pub(super) fn route_text_clipboard_with_focus_claim(
        &mut self,
        ctx: &egui::Context,
        mut focus_claim: Option<egui::Pos2>,
    ) {
        if !ctx.egui_wants_keyboard_input()
            || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
        {
            return;
        }
        let Some(id) = ctx.memory(|m| m.focused()) else {
            return;
        };
        let mut pastes = 0;
        let mut writes = false;
        let mut cut_queued = self.ws.cut_queued();
        let mut rejected = false;
        let mut conflict = false;
        let busy = self.ws.field_clipboard_busy();
        let wait_for_write = self.ws.field_paste_waits_for_write();
        // TextEdit updates drag selections after processing keyboard input.
        // Hold the result until the selection gesture has finished.
        let selecting = ctx.input(|i| i.pointer.primary_down() || i.pointer.primary_released());
        // The table editor splits supplied text at a focus-changing press.
        // Holding the payload on the previous field would lose it on blur.
        let table_press = self.table.is_some()
            && !self.table_destination_open()
            && ctx.input(|i| {
                (i.pointer.primary_pressed() || i.pointer.primary_released())
                    && i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)))
            })
            && !ctx
                .read_response(id)
                .is_some_and(|r| r.clicked() || r.is_pointer_button_down_on());
        let mut held = Vec::new();
        let ready = if selecting {
            None
        } else {
            self.ws.take_field_paste(id)
        };
        ctx.input_mut(|i| {
            // Each native payload accounts for one shortcut, never the whole batch.
            let mut supplied = i
                .events
                .iter()
                .filter(|e| matches!(e, egui::Event::Paste(_)))
                .count();
            let mut pointer = None;
            let mut last_pos = i.pointer.latest_pos().map(|p| p - i.pointer.delta());
            i.events.retain_mut(|event| {
                let shortcut = field_shortcut(event);
                match shortcut {
                    Some(Key::Copy) => *event = egui::Event::Copy,
                    Some(Key::Cut) => *event = egui::Event::Cut,
                    Some(Key::Paste) if supplied > 0 => {
                        supplied -= 1;
                        return false;
                    }
                    _ => {}
                }
                if shortcut == Some(Key::Paste) || matches!(event, egui::Event::Paste(_)) {
                    // A supplied payload can predate this frame's write.
                    let text = if !writes
                        && !wait_for_write
                        && let egui::Event::Paste(text) = event
                    {
                        if busy {
                            conflict = true;
                            return false;
                        }
                        if !selecting || table_press {
                            return true;
                        }
                        Some(std::mem::take(text))
                    } else {
                        None
                    };
                    if selecting {
                        held.push(HeldPaste { text, pointer });
                    } else {
                        pastes += 1;
                    }
                    return false;
                }
                if matches!(event, egui::Event::Copy | egui::Event::Cut) {
                    // Refuse before egui removes the selection.
                    if cut_queued {
                        rejected = true;
                        return false;
                    }
                    if pastes > 0 || !held.is_empty() {
                        conflict = true;
                        return false;
                    }
                    if matches!(event, egui::Event::Cut) {
                        pointer = None;
                    }
                    writes = true;
                    cut_queued |= matches!(event, egui::Event::Cut);
                } else if let egui::Event::PointerMoved(pos) = event {
                    if last_pos != Some(*pos) {
                        pointer = Some(*pos);
                        last_pos = pointer;
                    }
                } else if Workspace::interrupts_field_paste(event) {
                    pointer = match event {
                        egui::Event::PointerButton { pos, .. } => {
                            last_pos = Some(*pos);
                            last_pos
                        }
                        _ => None,
                    };
                    let owner_press = matches!(event,
                        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed:true, .. }
                            if focus_claim == Some(*pos));
                    if owner_press {
                        focus_claim = None;
                        for paste in &mut held {
                            paste.pointer = pointer;
                        }
                    } else if pastes > 0 || !held.is_empty() {
                        held.clear();
                        pastes = 0;
                        self.ws.field_submit_blocked = true;
                    }
                }
                true
            });
            if let Some(text) = ready {
                i.events.insert(0, egui::Event::Paste(text));
            }
        });
        if selecting && (self.ws.field_read_pending() || !held.is_empty()) {
            let before = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range());
            self.paste_selection = Some((id, before));
            if !held.is_empty() {
                self.ws.field_submit_blocked = true;
                ctx.data_mut(|d| d.insert_temp(id, held));
            }
            if ctx.input(|i| i.pointer.primary_released()) {
                ctx.request_repaint();
            }
        }
        if rejected {
            self.ws.report_queued_cut();
        }
        if conflict {
            self.ws.report_field_busy();
        }
        if writes && pastes > 0 {
            // egui only produces the selected text while drawing the widget.
            self.ws.field_submit_blocked = true;
            self.paste_after_write = Some((id, pastes));
        } else {
            self.read_field_pastes(id, pastes, ctx);
        }
    }

    pub(super) fn check_paste_selection(&mut self, ctx: &egui::Context) {
        let Some((id, before)) = self.paste_selection.take() else {
            return;
        };
        let held = ctx
            .data_mut(|d| d.remove_temp::<Vec<HeldPaste>>(id))
            .unwrap_or_default();
        if !ctx.memory(|m| m.has_focus(id)) {
            self.ws.cancel_field_paste();
            return;
        }
        let after = egui::TextEdit::load_state(ctx, id).and_then(|s| s.cursor.char_range());
        // A changed selection invalidates earlier reads, not fresh requests
        // made after the change. The field has already filtered those.
        if before.map(endpoints) != after.map(endpoints) {
            self.ws.cancel_field_paste();
        }
        let mut reads = 0;
        for paste in held {
            if let Some(text) = paste.text {
                self.ws.hold_field_paste(id, text);
            } else {
                reads += 1;
            }
        }
        if reads > 0 {
            self.paste_after_write = Some((id, reads));
        }
    }

    pub(super) fn read_field_pastes(&mut self, id: Id, count: usize, ctx: &egui::Context) {
        for _ in 0..count {
            if !self.ws.read_field(id, ctx) {
                break;
            }
        }
    }

    // Intercept eframe's synchronous native write at the platform boundary.
    pub(super) fn send_text_output(&mut self, ctx: &egui::Context) {
        let mut last = None;
        ctx.output_mut(|o| {
            o.commands.retain_mut(|cmd| {
                if let egui::OutputCommand::CopyText(text) = cmd {
                    last = Some(std::mem::take(text));
                    false
                } else {
                    true
                }
            })
        });
        if let Some(text) = last {
            self.ws.write_field(text, ctx);
            if let Some((id, count)) = self.paste_after_write.take()
                && self.ws.field_clipboard_busy()
            {
                self.read_field_pastes(id, count, ctx);
            }
        }
    }
}

pub(super) struct TransferDialog {
    pub target: EditTarget,
    pub path: Option<PathBuf>,
    expected: Option<SourceInfo>,
    format: FormatChoice,
    format_prompt: Option<Message>,
    source: Option<Arc<TransferSource>>,
    start: String,
    mode: EditMode,
    fill_gaps: bool,
    fill: String,
    pending: Option<u64>,
    plan: Option<Box<TransferPlan>>,
    evictions: usize,
    outside: bool,
    same: bool,
    error: Option<Message>,
    unseen_preview_error: bool,
}
impl TransferDialog {
    pub(super) fn work(&self) -> Option<u64> {
        self.pending
    }
    #[cfg(test)]
    pub(super) fn ready(&self) -> bool {
        self.plan.is_some()
    }
    #[cfg(test)]
    pub(super) fn failed(&self) -> bool {
        self.error.is_some()
    }
    fn new(target: EditTarget) -> Self {
        Self {
            target,
            path: None,
            expected: None,
            format: FormatChoice::Auto,
            format_prompt: None,
            source: None,
            start: String::new(),
            mode: EditMode::Overwrite,
            fill_gaps: false,
            fill: "FF".into(),
            pending: None,
            plan: None,
            evictions: 0,
            outside: false,
            same: false,
            error: None,
            unseen_preview_error: false,
        }
    }
    pub fn set_default_fill(&mut self, value: &str) {
        self.fill = value.to_owned();
    }
    pub fn file(target: EditTarget, r: OpenRequest) -> Self {
        Self {
            path: Some(r.path),
            expected: r.expected,
            format: r.options.format,
            ..Self::new(target)
        }
    }
    pub fn cancel(&mut self, ws: &mut Workspace) {
        if let Some(serial) = self.pending.take() {
            ws.cancel_transfer(serial);
        }
        self.plan = None;
        self.format_prompt = None;
        self.outside = false;
        self.same = false;
        if let Some(error) = self.error.take()
            && self.unseen_preview_error
        {
            ws.unseen_transfer_failure(error);
        }
        self.unseen_preview_error = false;
    }
    pub fn retry(&mut self, ws: &mut Workspace) {
        self.cancel(ws);
        if self.path.is_some() {
            self.source = None;
            self.expected = None;
        }
    }
    fn request(&mut self, ws: &mut Workspace, input: TransferInput, ctx: &egui::Context) {
        match ws.request_transfer(self.target, input, ctx) {
            Ok(serial) => self.pending = Some(serial),
            Err(e) => self.work_error(&e),
        }
    }
    fn work_error(&mut self, error: &Error) {
        if matches!(error, Error::Cancelled) {
            return;
        }
        self.error = Some(transfer_failure(self.path.as_deref(), error));
        self.unseen_preview_error = true;
    }
    fn has_gaps(&self) -> bool {
        self.source
            .as_ref()
            .is_some_and(|s| s.bounds().len() != s.defined())
    }
    fn observe(&mut self, ws: &mut Workspace, ctx: &egui::Context) {
        if !ws.target_valid(self.target) {
            self.cancel(ws);
            self.error = Some(msg!("目標已變更", "Target changed"));
            return;
        }
        if let Some(serial) = self.pending
            && let Some(result) = ws.take_transfer(serial)
        {
            self.pending = None;
            match result {
                TransferOutcome::Ready(TransferReady::Source(src)) => {
                    let start = if src.format() == Format::IntelHex {
                        src.bounds().start()
                    } else {
                        self.target
                            .selection
                            .map_or(self.target.append, |s| s.range().start())
                    };
                    self.start = format!("{start:X}");
                    self.source = Some(src);
                }
                TransferOutcome::Ready(TransferReady::Plan(plan)) => {
                    match ws.transfer_evictions(&plan) {
                        Ok(n) => {
                            self.evictions = n;
                            self.plan = Some(plan);
                        }
                        Err(e) => self.work_error(&e),
                    }
                }
                TransferOutcome::Cancelled => return,
                TransferOutcome::Failed(error) => {
                    self.error = Some(error);
                    self.unseen_preview_error = true;
                }
            }
        }
        if ws.editing()
            || self.pending.is_some()
            || self.plan.is_some()
            || self.error.is_some()
            || self.format_prompt.is_some()
        {
            return;
        }
        let Some(source) = &self.source else {
            if let Some(path) = &self.path {
                match self.format.resolve(path) {
                    Ok(_) => self.request(
                        ws,
                        TransferInput::File(path.clone(), self.format, self.expected.clone()),
                        ctx,
                    ),
                    // Choosing a format precedes any work. It cannot produce an unread failure.
                    Err(e @ Error::FormatRequired) => self.format_prompt = Some(transfer_error(&e)),
                    Err(e) => self.work_error(&e),
                }
            }
            return;
        };
        let start = match model::parse(&self.start, Radix::Hex) {
            Ok(a) => a,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let fill = if self.has_gaps() && (self.fill_gaps || self.mode == EditMode::Insert) {
            let value = self.fill.trim();
            if value.len() != 2 || !value.as_bytes().iter().all(u8::is_ascii_hexdigit) {
                self.error = Some(msg!("填值須為一個 HEX 位元組（00–FF）", "Enter 00–FF"));
                return;
            }
            Some(u8::from_str_radix(value, 16).expect("two HEX digits"))
        } else {
            None
        };
        self.request(
            ws,
            TransferInput::Preview(source.clone(), start, self.mode, fill),
            ctx,
        );
    }
    fn controls(&mut self, ui: &mut egui::Ui, ws: &mut Workspace, enter: bool) -> bool {
        let lang = ws.lang;
        let mut changed = false;
        if let Some(path) = &self.path {
            super::details::source(ui, lang, lang.text("來源檔案", "Source file"), path);
            ui.label(lang.text(
                "磁碟版本，不含分頁未儲存的修改",
                "Disk version, excludes unsaved tab edits",
            ));
            let old = self.format;
            ui.horizontal_wrapped(|ui| {
                details::hint(ui, lang.text(
                    "BIN 從零開始。Intel HEX 使用記錄位址，空缺不是實際 FF。",
                    "BIN begins at zero. Intel HEX uses record addresses. A gap differs from an explicit FF.",
                ));
for (choice, label) in formats(lang) {
                    radio_value(ui, &mut self.format, choice, label);
                }
            });
            if old != self.format {
                self.cancel(ws);
                self.source = None;
            }
        } else {
            details::field(
                ui,
                lang.text("來源：剪貼簿 · HEX", "Source: Clipboard · HEX"),
                lang.text(
                    "請使用完整位元組，例如 3784 或 37 84。",
                    "Use complete bytes such as 3784 or 37 84.",
                ),
            );
        }
        let Some(src) = self.source.as_ref() else {
            return false;
        };
        ui.label(lang.text(
            "本次寫入方式獨立設定，不受格線模式影響。",
            "This write mode is independent of the grid mode.",
        ));
        let origin = src.bounds();
        ui.label(format!(
            "{} · 0x{:X}–0x{:X}",
            if src.format() == Format::IntelHex {
                "Intel HEX"
            } else if self.path.is_some() {
                "BIN"
            } else {
                "HEX"
            },
            origin.start(),
            origin.end() - 1
        ));
        ui.label(tr!(
            lang,
            "有效資料 {} · 跨度 {} {}",
            "Defined {} · Span {} {}",
            src.defined(),
            origin.len(),
            lang.bytes(origin.len())
        ));
        ui.horizontal_wrapped(|ui| {
            details::hint(ui, lang.text(
                "覆寫不移動資料。插入會後移資料，追加會切換為插入並定位到檔尾。",
                "Overwrite keeps positions. Insert shifts later bytes. Append selects insertion at EOF.",
            ));
            changed |= segment_value(
                ui,
                &mut self.mode,
                EditMode::Overwrite,
                lang.text("覆寫", "Overwrite"),
            )
            .changed();
            changed |= segment_value(
                ui,
                &mut self.mode,
                EditMode::Insert,
                lang.text("插入資料", "Insert data"),
            )
            .changed();
            if ui
                .button(tr!(
                    lang,
                    "追加 0x{:X}",
                    "Append 0x{:X}",
                    self.target.append
                ))
                .clicked()
            {
                self.mode = EditMode::Insert;
                self.start = format!("{:X}", self.target.append);
                changed = true;
            }
        });
        details::field(ui,lang.text("起點（絕對位元組位址，HEX）", "Absolute Byte address (HEX)"),lang.text("BIN 與貼上從選區起點或游標開始，Intel HEX 從最低有效位址開始。輸入 100 將首 Byte 移至 0x100。","BIN and paste start at the selection or cursor. Intel HEX starts at its lowest defined address. Enter 100 to relocate the first byte to 0x100."));
        let (mut focus, edited) = input(ui, &mut self.start, enter);
        changed |= edited;
        if self.has_gaps() {
            if self.mode == EditMode::Overwrite {
                changed |= ui
                    .add(check_box(
                        &mut self.fill_gaps,
                        lang.text("填補來源空缺", "Fill source gaps"),
                    ))
                    .changed();
            } else {
                ui.label(lang.text(
                    "按完整跨度插入，來源空缺必須填補。",
                    "Insertion uses the full span and fills all source gaps.",
                ));
            }
            if self.fill_gaps || self.mode == EditMode::Insert {
                ui.label(lang.text("空缺填值 (00–FF)", "Gap fill (00–FF)"));
                let (move_focus, edited) = input(ui, &mut self.fill, enter);
                focus |= move_focus;
                changed |= edited;
            } else {
                ui.label(lang.text("保留空缺位置的原值", "Keep destination at gaps"));
            }
        }
        if changed {
            self.cancel(ws);
        }
        focus
    }
    fn preview(&mut self, ui: &mut egui::Ui, ws: &Workspace) {
        let lang = ws.lang;
        if let Some(t) = ws.active_tab() {
            if let Some(path) = &t.path {
                super::export::path_summary(ui, lang, lang.text("目標檔案", "Target file"), path);
            } else {
                ui.strong(tr!(
                    lang,
                    "目標檔案：{}",
                    "Target file: {}",
                    t.source_label().get(lang)
                ));
            }
            ui.label(if t.format == Format::IntelHex {
                "Intel HEX"
            } else {
                "BIN"
            });
        }
        if let Some(prompt) = &self.format_prompt {
            ui.label(prompt.get(lang));
            return;
        }
        if let Some(error) = &self.error {
            let row = ui.colored_label(ui.visuals().error_fg_color, error.get(lang));
            if ui.is_visible() && !ui.ctx().will_discard() && ui.clip_rect().contains_rect(row.rect)
            {
                self.unseen_preview_error = false;
            }
            if self.target.bounds.is_empty() {
                ui.label(lang.text("空檔請明確追加", "Choose Append for an empty file"));
            }
            return;
        }
        let Some(plan) = &self.plan else {
            ui.label(lang.text("等待預覽", "Waiting for preview"));
            return;
        };
        let p = plan.preview();
        let addr = self.target.unit.display_address(p.range.start());
        ui.strong(format!(
            "{} 0x{:X}–0x{:X} · 0x{:X} + {} ({} B)",
            lang.text("位元組", "Byte"),
            p.range.start(),
            p.range.end() - 1,
            addr.address,
            addr.offset,
            self.target.unit.bytes()
        ));
        ui.label(tr!(
            lang,
            "寫入 {} · 填補 {} · 區段 {}",
            "Write {} · Fill {} · Runs {}",
            p.written,
            p.filled,
            p.segments
        ));
        ui.label(tr!(
            lang,
            "相異或新增 {} · 選區外 {}",
            "Changed or added {} · Outside selection {}",
            p.changed,
            p.outside
        ));
        if p.filled > 0 {
            ui.label(tr!(lang, "空缺填值：{}", "Gap fill value: {}", self.fill));
        }
        if p.outside > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                lang.text(
                    "將修改選區外的資料",
                    "Data outside the selection will change",
                ),
            );
        }
        ui.label(tr!(
            lang,
            "有效資料 {} → {} {}",
            "Defined {} → {} {}",
            p.old_defined,
            p.new_defined,
            lang.bytes(p.new_defined)
        ));
        ui.label(tr!(
            lang,
            "歷史 {} {} · 將移除舊操作紀錄 {} 筆",
            "History {} {} · Will remove {} history entries",
            p.history_bytes,
            lang.bytes(p.history_bytes),
            self.evictions
        ));
        if let Some(r) = p.moved_range {
            ui.colored_label(
                ui.visuals().hyperlink_color,
                tr!(
                    lang,
                    "位移 0x{:X}–0x{:X} +{} · {} {} / {} {}",
                    "Shift 0x{:X}–0x{:X} +{} · {} {} / {} {}",
                    r.start(),
                    r.end() - 1,
                    p.range.len(),
                    p.moved,
                    lang.bytes(p.moved),
                    p.moved_segments,
                    lang.text("段", if p.moved_segments == 1 { "run" } else { "runs" })
                ),
            );
            ui.label(edit_dialog::hex_shift_warning(lang));
        } else if p.mode == EditMode::Insert {
            ui.label(lang.text("無搬移", "No movement"));
        }
        let cell = |b: Option<u8>| b.map_or_else(|| "—".into(), |b| format!("{b:02X}"));
        let mut previous = p.range.start();
        for &(a, before, after, write) in &p.samples {
            if a > previous {
                ui.label(format!("… {} {}", a - previous, lang.bytes(a - previous)));
            }
            let insert = p.mode == EditMode::Insert;
            let (color, label) = if !write {
                (ui.visuals().weak_text_color(), lang.text("保留", "Keep"))
            } else if insert || before.is_none() {
                (edit_color(ui, true), lang.text("新增", "Add"))
            } else {
                (edit_color(ui, false), lang.text("覆寫", "Write"))
            };
            ui.colored_label(
                color,
                format!(
                    "{a:08X}   {} → {}   {label}",
                    if insert { "+".into() } else { cell(before) },
                    cell(after)
                ),
            );
            previous = a + 1;
        }
    }
    pub fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ws: &mut Workspace,
        ime: bool,
        allow: bool,
    ) -> DialogAction {
        let lang = ws.lang;
        let ctx = ui.ctx().clone();
        let was_pending = self.pending.is_some();
        let mut focus = false;
        let enter = fresh_key(&ctx, Key::Enter);
        let wide = ui.available_width() >= 760.;
        egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 220.).clamp(72., 460.))
            .show(ui, |ui| {
                if wide {
                    ui.columns(2, |cols| {
                        focus = self.controls(&mut cols[0], ws, enter);
                        self.observe(ws, &ctx);
                        self.preview(&mut cols[1], ws);
                    });
                } else {
                    focus = self.controls(ui, ws, enter);
                    self.observe(ws, &ctx);
                    ui.separator();
                    self.preview(ui, ws);
                }
            });
        if self.path.is_none()
            && self.source.is_none()
            && self.pending.is_none()
            && self.error.is_none()
        {
            return DialogAction::Close;
        }
        if let Some(id) = self.pending
            && let Some(r) = ws.progress().filter(|r| r.serial == Some(id))
        {
            super::progress_label(ui, lang, r);
        }
        let same = self.plan.as_ref().is_some_and(|p| ws.same_file(p.file()));
        if ws.field_submit_blocked {
            self.same = false;
            self.outside = false;
        }
        if same {
            ui.add_enabled(
                !ws.field_submit_blocked,
                check_box(
                    &mut self.same,
                    lang.text(
                        "確認由目前文件的磁碟原檔匯入",
                        "Import from this document's disk file",
                    ),
                ),
            );
        }
        let outside = self.plan.as_ref().map_or(0, |p| p.preview().outside);
        if outside > 0 {
            ui.add_enabled(
                !ws.field_submit_blocked,
                check_box(
                    &mut self.outside,
                    tr!(
                        lang,
                        "確認選區外寫入 · {outside} {}",
                        "Confirm outside selection · {outside} {}",
                        lang.bytes(outside)
                    ),
                ),
            );
        }
        let mut action = DialogAction::Keep;
        super::dialog_actions(ui, |ui| {
            let enabled = allow
                && !ws.field_submit_blocked
                && !ime
                && self.plan.is_some()
                && !ws.editing()
                && (!same || self.same)
                && (outside == 0 || self.outside);
            let label = self.plan.as_ref().map_or_else(
                || lang.text("套用", "Apply").into(),
                |p| {
                    let p = p.preview();
                    let mode = match p.mode {
                        EditMode::Overwrite => lang.text("覆寫", "Overwrite"),
                        EditMode::Insert if p.range.start() == self.target.append => {
                            lang.text("追加", "Append")
                        }
                        EditMode::Insert => lang.text("插入", "Insert"),
                    };
                    format!("{mode} {} {}", p.written, lang.bytes(p.written))
                },
            );
            let response = ui.add_enabled(enabled, egui::Button::new(label));
            if focus && enabled {
                response.request_focus();
            }
            if response.clicked() && enabled && !focus && !repeated_confirmation(&ctx) {
                match ws.submit_transfer(
                    self.target,
                    *self.plan.take().unwrap(),
                    self.evictions,
                    self.outside,
                    self.same,
                    &ctx,
                ) {
                    Ok(()) => action = DialogAction::Pending,
                    Err(e) => {
                        self.cancel(ws);
                        self.work_error(&e);
                    }
                }
            }
            if ui.button(lang.text("取消", "Cancel")).clicked() {
                action = DialogAction::Close;
            }
            if self.error.is_some()
                && (self.path.is_some() || self.source.is_some())
                && ui.button(lang.text("重新預覽", "Retry")).clicked()
            {
                self.retry(ws);
                ctx.request_repaint();
            }
        });
        if was_pending && (!allow || matches!(action, DialogAction::Close)) {
            // A result collected on the closing frame was not presented.
            self.unseen_preview_error = self.error.is_some();
        }
        action
    }
}
