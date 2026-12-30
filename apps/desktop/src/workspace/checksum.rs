use super::*;
use bineditor_tool_core::{Checksum, ChecksumResult, SearchFailure};

#[derive(Default)]
pub(crate) struct Calculator {
    pub method: Checksum,
    pub fixed: bool,
    range: Option<ByteRange>,
    pub generation: u64,
    pub result: Option<Arc<ChecksumResult>>,
    pub status: Message,
}

impl Calculator {
    pub fn reset(&mut self) {
        self.result = None;
        self.generation = operation_id();
        self.status = Message::default();
    }
    pub(super) fn invalidate(&mut self) {
        self.reset();
        self.range = None;
    }
    pub fn select(&mut self, range: Option<ByteRange>) {
        self.reset();
        self.fixed = range.is_some();
        self.range = range;
    }
    pub fn text(&self) -> Option<String> {
        let value = self.result.as_ref()?.value?;
        let digits = match self.method {
            Checksum::Sum8 => 2,
            Checksum::Modbus | Checksum::Sum16 => 4,
            _ => 8,
        };
        Some(format!("0x{value:0digits$X}"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub id: DocumentId,
    core: u64,
    version: u64,
    generation: u64,
    method: Checksum,
    fixed: bool,
    range: ByteRange,
}
impl Tab {
    pub fn checksum_range(&self) -> Option<ByteRange> {
        if self.calculator.fixed {
            self.calculator.range
        } else {
            Some(self.position.bounds)
        }
    }
    pub fn checksum_request(&self) -> Option<Request> {
        if self.invalid {
            return None;
        }
        Some(Request {
            id: self.id,
            core: self.core_id,
            version: self.version,
            generation: self.calculator.generation,
            method: self.calculator.method,
            fixed: self.calculator.fixed,
            range: self.checksum_range()?,
        })
    }
}
pub(super) struct Running {
    pub request: Request,
    pub job: Task<Result<ChecksumResult, SearchFailure>>,
}
impl Waiting {
    pub fn checksum_id(&self) -> Option<DocumentId> {
        if let Action::Checksum(q) = self.action {
            Some(q.id)
        } else {
            None
        }
    }
    pub(super) fn scan_id(&self) -> Option<DocumentId> {
        self.checksum_id().or_else(|| self.search_id())
    }
}
impl Workspace {
    pub fn calculating(&self, id: DocumentId) -> bool {
        self.calculation
            .as_ref()
            .is_some_and(|w| w.request.id == id)
    }
    pub fn submit_checksum(&mut self, mut q: Request, replace: Option<u64>, ctx: &egui::Context) {
        if self.edit_blocked()
            || self.calculating(q.id)
            || self.comparison_active()
            || self
                .active_tab()
                .is_none_or(|t| t.checksum_request() != Some(q) || !t.search_ready())
            || self.queued.as_ref().and_then(Waiting::checksum_id) == Some(q.id)
            || self.waiting_full()
            || replace.is_some() && (self.incumbent() != replace || !self.can_replace())
        {
            return;
        }
        let lang = self.lang;
        let t = self.active_tab_mut().unwrap();
        t.calculator.reset();
        q.generation = t.calculator.generation;
        let path = t.path.clone().unwrap_or_else(|| t.name().get(lang).into());
        if self.open_incumbent() {
            self.queued = Some(Waiting {
                serial: operation_id(),
                path,
                action: Action::Checksum(q),
            });
            if replace.is_some() {
                self.cancel_incumbent();
            }
        } else {
            self.start_checksum(q, ctx);
        }
    }
    pub(super) fn checksum_waits_for_check(&self) -> bool {
        self.queued
            .as_ref()
            .and_then(Waiting::checksum_id)
            .is_some_and(|id| {
                self.tabs
                    .iter()
                    .any(|t| t.id == id && t.checking_capacity())
            })
    }
    pub(super) fn start_checksum(&mut self, q: Request, ctx: &egui::Context) {
        let Some(t) = self
            .tabs
            .iter_mut()
            .find(|t| t.checksum_request() == Some(q) && t.search_ready())
        else {
            return;
        };
        let source = t
            .read_source
            .clone()
            .or_else(|| t.doc.as_ref().map(Document::search_source));
        let Some(source) = source else {
            t.calculator.status = msg!("來源未就緒，請重試", "Source not ready. Retry.");
            return;
        };
        match task(ctx, "checksum", move |c| {
            source.checksum(q.range, q.method, c)
        }) {
            Ok(job) => {
                t.search_busy = true;
                self.calculation = Some(Running { request: q, job });
            }
            Err(e) => self
                .unseen_transfer_failure(msg!("無法開始校驗：{e}", "Cannot start checksum: {e}")),
        }
    }
    pub(super) fn collect_checksum(&mut self) {
        if let Some(Waiting {
            action: Action::Checksum(q),
            ..
        }) = &self.queued
            && !self.tabs.iter().any(|t| t.checksum_request() == Some(*q))
        {
            self.queued = None;
        }
        let Some(w) = &self.calculation else { return };
        let q = w.request;
        let t = self.tabs.iter().find(|t| t.id == q.id);
        if t.is_none_or(|t| t.checksum_request() != Some(q)) {
            w.job.cancel();
        }
        if !w.job.finished() || t.is_some_and(Tab::checking_capacity) {
            return;
        }
        let job = self.calculation.take().unwrap().job;
        let cancelled = job.signal.cancelled();
        let result = job.join.join();
        let Some(t) = self
            .tabs
            .iter_mut()
            .find(|t| t.id == q.id && t.core_id == q.core)
        else {
            return;
        };
        t.search_busy = false;
        let valid = t.checksum_request() == Some(q);
        let label = t.source_label();
        match result {
            Ok(Ok(r)) if valid && !cancelled => t.calculator.result = Some(Arc::new(r)),
            Ok(Ok(_))
            | Ok(Err(SearchFailure {
                error: Error::Cancelled,
                verification: None,
            })) => {
                if valid {
                    t.calculator.status = msg!("已取消校驗", "Checksum cancelled");
                }
            }
            Ok(Err(SearchFailure {
                error,
                verification,
            })) => {
                if matches!(error, Error::SourceChanged | Error::SourceCheck(_))
                    || verification.is_some()
                {
                    self.invalidate_search_source(q.id);
                }
                for e in std::iter::once(error).chain(verification) {
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "{} · 校驗失敗：{}",
                        "{} · Checksum failed: {}",
                        label.get(lang),
                        lang.error(&e)
                    ));
                }
            }
            Err(_) => self.unseen_transfer_failure(msg!(
                "校驗工作異常結束",
                "Checksum worker ended unexpectedly"
            )),
        }
    }
}
