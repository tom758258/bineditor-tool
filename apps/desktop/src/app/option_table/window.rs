use super::*;
use egui::{Context, Ui};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Edit,
    Filter,
    Locked,
}

// A covered TextEdit is not registered in the previous Help frame. Its
// saved owner must nevertheless receive the first new Escape, exactly once.
// Deliberate focus changes supersede restoration; ordinary input resumes it.
fn return_text_focus(ctx: &Context, id: Id, escaped: &mut bool) -> bool {
    if edit_dialog::fresh_key(ctx, Key::Escape) {
        ctx.memory_mut(|m| m.surrender_focus(id));
        ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Escape);
        });
        *escaped = true;
        return false;
    }
    let redirect = ctx.input(|i| i.pointer.any_pressed() || i.key_pressed(Key::Tab));
    if redirect {
        ctx.memory_mut(|m| m.surrender_focus(id));
    } else {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    !redirect
}

impl App {
    pub(in crate::app) fn start_table(&mut self, ctx: &Context) {
        if self.table.is_some() {
            return;
        }
        let owner = self
            .search
            .menu_owner
            .or_else(|| self.menu_grid_owner.map(|_| grid::grid_id()))
            .or_else(|| ctx.memory(|m| m.focused()));
        self.settings_focus = owner.map(|id| (self.ws.active, id));
        self.help.clear_surface();
        self.ws.supersede_copy();
        self.ws.cancel_field_paste();
        self.paste_after_write = None;
        self.paste_selection = None;
        self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
        self.keyboard_menu = false;
        self.keyboard_anchor = None;
        self.table = Some(self.parked_table.take().unwrap_or_default());
        ctx.request_repaint();
    }

    pub(in crate::app) fn inspect_table(&mut self, ctx: &Context, path: PathBuf) {
        self.start_table(ctx);
        let editor = self.table.as_mut().unwrap();
        editor.inspection = None;
        editor.start(&mut self.ws, ctx, Work::File(Request::Inspect(path)));
    }

