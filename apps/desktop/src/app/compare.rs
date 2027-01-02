use super::compare_layout::{self, Aux};
use super::*;
use crate::{
    compare_grid::{CompareGrid, ContextHit, grid_id},
    workspace::{CompareAcceptance, Pair},
};
use bineditor_tool_core::{SearchRequest, hex_pattern_length};

pub(super) struct PairDraft {
    ids: [Option<DocumentId>; 2],
    bases: [String; 2],
    pub suspended: bool,
    error: Option<Message>,
    edit_epoch: u64,
}
impl PairDraft {
    fn requested_pair(&self, ws: &Workspace) -> Option<Pair> {
        let ids = [self.ids[0]?, self.ids[1]?];
        if ids[0] == ids[1] {
            return None;
        }
        let mut bases = [0; 2];
        for side in 0..2 {
            let t = ws.tabs.iter().find(|t| t.id == ids[side])?;
            if t.format == Format::Binary {
                bases[side] = model::parse(&self.bases[side], Radix::Hex).ok()?;
            }
        }
        Some(Pair { ids, bases })
    }
}
// A pointer press is a request for the original comparison target, not for
// whichever source, list or pane happens to occupy the same widget on release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Gesture {
    page: DocumentId,
    revision: u64,
    freshness: u64,
    verified: bool,
    side: usize,
    selection: u64,
    manual: u64,
    tabs: u64,
    focus: u64,
    input: u64,
    priority: bool,
}
// A comparison result can adopt a new logical target without moving the
// cursor. Keep this origin separate from the physical gesture and from the
// publisher's restorable authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SemanticTarget {
    DifferenceStep(Option<u64>, Option<u64>, u64),
    DifferencePage(Option<u64>, Option<u64>, u64),
    DifferenceRow(Option<u64>, Option<u64>, u64, u64),
    SearchStep(Option<u64>, u64, Option<(u64, u64)>, Option<u64>, u64),
    SearchList(Option<u64>, u64, u64, Option<(u64, u64)>),
    SearchRow(Option<u64>, u64, u64, Option<(u64, u64)>, u64),
}
#[derive(Clone, Copy)]
enum Purpose {
    DifferenceStep,
    DifferencePage,
    DifferenceRow,
    SearchStep,
    SearchList,
    SearchRow,
}
impl Purpose {
    const ALL: [Self; 6] = [
        Self::DifferenceStep,
        Self::DifferencePage,
        Self::DifferenceRow,
        Self::SearchStep,
        Self::SearchList,
        Self::SearchRow,
    ];
}
#[derive(Clone, Copy)]
struct SearchOrigin {
    round: Option<u64>,
    generation: u64,
    list_revision: u64,
    hit: Option<(u64, u64)>,
    list: Option<(u64, u64)>,
    cursor: Option<u64>,
    location: u64,
}
impl SearchOrigin {
    fn step(self) -> SemanticTarget {
        SemanticTarget::SearchStep(
            self.round,
            self.generation,
            self.hit,
            self.hit.is_none().then_some(self.cursor).flatten(),
            self.location,
        )
    }
    fn list(self) -> SemanticTarget {
        SemanticTarget::SearchList(self.round, self.generation, self.list_revision, self.list)
    }
    fn row(self) -> SemanticTarget {
        SemanticTarget::SearchRow(
            self.round,
            self.generation,
            self.list_revision,
            self.list,
            self.location,
        )
    }
}
pub(super) type SemanticScope = (SemanticTarget, u64);
fn prospective_scope(
    target: SemanticTarget,
    previous: Option<SemanticTarget>,
    epoch: u64,
) -> SemanticScope {
    // A field edit can change the visible origin during rendering. Use
    // the epoch that observe_comparison_targets will commit at frame end,
    // so an immediate genuinely new press matches the rendered button.
    (
        target,
        epoch.wrapping_add(u64::from(previous != Some(target))),
    )
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct GridAuthority {
    gesture: Gesture,
    navigation: (Option<u64>, u64, u64),
}
// The popup is an actual input owner, not a selection inferred from whichever
// side happens to be active when it is drawn. Its geometric anchor is fixed
// on opening, even when no pointer has ever existed.
#[derive(Clone, Copy)]
struct CompareContext {
    scope: Gesture,
    navigation: (Option<u64>, u64, u64),
    anchor: egui::Pos2,
    hit: Option<ContextHit>, // None means a keyboard request for the focused side.
    id: egui::Id,
    focus_pending: bool,
}
#[derive(Default)]
pub(super) struct Panel {
    clicks: [Option<(DocumentId, u64)>; 2],
    pub pair: Option<PairDraft>,
    pub grid: CompareGrid,
    grid_authority: Option<GridAuthority>,
    pub key: Option<(DocumentId, usize, u64, u64, Command)>,
    pair_serial: u64,
    page_epoch: u64,
    suppress_pointer: bool,
    nav_priority: bool,
    input_epoch: u64,
    observed_targets: [Option<SemanticTarget>; 6],
    target_epochs: [u64; 6],
    context_request: Option<Gesture>,
    context: Option<CompareContext>,
    context_serial: u64,
    pub(super) search_open: bool,
    search_focus: bool,
    hover: Option<(usize, u64)>,
    dock_key: Option<(DocumentId, [DocumentId; 2], u64)>,
    dock_requests: (bool, bool),
    pub(super) dock_choice: Aux,
    pub(super) dock_plan: Option<compare_layout::Plan>,
    layout_suppress_pointer: bool,
}
impl App {
    pub(super) fn begin_comparison_frame(&mut self) {
        self.comparison_ui.key = None;
        self.comparison_ui.nav_priority = false;
        self.observe_comparison_targets();
    }
    fn close_comparison_context(&mut self, ctx: &egui::Context, restore: bool) {
        if let Some(menu) = self.comparison_ui.context.take() {
            egui::Popup::close_id(ctx, menu.id);
            if restore && self.context_current(menu) && !self.modal() {
                ctx.memory_mut(|m| m.request_focus(grid_id(menu.scope.side)));
                self.focus_grid = true;
            }
        }
        self.comparison_ui.context_request = None;
    }
    pub(super) fn prune_comparison_context(&mut self, ctx: &egui::Context) {
        if let Some(menu) = self.comparison_ui.context {
            let valid = self.context_current(menu)
                && !self.modal()
                && !self.ime
                && ctx.input(|i| i.focused);
            if !valid || !egui::Popup::is_id_open(ctx, menu.id) {
                // Don't steal a deliberately moved focus when clicking a
                // different control, tab or text field.
                let restore = valid
                    && ctx
                        .memory(|m| m.focused().is_none() || m.has_focus(grid_id(menu.scope.side)));
                self.close_comparison_context(ctx, restore);
            }
        }
    }
    pub(super) fn comparison_context_escape(&mut self, ctx: &egui::Context) -> bool {
        // egui may already have released menu focus by the time keys run.
        // An owned menu still gets this Escape before any underlying page.
        if self
            .comparison_ui
            .context
            .is_some_and(|m| self.context_current(m))
            && self.fresh_escape(ctx)
        {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            self.close_comparison_context(ctx, true);
            return true;
        }
        self.prune_comparison_context(ctx);
        false
    }
    fn semantic_target(&self, purpose: Purpose) -> Option<SemanticTarget> {
        let c = self
            .ws
            .comparison()
            .filter(|_| self.ws.comparison_active())?;
        let (round, display, location) = c.gesture_navigation();
        let offset = c.shown_page().map(|(offset, _)| offset);
        let s = &c.searches[c.view.side];
        let (generation, list_revision) = s.gesture_revision();
        let origin = SearchOrigin {
            round,
            generation,
            list_revision,
            hit: s.hit.map(|r| (r.start(), r.end())),
            list: s.list.as_ref().map(|l| (l.id, l.offset)),
            cursor: c.view.cursor,
            location,
        };
        Some(match purpose {
            Purpose::DifferenceStep => {
                SemanticTarget::DifferenceStep(round, c.last_rank(), location)
            }
            Purpose::DifferencePage => SemanticTarget::DifferencePage(round, offset, display),
            Purpose::DifferenceRow => {
                SemanticTarget::DifferenceRow(round, offset, display, location)
            }
            Purpose::SearchStep => origin.step(),
            Purpose::SearchList => origin.list(),
            Purpose::SearchRow => origin.row(),
        })
    }
    fn observe_comparison_targets(&mut self) {
        // Withdrawal may restore a publication authority; any observed
        // change of origin nevertheless permanently retires an earlier press.
        for purpose in Purpose::ALL {
            let i = purpose as usize;
            let now = self.semantic_target(purpose);
            if self.comparison_ui.observed_targets[i] != now {
                self.comparison_ui.observed_targets[i] = now;
                self.comparison_ui.target_epochs[i] =
                    self.comparison_ui.target_epochs[i].wrapping_add(1);
            }
        }
    }
    fn semantic_scope(&self, purpose: Purpose) -> Option<SemanticScope> {
        let i = purpose as usize;
        Some(prospective_scope(
            self.semantic_target(purpose)?,
            self.comparison_ui.observed_targets[i],
            self.comparison_ui.target_epochs[i],
        ))
    }
    pub(super) fn compare_command_semantic(&self, command: Command) -> Option<SemanticScope> {
        match command {
            Command::CompareDifference(_) => self.semantic_scope(Purpose::DifferenceStep),
            Command::Step(_) => self.semantic_scope(Purpose::SearchStep),
            _ => None,
        }
    }
    pub(super) fn compare_gesture(&self) -> Option<Gesture> {
        let c = self
            .ws
            .comparison()
            .filter(|_| self.ws.comparison_active())?;
        Some(Gesture {
            page: c.page_id,
            revision: c.revision(),
            freshness: c.gesture_freshness(),
            verified: self.ws.compare_valid(),
            side: c.view.side,
            selection: c.view.selection_epoch,
            manual: c.view.manual_epoch,
            tabs: self.ws.tab_revision(),
            focus: self.gesture_epoch,
            input: self.comparison_ui.input_epoch,
            priority: self.comparison_ui.nav_priority,
        })
    }
    fn grid_authority(&self) -> Option<GridAuthority> {
        Some(GridAuthority {
            gesture: self.compare_gesture()?,
            navigation: self.ws.comparison()?.gesture_navigation(),
        })
    }
    fn context_current(&self, menu: CompareContext) -> bool {
        self.grid_authority()
            == Some(GridAuthority {
                gesture: menu.scope,
                navigation: menu.navigation,
            })
    }
    // Advancing the scope revokes a held pointer even when a key is
    // processed in an earlier frame, or reaches a navigation boundary.
    fn compare_keyboard_priority(&mut self) {
        self.comparison_ui.nav_priority = true;
        self.comparison_ui.input_epoch = self.comparison_ui.input_epoch.wrapping_add(1);
    }
    pub(super) fn compare_pointer_allowed(&self) -> bool {
        !self.comparison_ui.nav_priority
    }
    pub(super) fn remember_click(&mut self, id: DocumentId) {
        if let Some(t) = self.ws.tabs.iter().find(|t| t.id == id && !t.invalid) {
            let clicked = Some((id, t.identity()));
            let pair = &mut self.comparison_ui.clicks;
            if pair[1] != clicked {
                *pair = [pair[1], clicked];
            }
        }
    }
    fn comparison_name(&self, t: &crate::workspace::Tab) -> String {
        t.path.as_deref().map_or_else(
            || t.name().get(self.ws.lang).to_owned(),
            |path| recent::distinct(path, self.ws.tabs.iter().filter_map(|t| t.path.as_deref())),
        )
    }
    fn other_for_pair(&self, first: Option<DocumentId>) -> Option<DocumentId> {
        let [a, b] = self.ws.tabs.as_slice() else {
            return None;
        };
        if a.invalid || b.invalid {
            return None;
        }
        match first? {
            id if id == a.id => Some(b.id),
            id if id == b.id => Some(a.id),
            _ => None,
        }
    }
    pub(super) fn open_pair(&mut self, preselected: Option<DocumentId>) {
        let old = self
            .ws
            .comparison()
            .filter(|_| self.ws.comparison_active() && preselected.is_none());
        let (ids, bases) = if let Some(c) = old {
            (c.pair.ids.map(Some), c.pair.bases.map(|a| format!("{a:X}")))
        } else {
            let a = preselected
                .or(self
                    .ws
                    .active
                    .filter(|id| self.ws.tabs.iter().any(|t| t.id == *id && !t.invalid)))
                .or_else(|| self.ws.tabs.iter().find(|t| !t.invalid).map(|t| t.id));
            let clicks = self.comparison_ui.clicks.map(|entry| {
                entry.and_then(|(id, core)| {
                    self.ws
                        .tabs
                        .iter()
                        .find(|t| t.id == id && t.identity() == core && !t.invalid)
                        .map(|t| t.id)
                })
            });
            let (a, b) = if let [Some(first), Some(last)] = clicks
                && preselected.is_none()
                && a == Some(last)
            {
                (Some(first), Some(last))
            } else if preselected.is_some()
                && clicks.contains(&a)
                && clicks.iter().all(Option::is_some)
            {
                (a, clicks.into_iter().find(|id| *id != a).flatten())
            } else {
                (a, self.other_for_pair(a))
            };
            ([a, b], ["0".into(), "0".into()])
        };
        self.cancel_edit();
        self.ws.retire_replace();
        self.comparison_ui.pair_serial = self.comparison_ui.pair_serial.wrapping_add(1);
        self.comparison_ui.pair = Some(PairDraft {
            ids,
            bases,
            suspended: false,
            error: None,
            edit_epoch: 0,
        });
    }
    pub(super) fn pair_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.comparison_ui.pair.take() else {
            return;
        };
        if d.suspended {
            if self.open_options.is_some()
                || self.picker.is_some()
                || self.pending_open.is_some()
                || self.ws.format_prompt.is_some()
                || self.ws.opening()
                || self.ws.queued.is_some()
            {
                self.comparison_ui.pair = Some(d);
                return;
            }
            d.suspended = false;
        }
        if self.ws.closing() || self.ws.exit_ready {
            return;
        }
        let lang = self.ws.lang;
        let mut confirm = false;
        let mut cancel_incumbent = None;
        let mut cancel = false;
        let mut open = None;
        let original_ids = d.ids;
        for i in 0..2 {
            if d.ids[i].is_some_and(|id| !self.ws.tabs.iter().any(|t| t.id == id)) {
                d.ids[i] = None;
                d.bases[i] = "0".into();
            }
        }
        if d.ids[0].is_none() {
            d.ids[0] = self
                .ws
                .tabs
                .iter()
                .find(|t| !t.invalid && Some(t.id) != d.ids[1])
                .map(|t| t.id)
        }
        if d.ids[1].is_none() {
            d.ids[1] = self.other_for_pair(d.ids[0]);
        }
        if original_ids != d.ids {
            d.edit_epoch = d.edit_epoch.wrapping_add(1);
        }
        egui::Modal::new(Id::unique((
            "comparison-pair",
            self.comparison_ui.pair_serial,
        )))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 64.).clamp(180., 560.));
            if dialog_heading(ui, lang.text("選擇比較檔案", "Choose comparison files")) { cancel = true; return; }
            ui.label(lang.text(
                "比較目前記憶體內容，不修改來源",
                "Compare current contents without modifying sources",
            ));
            for side in 0..2 {
                ui.push_id(side, |ui| {
                    ui.label(if side == 0 { "A" } else { "B" });
                    let selected = d.ids[side]
                        .and_then(|id| self.ws.tabs.iter().find(|t| t.id == id))
                        .map_or_else(
                            || lang.text("請選擇文件", "Select a document").into(),
                            |t| self.comparison_name(t),
                        );
                    egui::ComboBox::from_id_salt("source")
                        .selected_text(selected)
                        .width(240.)
                        .show_ui(ui, |ui| {
                            for t in &self.ws.tabs {
                                let label = format!(
                                    "{} · {}",
                                    self.comparison_name(t),
                                    t.state_label(lang)
                                );
                                if ui
                                    .selectable_label(d.ids[side] == Some(t.id), &label)
                                    .clicked()
                                {
                                    d.ids[side] = Some(t.id);
                                    d.bases[side] = "0".into();
                                    d.error = None;
                                    d.edit_epoch = d.edit_epoch.wrapping_add(1);
                                }
                            }
                        });
                    if let Some(t) =
                        d.ids[side].and_then(|id| self.ws.tabs.iter().find(|t| t.id == id))
                    {
                        ui.label(if t.format == Format::IntelHex {
                            "Intel HEX"
                        } else {
                            "BIN"
                        });
                        ui.label(format!(
                            "{}: {} Bytes / {}: {} Bytes",
                            lang.text("有效資料", "Defined"),
                            t.defined_count(),
                            lang.text("跨度", "Span"),
                            t.position.bounds.len()
                        ));
                        if t.invalid {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                lang.text(
                                    "來源失效，請回到文件重新檢查並重新載入",
                                    "Source invalid. Return to the document, check again and reload.",
                                ),
                            );
                        }
                        if t.format == Format::Binary {
                            ui.horizontal(|ui| {
                                ui.label(lang.text(
                                    "BIN 比較基址 (HEX Byte)",
                                    "BIN comparison base (HEX Byte)",
                                ));
                                if edit_dialog::singleline(ui, &mut d.bases[side]).changed() {
                                    d.edit_epoch = d.edit_epoch.wrapping_add(1);
                                }
                            });
                        } else {
                            ui.label(lang.text("絕對位址", "Absolute addresses"));
                        }
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(lang.text("交換 A / B", "Swap A / B")).clicked() {
                    d.ids.swap(0, 1);
                    d.bases.swap(0, 1);
                    d.edit_epoch = d.edit_epoch.wrapping_add(1);
                }
                details::hint(ui, lang.text(
                    "交換時基址會跟著來源。BIN 基址 1000 讓首 Byte 對齊 Intel HEX 絕對位址 0x1000。",
                    "Bases move with the sources on swap. BIN base 1000 aligns its first byte with Intel HEX address 0x1000.",
                ));
            });
            if let Some(e) = &d.error {
                ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
            }
            dialog_actions(ui, |ui| {
                let ready = d.ids[0].is_some() && d.ids[1].is_some() && d.ids[0] != d.ids[1];
                let incumbent = self.ws.incumbent();
                let reusable = d
                    .requested_pair(&self.ws)
                    .is_some_and(|p| self.ws.pair_reusable(p).unwrap_or(false));
                let action_scope = (
                    "pair-accept",
                    reusable,
                    self.comparison_ui.pair_serial,
                    d.edit_epoch,
                    incumbent,
                    self.ws.queued.as_ref().map(|q| q.serial),
                    self.ws.tab_revision(),
                    self.gesture_epoch,
                );
                ui.push_id(action_scope, |ui| {
                    if reusable {
                        confirm = ui
                            .add_enabled(
                                !self.ime,
                                egui::Button::new(
                                    lang.text("沿用目前比較", "Use current comparison"),
                                ),
                            )
                            .clicked();
                    } else if let Some(incumbent) = incumbent {
                        confirm = ui
                            .add_enabled(
                                ready && !self.ime && self.ws.queued.is_none(),
                                egui::Button::new(lang.text("等待後比較", "Wait then compare")),
                            )
                            .clicked();
                        if ui
                            .add_enabled(
                                ready && !self.ime && self.ws.can_replace(),
                                egui::Button::new(
                                    lang.text("取消目前，再比較", "Cancel current then compare"),
                                ),
                            )
                            .clicked()
                        {
                            confirm = true;
                            cancel_incumbent = Some(incumbent);
                        }
                    } else {
                        confirm = ui
                            .add_enabled(
                                ready && !self.ime,
                                egui::Button::new(lang.text("開始比較", "Start comparison")),
                            )
                            .clicked();
                    }
                });

                if ui
                    .button(lang.text("開啟其他檔案", "Open other file"))
                    .clicked()
                {
                    open = Some(false)
                }
                if ui.button(lang.text("唯讀開啟", "Open read-only")).clicked() {
                    open = Some(true)
                }
                cancel = ui.button(lang.text("取消", "Cancel")).clicked();
            });
        });
        if cancel || self.fresh_escape(ctx) {
            self.focus_grid = true;
            return;
        }
        if let Some(read_only) = open {
            d.suspended = true;
            self.open_options = Some(OpenOptions {
                format: FormatChoice::Auto,
                read_only,
            });
        }
        if confirm {
            if let Some(pair) = d.requested_pair(&self.ws) {
                let was_comparison = self.ws.comparison_active();
                match self.ws.accept_pair(pair, ctx) {
                    Ok(CompareAcceptance::Rejected) => {
                        d.error = Some(msg!("無法比較", "Cannot accept comparison request"));
                    }
                    Ok(accepted) => {
                        if let Some(id) = cancel_incumbent {
                            self.ws.cancel_reserved_comparison_incumbent(accepted, id);
                        }
                        // Reuse retains the accepted comparison's own state.
                        if accepted != CompareAcceptance::Reused {
                            self.comparison_ui.grid.reset();
                            self.search.open = false;
                            self.comparison_ui.search_open = false;
                        }
                        if !was_comparison || accepted != CompareAcceptance::Reused {
                            self.focus_grid = true;
                        }
                        return;
                    }
                    Err(e) => d.error = Some(Message::error(&e)),
                }
            } else {
                d.error = Some(msg!("基址無效", "Invalid base address"));
            }
        }
        self.comparison_ui.pair = Some(d);
    }
    pub(super) fn compare_prompt_dialog(&mut self, ctx: &egui::Context, escape: bool) {
        let l = self.ws.lang;
        let mut answer = None;
        let incumbent = self.ws.comparison_pending();
        egui::Modal::new(Id::unique((
            "comparison-wait",
            incumbent,
            self.ws.incumbent(),
            self.ws.queued.as_ref().map(|q| q.serial),
            self.gesture_epoch,
        )))
        .show(ctx, |ui| {
            title_band(ui, l.text("工作進行中", "Work in progress"), false);
            for (_, label) in self.ws.work_labels(None).0 {
                ui.label(label);
            }
            if ui.button(l.text("等待", "Wait")).clicked() {
                answer = Some(Some(false))
            }
            if self.ws.incumbent() == incumbent
                && self.ws.can_replace()
                && ui
                    .button(l.text("取消目前，再繼續", "Cancel current then continue"))
                    .clicked()
            {
                answer = Some(Some(true))
            }
            if ui.button(l.text("返回", "Return")).clicked() {
                answer = Some(None)
            }
        });
        if let Some(answer) = answer.or(escape.then_some(None)) {
            self.ws.answer_compare(answer, ctx);
        }
    }
    pub(super) fn compare_commands(&self, l: Lang) -> Vec<(&'static str, Command, bool)> {
        let active = self.ws.comparison_active();
        let ready = active && self.ws.compare_valid();
        vec![
            (
                l.text("選擇比較檔案 (Ctrl+M)", "Choose comparison files (Ctrl+M)"),
                Command::ComparePick,
                !self.help.active,
            ),
            (
                l.text("返回編輯", "Return to editing"),
                Command::CompareReturn,
                active,
            ),
            (
                l.text("上一段差異 (Shift+F7)", "Previous difference (Shift+F7)"),
                Command::CompareDifference(true),
                ready,
            ),
            (
                l.text("下一段差異 (F7)", "Next difference (F7)"),
                Command::CompareDifference(false),
                ready,
            ),
            (
                l.text("切換排列", "Toggle layout"),
                Command::CompareLayout,
                active,
            ),
            (
                l.text("差異清單", "Difference list"),
                Command::CompareList,
                active,
            ),
        ]
    }
    pub(super) fn compare_execute(&mut self, command: Command, ctx: &egui::Context) -> bool {
        if command == Command::ComparePick {
            self.open_pair(None);
            return true;
        }
        if !self.ws.comparison_active() {
            return matches!(
                command,
                Command::CompareReturn
                    | Command::CompareDifference(_)
                    | Command::CompareLayout
                    | Command::CompareList
            );
        }
        let prior = self.ws.comparison().map(|c| {
            (
                c.view.selection_epoch,
                c.view.manual_epoch,
                c.view.location_epoch,
            )
        });
        let lang = self.ws.lang;
        match command {
            Command::OptionByte(intent) => {
                if !self.ime && self.option_panel.reverse_byte(&self.ws, intent) {
                    self.inspecting = true;
                    self.option_panel.tab = true;
                    self.option_panel.shown = true;
                    self.comparison_ui.dock_choice = Aux::Inspector;
                }
            }
            Command::CompareReturn => {
                self.ws.leave_comparison();
                self.comparison_ui.search_open = false;
                self.focus_grid = true;
            }
            Command::CompareDifference(b) => {
                self.ws.compare_nav(b, ctx);
                self.focus_grid = !self.compare_search_has_focus(ctx);
            }
            Command::CompareLayout => {
                let c = self.ws.comparison.as_mut().unwrap();
                c.view.stacked = !c.view.stacked;
            }
            Command::CompareList => {
                let c = self.ws.comparison.as_mut().unwrap();
                c.list_open = !c.list_open;
                if c.list_open {
                    self.help.claim_surface(
                        help::Surface::Differences,
                        self.ws.active,
                        self.ws.tab_revision(),
                    );
                }
            }
            Command::Find => {
                self.help.clear_surface();
                self.comparison_ui.search_open = true;
                self.comparison_ui.search_focus = true;
            }
            Command::Step(back) => {
                if self.ws.comparison().is_some_and(|c| {
                    c.searches[c.view.side].stale_scope
                        || hex_pattern_length(&c.searches[c.view.side].text).is_err()
                }) {
                    self.comparison_ui.search_open = true;
                    self.comparison_ui.search_focus = true;
                } else {
                    self.ws.compare_search_step(back, ctx);
                }
            }
            Command::Export => self.begin_export(),
            Command::Array => self.ws.prepare_array(ctx),
            Command::Copy => {
                self.ws.copy(ctx);
                self.focus_grid = true;
            }
            Command::Jump | Command::Range => {
                let c = self.ws.comparison().unwrap();
                let bounds = c.view.bounds[c.view.side];
                if bounds.is_empty() {
                    return true;
                }
                let original = c
                    .view
                    .effective_selection()
                    .map(|s| s.range())
                    .unwrap_or_else(|| ByteRange::from_len(bounds.start(), 1).unwrap());
                let range = command == Command::Range;
                let start = if range {
                    original.start()
                } else {
                    c.view.unit.display_address(original.start()).address
                };
                self.number = Some(NumberDialog {
                    id: c.page_id,
                    core: None,
                    unit: c.view.unit,
                    bounds,
                    original,
                    range,
                    radix: Radix::Hex,
                    mode: if range {
                        AddressMode::Byte
                    } else {
                        AddressMode::Display
                    },
                    span: SpanMode::End,
                    start: format!("{start:X}"),
                    end: format!("{:X}", original.end() - 1),
                    confirm: None,
                    expansion: None,
                    compare_origin: Some((c.view.side, c.revision(), c.view.selection_epoch)),
                });
            }
            Command::All => {
                self.ws.comparison.as_mut().unwrap().view.all();
                self.focus_grid = true;
            }
            Command::Move(m, shift) => {
                self.ws.comparison.as_mut().unwrap().view.key(m, shift);
                self.focus_grid = true;
            }
            Command::Collapse => {
                self.ws.comparison.as_mut().unwrap().view.collapse();
                self.focus_grid = true;
            }
            Command::Context => {
                self.comparison_ui.context_request = self.compare_gesture();
            }
            Command::Open(_) | Command::New | Command::Close(_) | Command::Cycle(_) => {
                return false;
            }
            _ => self
                .ws
                .success(msg!("比較僅供唯讀", "Comparison is read-only")),
        }
        if let Some((a, b, c)) = prior {
            self.ws.compare_changed_manually(a, b, c);
        }
        self.observe_comparison_targets();
        if self.focus_grid && self.ws.comparison_active() && !self.modal() {
            let side = self.ws.comparison().unwrap().view.side;
            ctx.memory_mut(|m| m.request_focus(grid_id(side)));
        }
        let _ = lang;
        true
    }
    pub(super) fn current_comparison_help_field(&self, id: Id) -> bool {
        self.comparison_ui.search_open
            && self.ws.comparison_active()
            && self.ws.compare_valid()
            && self.ws.comparison().is_some_and(|c| {
                id == Id::unique(("compare-pattern", c.page_id, c.view.side, c.revision()))
            })
    }
    pub(super) fn restore_comparison_help_field(&mut self, id: Id) {
        if self.current_comparison_help_field(id) {
            self.focus_grid = false;
            self.comparison_ui.search_focus = true;
        }
    }
    pub(super) fn compare_search_has_focus(&self, ctx: &egui::Context) -> bool {
        self.comparison_ui.search_open
            && self.ws.comparison().is_some_and(|c| {
                ctx.memory(|m| {
                    m.has_focus(Id::unique((
                        "compare-pattern",
                        c.page_id,
                        c.view.side,
                        c.revision(),
                    )))
                })
            })
    }
    pub(super) fn compare_keys(&mut self, ctx: &egui::Context, events: &[egui::Event]) {
        let Some(c) = self.ws.comparison() else {
            return;
        };
        let id = c.page_id;
        let (side, revision, manual) = (c.view.side, c.revision(), c.view.manual_epoch);
        if self.ime || events.iter().any(|e| matches!(e, egui::Event::Ime(_))) {
            self.comparison_ui.grid.reset();
            return;
        }
        // Resolve this frame's actual text owner before consuming any grid
        // clipboard or keyboard event. The preceding response is keyed by
        // current page/side/revision and must be the visible topmost hit.
        let field_id = Id::unique(("compare-pattern", id, side, revision));
        let field_press = self
            .comparison_ui
            .search_open
            .then(|| {
                let response = ctx.read_response(field_id)?;
                if !response.enabled() {
                    return None;
                }
                events.iter().find_map(|event| match event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        ..
                    } if response
                        .interact_rect
                        .intersect(ctx.content_rect())
                        .contains(*pos)
                        && ctx.layer_id_at(*pos) == Some(response.layer_id) =>
                    {
                        Some(*pos)
                    }
                    _ => None,
                })
            })
            .flatten();
        let focus_claim = field_press.filter(|_| !ctx.memory(|m| m.has_focus(field_id)));
        if field_press.is_some() {
            ctx.memory_mut(|m| m.request_focus(field_id));
            self.focus_grid = false;
            self.comparison_ui.grid.reset();
        }
        let field = self.comparison_ui.search_open && ctx.memory(|m| m.has_focus(field_id));
        // Tab can hand focus to a text control this frame. Preserve its
        // events until egui resolves that transition, rather than treating
        // a previous-frame grid focus as final authority.
        let tab_transition = events.iter().any(|e| {
            matches!(e,
                egui::Event::Key {key:Key::Tab,pressed:true, modifiers,..} if !modifiers.ctrl
            )
        });
        let grid = !field
            && !tab_transition
            && ctx.memory(|m| {
                m.has_focus(grid_id(side))
                    || (m.focused().is_none() && m.had_focus_last_frame(grid_id(side)))
            });
        if field {
            // Egui chooses directional focus traversal at begin_pass,
            // possibly before this frame's actual click gave TextEdit
            // ownership. Cancel only that obsolete traversal, not the
            // arrow event: the newly focused field still moves its caret.
            // Tab is a real focus transfer, not a caret movement.
            if !tab_transition
                && events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key {
                            key: Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown,
                            pressed: true, modifiers,
                            ..
                        } if !modifiers.any()
                    )
                })
            {
                // The current owner is confirmed and the actual cardinal
                // key belongs to its editor. Egui's focus-direction getter
                // is internal; the public reset clears traversal only.
                ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            self.route_text_clipboard_with_focus_claim(ctx, focus_claim)
        }
        let keys = events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } if !modifiers.alt && !modifiers.mac_cmd => Some((*key, *repeat, *modifiers)),
                _ => None,
            })
            .collect::<Vec<_>>();
        if self.fresh_escape(ctx) {
            self.compare_keyboard_priority();
            if self.comparison_ui.search_open {
                self.comparison_ui.search_open = false;
                self.focus_grid = true
            } else {
                self.comparison_ui.key = Some((id, side, revision, manual, Command::CompareReturn))
            }
            return;
        }
        // Page/target-changing keys own the frame before any queued
        // navigation or held comparison command. Select by purpose rather
        // than the event array ordering. Opposite cycle keys cancel each
        // other, and never fall back to an older pointer action.
        let transition = |key| {
            keys.iter()
                .any(|(k, r, m)| *k == key && !*r && m.ctrl && !m.shift)
        };
        let cycles = keys
            .iter()
            .filter(|(k, r, m)| *k == Key::Tab && !*r && m.ctrl)
            .map(|(_, _, m)| m.shift);
        let directions = cycles.collect::<Vec<_>>();
        if transition(Key::W) || !directions.is_empty() || transition(Key::M) {
            self.compare_keyboard_priority();
            let command = if transition(Key::W) {
                Some(Command::Close(Close::Page(id)))
            } else if let Some(&back) = directions.first() {
                directions
                    .iter()
                    .all(|&b| b == back)
                    .then_some(Command::Cycle(back))
            } else {
                Some(Command::ComparePick)
            };
            self.comparison_ui.key = command.map(|cmd| (id, side, revision, manual, cmd));
            for &(k, r, m) in &keys {
                if !r && m.ctrl && matches!(k, Key::Tab | Key::W | Key::M) {
                    ctx.input_mut(|i| i.consume_key(m, k));
                }
            }
            return;
        }
        let f7 = keys
            .iter()
            .filter(|(k, r, m)| *k == Key::F7 && !*r && !m.ctrl && !m.command)
            .map(|(_, _, m)| m.shift)
            .collect::<Vec<_>>();
        let f3 = keys
            .iter()
            .filter(|(k, r, m)| *k == Key::F3 && !*r && !m.ctrl && !m.command)
            .map(|(_, _, m)| m.shift)
            .collect::<Vec<_>>();
        if !f7.is_empty() || !f3.is_empty() {
            self.compare_keyboard_priority();
            let (v, diff) = if !f7.is_empty() {
                (f7, true)
            } else {
                (f3, false)
            };
            if v.iter().all(|b| *b == v[0]) {
                self.comparison_ui.key = Some((
                    id,
                    side,
                    revision,
                    manual,
                    if diff {
                        Command::CompareDifference(v[0])
                    } else {
                        Command::Step(v[0])
                    },
                ));
            }
            return;
        }
        for (k, repeat, m) in keys {
            let action = match (k, m.ctrl, m.shift, repeat) {
                (Key::F, true, false, false) => Some(Command::Find),
                (Key::G, true, false, false) => Some(Command::Jump),
                (Key::G, true, true, false) => Some(Command::Range),
                (Key::A, true, false, false) if grid => Some(Command::All),
                (Key::E, true, false, false) if !tab_transition && !field => Some(Command::Export),
                (Key::C, true, false, false) if grid => Some(Command::Copy),
                (Key::F10, false, true, false) | (Key::Menu, false, false, false)
                    if grid && !field =>
                {
                    Some(Command::Context)
                }
                (Key::O, true, false, false) => Some(Command::Open(false)),
                (Key::O, true, true, false) => Some(Command::Open(true)),
                (Key::N, true, false, false) => Some(Command::New),
                (k, ctrl, shift, _) if grid && !field => match (k, ctrl) {
                    (Key::ArrowLeft, false) => Some(Move::Left),
                    (Key::ArrowRight, false) => Some(Move::Right),
                    (Key::ArrowUp, false) => Some(Move::Up),
                    (Key::ArrowDown, false) => Some(Move::Down),
                    (Key::Home, false) => Some(Move::Home),
                    (Key::End, false) => Some(Move::End),
                    (Key::Home, true) => Some(Move::First),
                    (Key::End, true) => Some(Move::Last),
                    (Key::PageUp, false) => Some(Move::PageUp),
                    (Key::PageDown, false) => Some(Move::PageDown),
                    _ => None,
                }
                .map(|m| Command::Move(m, shift)),
                _ => None,
            };
            if action.is_some() {
                if matches!(
                    action,
                    Some(
                        Command::All
                            | Command::Copy
                            | Command::Export
                            | Command::Context
                            | Command::Move(..)
                    )
                ) {
                    // Even a boundary key revokes older pointer ownership.
                    // Context opens with a fresh token; it is not a navigation
                    // priority which would disable its own rendering.
                    self.comparison_ui.input_epoch = self.comparison_ui.input_epoch.wrapping_add(1);
                    self.comparison_ui.grid.reset();
                }
                if matches!(action, Some(Command::Move(..)))
                    && matches!(
                        k,
                        Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
                    )
                {
                    ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                }
                ctx.input_mut(|i| i.consume_key(m, k));
                self.comparison_ui.key = action.map(|a| (id, side, revision, manual, a));
                return;
            }
        }
        if grid && events.iter().any(|e| matches!(e, egui::Event::Copy)) {
            self.comparison_ui.input_epoch = self.comparison_ui.input_epoch.wrapping_add(1);
            self.comparison_ui.grid.reset();
            self.comparison_ui.key = Some((id, side, revision, manual, Command::Copy));
        }
        if grid {
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Copy | egui::Event::Paste(_) | egui::Event::PasteImage(_)
                    )
                })
            })
        }
    }
    pub(super) fn compare_dispatch_key(&mut self, ctx: &egui::Context) {
        if let Some((id, side, revision, manual, command)) = self.comparison_ui.key.take()
            && self.ws.active == Some(id)
            && !self.modal()
            && !self.ime
            && (command != Command::Export || !self.compare_search_has_focus(ctx))
            && !egui::Popup::is_any_open(ctx)
            && self.ws.comparison().is_some_and(|c| {
                c.view.side == side && c.revision() == revision && c.view.manual_epoch == manual
            })
            && (!matches!(
                command,
                Command::Context | Command::Move(..) | Command::All | Command::Copy
            ) || ctx.memory(|m| {
                m.has_focus(grid_id(side))
                    || (m.focused().is_none() && m.had_focus_last_frame(grid_id(side)))
            }))
        {
            self.execute(command, ctx)
        }
        // Keep priority until the next frame, including when a deferred key
        // was dispatched before rendering the remainder of this frame.
    }
    pub(super) fn compare_toolbar(&mut self, ui: &mut egui::Ui) -> Option<Command> {
        let l = self.ws.lang;
        let mut command = None;
        let scope = self.compare_gesture();
        let allowed = self.compare_pointer_allowed();
        // A scoped button is a child Ui, so egui's horizontal_wrapped layout
        // cannot know its size until the child is complete. Move to the next
        // row before creating it instead of wrapping the label to individual
        // glyphs or leaving an inaccessible control off the right edge.
        for (label, c, enabled) in [
            (
                l.text("返回編輯", "Return to editing"),
                Command::CompareReturn,
                true,
            ),
            (
                l.text("選擇比較檔案", "Choose files"),
                Command::ComparePick,
                true,
            ),
            (
                l.text("上一段差異", "Previous difference"),
                Command::CompareDifference(true),
                self.ws.compare_valid(),
            ),
            (
                l.text("下一段差異", "Next difference"),
                Command::CompareDifference(false),
                self.ws.compare_valid(),
            ),
            (
                l.text("切換排列", "Toggle layout"),
                Command::CompareLayout,
                true,
            ),
            (
                l.text("差異清單", "Difference list"),
                Command::CompareList,
                true,
            ),
        ] {
            let (icon, key, selected) = match c {
                Command::CompareReturn => (super::Icon::Back, "Esc", false),
                Command::ComparePick => (super::Icon::Compare, "Ctrl+M", false),
                Command::CompareDifference(true) => (super::Icon::Up, "Shift+F7", false),
                Command::CompareDifference(false) => (super::Icon::Down, "F7", false),
                Command::CompareLayout => (super::Icon::Layout, "", false),
                _ => (
                    super::Icon::List,
                    "",
                    self.ws.comparison().is_some_and(|c| c.list_open),
                ),
            };
            if ui
                .push_id((scope, self.compare_command_semantic(c), label), |ui| {
                    super::toolbar::button(
                        ui,
                        enabled && allowed,
                        icon,
                        label,
                        key,
                        if c == Command::CompareList
                            && self
                                .comparison_ui
                                .dock_plan
                                .is_some_and(|p| p.shared.is_some())
                        {
                            super::toolbar::Hint::Always(
                                l.text("可在右欄切換", "Switch in the right panel"),
                            )
                        } else {
                            super::toolbar::Hint::Disabled(l.text("目前無法操作", "Unavailable"))
                        },
                        selected,
                    )
                })
                .inner
                .clicked()
                && allowed
            {
                command = Some(c)
            }
        }

        if ui
            .push_id((scope, "find"), |ui| {
                super::toolbar::button(
                    ui,
                    allowed,
                    super::Icon::Find,
                    l.text("搜尋 HEX", "Find HEX"),
                    "Ctrl+F",
                    l.text("目前無法操作", "Unavailable"),
                    false,
                )
            })
            .inner
            .clicked()
            && allowed
        {
            command = Some(Command::Find);
        }
        command
    }
    pub(super) fn compare_central(&mut self, ui: &mut egui::Ui, interactive: bool) {
        let epoch = self.ws.tab_revision();
        if self.comparison_ui.page_epoch != epoch {
            self.comparison_ui.page_epoch = epoch;
            self.comparison_ui.grid.reset();
            self.comparison_ui.suppress_pointer =
                ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
        }
        let interactive =
            interactive && !self.comparison_ui.suppress_pointer && self.compare_pointer_allowed();
        if self.comparison_ui.suppress_pointer && !ui.input(|i| i.pointer.any_down()) {
            self.comparison_ui.suppress_pointer = false;
        }
        let l = self.ws.lang;
        let ctx = ui.ctx().clone();
        let authority = self.grid_authority();
        if self.comparison_ui.grid_authority != authority {
            self.comparison_ui.grid.reset();
        }
        let scope = self.compare_gesture();
        let display_scope = self.semantic_scope(Purpose::DifferencePage);
        let row_scope = self.semantic_scope(Purpose::DifferenceRow);
        let c = self.ws.comparison().unwrap();
        let (side, revision) = (c.view.side, c.revision());
        let mut action = None;
        let old = (
            c.view.selection_epoch,
            c.view.manual_epoch,
            c.view.location_epoch,
        );
        let mut view = c.view.clone();
        view.show_differences = self.ws.compare_valid();
        ui.push_id(("comparison-controls", scope), |ui| {
            ui.horizontal_wrapped(|ui| {
                for s in 0..2 {
                    if ui
                        .add_enabled(
                            interactive,
                            egui::Button::new(if s == 0 { "A" } else { "B" })
                                .selected(view.side == s),
                        )
                        .clicked()
                    {
                        view.set_side(s);
                    }
                }
                ui.label(l.text("唯讀", "Read-only"));
                egui::ComboBox::from_id_salt("compare-address-unit")
                    .selected_text(format!("{} B", view.unit.bytes()))
                    .show_ui(ui, |ui| {
                        for (unit, label) in unit_options(l) {
                            ui.selectable_value(&mut view.unit, unit, label);
                        }
                    });
                if c.retry_needed()
                    && ui
                        .add_enabled(
                            interactive,
                            egui::Button::new(l.text("重新比較", "Compare again")),
                        )
                        .clicked()
                {
                    action = Some(Command::ComparePick)
                }
                let status = c.status.get(l);
                let collapsed = self.comparison_ui.dock_plan.is_some_and(|p| p.collapsed);
                if collapsed {
                    ui.add(
                        egui::Label::new(l.text(
                            "檢視器或差異暫收，請調整視窗大小",
                            "Panels temporarily collapsed; enlarge the window",
                        ))
                        .truncate(),
                    )
                    .on_hover_text(status);
                } else {
                    ui.add(egui::Label::new(status).truncate())
                        .on_hover_text(status);
                }
            })
        });
        for (s, id) in c.pair.ids.into_iter().enumerate() {
            if let Some(t) = self.ws.tabs.iter().find(|t| t.id == id) {
                view.labels[s] = format!(
                    "{} · {} · {}{}",
                    self.comparison_name(t),
                    if t.format == Format::Binary {
                        "BIN"
                    } else {
                        "Intel HEX"
                    },
                    if t.format == Format::Binary {
                        format!("0x{:X}", c.base(s))
                    } else {
                        l.text("絕對位址", "Absolute").into()
                    },
                    if t.modified() { " ●" } else { "" }
                );
            }
        }
        let mut flip = None;
        let mut locate = None;
        self.comparison_ui.grid.options = self.view.clone();
        let mut ids = c.pair.ids;
        ids.sort_unstable();
        let key = (c.page_id, ids, self.layout.epoch);
        let requests = (self.inspecting, c.list_open);
        if self.comparison_ui.dock_key != Some(key) {
            self.comparison_ui.dock_key = Some(key);
            self.comparison_ui.dock_choice = if self.inspecting && self.option_panel.tab {
                Aux::Inspector
            } else {
                Aux::Differences
            };
        } else {
            let previous = self.comparison_ui.dock_requests;
            if requests.0 && !previous.0 {
                self.comparison_ui.dock_choice = Aux::Inspector;
            }
            if requests.1 && !previous.1 {
                self.comparison_ui.dock_choice = Aux::Differences;
            }
        }
        self.comparison_ui.dock_requests = requests;
        let count = self
            .ws
            .compare_valid()
            .then(|| c.result_total())
            .flatten()
            .map_or_else(String::new, |total| {
                let offset = c.shown_page().map_or(0, |(o, _)| o);
                if total == 0 {
                    l.text("無差異", "No differences").to_owned()
                } else {
                    format!("{} / {} · {total}", offset / 200 + 1, (total - 1) / 200 + 1)
                }
            });
        let aux_names = [l.text("檢視器", "Inspector"), l.text("差異", "Differences")];
        let measure = compare_layout::ListMeasure::new(
            ui,
            l.text("差異區段", "Difference ranges"),
            &count,
            l.text("上一頁", "Previous page"),
            l.text("下一頁", "Next page"),
            aux_names,
        );
        let space = ui.available_rect_before_wrap();
        let place = |width, height| {
            compare_layout::choose(
                ui,
                space,
                &self.comparison_ui.grid,
                &view,
                compare_layout::Requested {
                    inspector: requests.0,
                    list: requests.1,
                    inspector_width: width,
                    list_height: height,
                },
                measure,
            )
        };
        let plan = place(self.layout.state.inspector_width, self.layout.state.list);
        // The actual splitter is the only owner allowed to change remembered
        // dimensions. Candidate normalization, resize, and shared placement
        // never write the dimensions back.
        if let Some(rect) = plan.inspector
            && let Some(width) = compare_layout::resize(
                ui,
                rect,
                true,
                ui.scope_id().with((
                    "comparison-inspector-resize",
                    key,
                    plan.list_beside,
                    space.right().to_bits(),
                    space.bottom().to_bits(),
                )),
                interactive,
            )
        {
            let new_plan = place(width.max(160.), self.layout.state.list);
            if let Some(next) = new_plan.inspector
                && new_plan.list_beside == plan.list_beside
                && (next.width() - rect.width()).abs() > 0.01
                && (next.width() - rect.width()).signum() == (width - rect.width()).signum()
            {
                self.layout.state.inspector_width = next.width();
                ctx.request_repaint();
            }
        }
        if let Some(rect) = plan.list.filter(|_| !plan.list_beside)
            && let Some(height) = compare_layout::resize(
                ui,
                rect,
                false,
                ui.scope_id().with((
                    "comparison-list-resize",
                    key,
                    space.right().to_bits(),
                    space.bottom().to_bits(),
                )),
                interactive,
            )
        {
            let new_plan = place(self.layout.state.inspector_width, Some(height.max(60.)));
            if let Some(next) = new_plan.list.filter(|_| !new_plan.list_beside)
                && (next.height() - rect.height()).abs() > 0.01
                && (next.height() - rect.height()).signum() == (height - rect.height()).signum()
            {
                self.layout.state.list = Some(next.height());
                ctx.request_repaint();
            }
        }
        if self.comparison_ui.dock_plan != Some(plan) {
            self.comparison_ui.grid.reset();
            self.comparison_ui.layout_suppress_pointer =
                ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
            ctx.request_repaint();
        }
        let layout_interactive = interactive && !self.comparison_ui.layout_suppress_pointer;
        if !ui.input(|i| i.pointer.any_down()) {
            self.comparison_ui.layout_suppress_pointer = false;
        }
        self.comparison_ui.dock_plan = Some(plan);
        ui.allocate_space(space.size());
        let mut inspector_ui = plan
            .inspector
            .map(|rect| compare_layout::body(ui, rect, ("comparison-inspector", key)));
        let mut list_ui = plan
            .list
            .map(|rect| compare_layout::body(ui, rect, ("difference-list", key, plan.list_beside)));
        if let Some(rect) = plan.shared {
            let mut dock = compare_layout::body(ui, rect, ("comparison-shared", key));
            dock.horizontal_wrapped(|ui| {
                for (choice, label) in [
                    (Aux::Inspector, aux_names[0]),
                    (Aux::Differences, aux_names[1]),
                ] {
                    if ui
                        .add_enabled(
                            layout_interactive,
                            egui::Button::new(label)
                                .selected(self.comparison_ui.dock_choice == choice),
                        )
                        .clicked()
                    {
                        self.comparison_ui.dock_choice = choice;
                        self.help.claim_surface(
                            match choice {
                                Aux::Inspector => help::Surface::Inspector,
                                Aux::Differences => help::Surface::Differences,
                            },
                            self.ws.active,
                            epoch,
                        );
                    }
                }
            });
            let body = dock.available_rect_before_wrap();
            let choice = self.comparison_ui.dock_choice;
            let mut content = dock.new_child(
                egui::UiBuilder::new()
                    .id_salt(choice)
                    .max_rect(body)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            content.shrink_clip_rect(body);
            match choice {
                Aux::Inspector => inspector_ui = Some(content),
                Aux::Differences => list_ui = Some(content),
            }
        }
        let beside = plan.list_beside || plan.shared.is_some();
        let row_height = measure.row;
        if let Some(mut body) = list_ui {
            let ui = &mut body;
            self.help.see_surface(
                help::Surface::Differences,
                self.ws.active,
                epoch,
                &ctx,
                (ui.max_rect().intersect(ui.clip_rect()), ui.layer_id()),
                layout_interactive,
            );
            let current = self.ws.compare_valid().then(|| c.shown_page()).flatten();
            let total = self.ws.compare_valid().then(|| c.result_total()).flatten();
            let list_title = |ui: &mut egui::Ui| {
                details::field(ui,l.text("差異區段", "Difference ranges"),l.text("差異包含值或資料有無不同。F7 與 Shift+F7 跳至下一段或上一段。","Differences include unequal or missing bytes. F7 and Shift+F7 move between ranges."));
                if let Some(total) = total {
                    let offset = current.map_or(0, |(o, _)| o);
                    ui.label(if total == 0 {
                        l.text("無差異", "No differences").to_owned()
                    } else {
                        format!(
                            "{} / {} · {}",
                            offset / 200 + 1,
                            (total - 1) / 200 + 1,
                            total
                        )
                    });
                }
            };
            let mut page_controls = |ui: &mut egui::Ui| {
                if let Some(total) = total {
                    let offset = current.map_or(0, |(o, _)| o);
                    for (back, enabled, label) in [
                        (true, offset > 0, l.text("上一頁", "Previous page")),
                        (
                            false,
                            offset.saturating_add(200) < total,
                            l.text("下一頁", "Next page"),
                        ),
                    ] {
                        // A label must not wrap inside a tiny nested UI
                        // and consume the list's entire vertical budget.
                        if ui
                            .push_id(
                                (
                                    "difference-page-controls",
                                    scope,
                                    display_scope,
                                    offset,
                                    back,
                                ),
                                |ui| {
                                    ui.add_enabled(
                                        layout_interactive && enabled,
                                        egui::Button::new(label)
                                            .wrap_mode(egui::TextWrapMode::Extend),
                                    )
                                },
                            )
                            .inner
                            .clicked()
                        {
                            flip = Some(back);
                        }
                    }
                }
            };
            if beside {
                ui.horizontal_wrapped(list_title);
                ui.horizontal_wrapped(&mut page_controls);
            } else {
                ui.horizontal_wrapped(|ui| {
                    list_title(ui);
                    page_controls(ui);
                });
            }
            if let Some((offset, ranges)) = current {
                let list_height = ui.available_height().max(0.);
                egui::ScrollArea::vertical()
                    // Use the actual remaining panel height so the
                    // last list row can be completely scrolled in.
                    .min_scrolled_height(0.0)
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .id_salt(("compare-page", revision, offset))
                    .show_rows(ui, row_height, ranges.len(), |ui, rows| {
                        for i in rows {
                            let r = ranges[i];
                            let rank = offset + i as u64;
                            if ui
                                .push_id((scope, row_scope, offset, rank), |ui| {
                                    let label = format!(
                                        "{}   0x{:X} – 0x{:X}   {} B",
                                        rank + 1,
                                        r.start(),
                                        r.end() - 1,
                                        r.len()
                                    );
                                    ui.add_enabled(
                                        layout_interactive,
                                        egui::Button::new(&label)
                                            .wrap_mode(egui::TextWrapMode::Truncate)
                                            .selected(c.last_rank() == Some(rank)),
                                    )
                                    .on_hover_text(label)
                                })
                                .inner
                                .clicked()
                            {
                                locate = Some(rank)
                            }
                        }
                    });
            }
        }
        let mut grid_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("comparison-grid-body")
                .max_rect(plan.grid)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        grid_ui.shrink_clip_rect(plan.grid);
        let ui = &mut grid_ui;
        // Controls above the grid may have selected a different side in
        // this frame. Their transition also retires an older grid press.
        if view.side != side || view.selection_epoch != old.0 || view.manual_epoch != old.1 {
            self.comparison_ui.grid.reset();
        }
        self.option_panel.shown = self.option_panel.tab && inspector_ui.is_some();
        self.comparison_ui.grid.option_highlights = self
            .option_panel
            .shown
            .then(|| (side, self.option_panel.highlighted_bytes(&self.ws)));
        let grid_interactive = layout_interactive && !self.ime && !egui::Popup::is_any_open(&ctx);
        let focus = grid_interactive && std::mem::take(&mut self.focus_grid);
        let output = self.comparison_ui.grid.draw(
            l,
            ui,
            &mut view,
            |side, byte| self.ws.compare_cell(side, byte),
            grid_interactive,
        );
        if focus || (grid_interactive && side != view.side) {
            output.responses[view.side].request_focus()
        }
        self.comparison_ui.hover = output.hover;
        let _ = output.scroll_owned;
        // Commit the actual hit/selection before capturing popup authority.
        // No later render can convert a failed spatial hit into a valid old
        // selection, and commands recheck the same committed view.
        self.ws.comparison.as_mut().unwrap().view = view;
        self.ws.compare_changed_manually(old.0, old.1, old.2);
        self.option_panel
            .observe_cursor(&self.ws, output.clicked.map(|(_, byte)| byte));
        // Only the grid's own committed movement updates its retained owner.
        // Navigation/search/worker results after this point are external.
        self.comparison_ui.grid_authority = self.grid_authority();
        self.prune_comparison_context(&ctx);
        let current_scope = self.compare_gesture().unwrap();
        let keyboard = self.comparison_ui.context_request.take() == Some(current_scope);
        let mut opened = false;
        if interactive {
            let target = if keyboard {
                let response = &output.responses[current_scope.side];
                let visible = response.rect.intersect(ui.clip_rect());
                visible.is_positive().then_some((None, visible.center()))
            } else {
                output
                    .context
                    .filter(|hit| hit.side == current_scope.side)
                    .map(|hit| (Some(hit.hit), hit.anchor))
            };
            if let Some((hit, anchor)) = target {
                let byte = match hit {
                    Some(ContextHit::InUnion(byte)) => Some(byte),
                    Some(ContextHit::Outside(_)) => None,
                    None => self.ws.comparison().and_then(|c| c.view.cursor),
                };
                self.option_panel.capture_comparison_context(&self.ws, byte);
                self.close_comparison_context(&ctx, false);
                self.comparison_ui.context_serial =
                    self.comparison_ui.context_serial.wrapping_add(1);
                self.comparison_ui.context = Some(CompareContext {
                    scope: current_scope,
                    navigation: self.ws.comparison().unwrap().gesture_navigation(),
                    hit,
                    anchor,
                    id: egui::Id::unique(("comparison-context", self.comparison_ui.context_serial)),
                    focus_pending: keyboard,
                });
                opened = true;
            }
        }
        let mut context = None;
        if let Some(menu) = self.comparison_ui.context {
            let view = &self.ws.comparison().unwrap().view;
            let context_side = menu.scope.side;
            let response = &output.responses[context_side];
            let export_hit = match menu.hit {
                Some(ContextHit::InUnion(byte)) => Some(byte),
                Some(ContextHit::Outside(_)) => None,
                None => view.cursor,
            };
            let spatial_copy = !matches!(menu.hit, Some(ContextHit::Outside(_)));
            let popup = egui::Popup::menu(response)
                .id(menu.id)
                .anchor(menu.anchor)
                .open_memory(opened.then_some(egui::SetOpenCommand::Bool(true)));
            let mut focus_pending = menu.focus_pending;
            let shown = popup
                .show(scroll_menu(|ui| {
                    ui.label(format!(
                        "{} · {}",
                        if context_side == 0 { "A" } else { "B" },
                        view.labels[context_side]
                    ));
                    if let Some(hit) = menu.hit {
                        let (byte, cell) = match hit {
                            ContextHit::InUnion(byte) => {
                                (Some(byte), self.ws.compare_cell(context_side, byte))
                            }
                            ContextHit::Outside(byte) => (byte, Cell::Outside),
                        };
                        let state = cell.label(l);
                        ui.label(match byte {
                            Some(byte) => format!("0x{byte:X} · {state}"),
                            None => state,
                        });
                    } else if let Some(byte) = view.cursor {
                        ui.label(format!(
                            "0x{byte:X} · {}",
                            self.ws.compare_cell(context_side, byte).label(l)
                        ));
                    }
                    ui.separator();
                    for (label, cmd, allowed) in [
                        (
                            l.text("搜尋 HEX (Ctrl+F)", "Find HEX (Ctrl+F)"),
                            Command::Find,
                            true,
                        ),
                        (
                            l.text("跳至 (Ctrl+G)", "Go to (Ctrl+G)"),
                            Command::Jump,
                            !view.bounds[context_side].is_empty(),
                        ),
                        (
                            l.text("選取範圍 (Ctrl+Shift+G)", "Select range (Ctrl+Shift+G)"),
                            Command::Range,
                            !view.bounds[context_side].is_empty(),
                        ),
                        (
                            l.text("全選 (Ctrl+A)", "Select all (Ctrl+A)"),
                            Command::All,
                            !view.bounds[context_side].is_empty(),
                        ),
                        (
                            l.text("複製 HEX (Ctrl+C)", "Copy HEX (Ctrl+C)"),
                            Command::Copy,
                            spatial_copy && self.ws.compare_copy_available(view),
                        ),
                        (
                            export::label(l),
                            Command::Export,
                            export_hit.is_some_and(|b| {
                                matches!(self.ws.compare_cell(context_side, b), Cell::Data(_))
                            }) && self.ws.export_key().is_some(),
                        ),
                        (
                            array_label(l),
                            Command::Array,
                            export_hit.is_some_and(|b| {
                                matches!(self.ws.compare_cell(context_side, b), Cell::Data(_))
                            }) && self.ws.array_permission().is_ok(),
                        ),
                        (
                            l.text("上一段差異 (Shift+F7)", "Previous difference (Shift+F7)"),
                            Command::CompareDifference(true),
                            self.ws.compare_valid(),
                        ),
                        (
                            l.text("下一段差異 (F7)", "Next difference (F7)"),
                            Command::CompareDifference(false),
                            self.ws.compare_valid(),
                        ),
                        (
                            l.text("返回編輯", "Return to editing"),
                            Command::CompareReturn,
                            true,
                        ),
                    ] {
                        if matches!(
                            cmd,
                            Command::Range
                                | Command::Copy
                                | Command::CompareDifference(true)
                                | Command::CompareReturn
                        ) {
                            ui.separator();
                        }
                        let response = ui
                            .push_id(
                                (menu.scope, self.compare_command_semantic(cmd), label),
                                |ui| ui.add_enabled(interactive && allowed, menu_button(label)),
                            )
                            .inner;
                        if cmd == Command::Array
                            && let Err(e) = self.ws.array_permission()
                        {
                            response.clone().on_disabled_hover_text(e.get(l));
                        }
                        if focus_pending && response.enabled() && !ui.is_sizing_pass() {
                            // Give keyboard focus to the first enabled entry;
                            // the grid locks arrows and cannot own menu navigation.
                            response.request_focus();
                            focus_pending = false;
                        }
                        if response.clicked() {
                            context = Some(cmd);
                            ui.close();
                        }
                    }
                    if let Some(intent) = self.option_panel.context(&self.ws) {
                        let response = ui
                            .push_id(intent, |ui| {
                                ui.add_enabled(
                                    interactive && !self.ime,
                                    menu_button(
                                        l.text("查看此 Byte 的 Option", "View this Byte’s Option"),
                                    ),
                                )
                            })
                            .inner;
                        if response.clicked() {
                            context = Some(Command::OptionByte(intent));
                            ui.close();
                        }
                    }
                }))
                .is_some();
            if !shown || !egui::Popup::is_id_open(&ctx, menu.id) {
                let restore = context.is_some()
                    || ctx
                        .memory(|m| m.focused().is_none() || m.has_focus(grid_id(menu.scope.side)));
                self.close_comparison_context(&ctx, restore);
            } else if let Some(menu) = self.comparison_ui.context.as_mut() {
                menu.focus_pending = focus_pending;
            }
        }
        let changed = side != self.ws.comparison().unwrap().view.side
            || old.0 != self.ws.comparison().unwrap().view.selection_epoch;
        if interactive && !changed && self.compare_pointer_allowed() {
            if let Some(back) = flip {
                self.ws.compare_flip(back, &ctx)
            }
            if let Some(rank) = locate {
                self.ws.compare_locate(rank)
            }
            if let Some(c) = context {
                self.execute(c, &ctx)
            }
        }
        if interactive && !changed && self.compare_pointer_allowed() && action.is_some() {
            self.ws.compare_retry(&ctx)
        }
        if let Some(mut panel) = inspector_ui {
            panel.add_enabled_ui(layout_interactive && !self.modal(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut self.option_panel.tab, false, inspection::title(l));
                    ui.selectable_value(
                        &mut self.option_panel.tab,
                        true,
                        l.text("Option", "Option"),
                    );
                });
                self.option_panel.shown = self.option_panel.tab;
                if self.option_panel.tab {
                    self.draw_option_panel(ui);
                } else {
                    egui::ScrollArea::vertical()
                        .min_scrolled_height(0.)
                        .max_height(ui.available_height())
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.inspector(ui));
                }
            });
        }
        self.observe_comparison_targets();
    }
    pub(super) fn compare_search_window(&mut self, ctx: &egui::Context) {
        // Preferences only suspend input; they do not cancel an accepted search or retire its results.
        if self.preferences.draft.is_some() {
            return;
        }
        if !self.comparison_ui.search_open {
            return;
        }
        let l = self.ws.lang;
        let mut open = true;
        let mut query = None;
        let mut page = None;
        let mut locate = None;
        let can_query = !self.modal() && !self.ime && self.compare_pointer_allowed();
        let verified = self.ws.compare_valid();
        let scope = self.compare_gesture();
        let epochs = self.comparison_ui.target_epochs;
        let observed = self.comparison_ui.observed_targets;
        let Some(c) = self.ws.comparison.as_mut() else {
            return;
        };
        let (round, _, location) = c.gesture_navigation();
        let cursor = c.view.cursor;
        let side = c.view.side;
        let origin = (c.page_id, c.revision(), side);
        let id = Id::unique(("compare-pattern", c.page_id, side, c.revision()));
        let has_result = c.result_total().is_some();
        let s = &mut c.searches[side];
        let mut focus = self.comparison_ui.search_focus;
        let target = c.view.effective_selection().map(|s| s.range());
        let lang = l;
        egui::Window::new(l.text("比較搜尋", "Comparison search"))
            .id(Id::unique("comparison-search"))
            .open(&mut open)
            .default_width(330.)
            .show(ctx, |ui| {
                ui.label(format!(
                    "{} · {}",
                    if side == 0 { "A" } else { "B" },
                    c.view.labels[side]
                ));
                let field = transfer_dialog::show_field(
                    ui,
                    egui::TextEdit::singleline(&mut s.text)
                        .id(id)
                        .hint_text("AA 55"),
                );
                if focus {
                    field.response.request_focus();
                    focus = false;
                }
                if field.response.changed() {
                    s.changed();
                    c.view.hits[side] = None;
                }
                // A new comparison drops the old range but still requires an explicit scope choice.
                let fixed_mode = s.fixed.is_some() || s.stale_scope;
                let valid = !s.stale_scope && hex_pattern_length(&s.text).is_ok();
                let selector_scope = (scope, s.gesture_revision());
                ui.push_id(("search-scope", selector_scope), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        details::hint(ui, l.text(
                            "在作用側搜尋。BIN 比較位址為來源位址加基址，再按固定選區可更新範圍。",
                            "Search the active side. BIN comparison addresses include the base. Choose Fixed selection again to refresh it.",
                        ));
                        if ui
                            .add_enabled(
                                can_query,
                                segment(!fixed_mode, l.text("全檔", "All bytes")),
                            )
                            .clicked()
                        {
                            s.fixed = None;
                            s.stale_scope = false;
                            s.changed();
                            c.view.hits[side] = None;
                        }
                        if ui
                            .add_enabled(
                                can_query && target.is_some(),
                                segment(fixed_mode, l.text("固定選區", "Fixed selection")),
                            )
                            .clicked()
                        {
                            s.fixed = target;
                            s.stale_scope = false;
                            s.changed();
                            c.view.hits[side] = None;
                        }
                    })
                });
                if let Some(r) = s.fixed {
                    ui.label(format!("0x{:X} – 0x{:X}", r.start(), r.end() - 1));
                }
                // Re-read query identity after editing the field/scope.
                let (generation, list_revision) = s.gesture_revision();
                let from = SearchOrigin {
                    round,
                    generation,
                    list_revision,
                    hit: s.hit.map(|r| (r.start(), r.end())),
                    list: s.list.as_ref().map(|l| (l.id, l.offset)),
                    cursor,
                    location,
                };
                let scoped = |purpose: Purpose, target| {
                    let i = purpose as usize;
                    (scope, prospective_scope(target, observed[i], epochs[i]))
                };
                let step_scope = scoped(Purpose::SearchStep, from.step());
                let list_scope = scoped(Purpose::SearchList, from.list());
                let row_scope = scoped(Purpose::SearchRow, from.row());
                ui.horizontal_wrapped(|ui| {
                    for (text, command) in [
                        (l.text("上一筆", "Previous"), Command::Step(true)),
                        (l.text("下一筆", "Next"), Command::Step(false)),
                    ] {
                        if ui
                            .push_id((step_scope, text), |ui| {
                                ui.add_enabled(
                                    can_query && verified && valid,
                                    egui::Button::new(text),
                                )
                            })
                            .inner
                            .clicked()
                        {
                            query = Some(command)
                        }
                    }
                    if ui
                        .push_id(("search-all", list_scope), |ui| {
                            ui.add_enabled(
                                can_query && verified && valid,
                                egui::Button::new(l.text("列出全部", "List all")),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        query = Some(Command::Find)
                    }
                });
                if verified || !has_result {
                    let status = s.status.get(lang);
                    if s.stale_scope && status.is_empty() {
                        ui.label(l.text("請重新選擇搜尋範圍", "Select the search scope again."));
                    } else {
                        ui.label(status);
                    }
                } else {
                    ui.label(c.status.get(lang));
                }
                if let Some(list) = s.list.as_ref().filter(|_| verified) {
                    ui.push_id(
                        ("search-page-controls", list_scope, list.id, list.offset),
                        |ui| {
                            ui.horizontal(|ui| {
                                for (label, a) in [
                                    (l.text("首頁", "First"), crate::workspace::PageAction::First),
                                    (
                                        l.text("上一頁", "Previous page"),
                                        crate::workspace::PageAction::Back,
                                    ),
                                    (
                                        l.text("下一頁", "Next page"),
                                        crate::workspace::PageAction::More,
                                    ),
                                    (l.text("末頁", "Last"), crate::workspace::PageAction::Last),
                                ] {
                                    if ui
                                        .add_enabled(can_query, egui::Button::new(label))
                                        .clicked()
                                    {
                                        page = Some(a)
                                    }
                                }
                                ui.label(format!(
                                    "{}/{} · {}",
                                    list.offset / 128 + 1,
                                    if list.total == 0 {
                                        1
                                    } else {
                                        (list.total - 1) / 128 + 1
                                    },
                                    list.total
                                ));
                            })
                        },
                    );
                    egui::ScrollArea::vertical()
                        .id_salt((origin, list.id))
                        .max_height(180.)
                        .show_rows(ui, 18., list.starts.len(), |ui, rows| {
                            for i in rows {
                                if let Some(at) = list.starts[i].checked_add(c.pair.bases[side])
                                    && ui
                                        .push_id((row_scope, list.id, i), |ui| {
                                            ui.add_enabled(
                                                can_query,
                                                egui::Button::new(format!(
                                                    "{} · 0x{at:X}",
                                                    list.offset + i as u64 + 1
                                                )),
                                            )
                                        })
                                        .inner
                                        .clicked()
                                {
                                    locate = Some((list.id, i))
                                }
                            }
                        });
                }
            });
        self.comparison_ui.search_open = open;
        self.comparison_ui.search_focus = focus;
        if self
            .ws
            .comparison()
            .is_some_and(|c| (c.page_id, c.revision(), c.view.side) == origin)
            && self.compare_pointer_allowed()
            && self.compare_gesture() == scope
            && open
        {
            if let Some(command) = query {
                match command {
                    Command::Find => self.ws.compare_search_submit(SearchRequest::All, 0, ctx),
                    Command::Step(back) => self.ws.compare_search_step(back, ctx),
                    _ => {}
                }
            }
            if let Some(page) = page {
                self.ws.compare_search_page(page, ctx)
            }
            if let Some((id, i)) = locate {
                self.ws.compare_search_locate(side, id, i)
            }
        }
        if !open {
            self.focus_grid = true
        }
        self.observe_comparison_targets();
    }
    pub(super) fn compare_status(&self, ui: &mut egui::Ui) {
        let l = self.ws.lang;
        let Some(c) = self.ws.comparison() else {
            return;
        };
        let side = c.view.side;
        let prefix = if side == 0 { "A" } else { "B" };
        if let Some(s) = c.view.effective_selection() {
            let r = s.range();
            let unit = c.view.unit;
            let a = unit.display_address(r.start()).address;
            let z = unit.display_address(r.end() - 1).address;
            let defined = self
                .ws
                .compare_selection_defined()
                .map_or_else(|| "—".to_owned(), |n| format!("{n}"));
            let detail = format!(
                "{prefix} · {} 0x{:X}–0x{:X} ({}–{}) · {} B (0x{:X}) · {} 0x{a:X}–0x{z:X} ({}) · {} {defined} B",
                l.text("選區", "Selection"),
                r.start(),
                r.end() - 1,
                r.start(),
                r.end() - 1,
                r.len(),
                r.len(),
                l.text("位址", "Addresses"),
                z - a + 1,
                l.text("有效資料", "Defined")
            );
            let compact = format!(
                "{prefix} · 0x{:X}–0x{:X} · {} B · {} {} · {} {defined}",
                r.start(),
                r.end() - 1,
                r.len(),
                l.text("位址", "Addresses"),
                z - a + 1,
                l.text("有效資料", "Defined")
            );
            if ui.available_width() < 870. {
                let decimal = format!(
                    "DEC {}–{} · 0x{:X} B · {} 0x{a:X}–0x{z:X} ({a}–{z})",
                    r.start(),
                    r.end() - 1,
                    r.len(),
                    l.text("位址", "Addresses"),
                );
                // Keep the primary summary first. The remaining DEC/HEX
                // detail is on the same row and reachable by scrolling.
                egui::ScrollArea::horizontal()
                    .id_salt("compare-selection-summary")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(compact).wrap_mode(egui::TextWrapMode::Extend))
                                .on_hover_text(&detail);
                            ui.add(egui::Label::new(decimal).wrap_mode(egui::TextWrapMode::Extend))
                                .on_hover_text(&detail);
                        });
                    });
            } else {
                ui.add(egui::Label::new(&detail).truncate())
                    .on_hover_text(&detail);
            }
        } else {
            ui.label(format!(
                "{prefix} · {}",
                l.text("無有效選區", "No valid selection")
            ));
        }
        let cursor = self
            .comparison_ui
            .hover
            .map(|(_, byte)| byte)
            .or(c.view.cursor);
        if let Some(byte) = cursor {
            let d = c.view.unit.display_address(byte);
            let a = self.ws.compare_cell(0, byte).label(l);
            let b = self.ws.compare_cell(1, byte).label(l);
            let current_rank = self.ws.compare_valid().then(|| c.last_rank()).flatten();
            let rank = current_rank.map_or_else(
                || l.text("未定位差異", "No difference located").to_owned(),
                |n| format!("{} {}", l.text("差異", "Difference"), n + 1),
            );
            let detail = format!(
                "{prefix} · {} · 0x{:X}+{} · {} 0x{byte:X} ({byte}) · A: {a} · B: {b} · {rank}",
                l.text("唯讀", "Read-only"),
                d.address,
                d.offset,
                l.text("位元組", "Byte"),
            );
            let short_rank = current_rank.map_or_else(
                || l.text("差異 —", "Diff —").to_owned(),
                |n| format!("{} {}", l.text("差異", "Diff"), n + 1),
            );
            let compact = format!(
                "{prefix} · {} · 0x{:X}+{} · 0x{byte:X} ({byte}) · A:{a} B:{b} · {short_rank}",
                l.text("唯讀", "Read-only"),
                d.address,
                d.offset,
            );
            // Measure actual text layout. High addresses must not wrap into
            // the message viewport; the full values remain scrollable.
            let measured_width = |text: &str| {
                egui::WidgetText::from(text)
                    .into_galley(
                        ui,
                        Some(egui::TextWrapMode::Extend),
                        ui.available_width(),
                        egui::FontSelection::Default,
                    )
                    .size()
                    .x
            };
            let shown = if measured_width(&detail) <= ui.available_width() {
                detail.clone()
            } else {
                compact
            };
            let needs_scroll = measured_width(&shown) > ui.available_width();
            let original = format!(
                "A: {} · B: {}",
                if c.source_ready(0) {
                    c.original_address(0, byte)
                        .map_or("—".into(), |b| format!("0x{b:X} ({b})"))
                } else {
                    l.text("讀取中", "Pending").into()
                },
                if c.source_ready(1) {
                    c.original_address(1, byte)
                        .map_or("—".into(), |b| format!("0x{b:X} ({b})"))
                } else {
                    l.text("讀取中", "Pending").into()
                }
            );
            let tooltip = format!("{detail}\n{original}");
            if needs_scroll {
                egui::ScrollArea::horizontal()
                    .id_salt("compare-position-summary")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(shown).wrap_mode(egui::TextWrapMode::Extend))
                            .on_hover_text(tooltip);
                    });
            } else {
                ui.label(shown).on_hover_text(tooltip);
            }
        } else {
            ui.label(format!("{prefix} · {}", l.text("唯讀", "Read-only")));
        }
    }
}
#[cfg(test)]
impl Panel {
    pub(super) fn chosen(&self) -> [Option<DocumentId>; 2] {
        self.pair.as_ref().unwrap().ids
    }
}
