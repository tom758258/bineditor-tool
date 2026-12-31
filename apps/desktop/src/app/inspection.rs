use super::*;
use bineditor_tool_core::unsigned_value;

pub(super) fn array_label(l: Lang) -> &'static str {
    l.text("複製為 C 陣列", "Copy as C array")
}
pub(super) fn title(l: Lang) -> &'static str {
    l.text("資料檢視器", "Data inspector")
}

fn sample(bytes: &[u8], l: Lang) -> String {
    let row = |s: &[u8]| {
        s.iter()
            .map(|v| format!("0x{v:02X}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if bytes.len() <= 32 {
        return bytes.chunks(16).map(row).collect::<Vec<_>>().join(",\n");
    }
    format!(
        "{}\n… {} B {} …\n{}",
        row(&bytes[..16]),
        bytes.len() - 32,
        l.text("省略", "omitted"),
        row(&bytes[bytes.len() - 16..])
    )
}

impl App {
    fn source_line(&self, ui: &mut egui::Ui, id: DocumentId) {
        if let Some(t) = self.ws.tabs.iter().find(|t| t.id == id) {
            ui.strong(t.name().get(self.ws.lang));
            if let Some(path) = &t.path {
                details::location(ui, self.ws.lang, path);
            }
        }
    }

    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        self.help.see_surface(
            help::Surface::Inspector,
            self.ws.active,
            self.ws.tab_revision(),
            ui.ctx(),
            (ui.max_rect().intersect(ui.clip_rect()), ui.layer_id()),
            ui.is_enabled(),
        );
        let l = self.ws.lang;
        ui.horizontal_wrapped(|ui| {
            ui.heading(title(l));
            if ui.button("×").clicked() {
                self.inspecting = false;
            }
        });
        details::order(ui, l, &mut self.big_endian);
        ui.separator();
        let mut cells = [Cell::Outside; 4];
        if let Some(c) = self.ws.comparison().filter(|_| self.ws.comparison_active()) {
            let side = c.view.side;
            ui.strong(if side == 0 { "A" } else { "B" });
            self.source_line(ui, c.pair.ids[side]);
            let Some(byte) = c.view.cursor else {
                ui.label(l.text("無資料", "No data"));
                return;
            };
            ui.label(format!("{} Byte 0x{byte:X}", l.text("比較", "Compare")));
            let Some(original) = c.original_address(side, byte) else {
                ui.label(Cell::Outside.label(l));
                return;
            };
            ui.label(format!("{} Byte 0x{original:X}", l.text("來源", "Source")));
            if !self.ws.compare_valid() {
                // A comparison can still be computing or waiting for its first read.
                if self
                    .ws
                    .tabs
                    .iter()
                    .any(|t| c.pair.ids.contains(&t.id) && t.invalid)
                {
                    ui.label(l.text("來源失效", "Source invalid"));
                } else if self.ws.array_checking() {
                    ui.label(l.text("讀取中", "Pending"));
                } else {
                    ui.label(c.status.get(l));
                }
                return;
            }
            for (i, cell) in cells.iter_mut().enumerate() {
                if let Some(b) = byte.checked_add(i as u64) {
                    *cell = self.ws.compare_cell(side, b);
                }
            }
        } else if let Some(t) = self.ws.active_tab() {
            self.source_line(ui, t.id);
            let Some(s) = t.position.selection else {
                ui.label(l.text("空文件", "Empty document"));
                return;
            };
            ui.label(format!("Byte 0x{:X}", s.cursor));
            if let Some(error) = &t.error {
                ui.label(error.get(l));
                return;
            }
            if self.ws.array_checking() && t.permission == Permission::CapacityReadOnly {
                ui.label(l.text("讀取中", "Pending"));
                return;
            }
            for (i, cell) in cells.iter_mut().enumerate() {
                if let Some(b) = s.cursor.checked_add(i as u64) {
                    *cell = t.status_cell(b);
                }
            }
        } else {
            ui.label(l.text("無資料", "No data"));
            return;
        }
        ui.separator();
        for n in [1, 2, 4] {
            ui.strong(format!("u{}", n * 8));
            let bytes = cells[..n]
                .iter()
                .map(|cell| match cell {
                    Cell::Data(v) => Ok(*v),
                    Cell::Gap => Err(l.text("含空缺", "Contains gap")),
                    Cell::Outside => Err(l.text("資料不足", "Insufficient data")),
                    Cell::Unavailable => Err(l.text("來源失效", "Source invalid")),
                    Cell::Pending => Err(l.text("讀取中", "Pending")),
                })
                .collect::<Result<Vec<_>, _>>();
            match bytes {
                Ok(b) => {
                    let v = unsigned_value(&b, !self.big_endian).unwrap();
                    ui.monospace(format!("{v}   0x{v:0width$X}", width = n * 2));
                }
                Err(reason) => {
                    ui.label(reason);
                }
            }
        }
    }

    pub(super) fn array_dialog(&mut self, ctx: &egui::Context, escape: bool) {
        let l = self.ws.lang;
        let mut cancel = escape;
        let mut confirm = false;
        let checking = self.ws.array_checking();
        if !checking && !self.ws.array_current() {
            self.ws.cancel_array();
            self.ws.report_copy_failure(msg!(
                "來源或選區已變更，請重新選取",
                "Source or selection changed. Select again"
            ));
            self.focus_grid = true;
            return;
        }
        egui::Modal::new(Id::unique("array-preview")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(1., 600.));
            if dialog_heading(ui, array_label(l)) {
                cancel = true;
                return;
            }
            let preview = self.ws.array_preview().filter(|_| !checking);
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 150.).max(32.))
                .show(ui, |ui| {
                    if let Some((target, bytes)) = preview {
                        if let Some(c) =
                            self.ws.comparison().filter(|_| self.ws.comparison_active())
                        {
                            let r = c.view.effective_selection().unwrap().range();
                            ui.label(format!(
                                "{} {} · Byte 0x{:X} - 0x{:X}",
                                l.text("比較", "Compare"),
                                if c.view.side == 0 { "A" } else { "B" },
                                r.start(),
                                r.end() - 1
                            ));
                        }
                        self.source_line(ui, target.id);
                        let r = target.selection.unwrap().range();
                        ui.label(format!(
                            "{} Byte 0x{:X} - 0x{:X} · {} {} B",
                            l.text("來源", "Source"),
                            r.start(),
                            r.end() - 1,
                            l.text("總量", "Total"),
                            bytes.len()
                        ));
                        details::field(
                            ui,
                            l.text("最多 1 MiB", "Maximum 1 MiB"),
                            l.text(
                                "依檔案順序輸出，例如 0x37, 0x84。",
                                "Bytes are listed in file order, for example 0x37, 0x84.",
                            ),
                        );
                        ui.monospace(sample(bytes, l));
                    }
                    if preview.is_none() || checking {
                        ui.label(l.text("讀取中", "Pending"));
                    }
                });
            dialog_actions(ui, |ui| {
                let ready = preview.is_some()
                    && !checking
                    && !self.ime
                    && self.ws.array_permission().is_ok();
                let copy = ui.add_enabled(ready, egui::Button::new(l.text("複製", "Copy")));
                confirm = copy.clicked()
                    && !ctx.input(|i| {
                        i.events.iter().any(|e| {
                            matches!(
                                e,
                                egui::Event::Key { repeat: true, .. } | egui::Event::Ime(_)
                            )
                        })
                    });
                cancel |= ui.button(l.text("取消", "Cancel")).clicked();
            });
        });
        if cancel {
            self.ws.cancel_array()
        } else if confirm {
            self.ws.confirm_array(ctx)
        }
        if cancel || confirm {
            self.focus_grid = true;
            ctx.request_repaint();
        }
    }
}

#[test]
fn array_sample_shows_both_ends() {
    let bytes = (0..33).collect::<Vec<u8>>();
    for n in [1, 16, 17, 32, 33] {
        let text = sample(&bytes[..n], Lang::En);
        assert_eq!(text.matches("0x").count(), n.min(32));
        assert_eq!(text.contains("1 B omitted"), n == 33);
        assert!(text.starts_with("0x00"));
        assert!(text.ends_with(&format!("0x{:02X}", n - 1)));
        if n == 33 {
            assert!(!text.contains("0x10"));
        }
    }
}
