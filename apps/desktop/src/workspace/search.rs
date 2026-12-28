use super::*;
use bineditor_tool_core::{SearchFailure, SearchRequest, SearchResult, SearchSource};

#[derive(Default)]
pub(crate) struct Search {
    pub text: String,
    pub fixed: Option<ByteRange>,
    pub stale: bool,
    pub hit: Option<ByteRange>,
    pub list: Option<List>,
    pub status: Message,
    generation: u64,
    intent: u64,
    selection: Option<Selection>,
    scroll: Option<(u64, f32)>,
}
pub(crate) struct List {
    pub id: u64,
    pub offset: u64,
    pub total: u64,
    pub starts: Vec<u64>,
    pub length: u64,
}
impl Search {
    pub fn control_key(&self) -> (u64, u64) {
        (self.generation, self.intent)
    }
    pub fn changed(&mut self) {
        self.generation = operation_id();
        self.hit = None;
        self.list = None;
        self.status = Message::default();
    }
    pub(super) fn edited(&mut self) {
        self.changed();
        self.stale = self.fixed.is_some();
        self.status = msg!("資料已變更，請重新搜尋", "Data changed. Search again.");
    }
    pub fn reset_step(&mut self) {
        self.hit = None;
        self.interrupt();
    }
    pub fn interrupt(&mut self) {
        self.intent = operation_id()
    }
}

