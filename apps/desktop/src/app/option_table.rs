//! Foreground owner. No covered page receives input while this window is alive.
pub(super) mod binary_panel;
mod forms;
mod history;
mod review_panel;
mod spreadsheet;
mod window;

use super::*;
use crate::workspace::{
    operation_id,
    option_table::{Done, File, Inspection, Job, Request, SaveResult},
};
use bineditor_tool_option_table::{self as opt, Table, edit::Edit};
use history::{Action, Change, History};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, PartialEq)]
enum Leave {
    New,
    Open,
    Close,
    Exit,
}
#[derive(Clone, Copy)]
enum Pick {
    Open,
    Spreadsheet,
    Save,
    Copy,
}

enum Work {
    Edit(Action),
    File(Request),
    CheckCopy,
}
enum Intent {
    Leave(Leave),
    Spreadsheet,
    Save(bool),
    Undo,
    Redo,
    Select(String),
    ReviewNavigate(String, Option<String>),
    Resolve(Vec<opt::review::Resolution>),
    ReviewAgain,
    Add,
    Remove,
    Inspect,
    Recheck,
    Copy,
    CheckCopy,
    ApplyBinary(binary_panel::Target),
    SuggestedLayout,
}

#[derive(Default)]
pub(super) struct Editor {
    table: Option<Arc<Table>>,
    bin_target: Option<binary_panel::Target>,
    bin_name: Option<String>,
    apply_request: Option<binary_panel::Target>,
    layout_editor: Option<binary_panel::LayoutForm>,
    spreadsheet: Option<spreadsheet::Panel>,
    file: File,
    history: History,
    document: u64,
    selected: Option<String>,
    forms: forms::Forms,
    stacked: bool,
    filter: String,
    // Only automatic field validation may leave the non-mutating filter live.
    filter_validation: bool,
    inline_submission: bool,
    // A temporary Help interruption must restore this document's filter once.
    filter_restore: bool,
    trial_restore: Option<Id>,
    // A failed validation returns the next input to its original draft.
    filter_failed: bool,
    matches: Vec<usize>,
    pending: usize,
    review: review_panel::Panel,
    message: Option<Message>,
    inspection: Option<Inspection>,
    copy_pending: Option<File>,
    picker: Option<(Pick, JoinHandle<Option<PathBuf>>)>,
    waiting: Option<Work>,
    job: Option<Job<opt::Result<Change>>>,
    checking_copy: bool,
    reopening: bool,
    after_edit: Option<Intent>,
    leave: Option<Leave>,
    after_save: Option<Leave>,
    warning_leave: Option<Leave>,
    close_after_work: Option<Leave>,
    closed: Option<Leave>,
    inspect: bool,
    // A help panel or layout switch must not submit a partially edited field.
    preserve: bool,
}

impl Editor {
    fn filter_id(&self) -> egui::Id {
        egui::Id::unique(("feature-filter", self.document))
    }

    fn filter_job(&self) -> bool {
        self.filter_validation
            && self.job.is_some()
            && self.close_after_work.is_none()
            && self.closed.is_none()
    }

