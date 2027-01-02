use super::*;
use bineditor_tool_core::{C_ARRAY_LIMIT, CLIPBOARD_LIMIT, encode_c_array};

// One foreground copy at a time. Keep its identity and stage across
// visible-reader handoffs and through the final clipboard result.
pub(super) struct ArrayCopy {
    target: EditTarget,
    revision: Option<u64>,
    external: [u64; 2],
    stage: ArrayStage,
}
#[derive(Clone)]
enum ArrayStage {
    Preparing,
    Preview(Arc<Vec<u8>>),
    Confirmed(Arc<Vec<u8>>),
}

impl Workspace {
    pub fn array_permission(&self) -> Result<EditTarget, Message> {
        if self.array_checking() {
            return Err(msg!("讀取中", "Pending"));
        }
        if !self.large_available() || self.field_clipboard_busy() {
            return Err(msg!("工作中", "Busy"));
        }
        let invalid = || msg!("請選取有效範圍", "Select a valid range");
        let view = self
            .comparison()
            .filter(|_| self.comparison_active())
            .map(|c| &c.view);
        let target = if let Some(v) = view {
            self.compare_copy_target_in(v, false)
        } else {
            self.copy_target()
        }
        .ok_or_else(invalid)?;
        let range = target.selection.ok_or_else(invalid)?.range();
        if range.is_empty()
            || range.start() < target.bounds.start()
            || range.end() > target.bounds.end()
        {
            return Err(invalid());
        }
        if range.len() > C_ARRAY_LIMIT {
            return Err(msg!(
                "超過 1 MiB，請改用匯出",
                "Over 1 MiB. Use export instead"
            ));
        }
        let count = if let Some(v) = view {
            self.compare_defined_for_view(v)
        } else {
            self.active_tab().and_then(Tab::selection_defined)
        };
        match count {
            Some(n) if n == range.len() => Ok(target),
            Some(_) => Err(msg!(
                "選區含空缺，請改用匯出",
                "Selection contains gaps. Use export instead"
            )),
            None => Err(msg!("正在確認有效資料量", "Checking selection coverage")),
        }
    }
    pub fn prepare_array(&mut self, ctx: &egui::Context) {
        let target = match self.array_permission() {
            Ok(t) => t,
            Err(e) => return self.report_copy_failure(e),
        };
        self.record_compare_copy_origin();
        self.array_copy = Some(ArrayCopy {
            target,
            revision: self.active_tab().map(|t| t.position.selection_revision()),
            external: self.array_external(),
            stage: ArrayStage::Preparing,
        });
        self.continue_copy(target, ctx);
    }
    fn array_external(&self) -> [u64; 2] {
        if let Some(c) = self.comparison().filter(|_| self.comparison_active()) {
            c.pair.ids.map(|id| {
                self.tabs
                    .iter()
                    .find(|t| t.id == id)
                    .map_or(0, |t| t.external_epoch)
            })
        } else {
            [self.active_tab().map_or(0, |t| t.external_epoch), 0]
        }
    }
    pub fn array_checking(&self) -> bool {
        if self.comparison_active() {
            self.compare_round_valid() && self.comparison_rechecking()
        } else {
            self.active_tab().is_some_and(|t| t.check != 0)
        }
    }
    pub fn array_current(&self) -> bool {
        self.array_copy.as_ref().is_none_or(|a| {
            a.external == self.array_external()
                && a.revision == self.active_tab().map(|t| t.position.selection_revision())
                && self.copy_target_for_publish() == Some(a.target)
        })
    }
    pub fn array_modal(&self) -> bool {
        self.array_copy
            .as_ref()
            .is_some_and(|a| !matches!(a.stage, ArrayStage::Confirmed(_)))
    }
    pub fn array_preview(&self) -> Option<(EditTarget, &[u8])> {
        let a = self.array_copy.as_ref()?;
        let ArrayStage::Preview(bytes) = &a.stage else {
            return None;
        };
        Some((a.target, bytes))
    }
    pub fn cancel_array(&mut self) {
        self.supersede_copy();
        self.array_copy = None;
        self.retire_compare_copy_origin();
    }
    pub fn confirm_array(&mut self, ctx: &egui::Context) {
        if self.array_preview().is_none() {
            return;
        }
        if !self.array_current() || self.array_permission().is_err() {
            self.cancel_array();
            self.report_copy_failure(msg!("請重新選取", "Select again"));
            return;
        }
        let Some(a) = self.array_copy.as_mut() else {
            return;
        };
        let ArrayStage::Preview(bytes) = &a.stage else {
            return;
        };
        a.stage = ArrayStage::Confirmed(bytes.clone());
        let target = a.target;
        self.continue_copy(target, ctx);
    }
    pub(super) fn retire_array(&mut self) {
        if !self.grid_copy_pending() && self.array_preview().is_none() {
            self.array_copy = None;
        }
    }
    pub(super) fn copy_label(&self) -> &'static str {
        if self.array_copy.is_some() {
            self.lang.text("複製為 C 陣列", "Copy as C array")
        } else {
            self.lang.text("複製 HEX", "Copy HEX")
        }
    }
}