impl Tab {
    fn observe_position(&mut self) {
        let s = &mut self.search;
        let scroll = (self.position.top, self.position.horizontal);
        if self.position.selection != s.selection {
            s.hit = None;
            s.selection = self.position.selection;
            s.interrupt();
        }
        if s.scroll != Some(scroll) {
            s.scroll = Some(scroll);
            s.interrupt();
        }
    }
    pub fn locate(&mut self, range: ByteRange) {
        self.search.interrupt();
        self.show_match(range);
    }
    fn show_match(&mut self, range: ByteRange) {
        self.position.choose_selection(
            Selection {
                anchor: range.end() - 1,
                cursor: range.start(),
            },
            self.visible_rows,
        );
        self.position.reveal_column = true;
        self.tail_stop = false;
        self.outside_input_blocked = false;
        self.hex_input = true;
        // A worker may finish while a second step awaits confirmation.
        // Remember its own motion without retiring the user's pending intent.
        self.search.selection = self.position.selection;
        self.search.scroll = Some((self.position.top, self.position.horizontal));
        self.search.hit = Some(range);
        self.search.status = msg!("找到 · 0x{:X}", "Match · 0x{:X}", range.start());
    }
    pub fn match_column_revealed(&mut self) {
        if self.search.hit.is_some() && self.search.selection == self.position.selection {
            self.search.scroll = Some((self.position.top, self.position.horizontal));
        }
    }
    pub fn step_request(&mut self, back: bool) -> Option<SearchRequest> {
        self.observe_position();
        let s = &mut self.search;
        let p = if let Some(hit) = s.hit {
            if back {
                hit.start().checked_sub(1)
            } else {
                hit.start().checked_add(1)
            }
        } else if let Some(r) = s.fixed {
            Some(if back { r.end() - 1 } else { r.start() })
        } else {
            Some(self.position.selection.map_or(0, |v| v.cursor))
        };
        if p.is_none() {
            s.status = end_message(back)
        }
        p.map(|v| {
            if back {
                SearchRequest::Previous(v)
            } else {
                SearchRequest::Next(v)
            }
        })
    }
}
fn end_message(back: bool) -> Message {
    if back {
        msg!("沒有上一筆", "No previous match")
    } else {
        msg!("沒有下一筆", "No next match")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Query {
    pub id: DocumentId,
    core: u64,
    version: u64,
    generation: u64,
    intent: u64,
    range: ByteRange,
    request: SearchRequest,
    offset: u64,
    page_of: Option<u64>,
}
impl Query {
    fn source_valid(&self, t: &Tab) -> bool {
        !t.invalid && self.id == t.id && self.core == t.core_id && self.version == t.version
    }
    fn valid(&self, t: &Tab) -> bool {
        self.source_valid(t)
            && self.generation == t.search.generation
            && self
                .page_of
                .is_none_or(|id| t.search.list.as_ref().is_some_and(|l| l.id == id))
            && !t.search.stale
            && self.range == t.search.fixed.unwrap_or(t.position.bounds)
    }
}
pub(super) struct Running {
    pub(super) query: Query,
    pub(super) job: Task<Result<SearchResult, SearchFailure>>,
}
pub(crate) struct Waiting {
    pub serial: u64,
    pub path: PathBuf,
    pub(super) action: Action,
}
pub(super) enum Action {
    Open(OpenRequest),
    Search(Query),
}
impl Waiting {
    pub(super) fn open(r: OpenRequest) -> Self {
        Self {
            serial: r.serial,
            path: r.path.clone(),
            action: Action::Open(r),
        }
    }
    pub fn search_id(&self) -> Option<DocumentId> {
        match self.action {
            Action::Search(q) => Some(q.id),
            _ => None,
        }
    }
}
impl Workspace {
    pub fn waiting_label(&self, r: &Waiting, full: bool) -> String {
        if let Some(id) = r.search_id()
            && let Some(t) = self.tabs.iter().find(|t| t.id == id)
        {
            let source = if !full && let Some(p) = &t.path {
                self.work_path(p)
            } else {
                self.tab_label(id)
            };
            format!("{} · {source}", self.lang.text("搜尋", "Search"))
        } else if full {
            source_text(&r.path)
        } else {
            self.work_path(&r.path)
        }
    }
    pub fn searching(&self) -> bool {
        self.searching.is_some()
    }
    pub fn query(&mut self, request: SearchRequest, offset: u64) -> Option<Query> {
        self.retire_search();
        let t = self.active_tab_mut()?;
        t.observe_position();
        if t.invalid || t.search.stale {
            return None;
        }
        let q = Query {
            id: t.id,
            core: t.core_id,
            version: t.version,
            generation: t.search.generation,
            intent: t.search.intent,
            range: t.search.fixed.unwrap_or(t.position.bounds),
            request,
            offset,
            page_of: match request {
                SearchRequest::Page { limit, .. } => {
                    let list = t.search.list.as_ref()?;
                    let page = bineditor_tool_core::SEARCH_PAGE as u64;
                    if !offset.is_multiple_of(page)
                        || offset >= list.total
                        || limit as u64 != (list.total - offset).min(page)
                    {
                        return None;
                    }
                    Some(list.id)
                }
                _ => None,
            },
        };
        if self.running_query(q) && self.queued.as_ref().and_then(Waiting::search_id) != Some(q.id)
        {
            return None;
        }
        if let Some(Waiting {
            action: Action::Search(old),
            ..
        }) = &self.queued
            && q == *old
        {
            return None;
        }
        if self.queued.as_ref().and_then(Waiting::search_id) != Some(q.id) && self.waiting_full() {
            return None;
        }
        Some(q)
    }
    fn running_query(&self, q: Query) -> bool {
        self.searching
            .as_ref()
            .is_some_and(|w| w.query == q && !w.job.signal.cancelled())
    }
    pub fn submit_search(&mut self, q: Query, replace: Option<u64>, ctx: &egui::Context) {
        if self.edit_blocked() || !self.tabs.iter().any(|t| q.valid(t)) {
            return;
        }
        if replace.is_some_and(|id| self.incumbent() != Some(id) || !self.can_replace()) {
            return;
        }
        if self.queued.as_ref().and_then(Waiting::search_id) == Some(q.id) {
            self.queued = None;
            // A → B → A: supersede the same-tab waiter and reuse A.
            if self.running_query(q) {
                return;
            }
        } else if self.waiting_full() {
            return;
        }
        if self.open_incumbent() {
            let t = self.tabs.iter().find(|t| t.id == q.id).unwrap();
            self.queued = Some(Waiting {
                serial: operation_id(),
                path: t
                    .path
                    .clone()
                    .unwrap_or_else(|| t.name().get(self.lang).into()),
                action: Action::Search(q),
            });
            if replace.is_some() {
                self.cancel_incumbent()
            }
        } else {
            self.start_search(q, ctx)
        }
    }
    pub(super) fn cancel_incumbent(&mut self) {
        if let Some(w) = &self.searching {
            w.job.cancel()
        } else if self.pending_copy.is_some() {
            self.supersede_copy()
        } else if self.editing() {
            self.cancel_edit_work()
        } else {
            self.cancel_open()
        }
    }
    pub(super) fn start_search(&mut self, q: Query, ctx: &egui::Context) {
        let Some(t) = self.tabs.iter_mut().find(|t| q.valid(t)) else {
            return;
        };
        let source: SearchSource = match &t.read_source {
            Some(s) => s.clone(),
            None => t.doc.as_ref().expect("editable tab").search_source(),
        };
        let label = t.source_label();
        let mut text = String::new();
        if text.try_reserve_exact(t.search.text.len()).is_err() {
            let requested = t.search.text.len() as u64;
            self.unseen_transfer_failure(msg!(
                lang,
                "{} · 搜尋失敗：{}",
                "{} · Search failed: {}",
                label.get(lang),
                lang.error(&Error::Allocation { requested })
            ));
            return;
        }
        text.push_str(&t.search.text);
        match task(ctx, "search", move |control| {
            source.search(q.range, &text, q.request, control)
        }) {
            Ok(job) => {
                t.search.status = Message::default();
                t.search_busy = true;
                self.searching = Some(Running { query: q, job });
            }
            Err(e) => self.unseen_transfer_failure(msg!(
                lang,
                "{} · 無法開始搜尋：{e}",
                "{} · Cannot start search: {e}",
                label.get(lang)
            )),
        }
    }
    fn retire_search(&mut self) {
        if let Some(Waiting {
            action: Action::Search(q),
            ..
        }) = &self.queued
            && !self.tabs.iter().any(|t| q.valid(t))
        {
            self.queued = None
        }
        // Changing the query retires its results, not the running job.
        // Only source invalidation or an explicit cancellation stops it.
        if let Some(w) = &self.searching
            && !self.tabs.iter().any(|t| w.query.source_valid(t))
        {
            w.job.cancel()
        }
    }
    fn invalidate_search_source(&mut self, id: DocumentId) {
        let t = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
        let pending = t.report_read_failure();
        t.invalidate();
        t.error = Some(ReadFailure::Reported(msg!(
            "來源失效，請關閉再開",
            "Source invalid. Close and reopen."
        )));
        if let Some(r) = &self.reading
            && r.key.id == id
        {
            r.job.cancel()
        }
        if let Some(error) = pending {
            self.unseen_transfer_failure(error)
        }
        self.retire_search();
    }
    pub(super) fn collect_search(&mut self) -> Option<DocumentId> {
        if let Some(t) = self.active_tab_mut() {
            t.observe_position()
        }
        self.retire_search();
        if !self.searching.as_ref().is_some_and(|w| w.job.finished()) {
            return None;
        }
        let Running { query: q, job } = self.searching.take().unwrap();
        let cancelled = job.signal.cancelled();
        let result = job.join.join();
        let jump = self.active == Some(q.id) && !self.edit_blocked();
        let t = self
            .tabs
            .iter_mut()
            .find(|t| t.id == q.id && t.core_id == q.core)?;
        t.search_busy = false;
        let source = t.source_label();
        let valid = q.valid(t);
        let paged_source = t.storage == StorageKind::Paged && q.source_valid(t);
        // Only the last accepted step should move the cursor. Withdrawal
        // leaves the first jump intact.
        let next_step = matches!(&self.queued, Some(Waiting { action: Action::Search(next), .. })
            if next.valid(t) && matches!(next.request, SearchRequest::Next(_) | SearchRequest::Previous(_)));
        let notify = jump && !next_step && t.search.intent == q.intent;
        let s = &mut t.search;
        match result {
            Err(_) => self.unseen_transfer_failure(msg!(
                lang,
                "{} · 搜尋工作異常結束",
                "{} · Search worker ended unexpectedly",
                source.get(lang)
            )),
            Ok(Err(SearchFailure {
                error: Error::InvalidPattern,
                verification: None,
            })) => {
                if valid {
                    s.status = msg!("請輸入完整 HEX 位元組", "Enter complete HEX bytes");
                    if notify
                        && !cancelled
                        && matches!(
                            q.request,
                            SearchRequest::Next(_) | SearchRequest::Previous(_)
                        )
                    {
                        return Some(q.id);
                    }
                }
            }
            Ok(Err(SearchFailure {
                error: Error::Cancelled,
                verification: None,
            })) => {
                if valid {
                    s.status = msg!("已取消搜尋", "Search cancelled")
                }
            }
            Ok(Err(SearchFailure {
                error,
                verification,
            })) => {
                let invalid = matches!(error, Error::SourceChanged | Error::SourceCheck(_))
                    || verification.is_some();
                if invalid {
                    self.invalidate_search_source(q.id);
                } else if valid {
                    s.status = msg!("搜尋失敗，請重試", "Search failed. Retry.")
                }
                for e in std::iter::once(error).chain(verification) {
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "{} · 搜尋失敗：{}",
                        "{} · Search failed: {}",
                        source.get(lang),
                        lang.error(&e)
                    ))
                }
            }
            // Page limits are the exact counts promised by the original list.
            // A completed short page contradicts the cached view even if a
            // newer query or late cancellation has retired the result itself.
            Ok(Ok(r))
                if paged_source
                    && matches!(q.request,
                SearchRequest::Page { limit, .. } if r.starts.len() != limit) =>
            {
                self.invalidate_search_source(q.id);
                self.unseen_transfer_failure(msg!(
                    lang,
                    "{} · 搜尋結果與來源不符，請關閉再開",
                    "{} · Search results conflict with the source. Close and reopen.",
                    source.get(lang)
                ));
            }
            Ok(Ok(_)) if !valid => {}
            Ok(Ok(_)) if cancelled => s.status = msg!("已取消搜尋", "Search cancelled"),
            Ok(Ok(r)) => {
                if matches!(q.request, SearchRequest::All | SearchRequest::Page { .. }) {
                    let total = r
                        .total
                        .or_else(|| s.list.as_ref().map(|l| l.total))
                        .unwrap_or(0);
                    let page = bineditor_tool_core::SEARCH_PAGE as u64;
                    // Same-length writes may evade metadata checks. Never pair
                    // a short batch with a previous count or continue from it.
                    if !q.offset.is_multiple_of(page)
                        || (q.page_of.is_some() && q.offset >= total)
                        || r.starts.len() as u64 != total.saturating_sub(q.offset).min(page)
                    {
                        s.changed();
                        s.status = msg!("結果已變更，請重新搜尋", "Results changed. Search again.");
                    } else {
                        s.status = if total == 0 {
                            msg!("找不到", "No matches")
                        } else if total == 1 {
                            msg!("共 1 筆", "1 match")
                        } else {
                            msg!("共 {total} 筆", "{total} matches")
                        };
                        s.list = Some(List {
                            id: operation_id(),
                            starts: r.starts,
                            total,
                            offset: q.offset,
                            length: r.length,
                        });
                    }
                } else if let Some(&a) = r.starts.first() {
                    if notify {
                        t.show_match(ByteRange::from_len(a, r.length).unwrap())
                    } else {
                        s.status = msg!("找到 · 0x{a:X}", "Match · 0x{a:X}")
                    }
                } else {
                    s.status = end_message(matches!(q.request, SearchRequest::Previous(_)))
                }
            }
        }
        if valid
            && notify
            && let Some(t) = self.active_tab()
            && !t.search.status.get(self.lang).is_empty()
        {
            self.success(t.search.status.clone());
        }
        None
    }
}
