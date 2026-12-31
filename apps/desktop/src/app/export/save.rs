use super::*;
use crate::workspace::export::save::{Route, Save};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::app) enum Mode {
    Normal,
    Copy,
    Options,
    Original,
}
pub(in crate::app) fn options(ui: &mut egui::Ui, l: Lang, k: &mut Save, named: bool) {
    if named {
        ui.add(check_box(
            &mut k.backup,
            l.text(
                "僅覆寫原件時保留一代 .bak",
                "Keep one .bak when replacing the original",
            ),
        ));
    }
    details::option(
        ui,
        &mut k.verify,
        l.text("寫入後驗證", "Verify after writing"),
        l.text(
            "替換前再次讀取並核對輸出內容。",
            "Reread and check output before replacement.",
        ),
    );
}

impl Draft {
    fn save_target(&self, span: u64) -> Option<Target> {
        if !self.hex {
            return (self.fill.len() == 2 && self.fill.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| u8::from_str_radix(&self.fill, 16).ok())
                .flatten()
                .map(|b| Target::Binary(Some(b)));
        }
        if self.offset.is_empty() || span == 0 {
            return Some(Target::IntelHex(None));
        }
        let digits = self
            .offset
            .strip_prefix("0x")
            .or_else(|| self.offset.strip_prefix("0X"))
            .unwrap_or(&self.offset);
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let target = Target::IntelHex(Some(u64::from_str_radix(digits, 16).ok()?));
        target.fits(span).then_some(target)
    }
}
impl App {
    pub(in crate::app) fn begin_save(&mut self, k: Save, mut mode: Mode, ctx: &egui::Context) {
        let Some(t) = self.ws.tabs.iter().find(|t| k.matches(t)) else {
            self.ws.stop_batch();
            return;
        };
        if mode == Mode::Normal {
            if t.path.is_some() {
                self.ws.plan_save(k, None, ctx);
                self.export.return_focus = true;
                return;
            }
            mode = Mode::Copy;
        }
        if mode == Mode::Copy {
            let mut d = Draft::new(None, t.format == Format::IntelHex);
            d.fill.clone_from(&self.preferences.applied.gap_fill);
            d.name.clear();
            if let Some(p) = &t.path {
                d.dir = p.parent().map(Path::to_owned);
                if let Some(stem) = p.file_stem().and_then(|v| v.to_str()) {
                    d.name = format!(
                        "{stem}-copy.{}",
                        p.extension().and_then(|v| v.to_str()).unwrap_or(if d.hex {
                            "hex"
                        } else {
                            "bin"
                        })
                    );
                }
            }
            self.export.collapsed = false;
            self.export.draft = Some(d);
        }
        self.export.save = Some((k, mode, operation_id()));
    }
    pub(super) fn save_dialog(&mut self, ctx: &egui::Context, esc: bool) -> bool {
        let l = self.ws.lang;
        if let Some((k, route)) = self.ws.output.saves.follow.take() {
            self.begin_save(
                k,
                if route == Route::Copy {
                    Mode::Copy
                } else {
                    Mode::Original
                },
                ctx,
            );
        }
        let ready = self.ws.output.saves.ready.as_ref();
        let Some((mut k, mode, serial)) = self
            .export
            .save
            .or_else(|| ready.map(|p| (p.key, Mode::Normal, p.serial)))
        else {
            return false;
        };
        let copy = mode == Mode::Copy;
        let busy = copy && self.ws.planning_copy(k);
        if copy && k.draft.is_some() && !busy && ready.is_none() {
            if let Some(generation) = self.ws.output.saves.failed_draft.take()
                && k.draft.is_some_and(|(id, _)| id == generation)
                && let Some(d) = &mut self.export.draft
                && d.serial == generation
                && self.ws.valid_save(k)
            {
                // Keep the fields, never the previous request or its authority.
                k.draft = None;
                d.serial = operation_id();
                self.export.collapsed = false;
                self.export.save = Some((k, mode, serial));
            } else {
                self.export.save = None;
                self.export.draft = None;
                return false;
            }
        }
        let tab = self.ws.tabs.iter().find(|t| k.matches(t));
        if !self.ws.valid_save(k)
            || ready.is_some_and(|p| {
                p.key != k
                    || k.draft.is_some_and(|(generation, _)| {
                        self.export.draft.as_ref().is_none_or(|d| {
                            generation != d.serial
                                || d.path() != p.to
                                || d.save_target(tab.unwrap().position.bounds.len())
                                    != Some(k.target)
                        })
                    })
            })
        {
            self.ws.cancel_copy_plan(k);
            self.export.save = None;
            self.export.draft = None;
            self.ws.output.saves.ready = None;
            self.ws.stop_batch();
            self.ws
                .record_failure(msg!("原頁已變，請重新儲存", "Page changed. Save again"));
            return true;
        }
        let t = tab.unwrap();
        let named = t.path.is_some();
        let impact = ready.is_some_and(|p| {
            let v = p.plan.preview();
            !matches!(v.effect, bineditor_tool_core::output::Effect::Compatible)
                || v.filled > 0
                || v.omitted_starts > 0
                || v.confirm_unchanged_starts
                || p.waited
                || !named
                    && p.to.as_deref().is_some_and(|to| {
                        self.ws.bookmarks.first_save_note(k.id, to, true).is_some()
                    })
        });
        let automatic = copy && ready.is_some() && !impact && matches!(k.draft, Some((_, true)));
        let mut preview = false;
        let was_verify = k.verify;
        let mut back = esc;
        let mut submit = false;
        let mut pick = None;
        let mut changed = false;
        let can_confirm = !self.ime
            && !edit_dialog::repeated_confirmation(ctx)
            && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        let enter = can_confirm && edit_dialog::fresh_key(ctx, Key::Enter);
        let owner = ctx.memory(|m| m.focused());
        let pressed = ctx.input(|i| i.key_pressed(Key::Enter));
        let mut field_enter = None;
        let mut to = None;
        let mut target = None;
        egui::Modal::new(Id::unique((
            "save",
            serial,
            k.id,
            mode,
            self.gesture_epoch,
        )))
        .show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 510.));
            if dialog_heading(
                ui,
                if mode == Mode::Copy {
                    l.text("另存新檔", "Save As")
                } else {
                    l.text("儲存", "Save")
                },
            ) {
                back = true;
                return;
            }
            egui::ScrollArea::vertical().id_salt((ready.map(|p|p.serial),self.export.collapsed))
                .max_height(form_height(ui))
                .show(ui, |ui| {
                    if let Some(path) = &t.path {
                        details::source(ui, l, if copy {l.text("來源檔案", "Source file")}else{l.text("儲存至原件","Save to original")}, path);
                    } else {
                        ui.strong(tr!(
                            l, "來源檔案：{}", "Source file: {}", t.source_label().get(l)
                        ));
                    }
                    if let Some(p) = ready.filter(|_| !copy || !self.export.collapsed) {
                        ui.separator();
                        if !copy && let Some(path)=&p.to {
                            path_summary(ui, l, l.text("另存為", "Save as"),path);
                            ui.separator();
                        }
                        if p.waited {
                            ui.strong(l.text("等待已結束，請再次確認儲存目的與內容","After waiting, confirm the destination and contents again"));
                        }
                        preview_summary(ui, l, p.plan.preview());
                        if !copy && p.to.is_some() {
                            ui.label(l.text("儲存後：切換至新檔；若目的檔已存在，須另行確認覆寫。", "After saving: switch to the new file; if the destination exists, confirm replacement separately."));
                        }
                        use bineditor_tool_core::output::Effect;
                        ui.label(match p.plan.preview().effect {
                            Effect::Rebuild { read_only: true } => l.text("將清除此頁復原與重做，回到開頭，改為分頁唯讀", "Clear this tab’s undo and redo, return to start and open as paged read-only"),
                            Effect::Rebuild { read_only: false } => l.text("將清除此頁復原與重做，回到開頭", "Clear this tab’s undo and redo and return to start"),
                            _ => l.text("保留位置及復原與重做", "Keep position, undo and redo"),
                        });
                        if !named
                            && let Some(to) = p.to.as_deref()
                            && let Some(note) = self.ws.bookmarks.first_save_note(
                                k.id,
                                to,
                                matches!(
                                    p.plan.preview().effect,
                                    bineditor_tool_core::output::Effect::Compatible
                                ),
                            )
                        {
                            ui.label(note.get(l));
                        }
                        let on_off = |enabled| if enabled {
                            l.text("開", "On")
                        } else {
                            l.text("關", "Off")
                        };
                        let backup = if p.to.is_some() {
                            l.text("不適用，另存不備份原件", "Not applicable; Save As leaves the original untouched")
                        } else {
                            on_off(k.backup)
                        };
                        ui.label(tr!(l, "寫入後驗證：{}", "Verify after writing: {}", on_off(k.verify)));
                        ui.label(tr!(l, "原檔備份：{}", "Original backup: {}", backup));
                    }
                    if ready.is_none() || copy {
                        if busy { ui.disable(); }
                        if mode == Mode::Original {
                            ui.label(l.text(
                                "這是原檔，改用一般儲存並重新檢查？",
                                "This is the original. Switch to Save and check again?",
                            ));
                        }
                        if let Some(d) = &mut self.export.draft {
                            if folder_picker(ui, l, d.dir.as_deref(),true) {
                                pick = Some(d.serial)
                            }
                            ui.label(l.text(
                                "單一檔名，副檔名不會改格式",
                                "File name only. Extension does not change format",
                            ));
                            // A single-line editor releases focus on Enter. Keep its
                            // original owner until the entire draft has been validated.
                            let mut field = |ui: &mut egui::Ui, field_name:&str,value: &mut String| {
                                let response = ui.add(egui::TextEdit::singleline(value).id(Id::unique(("save-field", serial, field_name))).desired_width(f32::INFINITY));
                                if response.changed() || response.gained_focus() {response.scroll_to_me(None);}
                                if pressed && owner == Some(response.id) {
                                    field_enter = Some(response.id);
                                }
                                response.changed()
                            };
                            changed = field(ui, "name", &mut d.name);
                            let span = t.position.bounds.len();
                            ui.horizontal_wrapped(|ui| {
                                ui.label(l.text("輸出格式", "Output format")); details::output_hint(ui,l);
                                changed |= radio_value(ui, &mut d.hex, false, "BIN").changed();
                                changed |= radio_value(ui, &mut d.hex, true, "Intel HEX").changed();
                            });
                            if d.hex && span != 0 {
                                ui.label(l.text(
                                    "起始 Byte 位址（十六進位，留空保留原址，BIN 從 0）",
                                    "Start byte (hex). Blank keeps addresses, BIN starts at 0",
                                ));
                                changed |= field(ui, "offset", &mut d.offset);
                            } else if !d.hex && t.format == Format::IntelHex && span != 0 {
                                ui.label(
                                    l.text("中間空缺填值（00–FF）", "Fill internal gaps (00–FF)"),
                                );
                                changed |= field(ui, "fill", &mut d.fill);
                            }
                            target = d.save_target(span);
                            if target.is_none() {
                                ui.label(if d.hex {
                                    l.text(
                                        "起點無效或末址超過 FFFFFFFF",
                                        "Invalid start or end beyond FFFFFFFF",
                                    )
                                } else {
                                    l.text("請輸入兩位十六進位數", "Enter two hex digits")
                                });
                            }
                            if changed {
                                d.serial = operation_id()
                            }
                            to = d.path();
                            if to.is_none() {
                                ui.label(l.text(
                                    "請選資料夾並填寫有效檔名",
                                    "Choose a folder and enter a valid name",
                                ));
                            }
                        }
                        ui.separator();
                        options(ui, l, &mut k, named && mode != Mode::Copy);
                    }
                    changed |= was_verify != k.verify;
                    if copy { ui.label(l.text("儲存後會切換至新檔", "Switch to the new file after saving")); }
                });
            dialog_actions(ui, |ui| {
                if busy {
                    ui.label(l.text("規劃中或等待工作完成", "Planning or waiting for another job"));
                } else if copy {
                    let enabled = to.is_some() && target.is_some() && !changed;
                    let generation = (self.export.draft.as_ref().unwrap().serial, ready.map(|p| p.serial));
                    ui.push_id(generation, |ui| {
                        submit = ui.add_enabled(enabled, egui::Button::new(l.text("儲存", "Save"))).clicked();
                        let label = if ready.is_some() && !self.export.collapsed {
                            l.text("收合預覽", "Hide preview")
                        } else {
                            l.text("預覽", "Preview")
                        };
                        let action = ui.add_enabled(enabled, egui::Button::new(label));
                        if let Some(id) = field_enter {
                            submit = false;
                            if enter && enabled {
                                action.request_focus()
                            } else {
                                ui.memory_mut(|m| m.request_focus(id))
                            }
                        } else {
                            preview = action.clicked()
                        }
                    });
                } else if ready.is_some() {
                    submit = ui.button(l.text("確認儲存", "Confirm save")).clicked();
                } else {
                    submit = ui.button(l.text("開始儲存", "Start save")).clicked();
                }
                back |= ui.button(if copy { l.text("取消", "Cancel") } else { l.text("返回", "Back") }).clicked();
            });
        });
        if changed {
            self.ws.output.saves.ready = None;
            k.draft = None;
            self.export.collapsed = false;
        }
        if back {
            self.ws.cancel_copy_plan(k);
            self.export.save = None;
            self.export.draft = None;
            self.ws.output.saves.ready = None;
            self.ws.stop_batch()
        } else if let Some(serial) = pick {
            let draft = self.export.draft.as_ref();
            self.pick_folder(
                serial,
                ctx,
                [
                    draft.filter(|d| d.picked).and_then(|d| d.dir.clone()),
                    self.ws.dirs[1].clone(),
                    draft.and_then(|d| d.dir.clone()),
                ],
            )
        } else if !busy && !changed && (automatic || (submit || preview) && can_confirm) {
            if copy && self.ws.output.saves.ready.is_none() {
                k.target = target.unwrap();
                k.draft = Some((self.export.draft.as_ref().unwrap().serial, submit));
                self.export.save = Some((k, mode, serial));
                self.ws.plan_save(k, to, ctx);
            } else if preview && !automatic {
                self.export.collapsed = !self.export.collapsed;
            } else {
                self.export.save = None;
                self.export.draft = None;
                if let Some(p) = self.ws.output.saves.ready.take() {
                    self.ws.send_save(p, ctx)
                } else {
                    self.begin_save(k, Mode::Normal, ctx)
                }
            }
        } else if self.export.save.is_some() {
            self.export.save = Some((k, mode, serial))
        }
        self.export.return_focus = back || submit || automatic;
        true
    }
}