    pub(in crate::app) fn table_frame(&mut self, ui: &Ui, ctx: &Context) {
        let exit = std::mem::take(&mut self.table_exit_requested)
            || ctx.input(|i| i.viewport().close_requested());
        if self.option_panel.modal() && !exit {
            self.ws.poll(ctx);
            if !self.option_panel.native_picker_active() {
                self.help_f1(ctx);
            }
            if self.help.front_open() {
                self.draw_help_front(ctx);
                return;
            }
            self.option_panel_frame(ctx);
            return;
        } else if exit {
            self.option_panel.cancel();
        }
        if exit {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        self.option_panel.poll_hidden(&mut self.ws, ctx);
        self.help.paint_backdrop(ui);
        ui.painter()
            .rect_filled(ctx.content_rect(), 0., egui::Color32::from_black_alpha(74));
        self.dropped_files(ctx, true);
        let active = self.ws.active;
        let version = self
            .ws
            .active_tab()
            .map(|t| (t.identity(), t.content_version()));
        self.ws.poll(ctx);
        self.collect_recent(ctx);
        self.sync_replace_tab();
        self.reconcile_polled_page(active, version, ctx);
        let ime_frame = ctx.input(|i| {
            let mut suppress = self.ime;
            for e in &i.events {
                if let egui::Event::Ime(e) = e {
                    suppress = true;
                    match e {
                        egui::ImeEvent::Preedit { text, .. } => self.ime = !text.is_empty(),
                        egui::ImeEvent::Commit(_) => self.ime = false,
                        _ => {}
                    }
                }
            }
            if !i.focused {
                self.ime = false;
            }
            suppress || !i.focused
        });
        if ime_frame {
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Key {
                            key: Key::Enter | Key::Escape | Key::Tab,
                            ..
                        }
                    )
                })
            });
        }
        self.poll_folder(ctx);
        let destination = self.table_destination_open();
        let editor = self.table.as_ref().unwrap();
        let mut help_tail = None;
        if exit {
            self.help.dismiss_for_exit(ctx);
        } else if editor.picker.is_none() && !destination && (!ime_frame || self.help.front_open())
        {
            self.restore_help_focus(ctx);
            // Let the current field finish events which precede F1. The
            // existing Help layer still consumes F1 and later events.
            if !self.help.front_open() && !egui::Popup::is_any_open(ctx) {
                let boundary = ctx.input(|i| {
                    i.events.iter().position(|e| matches!(
                        e, egui::Event::Key { key: Key::F1, pressed: true, repeat: false, modifiers, .. }
                        if !modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd
                    ))
                });
                if let Some(boundary) = boundary.filter(|n| *n > 0) {
                    let tail = ctx.input_mut(|i| i.events.split_off(boundary));
                    if tail.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::PointerButton { .. }
                                | egui::Event::PointerMoved(_)
                                | egui::Event::PointerGone
                                | egui::Event::MouseWheel { .. }
                                | egui::Event::Touch { .. }
                        )
                    }) {
                        // egui resolves the pointer gesture over the whole raw
                        // frame before rendering. A later click must not act
                        // on the covered editor. Disarm that gesture rather
                        // than submitting anything through an obsolete hit.
                        let editor = self.table.as_ref().unwrap();
                        let filter = editor.filter_id();
                        let restore = if let Some(panel) = &editor.spreadsheet {
                            panel.text_focus
                        } else {
                            editor
                                .forms
                                .focused_field()
                                .or_else(|| {
                                    ctx.memory(|m| m.had_focus_last_frame(filter))
                                        .then_some(filter)
                                })
                                .or_else(|| editor.review.previous_text_focus(ctx))
                        };
                        ctx.input_mut(|i| {
                            i.pointer = Default::default();
                            i.smooth_scroll_delta = egui::Vec2::ZERO;
                        });
                        ctx.stop_dragging();
                        if let Some(id) = restore {
                            ctx.memory_mut(|m| m.request_focus(id));
                        }
                    }
                    help_tail = Some(tail);
                    self.table.as_mut().unwrap().preserve = true;
                }
            }
            if help_tail.is_none() {
                let filter = self.table.as_ref().unwrap().filter_id();
                let was_filter = ctx.memory(|m| {
                    m.has_focus(filter) || m.focused().is_none() && m.had_focus_last_frame(filter)
                });
                let was_trial = self
                    .table
                    .as_ref()
                    .unwrap()
                    .review
                    .current_or_previous_text_focus(ctx);
                let was_open = self.help.front_open();
                self.help_f1(ctx);
                if self.help.front_open() {
                    let editor = self.table.as_mut().unwrap();
                    if !was_open && editor.spreadsheet.is_none() {
                        editor.filter_restore |= was_filter;
                        editor.trial_restore = was_trial;
                    }
                    editor.preserve = true;
                    self.draw_help_front(ctx);
                    return;
                }
            }
        }
        if self.table.as_ref().is_some_and(|e| e.spreadsheet.is_some()) {
            self.check_field_focus(ctx);
            self.route_text_clipboard(ctx);
            self.table.as_mut().unwrap().spreadsheet_window(
                &mut self.ws,
                ctx,
                !ime_frame && !egui::Popup::is_any_open(ctx),
                exit,
            );
            if let Some(leave) = self.table.as_ref().and_then(|e| e.closed) {
                self.ws.cancel_field_paste();
                self.table = None;
                self.ime = false;
                self.settings_close_requested = leave == Leave::Exit;
                egui::Popup::close_all(ctx);
                ctx.stop_dragging();
                ctx.request_repaint();
            }
            self.check_paste_selection(ctx);
            if !ctx.output(|o| {
                o.commands
                    .iter()
                    .any(|c| matches!(c, egui::OutputCommand::CopyText(_)))
            }) && let Some((id, count)) = self.paste_after_write.take()
            {
                self.read_field_pastes(id, count, ctx);
            }
            if let Some(tail) = help_tail {
                ctx.input_mut(|i| i.events = tail);
                self.help_f1(ctx);
                if self.help.front_open() {
                    self.draw_help_front(ctx);
                }
            }
            return;
        }
        let mut resume_filter = false;
        let mut resume_trial = None;
        let mut returned_escape = false;
        {
            let editor = self.table.as_mut().unwrap();
            let filter = editor.filter_id();
            if !destination
                && !exit
                && !ime_frame
                && editor.leave.is_none()
                && editor.warning_leave.is_none()
            {
                // The failure has already completed. A new explicit filter
                // choice supersedes the one-shot return to the rejected field.
                // The command that originally caused validation is rendered
                // before the failure is observed and cannot enter this branch.
                if !editor.active_job()
                    && let Some(id) = editor.trial_restore.take()
                {
                    if !editor.review.owns_text(id) {
                        ctx.memory_mut(|m| m.surrender_focus(id));
                    } else if return_text_focus(ctx, id, &mut returned_escape) {
                        resume_trial = Some(id);
                    }
                }
                let filter_rect = ctx.read_response(filter).map(|r| r.rect);
                let filter_focused = ctx.memory(|m| m.has_focus(filter));
                let explicit_filter = !editor.forms.busy()
                    && editor.table.is_some()
                    && !egui::Popup::is_any_open(ctx)
                    && !returned_escape
                    && !edit_dialog::fresh_key(ctx, Key::Escape)
                    && (matches!(editor.command(ctx), Some((_, Key::F, false)))
                        || ctx.input(|i| {
                            let pointer = i.events.iter().any(|event| {
                                matches!(event, egui::Event::PointerButton {
                                    pos, button: egui::PointerButton::Primary, pressed: true, ..
                                } if filter_rect.is_some_and(|r| r.contains(*pos)))
                            });
                            pointer || i.key_pressed(Key::Tab) && filter_focused
                        })
                        || editor.review.explicit_text_choice(ctx));
                if !editor.active_job()
                    && explicit_filter
                    && (editor.filter_failed || editor.forms.recovery_field().is_some())
                {
                    if std::mem::take(&mut editor.filter_failed) {
                        self.ws.cancel_field_paste();
                    }
                    editor.filter_restore = false;
                    editor.forms.cancel_restore();
                } else if !returned_escape
                    && !editor.active_job()
                    && std::mem::take(&mut editor.filter_failed)
                {
                    self.ws.cancel_field_paste();
                    if let Some(id) = editor.forms.recovery_field() {
                        ctx.memory_mut(|m| m.request_focus(id));
                    }
                } else if (!editor.active_job() || editor.filter_job())
                    && std::mem::take(&mut editor.filter_restore)
                    && !returned_escape
                {
                    resume_filter = return_text_focus(ctx, filter, &mut returned_escape);
                }
            }
        }
        self.check_field_focus(ctx);
        if !ime_frame
            && !returned_escape
            && (destination
                || self.table.as_ref().is_some_and(|e| {
                    e.leave.is_none()
                        && e.warning_leave.is_none()
                        && (!e.active_job()
                            || !exit
                                && e.filter_job()
                                && (ctx.memory(|m| m.has_focus(e.filter_id()))
                                    || !egui::Popup::is_any_open(ctx)
                                        && !edit_dialog::fresh_key(ctx, Key::Escape)
                                        && matches!(e.command(ctx), Some((_, Key::F, false)))))
                }))
        {
            let transfer = self.table.as_ref().and_then(|editor| {
                if !destination
                    && !exit
                    && !egui::Popup::is_any_open(ctx)
                    && !editor.forms.busy()
                    && !edit_dialog::fresh_key(ctx, Key::Escape)
                    && editor.table.is_some()
                    && let Some((boundary, Key::F, false)) = editor.command(ctx)
                {
                    Some((boundary, editor.filter_id()))
                } else {
                    None
                }
            });
            if let Some((boundary, to)) = transfer {
                let from = ctx.memory(|m| m.focused());
                if from == Some(to) {
                    self.route_text_clipboard(ctx);
                } else {
                    // Route the two parts with their own focus for clipboard
                    // as well as for the fields' ordinary Text/Paste input.
                    let tail = ctx.input_mut(|i| i.events.split_off(boundary));
                    self.route_text_clipboard(ctx);
                    let mut head = ctx.input_mut(|i| std::mem::replace(&mut i.events, tail));
                    ctx.memory_mut(|m| m.request_focus(to));
                    self.route_text_clipboard(ctx);
                    let boundary = head.len();
                    ctx.input_mut(|i| {
                        head.append(&mut i.events);
                        i.events = head;
                    });
                    ctx.data_mut(|d| {
                        d.insert_temp(
                            Id::unique("option-filter-transfer"),
                            forms::FilterTransfer { from, to, boundary },
                        )
                    });
                }
            } else {
                self.route_text_clipboard(ctx);
            }
        }
        if destination {
            if self.export_folder_free() {
                self.export_form(ctx, exit || (!ime_frame && self.fresh_escape(ctx)));
                self.check_paste_selection(ctx);
            }
            return;
        }
        let editor = self.table.as_mut().unwrap();
        let locked = editor.active_job();
        let filter_validation = editor.filter_job();
        if locked {
            if exit {
                editor.close_after_work = Some(Leave::Exit);
                editor.filter_restore = false;
            }
            editor.poll(&mut self.ws, ctx, &mut self.option_panel);
        }
        editor.window(
            &mut self.ws,
            ctx,
            !ime_frame && !exit && !returned_escape && !egui::Popup::is_any_open(ctx),
            locked,
            exit,
            filter_validation,
        );
        // The previous Help modal is still registered during the first return pass.
        // Let TextEdit finish its input once, then retain the valid focus after registration.
        if resume_filter
            && !editor.filter_failed
            && editor.closed.is_none()
            && editor.leave.is_none()
            && editor.warning_leave.is_none()
            && (!editor.active_job() || editor.filter_job())
            && ctx.memory(|m| m.focused().is_none() || m.has_focus(editor.filter_id()))
        {
            ctx.memory_mut(|m| m.request_focus(editor.filter_id()));
        }
        if let Some(id) = resume_trial
            && editor.review.owns_text(id)
            && editor.closed.is_none()
            && editor.leave.is_none()
            && editor.warning_leave.is_none()
            && !editor.active_job()
            && ctx.memory(|m| m.focused().is_none() || m.has_focus(id))
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        ctx.data_mut(|d| d.remove::<forms::FilterTransfer>(Id::unique("option-filter-transfer")));
        if let Some(target) = editor.apply_request.take() {
            if !self.option_panel.begin_editor(target, editor, &self.ws) {
                editor.message = Some(msg!(
                    "目標已變更，請重新套用",
                    "Target changed; apply again"
                ));
            }
            ctx.request_repaint();
        } else if std::mem::take(&mut editor.inspect) {
            self.inspect_destination();
        } else if let Some(leave) = editor.closed {
            self.ws.cancel_field_paste();
            self.table = None;
            self.ime = false;
            self.settings_close_requested = leave == Leave::Exit;
            egui::Popup::close_all(ctx);
            ctx.stop_dragging();
            ctx.request_repaint();
        }
        self.check_paste_selection(ctx);
        if !ctx.output(|o| {
            o.commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(_)))
        }) && let Some((id, count)) = self.paste_after_write.take()
        {
            self.read_field_pastes(id, count, ctx);
        }
        if let Some(tail) = help_tail {
            ctx.input_mut(|i| i.events = tail);
            if self.table.is_some() {
                let filter = self.table.as_ref().unwrap().filter_id();
                let was_filter = ctx.memory(|m| m.has_focus(filter));
                let was_trial = self.table.as_ref().unwrap().review.focused_text(ctx);
                self.help_f1(ctx);
                if self.help.front_open() {
                    let editor = self.table.as_mut().unwrap();
                    editor.filter_restore |= was_filter;
                    editor.trial_restore = was_trial;
                    editor.preserve = true;
                    self.draw_help_front(ctx);
                }
            }
        }
    }
}

