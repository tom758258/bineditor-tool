use super::*;
use bineditor_tool_core::{SearchFailure, SearchRequest, SearchResult, SearchSource};

#[derive(Default)]
pub(crate) struct Search {
    pub text: String,
    pub fixed: Option<ByteRange>,
    pub stale: bool,
    pub hit: Option<ByteRange>,
    replacement_authorized: bool,
    replacement_suspended: bool,
    replacement_revision: u64,
    replacement_authority: u64,
    pub list: Option<List>,
    pub status: Message,
    generation: u64,
    intent: u64,
    focus: u64,
    selection: Option<Selection>,
    selection_revision: u64,
    scroll: Option<(u64, f32)>,
}
pub(crate) struct List {
    session: u64,
    pub id: u64,
    pub offset: u64,
    pub total: u64,
    pub starts: Vec<u64>,
    pub length: u64,
}
const PAGE: u64 = bineditor_tool_core::SEARCH_PAGE as u64;
#[derive(Clone, Copy)]
pub(crate) enum PageAction {
    First,
    Back,
    More,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PageOrigin {
    session: u64,
    pub(super) total: u64,
    length: u64,
    offset: u64,
    first: u64,
    last: u64,
}

fn valid_batch(starts: &[u64], offset: u64, total: u64, length: u64, range: ByteRange) -> bool {
    length != 0
        && offset.is_multiple_of(PAGE)
        && (offset < total || (offset == 0 && total == 0))
        && starts.len() as u64 == (total - offset).min(PAGE)
        && starts.windows(2).all(|w| w[0] < w[1])
        && starts
            .iter()
            .all(|&a| a >= range.start() && a.checked_add(length).is_some_and(|e| e <= range.end()))
}

impl List {
    pub(super) fn origin(&self, range: ByteRange) -> Option<PageOrigin> {
        if !valid_batch(&self.starts, self.offset, self.total, self.length, range) {
            return None;
        }
        Some(PageOrigin {
            session: self.session,
            total: self.total,
            length: self.length,
            offset: self.offset,
            first: *self.starts.first()?,
            last: *self.starts.last()?,
        })
    }
    pub fn page_target(
        &self,
        action: PageAction,
        range: ByteRange,
    ) -> Option<(SearchRequest, u64)> {
        self.origin(range)?.target(action, range)
    }
}
impl PageOrigin {
    pub(super) fn same_session(self, other: Self) -> bool {
        self.session == other.session
    }
    fn target(self, action: PageAction, range: ByteRange) -> Option<(SearchRequest, u64)> {
        use PageAction::*;
        let (offset, reverse, start) = match action {
            First => (0, false, range.start()),
            Back if self.first > range.start() => (
                self.offset.checked_sub(PAGE)?,
                true,
                self.first.checked_sub(1)?,
            ),
            Back => return None,
            More => (
                self.offset.checked_add(PAGE)?,
                false,
                self.last.checked_add(1)?,
            ),
            Last => (
                self.total.checked_sub(1)? / PAGE * PAGE,
                true,
                range.end().checked_sub(1)?,
            ),
        };
        if offset == self.offset || offset >= self.total {
            return None;
        }
        let limit = usize::try_from((self.total - offset).min(PAGE)).ok()?;
        Some((
            SearchRequest::Page {
                start,
                reverse,
                limit,
            },
            offset,
        ))
    }
    fn accepts(self, range: ByteRange, request: SearchRequest, offset: u64) -> bool {
        use PageAction::*;
        [First, Back, More, Last]
            .into_iter()
            .any(|a| self.target(a, range) == Some((request, offset)))
    }
    // Compare ranks, not the ends of matches. Overlapping patterns are legal.
    fn ordered(self, offset: u64, starts: &[u64]) -> bool {
        if offset > self.offset {
            let gap = offset - self.offset - (self.total - self.offset).min(PAGE) + 1;
            starts[0].checked_sub(self.last).is_some_and(|d| d >= gap)
        } else if offset < self.offset {
            let gap = self.offset - offset - starts.len() as u64 + 1;
            self.first
                .checked_sub(*starts.last().unwrap())
                .is_some_and(|d| d >= gap)
        } else {
            false
        }
    }
}

impl Search {
    pub fn control_key(&self) -> (u64, u64) {
        (self.generation, self.intent)
    }
    pub fn replacement_hit(&self) -> Option<ByteRange> {
        self.hit
            .filter(|_| self.replacement_authorized && !self.replacement_suspended)
    }
    pub fn replacement_revision(&self) -> u64 {
        self.replacement_revision
    }
    // A preview is a separate one-shot plan: a new step or display/operation
    // setting can retire it without revoking the located Byte match.
    pub(super) fn invalidate_replacement_preview(&mut self) {
        self.replacement_revision = operation_id();
    }
    fn revoke_match_authority(&mut self) {
        self.replacement_authorized = false;
        self.replacement_suspended = false;
        self.replacement_authority = operation_id();
    }
    pub fn revoke_replacement(&mut self) {
        self.revoke_match_authority();
        self.invalidate_replacement_preview();
    }
    // Every accepted step carries the original *match* authority, not its
    // preview generation. Queued steps may be withdrawn or reuse an incumbent.
    // They never manufacture authority or renew a genuinely revoked match.
    fn suspend_replacement(&mut self) -> u64 {
        self.replacement_suspended = true;
        self.invalidate_replacement_preview();
        self.replacement_authority
    }
    fn resume_preserved_hit(&mut self, authority: u64) {
        if self.replacement_authority == authority && self.replacement_suspended {
            self.replacement_suspended = false;
        }
    }
    fn revoke_unlocated_step(&mut self, authority: u64) {
        if self.replacement_authority == authority {
            self.revoke_replacement();
        }
    }
    pub fn changed(&mut self) {
        self.revoke_replacement();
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
        // Reset the navigation origin even if a click simply focuses the
        // existing cell. Actual selection changes are recorded by Position.
        self.revoke_match_authority();
        self.interrupt();
    }
    pub fn lose_focus(&mut self) {
        self.focus = operation_id()
    }
    pub fn interrupt(&mut self) {
        self.intent = operation_id()
    }
}

impl Tab {
    pub fn observe_position(&mut self) {
        let s = &mut self.search;
        let scroll = (self.position.top, self.position.horizontal);
        if self.position.selection != s.selection
            || self.position.selection_revision() != s.selection_revision
        {
            s.hit = None;
            s.revoke_replacement();
            s.selection = self.position.selection;
            s.selection_revision = self.position.selection_revision();
            s.interrupt();
        }
        if s.scroll != Some(scroll) {
            s.scroll = Some(scroll);
            s.interrupt();
        }
    }
    // Suspend interaction without retiring an unchanged list or in-flight search.
    pub fn search_ready(&self) -> bool {
        !self.invalid && !self.checking_capacity()
    }
    pub fn locate(&mut self, range: ByteRange) {
        if !self.search_ready() {
            return;
        }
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
        self.search.selection_revision = self.position.selection_revision();
        self.search.scroll = Some((self.position.top, self.position.horizontal));
        self.search.revoke_replacement();
        self.search.hit = Some(range);
        self.search.replacement_authorized = true;
        self.search.status = msg!("找到 · 0x{:X}", "Match · 0x{:X}", range.start());
    }
    pub fn layout_adjusted(&mut self) {
        self.search.scroll = Some((self.position.top, self.position.horizontal));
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
    focus: u64,
    range: ByteRange,
    request: SearchRequest,
    offset: u64,
    page_of: Option<PageOrigin>,
    replacement_authority: Option<u64>,
}
impl Query {
    fn is_step(&self) -> bool {
        matches!(
            self.request,
            SearchRequest::Next(_) | SearchRequest::Previous(_)
        )
    }
    fn source_valid(&self, t: &Tab) -> bool {
        !t.invalid && self.id == t.id && self.core == t.core_id && self.version == t.version
    }
    fn same_goal(self, other: Self) -> bool {
        match (self.page_of, other.page_of) {
            (Some(a), Some(b)) => {
                self.id == other.id && a.session == b.session && self.offset == other.offset
            }
            _ => {
                Self {
                    replacement_authority: None,
                    ..self
                } == Self {
                    replacement_authority: None,
                    ..other
                }
            }
        }
    }
    fn consistent(self, result: &SearchResult, current: Option<&List>) -> bool {
        let Some(origin) = self.page_of else {
            return self.request != SearchRequest::All
                || result
                    .total
                    .is_some_and(|n| valid_batch(&result.starts, 0, n, result.length, self.range));
        };
        let SearchRequest::Page { start, reverse, .. } = self.request else {
            return false;
        };
        let starts = &result.starts;
        if result.total.is_some()
            || result.length != origin.length
            || !valid_batch(starts, self.offset, origin.total, result.length, self.range)
            || !origin.ordered(self.offset, starts)
            || (if reverse {
                *starts.last().unwrap() > start
            } else {
                starts[0] < start
            })
        {
            return false;
        }
        current
            .filter(|l| l.session == origin.session)
            .is_none_or(|l| {
                if l.offset == self.offset {
                    l.starts == *starts
                } else {
                    l.origin(self.range)
                        .is_some_and(|o| o.ordered(self.offset, starts))
                }
            })
    }
    fn valid(&self, t: &Tab) -> bool {
        self.source_valid(t)
            && self.generation == t.search.generation
            && self.page_of.is_none_or(|o| {
                o.accepts(self.range, self.request, self.offset)
                    && t.search.list.as_ref().is_some_and(|l| {
                        l.session == o.session && l.total == o.total && l.length == o.length
                    })
            })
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
    Save(super::export::save::Save, Option<PathBuf>),
    Export(super::export::Spec),
    Open(OpenRequest),
    Search(Query),
    Checksum(checksum::Request),
    Compare(super::compare::CompareRequest),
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
        if let Some(id) = r.checksum_id() {
            return format!(
                "{} · {}",
                self.lang.text("等候校驗", "Waiting for checksum"),
                self.tab_label(id)
            );
        }
        if matches!(r.action, Action::Save(..)) {
            return format!(
                "{} · {}",
                self.lang.text("等候儲存", "Waiting to save"),
                source_text(&r.path)
            );
        }
        if matches!(r.action, Action::Export(_)) {
            return format!(
                "{} · {}",
                self.lang.text("等候匯出", "Waiting to export"),
                source_text(&r.path)
            );
        }
        if matches!(r.action, Action::Compare(_)) {
            return format!(
                "{} · {}",
                self.lang.text("等候比較", "Waiting to compare"),
                source_text(&r.path)
            );
        }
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
        if !t.search_ready() || t.search.stale {
            return None;
        }
        let q = Query {
            id: t.id,
            core: t.core_id,
            version: t.version,
            generation: t.search.generation,
            intent: t.search.intent,
            focus: t.search.focus,
            range: t.search.fixed.unwrap_or(t.position.bounds),
            request,
            offset,
            replacement_authority: None,
            page_of: match request {
                SearchRequest::Page { .. } => Some(
                    t.search
                        .list
                        .as_ref()?
                        .origin(t.search.fixed.unwrap_or(t.position.bounds))?,
                ),
                _ if offset == 0 => None,
                _ => return None,
            },
        };
        if !q.valid(t) {
            return None;
        }
        if self.running_query(q) && self.queued.as_ref().and_then(Waiting::search_id) != Some(q.id)
        {
            return None;
        }
        if let Some(Waiting {
            action: Action::Search(old),
            ..
        }) = &self.queued
            && q.same_goal(*old)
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
            .is_some_and(|w| w.query.same_goal(q) && !w.job.signal.cancelled())
    }
    pub fn reject_stale(&mut self, q: Query) -> bool {
        let Some(t) = self.tabs.iter_mut().find(|t| t.id == q.id) else {
            return true;
        };
        if q.valid(t) {
            return false;
        }
        if !t.invalid && !t.search.stale {
            t.search.status = if q.page_of.is_some() {
                msg!(
                    "結果已更新，請重新選頁",
                    "List updated. Select a page again."
                )
            } else {
                msg!("搜尋已變更，請重新搜尋", "Query changed. Search again.")
            };
        }
        true
    }
    pub fn confirm_search(&mut self, mut q: Query, replace: Option<u64>, ctx: &egui::Context) {
        if let Some(t) = self.active_tab_mut().filter(|t| t.id == q.id) {
            t.observe_position();
            if q.intent == t.search.intent {
                q.focus = t.search.focus
            }
        }
        self.submit_search(q, replace, ctx)
    }
    pub fn submit_search(&mut self, mut q: Query, replace: Option<u64>, ctx: &egui::Context) {
        if self.edit_blocked() || self.reject_stale(q) {
            return;
        }
        if replace.is_some_and(|id| self.incumbent() != Some(id) || !self.can_replace()) {
            return;
        }
        if let Some(Waiting {
            action: Action::Search(old),
            ..
        }) = &self.queued
            && q.same_goal(*old)
        {
            return;
        }
        if self.queued.as_ref().and_then(Waiting::search_id) == Some(q.id) {
            let previous = self.queued.take().unwrap();
            self.withdraw_search_waiter(previous);
            // A → B → A: supersede the same-tab waiter and reuse A.
            if self.running_query(q) {
                return;
            }
        } else if self.waiting_full() {
            return;
        }
        if q.is_step()
            && let Some(t) = self.tabs.iter_mut().find(|t| t.id == q.id)
            && q.intent == t.search.intent
            && q.focus == t.search.focus
        {
            // A delayed confirmation after real navigation can still finish
            // as a non-locating search, but does not own the newer match.
            q.replacement_authority = Some(t.search.suspend_replacement());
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
    pub(super) fn withdraw_search_waiter(&mut self, waiting: Waiting) {
        let q = match waiting.action {
            Action::Search(q) => q,
            Action::Compare(q) => {
                self.withdraw_comparison(q);
                return;
            }
            Action::Checksum(_) | Action::Save(..) | Action::Export(_) | Action::Open(_) => return,
        };
        let Some(authority) = q.replacement_authority else {
            return;
        };
        if self.searching.as_ref().is_some_and(|w| {
            w.query.is_step()
                && w.query.id == q.id
                && w.query.replacement_authority == Some(authority)
        }) {
            return;
        }
        // No step using this authority actually started. Removing its only
        // waiter can lift the suspension, but not after a real revocation.
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == q.id) {
            t.observe_position();
            if q.valid(t) {
                t.search.resume_preserved_hit(authority);
            }
        }
    }
    pub(super) fn cancel_incumbent(&mut self) {
        if let Some(r) = &self.output.running {
            r.cancel();
            return;
        }
        if self.comparing.is_some() {
            self.cancel_compare_job();
        } else if let Some(w) = &self.calculation {
            w.job.cancel()
        } else if let Some(w) = &self.searching {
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
        if self.reject_stale(q) {
            return;
        }
        let t = self.tabs.iter_mut().find(|t| t.id == q.id).unwrap();
        if q.page_of.is_some() && t.search.list.as_ref().is_some_and(|l| l.offset == q.offset) {
            return;
        }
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
            self.reject_stale(*q);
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
    pub(super) fn invalidate_search_source(&mut self, id: DocumentId) {
        let t = self.tabs.iter_mut().find(|t| t.id == id).unwrap();
        let pending = t.read_event();
        t.invalidate();
        t.error = Some(ReadFailure::Reported(msg!(
            "來源失效，請重新檢查並重載",
            "Source invalid. Check again and reload."
        )));
        if let Some(r) = &self.reading
            && r.key.id == id
        {
            r.job.cancel()
        }
        if let Some(error) = pending {
            self.promote_event(error)
        }
        self.retire_search();
    }
    pub(super) fn collect_search(&mut self) -> Option<DocumentId> {
        if self.searching.as_ref().is_some_and(|s| {
            self.tabs
                .iter()
                .any(|t| t.id == s.query.id && t.checking_capacity())
        }) {
            return None;
        }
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
        let same_source = q.source_valid(t);
        let paged_source = t.storage == StorageKind::Paged && same_source;
        // Only the last accepted step should move the cursor. Withdrawal
        // leaves the first jump intact.
        let next_step = matches!(&self.queued, Some(Waiting { action: Action::Search(next), .. })
            if next.valid(t) && matches!(next.request, SearchRequest::Next(_) | SearchRequest::Previous(_)));
        let notify = jump && !next_step && t.search.intent == q.intent && t.search.focus == q.focus;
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
                if invalid && (same_source || t.invalid) {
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
            // Evidence of a contradiction belongs to the source even when
            // the user has already retired this query or cancelled delivery.
            Ok(Ok(r)) if !q.consistent(&r, s.list.as_ref()) => {
                if paged_source {
                    self.invalidate_search_source(q.id);
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "{} · 搜尋結果與來源不符，請重新檢查並重載",
                        "{} · Search results conflict with the source. Check again and reload.",
                        source.get(lang)
                    ));
                } else if valid {
                    s.changed();
                    s.status = msg!("結果已變更，請重新搜尋", "Results changed. Search again.");
                }
            }
            Ok(Ok(_)) if !valid => {}
            Ok(Ok(_)) if cancelled => s.status = msg!("已取消搜尋", "Search cancelled"),
            Ok(Ok(r)) => {
                if matches!(q.request, SearchRequest::All | SearchRequest::Page { .. }) {
                    let total = q.page_of.map(|o| o.total).or(r.total).unwrap();
                    s.status = if total == 0 {
                        msg!("找不到", "No matches")
                    } else if total == 1 {
                        msg!("共 1 筆", "1 match")
                    } else {
                        msg!("共 {total} 筆", "{total} matches")
                    };
                    s.list = Some(List {
                        session: q.page_of.map_or_else(operation_id, |o| o.session),
                        id: operation_id(),
                        starts: r.starts,
                        total,
                        offset: q.offset,
                        length: r.length,
                    });
                } else if let Some(&a) = r.starts.first() {
                    if notify {
                        t.show_match(ByteRange::from_len(a, r.length).unwrap())
                    } else {
                        // A late result may revoke its own suspended origin,
                        // never a later explicit location from a new authority.
                        if let Some(authority) = q.replacement_authority {
                            s.revoke_unlocated_step(authority);
                        }
                        s.status = msg!(
                            "找到 · 0x{a:X}，未定位",
                            "Match · 0x{a:X}, cursor unchanged"
                        )
                    }
                } else {
                    if notify
                        && s.hit.is_some()
                        && let Some(authority) = q.replacement_authority
                    {
                        s.resume_preserved_hit(authority);
                    }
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

// Both document and comparison search pages use the same consistency rules.
pub(super) fn compare_batch_consistent(
    request: SearchRequest,
    offset: u64,
    range: ByteRange,
    page_of: Option<PageOrigin>,
    result: &SearchResult,
    current: Option<&List>,
) -> bool {
    let q = Query {
        id: 0,
        core: 0,
        version: 0,
        generation: 0,
        intent: 0,
        focus: 0,
        range,
        request,
        offset,
        page_of,
        replacement_authority: None,
    };
    q.consistent(result, current)
}
pub(super) fn make_compare_list(
    page_of: Option<PageOrigin>,
    offset: u64,
    r: SearchResult,
    total: u64,
) -> List {
    List {
        session: page_of.map_or_else(operation_id, |o| o.session),
        id: operation_id(),
        starts: r.starts,
        total,
        offset,
        length: r.length,
    }
}
