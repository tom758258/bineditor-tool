use super::{Radix, UNIT_OPTIONS, model};
use crate::workspace::{EditTarget, PreviewResult, Workspace};
use bineditor_tool_core::{
    AddressUnit, EDIT_LIMIT, EditMode, EditPreview, Error, parse_hex_pattern,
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
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Overwrite => "覆寫 / Overwrite",
            Self::Insert => "插入 / Insert",
            Self::Fill => "填滿選區 / Fill selection",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Amount {
    Once,
    Groups,
    Bytes,
}

// Keep the Core's structured range context, and explain the actionable
// distinction between extending an overwrite and using an insertion.
fn pattern_error(mode: EditMode, error: &Error) -> String {
    if mode == EditMode::Overwrite
        && matches!(error, Error::OutOfBounds { requested, bounds } if requested.end() > bounds.end())
    {
        format!("請先擴大檔案，再覆寫 / Expand file first before overwriting: {error}")
    } else {
        error.to_string()
    }
}

fn dual(n: u64) -> String {
    format!("0x{n:X} ({n})")
}
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
fn fresh_key(ctx: &egui::Context, key: Key) -> bool {
    ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key { key:k, pressed:true, repeat:false, modifiers, .. } if *k == key && *modifiers == Modifiers::NONE)))
}
fn repeated_confirmation(ctx: &egui::Context) -> bool {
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
fn input(ui: &mut egui::Ui, value: &mut String, enter: bool) -> bool {
    let r = ui.text_edit_singleline(value);
    enter && (r.has_focus() || r.lost_focus())
}
fn pattern_field(ui: &mut egui::Ui, text: &mut String, fresh: &mut bool) {
    let mut output = egui::TextEdit::multiline(text)
        .desired_rows(2)
        .desired_width(f32::INFINITY)
        .show(ui);
    if std::mem::take(fresh) {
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
}
fn edit_color(ui: &egui::Ui, insert: bool) -> egui::Color32 {
    match (ui.visuals().dark_mode, insert) {
        (true, true) => egui::Color32::from_rgb(92, 213, 173),
        (false, true) => egui::Color32::from_rgb(0, 105, 76),
        (true, false) => egui::Color32::from_rgb(255, 172, 92),
        (false, false) => egui::Color32::from_rgb(154, 65, 0),
    }
}
fn sample(ui: &mut egui::Ui, first: &[u8], last: &[u8], omitted: u64, color: egui::Color32) {
    ui.colored_label(color, hex(first));
    if omitted > 0 {
        ui.label(format!("… {} Bytes", dual(omitted)));
    }
    if !last.is_empty() {
        ui.colored_label(color, hex(last));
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
    pub pattern: String,
    pub unit: AddressUnit,
    pub inclusive_end: bool,
    radix: Radix,
    fresh: bool,
    error: Option<String>,
}
impl Default for NewDialog {
    fn default() -> Self {
        Self {
            size: "1".into(),
            pattern: "20".into(),
            unit: AddressUnit::Byte,
            inclusive_end: false,
            radix: Radix::Dec,
            fresh: true,
            error: None,
        }
    }
}
impl NewDialog {
    pub(super) fn retry(&mut self, error: String) {
        self.error = Some(error);
    }
    pub(super) fn calculate(&self) -> Result<(u64, Vec<u8>), String> {
        let v = model::parse(&self.size, self.radix).map_err(str::to_owned)?;
        let n = if self.inclusive_end {
            v.checked_add(1)
                .and_then(|v| v.checked_mul(self.unit.bytes()))
                .ok_or("數值溢位 / Number overflow")?
        } else {
            v
        };
        if n == 0 || n > EDIT_LIMIT {
            return Err(format!("大小無效 / Invalid size: 1 … {EDIT_LIMIT} Bytes"));
        }
        let pattern = parse_hex_pattern(&self.pattern).map_err(|e| e.to_string())?;
        Ok((n, pattern))
    }
    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ws: &mut Workspace,
        ime: bool,
    ) -> DialogAction {
        let enter = fresh_key(ui.ctx(), Key::Enter);
        let mut move_focus = false;
        let old_radix = self.radix;
        let old_value = model::parse(&self.size, old_radix).ok();
        ui.heading("新增 BIN / New BIN");
        ui.label(super::MEMORY_NOTICE);
        let before = (
            self.size.clone(),
            self.pattern.clone(),
            self.inclusive_end,
            self.unit,
            self.radix,
        );
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() * 0.62).clamp(100., 400.))
            .show(ui, |ui| {
                let fields = |ui: &mut egui::Ui, d: &mut Self| {
                    ui.horizontal_wrapped(|ui| {
                        ui.radio_value(&mut d.inclusive_end, false, "大小 (Bytes) / Size");
                        ui.radio_value(
                            &mut d.inclusive_end,
                            true,
                            "含尾最終位址 / Inclusive final address",
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut d.radix, Radix::Dec, "DEC");
                        ui.radio_value(&mut d.radix, Radix::Hex, "HEX");
                        egui::ComboBox::from_id_salt("new-unit")
                            .selected_text(
                                UNIT_OPTIONS.iter().find(|(u, _)| *u == d.unit).unwrap().1,
                            )
                            .show_ui(ui, |ui| {
                                for (u, label) in UNIT_OPTIONS {
                                    ui.selectable_value(&mut d.unit, u, label);
                                }
                            });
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
                    let r = ui.text_edit_singleline(&mut d.size);
                    if std::mem::take(&mut d.fresh) {
                        r.request_focus();
                    }
                    let field_enter = enter && (r.has_focus() || r.lost_focus());
                    ui.label("初始填值 (HEX) / Initial pattern");
                    ui.add(
                        egui::TextEdit::multiline(&mut d.pattern)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );

                    field_enter
                };
                let preview = |ui: &mut egui::Ui, d: &Self| match d.calculate() {
                    Ok((n, pattern)) => {
                        ui.label(format!("結果大小 / Result size: {} Bytes", dual(n)));
                        ui.label(format!("新增 / Added: Byte 0x0～0x{:X}", n - 1));
                        let (first, last, omitted) = pattern_sample(n, &pattern);
                        sample(ui, &first, &last, omitted, edit_color(ui, true));
                    }
                    Err(e) => {
                        ui.colored_label(ui.visuals().error_fg_color, e);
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
        if before
            != (
                self.size.clone(),
                self.pattern.clone(),
                self.inclusive_end,
                self.unit,
                self.radix,
            )
        {
            self.error = None;
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        let valid = self.calculate();
        let mut action = DialogAction::Keep;
        ui.horizontal_wrapped(|ui| {
            let able = valid.is_ok() && !ime && !ws.editing();
            let submit = ui.add_enabled(able, egui::Button::new("建立 / Create"));
            if move_focus && able {
                submit.request_focus();
            }
            if submit.clicked()
                && !move_focus
                && !repeated_confirmation(ui.ctx())
                && let Ok((n, pattern)) = valid
            {
                match ws.new_bin(n, pattern, self.unit, ui.ctx()) {
                    Ok(()) => {
                        action = if ws.completion_pending() {
                            DialogAction::Pending
                        } else {
                            DialogAction::Close
                        }
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
            if ui.button("取消 / Cancel").clicked() {
                action = DialogAction::Close;
            }
        });
        action
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Params {
    pattern: String,
    quantity: String,
    radix: Radix,
    amount: Amount,
    kind: EditKind,
    append: bool,
}
struct Request {
    start: u64,
    length: u64,
    pattern: Vec<u8>,
}
enum State {
    Idle,
    Pending(u64),
    Ready(EditPreview),
    Error(String),
}
pub(super) struct PatternDialog {
    pub target: EditTarget,
    pub name: String,
    pub inline: bool,
    params: Params,
    observed: Option<Params>,
    state: State,
    confirmed: bool,
    fresh: bool,
    rounding: Option<(u64, u64, u64)>,
    error: Option<String>,
}
impl PatternDialog {
    pub(super) fn new(
        target: EditTarget,
        name: String,
        kind: EditKind,
        inline: bool,
        append: bool,
        initial: String,
    ) -> Self {
        Self {
            target,
            name,
            inline,
            params: Params {
                pattern: initial,
                quantity: "1".into(),
                radix: Radix::Dec,
                amount: if inline { Amount::Once } else { Amount::Groups },
                kind,
                append,
            },
            observed: None,
            state: State::Idle,
            confirmed: false,
            fresh: true,
            rounding: None,
            error: None,
        }
    }
    pub(super) fn first_frame_digit(&mut self, n: u8) {
        if self.fresh && self.inline {
            self.params
                .pattern
                .push(char::from_digit(n as u32, 16).unwrap().to_ascii_uppercase());
        }
    }
    pub(super) fn cancel(&mut self, ws: &mut Workspace) {
        if let State::Pending(serial) = self.state {
            ws.cancel_preview(serial);
        }
        self.state = State::Idle;
        self.confirmed = false;
    }
    pub(super) fn retry(&mut self, ws: &mut Workspace, error: String) {
        self.cancel(ws);
        self.error = Some(error);
    }
    fn request(&self) -> Result<Request, String> {
        let pattern = parse_hex_pattern(&self.params.pattern).map_err(|e| e.to_string())?;
        let start = if self.params.append && self.params.kind == EditKind::Insert {
            self.target.len
        } else if let Some(s) = self.target.selection {
            s.range().start()
        } else if self.params.kind == EditKind::Insert {
            0
        } else {
            return Err("無選區 / No selection".into());
        };
        let length = if self.params.kind == EditKind::Fill {
            self.target
                .selection
                .map(|s| s.range().len())
                .ok_or("無選區 / No selection")?
        } else {
            match self.params.amount {
                Amount::Once => pattern.len() as u64,
                Amount::Groups => model::parse(&self.params.quantity, self.params.radix)
                    .map_err(str::to_owned)?
                    .checked_mul(pattern.len() as u64)
                    .ok_or("數值溢位 / Number overflow")?,
                Amount::Bytes => {
                    model::parse(&self.params.quantity, self.params.radix).map_err(str::to_owned)?
                }
            }
        };
        if length == 0 || length > EDIT_LIMIT {
            return Err(format!("長度無效 / Invalid length: 1 … {EDIT_LIMIT} Bytes"));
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
    fn observe(&mut self, ws: &mut Workspace) {
        if self.observed.as_ref() != Some(&self.params) {
            self.cancel(ws);
            self.observed = Some(self.params.clone());
            self.error = None;
        }
        if let State::Pending(serial) = self.state
            && let Some(r) = ws.take_preview(serial)
        {
            self.state = match r {
                Ok(p) => State::Ready(p),
                Err(e) => State::Error(pattern_error(self.params.kind.mode(), &e)),
            };
        }
        if !ws.target_valid(self.target) {
            self.cancel(ws);
            self.state = State::Error("目標已變更 / Target changed".into());
        }
    }
    fn update_preview(&mut self, ws: &mut Workspace, ctx: &egui::Context) {
        if !matches!(self.state, State::Idle) || ws.editing() || self.rounding.is_some() {
            return;
        }
        self.state = match self.request() {
            Err(e) => State::Error(e),
            Ok(r) => match ws.request_preview(
                self.target,
                r.start,
                r.pattern,
                r.length,
                self.params.kind.mode(),
                ctx,
            ) {
                Ok(PreviewResult::Ready(p)) => State::Ready(p),
                Ok(PreviewResult::Pending(serial)) => State::Pending(serial),
                Err(e) => State::Error(pattern_error(self.params.kind.mode(), &e)),
            },
        };
    }
    fn controls(&mut self, ui: &mut egui::Ui, enter: bool) -> bool {
        let before_amount = self.params.amount;
        let old_radix = self.params.radix;
        let old_value = model::parse(&self.params.quantity, old_radix).ok();
        ui.horizontal_wrapped(|ui| {
            for kind in [EditKind::Overwrite, EditKind::Insert, EditKind::Fill] {
                ui.selectable_value(&mut self.params.kind, kind, kind.label());
            }
        });
        if self.params.kind == EditKind::Insert {
            ui.checkbox(&mut self.params.append, "檔尾追加 / Append at EOF");
        } else {
            self.params.append = false;
        }
        ui.label("HEX 序列 / HEX pattern");
        let before_pattern = self.params.pattern.clone();
        pattern_field(ui, &mut self.params.pattern, &mut self.fresh);
        if self.params.pattern != before_pattern {
            self.rounding = None;
        }
        let mut move_focus = false;
        if self.params.kind != EditKind::Fill {
            ui.horizontal_wrapped(|ui| {
                ui.radio_value(&mut self.params.amount, Amount::Once, "一次 / Once");
                ui.radio_value(&mut self.params.amount, Amount::Groups, "組數 / Groups");
                ui.radio_value(
                    &mut self.params.amount,
                    Amount::Bytes,
                    "總 Bytes / Total Bytes",
                );
            });
            if before_amount != self.params.amount {
                self.rounding = None;
                if let (Ok(p), Some(v)) = (parse_hex_pattern(&self.params.pattern), old_value) {
                    let n = p.len() as u64;
                    let converted = match (before_amount, self.params.amount) {
                        (Amount::Groups, Amount::Bytes) => v.checked_mul(n),
                        (Amount::Bytes, Amount::Groups) if v % n == 0 => Some(v / n),
                        (Amount::Bytes, Amount::Groups) => {
                            self.params.amount = Amount::Bytes;
                            if let Some(upper) =
                                (v / n).checked_add(1).and_then(|g| g.checked_mul(n))
                            {
                                self.rounding = Some((v / n, (v / n) * n, upper));
                            }
                            None
                        }
                        _ => None,
                    };
                    if let Some(v) = converted {
                        self.params.quantity = if self.params.radix == Radix::Hex {
                            format!("{v:X}")
                        } else {
                            v.to_string()
                        };
                    }
                }
            }
            if self.params.amount != Amount::Once {
                let before_radix_value =
                    model::parse(&self.params.quantity, self.params.radix).ok();
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.params.radix, Radix::Dec, "DEC");
                    ui.radio_value(&mut self.params.radix, Radix::Hex, "HEX");
                });
                if old_radix != self.params.radix
                    && let Some(v) = before_radix_value
                {
                    self.params.quantity = if self.params.radix == Radix::Hex {
                        format!("{v:X}")
                    } else {
                        v.to_string()
                    };
                }
                let before = self.params.quantity.clone();
                move_focus = input(ui, &mut self.params.quantity, enter);
                if before != self.params.quantity {
                    self.rounding = None;
                }
            }
            if let Some((lower, lower_bytes, upper_bytes)) = self.rounding {
                ui.label(
                    "選擇組數，不自動調整長度 / Choose groups; length is not rounded automatically",
                );
                for (g, n) in [(lower, lower_bytes), (lower + 1, upper_bytes)] {
                    if ui
                        .add_enabled(
                            g > 0 && n <= EDIT_LIMIT,
                            egui::Button::new(format!("{g} 組 / groups = {n} Bytes")),
                        )
                        .clicked()
                    {
                        self.params.amount = Amount::Groups;
                        self.params.quantity = if self.params.radix == Radix::Hex {
                            format!("{g:X}")
                        } else {
                            g.to_string()
                        };
                        self.rounding = None;
                    }
                }
                if ui.button("保留總長度 / Keep total Bytes").clicked() {
                    self.rounding = None;
                }
            }
        } else {
            self.rounding = None;
        }
        move_focus
    }
    pub(super) fn preview_pending(&self) -> bool {
        matches!(self.state, State::Pending(_))
    }
    fn preview_ui(&self, ui: &mut egui::Ui, ws: &Workspace) {
        ui.label(format!("目標 / Target: {}", self.name));
        match &self.state {
            State::Idle => {
                ui.label("等待預覽 / Waiting for preview");
            }
            State::Pending(_) => {
                ui.label("等待預覽 / Waiting for preview");
                if let Some(report) = ws.progress().filter(|r| r.editing) {
                    ui.spinner();
                    ui.label(format!(
                        "{} · {:.1}s",
                        report.source,
                        report.elapsed.as_secs_f64()
                    ));
                    if let Some(p) = report.value {
                        if let Some(total) = p.total.filter(|n| *n > 0) {
                            ui.add(egui::ProgressBar::new(
                                (p.processed as f64 / total as f64).clamp(0., 1.) as f32,
                            ));
                            ui.label(format!("{} / {total}", p.processed));
                        } else {
                            ui.label(format!("{}", p.processed));
                        }
                    }
                }
            }
            State::Error(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            State::Ready(p) => {
                ui.label(format!(
                    "{} · Byte 0x{:X}～0x{:X}",
                    self.params.kind.label(),
                    p.range.start(),
                    p.range.end() - 1
                ));
                ui.label(format!(
                    "寫入 / Write: {} Bytes · 改值 / Changed: {}",
                    dual(p.range.len()),
                    dual(p.changed_bytes)
                ));
                ui.label(format!(
                    "長度 / Length: {} → {} Bytes",
                    dual(p.old_len),
                    dual(p.new_len)
                ));
                if let Some(r) = p.moved_range {
                    ui.colored_label(
                        if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(118, 176, 255)
                        } else {
                            egui::Color32::from_rgb(25, 80, 164)
                        },
                        format!(
                            "移動 / Move: 0x{:X}～0x{:X} → 0x{:X}～0x{:X}, {} Bytes",
                            r.start(),
                            r.end() - 1,
                            r.start() + p.range.len(),
                            r.end() - 1 + p.range.len(),
                            dual(p.moved_bytes)
                        ),
                    );
                }
                ui.label(format!(
                    "選區外 / Outside selection: {} Bytes",
                    dual(self.outside(p))
                ));
                if p.changed_bytes == 0 && p.mode == EditMode::Overwrite {
                    ui.label("無變更 / No change");
                }
                let color = edit_color(ui, p.mode == EditMode::Insert);
                sample(ui, &p.first, &p.last, p.omitted, color);
                ui.label("保留 / Retained: unchanged outside write or moved range");
                ui.label(format!(
                    "歷史資料 / History payload: {} Bytes; allocation checked at commit",
                    dual(p.range.len())
                ));
                if let Some(sel) = self.target.selection {
                    ui.label(format!(
                        "原選區 / Original selection: 0x{:X}～0x{:X}",
                        sel.range().start(),
                        sel.range().end() - 1
                    ));
                }
            }
        }
    }
    pub(super) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        ws: &mut Workspace,
        ime: bool,
    ) -> DialogAction {
        let ctx = ui.ctx().clone();
        let enter = fresh_key(&ctx, Key::Enter);
        let mut move_focus = false;
        ui.heading(if self.inline {
            "序列寫入 / Sequence write"
        } else {
            "重複寫入 / Repeat write"
        });
        let available = ui.available_width();
        let height = if self.inline {
            (ui.available_height() - 45.).max(40.)
        } else {
            (ctx.content_rect().height() * 0.57).clamp(110., 440.)
        };
        egui::ScrollArea::vertical()
            .max_height(height)
            .show(ui, |ui| {
                if available >= 780. {
                    ui.columns(2, |cols| {
                        move_focus = self.controls(&mut cols[0], enter);
                        self.observe(ws);
                        self.update_preview(ws, &ctx);
                        self.preview_ui(&mut cols[1], ws);
                    });
                } else {
                    move_focus = self.controls(ui, enter);
                    self.observe(ws);
                    self.update_preview(ws, &ctx);
                    ui.separator();
                    self.preview_ui(ui, ws);
                }
            });
        let outside = match &self.state {
            State::Ready(p) => self.outside(p),
            _ => 0,
        };
        if outside > 0 {
            ui.checkbox(
                &mut self.confirmed,
                format!("確認額外寫入 / Confirm outside selection: {outside} Bytes"),
            );
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        let mut action = DialogAction::Keep;
        ui.horizontal_wrapped(|ui| {
            let enabled = matches!(self.state, State::Ready(_))
                && self.rounding.is_none()
                && (outside == 0 || self.confirmed)
                && !ime
                && !ws.editing();
            let label = match &self.state {
                State::Ready(p) => format!("{} {} Bytes", self.params.kind.label(), p.range.len()),
                _ => "套用 / Apply".into(),
            };
            let response = ui.add_enabled(enabled, egui::Button::new(label));
            if move_focus && enabled {
                response.request_focus();
            }
            if response.clicked()
                && !move_focus
                && !repeated_confirmation(&ctx)
                && let State::Ready(p) = &self.state
                && let Ok(r) = self.request()
            {
                match ws.submit(self.target, p, r.pattern, &ctx) {
                    Ok(()) => {
                        action = if ws.completion_pending() {
                            DialogAction::Pending
                        } else {
                            DialogAction::Close
                        }
                    }
                    Err(e) => self.error = Some(pattern_error(self.params.kind.mode(), &e)),
                }
            }
            if matches!(self.state, State::Error(_))
                && ui.button("重試預覽 / Retry preview").clicked()
            {
                self.cancel(ws);
                self.error = None;
                ctx.request_repaint();
            }
            if ui.button("取消 / Cancel").clicked() {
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
        assert!(pattern_error(EditMode::Overwrite, &error).contains("Expand file first"));
        assert_eq!(pattern_error(EditMode::Insert, &error), error.to_string());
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
                pattern_error(EditMode::Overwrite, &error),
                error.to_string()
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
        assert_eq!(d.calculate().unwrap().0, 512);
        d.unit = AddressUnit::FourBytes;
        d.size = "0".into();
        assert_eq!(d.calculate().unwrap().0, 4);
        d.inclusive_end = false;
        d.size = "5".into();
        d.pattern = "FF 03".into();
        let (len, p) = d.calculate().unwrap();
        assert_eq!(len, 5);
        assert_eq!(
            pattern_sample(len, &p),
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
        assert!(d.calculate().is_err());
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
