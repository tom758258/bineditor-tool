use super::*;
use crate::workspace::{EditTarget, PreviewResult};
use bineditor_tool_core::{BitChanges, unsigned_value};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Hit {
    target: EditTarget,
    byte: u64,
    selection: u64,
    activation: u64,
}
pub(super) struct Editor {
    hit: Hit,
    start: u64,
    original: Vec<u8>,
    changes: [BitChanges; 4],
    big: bool,
    pub pending: Option<u64>,
}

fn bytes(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}
impl Editor {
    fn result(&self) -> Vec<u8> {
        self.original
            .iter()
            .zip(self.changes)
            .map(|(&b, c)| c.apply(b))
            .collect()
    }
    fn index(&self, row: usize) -> usize {
        if self.big {
            row
        } else {
            self.original.len() - 1 - row
        }
    }
    fn value(&self, data: &[u8]) -> String {
        format!(
            "0x{:0width$X}",
            unsigned_value(data, !self.big).unwrap(),
            width = data.len() * 2
        )
    }
    fn body(&mut self, ui: &mut egui::Ui, l: Lang) {
        let n = self.original.len();
        let address = self.hit.target.unit.display_address(self.start).address;
        ui.label(format!(
            "{} 0x{address:X}   Byte 0x{:X}–0x{:X}   {} bits",
            l.text("位址", "Address"),
            self.start,
            self.start + (n - 1) as u64,
            n * 8
        ));
        if n > 1 {
            details::order(ui, l, &mut self.big);
        }
        ui.spacing_mut().item_spacing.x = 3.;
        ui.spacing_mut().button_padding.x = 2.;
        let width = ((ui.available_width() - 21.) / 8.).max(60.);
        egui::ScrollArea::horizontal()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in 0..n {
                    let i = self.index(row);
                    let byte = self.original[i];
                    let result = self.changes[i].apply(byte);
                    ui.separator();
                    ui.strong(format!(
                        "0x{:X}   {byte:02X} → {result:02X}",
                        self.start + i as u64
                    ));
                    ui.horizontal_top(|ui| {
                        for bit in (0..8u8).rev() {
                            ui.allocate_ui_with_layout(
                                egui::vec2(width, 0.),
                                egui::Layout::top_down(egui::Align::Center),
                                |ui| {
                                    ui.set_width(width);
                                    let number = (n - 1 - row) * 8 + bit as usize;
                                    let label = format!("Bit {number}");
                                    if (byte ^ result) & (1 << bit) != 0 {
                                        ui.strong(label);
                                    } else {
                                        ui.label(label);
                                    }
                                    ui.monospace(format!("{}", (byte >> bit) & 1));
                                    let mut choice = self.changes[i].get(bit);
                                    egui::ComboBox::from_id_salt(("bit", i, bit))
                                        .width(width)
                                        .selected_text(match choice {
                                            None => l.text("保留", "Keep"),
                                            Some(false) => "0",
                                            Some(true) => "1",
                                        })
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut choice,
                                                None,
                                                l.text("保留原值", "Keep original"),
                                            );
                                            ui.selectable_value(
                                                &mut choice,
                                                Some(false),
                                                l.text("設為 0", "Set to 0"),
                                            );
                                            ui.selectable_value(
                                                &mut choice,
                                                Some(true),
                                                l.text("設為 1", "Set to 1"),
                                            );
                                        });
                                    self.changes[i].set(bit, choice);
                                },
                            );
                        }
                    });
                }
            });
    }
}

