use super::*;
use egui::{Context, Ui};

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
        self.table = Some(Box::default());
        ctx.request_repaint();
    }

    pub(in crate::app) fn inspect_table(&mut self, ctx: &Context, path: PathBuf) {
        self.start_table(ctx);
        let editor = self.table.as_mut().unwrap();
        editor.inspection = None;
        editor.start(&mut self.ws, ctx, Work::File(Request::Inspect(path)));
    }

    pub(in crate::app) fn table_frame(&mut self, ui: &Ui, ctx: &Context) {
        let exit = ctx.input(|i| i.viewport().close_requested());
        if exit {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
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
                        let filter = Id::unique(("feature-filter", editor.document));
                        let restore = editor.forms.focused_field().or_else(|| {
                            ctx.memory(|m| m.had_focus_last_frame(filter))
                                .then_some(filter)
                        });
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
                self.help_f1(ctx);
                if self.help.front_open() {
                    self.table.as_mut().unwrap().preserve = true;
                    self.draw_help_front(ctx);
                    return;
                }
            }
        }
        self.check_field_focus(ctx);
        if !ime_frame
            && (destination
                || self.table.as_ref().is_some_and(|e| {
                    e.leave.is_none() && e.warning_leave.is_none() && !e.active_job()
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
                    Some((boundary, Id::unique(("feature-filter", editor.document))))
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
        if locked {
            if exit {
                editor.close_after_work = Some(Leave::Exit);
            }
            editor.poll(&mut self.ws, ctx);
        }
        editor.window(
            &mut self.ws,
            ctx,
            !ime_frame && !exit && !egui::Popup::is_any_open(ctx),
            locked,
            exit,
        );
        ctx.data_mut(|d| d.remove::<forms::FilterTransfer>(Id::unique("option-filter-transfer")));
        if std::mem::take(&mut editor.inspect) {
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
                self.help_f1(ctx);
                if self.help.front_open() {
                    self.table.as_mut().unwrap().preserve = true;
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
            || ctx.memory(|m| m.has_focus(Id::unique(("feature-filter", self.document))));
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
        let filter = Id::unique(("feature-filter", self.document));
        if escape {
            if ctx.memory(|m| m.has_focus(filter) || m.had_focus_last_frame(filter)) {
                ctx.memory_mut(|m| m.surrender_focus(filter));
            } else if !self.forms.escape() {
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
    ) {
        let l = ws.lang;
        let screen = ctx.content_rect();
        let mut open = true;
        let escape = keys && edit_dialog::fresh_key(ctx, Key::Escape);
        let mut intent = None;
        let mut edit = None;
        let locked = self.active_job();
        let prompt = self.leave.is_some() || self.warning_leave.is_some();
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
                ui.add_enabled_ui(!prompt && !locked && !was_locked, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("table-body")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            edit = self.body(ui, l, &mut intent, &mut preserve);
                        });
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
            }
            self.progress(ctx, ws, escape);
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
    ) -> Option<Edit> {
        self.toolbar(ui, l, intent, preserve);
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
            ui.push_id(self.document, |ui| {
                self.columns(ui, l, &table, intent, *preserve)
            })
            .inner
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

    fn toolbar(&mut self, ui: &mut Ui, l: Lang, intent: &mut Option<Intent>, preserve: &mut bool) {
        let narrow = ui.available_width() < 535.;
        ui.horizontal_wrapped(|ui| {
            if ui.button(l.text("新增空白", "New blank")).clicked() {
                *intent = Some(Intent::Leave(Leave::New));
            }
            if ui.button(l.text("開啟 Table…", "Open Table…")).clicked() {
                *intent = Some(Intent::Leave(Leave::Open));
            }
            if self.table.is_some() {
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
                    *preserve |= b.is_pointer_button_down_on() || b.clicked();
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
    }

    fn columns(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        table: &Table,
        intent: &mut Option<Intent>,
        preserve: bool,
    ) -> Option<Edit> {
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
                ui.add_enabled_ui(!self.forms.busy(), |ui| {
                    let response = forms::text_field(
                        ui,
                        Id::unique(("feature-filter", self.document)),
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text(l.text("篩選功能 (Ctrl+F)", "Filter features (Ctrl+F)"))
                            .desired_width(f32::INFINITY),
                    );
                    if response.changed() {
                        self.refresh();
                    }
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
                    self.forms
                        .show(ui, l, table, self.selected.as_deref(), preserve)
                })
                .inner;
        });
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
