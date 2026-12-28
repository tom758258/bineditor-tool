use super::*;
use crate::workspace::Query;
use bineditor_tool_core::{SEARCH_PAGE, SearchRequest};

#[derive(Default)]
pub(super) struct Panel {
    pub open: bool,
    focus: bool,
    expanded: bool,
    instance: u64,
    pub pending: Option<Query>,
    pub menu_owner: Option<Id>,
    step: Option<bool>,
}

pub(super) fn commands(l: Lang) -> [(&'static str, Command); 3] {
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
    ]
}
impl App {
    pub(super) fn search_id(&self) -> Id {
        Id::unique(("hex-pattern", self.ws.active, self.search.instance))
    }
    pub(super) fn owns_search(&self, ctx: &egui::Context) -> bool {
        self.search.open && ctx.memory(|m| m.has_focus(self.search_id()))
    }
    pub(super) fn open_search(&mut self) {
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
        self.search.open = false;
        self.search.focus = false;
        self.search.step = None;
        self.focus_grid = true;
    }
    pub(super) fn search_keys(&mut self, ctx: &egui::Context, events: &[egui::Event]) -> bool {
        if self.search.open && self.fresh_escape(ctx) {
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
                self.search.pending = Some(q);
            } else {
                self.ws.submit_search(q, None, ctx)
            }
        }
    }
    pub(super) fn busy_search(&mut self, ctx: &egui::Context, q: Query, escape: bool) {
        let l = self.ws.lang;
        let current = self.ws.incumbent();
        let mut choice = None;
        egui::Modal::new(Id::unique(("wait-search", self.gesture_epoch, current))).show(
            ctx,
            |ui| {
                ui.set_max_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                ui.heading(l.text("搜尋 HEX", "Find HEX"));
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
                        self.ws.can_replace(),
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
        if let Some(replace) = choice {
            self.search.pending = None;
            self.ws.submit_search(q, replace, ctx)
        }
    }
    pub(super) fn search_window(&mut self, ctx: &egui::Context) {
        let l = self.ws.lang;
        if self.ws.active.is_none() {
            self.search.open = false
        }
        if self.modal() {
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
            let t = self.ws.active_tab_mut().unwrap();
            let mut locate = None;
            let mut editing = focus;
            let window = egui::Window::new(l.text("搜尋 HEX", "Find HEX"))
                .id(Id::unique("search-window"))
                .open(&mut open)
                .collapsible(false)
                .default_width(352.)
                .default_pos(egui::pos2((screen.right() - 395.).max(8.), 76.))
                .max_width((screen.width() - 40.).max(200.))
                .max_height((screen.height() - 105.).max(100.))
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
                if field.response.changed() {
                    s.changed()
                }
                let controls = (
                    self.gesture_epoch,
                    id,
                    s.control_key(),
                    t.position.selection.map(|v| (v.anchor, v.cursor)),
                );
                ui.push_id(controls, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_label(s.fixed.is_none(), l.text("全檔", "Whole file"))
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
                                egui::Button::new(l.text("固定目前選區", "Use current selection"))
                                    .selected(s.fixed.is_some() && !s.stale),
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
                        ui.label(
                            l.text("來源失效，請關閉再開", "Source invalid. Close and reopen."),
                        );
                    } else if s.stale {
                        ui.label(l.text("請重新指定選區", "Select the range again"));
                    } else if r.is_empty() {
                        ui.label("0 Bytes");
                    } else {
                        ui.monospace(format!(
                            "0x{:X} - 0x{:X} · {} Bytes",
                            r.start(),
                            r.end() - 1,
                            r.len()
                        ));
                    }
                    ui.add_enabled_ui(can_submit && !s.stale && !t.invalid, |ui| {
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
                    ui.label(s.status.get(l));
                    if let Some(list) = &s.list
                        && list.total > 0
                        && let (Some(&first), Some(&last)) =
                            (list.starts.first(), list.starts.last())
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
                            let k = SEARCH_PAGE as u64;
                            ui.horizontal_wrapped(|ui| {
                                for (label, offset, reverse, start) in [
                                    (l.text("首頁", "First"), 0, false, r.start()),
                                    (
                                        l.text("上一頁", "Back"),
                                        list.offset.saturating_sub(k),
                                        true,
                                        first.saturating_sub(1),
                                    ),
                                    (l.text("下一頁", "More"), end, false, last + 1),
                                    (
                                        l.text("末頁", "Last"),
                                        (list.total - 1) / k * k,
                                        true,
                                        r.end() - 1,
                                    ),
                                ] {
                                    if ui
                                        .add_enabled(
                                            can_submit
                                                && offset != list.offset
                                                && offset < list.total,
                                            egui::Button::new(label),
                                        )
                                        .clicked()
                                    {
                                        submit = Some((
                                            SearchRequest::Page {
                                                start,
                                                reverse,
                                                limit: (list.total - offset).min(k) as usize,
                                            },
                                            offset,
                                        ))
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
        }
        if let Some(back) = self.search.step.take()
            && let Some(t) = self.ws.active_tab_mut()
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
