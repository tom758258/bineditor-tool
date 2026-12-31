// A foreground decision for an observed disk revision; never reload a
// different document or revision if a later source check changes the target.
use super::*;

type NoticeKey = (DocumentId, u64, u64, u64);

pub(super) struct Prompt {
    page: Option<DocumentId>,
    keys: Vec<NoticeKey>,
    focus: Option<Id>,
    initial: bool,
}

#[derive(Clone, Copy)]
enum Answer {
    Keep,
    Reload(NoticeKey),
    Show(DocumentId),
}

impl App {
    fn external_keys(&self) -> Vec<NoticeKey> {
        self.ws
            .visible_sources()
            .into_iter()
            .filter_map(|id| {
                self.ws
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .filter(|t| t.has_external_notice())
                    .map(|t| t.external_notice_key())
            })
            .collect()
    }

    pub(super) fn consider_external_notice(&mut self, ctx: &egui::Context) {
        if self.modal()
            || self.ws.busy()
            || self.ws.queued.is_some()
            || self.pending_dialog.is_some()
            || self.grid.draft.is_some()
            || self.search.open
            || self.comparison_ui.search_open
            || self.show_checksum
            || self.help.active
            || self.ime
            || egui::Popup::is_any_open(ctx)
            || !ctx.input(|i| i.focused)
        {
            return;
        }
        let visible = self.ws.visible_sources();
        if self
            .ws
            .tabs
            .iter()
            .any(|t| visible.contains(&t.id) && t.external_notice_checking())
            || !self
                .ws
                .tabs
                .iter()
                .any(|t| visible.contains(&t.id) && t.external_notice_unseen())
        {
            return;
        }
        // Give an in-flight gesture, text entry or drop its original owner.
        // The next idle frame can safely present the notification.
        if ctx.input(|i| {
            i.pointer.any_down()
                || i.pointer.any_released()
                || !i.raw.dropped_files.is_empty()
                || i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key { pressed: true, .. }
                            | egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Ime(_)
                            | egui::Event::PointerButton { .. }
                    )
                })
        }) {
            ctx.request_repaint();
            return;
        }
        self.external_prompt = Some(Prompt {
            page: self.ws.active,
            keys: self.external_keys(),
            focus: ctx.memory(|m| m.focused()),
            initial: true,
        });
    }

    // Called before the normal worker collection. Every choice is tied to
    // the observed revision, and the workspace rechecks it again on accept.
    pub(super) fn external_notice_dialog(&mut self, ctx: &egui::Context, escape: bool) {
        // Keep the previous modal owner through input routing even if it
        // has become stale. Retire it here, never replay its input below.
        if self
            .external_prompt
            .as_ref()
            .is_some_and(|p| p.page != self.ws.active || p.keys != self.external_keys())
        {
            self.finish_external_notice(None, ctx);
            return;
        }
        let Some(prompt) = &mut self.external_prompt else {
            return;
        };
        let lang = self.ws.lang;
        let compare = self.ws.comparison_active();
        let visible = self.ws.visible_sources();
        let current = visible
            .iter()
            .filter_map(|id| self.ws.tabs.iter().find(|t| t.id == *id))
            .filter(|t| prompt.keys.contains(&t.external_notice_key()))
            .collect::<Vec<_>>();
        // Enter is always the safe default, never implicit consent to
        // discard unsaved work (even if a different button acquired focus).
        let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let mut answer = (escape || enter).then_some(Answer::Keep);
        egui::Modal::new(Id::unique("external-source-notice"))
            .backdrop_color(egui::Color32::from_black_alpha(55))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 40.).clamp(1., 510.));
                if dialog_heading(ui, lang.text("磁碟上的檔案已變更", "File on disk changed")) {
                    answer = Some(Answer::Keep);
                }
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() * 0.50).max(50.))
                    .show(ui, |ui| {
                        for t in &current {
                            ui.push_id(t.id, |ui| {
                                if compare {
                                    ui.strong(if visible.first() == Some(&t.id) { "A" } else { "B" });
                                }
                                ui.strong(t.name().get(lang));
                                ui.add(egui::Label::new(t.source_label().get(lang)).wrap());
                                if let Some(reason) = t.external_notice(lang) {
                                    ui.label(reason);
                                }
                                if let Some(hint) = t.external_notice_hint(lang) {
                                    ui.label(hint);
                                }
                                if t.can_reload() {
                                    ui.label(if t.modified() {
                                        lang.text("重新載入會捨棄此頁未儲存的修改與復原、重做歷史。", "Reloading discards this tab’s unsaved edits and Undo/Redo history.")
                                    } else {
                                        lang.text("重新載入成功後會清除此頁的復原與重做紀錄。", "Successful reload clears this tab’s Undo/Redo history.")
                                    });
                                }
                                if compare && ui.button(lang.text("回到文件", "Show document")).clicked() && answer.is_none() {
                                    answer = Some(Answer::Show(t.id));
                                }
                                ui.separator();
                            });
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    let keep = ui.button(lang.text("保留目前內容", "Keep current content"));
                    if prompt.initial {
                        keep.request_focus();
                    }
                    if keep.clicked() {
                        answer = Some(Answer::Keep);
                    }
                    if !compare
                        && let Some(t) = current.first().filter(|t| t.can_reload())
                        && ui.button(if t.modified() {
                            lang.text("捨棄修改並重載", "Discard and reload")
                        } else {
                            lang.text("重新載入", "Reload")
                        }).clicked() && answer.is_none()
                    {
                        answer = Some(Answer::Reload(t.external_notice_key()));
                    }
                });
            });
        prompt.initial = false;
        if let Some(answer) = answer {
            self.finish_external_notice(Some(answer), ctx);
        }
    }

    fn finish_external_notice(&mut self, answer: Option<Answer>, ctx: &egui::Context) {
        let Some(prompt) = self.external_prompt.take() else {
            return;
        };
        let valid = prompt.page == self.ws.active && prompt.keys == self.external_keys();
        if valid && let Some(answer) = answer {
            for tab in &mut self.ws.tabs {
                if prompt.keys.contains(&tab.external_notice_key()) {
                    tab.acknowledge_external_notice();
                }
            }
            match answer {
                Answer::Keep => {}
                Answer::Reload(key) => self.ws.request_noticed_reload(key, ctx),
                Answer::Show(id) => self.select_help_page(id),
            }
        }
        if self.ws.active == prompt.page
            && let Some(id) = prompt.focus
        {
            ctx.memory_mut(|m| m.request_focus(id));
            self.focus_grid |= id == grid::grid_id();
        }
        ctx.request_repaint();
    }
}