impl Editor {
    fn title(&self, l: Lang, width: f32) -> String {
        let Some(t) = &self.table else {
            return "Option Table".into();
        };
        let star = if self.dirty() { "*" } else { "" };
        let file = self
            .file
            .saved()
            .and_then(|(p, _)| p.file_name())
            .map_or_else(
                || l.text("未儲存", "Unsaved").into(),
                |s| s.to_string_lossy(),
            );
        let short = |s: &str| {
            let mut chars = s.chars().map(|c| if c.is_control() { ' ' } else { c });
            let budget = ((width - 190.) / 36.).clamp(3., 18.) as usize;
            let mut result = chars.by_ref().take(budget).collect::<String>();
            if chars.next().is_some() {
                result.push('…');
            }
            result
        };
        format!("Option Table · {star}{} · {}", short(&t.name), short(&file))
    }

    fn command(&self, ctx: &Context) -> Option<(usize, Key, bool)> {
        // Find the first command owned by the editor, not merely the first
        // recognized chord. TextEdit owns Undo/Redo while typing, and may
        // receive one before a Save or Filter command in the same frame.
        let has_table = self.table.is_some();
        let busy = self.forms.busy();
        let typing = self.forms.editing()
            || ctx.memory(|m| m.has_focus(self.filter_id()))
            || self.review.text_focus(ctx);
        ctx.input(|i| {
            i.events.iter().enumerate().find_map(|(index, event)| {
                if let egui::Event::Key {
                    pressed: true,
                    repeat: false,
                    key,
                    modifiers,
                    ..
                } = event
                    && modifiers.ctrl
                    && !modifiers.alt
                    && !modifiers.mac_cmd
                {
                    let owned = match (*key, modifiers.shift) {
                        (Key::W, false) => true,
                        (Key::S, _) => has_table && (!busy || self.forms.dirty()),
                        (Key::F, false) => has_table && !busy,
                        (Key::Z, _) | (Key::Y, false) => has_table && !typing && !busy,
                        _ => false,
                    };
                    owned.then_some((index, *key, modifiers.shift))
                } else {
                    None
                }
            })
        })
    }

