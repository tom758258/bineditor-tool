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
        let (mut k, mode, serial) = if let Some(p) = ready {
            (
                p.key,
                if p.to.is_some() {
                    Mode::Copy
                } else {
                    Mode::Normal
                },
                p.serial,
            )
        } else if let Some(v) = self.export.save {
            v
        } else {
            return false;
        };
        if !self.ws.valid_save(k) {
            self.export.save = None;
            self.export.draft = None;
            self.ws.output.saves.ready = None;
            self.ws.stop_batch();
            self.ws
                .record_failure(msg!("原頁已變，請重新儲存", "Page changed. Save again"));
            return true;
        }
        let t = self.ws.tabs.iter().find(|t| k.matches(t)).unwrap();
        let named = t.path.is_some();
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
            k,
            mode,
            ready.is_some(),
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
            egui::ScrollArea::vertical()
                .max_height(form_height(ui))
                .show(ui, |ui| {
                    if let Some(path) = &t.path {
                        details::source(ui, l, l.text("來源檔案", "Source file"), path);
                    } else {
                        ui.strong(tr!(
                            l, "來源檔案：{}", "Source file: {}", t.source_label().get(l)
                        ));
                    }
                    if let Some(p) = ready {
                        ui.separator();
                        let destination_label = if p.to.is_some() {
                            l.text("另存為", "Save as")
                        } else {
                            l.text("儲存至原件", "Save to original")
                        };
                        path_summary(ui, l, destination_label, p.to.as_ref().or(t.path.as_ref()).unwrap());
                        ui.separator();
                        preview_summary(ui, l, p.plan.preview());
                        if p.to.is_some() {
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
                    } else {
                        if mode == Mode::Original {
                            ui.label(l.text(
                                "這是原檔，改用一般儲存並重新檢查？",
                                "This is the original. Switch to Save and check again?",
                            ));
                        }
                        if let Some(d) = &mut self.export.draft {
                            if folder_picker(ui, l, d.dir.as_deref()) {
                                pick = Some(d.serial)
                            }
                            ui.label(l.text(
                                "單一檔名，副檔名不會改格式",
                                "File name only. Extension does not change format",
                            ));
                            // A single-line editor releases focus on Enter. Keep its
                            // original owner until the entire draft has been validated.
                            let mut field = |ui: &mut egui::Ui, value: &mut String| {
                                let response = output_field(ui, value);
                                if pressed && owner == Some(response.id) {
                                    field_enter = Some(response.id);
                                }
                                response.changed()
                            };
                            changed = field(ui, &mut d.name);
                            let span = t.position.bounds.len();
                            ui.horizontal(|ui| {
                                ui.label(l.text("輸出格式", "Output format"));
                                changed |= radio_value(ui, &mut d.hex, false, "BIN").changed();
                                changed |= radio_value(ui, &mut d.hex, true, "Intel HEX").changed();
                            });
                            if d.hex && span != 0 {
                                ui.label(l.text(
                                    "起始 Byte 位址（十六進位，留空保留原址，BIN 從 0）",
                                    "Start byte (hex). Blank keeps addresses, BIN starts at 0",
                                ));
                                changed |= field(ui, &mut d.offset);
                            } else if !d.hex && t.format == Format::IntelHex && span != 0 {
                                ui.label(
                                    l.text("中間空缺填值（00–FF）", "Fill internal gaps (00–FF)"),
                                );
                                changed |= field(ui, &mut d.fill);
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
                });
            dialog_actions(ui, |ui| {
                if ready.is_some() {
                    submit = ui.button(l.text("確認儲存", "Confirm save")).clicked();
                } else {
                    let action = ui
                        .push_id(self.export.draft.as_ref().map(|d| d.serial), |ui| {
                            ui.add_enabled(
                                mode != Mode::Copy || to.is_some() && target.is_some(),
                                egui::Button::new(if mode == Mode::Copy {
                                    l.text("預覽儲存", "Preview save")
                                } else {
                                    l.text("開始儲存", "Start save")
                                }),
                            )
                        })
                        .inner;
                    if let Some(id) = field_enter {
                        if enter && action.enabled() && !changed {
                            action.request_focus();
                        } else {
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                    } else {
                        submit = action.clicked();
                    }
                }
                back |= ui.button(l.text("返回", "Back")).clicked();
            });
        });
        if back {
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
        } else if submit && !changed && can_confirm {
            self.export.save = None;
            self.export.draft = None;
            if let Some(p) = self.ws.output.saves.ready.take() {
                self.ws.send_save(p, ctx)
            } else {
                if let Some(target) = target {
                    k.target = target;
                }
                self.begin_or_plan(k, to, mode, ctx)
            }
        } else if ready.is_none() {
            self.export.save = Some((k, mode, serial))
        }
        self.export.return_focus = back || submit;
        true
    }
    fn begin_or_plan(&mut self, k: Save, to: Option<PathBuf>, mode: Mode, ctx: &egui::Context) {
        if mode == Mode::Copy {
            self.ws.plan_save(k, to, ctx)
        } else {
            self.begin_save(k, Mode::Normal, ctx)
        }
    }
}
