use super::*;
use bineditor_tool_core::CLIPBOARD_LIMIT;

pub(crate) enum TransferInput {
    File(PathBuf, FormatChoice, Option<SourceInfo>),
    Text(String),
    Preview(Arc<TransferSource>, u64, EditMode, Option<u8>),
}
pub(crate) enum TransferReady {
    Source(Arc<TransferSource>),
    Plan(Box<TransferPlan>),
}

// Keep ownership of the selection on Linux. Never substitute a private
// clipboard when the system service rejects a request.
#[derive(Default)]
pub(super) struct Clipboard {
    #[cfg(not(test))]
    native: Option<arboard::Clipboard>,
    #[cfg(test)]
    text: Option<String>,
    #[cfg(test)]
    fail: bool,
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
            Ok(())
        }
    }
}
pub(crate) fn message(e: &Error) -> String {
    match e {
        Error::ResourceLimit {
            limit: CLIPBOARD_LIMIT,
            ..
        } => "超過 4 MiB，請縮小選區或使用匯入 / Over 4 MiB. Select less or import a file.".into(),
        Error::UndefinedBytes => "選區含未定義資料 / Cannot copy gaps".into(),
        Error::EmptySource => "來源沒有資料 / Empty source".into(),
        Error::InvalidPattern => "請輸入完整 HEX Byte / Expected complete HEX bytes".into(),
        Error::InvalidRange => "請選取有效位置或追加 / Select a valid position or append".into(),
        Error::FormatRequired => "請指定來源格式 / Choose the source format".into(),
        Error::OutOfBounds { requested, .. } => format!(
            "超出範圍 / Out of bounds 0x{:X}–0x{:X}",
            requested.start(),
            requested.end() - 1
        ),
        Error::Hex { .. } | Error::Conflict { .. } => format!("來源格式錯誤 / {e}"),
        Error::ResourceLimit { .. } | Error::Allocation { .. } => {
            format!("超過容量或記憶體不足 / {e}")
        }
        _ => localized_edit_error(e),
    }
}

impl Workspace {
    pub fn clipboard_text(&mut self) -> Option<String> {
        match self.clipboard.get() {
            Ok(text) => Some(text),
            Err(()) => {
                self.record_failure(
                    "剪貼簿沒有文字或讀取失敗 / No text or clipboard read failed".into(),
                );
                None
            }
        }
    }

    pub fn copy_target(&self) -> Option<EditTarget> {
        self.active_tab()
            .filter(|t| {
                !self.edit_blocked()
                    && !t.invalid
                    && t.error.is_none()
                    && !t.edit_busy
                    && t.position.selection.is_some()
            })
            .map(Self::target_of)
    }
    pub fn copy(&mut self, ctx: &egui::Context) {
        let Some(target) = self.copy_target() else {
            self.record_failure("無法複製，請確認選區 / Check selection before copying".into());
            return;
        };
        if !self.large_available() {
            self.record_failure(Self::busy_error().to_string());
            return;
        }
        let range = target.selection.unwrap().range();
        if range.len() > CLIPBOARD_LIMIT {
            self.record_failure(message(&Error::ResourceLimit {
                requested: range.len(),
                limit: CLIPBOARD_LIMIT,
            }));
            return;
        }
        let serial = self.next_id();
        let tab = self.active_tab_mut().unwrap();
        let Some(doc) = tab.doc.as_ref() else {
            // The visible reader temporarily owns the read-only document.
            self.pending_copy = Some(target);
            return;
        };
        let slot = Arc::new(Mutex::new(doc.copy_reader().or_else(|| tab.doc.take())));
        let worker = slot.clone();
        match task(ctx, "copy-hex", move |c| {
            let mut reader = worker.lock().unwrap();
            EditWorkResult::Copy(reader.as_mut().unwrap().copy_hex(range, c))
        }) {
            Ok(job) => {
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
                self.record_failure(format!("無法複製 / Cannot start copy: {e}"));
            }
        }
    }
    pub(super) fn finish_copy(
        &mut self,
        target: EditTarget,
        slot: Arc<Mutex<Option<Document>>>,
        result: Result<String, Error>,
        cancelled: bool,
    ) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == target.id) {
            if t.doc.is_none() {
                t.doc = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
            if let Err(e @ (Error::SourceChanged | Error::SourceCheck(_))) = &result {
                t.invalid = true;
                t.view = None;
                t.error = Some(message(e));
            }
        }
        drop(slot);
        match result {
            Err(Error::Cancelled) => self.success("已取消 / Cancelled"),
            Err(e) => self.record_failure(message(&e)),
            Ok(_) if cancelled || self.copy_target() != Some(target) => {
                self.success("已取消 / Cancelled")
            }
            Ok(text) => match self.clipboard.set(text) {
                Ok(()) => self.success("已複製 HEX / Copied HEX"),
                Err(()) => self.record_failure(
                    "剪貼簿寫入結果不明 / Clipboard write failed or outcome unknown".into(),
                ),
            },
        }
    }
    pub fn request_transfer(
        &mut self,
        target: EditTarget,
        input: TransferInput,
        ctx: &egui::Context,
    ) -> Result<u64, Error> {
        if !self.large_available() {
            return Err(Self::busy_error());
        }
        let snapshot = self
            .target_tab(target)?
            .doc
            .as_ref()
            .unwrap()
            .edit_snapshot()?;
        let serial = self.next_id();
        self.transfer_result = None;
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
                TransferInput::Text(text) => {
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
            kind: EditWorkKind::Transfer { target },
            job,
        });
        Ok(serial)
    }
    pub fn take_transfer(&mut self, serial: u64) -> Option<Result<TransferReady, Error>> {
        if self.transfer_result.as_ref().is_some_and(|r| r.0 == serial) {
            let (_, target, r) = self.transfer_result.take().unwrap();
            return Some(if self.target_valid(target) {
                r
            } else {
                Err(Error::StaleEdit)
            });
        }
        (self.edit_work_serial() != Some(serial)).then_some(Err(Error::Cancelled))
    }
    pub fn cancel_transfer(&mut self, serial: u64) {
        self.cancel_edit_serial(serial);
        if self.transfer_result.as_ref().is_some_and(|r| r.0 == serial) {
            self.transfer_result = None;
        }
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
        let placement = Placement::Transfer(target.selection, plan.preview().written);
        self.start_preparation(target, placement, true, ctx, move |c| {
            plan.confirm(evictions, allow_outside, c)
        })
    }
}

#[cfg(test)]
impl Workspace {
    pub(crate) fn test_clipboard(&mut self, text: Option<&str>, fail: bool) {
        if let Some(text) = text {
            self.clipboard.text = Some(text.into());
        }
        self.clipboard.fail = fail;
    }
}
