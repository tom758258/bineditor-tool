use super::*;
pub(super) mod save;
use crate::workspace::export::save::{Route, Save};
use crate::workspace::{
    export::{ActionRequest, Activity, Key as Origin, Spec},
    operation_id,
};
use bineditor_tool_core::{
    output::{Preview, Target},
    safe_output::{Reason, Role, Stage as Step},
};
use std::path::{Path, PathBuf};

pub(super) fn label(l: Lang) -> &'static str {
    l.text("匯出選區 (Ctrl+E)", "Export selection (Ctrl+E)")
}
#[derive(Default)]
pub(super) struct Panel {
    pub(super) return_focus: bool,
    pub(super) save: Option<(Save, save::Mode, u64)>,
    collapsed: bool,
    confirm: Option<u64>,
    draft: Option<Draft>,
    folder: Option<(u64, JoinHandle<Option<PathBuf>>)>,
    delete: Option<Option<Role>>,
    rescue: Option<Role>,
}
struct Draft {
    key: Option<Origin>,
    serial: u64,
    dir: Option<PathBuf>,
    picked: bool,
    table: bool,
    name: String,
    hex: bool,
    offset: String,
    fill: String,
    verify: bool,
}
impl Draft {
    fn new(key: Option<Origin>, hex: bool) -> Self {
        Self {
            key,
            serial: operation_id(),
            dir: None,
            picked: false,
            table: false,
            name: if key.is_none() {
                "recovered.bin"
            } else if hex {
                "selection.hex"
            } else {
                "selection.bin"
            }
            .into(),
            hex,
            offset: String::new(),
            fill: "FF".into(),
            verify: false,
        }
    }
    fn path(&self) -> Option<PathBuf> {
        let name = Path::new(&self.name);
        if name.file_name() != Some(name.as_os_str())
            || self.name.contains('\0')
            || self.name.trim().is_empty()
        {
            return None;
        }
        Some(self.dir.as_ref()?.join(name))
    }
    fn spec(&self) -> Option<Spec> {
        let target = if self.hex {
            Target::IntelHex(if self.offset.is_empty() {
                None
            } else {
                Some(u64::from_str_radix(self.offset.trim_start_matches("0x"), 16).ok()?)
            })
        } else {
            Target::Binary(Some(u8::from_str_radix(&self.fill, 16).ok()?))
        };
        Some(Spec {
            path: self.path()?,
            key: self.key?,
            serial: self.serial,
            target,
            verify: self.verify,
            gap_fill_draft: self.fill.clone(),
        })
    }
    fn restore(s: &Spec) -> Self {
        let mut d = Self::new(Some(s.key), matches!(s.target, Target::IntelHex(_)));
        d.name = s.path.file_name().unwrap().to_str().unwrap().into();
        d.dir = s.path.parent().map(Path::to_owned);
        d.verify = s.verify;
        d.fill.clone_from(&s.gap_fill_draft);
        d.serial = s.serial;
        match s.target {
            Target::Binary(Some(v)) => d.fill = format!("{v:02X}"),
            Target::IntelHex(Some(v)) => d.offset = format!("{v:X}"),
            _ => {}
        }
        d
    }
}
fn format_name(format: Format) -> &'static str {
    match format {
        Format::Binary => "BIN",
        Format::IntelHex => "Intel HEX",
    }
}
fn range_text(l: Lang, range: Option<bineditor_tool_core::ByteRange>) -> String {
    range.map_or_else(
        || l.text("空文件", "Empty file").into(),
        |r| format!("0x{:X}–0x{:X} ({} B)", r.start(), r.end() - 1, r.len()),
    )
}
fn output_field(ui: &mut egui::Ui, name: &mut String) -> egui::Response {
    let response = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY));
    if response.gained_focus() || response.changed() {
        response.scroll_to_me(None);
    }
    response
}

fn folder_picker(ui: &mut egui::Ui, l: Lang, dir: Option<&Path>, saving: bool) -> bool {
    let pick = ui
        .horizontal_wrapped(|ui| {
            ui.label(if saving {
                l.text("儲存位置", "Save location")
            } else {
                l.text("資料夾", "Folder")
            });
            if dir.is_none() {
                ui.weak(l.text("尚未選擇", "Not selected"));
            }
            ui.button(l.text("選擇資料夾", "Choose folder")).clicked()
        })
        .inner;
    if let Some(path) = dir {
        ui.label(details::compact(path));
        details::location(ui, l, path);
    }
    pick
}
// Wrap between directories first. Break a single oversize component with
// egui's normal text wrapping. Never use these display lines as a path.
fn folder_text(ui: &mut egui::Ui, path: &Path) {
    let text = source_text(path);
    let width = ui.available_width();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut line = String::new();
    let mut used = 0.;
    for part in text.split_inclusive(std::path::is_separator) {
        let size = ui
            .painter()
            .layout_no_wrap(part.to_owned(), font.clone(), ui.visuals().text_color())
            .size()
            .x;
        if used > 0. && used + size > width {
            line.push('\n');
            used = 0.;
        }
        line.push_str(part);
        used += size;
    }
    ui.add(egui::Label::new(line).wrap());
}