    pub(super) fn active_job(&self) -> bool {
        self.job.is_some() || self.picker.is_some() || self.waiting.is_some()
    }
    fn dirty(&self) -> bool {
        self.table.is_some()
            && (self.forms.dirty()
                || self.file.pending().is_some()
                || (self.file.modified(self.history.revision())
                    && !self.history.matches_checkpoint()))
    }
    fn install(&mut self, table: Arc<Table>, file: File) {
        self.spreadsheet = None;
        self.document = operation_id();
        self.history = History::default();
        if file.saved().is_some() {
            self.history.checkpoint(table.clone());
        }
        self.file = file;
        self.filter.clear();
        self.filter_validation = false;
        self.inline_submission = false;
        self.filter_restore = false;
        self.trial_restore = None;
        self.filter_failed = false;
        self.selected = table.features.first().map(|f| f.id.clone());
        self.table = Some(table);
        self.forms = forms::Forms::default();
        self.review = review_panel::Panel::default();
        self.review.refresh(self.table.as_ref().unwrap());
        self.message = None;
        self.inspection = None;
        self.refresh();
    }
    fn refresh(&mut self) {
        let Some(table) = &self.table else { return };
        self.pending = table
            .reviews
            .iter()
            .filter(|r| r.status == opt::Status::Pending)
            .count();
        let filter = self.filter.trim().to_lowercase();
        self.matches.clear();
        self.matches
            .extend(table.features.iter().enumerate().filter_map(|(i, f)| {
                (filter.is_empty() || f.name.to_lowercase().contains(&filter)).then_some(i)
            }));
    }
    fn abort(&mut self) {
        self.filter_failed |= std::mem::take(&mut self.filter_validation);
        if self.filter_failed {
            self.filter_restore = false;
        }
        self.after_edit = None;
        self.after_save = None;
        self.close_after_work = None;
        if std::mem::take(&mut self.inline_submission) {
            self.forms.interrupt();
        }
        self.forms.failed();
    }
    fn stop(&mut self, message: Message) {
        self.abort();
        self.message = Some(message);
    }
    fn edit_failed(&mut self, error: opt::Error) {
        let message = edit_error(error.clone());
        if self.inline_submission && self.forms.reject(&error, message.clone()) {
            self.inline_submission = false;
            self.abort();
            // This diagnostic belongs to the rejected draft, not unrelated
            // work messages. It disappears with changed/restored content.
        } else {
            self.stop(message);
        }
    }
    fn start(&mut self, ws: &mut Workspace, ctx: &egui::Context, work: Work) {
        if !ws.table_ready() {
            if ws.queued.is_some() || ws.incumbent().is_none() {
                self.stop(msg!(
                    "請先完成背景的操作",
                    "Finish the background operation first"
                ));
            } else {
                self.waiting = Some(work);
                self.filter_restore |= self.filter_validation;
            }
            return;
        }
        self.message = None;
        self.checking_copy = matches!(work, Work::CheckCopy);
        self.reopening = matches!(&work, Work::File(Request::Reopen(_)));
        let result = match work {
            Work::File(request) => {
                ws.table_file(ctx, &self.file, self.copy_pending.as_ref(), request)
            }
            Work::CheckCopy => ws.table_file(
                ctx,
                self.copy_pending.as_ref().unwrap(),
                None,
                Request::Recheck,
            ),
            Work::Edit(action) => {
                let Some(mut cmd) = self.history.prepare(action) else {
                    return;
                };
                cmd.limit_shared(ws.option_retained);
                let table = self.table.clone().unwrap();
                ws.table_edit(ctx, move |cancel| cmd.run(&table, cancel))
            }
        };
        match result {
            Ok(job) => self.job = Some(job),
            Err(e) => self.stop(e),
        }
        ctx.request_repaint();
    }
    fn save(&mut self, ws: &mut Workspace, ctx: &egui::Context, path: Option<PathBuf>) {
        if let Some(table) = self.table.clone() {
            self.start(
                ws,
                ctx,
                Work::File(Request::Save(table, self.history.revision(), path)),
            );
        }
    }
    fn pick(&mut self, lang: Lang, ctx: &egui::Context, kind: Pick) {
        let dir = self
            .file
            .saved()
            .and_then(|(path, _)| path.parent().map(PathBuf::from));
        let template_recovery = self
            .inspection
            .as_ref()
            .and_then(|i| i.candidate.as_ref())
            .is_some_and(|c| matches!(c.preview(), opt::Document::Template(_)));
        let repaint = ctx.clone();
        match thread::Builder::new()
            .name("table-picker".into())
            .spawn(move || {
                let dialog = crate::layout::picker([dir]);
                let selected = match kind {
                    Pick::Open => dialog
                        .set_title(lang.text("開啟 Table", "Open Table"))
                        .pick_file(),
                    Pick::Spreadsheet => dialog
                        .set_title(lang.text("從試算表提取", "Extract from spreadsheet"))
                        .add_filter("XLSX / ODS", &["xlsx", "ods"])
                        .pick_file(),
                    Pick::Save => dialog
                        .set_title(lang.text("另存 Table", "Save Table As"))
                        .set_file_name("Table.bopt.json")
                        .save_file(),
                    Pick::Copy => dialog
                        .set_title(lang.text(
                            "另存完整副本至新名稱",
                            "Save a verified copy under a new name",
                        ))
                        .set_file_name(if template_recovery {
                            "Recovered.bopt-template.json"
                        } else {
                            "Recovered.bopt.json"
                        })
                        .save_file(),
                };
                repaint.request_repaint();
                selected
            }) {
            Ok(picker) => self.picker = Some((kind, picker)),
            Err(_) => self.stop(msg!("無法啟動選檔", "Cannot start file picker")),
        }
    }
    fn leave_now(&mut self, ws: &Workspace, ctx: &egui::Context, leave: Leave) {
        match leave {
            Leave::New => self.install(
                Arc::new(Table::new(ws.lang.text("未命名", "Untitled"))),
                File::default(),
            ),
            Leave::Open => self.pick(ws.lang, ctx, Pick::Open),
            Leave::Close | Leave::Exit => self.closed = Some(leave),
        }
    }
    fn dispatch(&mut self, ws: &mut Workspace, ctx: &egui::Context, intent: Intent) {
        match intent {
            Intent::Leave(action) if self.dirty() || self.copy_pending.is_some() => {
                self.leave = Some(action)
            }
            Intent::Leave(action) => self.leave_now(ws, ctx, action),
            Intent::Save(as_new) => {
                if as_new || self.file.pending().is_some() || self.file.saved().is_none() {
                    self.pick(ws.lang, ctx, Pick::Save);
                } else {
                    self.save(ws, ctx, None);
                }
            }
            Intent::Spreadsheet => self.pick(ws.lang, ctx, Pick::Spreadsheet),
            Intent::Undo => self.start(ws, ctx, Work::Edit(Action::Undo)),
            Intent::Redo => self.start(ws, ctx, Work::Edit(Action::Redo)),
            Intent::Select(id) => {
                if self.selected.as_ref() != Some(&id) {
                    self.review.refresh_trial();
                    self.selected = Some(id);
                }
            }
            Intent::ReviewNavigate(id, address) => {
                let table = self.table.as_ref().unwrap();
                if let Some(r) = table.reviews.iter().find(|r| r.id == id)
                    && let Some(f) = opt::review::feature_for(table, r)
                {
                    self.selected = Some(f.id.clone());
                    self.filter.clear();
                    self.review.refresh_trial();
                    self.review.focus_details();
                    self.forms.navigate(f, r, address);
                    self.refresh();
                }
            }
            Intent::Resolve(decisions) => {
                self.start(ws, ctx, Work::Edit(Action::Apply(Edit::Review(decisions))))
            }
            Intent::ReviewAgain => {
                self.message = Some(msg!(
                    "欄位已更新，請重新核對校對操作",
                    "Field updated. Review the decision again"
                ))
            }
            Intent::Add => self.forms.add_feature(self.table.as_ref().unwrap()),
            Intent::Remove => {
                if let Some(f) = self.table.as_ref().and_then(|t| {
                    t.features
                        .iter()
                        .find(|f| Some(&f.id) == self.selected.as_ref())
                }) {
                    self.forms.remove_feature(f);
                }
            }
            Intent::Inspect => self.inspect = true,
            Intent::Recheck => self.start(ws, ctx, Work::File(Request::Recheck)),
            Intent::Copy => self.pick(ws.lang, ctx, Pick::Copy),
            Intent::CheckCopy => self.start(ws, ctx, Work::CheckCopy),
            Intent::ApplyBinary(target) => self.apply_request = Some(target),
            Intent::SuggestedLayout => {
                if let Some(table) = &self.table {
                    self.layout_editor = Some(binary_panel::LayoutForm::new(table, &table.layouts));
                }
            }
        }
        ctx.request_repaint();
    }
    // A click on Save may also blur a field. Commit the field once and defer
    // the click or leave request until all pending edits have passed validation.
    fn submit(
        &mut self,
        ws: &mut Workspace,
        ctx: &egui::Context,
        edit: Option<Edit>,
        intent: Option<Intent>,
    ) {
        if matches!(intent, Some(Intent::Spreadsheet)) {
            self.dispatch(ws, ctx, Intent::Spreadsheet);
            return;
        }
        // A text event preceding a review click can create a draft later in
        // the same frame. Commit it normally, but never replay a decision
        // captured from the prior version.
        let intent = if matches!(
            intent,
            Some(Intent::Resolve(_) | Intent::ReviewNavigate(_, Some(_)))
        ) && (edit.is_some() || self.forms.dirty())
        {
            Some(Intent::ReviewAgain)
        } else {
            intent
        };
        // Compound edits require explicit completion. Asking whether to leave
        // must not apply one, split history, or discard redo. Save in the
        // leave prompt still validates and commits the draft before writing.
        if edit.is_none()
            && self.forms.busy()
            && let Some(Intent::Leave(action)) = &intent
        {
            self.dispatch(ws, ctx, Intent::Leave(*action));
            return;
        }
        if self.forms.rejection().is_some() && (intent.is_some() || edit.is_some()) {
            // An explicit action cannot bypass the unchanged invalid draft.
            // Reassert its error without creating another validation job.
            self.filter_failed = true;
            self.abort();
            return;
        }
        if self.forms.interrupted()
            && edit.is_none()
            && intent.is_some()
            && !matches!(intent, Some(Intent::Save(_)))
        {
            self.stop(msg!(
                "請先修正未完成的欄位",
                "Correct the unfinished field first"
            ));
            return;
        }
        let edit = edit.or_else(|| intent.as_ref().and_then(|_| self.forms.pending()));
        if edit.is_none() && self.forms.dirty() && intent.is_some() {
            self.stop(msg!(
                "請先修正未完成的欄位",
                "Correct the unfinished field first"
            ));
            return;
        }
        if let Some(e) = edit {
            self.inline_submission = self.forms.inline_submission(&e);
            self.filter_validation = intent.is_none()
                && !self.forms.busy()
                && ctx.memory(|m| m.has_focus(self.filter_id()));
            self.after_edit = intent;
            self.start(ws, ctx, Work::Edit(Action::Apply(e)));
        } else if let Some(action) = intent {
            self.dispatch(ws, ctx, action);
        }
    }
    fn poll(&mut self, ws: &mut Workspace, ctx: &egui::Context, panel: &mut binary_panel::Panel) {
        ctx.request_repaint_after(Duration::from_millis(60));
        if self.picker.as_ref().is_some_and(|(_, p)| p.is_finished()) {
            let (kind, picker) = self.picker.take().unwrap();
            match picker.join() {
                Err(_) => self.stop(msg!("選檔工作異常結束", "File picker failed")),
                Ok(None) => self.stop(msg!("已取消選檔", "File selection cancelled")),
                Ok(Some(path)) => match kind {
                    Pick::Open => self.start(
                        ws,
                        ctx,
                        Work::File(Request::Open(path, History::default().revision())),
                    ),
                    Pick::Spreadsheet => {
                        let mut panel = spreadsheet::Panel::default();
                        panel.open(ws, ctx, path);
                        self.spreadsheet = Some(panel);
                    }
                    Pick::Save => self.save(ws, ctx, Some(path)),
                    Pick::Copy => {
                        if let Some(c) = self.inspection.as_ref().and_then(|i| i.candidate.clone())
                        {
                            self.start(ws, ctx, Work::File(Request::Copy(c, path)));
                        }
                    }
                },
            }
            ctx.request_repaint();
        }
        if ws.table_ready()
            && let Some(work) = self.waiting.take()
        {
            self.start(ws, ctx, work);
        }
        let Some(result) = self.job.as_mut().and_then(|j| j.poll(ws)) else {
            return;
        };
        self.job = None;
        ctx.request_repaint();
        let reopening = std::mem::take(&mut self.reopening);
        match result {
            Err(e) => {
                if reopening && e != crate::workspace::option_table::stopped() {
                    panel.note_reopen_failed(self.file.owner());
                }
                self.stop(e)
            }
            Ok(Done::Edit(Err(e))) => self.edit_failed(e),
            Ok(Done::Edit(Ok(change))) => {
                self.filter_validation = false;
                self.inline_submission = false;
                if let Some(table) = self.history.commit(change) {
                    let current = self.table.as_ref().unwrap();
                    if table.features.len() > current.features.len() {
                        // Undoing a removal can reinsert the feature in the middle.
                        let added = table
                            .features
                            .iter()
                            .zip(&current.features)
                            .position(|(a, b)| a.id != b.id)
                            .unwrap_or(current.features.len());
                        self.selected = Some(table.features[added].id.clone());
                        self.filter.clear();
                    } else if !table
                        .features
                        .iter()
                        .any(|f| Some(&f.id) == self.selected.as_ref())
                    {
                        self.selected = table.features.first().map(|f| f.id.clone());
                    }
                    self.table = Some(Arc::from(table));
                    self.review.refresh(self.table.as_ref().unwrap());
                    self.refresh();
                }
                self.forms.applied();
                if let Some(intent) = self.after_edit.take() {
                    self.submit(ws, ctx, None, Some(intent));
                }
            }
            Ok(Done::Opened(table, file)) => {
                panel.note_file(&file, Some(&table));
                self.install(table, file);
            }
            Ok(Done::Saved(file, result, message)) => {
                let ok = result.confirmed();
                // The editor stays locked for the entire save. If publication
                // needs a recheck, retain that exact snapshot even if the user
                // edits again. Pending output always keeps the window dirty.
                if ok
                    || file
                        .pending()
                        .is_some_and(|(_, rev)| rev == self.history.revision())
                {
                    self.history.checkpoint(self.table.clone().unwrap());
                }
                self.file = file;
                panel.note_file(
                    &self.file,
                    if ok {
                        self.history.checkpoint_table()
                    } else {
                        None
                    },
                );
                if ok {
                    self.message = Some(message.clone());
                    if let Some(next) = self.close_after_work.take().or(self.after_save.take()) {
                        if result == SaveResult::SavedWithWarning {
                            self.warning_leave = Some(next);
                        } else {
                            ws.success(message);
                            self.leave_now(ws, ctx, next);
                        }
                    }
                } else {
                    self.stop(message);
                }
            }
            Ok(Done::Inspected(i)) => self.inspection = Some(i),
            Ok(Done::Copied(file, result, message)) => {
                self.copy_pending = file.pending().map(|_| file.clone());
                if result.confirmed() {
                    self.inspection = None;
                    self.message = Some(message);
                    // A verified recovery copy uses the same output result.
                    // Keep its warning visible even if exit was requested
                    // while that copy was being written.
                    if result == SaveResult::SavedWithWarning {
                        self.warning_leave = self.close_after_work.take();
                    }
                } else {
                    self.stop(message);
                }
            }
            Ok(Done::Checked(file, revision)) => {
                if self.checking_copy {
                    self.copy_pending = None;
                    self.inspection = None;
                } else {
                    self.file = file;
                    panel.note_file(&self.file, self.history.checkpoint_table());
                }
                self.message = Some(msg!(
                    "已唯讀核對第 {revision} 版",
                    "Verified revision {revision} without writing"
                ));
            }
        }
        if self.job.is_none()
            && self.picker.is_none()
            && self.waiting.is_none()
            && let Some(next) = self.close_after_work.take()
        {
            self.submit(ws, ctx, None, Some(Intent::Leave(next)));
        }
    }
}