impl App {
    pub(super) fn capture_hit(&self) -> Option<Hit> {
        if self.ime || self.ws.comparison_active() {
            return None;
        }
        Some(Hit {
            target: self.ws.edit_target()?,
            byte: self.grid.context_byte?,
            selection: self.ws.active_tab()?.position.selection_revision(),
            activation: self.ws.tab_revision(),
        })
    }
    fn current_hit(&self, h: Hit) -> bool {
        self.ws.tab_revision() == h.activation
            && self.ws.target_valid(h.target)
            && self
                .ws
                .active_tab()
                .is_some_and(|t| t.position.selection_revision() == h.selection)
    }
    pub(super) fn open_bits(&mut self) {
        if let Some(hit) = self.bit_hit.take().filter(|h| self.current_hit(*h))
            && let Some((start, original)) = self.ws.bit_group(hit.target, hit.byte)
        {
            self.bits = Some(Editor {
                hit,
                start,
                original,
                changes: Default::default(),
                big: self.big_endian,
                pending: None,
            });
        } else {
            self.ws.record_failure(msg!(
                "目標已變更或此位址缺少資料，請重新選取或切換為 1 Byte。",
                "Target changed or incomplete. Select again or switch to 1 Byte."
            ));
        }
    }
    pub(super) fn bit_dialog(&mut self, ctx: &egui::Context, mut cancel: bool) {
        let mut d = self.bits.take().unwrap();
        let l = self.ws.lang;
        let mut apply = false;
        let mut reset = false;
        let valid = self.current_hit(d.hit);
        egui::Modal::new(Id::unique(("edit-bits", d.hit.target.id, d.start))).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 620.));
            cancel |= dialog_heading(ui, l.text("位元編輯", "Edit bits"));
            egui::ScrollArea::vertical()
                .max_height((form_height(ui) - 80.).max(50.))
                .show(ui, |ui| {
                    if let Some(t) = self.ws.tabs.iter().find(|t| t.id == d.hit.target.id) {
                        ui.strong(t.name().get(l));
                    }
                    ui.add_enabled_ui(valid && d.pending.is_none(), |ui| d.body(ui, l));
                });
            let result = d.result();
            let count: u32 = d
                .original
                .iter()
                .zip(&result)
                .map(|(a, b)| (a ^ b).count_ones())
                .sum();
            ui.label(format!(
                "{}  {} → {}    {} {count} bits",
                l.text("數值", "Value"),
                d.value(&d.original),
                d.value(&result),
                l.text("變更", "Changed")
            ));
            ui.label(format!(
                "{}  {} → {}",
                l.text("檔案順序", "File order"),
                bytes(&d.original),
                bytes(&result)
            ));
            details::field(
                ui,
                l.text(
                    "等長覆寫，不受插入模式影響。",
                    "Equal-length overwrite regardless of insert mode.",
                ),
                l.text(
                    "保留會使用原值，0 或 1 只設定該位元。",
                    "Keep uses the original bit. Choose 0 or 1 to set that bit.",
                ),
            );
            if !valid {
                ui.label(l.text("目標已變更，請重新選取", "Target changed. Select again."));
            }
            if d.pending.is_some() {
                ui.spinner();
            }
            dialog_actions(ui, |ui| {
                apply = ui
                    .add_enabled(
                        valid && count > 0 && d.pending.is_none(),
                        egui::Button::new(l.text("套用", "Apply")),
                    )
                    .clicked();
                cancel |= ui.button(l.text("取消", "Cancel")).clicked();
                reset = ui
                    .add_enabled(
                        d.pending.is_none(),
                        egui::Button::new(l.text("重設", "Reset")),
                    )
                    .clicked();
            });
        });
        if cancel {
            if let Some(id) = d.pending {
                self.ws.cancel_preview(id);
            }
            ctx.memory_mut(|m| m.request_focus(grid::grid_id()));
            self.focus_grid = true;
            return;
        }
        if reset {
            d.changes = Default::default();
        }
        let target = d.hit.target;
        let preview = if let Some(id) = d.pending {
            self.ws.take_preview(id)
        } else if apply
            && !reset
            && !self.ime
            && !edit_dialog::repeated_confirmation(ctx)
            && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
        {
            match self.ws.request_preview(
                target,
                d.start,
                d.result(),
                d.original.len() as u64,
                EditMode::Overwrite,
                ctx,
            ) {
                Ok(PreviewResult::Ready(p)) => Some(Ok(p)),
                Ok(PreviewResult::Pending(id)) => {
                    d.pending = Some(id);
                    None
                }
                Err(e) => Some(Err(e)),
            }
        } else {
            None
        };
        if let Some(preview) = preview {
            if !valid
                || self
                    .ws
                    .bit_group(target, d.hit.byte)
                    .as_ref()
                    .is_none_or(|(start, b)| *start != d.start || *b != d.original)
                || preview
                    .and_then(|p| self.ws.submit(target, &p, d.result(), ctx))
                    .is_err()
            {
                self.ws.record_failure(msg!(
                    "無法套用位元變更，請確認文件與工作狀態後重新選取。",
                    "Cannot apply bit changes. Check document and job status, then select again."
                ));
            }
            ctx.memory_mut(|m| m.request_focus(grid::grid_id()));
            self.focus_grid = true;
        } else {
            self.bits = Some(d);
        }
    }
}
