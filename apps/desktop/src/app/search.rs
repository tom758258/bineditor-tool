use super::*;
use crate::workspace::{EditTarget, PageAction, Query, ReplaceReady};
use bineditor_tool_core::SearchRequest;

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    replace_open: bool,
    pub(super) replace_focus: bool,
    pub(super) replacement: String,
    replace_instance: u64,
    replace_revision: u64,
    replace_validation: Option<(u64, u64, Message)>,
    replace_tab: Option<DocumentId>,
    replace_tab_revision: u64,
    replace_key: Option<(EditTarget, u64, u64)>,
    pub(super) replace_pending: Option<u64>,
    discard_serial: Option<u64>,
    pub(super) replace_plan: Option<(ReplaceReady, usize, u64)>,
    pub(super) focus: bool,
    expanded: bool,
    instance: u64,
    pub pending: Option<Query>,
    pending_window: u64,
    pending_job: Option<u64>,
    pub menu_owner: Option<Id>,
    step: Option<bool>,
}

pub(super) fn commands(l: Lang) -> [(&'static str, Command); 4] {
    [
        (
            l.text("搜尋 HEX (Ctrl+F)", "Find HEX (Ctrl+F)"),
            Command::Find,
        ),
        (
            l.text("上一筆 (Shift+F3)", "Previous (Shift+F3)"),
            Command::Step(true),
        ),
        (l.text("下一筆 (F3)", "Next (F3)"), Command::Step(false)),
        (
            l.text("取代 HEX (Ctrl+H)", "Replace HEX (Ctrl+H)"),
            Command::Replace,
        ),
    ]
}
impl App {
    pub(super) fn search_id(&self) -> Id {
        Id::unique(("hex-pattern", self.ws.active, self.search.instance))
    }
    pub(super) fn owns_search(&self, ctx: &egui::Context) -> bool {
        self.search.open && ctx.memory(|m| m.has_focus(self.search_id()))
            || self.owns_replacement(ctx)
    }
    pub(super) fn replacement_id(&self) -> Id {
        Id::unique((
            "hex-replacement",
            self.ws.active,
            self.search.replace_instance,
        ))
    }
    pub(super) fn owns_replacement(&self, ctx: &egui::Context) -> bool {
        self.search.open
            && self.search.replace_open
            && ctx.memory(|m| m.has_focus(self.replacement_id()))
    }
    pub(super) fn current_search_help_field(&self, id: Id) -> bool {
        self.search.open
            && self.ws.active_tab().is_some_and(|t| !t.invalid)
            && (id == self.search_id() || (self.search.replace_open && id == self.replacement_id()))
    }
    pub(super) fn restore_search_help_field(&mut self, id: Id) {
        if !self.current_search_help_field(id) {
            return;
        }
        self.focus_grid = false;
        if id == self.search_id() {
            self.search.focus = true;
        } else {
            self.search.replace_focus = true;
        }
    }
    pub(super) fn open_replace(&mut self) {
        self.sync_replace_tab();
        if self.ws.edit_target().is_none() {
            return;
        }
        self.open_search();
        self.search.replace_open = true;
        self.search.replace_focus = self
            .ws
            .active_tab()
            .is_some_and(|t| !t.search.text.is_empty());
        self.search.focus = !self.search.replace_focus;
    }
    fn clear_replace(&mut self) {
        if let Some(t) = self.ws.active_tab_mut() {
            t.search.revoke_replacement();
        }
        self.search.replace_instance = self.search.replace_instance.wrapping_add(1);
        self.search.replacement.clear();
        self.search.replace_focus = false;
        self.paste_after_write = None;
        self.search.replace_plan = None;
        self.search.replace_validation = None;
        self.ws.retire_replace();
        self.search.replace_key = None;
        if let Some(serial) = self.search.replace_pending.take() {
            self.ws.cancel_replace_preview(serial);
        }
        self.ws.cancel_field_paste();
    }
    pub(super) fn sync_replace_tab(&mut self) {
        let revision = self.ws.tab_revision();
        if self.search.replace_tab_revision != revision || self.search.replace_tab != self.ws.active
        {
            self.clear_replace();
            self.search.replace_tab_revision = revision;
            self.search.replace_tab = self.ws.active;
        }
    }
    pub(super) fn open_search(&mut self) {
        self.help.clear_surface();
        self.sync_replace_tab();
        if self.ws.active_tab().is_some_and(|t| !t.invalid) {
            if !self.search.open {
                self.search.instance = self.search.instance.wrapping_add(1)
            }
            self.search.open = true;
            self.search.focus = true;
            self.focus_grid = false;
        }
    }
    fn close_search(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.ws.active_tab_mut() {
            t.search.interrupt()
        }
        ctx.memory_mut(|m| {
            m.surrender_focus(self.search_id());
            m.request_focus(grid::grid_id())
        });
        self.ws.cancel_field_paste();
        self.clear_replace();
        self.search.replace_open = false;
        self.search.open = false;
        self.search.focus = false;
        self.search.step = None;
        self.focus_grid = true;
    }
    pub(super) fn search_keys(&mut self, ctx: &egui::Context, events: &[egui::Event]) -> bool {
        if self.search.open && self.fresh_escape(ctx) {
            if self.search.replace_plan.take().is_some() {
                self.ws.retire_replace();
                return true;
            }
            if let Some(serial) = self.search.replace_pending.take() {
                self.ws.cancel_replace_preview(serial);
                return true;
            }
            self.close_search(ctx);
            return true;
        }
        let field = self.owns_search(ctx);
        if field {
            self.route_text_clipboard(ctx)
        }
        if field || !ctx.egui_wants_keyboard_input() || ctx.memory(|m| m.has_focus(grid::grid_id()))
        {
            for event in events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers: m,
                    ..
                } = event
                    && !m.alt
                    && !m.mac_cmd
                {
                    if *key == Key::F && m.ctrl && !m.shift {
                        self.execute(Command::Find, ctx);
                        return true;
                    }
                    if *key == Key::H && m.ctrl && !m.shift {
                        ctx.input_mut(|i|i.events.retain(|e| !matches!(e,egui::Event::Key{key:Key::H,modifiers,..} if modifiers.ctrl)));
                        self.execute(Command::Replace, ctx);
                        return true;
                    }
                    if *key == Key::F3 && !m.ctrl && !m.command {
                        self.execute(Command::Step(m.shift), ctx);
                        return true;
                    }
                }
            }
        }
        field && !events.iter().any(|e|matches!(e,egui::Event::Key{key:Key::Tab|Key::W,modifiers,pressed:true,..} if modifiers.ctrl))
    }
    pub(super) fn step(&mut self, back: bool) {
        if self
            .ws
            .active_tab()
            .is_some_and(|t| t.search.text.is_empty())
        {
            self.open_search();
            if let Some(t) = self.ws.active_tab_mut() {
                t.search.status = msg!("請輸入完整 HEX 位元組", "Enter complete HEX bytes")
            }
        } else {
            self.search.step = Some(back)
        }
    }
    fn send_search(&mut self, request: SearchRequest, offset: u64, ctx: &egui::Context) {
        if self.ws.field_submit_blocked || self.ime || self.paste_after_write.is_some() {
            return;
        }
        if let Some(q) = self.ws.query(request, offset) {
            if self.ws.open_incumbent() && self.ws.queued.is_none() {
                self.search.pending_window = self.search.instance;
                self.search.pending_job = self.ws.incumbent();
                self.search.pending = Some(q);
            } else {
                self.ws.submit_search(q, None, ctx)
            }
        }
    }
    pub(super) fn busy_search(&mut self, ctx: &egui::Context, q: Query, escape: bool) {
        let l = self.ws.lang;
        if self.ws.reject_stale(q) || self.search.instance != self.search.pending_window {
            self.search.pending = None;
            return;
        }
        let current = self.ws.incumbent();
        let mut choice = None;
        let can_replace = current == self.search.pending_job && self.ws.can_replace();
        egui::Modal::new(Id::unique(("wait-search", self.gesture_epoch, current))).show(
            ctx,
            |ui| {
                ui.set_max_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                title_band(ui, l.text("搜尋 HEX", "Find HEX"), false);
                for (_, label) in self.ws.work_labels(None).0 {
                    ui.add(work_label(&label)).on_hover_text(label);
                }
                if ui
                    .button(if current.is_some() {
                        l.text("等待後搜尋", "Wait then search")
                    } else {
                        l.text("搜尋", "Search")
                    })
                    .clicked()
                {
                    choice = Some(None)
                }
                if ui
                    .add_enabled(
                        can_replace,
                        egui::Button::new(l.text("取消目前，再搜尋", "Cancel current then search")),
                    )
                    .clicked()
                {
                    choice = Some(current)
                }
                if ui.button(l.text("返回", "Return")).clicked() || escape {
                    self.search.pending = None
                }
            },
        );
        if let Some(replace) = choice
            && !escape
            && ctx.input(|i| i.focused)
        {
            self.search.pending = None;
            self.ws.confirm_search(q, replace, ctx)
        }
    }
    pub(super) fn search_window(&mut self, ctx: &egui::Context) {
        // Preferences only suspend input; they do not cancel an accepted search or retire its results.
        if self.preferences.draft.is_some() {
            return;
        }
        let l = self.ws.lang;
        self.sync_replace_tab();
        if self.ws.active.is_none() {
            self.search.open = false
        }
        if self.modal() {
            self.search.replace_plan = None;
            self.ws.retire_replace();
            if let Some(serial) = self.search.replace_pending.take() {
                self.ws.cancel_replace_preview(serial);
            }
            if let Some(t) = self.ws.active_tab_mut()
                && self.search.pending.is_none()
            {
                t.search.interrupt()
            }
            self.search.step = None;
            return;
        }
        let mut submit = None;
        if self.search.open {
            let mut open = true;
            let id = self.search_id();
            let focus = std::mem::take(&mut self.search.focus);
            let screen = ctx.content_rect();
            let can_submit = !self.ime
                && !self.ws.field_submit_blocked
                && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
            let name = self
                .ws
                .active_tab()
                .unwrap()
                .path
                .as_ref()
                .map(|p| self.ws.work_path(p));
            let replace_id = self.replacement_id();
            let replace_focus = std::mem::take(&mut self.search.replace_focus);
            let target = self.ws.replacement_target();
            let available = self.ws.replace_available();
            if !available && self.search.replace_plan.is_some() {
                self.search.replace_plan = None;
                self.ws.retire_replace();
            }
            let mut replace_action = 0;
            let mut replace_error = None;
            if let Some(serial) = self.search.replace_pending
                && let Some(plan) = self.ws.take_replace(serial)
            {
                self.search.replace_pending = None;
                match self.ws.replace_evictions(&plan) {
                    Ok(n) => self.search.replace_plan = Some((plan, n, serial)),
                    Err(e) => replace_error = Some(e),
                }
            }
            if let Some(serial) = self.search.replace_pending
                && !self.ws.replacement_pending(serial)
            {
                self.search.replace_pending = None;
            }
            let t = self.ws.active_tab_mut().unwrap();
            t.observe_position();
            let ready = t.search_ready();
            let mut locate = None;
            let mut editing = focus;
            let window = egui::Window::new(l.text("搜尋 HEX", "Find HEX"))
                .id(Id::unique("search-window"))
                .open(&mut open)
                .collapsible(false)
                .default_width(352.)
                .default_height((screen.height() - 140.).clamp(120., 500.))
                .default_pos(egui::pos2((screen.right() - 395.).max(8.), 76.))
                .max_width((screen.width() - 40.).max(200.))
                .max_height((screen.height() - 70.).max(100.))
                .vscroll(true);
            window.show(ctx, |ui| {
                ui.set_min_width(260.);
                ui.add(
                    egui::Label::new(name.unwrap_or_else(|| t.name().get(l).to_owned())).truncate(),
                )
                .on_hover_text(t.source_label().get(l));
                let s = &mut t.search;
                let field = transfer_dialog::show_field(
                    ui,
                    egui::TextEdit::multiline(&mut s.text)
                        .id(id)
                        .hint_text("AA 55 AA")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                if focus {
                    field.response.request_focus()
                }
                editing |= field.response.changed()
                    || field.response.gained_focus()
                    || field.response.clicked()
                    || (field.response.has_focus() && self.ime);
                let find_changed = field.response.changed();
                if find_changed {
                    s.changed()
                }
                let controls = (
                    self.gesture_epoch,
                    id,
                    s.control_key(),
                    t.position.selection.map(|v| (v.anchor, v.cursor)),
                );
                let fixed_mode = s.fixed.is_some();
                ui.push_id(controls, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        details::hint(ui, l.text(
                            "完整 HEX 位元組可重疊命中，不能跨越空缺。再次按固定目前選區可更新範圍。F3 向後搜尋，Shift+F3 反向搜尋。",
                            "Complete hex bytes can match at overlapping positions but never across gaps. Select the current selection again to refresh it. F3 searches forward and Shift+F3 backward.",
                        ));
                        if ui
                            .add(segment(!fixed_mode, l.text("全檔", "Whole file")))
                            .clicked()
                            && s.fixed.is_some()
                        {
                            s.fixed = None;
                            s.stale = false;
                            s.changed()
                        }
                        if ui
                            .add_enabled(
                                t.position.selection.is_some(),
                                segment(fixed_mode, l.text("固定目前選區", "Use current selection")),
                            )
                            .clicked()
                        {
                            s.fixed = t.position.selection.map(|v| v.range());
                            s.stale = false;
                            s.changed()
                        }
                    });
                    let r = s.fixed.unwrap_or(t.position.bounds);
                    if t.invalid {
                        ui.label(l.text(
                            "來源失效，請重新檢查並重新載入",
                            "Source invalid. Check again and reload.",
                        ));
                    } else if !ready {
                        ui.label(l.text("正在檢查來源…", "Checking source…"));
                    } else if s.stale {
                        ui.label(if t.position.selection.is_some() {
                            l.text("固定範圍已失效，請再按「固定目前選區」", "Range expired. Click Use current selection again.")
                        } else {
                            l.text("固定範圍已失效，請改選全檔，或建立選區後重新取得。", "Range expired. Choose Whole file or create a selection first, then click Use current selection.")
                        });
                    } else if r.is_empty() {
                        ui.label("0 Bytes");
                    } else {
                        ui.monospace(format!(
                            "0x{:X} - 0x{:X} · {} {}",
                            r.start(),
                            r.end() - 1,
                            r.len(),
                            l.bytes(r.len())
                        ));
                    }
                    ui.add_enabled_ui(can_submit && !s.stale && ready, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (back, label) in [
                                (true, l.text("上一筆", "Previous")),
                                (false, l.text("下一筆", "Next")),
                            ] {
                                if ui
                                    .button(label)
                                    .on_hover_text(if back { "Shift+F3" } else { "F3" })
                                    .clicked()
                                {
                                    self.search.step = Some(back)
                                }
                            }
                            if ui.button(l.text("列出全部", "List all")).clicked() {
                                self.search.expanded = true;
                                submit = Some((SearchRequest::All, 0))
                            }
                        });
                    });
                    if ready {
                        ui.label(s.status.get(l));
                    }
                    if ui
                        .add_enabled(
                            target.is_some() || self.search.replace_open,
                            egui::Button::new(if self.search.replace_open {
                                l.text("收起取代", "Hide replacement")
                            } else {
                                l.text("取代 HEX", "Replace HEX")
                            }),
                        )
                        .clicked()
                    {
                        self.search.replace_open = !self.search.replace_open;
                        if !self.search.replace_open {
                            replace_action = 4;
                        }
                    }
                    if self.search.replace_open {
                        details::field(ui,l.text("只等長覆寫，不受插入模式影響。單筆須先定位。","Equal-length overwrite even in Insert. Locate a hit for single replacement."),l.text("例如 AA AA 可換為 11 22。全部取代略過重疊，AA AA AA 只換一次。","Replace AA AA with 11 22. Replace all skips overlaps, so AA AA AA changes only once."));
                        let field = transfer_dialog::show_field(
                            ui,
                            egui::TextEdit::multiline(&mut self.search.replacement)
                                .id(replace_id)
                                .hint_text("11 22")
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        );
                        if replace_focus {
                            field.response.request_focus()
                        }
                        editing |= field.response.changed() || field.response.has_focus();
                        if field.response.changed() {
                            self.search.replace_revision =
                                self.search.replace_revision.wrapping_add(1);
                        }
                        let key = target
                            .map(|t| (t, s.replacement_revision(), self.search.replace_revision));
                        if self.search.replace_key != key || field.response.changed() {
                            if self.search.replace_plan.take().is_some() {
                                replace_action = 7;
                            }
                            if let Some(serial) = self.search.replace_pending.take() {
                                replace_action = 6;
                                self.search.discard_serial = Some(serial);
                            }
                            self.search.replace_key = key;
                        }
                        let input_key = (s.control_key().0, self.search.replace_revision);
                        if self
                            .search
                            .replace_validation
                            .as_ref()
                            .is_none_or(|(a, b, _)| (*a, *b) != input_key)
                        {
                            use bineditor_tool_core::hex_pattern_length;
                            let error = match (
                                hex_pattern_length(&s.text),
                                hex_pattern_length(&self.search.replacement),
                            ) {
                                (Err(e), _) => {
                                    msg!(lang, "搜尋格式：{}", "Find pattern: {}", lang.error(&e))
                                }
                                (_, Err(e)) => msg!(
                                    lang,
                                    "取代格式：{}",
                                    "Replacement pattern: {}",
                                    lang.error(&e)
                                ),
                                (Ok(a), Ok(b)) if a != b => {
                                    msg!(
                                        "搜尋與取代的位元組數必須相同",
                                        "Find and replace patterns must have the same byte count"
                                    )
                                }
                                _ => Message::default(),
                            };
                            self.search.replace_validation =
                                Some((input_key.0, input_key.1, error));
                        }
                        let valid = self
                            .search
                            .replace_validation
                            .as_ref()
                            .unwrap()
                            .2
                            .get(l)
                            .is_empty();
                        if !valid {
                            ui.label(self.search.replace_validation.as_ref().unwrap().2.get(l));
                        }
                        if !available {
                            ui.label(l.text(
                                "目前工作進行中，請稍後再試",
                                "Work in progress. Retry when finished.",
                            ));
                        }
                        // A step already routed in this frame takes priority over
                        // an unaccepted replacement gesture, regardless of event order.
                        let enabled = available
                            && self.search.step.is_none()
                            && valid
                            && can_submit
                            && !s.stale
                            && !field.response.changed()
                            && !find_changed
                            && !self.search.replacement.is_empty();
                        ui.push_id(
                            (
                                self.search.replace_instance,
                                self.search.replace_key.as_ref().map(|(_, k, _)| *k),
                                self.search.replace_revision,
                                self.search
                                    .replace_plan
                                    .as_ref()
                                    .map(|(_, _, serial)| *serial),
                                self.gesture_epoch,
                            ),
                            |ui| {
                                if ui
                                    .add_enabled(
                                        enabled && s.replacement_hit().is_some(),
                                        egui::Button::new(
                                            l.text("取代這一筆", "Replace current match"),
                                        ),
                                    )
                                    .on_disabled_hover_text(
                                        l.text("請先定位一筆", "Locate a match first"),
                                    )
                                    .clicked()
                                {
                                    replace_action = 1;
                                }
                                if ui
                                    .add_enabled(
                                        enabled,
                                        egui::Button::new(
                                            l.text("預覽全部取代", "Preview replace all"),
                                        ),
                                    )
                                    .clicked()
                                {
                                    replace_action = 2;
                                }
                                if let Some((plan, n, _)) = &self.search.replace_plan {
                                    let p = plan.preview();
                                    ui.label(format!(
                                        "{} · {}",
                                        l.text("取代 HEX", "Replace HEX"),
                                        match t.format {
                                            bineditor_tool_core::Format::Binary => "BIN",
                                            _ => "Intel HEX",
                                        }
                                    ));
                                    ui.label(l.text("目前記憶體內容", "Current memory contents"));
                                    ui.label(l.text(
                                        "本次等長覆寫，後段位址不移動",
                                        "Equal-length overwrite; no address shift",
                                    ));
                                    if t.format == bineditor_tool_core::Format::IntelHex {
                                        ui.label(l.text(
                                            "位址範圍及空缺不變",
                                            "HEX bounds and gaps unchanged",
                                        ));
                                        ui.label(l.text("起始記錄不變", "Start records unchanged"));
                                    }
                                    let excerpt = |text: &str| {
                                        let mut chars = text.chars();
                                        let mut shown: String = chars.by_ref().take(48).collect();
                                        if chars.next().is_some() {
                                            shown.push('…');
                                        }
                                        shown
                                    };
                                    ui.label(format!(
                                        "P: {} → Q: {} · n = {} Bytes",
                                        excerpt(&s.text),
                                        excerpt(&self.search.replacement),
                                        p.first.len()
                                    ));
                                    ui.label(format!(
                                        "{}: 0x{:X} - 0x{:X}",
                                        if s.fixed.is_some() {
                                            l.text("固定選區", "Fixed range")
                                        } else {
                                            l.text("全檔", "Full file")
                                        },
                                        p.scope.start(),
                                        p.scope.end() - 1
                                    ));
                                    ui.label(format!(
                                        "{}: {} · {}: {}",
                                        l.text("筆數", "Matches"),
                                        p.hits,
                                        l.text("段數", "Segments"),
                                        p.segments
                                    ));
                                    ui.label(format!(
                                        "{}: {} Bytes · {}: {} Bytes",
                                        l.text("覆寫", "Written"),
                                        p.written,
                                        l.text("修改", "Changed"),
                                        p.changed
                                    ));
                                    ui.label(format!(
                                        "{}: {} Bytes · {}: {}",
                                        l.text("歷史", "History"),
                                        p.history_bytes,
                                        l.text(
                                            "將移除舊操作紀錄（筆）",
                                            "History entries to remove"
                                        ),
                                        n
                                    ));
                                    ui.monospace(format!(
                                        "{}: 0x{:X} - 0x{:X} · {} Bytes",
                                        l.text("首尾跨度", "First-to-last span"),
                                        p.span.start(),
                                        p.span.end() - 1,
                                        p.span.len()
                                    ));
                                    ui.label(format!(
                                        "{}: {} Bytes → {} Bytes",
                                        if t.format == bineditor_tool_core::Format::Binary {
                                            l.text("檔案長度", "File length")
                                        } else {
                                            l.text("有效資料", "Defined data")
                                        },
                                        p.defined,
                                        p.defined
                                    ));
                                    ui.label(format!(
                                        "{}: {} Bytes · {}: {}",
                                        l.text("省略", "Omitted"),
                                        p.written.saturating_sub(p.samples.len() as u64),
                                        l.text("省略段數", "Omitted segments"),
                                        p.omitted_segments
                                    ));
                                    for (address, old, new) in &p.samples {
                                        ui.monospace(format!(
                                            "0x{address:X}: {old:02X} → {new:02X}"
                                        ));
                                    }
                                    if ui.button(l.text("返回", "Return")).clicked() {
                                        replace_action = 5;
                                    }
                                    if ui
                                        .add_enabled(
                                            enabled,
                                            egui::Button::new(format!(
                                                "{} {}",
                                                l.text("全部取代", "Replace all"),
                                                p.hits
                                            )),
                                        )
                                        .clicked()
                                    {
                                        replace_action = 3;
                                    }
                                }
                            },
                        );
                    }
                    if ready
                        && let Some(list) = &s.list
                        && list.total > 0
                        && !list.starts.is_empty()
                    {
                        ui.push_id((self.gesture_epoch, list.id), |ui| {
                            let end = list.offset + list.starts.len() as u64;
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .button(if self.search.expanded {
                                        l.text("收合", "Hide results")
                                    } else {
                                        l.text("展開", "Show results")
                                    })
                                    .clicked()
                                {
                                    self.search.expanded = !self.search.expanded
                                }
                                ui.label(format!("{} - {end} / {}", list.offset + 1, list.total));
                            });
                            if !self.search.expanded {
                                return;
                            }
                            ui.horizontal_wrapped(|ui| {
                                for (label, action) in [
                                    (l.text("首頁", "First"), PageAction::First),
                                    (l.text("上一頁", "Back"), PageAction::Back),
                                    (l.text("下一頁", "More"), PageAction::More),
                                    (l.text("末頁", "Last"), PageAction::Last),
                                ] {
                                    let target = list.page_target(action, r);
                                    if ui
                                        .add_enabled(
                                            can_submit && target.is_some(),
                                            egui::Button::new(label),
                                        )
                                        .clicked()
                                    {
                                        submit = target
                                    }
                                }
                            });
                            // A row click changes the selection, not the batch.
                            // Keep the scroll state stable and guard each gesture separately.
                            let batch = Id::unique(("search-results", id, list.id));
                            ui.scope_builder(egui::UiBuilder::new().scope_id(batch), |ui| {
                                egui::ScrollArea::vertical().max_height(150.).show_rows(
                                    ui,
                                    ui.spacing().interact_size.y,
                                    list.starts.len(),
                                    |ui, rows| {
                                        for i in rows {
                                            let a = list.starts[i];
                                            let d = t.position.unit.display_address(a);
                                            let label = format!(
                                                "{}   0x{a:X}   ({:X}+{})",
                                                list.offset + i as u64 + 1,
                                                d.address,
                                                d.offset
                                            );
                                            if ui
                                                .push_id((controls, a), |ui| {
                                                    ui.selectable_label(
                                                        s.hit.is_some_and(|h| h.start() == a),
                                                        label,
                                                    )
                                                })
                                                .inner
                                                .clicked()
                                            {
                                                locate = ByteRange::from_len(a, list.length).ok()
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    }
                });
            });
            if let Some(range) = locate {
                t.locate(range);
                self.focus_grid = true
            }
            if editing {
                self.ws.retain_edit_focus();
            }
            if !open {
                self.close_search(ctx);
                return;
            }
            if let Some(serial) = self.search.discard_serial.take() {
                self.ws.cancel_replace_preview(serial);
            }
            match replace_action {
                1 | 2 => {
                    self.search.replace_plan = None;
                    match self.ws.start_replace(
                        replace_action == 1,
                        self.search.replacement.clone(),
                        ctx,
                    ) {
                        Ok(serial) => {
                            if replace_action == 2 {
                                self.search.replace_pending = Some(serial);
                            }
                        }
                        Err(e) => replace_error = Some(e),
                    }
                }
                3 => {
                    if let (Some(target), Some((plan, n, serial))) =
                        (target, self.search.replace_plan.take())
                        && let Err(e) = self.ws.submit_replace(target, serial, plan, n, ctx)
                    {
                        replace_error = Some(e);
                    }
                }
                4 => self.clear_replace(),
                5 | 7 => {
                    self.ws.retire_replace();
                    self.search.replace_plan = None;
                    self.search.replace_pending = None;
                }
                _ => {}
            }
            if let Some(e) = replace_error {
                self.ws.replacement_failure(target, Message::error(&e));
            }
        }
        if let Some(back) = self.search.step.take()
            && let Some(t) = self.ws.active_tab_mut().filter(|t| t.search_ready())
        {
            if t.search.stale || t.search.text.is_empty() {
                self.open_search()
            } else if let Some(r) = t.step_request(back) {
                submit = Some((r, 0))
            } else {
                let status = t.search.status.clone();
                self.ws.success(status);
            }
        }
        if let Some((r, offset)) = submit {
            self.send_search(r, offset, ctx)
        }
    }
}