pub(crate) enum TransferInput {
    File(PathBuf, FormatChoice, Option<SourceInfo>),
    Text(String),
    Clipboard,
    Preview(Arc<TransferSource>, u64, EditMode, Option<u8>),
}
pub(crate) enum TransferReady {
    Source(Arc<TransferSource>),
    Plan(Box<TransferPlan>),
}

impl TransferKind {
    fn from_file(file: Option<&SourceInfo>) -> Self {
        file.map_or(Self::Paste, |f| Self::Import(f.path().to_owned()))
    }
}

pub(crate) enum TransferOutcome {
    Ready(TransferReady),
    Failed(Message),
    Cancelled,
}

pub(crate) fn transfer_failure(path: Option<&Path>, error: &Error) -> Message {
    let reason = message(error);
    let Some(path) = path else { return reason };
    let source = source_text(path);
    msg!(
        lang,
        "匯入失敗 · {source} · {}",
        "Import failed · {source} · {}",
        reason.get(lang)
    )
}

// Keep ownership of the selection on Linux. Never substitute a private
// clipboard when the system service rejects a request.
#[derive(Default)]
pub(crate) struct Clipboard {
    #[cfg(not(test))]
    native: Option<arboard::Clipboard>,
    #[cfg(test)]
    text: Option<String>,
    #[cfg(test)]
    fail: bool,
    #[cfg(test)]
    writes: u64,
}
impl Clipboard {
    #[cfg(not(test))]
    fn native(&mut self) -> Result<&mut arboard::Clipboard, ()> {
        if self.native.is_none() {
            self.native = Some(arboard::Clipboard::new().map_err(|_| ())?);
        }
        Ok(self.native.as_mut().unwrap())
    }
    fn get(&mut self) -> Result<String, ()> {
        #[cfg(not(test))]
        {
            self.native()?.get_text().map_err(|_| ())
        }
        #[cfg(test)]
        {
            if self.fail {
                Err(())
            } else {
                self.text.clone().ok_or(())
            }
        }
    }
    fn set(&mut self, text: String) -> Result<(), ()> {
        #[cfg(not(test))]
        {
            self.native()?.set_text(text).map_err(|_| ())
        }
        #[cfg(test)]
        {
            if self.fail {
                return Err(());
            }
            self.text = Some(text);
            self.writes += 1;
            Ok(())
        }
    }
}
pub(crate) fn message(e: &Error) -> Message {
    match e {
        Error::ResourceLimit {
            limit: CLIPBOARD_LIMIT,
            ..
        } => msg!(
            "超過 4 MiB，請縮小選區或使用匯入",
            "Over 4 MiB. Select less or import a file."
        ),
        Error::UndefinedBytes => msg!("選區含未定義資料", "Cannot copy gaps"),
        Error::EmptySource => msg!("來源沒有資料", "Empty source"),
        Error::InvalidPattern => msg!("請輸入完整 HEX 位元組", "Expected complete HEX bytes"),
        Error::InvalidRange => msg!("請選取有效位置或追加", "Select a valid position or append"),
        Error::FormatRequired => msg!("請指定來源格式", "Choose the source format"),
        _ => Message::error(e),
    }
}

pub(super) const READ_FAILED: (&str, &str) = (
    "剪貼簿沒有文字或讀取失敗",
    "No text or clipboard read failed",
);
pub(super) const WRITE_FAILED: (&str, &str) = (
    "剪貼簿寫入結果不明",
    "Clipboard write failed or outcome unknown",
);

const CHECK_CHANGED: (&str, &str) = (
    "來源查驗失敗，請重新檢查並重載",
    "Source check failed. Check again and reload.",
);
const CHECK_STALE: (&str, &str) = ("校驗結果已失效", "Checksum result expired");
pub(super) enum FieldRequest {
    Checksum {
        key: (DocumentId, u64),
        text: String,
        valid: std::sync::Weak<bineditor_tool_core::ChecksumResult>,
        source: Option<Box<SourceInfo>>,
    },
    Read(egui::Id),
    Write(String),
    Cut(String),
}
type FieldResult = Result<Option<(egui::Id, String)>, (&'static str, &'static str)>;
pub(super) struct FieldWork {
    pub(super) job: Task<FieldResult>,
    checksum: Option<(DocumentId, u64)>,
    reading: bool,
    cut: bool,
}

