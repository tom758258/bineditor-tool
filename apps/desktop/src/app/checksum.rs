use super::*;
use crate::workspace::checksum::Request;
use bineditor_tool_core::Checksum;

pub(super) fn title(l: Lang) -> &'static str {
    l.text("CRC／Checksum", "CRC / Checksum")
}

fn parameters(ui: &mut egui::Ui, l: Lang, m: Checksum) {
    match m {
        Checksum::Modbus | Checksum::IsoHdlc => {
            let (width, poly, init, xor) = if m == Checksum::Modbus {
                (16, "8005", "FFFF", "0000")
            } else {
                (32, "04C11DB7", "FFFFFFFF", "FFFFFFFF")
            };
            ui.label(format!("{width} bit · Poly 0x{poly} · Init 0x{init}"));
            ui.label(format!("RefIn true · RefOut true · XorOut 0x{xor}"));
        }
        _ => {
            let width = match m {
                Checksum::Sum8 => 8,
                Checksum::Sum16 => 16,
                _ => 32,
            };
            ui.label(
                msg!(
                    "逐 Byte 加總取低 {width} 位",
                    "Sum unsigned bytes, keep low {width} bits"
                )
                .get(l),
            );
        }
    }
}
impl App {
    pub(super) fn checksum_window(&mut self, ctx: &egui::Context) {
        if self.modal() || !self.show_checksum {
            return;
        }
        let Some(t) = self.ws.active_tab() else {
            self.show_checksum = false;
            return;
        };
        let l = self.ws.lang;
        let id = t.id;
        let running = self.ws.calculating(id);
        let waiting = self
            .ws
            .queued
            .as_ref()
            .filter(|r| r.checksum_id() == Some(id))
            .map(|r| r.serial);
        let ready = t.search_ready();
        let enabled = ready
            && !running
            && !self.ime
            && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        let writable = !self.ws.field_clipboard_busy() && !self.ws.grid_copy_pending();
        let revision = self.ws.tab_revision();
        let t = self.ws.active_tab_mut().unwrap();
        let key = (
            id,
            t.identity(),
            t.content_version(),
            t.calculator.generation,
            self.gesture_epoch,
            revision,
        );
        let mut calculate = false;
        let mut copy = false;
        let mut open = true;
        let mut close = false;
        let screen = ctx.content_rect();
        let window = egui::Window::new(title(l))
            .id(Id::unique("checksum-window"))
            .open(&mut open)
            .collapsible(false)
            .default_width(390.)
            .max_width((screen.width() - 40.).max(180.))
            .resizable([true, false])
            .show(ctx, |ui| {
                let contents = |ui: &mut egui::Ui| {
                    let source = t.source_label();
                    ui.add(
                        egui::Label::new(egui::RichText::new(t.name().get(l)).strong()).truncate(),
                    )
                    .on_hover_text(source.get(l));
                    if let Some(path) = &t.path {
                        details::location(ui, l, path);
                    }
                    ui.label(format!(
                        "{} · {}",
                        if t.format == Format::Binary {
                            "BIN"
                        } else {
                            "Intel HEX"
                        },
                        t.state_label(l)
                    ));
                    if let Some(warning) = t.external_notice(l) {
                        ui.label(warning);
                    }
                    ui.separator();
                    details::field(ui,l.text("計算範圍","Range"),l.text("固定選區會保留當時的範圍。選區變更後可重新取得。","A fixed range keeps its original bounds. Capture again to use the new selection."));
                    let selection = t.position.selection.map(|s| s.range());
                    ui.add_enabled_ui(enabled, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add(segment(!t.calculator.fixed, l.text("全檔", "Whole file")))
                                .clicked()
                                && t.calculator.fixed
                            {
                                t.calculator.select(None);
                            }
                            ui.push_id((t.position.selection_revision(), selection), |ui| {
                                ui.add_enabled_ui(selection.is_some(), |ui| {
                                    if ui
                                        .add(segment(
                                            t.calculator.fixed,
                                            l.text("固定選區", "Fixed selection"),
                                        ))
                                        .clicked()
                                        && !t.calculator.fixed
                                    {
                                        t.calculator.select(selection);
                                    }
                                    if ui
                                        .add_enabled(
                                            t.calculator.fixed,
                                            egui::Button::new(
                                                l.text("重新取得選區", "Capture again"),
                                            ),
                                        )
                                        .clicked()
                                    {
                                        t.calculator.select(selection);
                                    }
                                });
                            });
                        });
                    });
                    if let Some(r) = t.checksum_range() {
                        if !r.is_empty() {
                            ui.monospace(format!("0x{:X} .. 0x{:X}", r.start(), r.end() - 1));
                        }
                        ui.label(format!(
                            "{} {} B · {}",
                            l.text("跨度", "Span"),
                            r.len(),
                            l.text("略過空缺", "Skip gaps")
                        ));
                    } else {
                        ui.label(l.text("請重新取得選區", "Capture a selection again"));
                    }
                    ui.separator();
                    details::field(ui,l.text("計算方式","Method"),l.text("CRC 依參數計算。Checksum 加總位元組，只保留低 8、16 或 32 位元。","CRC uses the parameters below. Checksum keeps the low 8, 16 or 32 bits of the byte sum."));
                    let calc = &mut t.calculator;
                    ui.add_enabled_ui(enabled, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for (m, name) in [
                                (Checksum::Modbus, "CRC-16/MODBUS"),
                                (Checksum::IsoHdlc, "CRC-32/ISO-HDLC"),
                                (Checksum::Sum8, "Checksum8"),
                                (Checksum::Sum16, "Checksum16"),
                                (Checksum::Sum32, "Checksum32"),
                            ] {
                                if radio_value(ui, &mut calc.method, m, name).changed() {
                                    calc.reset();
                                }
                            }
                        });
                    });
                    ui.collapsing(l.text("參數", "Parameters"), |ui| {
                        parameters(ui, l, calc.method)
                    });
                    ui.separator();
                    if !ready {
                        ui.label(l.text("來源失效或查驗中", "Source invalid or being checked"));
                    } else if running {
                        ui.label(l.text("計算中", "Calculating"));
                    } else if waiting.is_some() {
                        ui.label(l.text("等候校驗", "Waiting for checksum"));
                    } else if let Some(r) = &calc.result {
                        ui.label(format!(
                            "{} {} B · {} {} B",
                            l.text("實算", "Counted"),
                            r.counted,
                            l.text("略過", "Skipped"),
                            r.skipped
                        ));
                        if let Some(text) = calc.text() {
                            ui.heading(text);
                        } else {
                            ui.label(l.text("無可計算資料", "No data to calculate"));
                        }
                    } else if !calc.status.get(l).is_empty() {
                        ui.label(calc.status.get(l));
                    }
                    ui.horizontal_wrapped(|ui| {
                        calculate = ui
                            .add_enabled(
                                enabled && waiting.is_none() && t.checksum_range().is_some(),
                                egui::Button::new(l.text("計算", "Calculate")),
                            )
                            .clicked();
                        copy = ui
                            .add_enabled(
                                enabled && writable && t.calculator.text().is_some(),
                                egui::Button::new(l.text("複製結果", "Copy result")),
                            )
                            .clicked();
                        close = ui.button(l.text("關閉", "Close")).clicked();
                    });
                };
                // A horizontal drag also records the current height. Let the scroll area
                // grow past that height when parameters or a result appear.
                ui.set_max_height((screen.height() - 100.).max(100.));
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .show(ui, |ui| ui.push_id(key, contents))
            });
        self.show_checksum = open && !close;
        let q = t.checksum_request();
        if key.3 != t.calculator.generation {
            if let Some(serial) = waiting {
                t.calculator.status = msg!("已撤回，請重新計算", "Withdrawn. Calculate again.");
                self.ws.withdraw(serial);
            }
            ctx.request_repaint();
        } else if calculate
            && let Some(q) = q
            && !self.ws.waiting_full()
        {
            if self.ws.open_incumbent() {
                self.pending_checksum = Some(q);
            } else {
                self.ws.submit_checksum(q, None, ctx);
            }
        } else if copy {
            self.ws.copy_checksum(ctx);
        }
        if self.show_checksum
            && let Some(window) = window
        {
            self.help.see_surface(
                help::Surface::Checksum,
                self.ws.active,
                self.ws.tab_revision(),
                ctx,
                (window.response.rect, window.response.layer_id),
                true,
            );
        }
    }

    pub(super) fn checksum_conflict(&mut self, ctx: &egui::Context, q: Request, escape: bool) {
        let l = self.ws.lang;
        let current = self.ws.incumbent();
        if self.ws.active_tab().and_then(|t| t.checksum_request()) != Some(q) {
            self.pending_checksum = None;
            return;
        }
        let mut choice = None;
        egui::Modal::new(Id::unique(("checksum-wait", self.gesture_epoch, current))).show(
            ctx,
            |ui| {
                title_band(ui, title(l), false);
                if let Some(t) = self.ws.active_tab() {
                    ui.label(t.source_label().get(l));
                }
                for (_, label) in self.ws.work_labels(None).0 {
                    ui.add(work_label(&label)).on_hover_text(label);
                }
                if ui
                    .button(if current.is_some() {
                        l.text("等待後計算", "Wait then calculate")
                    } else {
                        l.text("計算", "Calculate")
                    })
                    .clicked()
                {
                    choice = Some(None);
                }
                if self.ws.can_replace()
                    && ui
                        .button(l.text("取消目前，再計算", "Cancel current then calculate"))
                        .clicked()
                {
                    choice = Some(current);
                }
                if ui.button(l.text("返回", "Return")).clicked() || escape {
                    self.pending_checksum = None;
                }
            },
        );
        if let Some(replace) = choice
            && !escape
            && ctx.input(|i| i.focused)
        {
            self.pending_checksum = None;
            self.ws.submit_checksum(q, replace, ctx);
        }
    }
}