    fn shortcuts(&mut self, ctx: &Context, escape: bool) -> Option<Intent> {
        let filter = self.filter_id();
        if escape {
            if ctx.memory(|m| {
                m.has_focus(filter) || m.focused().is_none() && m.had_focus_last_frame(filter)
            }) {
                ctx.memory_mut(|m| m.surrender_focus(filter));
            } else if !self.review.escape(ctx) && !self.forms.escape() {
                return Some(Intent::Leave(Leave::Close));
            }
            return None;
        }
        let (_, key, shift) = self.command(ctx)?;
        match (key, shift) {
            (Key::W, false) => Some(Intent::Leave(Leave::Close)),
            (Key::S, shift) => Some(Intent::Save(shift)),
            (Key::F, false) => {
                ctx.memory_mut(|m| m.request_focus(filter));
                None
            }
            (Key::Z, false) => Some(Intent::Undo),
            (Key::Y, false) | (Key::Z, true) => Some(Intent::Redo),
            _ => None,
        }
    }

    fn window(
        &mut self,
        ws: &mut Workspace,
        ctx: &Context,
        keys: bool,
        was_locked: bool,
        exit: bool,
        filter_validation: bool,
    ) {
        if self.spreadsheet.is_some() {
            self.spreadsheet_window(ws, ctx, keys, exit);
            return;
        }
        let l = ws.lang;
        self.bin_target = binary_panel::Target::current(ws);
        self.bin_name = ws.active_tab().map(|t| t.name().get(l).to_owned());
        if exit {
            self.layout_editor = None;
        }
        if let Some(mut form) = self.layout_editor.take() {
            match form.suggestion(ctx, l) {
                binary_panel::Suggestion::Keep => self.layout_editor = Some(form),
                binary_panel::Suggestion::Cancel => {}
                binary_panel::Suggestion::Edit(edit) => {
                    self.start(ws, ctx, Work::Edit(Action::Apply(edit)))
                }
            }
            return;
        }
        let screen = ctx.content_rect();
        let mut open = true;
        let escape = keys && edit_dialog::fresh_key(ctx, Key::Escape);
        let mut intent = None;
        let mut edit = None;
        let locked = self.active_job();
        let prompt = self.leave.is_some() || self.warning_leave.is_some();
        // Keep the same TextEdit enabled through the completion frame; all
        // model-mutating controls still obey the original lock.
        let enabled = !prompt && !locked && !was_locked;
        let filter_only = !enabled
            && !prompt
            && !exit
            && self.closed.is_none()
            && self.close_after_work.is_none()
            && filter_validation
            && (!locked || self.filter_job());
        let access = if enabled {
            Access::Edit
        } else if filter_only {
            Access::Filter
        } else {
            Access::Locked
        };
        if filter_only && escape {
            let filter = self.filter_id();
            if ctx.memory(|m| {
                m.has_focus(filter) || m.focused().is_none() && m.had_focus_last_frame(filter)
            }) {
                ctx.memory_mut(|m| m.surrender_focus(filter));
                self.filter_restore = false;
            } else if let Some(job) = &self.job
                && job.cancellable()
            {
                job.cancel();
            }
        }
        if keys && !locked && !prompt && !was_locked {
            intent = self.shortcuts(ctx, escape);
        }
        // Ctrl+W is also TextEdit's delete-word command. A close request
        // must never change a draft, even when held or suppressed by IME.
        ctx.input_mut(|i| {
            i.events.retain(
                |e| !matches!(e, egui::Event::Key { key: Key::W, modifiers, .. } if modifiers.ctrl),
            );
        });
        let mut preserve = std::mem::take(&mut self.preserve) || prompt || locked || !keys;
        let size = (screen.size() - egui::vec2(30., 64.)).max(egui::vec2(150., 120.));
        let id = Id::unique("option-table-editor");
        let width = ctx
            .memory(|m| m.area_rect(id))
            .map_or(size.x, |r| r.width().min(size.x));
        egui::Window::new(self.title(l, width))
            .id(id)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_pos(screen.min + egui::vec2(25., 26.))
            .default_size(size.min(egui::vec2(930., 600.)))
            .min_size(size.min(egui::vec2(360., 290.)))
            .max_size(size)
            .show(ctx, |ui| {
                ui.set_min_size(ui.available_size());
                egui::ScrollArea::vertical()
                    .id_salt("table-body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        edit = self.body(ui, l, &mut intent, &mut preserve, access);
                    });
            });
        if prompt {
            if self.warning_leave.is_some() {
                self.warning_question(ctx, ws, escape);
            } else {
                self.question(ctx, ws, escape);
            }
        } else if locked {
            if !open {
                self.close_after_work = Some(Leave::Close);
                self.filter_restore = false;
            }
            if !filter_only {
                self.progress(ctx, ws, escape);
            }
        } else if !was_locked {
            // Text and an OS close request can arrive in the same input frame.
            // Ask about unsaved edits only after the focused field has run.
            if exit {
                intent = Some(Intent::Leave(Leave::Exit));
            } else if !open {
                intent = Some(Intent::Leave(Leave::Close));
            }
            if (ws.field_submit_blocked || ws.field_read_pending())
                && (intent.is_some() || edit.is_some())
            {
                self.stop(msg!(
                    "請先核對貼上的文字，再重試",
                    "Check the pasted text before continuing"
                ));
            } else {
                self.submit(ws, ctx, edit, intent);
            }
        }
    }

    fn body(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        intent: &mut Option<Intent>,
        preserve: &mut bool,
        access: Access,
    ) -> Option<Edit> {
        let enabled = access == Access::Edit;
        let filter_only = access == Access::Filter;
        let filter = self.filter_id();
        let was_filter = ui.memory(|m| m.has_focus(filter) || m.had_focus_last_frame(filter));
        let was_trial = self.review.current_or_previous_text_focus(ui.ctx());
        let layout_gesture = ui
            .add_enabled_ui(enabled, |ui| self.toolbar(ui, l, intent, preserve))
            .inner;
        // A layout click is not a selection gesture inside a text field.
        // Preserve the cursor when there is no actual text/selection input to apply.
        let layout_cursor = if enabled
            && layout_gesture
            && !ui.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Cut
                            | egui::Event::Ime(_)
                            | egui::Event::Key { pressed: true, .. }
                    )
                })
            }) {
            let id = if was_filter {
                Some(filter)
            } else {
                was_trial.or_else(|| self.forms.focused_field())
            };
            id.and_then(|id| {
                egui::TextEdit::load_state(ui.ctx(), id)
                    .and_then(|s| s.cursor.char_range())
                    .map(|range| (id, range))
            })
        } else {
            None
        };
        let preserve_filter = enabled && layout_gesture && was_filter && intent.is_none();
        let preserve_trial = enabled && layout_gesture && intent.is_none() && !was_filter;
        if preserve_trial && let Some(id) = was_trial {
            ui.memory_mut(|m| m.request_focus(id));
        }
        if preserve_filter {
            // Only a layout/temporary interruption (not another real intent) restores
            // the filter here; maintain TextEdit's existing cursor/selection state.
            ui.memory_mut(|m| m.request_focus(filter));
        }
        if filter_only {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(l.text(
                    "正在驗證欄位。仍可篩選，完成後再儲存。",
                    "Validating field. Filtering remains available; save after validation.",
                ));
                if let Some(job) = &self.job {
                    if job.cancelling() {
                        ui.label(l.text("正在取消…", "Cancelling…"));
                    } else if job.cancellable() && ui.button(l.text("取消", "Cancel")).clicked() {
                        job.cancel();
                    }
                }
            });
        }
        if let Some(table) = self.table.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!(
                    l,
                    "{} 個功能 · {} 筆待確認",
                    "Features {} · Pending {}",
                    table.features.len(),
                    self.pending
                ));
                if let Some((path, _)) = self.file.saved() {
                    ui.add(egui::Label::new(source_text(path)).truncate())
                        .on_hover_text(path.to_string_lossy());
                }
            });
            // Review is view state. Actual navigation and decisions are
            // routed through the same submission gate as ordinary edits.
            // Do not queue a decision from a snapshot with pending drafts.
            let action_ready = !self.forms.dirty() && !self.forms.busy();
            let view_ready =
                !self.forms.busy() && (action_ready || self.forms.rejection().is_some());
            let form_focus = self.forms.focused_field();
            let toggled = ui
                .push_id(self.document, |ui| {
                    ui.add_enabled_ui(enabled && !self.forms.busy(), |ui| {
                        self.review.show(
                            ui,
                            l,
                            review_panel::View {
                                table: &table,
                                feature: self.selected.as_deref(),
                                choice: self.forms.selected_choice(),
                                ready: action_ready,
                                view_ready,
                            },
                            intent,
                        )
                    })
                    .inner
                })
                .inner;
            if toggled && intent.is_none() {
                // Expanding a view alone does not commit a half-typed field.
                *preserve = true;
                if let Some(id) = form_focus {
                    ui.memory_mut(|m| m.request_focus(id));
                } else if was_filter {
                    ui.memory_mut(|m| m.request_focus(filter));
                }
            }
            let edit = ui
                .push_id(self.document, |ui| {
                    self.columns(ui, l, &table, intent, *preserve, access)
                })
                .inner;
            // A layout button can surrender TextEdit's focus while it registers.
            if preserve_trial
                && let Some(id) = was_trial
                && self.review.owns_text(id)
                && intent.is_none()
            {
                ui.memory_mut(|m| m.request_focus(id));
            }
            if preserve_filter {
                ui.memory_mut(|m| m.request_focus(filter));
                self.forms.filter_has_focus();
            }
            if enabled
                && layout_gesture
                && let Some((id, range)) = layout_cursor
                && ui.memory(|m| m.has_focus(id))
                && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id)
            {
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), id);
            }
            edit
        } else {
            ui.heading(l.text("建立或開啟定義", "Create or open a definition"));
            ui.label(l.text(
                "新增空白表格，或開啟 .bopt.json 檔案。無需開啟 BIN。",
                "Start with a blank table or open a .bopt.json file. No binary file is required.",
            ));
            ui.label(l.text("按 F1 查看操作說明。", "Press F1 for help."));
            None
        }
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        intent: &mut Option<Intent>,
        preserve: &mut bool,
    ) -> bool {
        let mut layout_gesture = false;
        let narrow = ui.available_width() < 535.;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.file.pending().is_none() && self.copy_pending.is_none(),
                    egui::Button::new(l.text("提取試算表…", "Extract…")),
                )
                .on_hover_text(l.text("從 XLSX 或 ODS 提取", "Extract from XLSX or ODS"))
                .clicked()
            {
                *intent = Some(Intent::Spreadsheet);
                *preserve = true;
            }
            if ui.button(l.text("新增空白", "New blank")).clicked() {
                *intent = Some(Intent::Leave(Leave::New));
            }
            if ui.button(l.text("開啟 Table…", "Open Table…")).clicked() {
                *intent = Some(Intent::Leave(Leave::Open));
            }
            if self.table.is_some() {
                if let Some(target) = self.bin_target {
                    if let Some(name) = &self.bin_name {
                        ui.label(name);
                    }
                    if ui
                        .button(l.text("在目前 BIN 檢視", "View in current BIN"))
                        .clicked()
                    {
                        *intent = Some(Intent::ApplyBinary(target));
                    }
                } else {
                    ui.label(l.text(
                        "先儲存 Table，開啟 BIN 後從檢視載入。",
                        "Save Table, then open a BIN and load it from View.",
                    ));
                }
                if ui
                    .button(l.text("建議排列…", "Suggested layouts…"))
                    .clicked()
                {
                    *intent = Some(Intent::SuggestedLayout);
                }
                let save = !self.forms.busy() || self.forms.dirty();
                let history = !self.forms.busy() && !self.forms.dirty();
                if ui
                    .add_enabled(
                        save && self.file.pending().is_none(),
                        egui::Button::new(l.text("儲存", "Save")),
                    )
                    .on_hover_text("Ctrl+S")
                    .clicked()
                {
                    *intent = Some(Intent::Save(false));
                }
                if ui
                    .add_enabled(save, egui::Button::new(l.text("另存新檔…", "Save As…")))
                    .on_hover_text("Ctrl+Shift+S")
                    .clicked()
                {
                    *intent = Some(Intent::Save(true));
                }
                if ui
                    .add_enabled(
                        history && self.history.can_undo(),
                        egui::Button::new(l.text("復原", "Undo")),
                    )
                    .clicked()
                {
                    *intent = Some(Intent::Undo);
                }
                if ui
                    .add_enabled(
                        history && self.history.can_redo(),
                        egui::Button::new(l.text("重做", "Redo")),
                    )
                    .clicked()
                {
                    *intent = Some(Intent::Redo);
                }
                let layout = self.stacked || narrow;
                for (value, label) in [
                    (false, l.text("左右", "Side by side")),
                    (true, l.text("上下", "Stacked")),
                ] {
                    let b = ui
                        .add_enabled(!narrow, segment(layout == value, label))
                        .on_disabled_hover_text(l.text(
                            "請拉寬視窗後再切換配置",
                            "Widen the window to switch layouts",
                        ));
                    if b.clicked() {
                        self.stacked = value;
                    }
                    layout_gesture |= b.is_pointer_button_down_on() || b.clicked();
                    *preserve |= layout_gesture;
                }
            }
            if ui
                .add_enabled(
                    !self.forms.busy() && self.copy_pending.is_none(),
                    egui::Button::new(l.text("檢查殘留暫存檔…", "Check temporary files…")),
                )
                .clicked()
            {
                *intent = Some(Intent::Inspect);
            }
        });
        ui.separator();
        if let Some(msg) = &self.message {
            ui.strong(msg.get(l));
        }
        if let Some(msg) = self.forms.rejection() {
            ui.strong(msg.get(l));
            ui.label(l.text(
                "仍可篩選，儲存前須修正該欄位。",
                "Filtering remains available; correct the field before saving.",
            ));
        }
        if let Some(i) = &self.inspection {
            ui.label(i.summary.get(l));
            if i.candidate.is_some()
                && self.copy_pending.is_none()
                && ui
                    .add_enabled(
                        !self.forms.busy(),
                        egui::Button::new(
                            l.text("另存完整副本至新名稱…", "Save verified copy as new…"),
                        ),
                    )
                    .clicked()
            {
                *intent = Some(Intent::Copy);
            }
        }
        for (file, copy) in std::iter::once((&self.file, false))
            .chain(self.copy_pending.as_ref().map(|file| (file, true)))
        {
            if let Some((path, rev)) = file.pending() {
                ui.label(tr!(
                    l,
                    "第 {rev} 版待核對，暫停覆寫。",
                    "Revision {rev} awaits verification. Overwrites paused."
                ));
                export::path_summary(ui, l, l.text("目的檔案", "Destination file"), path);
                if ui
                    .push_id(copy, |ui| {
                        ui.add_enabled(
                            !self.forms.busy(),
                            egui::Button::new(l.text("唯讀核對", "Recheck without writing")),
                        )
                    })
                    .inner
                    .clicked()
                {
                    *intent = Some(if copy {
                        Intent::CheckCopy
                    } else {
                        Intent::Recheck
                    });
                }
            }
        }
        layout_gesture
    }

    fn columns(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        table: &Table,
        intent: &mut Option<Intent>,
        preserve: bool,
        access: Access,
    ) -> Option<Edit> {
        let enabled = access == Access::Edit;
        let filter_only = access == Access::Filter;
        let width = ui.available_width();
        let height = ui.available_height().max(270.);
        let stacked = self.stacked || width < 535.;
        let size = if stacked {
            egui::vec2(width, (height * 0.35).clamp(126., 175.))
        } else {
            egui::vec2((width * 0.28).clamp(178., 300.), height)
        };
        let mut result = None;
        let layout = if stacked {
            egui::Layout::top_down(egui::Align::Min)
        } else {
            egui::Layout::left_to_right(egui::Align::Min)
        };
        ui.with_layout(layout, |ui| {
            ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_size(size);
                ui.add_enabled_ui((enabled || filter_only) && !self.forms.busy(), |ui| {
                    let response = forms::text_field(
                        ui,
                        self.filter_id(),
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text(l.text("篩選功能 (Ctrl+F)", "Filter features (Ctrl+F)"))
                            .interactive(ui.is_enabled() && ui.input(|i| i.focused))
                            .desired_width(f32::INFINITY),
                    );
                    if response.changed() && ui.is_enabled() {
                        self.refresh();
                    }
                });
                ui.add_enabled_ui(enabled && !self.forms.busy(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(l.text("新增功能", "Add feature")).clicked() {
                            *intent = Some(Intent::Add);
                        }
                        if ui
                            .add_enabled(
                                self.selected.is_some(),
                                egui::Button::new(l.text("移除功能", "Remove feature")),
                            )
                            .clicked()
                        {
                            *intent = Some(Intent::Remove);
                        }
                    });
                    let h = ui
                        .text_style_height(&egui::TextStyle::Button)
                        .max(ui.spacing().interact_size.y);
                    egui::ScrollArea::vertical()
                        .id_salt("feature-list")
                        .auto_shrink([false, false])
                        .show_rows(ui, h, self.matches.len(), |ui, range| {
                            for n in range {
                                let f = &table.features[self.matches[n]];
                                if ui
                                    .push_id(&f.id, |ui| {
                                        ui.add_sized(
                                            [ui.available_width(), h],
                                            egui::Button::selectable(
                                                self.selected.as_ref() == Some(&f.id),
                                                &f.name,
                                            )
                                            .truncate(),
                                        )
                                    })
                                    .inner
                                    .clicked()
                                {
                                    *intent = Some(Intent::Select(f.id.clone()));
                                }
                            }
                        });
                });
            });
            ui.separator();
            let right = if stacked {
                egui::vec2(width, (height - size.y - 10.).max(185.))
            } else {
                egui::vec2(ui.available_width(), height)
            };
            result = ui
                .allocate_ui_with_layout(right, egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_max_size(right);
                    ui.add_enabled_ui(enabled, |ui| {
                        self.forms
                            .show(ui, l, table, self.selected.as_deref(), preserve)
                    })
                    .inner
                })
                .inner;
        });
        if (enabled || filter_only)
            && (ui.memory(|m| m.has_focus(self.filter_id())) || self.review.text_focus(ui.ctx()))
        {
            // The old field has already seen the prefix and recorded its edit.
            // Only clear its focus bookkeeping, never its draft.
            if !self.filter_failed {
                self.forms.filter_has_focus();
            }
        }
        result
    }

    fn warning_question(&mut self, ctx: &Context, ws: &mut Workspace, esc: bool) {
        let l = ws.lang;
        let mut back = esc;
        let mut proceed = false;
        egui::Modal::new(Id::unique("table-save-warning")).show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 64.).clamp(170., 440.));
            ui.heading(l.text("已儲存，請核對清理警告", "Saved. Review the cleanup warning."));
            if let Some(message) = &self.message {
                egui::ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                    ui.label(message.get(l));
                });
            }
            ui.label(l.text(
                "檔案已儲存，可返回檢查殘留暫存檔，不必再次儲存。",
                "The file is saved. Return to inspect leftover temporary files; no further save is needed.",
            ));
            ui.horizontal_wrapped(|ui| {
                back |= ui.button(l.text("返回", "Back")).clicked();
                proceed = ui.button(l.text("繼續離開", "Continue leaving")).clicked();
            });
        });
        if back {
            self.warning_leave = None;
            self.preserve = true;
        } else if proceed {
            let next = self.warning_leave.take().unwrap();
            // Recovering a copy does not save the current table. Continue
            // through its ordinary unsaved-draft protection when necessary.
            self.dispatch(ws, ctx, Intent::Leave(next));
        }
    }

    fn question(&mut self, ctx: &Context, ws: &mut Workspace, esc: bool) {
        let l = ws.lang;
        let mut save = false;
        let mut discard = false;
        let mut back = esc;
        egui::Modal::new(Id::unique("leave-table")).show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 64.).clamp(170., 440.));
            ui.heading(l.text("離開目前的 Table？", "Leave this table?"));
            if self.file.pending().is_some() || self.copy_pending.is_some() {
                ui.label(l.text(
                    "尚有待核對的輸出，離開後無法在此核對。",
                    "An output still needs verification. Leaving ends this verification session.",
                ));
            }
            if self.dirty() {
                ui.label(l.text("儲存修改後再繼續？", "Save your edits before continuing?"));
            }
            ui.horizontal_wrapped(|ui| {
                if self.dirty() {
                    save = ui
                        .button(if self.file.pending().is_some() {
                            l.text("另存新檔…", "Save As…")
                        } else {
                            l.text("儲存", "Save")
                        })
                        .clicked();
                }
                discard = ui
                    .button(l.text("捨棄並繼續", "Discard and continue"))
                    .clicked();
                back |= ui.button(l.text("返回", "Back")).clicked();
            });
        });
        if back {
            self.preserve = true;
            self.leave = None;
            self.forms.failed();
        } else if discard {
            let next = self.leave.take().unwrap();
            self.leave_now(ws, ctx, next);
        } else if save {
            self.after_save = self.leave.take();
            self.submit(ws, ctx, None, Some(Intent::Save(false)));
        }
    }

    fn progress(&mut self, ctx: &Context, ws: &mut Workspace, esc: bool) {
        let l = ws.lang;
        egui::Modal::new(Id::unique(("table-work", ws.incumbent()))).show(ctx, |ui| {
            ui.set_max_width((ctx.content_rect().width() - 70.).clamp(170., 470.));
            if let Some(job) = &self.job {
                if let Some(path) = job.prompt() {
                    ui.strong(l.text(
                        "覆寫此版本的 Table？",
                        "Overwrite this version of the table?",
                    ));
                    export::path_summary(ui, l, l.text("目的檔案", "Destination file"), &path);
                    ui.horizontal_wrapped(|ui| {
                        if esc || ui.button(l.text("返回", "Back")).clicked() {
                            job.answer(false);
                        } else if ui.button(l.text("確認覆寫", "Confirm overwrite")).clicked() {
                            job.answer(true);
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        ui.spinner();
                        if let Some(p) = job.progress() {
                            ui.label(format!("{} · {} B", export::step(l, p.stage), p.bytes));
                        } else {
                            ui.label(l.text("處理 Table 中…", "Processing table…"));
                        }
                        if job.cancelling() {
                            ui.label(l.text("正在取消…", "Cancelling…"));
                        } else if job.cancellable()
                            && (esc || ui.button(l.text("取消", "Cancel")).clicked())
                        {
                            job.cancel();
                        }
                    });
                }
            } else if self.waiting.is_some() {
                ui.label(l.text("等候背景工作完成…", "Waiting for the background task…"));
                if let Some(id) = ws.incumbent()
                    && ws.can_replace()
                    && ui
                        .push_id(id, |ui| {
                            ui.button(l.text(
                                "取消背景工作後繼續",
                                "Cancel the background task and continue",
                            ))
                        })
                        .inner
                        .clicked()
                {
                    ws.cancel_for_table(id);
                }
                if esc || ui.button(l.text("取消等候", "Stop waiting")).clicked() {
                    self.waiting = None;
                    self.stop(msg!(
                        "已取消等候，背景工作不受影響",
                        "Stopped waiting. The background task is unchanged."
                    ));
                }
            } else {
                ui.label(l.text("請完成系統選檔", "Finish choosing a file"));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_skip_modifier_presses() {
        let mut editor = Editor {
            table: Some(Arc::new(Table::new("Example"))),
            ..Default::default()
        };
        let ctx = Context::default();
        for key in [Key::S, Key::Z] {
            let events = [Key::ControlLeft, Key::ShiftLeft, key]
                .into_iter()
                .map(|k| egui::Event::Key {
                    key: k,
                    physical_key: Some(k),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers {
                        ctrl: true,
                        shift: k == key,
                        ..Default::default()
                    },
                })
                .collect();
            ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |_| {
                    assert!(matches!(
                        (key, editor.shortcuts(&ctx, false)),
                        (Key::S, Some(Intent::Save(true))) | (Key::Z, Some(Intent::Redo))
                    ));
                },
            )
            .textures_delta
            .clear();
        }
    }
}