fn edit_error(error: opt::Error) -> Message {
    match error {
        opt::Error::Cancelled => msg!("已取消，修改未套用", "Cancelled. No edits applied."),
        opt::Error::Limit("history") => msg!(
            "超過復原容量，請縮小修改範圍",
            "Undo limit exceeded. Make a smaller edit."
        ),
        opt::Error::Limit(_) => msg!(
            "超過 Table 容量，請縮小內容",
            "Table limit exceeded. Reduce the content."
        ),
        opt::Error::Invalid(key) => match key {
            "id" => msg!(
                "請輸入未使用的空間 ID，長度為 1 到 128 個 UTF-8 位元組",
                "Enter a unique space ID of 1 to 128 UTF-8 bytes"
            ),
            "features.name" | "options.name" | "fields.title" | "name" | "table" => {
                msg!("請輸入名稱", "Enter a name")
            }
            "segments.address" => msg!(
                "請輸入有效的十六進位位址",
                "Enter a valid hexadecimal address"
            ),
            "segments.space" | "spaces" => msg!(
                "請檢查位址空間和每址有效位數",
                "Check the address space and valid bits"
            ),
            "segments.source_bits" | "features.overlap" => msg!(
                "來源位元超出範圍或重複",
                "Source bits are out of range or overlap"
            ),
            "segments.target_bits" | "features.width" | "segments.width" => msg!(
                "請完整配對目的位元並檢查位寬",
                "Pair all target bits and check the width"
            ),
            "options.rule" => msg!("請檢查規則、進位及位寬", "Check the rule, radix and width"),
            "options.confirm" => msg!("請先確認模式", "Confirm the pattern first"),
            "options.overlap" => msg!("此規則與其他選項重疊", "The rule overlaps another option"),
            "reviews.candidate" | "reviews.confirm" => msg!(
                "無法直接確認，請先修正相關內容",
                "Cannot confirm this item. Correct the related fields first"
            ),
            "reviews.source" | "reviews.id" | "reviews.batch" => msg!(
                "校對項目已變更或不適用，請重新核對",
                "Review items changed or are not applicable. Check them again"
            ),
            "fields.source" => msg!(
                "此欄仍與來源批次相連，無法移除",
                "Cannot remove a field linked to a source batch"
            ),
            _ => msg!(
                "無法套用，請檢查欄位與相依項（{key}）",
                "Check fields and dependencies ({key})"
            ),
        },
        _ => msg!(
            "無法驗證 Table，修改未套用",
            "Table validation failed. Edits were not applied."
        ),
    }
}

#[cfg(test)]
impl Editor {
    // Distinguish the actual picker request from an earlier edit job.
    pub(super) fn awaiting_file_picker(&self) -> bool {
        self.picker.is_some()
    }

    // Supply the result of an OS file dialog to the normal asynchronous path.
    pub(super) fn selected_file(&mut self, save: bool, path: Option<PathBuf>) {
        self.picker = Some((
            if save { Pick::Save } else { Pick::Open },
            thread::spawn(move || path),
        ));
    }
}