impl Workspace {
    fn grid_copy_work(&self) -> Option<&EditWork> {
        self.edit_work.as_ref().filter(|w| {
            matches!(
                w.kind,
                EditWorkKind::Copy { .. } | EditWorkKind::Publish { .. }
            )
        })
    }

    pub fn grid_copy_pending(&self) -> bool {
        self.pending_copy.is_some() || self.grid_copy_work().is_some()
    }

    pub fn supersede_copy(&mut self) {
        self.paste_after_grid_copy = None;
        self.pending_copy = None;
        if let Some(w) = self.grid_copy_work() {
            w.job.cancel();
        }
    }

    pub fn field_clipboard_busy(&self) -> bool {
        self.field_work.is_some()
    }

    pub fn field_paste_waits_for_write(&self) -> bool {
        self.clipboard_write_failed
            || self.grid_copy_pending() && !self.field_clipboard_busy()
            || self.field_work.as_ref().is_some_and(|w| !w.reading)
            || matches!(
                self.field_pending,
                Some(FieldRequest::Write(_) | FieldRequest::Cut(_) | FieldRequest::Checksum { .. })
            )
    }

    pub fn report_field_busy(&mut self) {
        self.field_submit_blocked = true;
        self.unseen_transfer_failure(msg!(
            "剪貼簿有工作等候，請稍後再試",
            "Clipboard busy. Retry after it finishes."
        ));
    }

    pub fn read_field(&mut self, id: egui::Id, ctx: &egui::Context) -> bool {
        self.field_submit_blocked = true;
        if self.clipboard_write_failed {
            return false;
        }
        if self.field_pending.is_some() || self.paste_after_grid_copy.is_some() {
            self.report_field_busy();
            return false;
        }
        // A newer field write supersedes the grid copy and owns the queue.
        if self.field_work.is_none() && self.grid_copy_pending() {
            self.paste_after_grid_copy = Some(id);
            return true;
        }
        self.field_pending = Some(FieldRequest::Read(id));
        // Only collect a running read once per frame, after the widget
        // has consumed the previous result.
        if self.field_work.is_none() {
            self.poll_field(ctx);
        }
        self.field_work.is_some()
    }