fn file_row(ui: &mut egui::Ui, label: &str, value: impl FnOnce(&mut egui::Ui)) {
    let column = ui.text_style_height(&egui::TextStyle::Body) * 6.5;
    if ui.available_width() < column * 2.4 {
        ui.label(label);
        value(ui);
    } else {
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(column, 0.), |ui| {
                ui.set_width(column);
                ui.label(label);
            });
            ui.vertical(value);
        });
    }
}

pub(super) fn path_summary(ui: &mut egui::Ui, l: Lang, label: &str, path: &Path) {
    let name = path.file_name().map(Path::new).unwrap_or(path);
    file_row(ui, label, |ui| {
        ui.add(egui::Label::new(egui::RichText::new(source_text(name)).strong()).wrap());
    });
    if let Some(parent) = path.parent() {
        file_row(ui, l.text("資料夾", "Folder"), |ui| {
            folder_text(ui, parent)
        });
    }
}
// Reuse the Core preview for both whole-file and selection outputs. Only
// actual format, address, gap and execution-start effects are prominent.
fn preview_summary(ui: &mut egui::Ui, l: Lang, p: &Preview) {
    use bineditor_tool_core::output::Scope;
    let target = match p.target {
        Target::Binary(_) => "BIN",
        Target::IntelHex(_) => "Intel HEX",
    };
    ui.strong(tr!(
        l,
        "輸出格式與大小：{} · {} Bytes",
        "Output format and size: {} · {} Bytes",
        target,
        p.length
    ));
    if format_name(p.origin.format) != target {
        ui.label(tr!(
            l,
            "轉換格式：{} → {}",
            "Convert format: {} → {}",
            format_name(p.origin.format),
            target
        ));
    }
    if let Scope::Selection(r) = p.scope {
        ui.label(tr!(
            l,
            "原選區：{}",
            "Selection: {}",
            range_text(l, Some(r))
        ));
        if let Some(effective) = p.effective {
            let start = effective.start() - r.start();
            let end = r.end() - effective.end();
            if start != 0 || end != 0 {
                ui.label(tr!(
                    l,
                    "裁去首尾 {} / {} B",
                    "Trim start/end {} / {} B",
                    start,
                    end
                ));
            }
        }
    }
    if p.effective != p.mapped {
        ui.label(tr!(
            l,
            "位址範圍：{} → {}",
            "Address range: {} → {}",
            range_text(l, p.effective),
            range_text(l, p.mapped)
        ));
    }
    if p.filled != 0
        && let Target::Binary(fill) = p.target
    {
        ui.label(tr!(
            l,
            "填補 {} Bytes 空缺，填值 {:02X}",
            "Fill {} gap Bytes with {:02X}",
            p.filled,
            fill.unwrap_or(255)
        ));
    }
    if p.omitted_starts != 0 {
        ui.label(tr!(
            l,
            "略過 {} 筆執行起始位址記錄（03/05）",
            "Omit {} execution-start address records (03/05)",
            p.omitted_starts
        ));
    }
    if p.preserved_starts != 0 {
        ui.label(tr!(
            l,
            "保留 {} 筆原執行起始位址記錄（03/05）",
            "Keep {} original execution-start address records (03/05)",
            p.preserved_starts
        ));
    }
    egui::CollapsingHeader::new(l.text("完整資訊", "Details")).show(ui, |ui| {
        ui.label(tr!(
            l,
            "有效範圍：{}",
            "Effective range: {}",
            range_text(l, p.effective)
        ));
        ui.label(tr!(
            l,
            "輸出範圍：{}",
            "Output range: {}",
            range_text(l, p.mapped)
        ));
        if p.origin.format == Format::IntelHex || target == "Intel HEX" {
            ui.label(tr!(
                l,
                "已定義 {} B · 空缺 {} B",
                "Defined {} B · Gaps {} B",
                p.defined,
                p.holes
            ));
        }
    });
}
pub(super) fn step(l: Lang, s: Step) -> &'static str {
    use Step::*;
    match s {
        Inspect => l.text("檢查", "Inspect"),
        Source => l.text("來源", "Source"),
        Target => l.text("目標", "Destination"),
        Create => l.text("建立暫存", "Create temporary file"),
        Generate | Backup => l.text("寫入", "Write"),
        Flush | Sync | Directory | BackupSync => l.text("同步", "Sync"),
        Close => l.text("關閉檔案", "Close file"),
        Verify => l.text("驗證", "Verify"),
        Integrity | BackupVerified => l.text("核對完整性", "Integrity check"),
        Ready => l.text("提交前檢查", "Final checks"),
        Publish | Published | BackupPublished => l.text("建立或替換檔案", "Create or replace file"),
        Reconcile => l.text("核實結果", "Reconcile"),
    }
}
impl App {
    pub(super) fn inspect_destination(&mut self) {
        let mut d = Draft::new(None, false);
        d.name.clear();
        d.table = self.table.is_some();
        self.export.draft = Some(d);
    }
    pub(super) fn begin_export(&mut self) {
        let Some(key) = self.ws.export_key() else {
            self.ws.record_failure(msg!(
                "請在目前分頁或比較作用側選取有效資料",
                "Select available data on this tab or the active comparison side"
            ));
            return;
        };
        if self.ws.output.running.as_ref().is_some_and(|w| w.preview) {
            self.ws.record_failure(msg!(
                "請先完成或取消預覽",
                "Finish or cancel the preview first"
            ));
            return;
        }
        if self.ws.waiting_full() {
            return;
        }
        self.ws.output.ready = None;
        let mut draft = Draft::new(
            Some(key),
            self.ws.export_tab(key).unwrap().format == Format::IntelHex,
        );
        draft.fill.clone_from(&self.preferences.applied.gap_fill);
        draft.verify = self.preferences.applied.verify;
        self.export.draft = Some(draft)
    }
    pub(super) fn output_modal(&self) -> bool {
        self.export.save.is_some()
            || self.ws.output.saves.ready.is_some()
            || self.ws.output.saves.follow.is_some()
            || self.export.draft.is_some()
            || self.export.folder.is_some()
            || self.ws.output.ready.is_some()
            || !self.ws.output.found.is_empty() && !self.ws.open_incumbent()
            || self
                .ws
                .output
                .running
                .as_ref()
                .is_some_and(|w| w.monitor.lock().unwrap().prompt.is_some())
    }
    pub(super) fn leave_output(&mut self) -> bool {
        if let Some((k, _, _)) = self.export.save {
            self.ws.cancel_copy_plan(k)
        }
        self.export.save = None;
        self.ws.output.saves.ready = None;
        self.ws.output.saves.follow = None;
        self.export.draft = None;
        self.export.delete = None;
        self.export.rescue = None;
        self.ws.output.ready = None;
        self.ws.output.found.clear();
        self.export.folder.is_some()
    }
    pub(super) fn poll_folder(&mut self, ctx: &egui::Context) {
        if let Some((_, join)) = &self.export.folder {
            if !join.is_finished() {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            let (serial, join) = self.export.folder.take().unwrap();
            match join.join() {
                Ok(Some(dir)) => {
                    if let Some(d) = &mut self.export.draft
                        && serial == d.serial
                    {
                        d.dir = Some(dir);
                        d.picked = true;
                        d.serial = operation_id();
                        if let Some((k, _, _)) = &mut self.export.save {
                            k.draft = None;
                        }
                        self.export.collapsed = false;
                        self.ws.output.saves.ready = None;
                        self.ws.output.ready = None;
                    }
                }
                Err(_) => self
                    .ws
                    .unseen_transfer_failure(msg!("無法選取資料夾", "Folder picker failed")),
                _ => {}
            }
            if self.ws.picker_exit_pending() {
                self.ws.finish_picker_exit()
            }
        }
    }
    pub(super) fn output_dialog(&mut self, ctx: &egui::Context, esc: bool) -> bool {
        let l = self.ws.lang;
        if self.ws.close_prompt.is_some()
            || self.ws.discard_prompt.is_some() && !self.ws.output.saves.batch.saving
        {
            return false;
        }
        if let Some(w) = &self.ws.output.running {
            let m = w.monitor.lock().unwrap();
            if let Some(q) = &m.prompt {
                let id = q.id;
                let mut reply = esc.then_some(false);
                let mut cancel = false;
                let mut route = None;
                let external = matches!(q.reason, Reason::External | Reason::Recreate);
                let mut confirm = self.export.confirm == Some(id);
                egui::Modal::new(Id::unique(("output-question", id))).show(ctx, |ui| {
                    ui.set_max_width(500.);
                    title_band(
                        ui,
                        if q.reason == Reason::External {
                            l.text("原檔已變更", "Original changed")
                        } else if q.reason == Reason::Recreate {
                            l.text("原檔已消失", "Original missing")
                        } else if q.reason == Reason::KeepStartRecords {
                            l.text(
                                "資料已改址。保留 03/05 執行起始記錄的原值？",
                                "Data relocated. Keep the original 03/05 execution addresses?",
                            )
                        } else if q.reason == Reason::Overwrite {
                            l.text("覆寫這個版本？", "Overwrite this version?")
                        } else {
                            l.text(
                                "來源已變，使用唯讀舊快照？",
                                "Source changed. Use the previous read-only snapshot?",
                            )
                        },
                        false,
                    );
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - 230.).max(48.))
                        .show(ui, |ui| {
                            let file_label = if q.reason == Reason::ResidentSnapshot {
                                l.text("來源檔案", "Source file")
                            } else {
                                l.text("目的檔案", "Destination file")
                            };
                            path_summary(ui, l, file_label, &q.path);
                            if let Some(v) = &q.version {
                                ui.label(format!(
                                    "{} B · {:?} · {:02x?}",
                                    v.length,
                                    v.modified,
                                    &v.digest[..8]
                                ));
                            }
                            if external
                                && let Some(t) =
                                    self.ws.tabs.iter().find(|t| Some(t.id) == w.target())
                            {
                                ui.label(if t.modified() {
                                    l.text("有未存修改", "Unsaved edits")
                                } else {
                                    l.text("無未存修改", "No unsaved edits")
                                });
                            }
                        });
                    if external && self.ws.tabs.iter().any(|t| Some(t.id) == w.target()) {
                        if ui.button(l.text("另存新檔", "Save As")).clicked() {
                            route = Some(Route::Copy)
                        }
                        if q.reason == Reason::External
                            && ui
                                .button(l.text("重新載入原檔", "Reload original"))
                                .clicked()
                        {
                            route = Some(Route::Reload)
                        }
                        if !confirm
                            && ui
                                .button(if q.reason == Reason::External {
                                    l.text("仍要覆寫…", "Overwrite anyway…")
                                } else {
                                    l.text("重新建立…", "Recreate…")
                                })
                                .clicked()
                        {
                            self.export.confirm = Some(id)
                        }
                    } else {
                        confirm = true
                    }
                    if ui.button(l.text("返回", "Back")).clicked() {
                        reply = Some(false)
                    }
                    if confirm
                        && ui
                            .button(if q.reason == Reason::KeepStartRecords {
                                l.text(
                                    "保留原執行起始位址",
                                    "Keep original execution start addresses",
                                )
                            } else {
                                l.text("確認此版本", "Confirm this version")
                            })
                            .clicked()
                        && !esc
                        && !edit_dialog::repeated_confirmation(ctx)
                        && !self.ime
                        && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
                    {
                        reply = Some(true)
                    }
                    if ui.button(l.text("取消工作", "Cancel job")).clicked() {
                        cancel = true
                    }
                });
                drop(m);
                let saving = w.save.is_some();
                if cancel {
                    w.cancel()
                } else if !esc && let Some(route) = route {
                    self.ws.redirect_save(id, route)
                } else if let Some(yes) = reply {
                    self.ws.answer_output(id, yes)
                }
                if saving && (cancel || reply.is_some()) {
                    self.export.return_focus = true;
                }
                return true;
            }
        }
        if self.export.folder.is_some() {
            return true;
        }
        if self.save_dialog(ctx, esc) {
            return true;
        }
        if self.ws.output.saves.batch.saving && self.ws.output.saves.batch.warning.is_none() {
            if let Some(w) = &self.ws.output.running
                && w.show_progress()
                && w.can_cancel()
            {
                egui::Modal::new(Id::unique(("closing-save", w.id()))).show(ctx, |ui| {
                    ui.label(source_text(&w.path));
                    if ui.button(l.text("取消儲存", "Cancel save")).clicked() {
                        w.cancel()
                    }
                });
            }
            return true;
        }
        if self.ws.closing()
            || self.ws.format_prompt.is_some()
            || self.ws.reload_prompt.is_some()
            || self.pending_open.is_some()
            || self.picker.is_some()
        {
            return false;
        }
        if self.export.draft.is_none()
            && let Some((s, _)) = &self.ws.output.ready
        {
            self.export.draft = Some(Draft::restore(s))
        }
        if self.export.draft.is_some() {
            self.export_form(ctx, esc);
            return true;
        }
        if !self.ws.output.found.is_empty() && !self.ws.open_incumbent() {
            self.recovery_form(ctx, esc);
            return true;
        }
        false
    }
    pub(super) fn export_folder_free(&self) -> bool {
        self.export.folder.is_none()
    }
    pub(super) fn table_destination_open(&self) -> bool {
        self.export.draft.as_ref().is_some_and(|d| d.table) || self.export.folder.is_some()
    }
    pub(super) fn export_form(&mut self, ctx: &egui::Context, esc: bool) {
        let l = self.ws.lang;
        let mut d = self.export.draft.take().unwrap();
        if let Some(old) = d.key {
            let Some(current) = self.ws.refresh_draft(old) else {
                self.ws.output.ready = None;
                self.ws.record_failure(msg!(
                    "來源或選區已變，請重新發起",
                    "Source or selection changed. Start again"
                ));
                return;
            };
            if current != old {
                d.key = Some(current);
                d.serial = operation_id();
                self.ws.output.ready = None;
            }
        }
        if let Some(key) = d.key
            && self.ws.export_checking(key)
        {
            if esc {
                self.ws.output.ready = None
            } else {
                egui::Modal::new(Id::unique("output-wait")).show(ctx, |ui| {
                    ui.label(l.text("正在核對來源", "Checking source"));
                });
                self.export.draft = Some(d)
            }
            return;
        }
        if d.key.is_some_and(|k| !self.ws.current_export(k)) {
            self.ws.output.ready = None;
            self.ws.record_failure(msg!(
                "來源或選區已變，請重新發起",
                "Source or selection changed. Start again"
            ));
            return;
        }
        let mut back = esc;
        let mut pick = false;
        let mut submit = false;
        let mut replace = None;
        let incumbent = self.ws.incumbent();
        let before = d.spec();
        let rescue = d.key.is_none();
        let inspect = rescue && self.export.rescue.is_none();
        // lost_focus can still describe the previous Enter on the next frame.
        // Only the field that owned this press should transfer focus.
        let pressed = ctx.input(|i| i.key_pressed(Key::Enter));
        let enter = edit_dialog::fresh_key(ctx, Key::Enter)
            && !self.ime
            && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        let comparing = d.key.and_then(|k| k.comparison).is_some();
        let owner = ctx.memory(|m| m.focused());
        let mut changed = false;
        egui::Modal::new(Id::unique("selection-output")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 510.));
            if dialog_heading(
                ui,
                if inspect {
                    l.text("檢查殘留暫存檔", "Check for leftover temporary files")
                } else if rescue {
                    l.text("原樣另存新檔", "Copy raw bytes to a new file")
                } else {
                    label(l)
                },
            ) {
                back = true;
                return;
            }
            let mut focus = None;
            let mut valid = false;
            let mut ready_now = false;
            let mut action = l.text("預覽", "Preview");
            egui::ScrollArea::vertical()
                .max_height(form_height(ui))
                .show(ui, |ui| {
                    if comparing {
                        ui.horizontal_wrapped(|ui| {
                            for (side, label) in
                                [l.text("匯出 A", "Export A"), l.text("匯出 B", "Export B")]
                                    .into_iter()
                                    .enumerate()
                            {
                                let key = self.ws.export_side(side);
                                let selected = key.is_some() && key == d.key;
                                if ui
                                    .add_enabled(key.is_some(), radio(selected, label))
                                    .clicked()
                                    && !selected
                                    && let Some(k) = key
                                {
                                    let mut next = Draft::new(
                                        Some(k),
                                        self.ws.export_tab(k).unwrap().format == Format::IntelHex,
                                    );
                                    next.dir = d.dir.take();
                                    next.verify = d.verify;
                                    next.fill.clone_from(&self.preferences.applied.gap_fill);
                                    d = next;
                                    changed = true;
                                }
                                if key.is_none() {
                                    ui.label(l.text(
                                        "無有效選區，請返回重選",
                                        "No data selected. Go back to reselect.",
                                    ));
                                }
                            }
                            ui.label(l.text(
                                "換側重設檔名、格式、起點與填值",
                                "Switching resets name, format, start and fill",
                            ));
                        });
                        let k = d.key.unwrap();
                        let c = k.comparison.unwrap();
                        ui.label(tr!(
                            l,
                            "{} · 目前記憶體 · 比較 {:X}–{:X} · 來源 {:X}–{:X} ({} B)",
                            "{} · In memory · Comparison {:X}–{:X} · Source {:X}–{:X} ({} B)",
                            ["A", "B"][c.side],
                            c.aligned.start(),
                            c.aligned.end() - 1,
                            k.range.start(),
                            k.range.end() - 1,
                            k.range.len()
                        ));
                    }
                    if let Some(t) = d.key.and_then(|k| self.ws.export_tab(k)) {
                        if let Some(path) = &t.path {
                            details::source(ui, l, l.text("來源檔案", "Source file"), path);
                        } else {
                            ui.strong(tr!(
                                l,
                                "來源檔案：{}",
                                "Source file: {}",
                                t.source_label().get(l)
                            ));
                        }
                        if let Some(note) = t.external_notice(l) {
                            ui.label(note);
                            ui.label(l.text(
                                "使用目前記憶體內容，僅可異址匯出",
                                "Using in-memory data. Choose a different file.",
                            ));
                        }
                    }
                    if inspect {
                        if self.table.is_none() {
                            ui.horizontal_wrapped(|ui| {
                                changed |= segment_value(ui, &mut d.table, false, "BIN / HEX").clicked();
                                changed |= segment_value(ui, &mut d.table, true, "Option Table").clicked();
                            });
                        } else {
                            ui.strong("Option Table");
                        }
                        details::field(ui,
                            l.text("請指定原目的資料夾與檔名。主檔不存在時仍可檢查。", "Choose the original folder and file name, even if the destination file is missing."),
                            l.text("識別紀錄用於核對暫存輸出與原目的檔。", "The record identifies staged output and its intended destination."));
                    } else if rescue {
                        ui.label(l.text("請指定未使用的新檔案路徑，不可使用原目的地。內容將原樣複製，不會修復。", "Choose an unused path other than the original destination. Bytes are copied as-is, without repairs."));
                    }
                    pick = folder_picker(ui, l, d.dir.as_deref(), false);
                    ui.label(if rescue {
                        l.text("檔名", "File name")
                    } else {
                        l.text("檔名（格式獨立）", "File name (independent of format)")
                    });
                    let field = output_field(ui, &mut d.name);
                    changed |= field.changed();
                    focus = owner.filter(|id| pressed && *id == field.id);
                    if !rescue {
                        details::field(ui,l.text("保留來源文件、路徑及未儲存修改", "Keep the document, path and unsaved edits"),l.text("另存會切換路徑，匯出則不會。比較用的 BIN 基址不會套用到輸出。","Only Save As switches files. The BIN comparison base does not apply to export."));
                        ui.horizontal(|ui| {
                            details::output_hint(ui,l);
                            changed |= radio_value(ui, &mut d.hex, false, "BIN").changed();
                            changed |= radio_value(ui, &mut d.hex, true, "Intel HEX").changed();
                        });
                        let source_hex = d
                            .key
                            .and_then(|key| self.ws.export_tab(key))
                            .is_some_and(|t| t.format == Format::IntelHex);
                        let offset = if d.hex {
                            ui.label(l.text(
                                "新起點（十六進位，空白保留原址及內洞）",
                                "New start (hex, blank keeps addresses and gaps)",
                            ));
                            Some(ui.text_edit_singleline(&mut d.offset))
                        } else if source_hex {
                            ui.label(l.text("中間空缺填值（00–FF）", "Fill internal gaps (00–FF)"));
                            Some(ui.text_edit_singleline(&mut d.fill))
                        } else {
                            None
                        };
                        if let Some(field) = offset {
                            changed |= field.changed();
                            if pressed && owner == Some(field.id) {
                                focus = owner;
                            }
                        }
                        changed |= details::verify_option(ui, l, &mut d.verify);
                    }
                    if d.path().is_none() {
                        ui.label(l.text(
                            "請選資料夾並輸入單一檔名",
                            "Choose a folder and enter one file name",
                        ));
                    }
                    if changed {
                        self.ws.output.ready = None;
                        d.serial = operation_id()
                    }
                    let ready = self
                        .ws
                        .output
                        .ready
                        .as_ref()
                        .filter(|(s, _)| Some(s) == d.spec().as_ref());
                    if let Some((_, plan)) = ready {
                        ui.separator();
                        preview_summary(ui, l, plan.preview());
                    }
                    if let Some((_, label)) = self.ws.work_labels(None).0.first() {
                        ui.label(label);
                    }
                    ready_now = ready.is_some();
                    valid = if rescue {
                        d.path().is_some() && incumbent.is_none()
                    } else {
                        d.spec().is_some()
                    };
                    if !valid && d.path().is_some() {
                        ui.label(l.text(
                            "請檢查參數或等待工作完成",
                            "Check options or wait for current job",
                        ));
                    }
                    action = if inspect {
                        l.text("只檢查", "Inspect only")
                    } else if rescue {
                        l.text("原樣另存", "Copy raw bytes")
                    } else if ready.is_some() {
                        l.text("確認匯出", "Confirm export")
                    } else if incumbent.is_some() {
                        l.text("等候預覽", "Wait for preview")
                    } else {
                        l.text("預覽", "Preview")
                    };
                });
            dialog_actions(ui, |ui| {
                ui.push_id((d.serial, ready_now, incumbent), |ui| {
                    let b = ui.add_enabled(valid, egui::Button::new(action));
                    if let Some(id) = focus {
                        if enter && valid && !changed {
                            b.request_focus()
                        } else {
                            ui.memory_mut(|m| m.request_focus(id));
                        }
                    } else {
                        submit = b.clicked();
                    }
                    if !rescue
                        && valid
                        && self.ws.can_replace()
                        && ui
                            .button(l.text(
                                "排入等候並取消目前工作",
                                "Queue this request and cancel the current job",
                            ))
                            .clicked()
                    {
                        replace = incumbent;
                        submit = true
                    }
                });
                if ui.button(l.text("返回", "Back")).clicked() {
                    back = true;
                }
            });
        });
        if comparing && (back || submit && !changed) {
            self.focus_grid = true;
        }
        if back {
            self.ws.output.ready = None;
            self.export.rescue = None;
            return;
        }
        if pick {
            self.ws.output.ready = None;
            self.pick_folder(
                d.serial,
                ctx,
                [d.dir.clone(), d.key.and(self.ws.dirs[3].clone()), None],
            )
        } else if submit
            && !changed
            && !self.ime
            && !ctx.input(|i| {
                i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Ime(_) | egui::Event::Key { repeat: true, .. }
                    )
                })
            })
        {
            if inspect && d.table {
                self.inspect_table(ctx, d.path().unwrap())
            } else if inspect {
                self.ws.inspect_output(d.path().unwrap(), false, ctx)
            } else if let Some(role) = self.export.rescue.take() {
                self.ws
                    .recover(ActionRequest::Rescue(role, d.path().unwrap()), ctx)
            } else if let Some(s) = before {
                if self
                    .ws
                    .output
                    .ready
                    .as_ref()
                    .is_some_and(|(prev, _)| *prev == s)
                {
                    self.ws.send_export(&s, ctx)
                } else {
                    self.ws.preview_export(s, replace, ctx)
                }
            }
            return;
        }
        self.export.draft = Some(d)
    }
    fn pick_folder(&mut self, serial: u64, ctx: &egui::Context, dir: [Option<PathBuf>; 3]) {
        let l = self.ws.lang;
        let repaint = ctx.clone();
        match thread::Builder::new()
            .name("output-folder".into())
            .spawn(move || {
                let result = crate::layout::picker(dir)
                    .set_title(l.text("選擇資料夾", "Choose folder"))
                    .pick_folder();
                repaint.request_repaint();
                result
            }) {
            Ok(j) => self.export.folder = Some((serial, j)),
            Err(e) => self
                .ws
                .record_failure(msg!("無法選取資料夾 {e}", "Cannot select folder {e}")),
        }
    }
    fn recovery_form(&mut self, ctx: &egui::Context, esc: bool) {
        let l = self.ws.lang;
        let found = self.ws.output.found.front().unwrap();
        let v = &found.1;
        let mut later = false;
        let mut confirm = false;
        let deleting = self.export.delete;
        egui::Modal::new(Id::unique(("recovery", &found.0))).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 520.));
            if dialog_heading(
                ui,
                l.text("處理殘留暫存檔", "Review leftover temporary files"),
            ) {
                if deleting.is_some() {
                    self.export.delete = None;
                } else {
                    later = true;
                }
                return;
            }
            let safe = v.conflicts().is_empty();
            egui::ScrollArea::vertical()
                .id_salt(("remnants", deleting.is_some()))
                .max_height(form_height(ui))
                .show(ui, |ui| {
                    if let Some(role) = deleting {
                        if let Some(item) = v.remnants().iter().find(|i| Some(i.role) == role) {
                            path_summary(
                                ui,
                                l,
                                l.text("刪除此件…", "Delete this item…"),
                                &item.path,
                            );
                        } else {
                            ui.label(l.text("只刪除紀錄", "Delete only the record"));
                        }
                    }
                    path_summary(ui, l, l.text("目的檔案", "Destination file"), &found.0);
                    details::hint(ui, l.text(
                        "可另存暫存內容，或稍後再檢查。刪除前請核對完整性及衝突。",
                        "Save the temporary contents separately or check again later. Review integrity and conflicts before deleting.",
                    ));
                    ui.label(if v.published() {
                        l.text(
                            "已確認目標檔與本次輸出相符",
                            "Destination matches this output",
                        )
                    } else {
                        l.text(
                            "尚無法確認目標檔與本次輸出相符",
                            "Could not confirm a match",
                        )
                    });
                    if let Some(main) = v.target() {
                        ui.label(format!("{} B · {:?}", main.length, main.modified));
                    }
                    for conflict in v.conflicts() {
                        ui.label(format!(
                            "{} · {}",
                            l.text("衝突，停止處理", "Conflict. Actions blocked"),
                            source_text(conflict)
                        ));
                    }
                    for item in v.remnants() {
                        ui.separator();
                        ui.label(format!(
                            "{} · {} B · {:?} · {}",
                            role_name(l, item.role),
                            item.version.length,
                            item.version.modified,
                            if item.complete {
                                l.text("完整", "Complete")
                            } else {
                                l.text("不完整原始資料，未修復", "Incomplete raw data, no repairs")
                            }
                        ));
                        folder_text(ui, &item.path);
                        if safe && deleting.is_none() {
                            if ui
                                .button(l.text("原樣另存新檔", "Copy raw bytes to a new file"))
                                .clicked()
                            {
                                self.export.rescue = Some(item.role);
                                self.export.draft = Some(Draft::new(None, false))
                            }
                            if ui
                                .button(l.text("刪除此件…", "Delete this item…"))
                                .clicked()
                            {
                                self.export.delete = Some(Some(item.role))
                            }
                        }
                    }
                    if safe
                        && v.remnants().is_empty()
                        && deleting.is_none()
                        && ui.button(l.text("刪除紀錄…", "Delete record…")).clicked()
                    {
                        self.export.delete = Some(None)
                    }
                });
            if deleting.is_some() {
                if esc || ui.button(l.text("返回", "Back")).clicked() {
                    self.export.delete = None
                } else {
                    confirm = ui
                        .push_id("confirm-delete", |ui| {
                            ui.button(l.text("確認刪除", "Confirm deletion"))
                        })
                        .inner
                        .clicked()
                }
            } else {
                later = esc || ui.button(l.text("稍後處理", "Later")).clicked()
            }
        });
        if later {
            self.ws.output.found.pop_front();
            self.export.delete = None;
            self.export.rescue = None;
            self.export.draft = None
        }
        if confirm
            && !edit_dialog::repeated_confirmation(ctx)
            && !self.ime
            && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
            && let Some(role) = self.export.delete.take()
        {
            self.ws.recover(ActionRequest::Delete(role), ctx)
        }
    }
    pub(super) fn output_status(&self, ui: &mut egui::Ui, window: bool) {
        let Some(w) = self
            .ws
            .output
            .running
            .as_ref()
            .filter(|w| w.show_progress())
        else {
            return;
        };
        let l = self.ws.lang;
        let activity = w.activity();
        let state = match activity {
            Activity::Cancelling => Some(l.text("正在取消", "Cancelling")),
            Activity::Finalizing => Some(l.text(
                "正在完成輸出，等待結果",
                "Finalizing output. Waiting for result",
            )),
            _ => None,
        };
        if !window {
            if let Some(label) = state {
                ui.label(label);
            } else if matches!(activity, Activity::Cancellable) && !self.modal() {
                ui.push_id(("output-cancel", w.id(), self.gesture_epoch), |ui| {
                    if ui
                        .small_button(l.text("取消輸出工作", "Cancel output job"))
                        .clicked()
                    {
                        w.cancel()
                    }
                });
            }
            return;
        }
        if let Some(t) = self.ws.tabs.iter().find(|t| Some(t.id) == w.target()) {
            ui.label(t.source_label().get(l));
        }
        ui.label(source_text(&w.path));
        let p = w.monitor.lock().unwrap().progress;
        let label = state
            .unwrap_or_else(|| p.map_or(l.text("檢查中", "Checking"), |p| step(l, p.stage)));
        ui.label(format!(
            "{} · {:.1}s · {} B",
            label,
            w.elapsed().as_secs_f32(),
            p.map_or(0, |p| p.bytes)
        ));
        if let Some(p) = p
            && p.total > 0
        {
            ui.add(egui::ProgressBar::new(p.bytes as f32 / p.total as f32).show_percentage());
        }
    }
}
fn role_name(l: Lang, r: Role) -> &'static str {
    match r {
        Role::Output => l.text("輸出暫存", "Output candidate"),
        Role::Backup => l.text("備份", "Backup"),
        Role::Identification => l.text("識別紀錄", "Identification"),
        Role::PreviousBackup => l.text("舊備份", "Previous backup"),
        Role::PreviousIdentification => l.text("舊識別紀錄", "Previous identification"),
        Role::Original => l.text("原件", "Original"),
    }
}
#[cfg(test)]
impl Panel {
    pub(super) fn mapping(&mut self, offset: &str, fill: &str) {
        let d = self.draft.as_mut().unwrap();
        d.offset = offset.into();
        d.fill = fill.into();
    }
    pub(super) fn filename(&mut self, name: &str) {
        self.draft.as_mut().unwrap().name = name.into()
    }
    pub(super) fn choose(&mut self, p: PathBuf) {
        self.draft.as_mut().unwrap().dir = Some(p)
    }
}
#[cfg(test)]
impl Panel {
    pub(super) fn destination(&self) -> Option<PathBuf> {
        self.draft.as_ref()?.path()
    }
}
