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
        ui.checkbox(
            &mut k.backup,
            l.text(
                "僅覆寫原件時保留一代 .bak",
                "Keep one .bak when replacing the original",
            ),
        );
    }
    ui.checkbox(&mut k.verify, l.text("寫後驗證", "Verify after writing"));
}
fn preview_text(l: Lang, p: &Preview) -> String {
    let range = p.effective.filter(|b| !b.is_empty()).map_or_else(
        || l.text("空文件", "Empty file").into(),
        |b| format!("{:X}–{:X} ({} B)", b.start(), b.end() - 1, b.len()),
    );
    let format = match p.target {
        Target::Binary(_) => "BIN",
        Target::IntelHex(_) => "Intel HEX",
    };
    format!(
        "{format} · {range}\n{} {} B · {} {} B · {} {} B\n{} {} B · 03/05 × {}",
        l.text("有效", "Defined"),
        p.defined,
        l.text("空缺", "Gaps"),
        p.holes,
        l.text("填補", "Fill"),
        p.filled,
        l.text("輸出", "Output"),
        p.length,
        p.preserved_starts
    )
}
impl App {
    pub(in crate::app) fn begin_save(&mut self, mut k: Save, mut mode: Mode, ctx: &egui::Context) {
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
            k.backup = false;
            let mut d = Draft::new(None, t.format == Format::IntelHex);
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
        let mut advance = false;
        let mut to = None;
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
            egui::ScrollArea::vertical()
                .max_height(ctx.content_rect().height() * 0.8)
                .show(ui, |ui| {
                    ui.heading(if mode == Mode::Copy {
                        l.text("同格式另存", "Save As · same format")
                    } else {
                        l.text("儲存", "Save")
                    });
                    ui.label(t.source_label().get(l));
                    if let Some(p) = ready {
                        ui.label(source_text(p.to.as_ref().or(t.path.as_ref()).unwrap()));
                        ui.label(preview_text(l, p.plan.preview()));
                        ui.label(format!(
                            "{} {} · {} {}",
                            l.text("寫後驗證", "Verify"),
                            if k.verify {
                                l.text("開", "On")
                            } else {
                                l.text("關", "Off")
                            },
                            l.text("覆寫原件備份", "Backup on replacement"),
                            if k.backup {
                                l.text("開", "On")
                            } else {
                                l.text("關", "Off")
                            }
                        ));
                        submit = ui.button(l.text("確認儲存", "Confirm save")).clicked();
                    } else {
                        if mode == Mode::Original {
                            ui.label(l.text(
                                "這是原檔，改用一般儲存並重新檢查？",
                                "This is the original. Switch to Save and check again?",
                            ));
                        }
                        if let Some(d) = &mut self.export.draft {
                            if ui.button(l.text("選擇資料夾", "Choose folder")).clicked() {
                                pick = Some(d.serial)
                            }
                            ui.label(l.text(
                                "單一檔名，副檔名不會改格式",
                                "File name only. Extension does not change format",
                            ));
                            let field = ui.text_edit_singleline(&mut d.name);
                            advance = enter && owner == Some(field.id);
                            changed = field.changed();
                            if changed {
                                d.serial = operation_id()
                            }
                            to = d.path();
                            if advance && (changed || to.is_none()) {
                                field.request_focus();
                            }
                            if let Some(p) = &to {
                                ui.label(source_text(p));
                            } else {
                                ui.label(l.text(
                                    "請選資料夾並填寫有效檔名",
                                    "Choose a folder and enter a valid name",
                                ));
                            }
                        }
                        options(ui, l, &mut k, named && mode != Mode::Copy);
                        let action = ui
                            .push_id(self.export.draft.as_ref().map(|d| d.serial), |ui| {
                                ui.add_enabled(
                                    mode != Mode::Copy || to.is_some(),
                                    egui::Button::new(if mode == Mode::Copy {
                                        l.text("預覽儲存", "Preview save")
                                    } else {
                                        l.text("開始儲存", "Start save")
                                    }),
                                )
                            })
                            .inner;
                        if advance && action.enabled() && !changed {
                            action.request_focus();
                        }
                        submit = !advance && action.clicked();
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
            self.pick_folder(serial, ctx)
        } else if submit && !changed && can_confirm {
            self.export.save = None;
            self.export.draft = None;
            if let Some(p) = self.ws.output.saves.ready.take() {
                self.ws.send_save(p, ctx)
            } else {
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