    pub fn copy_checksum(&mut self, ctx: &egui::Context) {
        if self.field_clipboard_busy() || self.grid_copy_pending() || self.field_pending.is_some() {
            self.report_field_busy();
            return;
        }
        let Some(t) = self
            .active_tab()
            .filter(|t| t.search_ready() && !self.edit_blocked())
        else {
            return;
        };
        let Some(text) = t.calculator.text() else {
            return;
        };
        self.field_pending = Some(FieldRequest::Checksum {
            key: (t.id, t.core_id),
            text,
            valid: Arc::downgrade(t.calculator.result.as_ref().unwrap()),
            source: if t.storage == StorageKind::Paged {
                t.source.clone().map(Box::new)
            } else {
                None
            },
        });
        self.poll_field(ctx);
    }
    pub fn write_field(&mut self, text: String, ctx: &egui::Context) {
        if self.cut_queued() {
            self.report_queued_cut();
            return;
        }
        self.supersede_copy();
        if let Some(w) = &self.field_work
            && w.checksum.is_some()
        {
            w.job.cancel();
        }
        let cut = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Cut)));
        self.field_pending = Some(if cut {
            FieldRequest::Cut(text)
        } else {
            FieldRequest::Write(text)
        });
        self.poll_field(ctx);
    }

    pub fn cut_pending(&self) -> bool {
        self.field_work.as_ref().is_some_and(|w| w.cut) || self.cut_queued()
    }

    pub fn cut_queued(&self) -> bool {
        matches!(self.field_pending, Some(FieldRequest::Cut(_)))
    }

    pub fn report_queued_cut(&mut self) {
        self.unseen_transfer_failure(msg!(
            "剪下工作等候中，請稍後再試",
            "Cut queued. Retry after it finishes."
        ));
    }

    pub(super) fn cancel_field_work(&mut self) {
        // A Cut has already removed the selected text from the field.
        if !self.cut_queued() {
            self.field_pending = None;
        }
        if let Some(w) = &self.field_work {
            w.job.cancel();
        }
        self.field_paste = None;
    }

    pub fn field_read_pending(&self) -> bool {
        self.paste_after_grid_copy.is_some()
            || self.field_work.as_ref().is_some_and(|w| w.reading)
            || matches!(self.field_pending, Some(FieldRequest::Read(_)))
            || self.field_paste.is_some()
    }

    pub fn interrupts_field_paste(e: &egui::Event) -> bool {
        match e {
            egui::Event::Key {
                key, pressed: true, ..
            } => !matches!(
                key,
                egui::Key::Paste
                    | egui::Key::ControlLeft
                    | egui::Key::ControlRight
                    | egui::Key::ShiftLeft
                    | egui::Key::ShiftRight
            ),
            egui::Event::PointerButton { pressed: true, .. }
            | egui::Event::Ime(_)
            | egui::Event::Text(_)
            | egui::Event::Cut
            | egui::Event::Copy => true,
            _ => false,
        }
    }

    pub fn check_field_focus(&mut self, ctx: &egui::Context) {
        // A press that interrupts a paste must not submit the old value on release.
        self.field_submit_blocked = self.field_read_pending()
            || self.field_submit_blocked
                && (self.field_read_failed
                    || ctx.input(|i| {
                        i.pointer.any_released() || i.pointer.any_down() && !i.pointer.any_pressed()
                    }));
        self.field_read_failed = false;
        let interrupted = ctx.input(|i| {
            !i.focused
                || i.pointer.any_pressed()
                || i.events.iter().any(Self::interrupts_field_paste)
        });
        if interrupted || !ctx.egui_wants_keyboard_input() {
            self.cancel_field_paste();
        }
    }

    pub fn cancel_field_paste(&mut self) {
        self.paste_after_grid_copy = None;
        self.field_paste = None;
        if matches!(self.field_pending, Some(FieldRequest::Read(_))) {
            self.field_pending = None;
        }
        if let Some(w) = &self.field_work
            && w.reading
        {
            w.job.cancel();
        }
    }

    pub fn hold_field_paste(&mut self, id: egui::Id, text: String) {
        if let Some((owner, held)) = &mut self.field_paste
            && *owner == id
        {
            held.push_str(&text);
        } else {
            self.field_paste = Some((id, text));
        }
    }

    pub fn take_field_paste(&mut self, id: egui::Id) -> Option<String> {
        self.field_paste
            .take()
            .filter(|(owner, _)| *owner == id)
            .map(|(_, text)| text)
    }

    pub(super) fn poll_field(&mut self, ctx: &egui::Context) {
        if let Some(w) = &self.field_work
            && (!w.job.finished() || w.reading && self.field_paste.is_some())
        {
            return;
        }
        if let Some(w) = self.field_work.take() {
            let result = w.job.join.join();
            let failed = !matches!(result, Ok(Ok(_)));
            let queued_read = matches!(self.field_pending, Some(FieldRequest::Read(_)));
            self.field_read_failed = failed && (w.reading || queued_read);
            self.clipboard_write_failed = failed && !w.reading;
            if self.clipboard_write_failed && queued_read {
                // Never read the old clipboard after a failed Copy or Cut.
                self.field_pending = None;
            }
            match result {
                Ok(Ok(Some(paste))) if !w.job.signal.cancelled() => {
                    self.field_paste = Some(paste);
                    ctx.request_repaint();
                }
                Ok(Ok(_)) if w.checksum.is_some() && !w.job.signal.cancelled() => {
                    self.success(msg!("已複製校驗結果", "Checksum copied"))
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    if e == CHECK_CHANGED
                        && let Some((id, core)) = w.checksum
                        && self.tabs.iter().any(|t| t.id == id && t.core_id == core)
                    {
                        self.invalidate_search_source(id);
                    }
                    if e != CHECK_STALE || !w.job.signal.cancelled() {
                        self.unseen_transfer_failure(e.into());
                    }
                }
                Err(_) => {
                    self.unseen_transfer_failure(msg!("剪貼簿工作失敗", "Clipboard worker failed"))
                }
            }
        }
        let Some(request) = self.field_pending.take() else {
            return;
        };
        let clipboard = self.clipboard.clone();
        let checksum = match &request {
            FieldRequest::Checksum { key, .. } => Some(*key),
            _ => None,
        };
        let reading = matches!(request, FieldRequest::Read(_));
        let cut = matches!(request, FieldRequest::Cut(_));
        if !reading {
            self.clipboard_write_failed = false;
        }
        match task(ctx, "text-clipboard", move |c| {
            let mut clipboard = clipboard.lock().unwrap_or_else(|e| e.into_inner());
            match request {
                FieldRequest::Read(_) | FieldRequest::Write(_) if c.cancelled() => Ok(None),
                FieldRequest::Checksum {
                    text,
                    valid,
                    source,
                    ..
                } => {
                    if let Some(info) = source {
                        info.verify_snapshot().map_err(|_| CHECK_CHANGED)?;
                    }
                    // Only the live tab owns the result. Changing settings, editing
                    // or closing drops it even while this task waits for the lock.
                    if c.cancelled() || valid.upgrade().is_none() {
                        return Err(CHECK_STALE);
                    }
                    clipboard.set(text).map(|_| None).map_err(|_| WRITE_FAILED)
                }
                FieldRequest::Read(id) => {
                    let text = clipboard.get().map_err(|_| READ_FAILED)?;
                    drop(clipboard);
                    Ok(Some((id, text.replace("\r\n", "\n"))))
                }
                FieldRequest::Write(text) | FieldRequest::Cut(text) => {
                    clipboard.set(text).map(|_| None).map_err(|_| WRITE_FAILED)
                }
            }
        }) {
            Ok(job) => {
                self.field_work = Some(FieldWork {
                    job,
                    reading,
                    cut,
                    checksum,
                })
            }
            Err(e) => {
                self.clipboard_write_failed = !reading;
                self.unseen_transfer_failure(msg!(
                    "剪貼簿工作失敗：{e}",
                    "Clipboard worker failed: {e}"
                ));
                ctx.request_repaint();
            }
        }
    }

    pub fn copy_target(&self) -> Option<EditTarget> {
        if self.comparison_active() {
            return self.compare_copy_target(false);
        }
        self.active_tab()
            .filter(|t| {
                !self.edit_blocked()
                    && !t.invalid
                    && !t.checking_capacity()
                    && t.error.is_none()
                    && !t.edit_busy
                    && t.position.selection.is_some()
            })
            .map(Self::target_of)
    }
    pub fn copy(&mut self, ctx: &egui::Context) {
        // Use the same known-coverage permission as all comparison UI
        // entries, preserving a precise refusal for direct shortcuts.
        if self.comparison_active() {
            if !self.large_available() || self.field_work.is_some() {
                self.report_copy_failure(message(&Self::busy_error()));
                return;
            }
            let permission = self
                .comparison()
                .map(|c| self.compare_copy_permission(&c.view));
            if let Some(Err(e)) = permission {
                self.report_copy_failure(message(&e));
                return;
            }
        }
        let Some(target) = self.copy_target() else {
            self.report_copy_failure(msg!(
                "無法複製，請確認選區",
                "Check selection before copying"
            ));
            return;
        };
        if !self.large_available() || self.field_work.is_some() {
            self.report_copy_failure(Message::error(&Self::busy_error()));
            return;
        }
        let range = target.selection.unwrap().range();
        if range.len() > CLIPBOARD_LIMIT {
            self.report_copy_failure(message(&Error::ResourceLimit {
                requested: range.len(),
                limit: CLIPBOARD_LIMIT,
            }));
            return;
        }
        if self.array_modal() {
            return;
        }
        self.array_copy = None;
        self.record_compare_copy_origin();
        self.continue_copy(target, ctx);
    }
    pub(super) fn continue_copy(&mut self, target: EditTarget, ctx: &egui::Context) {
        let stage = self.array_copy.as_ref().map(|a| a.stage.clone());
        if matches!(stage, Some(ArrayStage::Preview(_))) {
            return;
        }
        let range = target.selection.unwrap().range();
        let serial = self.next_id();
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == target.id) else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else {
            // The visible reader temporarily owns the read-only document.
            self.pending_copy = Some((operation_id(), target));
            return;
        };
        // Confirmed encoding only needs the preview bytes.
        let reader = if matches!(stage, Some(ArrayStage::Confirmed(_))) {
            None
        } else {
            doc.copy_reader().or_else(|| tab.doc.take())
        };
        let slot = Arc::new(Mutex::new(reader));
        let worker = slot.clone();
        match task(ctx, "copy-selection", move |c| {
            if let Some(ArrayStage::Confirmed(bytes)) = &stage {
                return EditWorkResult::Copy(encode_c_array(bytes, c).map(CopyData::Text));
            }
            let mut reader = worker.lock().unwrap();
            let doc = reader.as_mut().unwrap();
            EditWorkResult::Copy(if stage.is_some() {
                doc.c_array_snapshot(range, c).map(CopyData::Snapshot)
            } else {
                doc.copy_hex(range, c).map(CopyData::Text)
            })
        }) {
            Ok(job) => {
                #[cfg(test)]
                {
                    self.copy_dispatches += 1;
                }
                tab.edit_busy = true;
                self.edit_work = Some(EditWork {
                    serial,
                    kind: EditWorkKind::Copy { target, slot },
                    job,
                });
            }
            Err(e) => {
                if tab.doc.is_none() {
                    tab.doc = slot.lock().unwrap().take();
                }
                self.array_copy = None;
                self.report_copy_failure(msg!("無法複製：{e}", "Cannot start copy: {e}"));
            }
        }
    }
    pub(super) fn finish_copy(
        &mut self,
        target: EditTarget,
        slot: Arc<Mutex<Option<Document>>>,
        result: Result<CopyData, Error>,
        signal: Arc<Signal>,
        ctx: &egui::Context,
    ) {
        if let Some(t) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == target.id && t.core_id == target.core && (!t.invalid || t.paused))
            && t.doc.is_none()
        {
            t.doc = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        drop(slot);
        // The Core can retain the primary read error or cancellation while
        // its final verification also proves the source invalid. Check the
        // returned Document, not merely the top-level Result variant.
        let source_invalid = self.tabs.iter().any(|t| {
            t.id == target.id
                && t.core_id == target.core
                && t.version == target.version
                && t.doc.as_ref().is_some_and(Document::source_invalid)
        });
        let text = match result {
            Err(Error::Cancelled) if !source_invalid => {
                return self.success(msg!("已取消", "Cancelled"));
            }
            Ok(_) if source_invalid => return self.copy_failure(target, Error::SourceChanged),
            Err(e) => return self.copy_failure(target, e),
            Ok(_)
                if signal.cancelled()
                    || !self.array_current()
                    || if self.comparison_copy.is_some() {
                        self.copy_target_for_publish() != Some(target)
                    } else {
                        self.copy_target() != Some(target)
                    } =>
            {
                return self.success(msg!("已取消", "Cancelled"));
            }
            Ok(CopyData::Snapshot(bytes)) => {
                if let Some(a) = &mut self.array_copy {
                    a.stage = ArrayStage::Preview(Arc::new(bytes));
                    ctx.request_repaint();
                }
                return;
            }
            Ok(CopyData::Text(text)) => text,
        };
        let snapshot = match self.array_copy.as_ref().map(|a| &a.stage) {
            Some(ArrayStage::Confirmed(bytes)) => Some(bytes.clone()),
            Some(_) => return self.copy_failure(target, Error::StaleEdit),
            None => None,
        };
        // The encoded result may have waited for a frame. Recheck paged
        // sources after acceptance, immediately before the OS handoff.
        let tab = self.tabs.iter().find(|t| t.id == target.id).unwrap();
        let source = (tab.permission == Permission::CapacityReadOnly).then(|| {
            (
                tab.source.clone().unwrap(),
                tab.storage == StorageKind::Paged,
            )
        });
        let clipboard = self.clipboard.clone();
        if let Ok(mut p) = signal.progress.lock() {
            *p = None;
        }
        let job = task_with_signal(ctx, "publish-selection", signal, move |c| {
            let result = (|| {
                let mut clipboard = clipboard.lock().unwrap_or_else(|e| e.into_inner());
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                if let Some((source, paged)) = source {
                    if paged {
                        let range = target.selection.unwrap().range();
                        if let Some(bytes) = snapshot {
                            source.verify_c_copy(range, &bytes, c)?;
                        } else {
                            source.verify_hex_copy(range, &text, c)?;
                        }
                    } else {
                        source.verify_snapshot()?;
                    }
                }
                if c.cancelled() {
                    return Err(Error::Cancelled);
                }
                clipboard.set(text).map_err(|_| Error::Io {
                    operation: "publish clipboard",
                    source: std::io::Error::other("clipboard unavailable"),
                })
            })();
            EditWorkResult::Published(result)
        });
        match job {
            Ok(job) => {
                self.tabs
                    .iter_mut()
                    .find(|t| t.id == target.id)
                    .unwrap()
                    .edit_busy = true;
                self.edit_work = Some(EditWork {
                    serial: self.next_id(),
                    kind: EditWorkKind::Publish { target },
                    job,
                });
            }
            Err(e) => self.report_copy_failure(msg!("無法複製：{e}", "Cannot start copy: {e}")),
        }
    }

    pub(super) fn copy_failure(&mut self, target: EditTarget, e: Error) {
        let source_invalid = self.tabs.iter().any(|t| {
            t.id == target.id
                && t.core_id == target.core
                && t.version == target.version
                && (matches!(e, Error::SourceChanged | Error::SourceCheck(_))
                    || t.doc.as_ref().is_some_and(Document::source_invalid))
        });
        let reason = if source_invalid && !matches!(e, Error::SourceChanged | Error::SourceCheck(_))
        {
            msg!(
                lang,
                "{} · 來源失效，請重新檢查並重載",
                "{} · Source invalid. Check again and reload.",
                lang.error(&e)
            )
        } else {
            message(&e)
        };
        if source_invalid {
            self.promote_read(target.id);
            let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
            t.invalidate();
            t.error = Some(ReadFailure::Reported(reason.clone()));
        }
        self.report_copy_failure(self.target_failure(target, reason));
    }

    pub(crate) fn report_copy_failure(&mut self, error: Message) {
        // A newer field write can supersede a grid job before its error arrives.
        if !self.field_clipboard_busy() {
            self.clipboard_write_failed = true;
        }
        self.unseen_transfer_failure(error);
    }

    pub fn request_transfer(
        &mut self,
        target: EditTarget,
        input: TransferInput,
        ctx: &egui::Context,
    ) -> Result<u64, Error> {
        let paste = matches!(input, TransferInput::Clipboard | TransferInput::Text(_));
        let kind = match &input {
            TransferInput::File(path, ..) => TransferKind::Import(path.clone()),
            TransferInput::Preview(source, ..) => TransferKind::from_file(source.file()),
            _ => TransferKind::Paste,
        };
        // The previous write failed after input dispatch. Keep that error
        // and discard both a dependent read and any pre-sampled payload.
        if paste && self.clipboard_write_failed {
            return Err(Error::Cancelled);
        }
        if !self.large_available() || (paste && self.field_work.is_some()) {
            return Err(Self::busy_error());
        }
        let snapshot = self
            .target_tab(target)?
            .doc
            .as_ref()
            .unwrap()
            .edit_snapshot()?;
        let serial = self.next_id();
        if let Some((_, _, result)) = self.transfer_result.take() {
            self.report_discarded_transfer(result);
        }
        let clipboard = self.clipboard.clone();
        let job = task(ctx, "transfer-preview", move |c| {
            EditWorkResult::Transfer(match input {
                TransferInput::File(path, format, expected) => {
                    TransferSource::open(path, format, c).and_then(|s| {
                        if expected.is_some_and(|x| !x.same_snapshot(s.file().unwrap())) {
                            return Err(Error::SourceChanged);
                        }
                        Ok(TransferReady::Source(Arc::new(s)))
                    })
                }
                TransferInput::Clipboard | TransferInput::Text(_) => {
                    let text = if let TransferInput::Text(text) = input {
                        text
                    } else {
                        let mut clipboard = clipboard.lock().unwrap_or_else(|e| e.into_inner());
                        if c.cancelled() {
                            return EditWorkResult::Transfer(Err(Error::Cancelled));
                        }
                        let Ok(text) = clipboard.get() else {
                            return EditWorkResult::ClipboardReadFailed;
                        };
                        text
                    };
                    TransferSource::paste(&text, c).map(|s| TransferReady::Source(Arc::new(s)))
                }
                TransferInput::Preview(src, start, mode, fill) => snapshot
                    .plan_transfer(
                        &src,
                        start,
                        mode,
                        fill,
                        target.selection.map(|s| s.range()),
                        c,
                    )
                    .map(|p| TransferReady::Plan(Box::new(p))),
            })
        })
        .map_err(|e| Error::Io {
            operation: "start preview",
            source: e,
        })?;
        self.active_tab_mut().unwrap().edit_busy = true;
        self.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Transfer { target, kind },
            job,
        });
        Ok(serial)
    }
    pub fn take_transfer(&mut self, serial: u64) -> Option<TransferOutcome> {
        if self.transfer_result.as_ref().is_some_and(|r| r.0 == serial) {
            let (_, target, r) = self.transfer_result.take().unwrap();
            return Some(match r {
                TransferOutcome::Ready(_) if !self.target_valid(target) => {
                    TransferOutcome::Failed(message(&Error::StaleEdit))
                }
                other => other,
            });
        }
        (self.edit_work_serial() != Some(serial)).then_some(TransferOutcome::Cancelled)
    }
    pub fn cancel_transfer(&mut self, serial: u64) {
        self.cancel_edit_serial(serial);
        if self.transfer_result.as_ref().is_some_and(|r| r.0 == serial) {
            let (_, _, result) = self.transfer_result.take().unwrap();
            self.report_discarded_transfer(result);
        }
    }
    pub(super) fn report_discarded_transfer(&mut self, result: TransferOutcome) {
        if let TransferOutcome::Failed(error) = result {
            self.unseen_transfer_failure(error);
        }
    }
    pub(super) fn clear_exit_report(&mut self) {
        self.exit_failure = None;
        for event in &mut self.unseen_transfer_errors {
            event.exit = None
        }
    }

    // Registration is independent of the surface that first displays a failure.
    fn register_failure(&mut self, message: Message, status: Option<Offsets>) -> u64 {
        let id = operation_id();
        let exit = (!self.picker_exit_pending && self.exit_pending())
            .then(|| Self::append_failure(&mut self.exit_failure, &message));
        self.unseen_transfer_errors.push(UnseenTransferError {
            id,
            message,
            status,
            exit,
            seen: Vec::new(),
            tab_seen: Vec::new(),
        });
        id
    }
    pub(super) fn global_failure(&mut self, error: Message) -> Offsets {
        let status = self.append_status_error(&error);
        self.register_failure(error, Some(status.clone()));
        status
    }
    pub fn unseen_transfer_failure(&mut self, error: Message) {
        self.global_failure(error);
    }
    pub(crate) fn read_failed(&mut self, id: DocumentId, reason: Message, global: bool) {
        self.promote_read(id);
        let t = self.tabs.iter().find(|t| t.id == id).unwrap();
        let source = t.source_label();
        let message = msg!(
            lang,
            "{} · {}",
            "{} · {}",
            source.get(lang),
            reason.get(lang)
        );
        let event = self.register_failure(message, None);
        let t = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
        if t.format == Format::Binary && !t.doc.as_ref().is_some_and(Document::can_edit) {
            // Any verified source failure retires the Option layout, even
            // when a later ordinary viewport retry clears the read error.
            t.option_layout_epoch = operation_id();
        }
        t.error = Some(ReadFailure::Failed(event, reason));
        if global {
            self.promote_event(event)
        }
    }
    pub(super) fn promote_read(&mut self, id: DocumentId) {
        if let Some(event) = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .and_then(Tab::read_event)
        {
            self.promote_event(event)
        }
    }
    pub(super) fn promote_event(&mut self, id: u64) {
        if let Some(event) = self
            .unseen_transfer_errors
            .iter_mut()
            .find(|e| e.id == id && e.status.is_none())
        {
            self.failure_revision = operation_id();
            event.status = Some(Self::append_failure(&mut self.failure, &event.message));
        }
    }
    pub fn tab_presented(&mut self, id: u64, len: usize, visible: std::ops::Range<usize>) {
        self.unseen_transfer_errors.retain_mut(|e| {
            e.id != id || !UnseenTransferError::cover(&mut e.tab_seen, &visible, &(0..len))
        });
    }
    pub fn status_presented(&mut self, visible: std::ops::Range<usize>) {
        self.unseen_transfer_errors
            .retain_mut(|e| !e.presented(&visible, false, self.lang));
    }
    pub fn exit_errors_presented(&mut self, visible: std::ops::Range<usize>) {
        // Keep the current exit report for final acknowledgement after Discard.
        self.unseen_transfer_errors
            .retain_mut(|e| !e.presented(&visible, true, self.lang));
    }
    pub fn transfer_error_presented(&mut self) {
        if let Some(range) = self.pending_transfer_error.take() {
            self.status_presented(range.get(self.lang).clone());
        }
    }
    pub fn dismiss_failures(&mut self) {
        self.output.completed = None;
        self.pending_transfer_error = None;
        self.failure = None;
        self.unseen_transfer_errors.retain(|e| e.status.is_none());
    }
    pub fn same_file(&self, file: Option<&SourceInfo>) -> bool {
        self.active_tab()
            .and_then(|t| t.source.as_ref())
            .zip(file)
            .is_some_and(|(a, b)| a.identity() == b.identity())
    }
    pub fn transfer_evictions(&self, plan: &TransferPlan) -> Result<usize, Error> {
        plan.evictions(&self.history)
    }
    pub fn submit_transfer(
        &mut self,
        target: EditTarget,
        plan: TransferPlan,
        evictions: usize,
        allow_outside: bool,
        allow_same_file: bool,
        ctx: &egui::Context,
    ) -> Result<(), Error> {
        let t = self.target_tab(target)?;
        if !plan.matches(t.doc.as_ref().unwrap(), target.selection.map(|s| s.range()))
            || self.transfer_evictions(&plan)? != evictions
        {
            return Err(Error::StaleEdit);
        }
        if (plan.preview().outside > 0 && !allow_outside)
            || (self.same_file(plan.file()) && !allow_same_file)
        {
            return Err(Error::EditUnavailable);
        }
        let placement = Placement::Transfer(
            target.selection,
            plan.preview().written,
            TransferKind::from_file(plan.file()),
        );
        self.start_preparation(target, placement, true, ctx, move |c| {
            plan.confirm(evictions, allow_outside, c)
        })
    }
}

#[cfg(test)]
impl Workspace {
    pub(crate) fn field_finished_for_test(&self) -> bool {
        self.field_work.as_ref().is_some_and(|w| w.job.finished())
    }
    pub(crate) fn clipboard_for_test(&self) -> Arc<Mutex<Clipboard>> {
        self.clipboard.clone()
    }
    pub(crate) fn clipboard_writes_for_test(&self) -> u64 {
        self.clipboard.lock().unwrap().writes
    }
    pub(crate) fn clipboard_dispatches_for_test(&self) -> u64 {
        self.copy_dispatches
    }
    pub(crate) fn clipboard_text(&self) -> Option<String> {
        self.clipboard.lock().unwrap().text.clone()
    }
    pub(crate) fn test_clipboard(&mut self, text: Option<&str>, fail: bool) {
        let mut clipboard = self.clipboard.lock().unwrap();
        if let Some(text) = text {
            clipboard.text = Some(text.into());
        }
        clipboard.fail = fail;
    }
}
