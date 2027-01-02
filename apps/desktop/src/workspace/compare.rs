//! Read-only comparison is a page, not an alias of either editable tab.
use super::*;
use crate::compare_grid::CompareView;
use bineditor_tool_core::CLIPBOARD_LIMIT;
use bineditor_tool_core::{
    CompareDirection, CompareFailure, ComparePage, CompareSide, Comparison, SearchFailure,
    SearchRequest, SearchResult, compare,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Pair {
    pub ids: [DocumentId; 2],
    pub bases: [u64; 2],
}
// Acceptance owns its own dispatch or reservation. Reuse cannot authorize
// cancellation of another request's work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CompareAcceptance {
    Reused,
    Started(u64),
    Reserved { serial: u64, incumbent: Option<u64> },
    FailedToStart,
    Rejected,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct SourceKey {
    id: DocumentId,
    core: u64,
    version: u64,
    format: Format,
    base: u64,
    bounds: ByteRange,
    aligned: ByteRange,
}
impl SourceKey {
    fn new(t: &Tab, base: u64) -> Result<Self, Error> {
        if t.invalid || (t.format == Format::IntelHex && base != 0) {
            return Err(Error::InvalidRange);
        }
        let bounds = t.position.bounds;
        let aligned = ByteRange::new(
            bounds.start().checked_add(base).ok_or(Error::Overflow)?,
            bounds.end().checked_add(base).ok_or(Error::Overflow)?,
        )?;
        Ok(Self {
            id: t.id,
            core: t.core_id,
            version: t.version,
            format: t.format,
            base,
            bounds,
            aligned,
        })
    }
    // A paused source still owns its borrowed document and any proof of failure.
    fn belongs_to(self, t: &Tab) -> bool {
        self.id == t.id
            && self.core == t.core_id
            && self.version == t.version
            && self.format == t.format
            && self.bounds == t.position.bounds
    }
    fn matches(self, t: &Tab) -> bool {
        self.belongs_to(t) && !t.invalid
    }
    pub fn original(self, byte: u64) -> Option<u64> {
        (byte >= self.aligned.start() && byte < self.aligned.end())
            .then(|| byte.checked_sub(self.base))
            .flatten()
    }
    pub fn original_range(self, r: ByteRange) -> Option<ByteRange> {
        if r.start() < self.aligned.start() || r.end() > self.aligned.end() {
            return None;
        }
        ByteRange::new(
            r.start().checked_sub(self.base)?,
            r.end().checked_sub(self.base)?,
        )
        .ok()
    }
    pub fn aligned_range(self, r: ByteRange) -> Option<ByteRange> {
        if r.start() < self.bounds.start() || r.end() > self.bounds.end() {
            return None;
        }
        ByteRange::new(
            r.start().checked_add(self.base)?,
            r.end().checked_add(self.base)?,
        )
        .ok()
    }
}

#[derive(Clone)]
pub(super) enum PageRef {
    First,
    Other(Arc<ComparePage>),
}
impl PageRef {
    fn get<'a>(&'a self, result: &'a Comparison) -> &'a ComparePage {
        match self {
            Self::First => result.first().expect("nonempty comparison"),
            Self::Other(p) => p,
        }
    }
    fn offset(&self, result: &Comparison) -> u64 {
        self.get(result).offset()
    }
}

#[derive(Default)]
pub(crate) struct CompareSearch {
    pub text: String,
    pub fixed: Option<ByteRange>,
    pub hit: Option<ByteRange>,
    pub stale_scope: bool,
    pub list: Option<search::List>,
    pub status: Message,
    generation: u64,
    list_revision: u64,
}
impl CompareSearch {
    pub(crate) fn gesture_revision(&self) -> (u64, u64) {
        (self.generation, self.list_revision)
    }
    pub fn changed(&mut self) {
        self.generation = operation_id();
        self.list_revision = operation_id();
        self.hit = None;
        self.list = None;
        self.status = Message::default();
    }
}

pub(crate) struct CompareState {
    pub page_id: DocumentId,
    pub pair: Pair,
    pub(super) keys: [SourceKey; 2],
    pub return_to: Option<DocumentId>,
    revision: u64,
    pub view: CompareView,
    result: Option<Arc<Comparison>>,
    displayed: Option<PageRef>,
    located: Option<(u64, PageRef)>,
    previous: Option<PageRef>,
    pub list_open: bool,
    pub searches: [CompareSearch; 2],
    pub status: Message,
    // Explicit notices (cancel, failure, boundary) are not scan summaries.
    summary_notice: bool,
    pub needs_retry: bool,
    recompute: bool,
    view_cache: [Option<View>; 2],
    verified: [bool; 2],
    freshness: u64,
    read_failed: [bool; 2],
    // Desired logical work is independent of caches and worker availability.
    // User pause belongs only to the logical generation that was cancelled.
    desired_read: [Option<(u64, CompareReadDemand)>; 2],
    suspended_read: [Option<u64>; 2],
    count_cache: [Option<(ByteRange, u64)>; 2],
    pub inspecting: bool,
    cursor_cache: [Option<View>; 2],
    display_revision: u64,
    location_revision: u64,
    full_revision: u64,
}
impl CompareState {
    fn new(
        page_id: DocumentId,
        pair: Pair,
        keys: [SourceKey; 2],
        return_to: Option<DocumentId>,
    ) -> Self {
        Self {
            page_id,
            pair,
            keys,
            return_to,
            revision: operation_id(),
            view: CompareView::new(keys.map(|s| s.aligned)),
            result: None,
            displayed: None,
            located: None,
            previous: None,
            list_open: true,
            searches: Default::default(),
            status: msg!("等待比較", "Waiting to compare"),
            summary_notice: false,
            needs_retry: false,
            recompute: false,
            view_cache: [None, None],
            verified: [false, false],
            freshness: operation_id(),
            read_failed: [false, false],
            desired_read: [None, None],
            suspended_read: [None, None],
            count_cache: [None, None],
            inspecting: false,
            cursor_cache: [None, None],
            display_revision: operation_id(),
            location_revision: operation_id(),
            full_revision: operation_id(),
        }
    }
    // Retire every identity derived from an old comparison round. A
    // successful replacement keeps its newly acquired source verification;
    // an invalidation additionally resets verification and view caches.
    fn retire_round_authority(&mut self) {
        self.result = None;
        self.displayed = None;
        self.located = None;
        self.previous = None;
        self.searches.iter_mut().for_each(|s| {
            let fixed = s.fixed.is_some() || s.stale_scope;
            s.changed();
            s.fixed = None;
            s.stale_scope = fixed;
            if fixed {
                s.status = msg!(
                    "資料已變更，請重新選擇搜尋範圍",
                    "Data changed. Select search scope again."
                );
            }
        });
        self.view.hits = [None, None];
        self.revision = operation_id();
        self.display_revision = operation_id();
        self.location_revision = operation_id();
        self.full_revision = operation_id();
        self.set_status(msg!("等待比較", "Waiting to compare"));
    }
    pub(super) fn resume_checks(&mut self) {
        self.recompute = true;
        self.needs_retry = false;
    }
    pub(super) fn clear_round(&mut self) {
        self.retire_round_authority();
        self.read_failed = [false, false];
        self.reset_verification();
    }
    fn current_verification(&self) -> bool {
        self.verified.iter().all(|v| *v) && self.read_failed.iter().all(|v| !*v)
    }
    fn set_status(&mut self, message: Message) {
        self.summary_notice = false;
        self.status = message;
    }
    fn publish_summary(&mut self) {
        self.summary_notice = true;
        self.refresh_summary();
    }
    // Only a current, jointly verified scan may advertise a total. Keep
    // pending result structure internally, and keep explicit cancel/failure
    // or boundary notices until the next actual scan publication.
    fn refresh_summary(&mut self) {
        if !self.summary_notice {
            return;
        }
        self.status = if self.read_failed.iter().any(|v| *v) {
            msg!("讀取失敗，請重試", "Read failed. Retry.")
        } else if self.suspended_read.iter().any(Option::is_some) {
            msg!("讀取已取消，請重試", "Read cancelled. Retry.")
        } else if !self.current_verification() {
            msg!("正在查驗來源", "Verifying sources")
        } else {
            match self.result_total() {
                Some(0) => msg!("無差異", "No differences"),
                Some(n) => msg!("共 {n} 段差異", "{n} differences"),
                None => msg!("等待比較", "Waiting to compare"),
            }
        };
    }
    pub(crate) fn gesture_freshness(&self) -> u64 {
        self.freshness
    }
    pub(crate) fn gesture_navigation(&self) -> (Option<u64>, u64, u64) {
        (
            self.result.as_ref().map(|r| r.round()),
            self.display_revision,
            self.location_revision,
        )
    }
    // A completed worker may have checked the same bytes but before the
    // current focus/reentry. Only checks begun under this freshness token
    // may authorize use of the comparison and its copy/position results.
    fn reset_verification(&mut self) {
        self.freshness = operation_id();
        self.verified = [false, false];
        self.view_cache = [None, None];
        self.count_cache = [None, None];
        self.cursor_cache = [None, None];
        self.desired_read = [None, None];
        self.suspended_read = [None, None];
        self.refresh_summary();
    }
    fn logical_read(&self, side: usize) -> CompareReadDemand {
        let key = self.keys[side];
        let visible = self.view.visible_range(side);
        let range = key
            .original_range(visible)
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| ByteRange::new(key.bounds.start(), key.bounds.start()).unwrap());
        let cursor = self
            .view
            .cursor
            .and_then(|byte| key.original(byte))
            .and_then(|byte| {
                cursor_window(
                    byte,
                    key.bounds,
                    range,
                    self.inspecting && self.view.side == side,
                )
            });
        let count = if self.view.side == side && key.format == Format::IntelHex {
            self.view
                .effective_selection()
                .and_then(|s| key.original_range(s.range()))
                .filter(|r| *r != key.bounds)
        } else {
            None
        };
        CompareReadDemand {
            range,
            count,
            cursor,
        }
    }
    fn reconcile_view_demands(&mut self) {
        // Observe both sides even if cached, paused, borrowed or blocked
        // by the scheduler; missing I/O is not the desired view identity.
        let mut changed = false;
        for side in 0..2 {
            let demand = self.logical_read(side);
            if self.desired_read[side].is_none_or(|(_, old)| old != demand) {
                self.desired_read[side] = Some((operation_id(), demand));
                self.suspended_read[side] = None;
                changed = true;
            }
        }
        if changed {
            self.refresh_summary();
        }
    }
    fn owns_read(&self, r: &CompareReading) -> bool {
        self.page_id == r.page
            && self.freshness == r.freshness
            && self.keys[r.side] == r.key
            && self.desired_read[r.side].is_some_and(|(generation, demand)| {
                generation == r.generation && demand.range == r.demand.range
            })
    }
    pub fn result_total(&self) -> Option<u64> {
        self.result
            .as_ref()
            .filter(|r| !r.invalidated())
            .map(|r| r.total())
    }
    pub fn shown_page(&self) -> Option<(u64, &[ByteRange])> {
        let r = self.result.as_ref().filter(|r| !r.invalidated())?;
        let p = self.displayed.as_ref()?.get(r);
        Some((p.offset(), p.ranges()))
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn last_rank(&self) -> Option<u64> {
        self.located.as_ref().map(|(n, _)| *n)
    }
    pub fn base(&self, side: usize) -> u64 {
        self.keys[side].base
    }
    pub fn original_address(&self, side: usize, byte: u64) -> Option<u64> {
        if let Some(r) = self.result.as_ref() {
            r.sources()[side].to_original(byte)
        } else {
            self.keys[side].original(byte)
        }
    }
    pub fn source_ready(&self, side: usize) -> bool {
        self.verified[side]
    }
    pub fn retry_needed(&self) -> bool {
        self.needs_retry || self.suspended_read.iter().any(Option::is_some)
    }
    fn known_page(&self, offset: u64) -> Option<PageRef> {
        let r = self.result.as_ref()?;
        if offset == 0 && r.first().is_some() {
            return Some(PageRef::First);
        }
        self.displayed
            .iter()
            .chain(self.previous.iter())
            .chain(self.located.iter().map(|(_, p)| p))
            .find(|p| p.offset(r) == offset)
            .cloned()
    }
    fn adopt_page(&mut self, p: PageRef) {
        self.previous = self.displayed.replace(p);
    }
    fn locate(&mut self, rank: u64, p: PageRef) {
        let Some(r) = self.result.as_ref() else {
            return;
        };
        let page = p.get(r);
        let Some(range) = rank
            .checked_sub(page.offset())
            .and_then(|i| page.ranges().get(i as usize))
        else {
            return;
        };
        self.view.position_at(range.start());
        self.located = Some((rank, p));
        self.reconcile_view_demands();
    }
}

#[derive(Clone)]
pub(super) enum CompareAction {
    Full,
    Page {
        round: Arc<Comparison>,
        from: PageRef,
        direction: CompareDirection,
        target: u64,
        locate: Option<u64>,
        display_revision: u64,
        location_revision: u64,
        manual_epoch: u64,
    },
    Search {
        side: usize,
        query: SearchRequest,
        offset: u64,
        range: ByteRange,
        text: String,
        origin: Option<search::PageOrigin>,
        generation: u64,
        list_revision: u64,
        location_revision: u64,
        manual_epoch: u64,
    },
}
#[derive(Clone, Default)]
struct PreviousAuthority {
    display: Option<u64>,
    location: Option<u64>,
    search_list: Option<u64>,
    full: Option<u64>,
}
#[derive(Clone)]
pub(super) struct CompareRequest {
    page: DocumentId,
    revision: u64,
    keys: [SourceKey; 2],
    labels: Arc<[Message; 2]>,
    action: CompareAction,
    full_revision: u64,
    previous: PreviousAuthority,
}
impl CompareRequest {
    pub(super) fn related(&self, id: DocumentId) -> bool {
        self.page == id || self.keys.iter().any(|k| k.id == id)
    }
    fn same_purpose(&self, other: &Self) -> bool {
        if self.page != other.page || self.revision != other.revision {
            return false;
        }
        match (&self.action, &other.action) {
            (CompareAction::Page { locate: a, .. }, CompareAction::Page { locate: b, .. }) => {
                a.is_some() == b.is_some()
            }
            (
                CompareAction::Search {
                    side: a, query: qa, ..
                },
                CompareAction::Search {
                    side: b, query: qb, ..
                },
            ) => {
                a == b
                    && matches!(qa, SearchRequest::Next(_) | SearchRequest::Previous(_))
                        == matches!(qb, SearchRequest::Next(_) | SearchRequest::Previous(_))
            }
            _ => false,
        }
    }
    fn equivalent(&self, other: &Self) -> bool {
        if self.page != other.page || self.revision != other.revision || self.keys != other.keys {
            return false;
        }
        match (&self.action, &other.action) {
            (CompareAction::Full, CompareAction::Full) => self.full_revision == other.full_revision,
            (
                CompareAction::Page {
                    round: a,
                    from: af,
                    direction: ad,
                    target: at,
                    locate: al,
                    display_revision: av,
                    location_revision: ap,
                    manual_epoch: am,
                },
                CompareAction::Page {
                    round: b,
                    from: bf,
                    direction: bd,
                    target: bt,
                    locate: bl,
                    display_revision: bv,
                    location_revision: bp,
                    manual_epoch: bm,
                },
            ) => {
                Arc::ptr_eq(a, b)
                    && af.offset(a) == bf.offset(b)
                    && ad == bd
                    && at == bt
                    && al == bl
                    && av == bv
                    && (al.is_none() || (ap == bp && am == bm))
            }
            (
                CompareAction::Search {
                    side: a,
                    query: aq,
                    offset: ao,
                    range: ar,
                    text: at,
                    origin: ab,
                    generation: ag,
                    list_revision: al,
                    location_revision: ap,
                    manual_epoch: am,
                },
                CompareAction::Search {
                    side: b,
                    query: bq,
                    offset: bo,
                    range: br,
                    text: bt,
                    origin: bb,
                    generation: bg,
                    list_revision: bl,
                    location_revision: bp,
                    manual_epoch: bm,
                },
            ) => {
                a == b
                    && aq == bq
                    && ao == bo
                    && ar == br
                    && at == bt
                    && ab == bb
                    && ag == bg
                    && if matches!(aq, SearchRequest::All | SearchRequest::Page { .. }) {
                        al == bl
                    } else {
                        ap == bp && am == bm
                    }
            }
            _ => false,
        }
    }
    // Publication ownership differs by operation: a display request may
    // survive a manual cursor move, for example, but a step may not.
    fn owns_status(&self, c: &CompareState) -> bool {
        if self.page != c.page_id || self.revision != c.revision || self.keys != c.keys {
            return false;
        }
        match &self.action {
            CompareAction::Full => self.full_revision == c.full_revision,
            CompareAction::Page {
                display_revision,
                location_revision,
                locate,
                manual_epoch,
                ..
            } => {
                *display_revision == c.display_revision
                    || (locate.is_some()
                        && *location_revision == c.location_revision
                        && *manual_epoch == c.view.manual_epoch)
            }
            CompareAction::Search {
                side,
                query,
                generation,
                list_revision,
                location_revision,
                manual_epoch,
                ..
            } => {
                *generation == c.searches[*side].generation
                    && if matches!(query, SearchRequest::All | SearchRequest::Page { .. }) {
                        *list_revision == c.searches[*side].list_revision
                    } else {
                        *location_revision == c.location_revision
                            && *manual_epoch == c.view.manual_epoch
                    }
            }
        }
    }
    fn protects(&self, id: DocumentId) -> bool {
        match &self.action {
            CompareAction::Search { side, .. } => self.keys[*side].id == id,
            _ => self.keys.iter().any(|k| k.id == id),
        }
    }
    fn label(&self, l: Lang) -> &'static str {
        if matches!(self.action, CompareAction::Search { .. }) {
            l.text("搜尋比較側", "Search comparison side")
        } else {
            l.text("比較", "Compare")
        }
    }
}
enum CompareResult {
    Full(Result<Comparison, CompareFailure>),
    Page(Result<Option<ComparePage>, CompareFailure>),
    Search(Result<SearchResult, SearchFailure>),
}
#[derive(Clone, Copy)]
pub(super) struct CompareCopyOrigin {
    page: DocumentId,
    revision: u64,
    keys: [SourceKey; 2],
    selection_epoch: u64,
    side: usize,
}
impl CompareCopyOrigin {
    fn related(self, id: DocumentId) -> bool {
        self.page == id || self.keys.iter().any(|k| k.id == id)
    }
    fn matches(self, c: &CompareState) -> bool {
        self.page == c.page_id
            && self.revision == c.revision
            && self.keys == c.keys
            && self.selection_epoch == c.view.selection_epoch
            && self.side == c.view.side
    }
}
pub(super) struct ComparePrompt {
    request: CompareRequest,
    incumbent: u64,
}
pub(super) struct Comparing {
    request: CompareRequest,
    job: Task<CompareResult>,
    label: String,
    freshness: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CompareReadDemand {
    range: ByteRange,
    count: Option<ByteRange>,
    cursor: Option<ByteRange>,
}
type CompareViewResult = Result<(View, Option<(ByteRange, u64)>, Option<View>), Error>;
pub(super) struct CompareReading {
    page: DocumentId,
    freshness: u64,
    side: usize,
    key: SourceKey,
    demand: CompareReadDemand,
    generation: u64,
    label: Message,
    job: Task<(Document, CompareViewResult)>,
}
impl Workspace {
    pub fn comparison_active(&self) -> bool {
        self.comparison
            .as_ref()
            .is_some_and(|c| self.active == Some(c.page_id))
    }
    pub fn comparison(&self) -> Option<&CompareState> {
        self.comparison.as_ref()
    }
    pub(super) fn compare_round_valid(&self) -> bool {
        self.comparison.as_ref().is_some_and(|c| {
            c.result_total().is_some()
                && c.keys
                    .iter()
                    .all(|k| self.tabs.iter().any(|t| k.matches(t)))
        })
    }
    pub(super) fn comparison_rechecking(&self) -> bool {
        self.comparison.as_ref().is_some_and(|c| {
            c.read_failed == [false; 2]
                && !c.suspended_read.iter().any(Option::is_some)
                && (!c.current_verification()
                    || self
                        .tabs
                        .iter()
                        .any(|t| c.pair.ids.contains(&t.id) && t.check != 0))
        })
    }
    fn checking_pair(&self) -> bool {
        self.comparison.as_ref().is_some_and(|c| {
            self.tabs
                .iter()
                .any(|t| c.pair.ids.contains(&t.id) && t.checking_capacity())
        })
    }
    pub fn compare_valid(&self) -> bool {
        !self.checking_pair()
            && self.compare_round_valid()
            && self
                .comparison
                .as_ref()
                .is_some_and(CompareState::current_verification)
    }
    pub fn compare_selection_defined(&self) -> Option<u64> {
        let c = self.comparison.as_ref()?;
        self.compare_defined_for_view(&c.view)
    }
    pub(super) fn compare_defined_for_view(&self, view: &CompareView) -> Option<u64> {
        self.compare_defined(view.side, view.effective_selection()?.range())
    }
    pub(super) fn compare_defined(&self, side: usize, aligned: ByteRange) -> Option<u64> {
        let c = self.comparison.as_ref()?;
        let key = c.keys[side];
        let range = key.original_range(aligned)?;
        let t = self.tabs.iter().find(|t| key.matches(t))?;
        if t.format == Format::Binary {
            return Some(range.len());
        }
        if range == key.bounds {
            return Some(t.defined);
        }
        if let Some(doc) = t.doc.as_ref().filter(|d| d.can_edit()) {
            return doc.defined_in(range, &mut NoControl).ok();
        }
        c.count_cache[side]
            .filter(|(r, _)| *r == range)
            .map(|(_, n)| n)
    }
    fn pair_keys(&self, pair: Pair) -> Result<[SourceKey; 2], Error> {
        let a = self
            .tabs
            .iter()
            .find(|t| t.id == pair.ids[0])
            .ok_or(Error::InvalidRange)?;
        let b = self
            .tabs
            .iter()
            .find(|t| t.id == pair.ids[1])
            .ok_or(Error::InvalidRange)?;
        if a.id == b.id || a.core_id == b.core_id {
            return Err(Error::InvalidRange);
        }
        Ok([
            SourceKey::new(a, pair.bases[0])?,
            SourceKey::new(b, pair.bases[1])?,
        ])
    }
    pub fn compare_labels(&self, pair: Pair) -> String {
        format!(
            "A: {} / B: {}",
            self.tab_label(pair.ids[0]),
            self.tab_label(pair.ids[1])
        )
    }
    fn pair_reusable_with_keys(&self, keys: [SourceKey; 2]) -> bool {
        self.comparison.as_ref().is_some_and(|c| {
            c.keys == keys
                && (self.compare_round_valid()
                    || self
                        .request_for_compare(CompareAction::Full)
                        .is_some_and(|q| self.compare_already_accepted(&q)))
        })
    }
    pub fn pair_reusable(&self, pair: Pair) -> Result<bool, Error> {
        let keys = self.pair_keys(pair)?;
        Ok(!self.edit_blocked() && self.pair_reusable_with_keys(keys))
    }
    pub fn accept_pair(
        &mut self,
        pair: Pair,
        ctx: &egui::Context,
    ) -> Result<CompareAcceptance, Error> {
        let keys = self.pair_keys(pair)?;
        if self.edit_blocked() {
            return Err(Self::busy_error());
        }
        // Compare canonical source identity before replacing the page or
        // allocating new Full authority.
        if self.pair_reusable_with_keys(keys) {
            self.enter_comparison();
            return Ok(CompareAcceptance::Reused);
        }
        if self.queued.is_some() {
            return Err(Self::busy_error());
        }
        self.supersede_compare_copy();
        let old = self.comparison.take();
        let id = old.as_ref().map_or_else(|| self.next_id(), |c| c.page_id);
        let returning = old.as_ref().and_then(|c| c.return_to);
        let mut c = CompareState::new(id, pair, keys, returning);
        c.view.unit = self.default_unit;
        c.view.stacked = self.default_stacked;
        c.list_open = self.default_list.unwrap_or(true);
        if let Some(old) = old
            && (old.pair.ids == pair.ids || old.pair.ids == [pair.ids[1], pair.ids[0]])
        {
            c.list_open = old.list_open;
            c.view.unit = old.view.unit;
            c.view.stacked = old.view.stacked;
            c.view.horizontal = old.view.horizontal;
            let side = old.view.side;
            let j = usize::from(old.pair.ids[side] == pair.ids[1]);
            c.view.side = j;
            let cursor = old.view.cursor.and_then(|v| {
                if old.pair.ids == pair.ids {
                    old.keys[side]
                        .original(v)
                        .and_then(|p| p.checked_add(keys[j].base))
                } else {
                    Some(v)
                }
            });
            if let Some(v) = cursor {
                c.view.position_at(v);
            }
        }
        self.comparison = Some(c);
        self.enter_comparison();
        Ok(self.submit_compare_accepted(CompareAction::Full, ctx))
    }
    pub fn enter_comparison(&mut self) {
        let Some(c) = &self.comparison else { return };
        if self.active == Some(c.page_id) {
            return;
        }
        let id = c.page_id;
        let returning = self.active;
        self.depart_page();
        let c = self.comparison.as_mut().unwrap();
        c.return_to = returning;
        c.location_revision = operation_id();
        c.reset_verification();
        // A genuine prior read error retains its retry path across reentry.
        if c.read_failed.iter().any(|v| *v) {
            c.needs_retry = true;
        }
        self.active = Some(id);
        self.tab_revision = self.tab_revision.wrapping_add(1);
    }
    pub fn resume_comparison_from_manual(&mut self) {
        let returning = self.comparison.as_ref().and_then(|c| c.return_to);
        self.enter_comparison();
        if let Some(c) = &mut self.comparison {
            c.return_to = returning;
        }
    }
    pub fn leave_comparison(&mut self) {
        let Some(c) = self.comparison.as_ref() else {
            return;
        };
        let id = c
            .return_to
            .filter(|id| self.tabs.iter().any(|t| t.id == *id))
            .unwrap_or(c.pair.ids[0]);
        self.switch(id);
    }
    pub fn compare_changed_manually(
        &mut self,
        prior_selection: u64,
        prior_manual: u64,
        locations: [u64; 2],
    ) {
        let Some(c) = self.comparison.as_mut() else {
            return;
        };
        if c.view.manual_epoch != prior_manual {
            c.location_revision = operation_id();
        }
        for side in 0..2 {
            if c.view.location_epoch[side] != locations[side] {
                c.searches[side].hit = None;
                c.view.hits[side] = None;
            }
        }
        c.reconcile_view_demands();
        if c.view.selection_epoch != prior_selection {
            self.supersede_compare_copy();
        }
    }
    pub fn reconcile_comparison_view(&mut self) {
        if let Some(c) = &mut self.comparison {
            c.reconcile_view_demands();
        }
    }
    pub fn compare_interrupt(&mut self) {
        if let Some(c) = &mut self.comparison {
            c.location_revision = operation_id();
            c.reset_verification();
        }
        if let Some(r) = &self.comparison_reading {
            r.job.cancel();
        }
        self.supersede_compare_copy();
    }
    // Option reads use the existing verified comparison source, never
    // the ordinary active tab or another side's bytes.
    pub(crate) fn option_compare_tab(&self, side: usize) -> Option<&Tab> {
        let c = self
            .comparison
            .as_ref()
            .filter(|_| self.comparison_active())?;
        let key = *c.keys.get(side)?;
        if self.checking_pair()
            || !c.source_ready(side)
            || c.read_failed[side]
            || c.suspended_read[side].is_some()
        {
            return None;
        }
        self.tabs.iter().find(|t| key.matches(t))
    }

    // Picker ownership may survive a temporary focus recheck, but never a
    // failed, cancelled or replaced comparison. This is not read authority.
    pub(crate) fn option_compare_picker_tab(&self, side: usize) -> Option<&Tab> {
        let c = self.comparison().filter(|_| self.comparison_active())?;
        if self.edit_blocked()
            || !self.compare_round_valid()
            || c.retry_needed()
            || c.read_failed.iter().any(|failed| *failed)
            || c.keys.iter().any(|key| {
                !self.tabs.iter().any(|t| {
                    key.matches(t)
                        && t.error.is_none()
                        && (t.can_edit() || !t.has_external_notice())
                })
            })
        {
            return None;
        }
        self.tabs.iter().find(|t| c.keys[side].matches(t))
    }

    pub(crate) fn option_compare_picker_verified(&self) -> bool {
        self.compare_valid() && !self.comparison_rechecking()
    }

    pub(crate) fn retire_option_compare_source(&mut self, id: DocumentId) {
        if let Some(c) = &mut self.comparison
            && let Some(side) = c.pair.ids.iter().position(|&source| source == id)
        {
            c.read_failed[side] = true;
            c.verified[side] = false;
            c.view_cache[side] = None;
            c.cursor_cache[side] = None;
            c.needs_retry = true;
            c.refresh_summary();
        }
    }

    pub fn compare_cell(&self, side: usize, byte: u64) -> Cell {
        if self.checking_pair() {
            return Cell::Unavailable;
        }
        let Some(c) = self.comparison.as_ref() else {
            return Cell::Outside;
        };
        let k = c.keys[side];
        let Some(orig) = k.original(byte) else {
            return Cell::Outside;
        };
        let Some(t) = self
            .tabs
            .iter()
            .find(|t| k.id == t.id && t.core_id == k.core)
        else {
            return Cell::Unavailable;
        };
        if !k.matches(t) {
            return Cell::Unavailable;
        }
        if let Some(doc) = t.doc.as_ref().filter(|d| d.can_edit()) {
            return doc.editable_byte(orig).map_or(Cell::Gap, Cell::Data);
        }
        if c.read_failed[side] {
            return Cell::Unavailable;
        }
        if !c.verified[side] {
            return Cell::Pending;
        }
        let cell = c.view_cache[side]
            .as_ref()
            .map_or(Cell::Pending, |v| v.cell(orig));
        if cell == Cell::Pending {
            c.cursor_cache[side].as_ref().map_or(cell, |v| v.cell(orig))
        } else {
            cell
        }
    }
    pub(super) fn compare_request_valid(&self, q: &CompareRequest) -> bool {
        self.comparison.as_ref().is_some_and(|c| {
            c.page_id == q.page
                && c.revision == q.revision
                && c.keys == q.keys
                && q.keys
                    .iter()
                    .all(|k| self.tabs.iter().any(|t| k.matches(t)))
                && match &q.action {
                    CompareAction::Full => q.full_revision == c.full_revision,
                    CompareAction::Page { round, .. } => c
                        .result
                        .as_ref()
                        .is_some_and(|r| Arc::ptr_eq(r, round) && !r.invalidated()),
                    CompareAction::Search {
                        side,
                        generation,
                        origin,
                        range,
                        ..
                    } => {
                        c.searches[*side].generation == *generation
                            && c.result_total().is_some()
                            && origin.is_none_or(|p| {
                                c.searches[*side]
                                    .list
                                    .as_ref()
                                    .and_then(|l| l.origin(*range))
                                    .is_some_and(|o| o.same_session(p))
                            })
                    }
                }
        })
    }
    fn request_for_compare(&self, action: CompareAction) -> Option<CompareRequest> {
        let c = self.comparison.as_ref()?;
        Some(CompareRequest {
            page: c.page_id,
            revision: c.revision,
            keys: c.keys,
            labels: Arc::new(c.keys.map(|k| {
                self.tabs
                    .iter()
                    .find(|t| t.id == k.id)
                    .map(Tab::source_label)
                    .unwrap_or_default()
            })),
            action,
            full_revision: c.full_revision,
            previous: PreviousAuthority::default(),
        })
    }
    fn compare_already_accepted(&self, q: &CompareRequest) -> bool {
        let Some(c) = self.comparison.as_ref() else {
            return false;
        };
        self.comparing.as_ref().is_some_and(|w| {
            !w.job.signal.cancelled()
                // Full data ownership is independent of viewport freshness;
                // reentry still requires current source verification.
                && (matches!(q.action, CompareAction::Full) || w.freshness == c.freshness)
                && self.compare_request_valid(&w.request)
                && w.request.owns_status(c)
                && w.request.equivalent(q)
        }) || self.queued.as_ref().is_some_and(|w| match &w.action {
            Action::Compare(old) => {
                self.compare_request_valid(old) && old.owns_status(c) && old.equivalent(q)
            }
            _ => false,
        })
    }
    fn submit_compare(&mut self, action: CompareAction, ctx: &egui::Context) {
        let Some(q) = self.request_for_compare(action) else {
            return;
        };
        if self.edit_blocked()
            || !self.compare_request_valid(&q)
            || self.compare_already_accepted(&q)
        {
            return;
        }
        if let Some(waiting) = &self.queued {
            if matches!(&waiting.action,Action::Compare(old) if old.same_purpose(&q)) {
                self.accept_compare_request(q, ctx);
            } else {
                self.record_failure(msg!(
                    "已有等候工作，請先撤回",
                    "A job is waiting. Withdraw it first."
                ));
            }
            return;
        }
        if let Some(incumbent) = self.incumbent() {
            self.compare_prompt = Some(ComparePrompt {
                request: q,
                incumbent,
            });
        } else {
            self.accept_compare_request(q, ctx);
        }
    }
    fn submit_compare_accepted(
        &mut self,
        action: CompareAction,
        ctx: &egui::Context,
    ) -> CompareAcceptance {
        self.request_for_compare(action)
            .map_or(CompareAcceptance::Rejected, |q| {
                self.accept_compare_request(q, ctx)
            })
    }
    fn accept_compare_request(
        &mut self,
        mut q: CompareRequest,
        ctx: &egui::Context,
    ) -> CompareAcceptance {
        if self.edit_blocked() || !self.compare_request_valid(&q) {
            return CompareAcceptance::Rejected;
        }
        if self.compare_already_accepted(&q) {
            return CompareAcceptance::Reused;
        }
        if let Some(waiting) = &self.queued {
            if matches!(&waiting.action,Action::Compare(old) if old.same_purpose(&q)) {
                let waiting = self.queued.take().unwrap();
                self.withdraw_search_waiter(waiting);
            } else {
                self.record_failure(msg!(
                    "已有等候工作，請先撤回",
                    "A job is waiting. Withdraw it first."
                ));
                return CompareAcceptance::Rejected;
            }
        }
        // Only a newly accepted intent can supersede a predecessor. Merely
        // opening and returning from a busy question does not revoke it.
        let c = self.comparison.as_mut().unwrap();
        match &mut q.action {
            CompareAction::Full => {
                // Retry is an intent until accepted. Revoke old view
                // verification only on actual acceptance, never on opening
                // a busy question or rejecting a full waiting queue.
                q.previous.full = Some(c.full_revision);
                c.full_revision = operation_id();
                q.full_revision = c.full_revision;
                c.needs_retry = false;
                c.recompute = false;
                c.read_failed = [false, false];
                c.reset_verification();
            }
            CompareAction::Page {
                locate,
                display_revision,
                location_revision,
                ..
            } => {
                q.previous.display = Some(c.display_revision);
                c.display_revision = operation_id();
                *display_revision = c.display_revision;
                if locate.is_some() {
                    q.previous.location = Some(c.location_revision);
                    c.location_revision = operation_id();
                    *location_revision = c.location_revision;
                }
            }
            CompareAction::Search {
                side,
                query,
                location_revision,
                list_revision,
                ..
            } => {
                if matches!(query, SearchRequest::All | SearchRequest::Page { .. }) {
                    q.previous.search_list = Some(c.searches[*side].list_revision);
                    c.searches[*side].list_revision = operation_id();
                    *list_revision = c.searches[*side].list_revision;
                } else {
                    q.previous.location = Some(c.location_revision);
                    c.location_revision = operation_id();
                    *location_revision = c.location_revision;
                }
            }
        }
        let label = self.compare_labels(Pair {
            ids: q.keys.map(|k| k.id),
            bases: q.keys.map(|k| k.base),
        });
        let incumbent = self.incumbent();
        if incumbent.is_some() || self.compare_source_borrowed(&q) {
            let serial = operation_id();
            self.queued = Some(Waiting {
                serial,
                path: label.into(),
                action: Action::Compare(q),
            });
            CompareAcceptance::Reserved { serial, incumbent }
        } else {
            self.start_compare(q, ctx);
            self.compare_job_id()
                .map_or(CompareAcceptance::FailedToStart, CompareAcceptance::Started)
        }
    }
    pub fn cancel_reserved_comparison_incumbent(
        &mut self,
        acceptance: CompareAcceptance,
        expected: u64,
    ) {
        if let CompareAcceptance::Reserved {
            serial,
            incumbent: Some(owner),
        } = acceptance
            && owner == expected
            && self.incumbent() == Some(expected)
            && self.queued.as_ref().is_some_and(|w| {
                w.serial == serial
                    && matches!(&w.action, Action::Compare(q) if self.compare_request_valid(q))
            })
        {
            self.cancel_incumbent();
        }
    }
    pub fn comparison_pending(&self) -> Option<u64> {
        self.compare_prompt.as_ref().map(|p| p.incumbent)
    }
    pub fn answer_compare(&mut self, choice: Option<bool>, ctx: &egui::Context) {
        let Some(p) = self.compare_prompt.take() else {
            return;
        };
        if let Some(cancel) = choice {
            if cancel && (self.incumbent() != Some(p.incumbent) || !self.can_replace()) {
                return;
            }
            if !self.compare_request_valid(&p.request) || self.queued.is_some() {
                return;
            }
            let accepted = self.accept_compare_request(p.request, ctx);
            if cancel {
                self.cancel_reserved_comparison_incumbent(accepted, p.incumbent);
            }
        }
    }
    pub(super) fn compare_source_borrowed(&self, q: &CompareRequest) -> bool {
        q.keys
            .iter()
            .any(|k| q.protects(k.id) && self.tabs.iter().any(|t| k.matches(t) && t.doc.is_none()))
    }
    pub(super) fn compare_can_start_waiter(&self) -> bool {
        match self.queued.as_ref().map(|r| &r.action) {
            Some(Action::Compare(q)) => {
                !self.compare_request_valid(q) || !self.compare_source_borrowed(q)
            }
            _ => true,
        }
    }
    pub(super) fn start_compare(&mut self, q: CompareRequest, ctx: &egui::Context) {
        if !self.compare_request_valid(&q) {
            self.record_failure(msg!(
                "等候比較的目標已變更",
                "Waiting comparison target changed"
            ));
            return;
        }
        let key = q.keys;
        let freshness = self.comparison.as_ref().unwrap().freshness;
        let label = self.compare_labels(Pair {
            ids: key.map(|k| k.id),
            bases: key.map(|k| k.base),
        });
        let result = (|| -> Result<_, Error> {
            let lookup = |side: usize| {
                self.tabs
                    .iter()
                    .find(|t| key[side].matches(t))
                    .and_then(|t| t.doc.as_ref())
                    .ok_or(Error::InvalidRange)
            };
            match &q.action {
                CompareAction::Search {
                    side,
                    query,
                    range,
                    text,
                    ..
                } => {
                    let source = lookup(*side)?.search_source();
                    let (query, range, text) = (*query, *range, text.clone());
                    Ok(task(ctx, "compare-search", move |c| {
                        CompareResult::Search(source.search(range, &text, query, c))
                    }))
                }
                CompareAction::Full => {
                    let a = lookup(0)?.compare_source(key[0].base)?;
                    let b = lookup(1)?.compare_source(key[1].base)?;
                    Ok(task(ctx, "compare-scan", move |c| {
                        CompareResult::Full(compare(a, b, c))
                    }))
                }
                CompareAction::Page {
                    round,
                    from,
                    direction,
                    target,
                    ..
                } => {
                    let a = lookup(0)?.compare_source(key[0].base)?;
                    let b = lookup(1)?.compare_source(key[1].base)?;
                    let known = self.comparison.as_ref().and_then(|s| s.known_page(*target));
                    let (round, from, direction) = (round.clone(), from.clone(), *direction);
                    Ok(task(ctx, "compare-page", move |c| {
                        CompareResult::Page(round.page_checked(
                            a,
                            b,
                            from.get(&round),
                            direction,
                            known.as_ref().map(|p| p.get(&round)),
                            c,
                        ))
                    }))
                }
            }
        })();
        match result {
            Ok(Ok(job)) => {
                self.tabs
                    .iter_mut()
                    .filter(|t| q.protects(t.id))
                    .for_each(|t| t.search_busy = true);
                self.comparing = Some(Comparing {
                    job,
                    request: q,
                    label,
                    freshness,
                });
            }
            _ => {
                if let Some(c) = &mut self.comparison {
                    c.needs_retry = true;
                    c.set_status(msg!(
                        "無法開始比較工作，請重試",
                        "Cannot start comparison work. Retry."
                    ))
                }
                self.record_failure(msg!("無法開始比較工作", "Cannot start comparison work"));
            }
        }
    }
    pub fn compare_retry(&mut self, ctx: &egui::Context) {
        if self.compare_round_valid()
            && self.comparison.as_ref().is_some_and(|c| {
                c.read_failed.iter().any(|v| *v) || c.suspended_read.iter().any(Option::is_some)
            })
        {
            let c = self.comparison.as_mut().unwrap();
            c.read_failed = [false, false];
            c.reset_verification();
            c.needs_retry = false;
            self.demand_comparison_view(ctx);
            return;
        }
        self.submit_compare(CompareAction::Full, ctx);
    }
    pub fn compare_nav(&mut self, back: bool, ctx: &egui::Context) {
        if !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_mut().unwrap();
        let r = c.result.as_ref().unwrap();
        let rank = match c.located.as_ref() {
            None if back => None,
            None if r.total() > 0 => Some(0),
            Some((n, _)) if back => n.checked_sub(1),
            Some((n, _)) => n.checked_add(1).filter(|v| *v < r.total()),
            _ => None,
        };
        let Some(rank) = rank else {
            c.set_status(if back {
                msg!("沒有上一段差異", "No previous difference")
            } else {
                msg!("沒有下一段差異", "No next difference")
            });
            return;
        };
        let from = c
            .located
            .as_ref()
            .map_or(PageRef::First, |(_, p)| p.clone());
        let target = rank / 200 * 200;
        if from.offset(r) == target {
            c.location_revision = operation_id();
            c.display_revision = operation_id();
            c.locate(rank, from.clone());
            c.adopt_page(from);
            self.supersede_compare_copy();
            return;
        }
        let action = CompareAction::Page {
            round: r.clone(),
            from,
            direction: if back {
                CompareDirection::Previous
            } else {
                CompareDirection::Next
            },
            target,
            locate: Some(rank),
            display_revision: c.display_revision,
            location_revision: c.location_revision,
            manual_epoch: c.view.manual_epoch,
        };
        self.submit_compare(action, ctx);
    }
    pub fn compare_flip(&mut self, back: bool, ctx: &egui::Context) {
        if !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_mut().unwrap();
        let r = c.result.as_ref().unwrap();
        let Some(from) = c.displayed.clone() else {
            return;
        };
        let offset = from.offset(r);
        let target = if back {
            offset.checked_sub(200)
        } else {
            offset.checked_add(200).filter(|v| *v < r.total())
        };
        let Some(target) = target else { return };
        let action = CompareAction::Page {
            round: r.clone(),
            from,
            direction: if back {
                CompareDirection::Previous
            } else {
                CompareDirection::Next
            },
            target,
            locate: None,
            display_revision: c.display_revision,
            location_revision: c.location_revision,
            manual_epoch: c.view.manual_epoch,
        };
        self.submit_compare(action, ctx);
    }
    pub fn compare_locate(&mut self, rank: u64) {
        if !self.comparison_active() || !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_mut().unwrap();
        let Some(p) = c.displayed.clone() else { return };
        let r = c.result.as_ref().unwrap();
        if rank < p.offset(r) || rank - p.offset(r) >= p.get(r).ranges().len() as u64 {
            return;
        }
        c.location_revision = operation_id();
        c.display_revision = operation_id();
        c.locate(rank, p.clone());
        c.adopt_page(p);
        self.supersede_compare_copy();
    }
    pub fn compare_search_step(&mut self, back: bool, ctx: &egui::Context) {
        if !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_mut().unwrap();
        let side = c.view.side;
        let k = c.keys[side];
        let s = &mut c.searches[side];
        if s.stale_scope {
            return;
        }
        let Some(range) = s
            .fixed
            .or(Some(k.aligned))
            .and_then(|r| k.original_range(r))
            .filter(|r| !r.is_empty())
        else {
            return;
        };
        let p = if let Some(hit) = s.hit {
            if back {
                hit.start().checked_sub(1)
            } else {
                hit.start().checked_add(1)
            }
        } else if s.fixed.is_some() {
            Some(if back { range.end() - 1 } else { range.start() })
        } else {
            let cur = c.view.cursor.unwrap_or(k.aligned.start());
            if cur < k.aligned.start() {
                (!back).then_some(range.start())
            } else if cur >= k.aligned.end() {
                back.then_some(range.end() - 1)
            } else {
                k.original(cur)
            }
        };
        let Some(p) = p else {
            s.status = if back {
                msg!("沒有上一筆", "No previous match")
            } else {
                msg!("沒有下一筆", "No next match")
            };
            return;
        };
        let query = if back {
            SearchRequest::Previous(p)
        } else {
            SearchRequest::Next(p)
        };
        self.compare_search_submit(query, 0, ctx);
    }
    pub fn compare_search_page(&mut self, action: PageAction, ctx: &egui::Context) {
        let Some(c) = self.comparison.as_ref() else {
            return;
        };
        let s = &c.searches[c.view.side];
        let k = c.keys[c.view.side];
        let Some(range) = k.original_range(s.fixed.unwrap_or(k.aligned)) else {
            return;
        };
        if let Some((q, offset)) = s.list.as_ref().and_then(|l| l.page_target(action, range)) {
            self.compare_search_submit(q, offset, ctx)
        }
    }
    pub fn compare_search_submit(
        &mut self,
        query: SearchRequest,
        offset: u64,
        ctx: &egui::Context,
    ) {
        if !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_mut().unwrap();
        let side = c.view.side;
        let k = c.keys[side];
        let s = &c.searches[side];
        if s.stale_scope {
            return;
        }
        let Some(range) = k.original_range(s.fixed.unwrap_or(k.aligned)) else {
            return;
        };
        let origin = match query {
            SearchRequest::Page { .. } => s.list.as_ref().and_then(|l| l.origin(range)),
            _ => None,
        };
        if matches!(query, SearchRequest::Page { .. }) && origin.is_none() {
            return;
        }
        let action = CompareAction::Search {
            side,
            query,
            offset,
            range,
            text: s.text.clone(),
            origin,
            generation: s.generation,
            list_revision: s.list_revision,
            location_revision: c.location_revision,
            manual_epoch: c.view.manual_epoch,
        };
        self.submit_compare(action, ctx);
    }
    pub fn compare_search_locate(&mut self, side: usize, list_id: u64, index: usize) {
        if !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_mut().unwrap();
        if side != c.view.side {
            return;
        }
        let s = &mut c.searches[side];
        let Some(l) = s.list.as_ref().filter(|l| l.id == list_id) else {
            return;
        };
        let Some(range) = l
            .starts
            .get(index)
            .and_then(|&start| ByteRange::from_len(start, l.length).ok())
        else {
            return;
        };
        let Some(aligned) = c.keys[side].aligned_range(range) else {
            return;
        };
        s.hit = Some(range);
        c.location_revision = operation_id();
        c.view.position_hit(aligned);
        c.view.hits[side] = Some(aligned);
        c.reconcile_view_demands();
        self.supersede_compare_copy();
    }
    fn invalidate_compare_side(&mut self, key: SourceKey, reason: Message) {
        if !self
            .tabs
            .iter()
            .any(|t| key.belongs_to(t) && t.permission == Permission::CapacityReadOnly)
        {
            return;
        }
        self.promote_read(key.id);
        let t = self.tabs.iter_mut().find(|t| t.id == key.id).unwrap();
        t.invalidate();
        t.error = Some(ReadFailure::Reported(reason));
        if let Some(r) = &self.reading
            && r.key.id == key.id
        {
            r.job.cancel()
        }
        if let Some(r) = &self.comparison_reading
            && r.key.id == key.id
        {
            r.job.cancel()
        }
        if self
            .comparison_copy
            .is_some_and(|o| o.keys.iter().any(|k| k.id == key.id && k.core == key.core))
        {
            self.supersede_compare_copy();
        }
    }
    fn compare_failure(&mut self, q: &CompareRequest, e: CompareFailure) {
        let ordinary_cancel = e
            .primary
            .as_ref()
            .is_some_and(|p| matches!(p.error, Error::Cancelled))
            && e.verification.iter().all(Option::is_none)
            && !e.discard;
        if e.discard
            && self
                .comparison
                .as_ref()
                .is_some_and(|c| c.page_id == q.page && c.revision == q.revision)
        {
            let c = self.comparison.as_mut().unwrap();
            c.clear_round();
            c.needs_retry = true;
            c.set_status(msg!(
                "比較結果矛盾，請重新比較",
                "Comparison inconsistent. Compare again."
            ));
        }
        let reopen = e.reopen;
        for (side, reopen) in reopen.into_iter().enumerate() {
            if reopen {
                self.invalidate_compare_side(
                    q.keys[side],
                    msg!(
                        "來源失效，請重新檢查並重載",
                        "Source invalid. Check again and reload."
                    ),
                )
            }
        }
        if let Some(c) = &mut self.comparison
            && q.owns_status(c)
        {
            c.set_status(if ordinary_cancel {
                msg!("比較已取消", "Comparison cancelled")
            } else {
                msg!("比較失敗，請重試", "Comparison failed. Retry.")
            });
            c.needs_retry = c.result_total().is_none() || c.read_failed.iter().any(|v| *v);
        }
        if !ordinary_cancel {
            if let Some(p) = e.primary
                && !matches!(p.error, Error::Cancelled)
            {
                self.unseen_transfer_failure(Message::new(|lang| {
                    let source = match p.side {
                        Some(CompareSide::A) => format!("A · {}", q.labels[0].get(lang)),
                        Some(CompareSide::B) => format!("B · {}", q.labels[1].get(lang)),
                        None => lang.text("比較", "Comparison").into(),
                    };
                    let stage = crate::app::stage_label(lang, p.stage);
                    let address = p
                        .address
                        .map(|a| tr!(lang, " · 原始位址 0x{a:X}", " · Original address 0x{a:X}"))
                        .unwrap_or_default();
                    let err = lang.error(&p.error);
                    // Keep the precise structured stage code in the
                    // English diagnostic and use translated stage text.
                    match lang {
                        Lang::Zh => format!("比較失敗 · {source} · {stage}{address} · {err}"),
                        Lang::En => format!(
                            "Comparison failed · {source} · {stage} ({:?}){address} · {err}",
                            p.stage
                        ),
                    }
                }));
            }
            for (i, e) in e.verification.into_iter().enumerate() {
                if let Some(e) = e {
                    let side = if i == 0 { "A" } else { "B" };
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "查驗來源失敗 · {side} · {} · {}",
                        "Source verification failed · {side} · {} · {}",
                        q.labels[i].get(lang),
                        lang.error(&e)
                    ))
                }
            }
            if e.discard {
                self.unseen_transfer_failure(msg!(
                    "比較結果矛盾，請重新比較",
                    "Comparison inconsistent. Compare again."
                ))
            }
        }
    }
    pub(super) fn poll_compare(&mut self, ctx: &egui::Context) {
        if self.checking_pair() {
            return;
        }
        self.reconcile_comparison_view();
        if self.comparing.as_ref().is_some_and(|w| w.job.finished()) {
            let w = self.comparing.take().unwrap();
            let q = w.request;
            let cancelled = w.job.signal.cancelled();
            self.tabs
                .iter_mut()
                .filter(|t| q.protects(t.id))
                .for_each(|t| t.search_busy = false);
            let active = self.comparison_active() && !self.edit_blocked();
            let valid = self.compare_request_valid(&q);
            match w.job.join.join() {
                Ok(CompareResult::Full(Err(e)) | CompareResult::Page(Err(e))) => {
                    self.compare_failure(&q, e)
                }
                Ok(CompareResult::Full(Ok(r))) if valid && !cancelled => {
                    let sources = r.sources();
                    if !sources.into_iter().zip(q.keys).all(|(source, key)| {
                        source.id() == key.core
                            && source.version() == key.version
                            && source.bin_base() == key.base
                            && source.bounds() == key.bounds
                            && source.aligned_bounds() == key.aligned
                    }) {
                        self.unseen_transfer_failure(msg!(
                            "比較來源不符",
                            "Comparison source mismatch"
                        ));
                        if let Some(c) = &mut self.comparison {
                            c.set_status(msg!("比較來源不符", "Comparison source mismatch"));
                            c.needs_retry = true;
                        }
                        return;
                    }
                    let c = self.comparison.as_mut().unwrap();
                    if c.result.is_some() {
                        c.retire_round_authority();
                    }
                    c.displayed = r.first().map(|_| PageRef::First);
                    c.result = Some(Arc::new(r));
                    if c.freshness == w.freshness {
                        c.verified = c.read_failed.map(|failed| !failed);
                    }
                    c.publish_summary();
                    // A parallel visible read can fail even while the
                    // independent scan succeeds. Do not hide its retry.
                    c.needs_retry = c.read_failed.iter().any(|v| *v);
                    c.recompute = false;
                }
                Ok(CompareResult::Page(Ok(Some(p)))) if valid && !cancelled => {
                    let c = self.comparison.as_mut().unwrap();
                    if let CompareAction::Page {
                        target,
                        locate,
                        display_revision,
                        location_revision,
                        manual_epoch,
                        ..
                    } = q.action
                        && p.offset() == target
                    {
                        let r = PageRef::Other(Arc::new(p));
                        let can_locate = active
                            && c.freshness == w.freshness
                            && c.current_verification()
                            && c.location_revision == location_revision
                            && c.view.manual_epoch == manual_epoch;
                        if let Some(rank) = locate.filter(|_| can_locate) {
                            c.locate(rank, r.clone());
                        }
                        if c.display_revision == display_revision {
                            c.adopt_page(r);
                        }
                        if locate.is_some() && can_locate {
                            self.supersede_compare_copy();
                        }
                    }
                }
                Ok(CompareResult::Search(r)) => {
                    let current_focus = self
                        .comparison
                        .as_ref()
                        .is_some_and(|c| c.freshness == w.freshness && c.current_verification());
                    self.collect_compare_search(q, r, valid, cancelled, active && current_focus)
                }
                Err(_) => {
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "比較工作異常結束 · A · {} / B · {}",
                        "Comparison worker ended unexpectedly · A · {} / B · {}",
                        q.labels[0].get(lang),
                        q.labels[1].get(lang)
                    ));
                    if valid
                        && let Some(c) = &mut self.comparison
                        && q.owns_status(c)
                    {
                        c.set_status(msg!(
                            "比較工作異常結束，請重試",
                            "Comparison worker ended unexpectedly. Retry."
                        ));
                        c.needs_retry =
                            c.result_total().is_none() || c.read_failed.iter().any(|v| *v);
                    }
                }
                _ => {
                    if valid
                        && cancelled
                        && let Some(c) = &mut self.comparison
                        && q.owns_status(c)
                    {
                        c.set_status(msg!("已取消", "Cancelled"));
                        c.needs_retry =
                            c.result_total().is_none() || c.read_failed.iter().any(|v| *v);
                    }
                }
            }
        }
        self.poll_compare_read();
        self.reconcile_comparison(ctx);
        self.check_visible_comparison();
        if let Some(c) = &mut self.comparison {
            c.refresh_summary();
        }
    }
    fn check_visible_comparison(&mut self) {
        if !self.comparison_active() || !self.compare_valid() {
            return;
        }
        let c = self.comparison.as_ref().unwrap();
        let r = c.result.as_ref().unwrap();
        let mut pages: Vec<&ComparePage> = r.first().into_iter().collect();
        for p in c
            .displayed
            .iter()
            .chain(c.previous.iter())
            .chain(c.located.iter().map(|(_, p)| p))
        {
            let p = p.get(r);
            if !pages.iter().any(|q| q.offset() == p.offset()) {
                pages.push(p)
            }
        }
        pages.sort_by_key(|p| p.offset());
        let visible = c.view.union_bounds();
        let lo = c.view.top.saturating_mul(16).max(visible.start());
        let hi = c
            .view
            .top
            .saturating_add(c.view.visible_rows)
            .saturating_mul(16)
            .min(visible.end());
        let value = |cell: Cell| match cell {
            Cell::Data(b) => Some(Some(b)),
            Cell::Gap | Cell::Outside => Some(None),
            _ => None,
        };
        let contradiction = (lo..hi).any(|b| {
            let (Some(a), Some(z)) = (
                value(self.compare_cell(0, b)),
                value(self.compare_cell(1, b)),
            ) else {
                return false;
            };
            let different = bineditor_tool_core::cells_differ(a, z);
            if r.total() == 0 {
                return different;
            }
            pages.iter().any(|p| {
                let ranges = p.ranges();
                if ranges.iter().any(|r| r.start() <= b && b < r.end()) {
                    return !different;
                }
                let known_equal = (p.offset() == 0 && b < ranges[0].start())
                    || (p.offset() + ranges.len() as u64 == r.total()
                        && b >= ranges.last().unwrap().end())
                    || ranges
                        .windows(2)
                        .any(|w| w[0].end() <= b && b < w[1].start());
                known_equal && different
            }) || different
                && pages.windows(2).any(|w| {
                    w[0].offset() + w[0].ranges().len() as u64 == w[1].offset()
                        && w[0].ranges().last().unwrap().end() <= b
                        && b < w[1].ranges()[0].start()
                })
        });
        if contradiction {
            let c = self.comparison.as_mut().unwrap();
            c.clear_round();
            c.needs_retry = true;
            c.set_status(msg!(
                "可見資料與比較結果矛盾，請重新比較",
                "Visible data conflict with comparison. Compare again."
            ));
            if let Some(w) = &self.comparing {
                w.job.cancel()
            }
            self.supersede_compare_copy();
            self.unseen_transfer_failure(msg!(
                "可見資料與比較結果矛盾",
                "Visible data conflict with comparison"
            ));
        }
    }
    fn collect_compare_search(
        &mut self,
        q: CompareRequest,
        result: Result<SearchResult, SearchFailure>,
        valid: bool,
        cancelled: bool,
        active: bool,
    ) {
        let CompareAction::Search {
            side,
            query,
            offset,
            range,
            origin,
            list_revision,
            location_revision,
            manual_epoch,
            ..
        } = q.action
        else {
            return;
        };
        let k = q.keys[side];
        match result {
            Err(e) => {
                if matches!(e.error, Error::SourceChanged | Error::SourceCheck(_))
                    || e.verification.is_some()
                {
                    self.invalidate_compare_side(
                        k,
                        msg!(
                            "來源失效，請重新檢查並重載",
                            "Source invalid. Check again and reload."
                        ),
                    );
                }
                if !matches!(e.error, Error::Cancelled) {
                    let label = q.labels[side].clone();
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "搜尋失敗 · {} · {}",
                        "Search failed · {} · {}",
                        label.get(lang),
                        lang.error(&e.error)
                    ));
                }
                if let Some(e) = e.verification {
                    let label = q.labels[side].clone();
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "查驗失敗 · {} · {}",
                        "Verification failed · {} · {}",
                        label.get(lang),
                        lang.error(&e)
                    ));
                }
            }
            Ok(r) => {
                let consistent = search::compare_batch_consistent(
                    query,
                    offset,
                    range,
                    origin,
                    &r,
                    self.comparison
                        .as_ref()
                        .and_then(|c| c.searches[side].list.as_ref()),
                );
                if !consistent {
                    if self.tabs.iter().any(|t| {
                        t.core_id == k.core && t.permission == Permission::CapacityReadOnly
                    }) {
                        self.invalidate_compare_side(
                            k,
                            msg!(
                                "搜尋結果與來源不符，請重新檢查並重載",
                                "Search inconsistent. Check again and reload."
                            ),
                        )
                    } else if valid && let Some(c) = &mut self.comparison {
                        c.searches[side].changed();
                    }
                    self.unseen_transfer_failure(msg!(
                        "搜尋結果矛盾",
                        "Search result inconsistent"
                    ));
                    return;
                }
                if !valid || cancelled {
                    return;
                }
                let c = self.comparison.as_mut().unwrap();
                let s = &mut c.searches[side];
                if matches!(query, SearchRequest::All | SearchRequest::Page { .. }) {
                    if s.list_revision != list_revision {
                        return;
                    }
                    let total = origin.map(|o| o.total).or(r.total).unwrap();
                    s.list = Some(search::make_compare_list(origin, offset, r, total));
                    s.status = msg!(lang, "共 {total} {}", "{total} {}", lang.match_unit(total));
                } else if let Some(&a) = r.starts.first() {
                    if active
                        && c.view.side == side
                        && c.location_revision == location_revision
                        && c.view.manual_epoch == manual_epoch
                    {
                        let original = ByteRange::from_len(a, r.length).unwrap();
                        if let Some(aligned) = k.aligned_range(original) {
                            s.hit = Some(original);
                            let a = aligned.start();
                            s.status = msg!("找到 · 0x{a:X}", "Match · 0x{a:X}");
                            c.view.hits[side] = Some(aligned);
                            c.view.position_hit(aligned);
                            c.reconcile_view_demands();
                            self.supersede_compare_copy();
                        }
                    } else {
                        s.status = msg!("找到，未定位", "Match found, cursor unchanged")
                    }
                } else {
                    s.status = if matches!(query, SearchRequest::Previous(_)) {
                        msg!("沒有上一筆", "No previous match")
                    } else {
                        msg!("沒有下一筆", "No next match")
                    }
                }
            }
        }
    }
    pub(super) fn reconcile_comparison(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.comparison else { return };
        let current = self.pair_keys(c.pair);
        match current {
            Err(_) => {
                if c.result.is_some() || !c.needs_retry {
                    let c = self.comparison.as_mut().unwrap();
                    c.clear_round();
                    c.needs_retry = true;
                    c.recompute = false;
                    c.set_status(msg!(
                        "來源失效，請重新檢查並重載",
                        "Source invalid. Check again and reload."
                    ));
                    self.supersede_compare_copy();
                    if let Some(w) = &self.comparing {
                        w.job.cancel()
                    }
                }
            }
            Ok(keys) if keys != c.keys => {
                let c = self.comparison.as_mut().unwrap();
                c.keys = keys;
                c.view.set_bounds(keys.map(|k| k.aligned));
                c.clear_round();
                c.set_status(msg!(
                    "內容已變更，需重新比較",
                    "Content changed. Compare again."
                ));
                c.recompute = true;
                c.needs_retry = false;
                self.supersede_compare_copy();
                if let Some(w) = &self.comparing {
                    w.job.cancel()
                }
            }
            Ok(_) if c.result.as_ref().is_some_and(|r| r.invalidated()) => {
                let c = self.comparison.as_mut().unwrap();
                c.clear_round();
                c.needs_retry = true;
                self.supersede_compare_copy();
            }
            _ => {}
        }
        if self.comparison_active()
            && self.comparison.as_ref().is_some_and(|c| c.recompute)
            && !self.open_incumbent()
            && self.queued.is_none()
            && !self.edit_blocked()
        {
            self.comparison.as_mut().unwrap().recompute = false;
            self.submit_compare(CompareAction::Full, ctx);
        }
    }
    pub fn set_inspecting(&mut self, open: bool) {
        if let Some(c) = self.comparison.as_mut() {
            c.inspecting = open;
        }
        if let Some(t) = self.active_tab_mut() {
            t.inspecting = open;
        }
    }
    pub fn demand_comparison_view(&mut self, ctx: &egui::Context) {
        self.reconcile_comparison_view();
        if !self.comparison_active()
            || self.edit_blocked()
            || self.reading.is_some()
            || self.comparison_reading.is_some()
            || self.pending_copy.is_some()
        {
            return;
        }
        let handing_off = self
            .comparison
            .as_ref()
            .unwrap()
            .keys
            .map(|k| self.compare_waiter_needs(k.id));
        let c = self.comparison.as_mut().unwrap();
        for side in 0..2 {
            let key = c.keys[side];
            let Some(t) = self.tabs.iter_mut().find(|t| key.matches(t)) else {
                continue;
            };
            if t.can_edit() {
                c.verified[side] = true;
                continue;
            }
            if c.read_failed[side] {
                continue;
            }
            let (generation, desired) = c.desired_read[side].expect("reconciled demand");
            if c.suspended_read[side] == Some(generation) {
                continue;
            }
            let range = desired.range;
            let cursor = desired
                .cursor
                .filter(|&b| c.cursor_cache[side].as_ref().is_none_or(|v| v.range != b));
            let count = desired
                .count
                .filter(|r| !c.count_cache[side].is_some_and(|(old, _)| old == *r));
            if c.verified[side]
                && c.view_cache[side]
                    .as_ref()
                    .is_some_and(|v| v.range == range)
                && cursor.is_none()
                && count.is_none()
            {
                continue;
            }
            let demand = CompareReadDemand {
                range,
                count,
                cursor,
            };
            if handing_off[side] {
                continue;
            }
            let Some(doc) = t.doc.take() else { continue };
            let slot = Arc::new(Mutex::new(Some(doc)));
            let worker = slot.clone();
            match task(ctx, "compare-visible", move |control| {
                let mut doc = worker.lock().unwrap().take().unwrap();
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    doc.read_with_control(range, ReadMode::Visible, control)
                        .and_then(|f| {
                            let view = View::from_fragments(range, f);
                            let count = count
                                .map(|r| doc.defined_in(r, control).map(|n| (r, n)))
                                .transpose()?;
                            let cursor = cursor
                                .map(|r| {
                                    doc.read_with_control(r, ReadMode::Visible, control)
                                        .map(|f| View::from_fragments(r, f))
                                })
                                .transpose()?;
                            Ok((view, count, cursor))
                        })
                }))
                .unwrap_or_else(|_| {
                    Err(Error::Io {
                        operation: "comparison visible reader panic",
                        source: std::io::Error::other("worker panic"),
                    })
                });
                (doc, r)
            }) {
                Ok(job) => {
                    self.comparison_reading = Some(CompareReading {
                        page: c.page_id,
                        freshness: c.freshness,
                        side,
                        key,
                        demand,
                        generation,
                        label: t.source_label(),
                        job,
                    });
                    break;
                }
                Err(e) => {
                    t.doc = slot.lock().unwrap().take();
                    c.read_failed[side] = true;
                    c.needs_retry = true;
                    c.verified[side] = false;
                    c.refresh_summary();
                    self.record_failure(msg!("無法開始讀取：{e}", "Cannot start read: {e}"));
                    break;
                }
            }
        }
    }
    fn poll_compare_read(&mut self) {
        if !self
            .comparison_reading
            .as_ref()
            .is_some_and(|r| r.job.finished())
        {
            return;
        }
        let r = self.comparison_reading.take().unwrap();
        let cancelled = r.job.signal.cancelled();
        let owns_demand = self.comparison.as_ref().is_some_and(|c| c.owns_read(&r));
        match r.job.join.join() {
            Ok((doc, result)) => {
                let same = self.tabs.iter().any(|t| r.key.matches(t));
                let lost = doc.source_invalid()
                    || matches!(result, Err(Error::SourceChanged | Error::SourceCheck(_)));
                if lost {
                    self.invalidate_compare_side(
                        r.key,
                        msg!(
                            "來源失效，請重新檢查並重載",
                            "Source invalid. Check again and reload."
                        ),
                    );
                } else if let Some(t) = self
                    .tabs
                    .iter_mut()
                    .find(|t| r.key.belongs_to(t) && (!t.invalid || t.paused) && t.doc.is_none())
                {
                    t.doc = Some(doc)
                }
                match result {
                    Ok((view, count, cursor)) if same && !lost && !cancelled => {
                        if owns_demand && let Some(c) = &mut self.comparison {
                            c.verified[r.side] = true;
                            c.view_cache[r.side] = Some(view);
                            if count.is_some() {
                                c.count_cache[r.side] = count;
                            }
                            if cursor.is_some() {
                                c.cursor_cache[r.side] = cursor;
                            }
                        }
                    }
                    Err(e) if !matches!(e, Error::Cancelled) => {
                        if owns_demand && let Some(c) = &mut self.comparison {
                            c.read_failed[r.side] = true;
                            c.needs_retry = true;
                            c.verified[r.side] = false;
                            c.view_cache[r.side] = None;
                        }
                        self.unseen_transfer_failure(msg!(
                            lang,
                            "讀取失敗 · {} · {}",
                            "Read failed · {} · {}",
                            r.label.get(lang),
                            lang.error(&e)
                        ));
                    }
                    _ if lost => {
                        self.unseen_transfer_failure(msg!(
                            lang,
                            "讀取失敗 · {} · 來源失效，請重新檢查並重載",
                            "Read failed · {} · Source invalid. Check again and reload.",
                            r.label.get(lang)
                        ));
                    }
                    _ => {}
                }
            }
            Err(_) => {
                // This worker owned the original Document. Losing it is a
                // real failure even for an in-memory read-only source, but
                // cannot invalidate any document reopened under a new ID.
                if let Some(t) = self
                    .tabs
                    .iter_mut()
                    .find(|t| r.key.belongs_to(t) && (!t.invalid || t.paused) && t.doc.is_none())
                {
                    t.invalidate();
                    t.error = Some(ReadFailure::Reported(msg!(
                        "讀取工作異常結束，請關閉再開",
                        "Read worker ended unexpectedly. Close and reopen."
                    )));
                }
                self.unseen_transfer_failure(msg!(
                    lang,
                    "讀取工作異常結束 · {}",
                    "Read worker ended unexpectedly · {}",
                    r.label.get(lang)
                ));
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn hold_initial_comparison_for_test(
        &mut self,
        ctx: &egui::Context,
    ) -> std::sync::mpsc::Sender<()> {
        assert!(self.comparison_active());
        assert!(self.comparison().unwrap().result_total().is_none());
        let Comparing {
            request,
            job,
            label,
            freshness,
        } = self.comparing.take().expect("initial Full");
        assert!(matches!(request.action, CompareAction::Full));
        let signal = job.signal.clone();
        let result = job.join.join().unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let job = task_with_signal(ctx, "held-initial-comparison", signal, move |_| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            result
        })
        .unwrap();
        self.comparing = Some(Comparing {
            request,
            job,
            label,
            freshness,
        });
        release
    }
    #[cfg(test)]
    pub(crate) fn hold_comparison_progress_for_test(
        &mut self,
        ctx: &egui::Context,
    ) -> std::sync::mpsc::Sender<()> {
        assert!(self.compare_valid() && !self.open_incumbent());
        let request = self.request_for_compare(CompareAction::Full).unwrap();
        let source = |side: usize| {
            let k = request.keys[side];
            self.tabs
                .iter()
                .find(|t| k.matches(t))
                .unwrap()
                .doc
                .as_ref()
                .unwrap()
                .compare_source(k.base)
                .unwrap()
        };
        let (a, b) = (source(0), source(1));
        let freshness = self.comparison.as_ref().unwrap().freshness;
        let signal = Arc::new(Signal {
            id: operation_id(),
            since: Instant::now() - Duration::from_millis(500),
            progress: Mutex::new(None),
            shown: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let (release, wait) = std::sync::mpsc::channel();
        let job = task_with_signal(ctx, "held-comparison", signal, move |control| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            CompareResult::Full(compare(a, b, control))
        })
        .unwrap();
        self.tabs
            .iter_mut()
            .filter(|t| request.protects(t.id))
            .for_each(|t| t.search_busy = true);
        self.comparing = Some(Comparing {
            request,
            label: "A / B".to_owned(),
            job,
            freshness,
        });
        release
    }
    // Keep the shown flag and progress report tied to the same selected
    // job, including when only a comparison scan or visible read exists.
    pub(super) fn compare_progress_signal(&self) -> Option<(&Arc<Signal>, bool)> {
        if let Some(w) = &self.comparing {
            Some((&w.job.signal, w.job.finished()))
        } else if self.opening.is_none()
            && self.calculation.is_none()
            && self.searching.is_none()
            && self.edit_work.is_none()
        {
            self.comparison_reading
                .as_ref()
                .map(|r| (&r.job.signal, r.job.finished()))
        } else {
            None
        }
    }
    pub(super) fn compare_progress(&self, now: Instant) -> Option<ProgressReport> {
        let (signal, operation, source) = if let Some(w) = &self.comparing {
            (&w.job.signal, w.request.label(self.lang), w.label.clone())
        } else if let Some(r) = &self.comparison_reading {
            (
                &r.job.signal,
                self.lang.text("讀取中", "Reading"),
                self.tab_label(r.key.id),
            )
        } else {
            return None;
        };
        let elapsed = now.saturating_duration_since(signal.since);
        if elapsed < Duration::from_millis(300) && !signal.cancelled() {
            return None;
        }
        Some(ProgressReport {
            id: signal.id,
            serial: None,
            operation,
            cancellable: true,
            opening: false,
            editing: false,
            source,
            full_path: None,
            value: signal.progress.try_lock().ok().and_then(|p| *p),
            elapsed,
            cancelling: signal.cancelled(),
        })
    }
    pub(super) fn withdraw_comparison(&mut self, q: CompareRequest) {
        if self
            .comparison
            .as_ref()
            .is_some_and(|c| c.page_id == q.page && c.revision == q.revision)
        {
            let c = self.comparison.as_mut().unwrap();
            // A waiting request has reserved publication authority but has
            // not executed. Restore only its still-owned reservations. Any
            // intervening manual change, list rebuild or source invalidation
            // has different authority and is never undone by withdrawal.
            match q.action {
                CompareAction::Full => {
                    if c.full_revision == q.full_revision {
                        if let Some(previous) = q.previous.full {
                            c.full_revision = previous;
                        }
                        c.needs_retry = true;
                        c.set_status(msg!("比較已撤回", "Comparison withdrawn"));
                    }
                }
                CompareAction::Page {
                    display_revision,
                    location_revision,
                    locate,
                    ..
                } => {
                    if c.display_revision == display_revision
                        && let Some(previous) = q.previous.display
                    {
                        c.display_revision = previous;
                    }
                    if locate.is_some()
                        && c.location_revision == location_revision
                        && let Some(previous) = q.previous.location
                    {
                        c.location_revision = previous;
                    }
                }
                CompareAction::Search {
                    side,
                    generation,
                    list_revision,
                    location_revision,
                    ..
                } if c.searches[side].generation == generation => {
                    if c.searches[side].list_revision == list_revision
                        && let Some(previous) = q.previous.search_list
                    {
                        c.searches[side].list_revision = previous;
                    }
                    if c.location_revision == location_revision
                        && let Some(previous) = q.previous.location
                    {
                        c.location_revision = previous;
                    }
                }
                _ => {}
            }
        }
    }
    pub(super) fn compare_job_id(&self) -> Option<u64> {
        self.comparing.as_ref().map(|w| w.job.signal.id)
    }
    pub(super) fn cancel_compare_job(&mut self) {
        if let Some(w) = &self.comparing {
            w.job.cancel()
        }
    }
    pub(super) fn compare_close_related(&self, id: DocumentId) -> bool {
        self.comparison
            .as_ref()
            .is_some_and(|c| c.page_id == id || c.pair.ids.contains(&id))
    }
    pub(super) fn compare_close_busy(&self, which: Close) -> bool {
        let related = |q: &CompareRequest| !matches!(which,Close::Page(id) if !q.related(id));
        self.comparing.as_ref().is_some_and(|w| related(&w.request))
            || self
                .comparison_reading
                .as_ref()
                .is_some_and(|r| !matches!(which,Close::Page(id) if id!=r.page&&id!=r.key.id))
            || self
                .queued
                .as_ref()
                .is_some_and(|w| matches!(&w.action,Action::Compare(q) if related(q)))
    }
    pub(super) fn close_compare_work(&mut self, which: Close, cancel: bool) {
        let related = |q: &CompareRequest| !matches!(which,Close::Page(id) if !q.related(id));
        if self
            .compare_prompt
            .as_ref()
            .is_some_and(|p| related(&p.request))
        {
            self.compare_prompt = None;
        }
        if self
            .queued
            .as_ref()
            .is_some_and(|w| matches!(&w.action,Action::Compare(q) if related(q)))
        {
            let waiting = self.queued.take().unwrap();
            self.withdraw_search_waiter(waiting);
        }
        if cancel && self.comparing.as_ref().is_some_and(|w| related(&w.request)) {
            self.cancel_compare_job()
        }
        if cancel
            && let Some(r) = &self.comparison_reading
            && !matches!(which,Close::Page(id) if id!=r.page&&id!=r.key.id)
        {
            r.job.cancel()
        }
        if self.compare_copy_waiting_close(which) {
            self.supersede_compare_copy();
        }
    }
    pub(super) fn remove_comparison_if_related(&mut self, which: Close) {
        if !matches!(which,Close::Page(id) if !self.compare_close_related(id)) {
            if self.comparison_active() {
                self.leave_comparison()
            }
            self.comparison = None;
        }
    }
    // Resolve the actual view's selection, including the new view produced
    // by this frame's grid interaction, never a different side's old range.
    // Core still validates full coverage and performs real source checks at
    // read and delivery; UI authorization uses only known complete coverage.
    pub(crate) fn compare_copy_permission(&self, view: &CompareView) -> Result<EditTarget, Error> {
        let target = self
            .compare_copy_target_in(view, false)
            .ok_or(Error::InvalidRange)?;
        let len = target.selection.ok_or(Error::InvalidRange)?.range().len();
        if len > CLIPBOARD_LIMIT {
            return Err(Error::ResourceLimit {
                requested: len,
                limit: CLIPBOARD_LIMIT,
            });
        }
        match self.compare_defined_for_view(view) {
            Some(defined) if defined == len => Ok(target),
            Some(_) => Err(Error::UndefinedBytes),
            None => Err(Self::busy_error()),
        }
    }
    pub(crate) fn compare_copy_available(&self, view: &CompareView) -> bool {
        self.large_available()
            && self.field_work.is_none()
            && self.compare_copy_permission(view).is_ok()
    }
    pub(super) fn compare_copy_target(&self, allow_busy: bool) -> Option<EditTarget> {
        let c = self.comparison.as_ref()?;
        if allow_busy {
            self.compare_copy_target_in(&c.view, true)
        } else {
            self.compare_copy_permission(&c.view).ok()
        }
    }
    pub(super) fn compare_copy_target_in(
        &self,
        view: &CompareView,
        allow_busy: bool,
    ) -> Option<EditTarget> {
        if !self.comparison_active()
            || !self.compare_valid()
            || (!allow_busy && self.edit_blocked())
        {
            return None;
        }
        let c = self.comparison.as_ref()?;
        if allow_busy && self.comparison_copy.is_some_and(|o| !o.matches(c)) {
            return None;
        }
        let k = c.keys[view.side];
        let sel = view.effective_selection()?;
        let t = self.tabs.iter().find(|t| {
            k.matches(t) && (allow_busy || !t.edit_busy) && !t.search_busy && t.error.is_none()
        })?;
        let mut target = Self::target_of(t);
        target.selection = Some(Selection {
            anchor: k.original(sel.anchor)?,
            cursor: k.original(sel.cursor)?,
        });
        Some(target)
    }
    pub(super) fn cancel_compare_progress(&mut self, id: u64) -> bool {
        self.reconcile_comparison_view();
        if let Some(w) = &self.comparing
            && w.job.signal.id == id
        {
            w.job.cancel();
            return true;
        }
        if let Some(r) = &self.comparison_reading
            && r.job.signal.id == id
        {
            if let Some(c) = &mut self.comparison
                && c.owns_read(r)
            {
                c.suspended_read[r.side] = Some(r.generation);
                c.refresh_summary();
            }
            r.job.cancel();
            return true;
        }
        false
    }
    pub(super) fn compare_waiter_needs(&self, id: DocumentId) -> bool {
        !self.open_incumbent()
            && !self.edit_blocked()
            && self.queued.as_ref().is_some_and(|w| {
                matches!(&w.action,Action::Compare(q)
                if q.protects(id) && self.compare_request_valid(q))
                || matches!(&w.action, Action::Export(s) if s.key.tab == id && self.current_export(s.key))
            })
    }
    pub(super) fn yield_reads_for_compare_waiter(&mut self) {
        if let Some(r) = &self.comparison_reading
            && self.compare_waiter_needs(r.key.id)
            && !r.job.signal.cancelled()
        {
            r.job.cancel();
        }
        if let Some(r) = &self.reading
            && self.compare_waiter_needs(r.key.id)
            && !r.job.signal.cancelled()
        {
            // This is a scheduler yield, not a Cancel button. A returned
            // document still carries true read/verification failures.
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == r.key.id)
                && t.demand == Some(r.key)
            {
                t.demand = None;
            }
            r.job.cancel();
        }
    }
    pub(super) fn compare_read_borrowed(&self, id: DocumentId) -> bool {
        self.comparison_reading
            .as_ref()
            .is_some_and(|r| r.key.id == id)
    }
    pub(super) fn compare_copy_close_related(&self, id: DocumentId) -> bool {
        self.comparison_copy.is_some_and(|o| o.related(id))
    }
    // Comparison-specific results/background changes must not revoke an
    // ordinary copy owned by an unrelated active editor.
    fn supersede_compare_copy(&mut self) {
        if self.comparison_copy.is_some() && self.grid_copy_pending() {
            self.supersede_copy();
        }
    }
    pub(super) fn compare_copy_waiting_close(&self, which: Close) -> bool {
        self.comparison_copy
            .is_some_and(|o| !matches!(which,Close::Page(id) if !o.related(id)))
            && self.grid_copy_pending()
    }
    pub(super) fn record_compare_copy_origin(&mut self) {
        self.comparison_copy = self
            .comparison
            .as_ref()
            .filter(|c| self.active == Some(c.page_id))
            .map(|c| CompareCopyOrigin {
                page: c.page_id,
                revision: c.revision,
                keys: c.keys,
                side: c.view.side,
                selection_epoch: c.view.selection_epoch,
            });
    }
    pub(super) fn retire_compare_copy_origin(&mut self) {
        if !self.grid_copy_pending() && self.array_copy.is_none() {
            self.comparison_copy = None
        }
    }
    pub(super) fn copy_target_for_publish(&self) -> Option<EditTarget> {
        if let Some(origin) = self.comparison_copy {
            if !self.comparison_active()
                || !self.comparison.as_ref().is_some_and(|c| origin.matches(c))
            {
                return None;
            }
            return self.compare_copy_target(true);
        }
        if self.comparison_active() {
            return None;
        }
        {
            self.active_tab()
                .filter(|t| !t.invalid && t.error.is_none())
                .map(Self::target_of)
        }
    }
    pub(super) fn compare_work_labels(&self, which: Option<Close>) -> (Vec<(u64, String)>, bool) {
        let mut labels = Vec::new();
        let mut can = false;
        if let Some(w) = &self.comparing
            && !matches!(which,Some(Close::Page(id)) if !w.request.related(id))
        {
            labels.push((
                w.job.signal.id,
                format!("{} · {}", w.request.label(self.lang), w.label),
            ));
            can |= !w.job.signal.cancelled();
        }
        if which.is_some()
            && let Some(w) = &self.queued
            && matches!(&w.action,Action::Compare(q) if !matches!(which,Some(Close::Page(id)) if !q.related(id)))
        {
            labels.push((
                w.serial,
                format!(
                    "{} · {}",
                    self.lang.text("等候比較", "Waiting to compare"),
                    source_text(&w.path)
                ),
            ));
        }
        if let Some(r) = &self.comparison_reading
            && !matches!(which,Some(Close::Page(id)) if id!=r.page&&id!=r.key.id)
        {
            labels.push((
                r.job.signal.id,
                format!(
                    "{} · {}",
                    self.lang.text("讀取比較側", "Read comparison side"),
                    self.tab_label(r.key.id)
                ),
            ));
            can |= !r.job.signal.cancelled();
        }
        (labels, can)
    }
    pub(super) fn compare_cancelled(&self) -> bool {
        self.comparing
            .as_ref()
            .is_some_and(|w| w.job.signal.cancelled())
    }
    pub(super) fn drop_compare(&mut self) {
        if let Some(w) = self.comparing.take() {
            w.job.cancel();
            let _ = w.job.join.join();
        }
        if let Some(w) = self.comparison_reading.take() {
            w.job.cancel();
            let _ = w.job.join.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn pump(w: &mut Workspace, ctx: &egui::Context, ready: impl Fn(&Workspace) -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            w.poll(ctx);
            if ready(w) {
                return;
            }
            assert!(Instant::now() < until, "comparison worker not reaped");
            thread::sleep(Duration::from_millis(1))
        }
    }
    fn open(
        w: &mut Workspace,
        ctx: &egui::Context,
        temp: &super::super::tests::Temp,
        name: &str,
        bytes: &[u8],
        read_only: bool,
    ) -> u64 {
        let path = temp.0.join(name);
        fs::write(&path, bytes).unwrap();
        w.launch_open(
            OpenRequest::new(
                path,
                OpenOptions {
                    read_only,
                    ..Default::default()
                },
            ),
            ctx,
        );
        pump(w, ctx, |w| !w.opening());
        w.active.unwrap()
    }
    fn scan(w: &mut Workspace, ctx: &egui::Context, pair: Pair) {
        w.accept_pair(pair, ctx).unwrap();
        pump(w, ctx, |w| !w.busy() && w.queued.is_none());
        assert!(
            w.compare_round_valid(),
            "{:?}",
            w.failure.as_ref().map(|e| e.get(Lang::En))
        );
    }
    fn compare_values(w: &Workspace, offset: u64, expected: (Cell, Cell)) {
        assert_eq!(
            (w.compare_cell(0, offset), w.compare_cell(1, offset)),
            expected
        )
    }
    fn verify_views(w: &mut Workspace, c: &egui::Context) {
        for _ in 0..4 {
            w.demand_comparison_view(c);
            pump(w, c, |s| !s.busy());
        }
        assert!(w.compare_valid(), "both comparison sides ready");
    }
    #[test]
    fn comparison_export_borrowed_side_waits_and_reconfirms() {
        use super::super::export::Spec;
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[8, 9], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[4, 5], true);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        let s = Spec {
            key: w.export_side(1).unwrap(),
            target: bineditor_tool_core::output::Target::Binary(None),
            path: temp.0.join("out.bin"),
            verify: true,
            gap_fill_draft: "FF".into(),
            serial: operation_id(),
        };
        w.comparison.as_mut().unwrap().view_cache[1] = None;
        w.demand_comparison_view(&ctx);
        assert!(w.export_borrowed(s.key));
        w.preview_export(s.clone(), None, &ctx);
        assert!(w.queued.is_some());
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        assert_eq!(w.output.ready.as_ref().unwrap().0, s);
        assert!(!s.path.exists());
        w.send_export(&s, &ctx);
        let page = w.active.unwrap();
        for id in [page, a, b] {
            w.request_close(Close::Page(id));
            assert!(w.close_prompt.is_some());
            w.answer_close(None);
        }
        w.request_close(Close::Page(page));
        w.answer_close(Some(false));
        pump(&mut w, &ctx, |w| !w.busy() && !w.closing());
        assert_eq!(fs::read(&s.path).unwrap(), [4]);
        assert!(w.comparison.is_none());
        assert_eq!(w.tabs.len(), 2);
    }

    #[test]
    fn comparison_current_memory_independent_page_and_close() {
        // F, E01/E04/E09/E10/E11/E21/E22/E34/E37.
        let c = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(
            &mut w,
            &c,
            &temp,
            "a.bin",
            &[0x10, 0x20, 0x30, 0x40, 0x50, 0x60],
            false,
        );
        let b = open(
            &mut w,
            &c,
            &temp,
            "b.bin",
            &[0x10, 0xaa, 0xbb, 0x40, 0xff, 0x60],
            false,
        );
        let other = open(&mut w, &c, &temp, "other.bin", &[0x05], false);
        let a_original = w.tabs[0].position.selection;
        let b_original = w.tabs[1].position.selection;
        scan(
            &mut w,
            &c,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        let page = w.active.unwrap();
        assert!(![a, b, other].contains(&page));
        assert!(w.active_tab().is_none());
        assert!(w.edit_target().is_none());
        assert_eq!(
            w.comparison().unwrap().shown_page().unwrap().1,
            &[
                ByteRange::inclusive(1, 2).unwrap(),
                ByteRange::inclusive(4, 4).unwrap()
            ]
        );
        verify_views(&mut w, &c);
        w.compare_nav(true, &c);
        assert_eq!(w.comparison().unwrap().last_rank(), None);
        w.compare_nav(false, &c);
        assert_eq!(w.comparison().unwrap().view.cursor, Some(1));
        w.compare_nav(false, &c);
        assert_eq!(w.comparison().unwrap().view.cursor, Some(4));
        w.compare_nav(false, &c);
        assert_eq!(w.comparison().unwrap().view.cursor, Some(4));
        w.compare_nav(true, &c);
        assert_eq!(w.comparison().unwrap().view.cursor, Some(1));
        {
            let v = &mut w.comparison.as_mut().unwrap().view;
            v.set_side(1);
            v.choose_range(ByteRange::inclusive(1, 2).unwrap());
        }
        w.test_clipboard(Some("CD"), false);
        w.copy(&c);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("AA BB"));
        assert!(!w.type_byte(1, 0x99, 1, &c));
        assert_eq!(w.tabs[0].position.selection, a_original);
        assert_eq!(w.tabs[1].position.selection, b_original);
        w.leave_comparison();
        assert_eq!(w.active, Some(other));
        w.switch(a);
        let t = w.active_tab_mut().unwrap();
        t.position.choose(1, false, t.visible_rows);
        assert!(w.type_byte(1, 0xAA, 2, &c));
        assert!(!w.compare_round_valid());
        w.enter_comparison();
        pump(&mut w, &c, |w| w.compare_round_valid() && !w.busy());
        let ranges = w.comparison().unwrap().shown_page().unwrap().1;
        assert_eq!(
            ranges,
            &[
                ByteRange::inclusive(2, 2).unwrap(),
                ByteRange::inclusive(4, 4).unwrap()
            ]
        );
        assert_eq!(
            fs::read(temp.0.join("a.bin")).unwrap(),
            [0x10, 0x20, 0x30, 0x40, 0x50, 0x60]
        );
        w.request_close(Close::Page(a));
        assert_eq!(w.close_prompt, Some(Close::Page(a)));
        w.answer_close(None);
        assert!(w.comparison_active());
        w.request_close(Close::Page(a));
        w.answer_close(Some(false));
        pump(&mut w, &c, |w| w.discard_prompt.is_some());
        w.answer_discard(false);
        assert!(w.comparison_active());
        w.request_close(Close::Page(page));
        pump(&mut w, &c, |w| w.comparison().is_none());
        assert_eq!(w.tabs.len(), 3);
    }
    #[test]
    fn comparison_base_sparse_gaps_empty_and_high_boundary() {
        let c = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &c, &temp, "a.bin", &[0x10, 0xaa, 0xff], false);
        let b = open(
            &mut w,
            &c,
            &temp,
            "b.hex",
            b":0110030010DC\n:02100500FFBB2F\n:00000001FF\n",
            false,
        );
        scan(
            &mut w,
            &c,
            Pair {
                ids: [a, b],
                bases: [0x1003, 0],
            },
        );
        verify_views(&mut w, &c);
        assert_eq!(
            w.comparison().unwrap().shown_page().unwrap().1,
            &[
                ByteRange::inclusive(0x1004, 0x1004).unwrap(),
                ByteRange::inclusive(0x1006, 0x1006).unwrap()
            ]
        );
        compare_values(&w, 0x1004, (Cell::Data(0xaa), Cell::Gap));
        compare_values(&w, 0x1006, (Cell::Outside, Cell::Data(0xbb)));
        w.compare_nav(false, &c);
        w.compare_nav(false, &c);
        assert!(w.copy_target().is_none());
        assert!(
            w.accept_pair(
                Pair {
                    ids: [a, a],
                    bases: [0, 1]
                },
                &c
            )
            .is_err()
        );
        assert!(
            w.accept_pair(
                Pair {
                    ids: [a, b],
                    bases: [u64::MAX - 2, 0]
                },
                &c
            )
            .is_err()
        );
        assert_eq!(w.comparison().unwrap().pair.bases, [0x1003, 0]);
        scan(
            &mut w,
            &c,
            Pair {
                ids: [b, a],
                bases: [0, u64::MAX - 3],
            },
        );
        assert_eq!(w.comparison().unwrap().view.bounds[1].end(), u64::MAX);
        let v = &mut w.comparison.as_mut().unwrap().view;
        v.set_side(1);
        assert!(
            v.choose_range(
                v.bounds[1]
                    .displayed_groups(
                        AddressUnit::FourBytes,
                        (u64::MAX - 1) / 4,
                        (u64::MAX - 1) / 4
                    )
                    .unwrap()
            )
        );
        assert_eq!(v.effective_selection().unwrap().range().len(), 3);
    }
    #[test]
    fn comparison_page_boundaries_and_independent_search_continuations() {
        let c = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        for n in [0, 1, 199, 200, 201, 399, 400, 401] {
            let mut w = Workspace::default();
            let data = vec![0; 2 * n];
            let changed = (0..n).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
            let a = open(&mut w, &c, &temp, &format!("a{n}.bin"), &data, false);
            let b = open(&mut w, &c, &temp, &format!("b{n}.bin"), &changed, false);
            scan(
                &mut w,
                &c,
                Pair {
                    ids: [a, b],
                    bases: [0x1003, 0x1003],
                },
            );
            assert_eq!(w.comparison().unwrap().result_total(), Some(n as u64));
            for offset in (0..n).step_by(200) {
                let (o, r) = w.comparison().unwrap().shown_page().unwrap();
                assert_eq!(o, offset as u64);
                assert_eq!(r.len(), (n - offset).min(200));
                for (i, r) in r.iter().enumerate() {
                    assert_eq!(r.start(), 0x1003 + 2 * (offset + i) as u64);
                    assert_eq!(r.len(), 1)
                }
                if offset + 200 < n {
                    w.compare_flip(false, &c);
                    pump(&mut w, &c, |w| !w.busy());
                }
            }
            for offset in (0..n).step_by(200).rev() {
                assert_eq!(
                    w.comparison().unwrap().shown_page().unwrap().0,
                    offset as u64
                );
                if offset > 0 {
                    w.compare_flip(true, &c);
                    pump(&mut w, &c, |w| !w.busy());
                }
            }
            if n == 401 {
                let s = &mut w.comparison.as_mut().unwrap();
                s.view.set_side(1);
                s.searches[1].text = "FF".into();
                w.compare_search_submit(SearchRequest::All, 0, &c);
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(
                    w.comparison().unwrap().searches[1]
                        .list
                        .as_ref()
                        .unwrap()
                        .total,
                    401
                );
                w.compare_search_page(PageAction::More, &c);
                pump(&mut w, &c, |w| !w.busy());
                let id = w.comparison().unwrap().searches[1]
                    .list
                    .as_ref()
                    .unwrap()
                    .id;
                w.compare_search_locate(1, id, 0);
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1103));
                w.compare_flip(false, &c);
                pump(&mut w, &c, |w| !w.busy());
                w.compare_locate(399);
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1321));
                w.compare_search_step(false, &c);
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1105));
                w.compare_nav(false, &c);
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1323));
                w.compare_search_step(true, &c);
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1103));
                w.compare_nav(true, &c);
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1321));
            }
        }
    }
    #[test]
    fn comparison_independent_page_intent_same_target_wait_and_withdraw() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let changed = (0..601).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
        for first_locates in [false, true] {
            for choice in ["wait", "return", "withdraw", "manual"] {
                let mut w = Workspace::default();
                let a = open(&mut w, &ctx, &temp, "a.bin", &vec![0; 1202], false);
                let b = open(&mut w, &ctx, &temp, "b.bin", &changed, false);
                scan(
                    &mut w,
                    &ctx,
                    Pair {
                        ids: [a, b],
                        bases: [0, 0],
                    },
                );
                w.compare_flip(false, &ctx);
                pump(&mut w, &ctx, |w| !w.busy());
                w.compare_locate(399);
                assert_eq!(w.comparison().unwrap().view.cursor, Some(798));
                for _ in 0..2 {
                    w.compare_flip(false, &ctx);
                    pump(&mut w, &ctx, |w| !w.busy());
                }
                assert_eq!(w.comparison().unwrap().shown_page().unwrap().0, 600);
                // No polling between requests: the first owns the actual job
                // even if its thread returned. Same target from two distinct
                // origin pages and directions must not be deduplicated.
                if first_locates {
                    w.compare_nav(false, &ctx);
                    w.compare_flip(true, &ctx);
                } else {
                    w.compare_flip(true, &ctx);
                    w.compare_nav(false, &ctx);
                }
                assert!(w.comparison_pending().is_some());
                if choice == "return" {
                    w.answer_compare(None, &ctx);
                } else {
                    w.answer_compare(Some(false), &ctx);
                    assert!(w.queued.is_some());
                    if choice == "withdraw" {
                        let serial = w.queued.as_ref().unwrap().serial;
                        w.withdraw(serial);
                    } else if choice == "manual" {
                        let s = &mut w.comparison.as_mut().unwrap().view;
                        let old = (s.selection_epoch, s.manual_epoch, s.location_epoch);
                        s.choose(777, false);
                        w.compare_changed_manually(old.0, old.1, old.2);
                    }
                }
                pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
                let c = w.comparison().unwrap();
                assert_eq!(
                    c.shown_page().unwrap().0,
                    400,
                    "first_locates={first_locates}, choice={choice}"
                );
                let expected = if choice == "manual" {
                    777
                } else if first_locates || choice == "wait" {
                    800
                } else {
                    798
                };
                assert_eq!(
                    c.view.cursor,
                    Some(expected),
                    "first_locates={first_locates}, choice={choice}"
                );
            }
        }
    }
    #[test]
    fn comparison_waiting_search_keeps_prior_authority_unless_manually_revoked() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let bytes = (0..401).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
        let a = open(&mut w, &ctx, &temp, "a.bin", &vec![0; 802], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &bytes, false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        let c = w.comparison.as_mut().unwrap();
        c.view.set_side(1);
        c.searches[1].text = "FF".into();
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().searches[1]
                .list
                .as_ref()
                .unwrap()
                .offset,
            0
        );
        w.compare_search_page(PageAction::More, &ctx);
        w.compare_search_page(PageAction::Last, &ctx);
        assert!(w.comparison_pending().is_some());
        w.answer_compare(Some(false), &ctx);
        // Replace a waiting same-purpose request without starting it, then
        // withdraw. The original list publication must still be accepted.
        w.compare_search_page(PageAction::Last, &ctx);
        let waiting = w.queued.as_ref().unwrap().serial;
        w.withdraw(waiting);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().searches[1]
                .list
                .as_ref()
                .unwrap()
                .offset,
            128
        );
        for manually_revoke in [false, true] {
            let c = w.comparison.as_mut().unwrap();
            c.view.choose(9, false);
            c.searches[1].hit = None;
            w.compare_search_step(false, &ctx);
            w.compare_search_step(true, &ctx);
            assert!(w.comparison_pending().is_some());
            w.answer_compare(Some(false), &ctx);
            if manually_revoke {
                let s = &mut w.comparison.as_mut().unwrap().view;
                let prior = (s.selection_epoch, s.manual_epoch, s.location_epoch);
                s.choose(7, false);
                w.compare_changed_manually(prior.0, prior.1, prior.2);
            }
            let waiting = w.queued.as_ref().unwrap().serial;
            w.withdraw(waiting);
            pump(&mut w, &ctx, |w| !w.busy());
            assert_eq!(
                w.comparison().unwrap().view.cursor,
                Some(if manually_revoke { 7 } else { 10 })
            );
        }
    }
    #[test]
    fn comparison_source_work_protection_cancel_wait_and_restart() {
        let c = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &c, &temp, "a.bin", &[1, 2, 3], false);
        let b = open(&mut w, &c, &temp, "b.bin", &[1, 9, 3], false);
        let other = open(&mut w, &c, &temp, "c.bin", &[2], false);
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &c,
        )
        .unwrap();
        assert!(
            w.tabs
                .iter()
                .filter(|t| t.id == a || t.id == b)
                .all(|t| !t.editable())
        );
        w.switch(a);
        assert!(!w.type_byte(0, 9, 0, &c));
        w.switch(b);
        assert!(!w.type_byte(0, 9, 0, &c));
        w.switch(other);
        assert!(w.type_byte(0, 8, 0, &c));
        w.cancel_compare_job();
        pump(&mut w, &c, |w| !w.busy());
        assert!(w.comparison().unwrap().needs_retry);
        assert!(
            w.tabs
                .iter()
                .filter(|t| t.id == a || t.id == b)
                .all(|t| t.editable())
        );
        w.enter_comparison();
        w.compare_retry(&c);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
        // Independent physical paths of readonly visible requests, including
        // source borrowed before full comparison can acquire both snapshots.
        let d = open(&mut w, &c, &temp, "d.bin", &[5, 6, 7], true);
        w.demand_view(4, &c);
        let e = open(&mut w, &c, &temp, "e.bin", &[8, 6, 7], true);
        w.switch(d);
        w.demand_view(4, &c);
        w.accept_pair(
            Pair {
                ids: [d, e],
                bases: [0, 0],
            },
            &c,
        )
        .unwrap();
        pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
        verify_views(&mut w, &c);
        compare_values(&w, 0, (Cell::Data(5), Cell::Data(8)));
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
    }
    /// Independent 4x4 small-source comparison with real opens and cross-page
    /// scanning, not a test of the format label alone.
    #[test]
    fn comparison_all_small_source_pairings_cross_pages() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let a = vec![0; 802];
        let b = (0..401).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
        fn hex(bytes: &[u8]) -> Vec<u8> {
            let mut out = String::new();
            for (n, line) in bytes.chunks(16).enumerate() {
                let address = (0x1003 + n * 16) as u16;
                let mut record = vec![line.len() as u8, (address >> 8) as u8, address as u8, 0];
                record.extend(line);
                let sum = record.iter().fold(0u8, |s, &b| s.wrapping_add(b));
                record.push(0u8.wrapping_sub(sum));
                use std::fmt::Write;
                out.push(':');
                for byte in record {
                    write!(&mut out, "{byte:02X}").unwrap();
                }
                out.push('\n');
            }
            out.push_str(
                ":00000001FF
",
            );
            out.into_bytes()
        }
        let ha = hex(&a);
        let hb = hex(&b);
        for left in 0..4 {
            for right in 0..4 {
                let mut w = Workspace::default();
                for (which, kind, bin, hex) in [
                    ("a", left, a.as_slice(), ha.as_slice()),
                    ("b", right, b.as_slice(), hb.as_slice()),
                ] {
                    let (ext, data) = if kind < 2 { ("bin", bin) } else { ("hex", hex) };
                    open(
                        &mut w,
                        &ctx,
                        &temp,
                        &format!("{which}-{left}-{right}.{ext}"),
                        data,
                        kind % 2 == 1,
                    );
                }
                let pair = Pair {
                    ids: [w.tabs[0].id, w.tabs[1].id],
                    bases: [
                        if left < 2 { 0x1003 } else { 0 },
                        if right < 2 { 0x1003 } else { 0 },
                    ],
                };
                for swap in [false, true] {
                    let pair = if swap {
                        Pair {
                            ids: [pair.ids[1], pair.ids[0]],
                            bases: [pair.bases[1], pair.bases[0]],
                        }
                    } else {
                        pair
                    };
                    scan(&mut w, &ctx, pair);
                    verify_views(&mut w, &ctx);
                    for (index, offset) in [0, 200, 400, 200, 0].into_iter().enumerate() {
                        let c = w.comparison().unwrap();
                        let (o, r) = c.shown_page().unwrap();
                        assert_eq!(o, offset);
                        assert_eq!(r.len() as u64, (401 - offset).min(200));
                        assert!(
                            r.iter()
                                .enumerate()
                                .all(|(i, r)| r.start() == 0x1003 + 2 * (offset + i as u64)
                                    && r.len() == 1)
                        );
                        if index < 4 {
                            w.compare_flip(index >= 2, &ctx);
                        } else {
                            continue;
                        }
                        pump(&mut w, &ctx, |w| !w.busy());
                    }
                    verify_views(&mut w, &ctx);
                    compare_values(
                        &w,
                        0x1003,
                        if swap {
                            (Cell::Data(0xff), Cell::Data(0))
                        } else {
                            (Cell::Data(0), Cell::Data(0xff))
                        },
                    );
                }
            }
        }
    }
    #[test]
    fn comparison_faults_start_cancel_visible_conflict_and_recovery() {
        let c = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &c, &temp, "a.bin", &[1, 2, 3], true);
        let b = open(&mut w, &c, &temp, "b.bin", &[1, 9, 3], true);
        let pair = Pair {
            ids: [a, b],
            bases: [0, 0],
        };
        FAIL_START.with(|v| v.set(Some("compare-scan")));
        w.accept_pair(pair, &c).unwrap();
        assert!(!w.busy());
        assert!(w.comparison().unwrap().needs_retry);
        assert!(w.tabs.iter().all(|t| t.doc.is_some() && !t.search_busy));
        w.compare_retry(&c);
        pump(&mut w, &c, |w| !w.busy());
        verify_views(&mut w, &c);
        let first = w.comparison().unwrap().result.as_ref().unwrap().round();
        // Inject a definitely inconsistent visible result, not a source
        // identity failure. Reopen must not be falsely required.
        {
            let c = w.comparison.as_mut().unwrap();
            c.view_cache[1] = Some(View::from_fragments(
                ByteRange::new(0, 3).unwrap(),
                vec![Fragment::Data {
                    start: 0,
                    bytes: vec![1, 2, 3],
                }],
            ));
        }
        w.check_visible_comparison();
        assert!(w.comparison().unwrap().needs_retry);
        assert!(w.tabs.iter().all(|t| !t.invalid));
        assert!(w.comparison().unwrap().result_total().is_none());
        w.compare_retry(&c);
        pump(&mut w, &c, |w| !w.busy());
        verify_views(&mut w, &c);
        assert_ne!(
            w.comparison().unwrap().result.as_ref().unwrap().round(),
            first
        );
        compare_values(&w, 1, (Cell::Data(2), Cell::Data(9)));
        // A source acquisition failure cannot borrow or lose the other side;
        // retry starts a new comparison with the same selected documents.
        w.compare_interrupt();
        FAIL_START.with(|v| v.set(Some("compare-visible")));
        w.demand_comparison_view(&c);
        assert!(!w.busy());
        assert!(w.tabs.iter().all(|t| t.doc.is_some()));
        assert!(w.comparison().unwrap().needs_retry);
        w.compare_retry(&c);
        pump(&mut w, &c, |w| !w.busy());
        verify_views(&mut w, &c);
    }
    #[test]
    fn comparison_progress_threshold_and_cancel_recovery() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[1, 2, 3], true);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[1, 9], true);
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &ctx,
        )
        .unwrap();
        let sig = w.comparing.as_ref().unwrap().job.signal.clone();
        // Hold result collection, not wall clock; threshold deterministic
        // even when the actual worker already returned.
        assert!(
            w.compare_progress(sig.since + Duration::from_millis(299))
                .is_none()
        );
        let p = w
            .compare_progress(sig.since + Duration::from_millis(300))
            .unwrap();
        assert_eq!(p.id, sig.id);
        assert!(p.source.contains("a.bin") && p.source.contains("b.bin"));
        assert_eq!(p.elapsed, Duration::from_millis(300));
        assert!(!p.cancelling);
        let old_lang = w.lang;
        w.lang = if old_lang == Lang::En {
            Lang::Zh
        } else {
            Lang::En
        };
        let translated = w
            .compare_progress(sig.since + Duration::from_secs(5))
            .unwrap();
        assert_eq!(translated.id, p.id);
        assert_ne!(translated.operation, p.operation);
        w.cancel_compare_job();
        w.cancel_compare_job();
        assert!(w.compare_progress(sig.since).unwrap().cancelling);
        pump(&mut w, &ctx, |w| !w.busy());
        assert!(w.compare_progress(Instant::now()).is_none());
        assert!(w.comparison().unwrap().needs_retry);
        assert!(w.tabs.iter().all(|t| t.doc.is_some() && !t.search_busy));
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
    }
    #[test]
    fn comparison_copy_pending_close_return_and_stale_pair() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[0xa5, 0x77], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[0x88, 0x66], false);
        let other = open(&mut w, &ctx, &temp, "c.bin", &[0xc0], false);
        let pair = Pair {
            ids: [a, b],
            bases: [0, 0],
        };
        scan(&mut w, &ctx, pair);
        w.test_clipboard(Some("CD"), false);
        // Wait only for encoding; do not poll its publication yet.
        w.copy(&ctx);
        let end = Instant::now() + Duration::from_secs(5);
        while !w.edit_work.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        w.request_close(Close::Page(b));
        assert!(w.close_prompt.is_some());
        w.poll(&ctx);
        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
        w.answer_close(None);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("A5"));
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        let c = w.comparison.as_mut().unwrap();
        let prior = (
            c.view.selection_epoch,
            c.view.manual_epoch,
            c.view.location_epoch,
        );
        c.view.choose(1, false);
        c.view.choose(0, false);
        w.compare_changed_manually(prior.0, prior.1, prior.2);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        w.request_close(Close::Page(other));
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("A5"));
        assert!(w.comparison_active());
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        w.request_close(Close::Page(b));
        w.answer_close(Some(false));
        pump(&mut w, &ctx, |w| !w.busy() && w.comparison.is_none());
        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
    }

    #[test]
    fn comparison_sparse_span_search_and_copy_gap_rejection() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(
            &mut w,
            &ctx,
            &temp,
            "a.hex",
            b":01000000AA55\n:02000004FFFFFC\n:01FFFF00FF02\n:00000001FF\n",
            true,
        );
        let b = open(
            &mut w,
            &ctx,
            &temp,
            "b.hex",
            b":01000000AA55\n:00000001FF\n",
            false,
        );
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        assert_eq!(
            w.comparison().unwrap().view.union_bounds().len(),
            0x1_0000_0000
        );
        assert_eq!(
            w.comparison().unwrap().shown_page().unwrap().1,
            [ByteRange::from_len(0xffff_ffff, 1).unwrap()]
        );
        let c = w.comparison.as_mut().unwrap();
        c.searches[0].text = "AA FF".into();
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .total,
            0
        );
        let c = w.comparison.as_mut().unwrap();
        c.searches[0].text = "FF".into();
        c.searches[0].changed();
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        let list = w.comparison().unwrap().searches[0].list.as_ref().unwrap();
        assert_eq!(list.starts, [0xffff_ffff]);
        let id = list.id;
        w.compare_search_locate(0, id, 0);
        verify_views(&mut w, &ctx);
        compare_values(&w, 0xffff_ffff, (Cell::Data(0xff), Cell::Outside));
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("FF"));
        let c = w.comparison.as_mut().unwrap();
        c.view
            .choose_range(ByteRange::inclusive(0xffff_fffe, 0xffff_ffff).unwrap());
        verify_views(&mut w, &ctx);
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
    }
    #[test]
    fn comparison_single_side_search_and_source_edit_revoke_late_result() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[1, 2, 3], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[1, 9, 3], false);
        let c_id = open(&mut w, &ctx, &temp, "c.bin", &[7], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        let c = w.comparison.as_mut().unwrap();
        c.view.set_side(1);
        c.searches[1].text = "09".into();
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        assert!(w.tabs.iter().find(|t| t.id == a).unwrap().editable());
        assert!(!w.tabs.iter().find(|t| t.id == b).unwrap().editable());
        w.switch(c_id);
        assert!(w.type_byte(0, 8, 1, &ctx));
        w.switch(a);
        assert!(w.type_byte(0, 5, 1, &ctx));
        pump(&mut w, &ctx, |w| !w.busy());
        assert!(w.comparison().unwrap().result.is_none());
        assert!(w.comparison().unwrap().searches[1].list.is_none());
        assert_eq!(w.active, Some(a));
        w.enter_comparison();
        pump(&mut w, &ctx, |w| w.compare_round_valid() && !w.busy());
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
        assert_eq!(
            w.comparison().unwrap().shown_page().unwrap().1,
            [ByteRange::inclusive(0, 1).unwrap()]
        );
        assert!(w.comparison().unwrap().searches[1].list.is_none());
        assert!(w.tabs.iter().all(|t| t.editable()));
    }
    #[test]
    fn comparison_both_diagnostics_and_late_cancel_are_retained() {
        use bineditor_tool_core::{CompareFailureKind, CompareIssue, Stage};
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[1, 2, 3], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[1, 9, 3], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        let q = w.request_for_compare(CompareAction::Full).unwrap();
        let late = task(&ctx, "controlled-compare-failure", |_| {
            CompareResult::Full(Err(CompareFailure {
                kind: CompareFailureKind::Contradiction,
                primary: Some(CompareIssue {
                    side: Some(CompareSide::A),
                    address: Some(1),
                    stage: Stage::ReadRange,
                    error: Error::Io {
                        operation: "controlled primary",
                        source: std::io::Error::from_raw_os_error(13),
                    },
                }),
                verification: [
                    None,
                    Some(Error::SourceCheck(std::io::Error::from_raw_os_error(5))),
                ],
                reopen: [false, false],
                discard: true,
            }))
        })
        .unwrap();
        late.cancel();
        w.comparing = Some(Comparing {
            request: q,
            job: late,
            label: "A/B".into(),
            freshness: w.comparison.as_ref().unwrap().freshness,
        });
        pump(&mut w, &ctx, |w| !w.busy());
        assert!(w.comparison().unwrap().result_total().is_none());
        assert!(w.comparison().unwrap().needs_retry);
        assert!(!w.tabs.iter().any(|t| t.invalid));
        let error = w.failure.as_ref().unwrap().get(Lang::En);
        assert!(
            error.contains("controlled primary") && error.contains("b.bin"),
            "{error}"
        );
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
    }
    #[test]
    #[ignore = "physical paged BINs above four GiB; manual bounded sparse-file case"]
    fn comparison_actual_two_paged_bins_above_4gib() {
        use std::io::{Seek, SeekFrom, Write};
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let size = 0x1_0000_0011u64;
        #[cfg(unix)]
        fn sha(path: &Path) -> String {
            let out = std::process::Command::new("sha256sum")
                .arg(path)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout)
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .to_owned()
        }
        #[cfg(unix)]
        let mut hashes: Vec<String> = Vec::new();
        let wait = |w: &mut Workspace, predicate: fn(&Workspace) -> bool| {
            let end = Instant::now() + Duration::from_secs(180);
            loop {
                w.poll(&ctx);
                if predicate(w) {
                    break;
                }
                assert!(Instant::now() < end, "large comparison timed out");
                thread::sleep(Duration::from_millis(2));
            }
        };
        for (name, byte) in [("a.bin", 0x55), ("b.bin", 0x56)] {
            let path = temp.0.join(name);
            let mut f = fs::File::create(&path).unwrap();
            f.set_len(size).unwrap();
            f.seek(SeekFrom::Start(0xffff_ffff)).unwrap();
            f.write_all(&[0xaa, byte]).unwrap();
            drop(f);
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let m = fs::metadata(&path).unwrap();
                assert!(m.blocks() * 512 < 1024 * 1024);
                eprintln!("{name}: logical={} allocated={}", m.len(), m.blocks() * 512);
                hashes.push(sha(&path));
                eprintln!("before {name} SHA-256 {}", hashes.last().unwrap());
            }
            let begin = Instant::now();
            w.launch_open(OpenRequest::new(path, OpenOptions::default()), &ctx);
            wait(&mut w, |w| !w.opening());
            eprintln!("open {name}: {:?}", begin.elapsed());
        }
        let pair = Pair {
            ids: [w.tabs[0].id, w.tabs[1].id],
            bases: [0, 0],
        };
        let start = Instant::now();
        w.accept_pair(pair, &ctx).unwrap();
        wait(&mut w, |w| !w.busy());
        eprintln!("compare: {:?}", start.elapsed());
        assert_eq!(
            w.comparison().unwrap().shown_page().unwrap().1,
            &[ByteRange::from_len(0x1_0000_0000, 1).unwrap()]
        );
        w.compare_nav(false, &ctx);
        assert_eq!(w.comparison().unwrap().view.cursor, Some(0x1_0000_0000));
        for _ in 0..4 {
            w.demand_comparison_view(&ctx);
            wait(&mut w, |w| !w.busy());
        }
        compare_values(&w, 0x1_0000_0000, (Cell::Data(0x55), Cell::Data(0x56)));
        // A genuine on-disk reread across the 32-bit boundary.
        let c = w.comparison.as_mut().unwrap();
        c.view
            .choose_range(ByteRange::inclusive(0xffff_ffff, 0x1_0000_0000).unwrap());
        c.searches[0].text = "AA 55".into();
        c.searches[0].fixed = Some(ByteRange::inclusive(0xffff_ffff, 0x1_0000_0000).unwrap());
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        wait(&mut w, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .starts,
            [0xffff_ffff]
        );
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        wait(&mut w, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("AA 55"));
        #[cfg(unix)]
        for (i, name) in ["a.bin", "b.bin"].into_iter().enumerate() {
            let after = sha(&temp.0.join(name));
            assert_eq!(after, hashes[i]);
            eprintln!("after {name} SHA-256 {after}");
        }
        // A second real pair has 401 low-address isolated differences and
        // the high-address difference; 200+200+2 in both directions.
        w.request_close(Close::Page(w.comparison().unwrap().page_id));
        wait(&mut w, |w| w.comparison().is_none());
        for (name, byte) in [("a2.bin", 0x55), ("b2.bin", 0x56)] {
            let path = temp.0.join(name);
            let mut f = fs::File::create(&path).unwrap();
            f.set_len(size).unwrap();
            f.seek(SeekFrom::Start(0xffff_ffff)).unwrap();
            f.write_all(&[0xaa, byte]).unwrap();
            if name == "b2.bin" {
                f.seek(SeekFrom::Start(0)).unwrap();
                let data = (0..401).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
                f.write_all(&data).unwrap();
            }
            drop(f);
            w.launch_open(OpenRequest::new(path, OpenOptions::default()), &ctx);
            wait(&mut w, |w| !w.opening());
        }
        let second = Pair {
            ids: [w.tabs[2].id, w.tabs[3].id],
            bases: [0, 0],
        };
        w.accept_pair(second, &ctx).unwrap();
        wait(&mut w, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().result_total(), Some(402));
        for (i, offset) in [0, 200, 400, 200, 0].into_iter().enumerate() {
            let (o, r) = w.comparison().unwrap().shown_page().unwrap();
            assert_eq!(o, offset);
            assert_eq!(r.len() as u64, (402 - offset).min(200));
            for (n, r) in r.iter().enumerate() {
                let rank = offset + n as u64;
                assert_eq!(
                    r.start(),
                    if rank == 401 { 0x1_0000_0000 } else { rank * 2 }
                );
                assert_eq!(r.len(), 1);
            }
            if i < 4 {
                w.compare_flip(i >= 2, &ctx);
                wait(&mut w, |w| !w.busy());
            }
        }
        eprintln!("physical 402 ranges 200+200+2 and reverse passed");
        // Re-entry must verify both sources even when B is entirely outside
        // the viewport; change the comparison base to leave B offscreen.
        w.accept_pair(
            Pair {
                ids: pair.ids,
                bases: [0, 0x2_0000_0000],
            },
            &ctx,
        )
        .unwrap();
        wait(&mut w, |w| !w.busy());
        w.comparison.as_mut().unwrap().view.position_at(0);
        w.leave_comparison();
        let b = temp.0.join("b.bin");
        fs::OpenOptions::new()
            .write(true)
            .open(&b)
            .unwrap()
            .set_len(size - 1)
            .unwrap();
        w.enter_comparison();
        for _ in 0..4 {
            w.demand_comparison_view(&ctx);
            wait(&mut w, |w| !w.busy());
        }
        assert!(w.tabs[1].invalid);
        assert!(!w.tabs[0].invalid);
        assert!(!w.compare_round_valid());
    }
    // Regression tests for the shared comparison task and result ownership.
    #[test]
    fn re_jobs_withdraw_full_wait_close_dirty_discard_return_recovery() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "reA.bin", &[0x12, 0x23], false);
        let b = open(&mut w, &ctx, &temp, "reB.bin", &[0x45, 0x56], false);
        w.switch(a);
        assert!(w.type_byte(0, 0xAB, 0, &ctx));
        assert!(w.tabs.iter().find(|t| t.id == a).unwrap().modified());
        let file = temp.0.join("reC.bin");
        fs::write(&file, [0x78]).unwrap();
        w.launch_open(OpenRequest::new(file, OpenOptions::default()), &ctx);
        assert!(w.open_incumbent());
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &ctx,
        )
        .unwrap();
        assert!(w.queued.is_some() && w.comparing.is_none());
        w.request_close(Close::Page(a));
        assert_eq!(w.close_prompt, Some(Close::Page(a)));
        w.answer_close(Some(false));
        pump(&mut w, &ctx, |w| w.discard_prompt.is_some());
        w.answer_discard(false);
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        let cmp = w.comparison().expect("cancel discard must preserve pair");
        assert_eq!(cmp.pair.ids, [a, b]);
        assert_eq!(cmp.result_total(), None);
        eprintln!(
            "needs_retry={} status={}",
            cmp.needs_retry,
            cmp.status.get(Lang::En)
        );
        assert!(
            cmp.needs_retry,
            "accepted full waiter was withdrawn on close, and cancelled discard requires visible retry"
        );
        w.enter_comparison();
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert!(w.compare_valid());
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
    }

    #[test]
    fn re_jobs_retry_busy_prompt_return_preserves_retry() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[1], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[2], false);
        FAIL_START.with(|v| v.set(Some("compare-scan")));
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &ctx,
        )
        .unwrap();
        assert!(w.comparison().unwrap().needs_retry);
        let file = temp.0.join("c.bin");
        fs::write(&file, [3]).unwrap();
        w.launch_open(OpenRequest::new(file, OpenOptions::default()), &ctx);
        assert!(w.open_incumbent());
        w.compare_retry(&ctx);
        assert!(w.comparison_pending().is_some());
        w.answer_compare(None, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        let cmp = w.comparison().unwrap();
        assert_eq!(cmp.result_total(), None);
        eprintln!(
            "after return retry={} status={}",
            cmp.needs_retry,
            cmp.status.get(Lang::En)
        );
        assert!(cmp.needs_retry, "return must retain the prior retry entry");
        w.enter_comparison();
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert!(w.compare_valid());
    }

    #[test]
    fn re_jobs_close_unrelated_to_ordinary_copy_does_not_cancel_it() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[0xA5], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[0xB5], false);
        let c = open(&mut w, &ctx, &temp, "c.bin", &[0xC5], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        w.switch(c);
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        let end = Instant::now() + Duration::from_secs(5);
        while !w.edit_work.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        w.request_close(Close::Page(a));
        assert!(w.close_prompt.is_some());
        w.answer_close(Some(false));
        pump(&mut w, &ctx, |w| !w.busy() && w.comparison.is_none());
        assert_eq!(w.active, Some(c));
        eprintln!("copy clipboard {:?}", w.clipboard_text());
        assert_eq!(
            w.clipboard_text().as_deref(),
            Some("C5"),
            "closing an unrelated comparison source must not revoke a normal C copy"
        );
    }

    #[test]
    #[ignore = "actual capacity-sized paged source with disposable sparse file; manual regression"]
    fn re_jobs_verified_full_result_must_not_reauthorize_after_interrupt() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[0xA5], false);
        let file = temp.0.join("big.bin");
        fs::File::create(&file)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        w.launch_open(OpenRequest::new(file.clone(), OpenOptions::default()), &ctx);
        pump(&mut w, &ctx, |w| !w.opening());
        let b = w.active.unwrap();
        assert_eq!(
            w.tabs.iter().find(|t| t.id == b).unwrap().storage,
            StorageKind::Paged
        );
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &ctx,
        )
        .unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while !w.comparing.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        w.switch(a);
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(17)
            .unwrap();
        w.enter_comparison();
        assert!(!w.compare_valid());
        w.poll(&ctx);
        let verified = w.comparison().unwrap().verified;
        eprintln!(
            "old worker completion verified={verified:?}, compare_valid={}",
            w.compare_valid()
        );
        assert!(
            !w.compare_valid(),
            "past verification cannot satisfy reentry after OS mutation"
        );
        for _ in 0..3 {
            w.demand_comparison_view(&ctx);
            pump(&mut w, &ctx, |w| !w.busy());
        }
        assert!(w.tabs.iter().find(|t| t.id == b).unwrap().invalid);
    }

    #[test]
    fn re_jobs_primary_diagnostic_retains_side_stage_and_address() {
        use bineditor_tool_core::{CompareFailureKind, CompareIssue, Stage};
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &vec![1; 0x1235], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &vec![2; 0x1235], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0x1234, 0x1234],
            },
        );
        let q = w.request_for_compare(CompareAction::Full).unwrap();
        let failure = CompareFailure {
            kind: CompareFailureKind::Operation,
            primary: Some(CompareIssue {
                side: Some(CompareSide::A),
                address: Some(0x1234),
                stage: Stage::ReadRange,
                error: Error::Io {
                    operation: "synthetic read",
                    source: std::io::Error::from_raw_os_error(13),
                },
            }),
            verification: [None, None],
            reopen: [false, false],
            discard: false,
        };
        w.compare_failure(&q, failure);
        let message = w.failure.as_ref().unwrap().get(Lang::En);
        eprintln!("primary: {message}");
        assert!(
            message.contains("A ·")
                && message.contains("a.bin")
                && message.contains("ReadRange")
                && message.contains("1234")
                && message.contains("synthetic read"),
            "available original address must survive UI error report"
        );
        let zh = w.failure.as_ref().unwrap().get(Lang::Zh);
        assert!(
            zh.contains("讀取範圍")
                && zh.contains("0x1234")
                && zh.contains("A ·")
                && zh.contains(&std::io::Error::from_raw_os_error(13).to_string())
        );
    }

    #[test]
    fn re_jobs_newer_display_authority_not_stolen_by_older_locate() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let changed = (0..601).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
        let a = open(&mut w, &ctx, &temp, "a.bin", &vec![0; 1202], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &changed, false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        w.compare_flip(false, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        w.compare_locate(399);
        w.compare_flip(true, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().shown_page().unwrap().0, 0);
        assert_eq!(w.comparison().unwrap().last_rank(), Some(399));
        w.compare_nav(false, &ctx);
        let old = w.incumbent().unwrap();
        w.compare_flip(false, &ctx);
        assert!(w.comparison_pending().is_some());
        w.answer_compare(Some(false), &ctx);
        assert!(w.queued.is_some());
        pump(&mut w, &ctx, |w| w.incumbent().is_some_and(|id| id != old));
        let c = w.comparison().unwrap();
        let old_display = c.shown_page().unwrap().0;
        let cursor = c.view.cursor;
        eprintln!("older completion: display={old_display} cursor={cursor:?}");
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        assert_eq!(w.comparison().unwrap().shown_page().unwrap().0, 200);
        assert_eq!(cursor, Some(800), "older location authority remains valid");
        assert_eq!(
            old_display, 0,
            "newer display intent revokes old display authority even while earlier location can land"
        );
    }

    #[test]
    #[ignore = "actual capacity-sized paged source with disposable sparse file; manual regression"]
    fn re_jobs_copy_primary_read_and_failed_final_source_check() {
        use bineditor_tool_core::Stage;
        struct TruncateAfterFirstChunk {
            path: PathBuf,
            fired: bool,
        }
        impl Control for TruncateAfterFirstChunk {
            fn progress(&mut self, p: Progress) {
                if !self.fired && p.stage == Stage::ReadRange && p.processed > 0 {
                    self.fired = true;
                    fs::OpenOptions::new()
                        .write(true)
                        .open(&self.path)
                        .unwrap()
                        .set_len(1)
                        .unwrap();
                }
            }
        }
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let file = temp.0.join("a-large.bin");
        fs::File::create(&file)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        w.launch_open(OpenRequest::new(file.clone(), OpenOptions::default()), &ctx);
        pump(&mut w, &ctx, |w| !w.opening());
        let a = w.active.unwrap();
        let b = open(&mut w, &ctx, &temp, "b.bin", &[0], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        w.comparison
            .as_mut()
            .unwrap()
            .view
            .choose_range(ByteRange::from_len(0, 2 * 1024 * 1024).unwrap());
        w.test_clipboard(Some("CD"), false);
        let target = w.copy_target().unwrap();
        w.record_compare_copy_origin();
        let mut d = w
            .tabs
            .iter_mut()
            .find(|t| t.id == a)
            .unwrap()
            .doc
            .take()
            .unwrap();
        let mut c = TruncateAfterFirstChunk {
            path: file,
            fired: false,
        };
        let result = d.copy_hex(target.selection.unwrap().range(), &mut c);
        assert!(c.fired, "must truncate inside actual read");
        // First run actually returned IncompleteRead, not Io. Accept genuine
        // primary read errors by excluding cancellation and source-check errors.
        assert!(
            matches!(&result, Err(e) if !matches!(e,Error::Cancelled|Error::SourceChanged|Error::SourceCheck(_))),
            "primary error: {result:?}"
        );
        assert!(
            d.source_invalid(),
            "final verification must prove source invalid"
        );
        w.finish_copy(
            target,
            Arc::new(Mutex::new(Some(d))),
            result.map(CopyData::Text),
            Signal::new(),
            &ctx,
        );
        w.poll(&ctx);
        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
        let t = w.tabs.iter().find(|t| t.id == a).unwrap();
        eprintln!(
            "invalid={} live_doc={} compare_valid={}",
            t.invalid,
            t.doc.is_some(),
            w.compare_valid()
        );
        assert!(
            t.invalid && t.doc.is_none(),
            "copy error with proven Core source invalidation must retire document and comparison"
        );
        assert!(!w.compare_valid());
        assert!(!w.tabs.iter().find(|t| t.id == b).unwrap().invalid);
    }

    #[test]
    fn re_jobs_parallel_visible_start_failure_not_hidden_by_full_success() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[0xA5, 0x77], true);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[0x88, 0x66], true);
        w.accept_pair(
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &ctx,
        )
        .unwrap();
        assert!(w.comparing.is_some());
        FAIL_START.with(|v| v.set(Some("compare-visible")));
        w.demand_comparison_view(&ctx);
        assert!(w.comparison().unwrap().read_failed[0]);
        assert!(w.comparison().unwrap().needs_retry);
        pump(&mut w, &ctx, |w| !w.busy());
        for _ in 0..3 {
            w.demand_comparison_view(&ctx);
            pump(&mut w, &ctx, |w| !w.busy());
        }
        let c = w.comparison().unwrap();
        eprintln!(
            "after full success: retry={} failed={:?} ready={:?} cells=({:?},{:?})",
            c.needs_retry,
            c.read_failed,
            c.verified,
            w.compare_cell(0, 0),
            w.compare_cell(1, 0)
        );
        assert_eq!(w.compare_cell(1, 0), Cell::Data(0x88));
        assert!(
            w.compare_cell(0, 0) == Cell::Data(0xA5) || (c.needs_retry && !w.compare_valid()),
            "full success cannot remove retry or falsely report verified unavailable side"
        );
        if c.needs_retry {
            w.compare_retry(&ctx);
            verify_views(&mut w, &ctx);
        }
        assert_eq!(w.compare_cell(0, 0), Cell::Data(0xA5));
        assert_eq!(w.compare_cell(1, 0), Cell::Data(0x88));
        assert!(!w.comparison().unwrap().needs_retry);
    }

    #[test]
    #[ignore = "actual capacity-sized paged source with disposable sparse file; manual regression"]
    fn re_jobs_reentry_and_focus_require_current_both_side_verification() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        for mutate in [false, true] {
            let mut w = Workspace::default();
            let a = open(&mut w, &ctx, &temp, "a.bin", &[0xA5], false);
            let file = temp.0.join("viewport-outside.bin");
            fs::File::create(&file)
                .unwrap()
                .set_len(EDIT_LIMIT + 1)
                .unwrap();
            w.launch_open(OpenRequest::new(file.clone(), OpenOptions::default()), &ctx);
            pump(&mut w, &ctx, |w| !w.opening());
            let b = w.active.unwrap();
            scan(
                &mut w,
                &ctx,
                Pair {
                    ids: [a, b],
                    bases: [0, 0x2_0000_0000],
                },
            );
            verify_views(&mut w, &ctx);
            w.comparison.as_mut().unwrap().view.position_at(0);
            // Simulate focus lost (the actual App frame calls interrupt and
            // stops demand), then an old in-flight view arrives. Regain is
            // refresh_active(), which must demand a fresh epoch on return.
            w.compare_interrupt();
            w.demand_comparison_view(&ctx);
            let end = Instant::now() + Duration::from_secs(5);
            while w
                .comparison_reading
                .as_ref()
                .is_some_and(|r| !r.job.finished())
            {
                assert!(Instant::now() < end);
                thread::yield_now();
            }
            if mutate {
                fs::OpenOptions::new()
                    .write(true)
                    .open(&file)
                    .unwrap()
                    .set_len(1)
                    .unwrap();
            }
            w.refresh_active();
            w.poll(&ctx);
            assert!(
                !w.compare_valid(),
                "old view verification cannot authorize focus regain"
            );
            assert!(w.copy_target().is_none());
            for _ in 0..3 {
                w.demand_comparison_view(&ctx);
                pump(&mut w, &ctx, |w| !w.busy());
            }
            assert_eq!(w.tabs.iter().find(|t| t.id == b).unwrap().invalid, mutate);
            assert!(!w.tabs.iter().find(|t| t.id == a).unwrap().invalid);
            assert_eq!(w.compare_valid(), !mutate);
        }
    }
    #[test]
    fn re_jobs_successful_full_retry_cannot_retain_old_round_page_authority() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &vec![0; 802], false);
        let changed = (0..401).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
        let b = open(&mut w, &ctx, &temp, "b.bin", &changed, false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        w.compare_flip(false, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        w.compare_locate(399);
        let old = w.comparison().unwrap().result.as_ref().unwrap().round();
        FAIL_START.with(|v| v.set(Some("compare-page")));
        w.compare_nav(false, &ctx);
        assert!(w.comparison().unwrap().needs_retry);
        assert_eq!(w.comparison().unwrap().last_rank(), Some(399));
        assert_eq!(w.comparison().unwrap().shown_page().unwrap().0, 200);
        // Existing published evidence stays usable up to acceptance; a
        // successful new full scan has its own page and location identity.
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        let c = w.comparison().unwrap();
        assert_ne!(old, c.result.as_ref().unwrap().round());
        assert_eq!(
            c.last_rank(),
            None,
            "new full result must not keep a page reference from the old round"
        );
        assert_eq!(c.shown_page().unwrap().0, 0);
        assert!(c.previous.is_none());
        w.compare_nav(false, &ctx);
        assert_eq!(w.comparison().unwrap().last_rank(), Some(0));
        assert_eq!(w.comparison().unwrap().view.cursor, Some(0));
        w.compare_flip(false, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().shown_page().unwrap().0, 200);
    }
    // R2 A4 direct neighbouring scope authority. Insert in existing comparison
    // tests module in disposable copy; no production edits.
    #[test]
    fn re2_full_retry_new_round_fixed_scope_authority() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &vec![0; 802], false);
        let changed = (0..401).flat_map(|_| [0xff, 0]).collect::<Vec<_>>();
        let b = open(&mut w, &ctx, &temp, "b.bin", &changed, false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        let fixed = ByteRange::from_len(10, 8).unwrap();
        {
            let c = w.comparison.as_mut().unwrap();
            c.view.set_side(1);
            assert!(c.view.choose_range(fixed));
            let selection = c.view.effective_selection().unwrap().range();
            assert_eq!(selection, fixed);
            // Same state transition as explicit fixed-selection control in
            // app/compare.rs: bind effective aligned selection, clear stale,
            // change query generation before submitting.
            let s = &mut c.searches[1];
            s.text = "FF".into();
            s.fixed = Some(selection);
            s.stale_scope = false;
            s.changed();
        }
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().searches[1]
                .list
                .as_ref()
                .unwrap()
                .starts,
            [10, 12, 14, 16]
        );
        w.compare_flip(false, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        w.compare_locate(399);
        let old = w.comparison().unwrap().result.as_ref().unwrap().round();
        let old_search_id = w.comparison().unwrap().searches[1]
            .list
            .as_ref()
            .unwrap()
            .id;
        // First page startup failure exposes retry while original result remains.
        FAIL_START.with(|v| v.set(Some("compare-page")));
        w.compare_nav(false, &ctx);
        assert!(w.comparison().unwrap().needs_retry);
        // Retry startup fails: preserve old valid query/result authority.
        FAIL_START.with(|v| v.set(Some("compare-scan")));
        w.compare_retry(&ctx);
        assert!(w.comparison().unwrap().needs_retry);
        verify_views(&mut w, &ctx);
        {
            let c = w.comparison().unwrap();
            assert_eq!(c.result.as_ref().unwrap().round(), old);
            assert_eq!(c.searches[1].fixed, Some(fixed));
            assert!(!c.searches[1].stale_scope);
            assert_eq!(c.searches[1].list.as_ref().unwrap().id, old_search_id);
        }
        // Retry accepted then cancelled before result publication: old round
        // still exists; cancellation must not stale a still-valid fixed scope.
        w.compare_retry(&ctx);
        assert!(w.comparing.is_some());
        w.cancel_compare_job();
        pump(&mut w, &ctx, |w| !w.busy());
        verify_views(&mut w, &ctx);
        {
            let c = w.comparison().unwrap();
            assert_eq!(c.result.as_ref().unwrap().round(), old);
            assert_eq!(c.searches[1].fixed, Some(fixed));
            assert!(!c.searches[1].stale_scope);
            assert_eq!(c.searches[1].list.as_ref().unwrap().id, old_search_id);
        }
        // Expose retry again through legitimate next-page startup failure,
        // then complete a real fresh Full (no synthetic result injection).
        FAIL_START.with(|v| v.set(Some("compare-page")));
        w.compare_nav(false, &ctx);
        assert!(w.comparison().unwrap().needs_retry);
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        let (new, old_fixed, stale_scope, has_list, expected_reselect) = {
            let c = w.comparison().unwrap();
            let s = &c.searches[1];
            (
                c.result.as_ref().unwrap().round(),
                s.fixed,
                s.stale_scope,
                s.list.is_some(),
                s.fixed.is_none() && s.stale_scope,
            )
        };
        eprintln!(
            "old={old}, new={new}, fixed={old_fixed:?}, stale={stale_scope}, list={has_list}"
        );
        assert_ne!(old, new);
        assert!(!has_list);
        assert_eq!(w.comparison().unwrap().last_rank(), None);
        // If the old query's fixed scope is retired, a direct query cannot
        // start until the user explicitly chooses a new scope.
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        let blocked_before_reselect = w.incumbent().is_none();
        pump(&mut w, &ctx, |w| !w.busy());
        {
            let c = w.comparison.as_mut().unwrap();
            c.view.set_side(1);
            // A different explicitly selected aligned range -> [20,22,24,26]
            let r = ByteRange::from_len(20, 8).unwrap();
            c.view.choose_range(r);
            let s = &mut c.searches[1];
            s.fixed = Some(c.view.effective_selection().unwrap().range());
            s.stale_scope = false;
            s.changed();
        }
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().searches[1]
                .list
                .as_ref()
                .unwrap()
                .starts,
            [20, 22, 24, 26]
        );
        // §4.1 #5 "新輪差異序號歸未定位，撤下過期搜尋結果及固定範圍，
        // 要求重新指定，不按舊序號重掃至遠頁。" This final assertion states
        // the stricter new-round interpretation, not a new-version mutation.
        assert!(
            expected_reselect && blocked_before_reselect,
            "new Full round must retire previous fixed scope and require explicit selection"
        );
    }

    // R2 R09 adjacent status. Disposable real paged BINs equal at old scan,
    // collect old Full only after reentry; actual external truncate in one case.
    #[test]
    #[ignore = "actual 256 MiB+1 sparse files; focused manual regression"]
    fn re2_zero_summary_requires_current_source_verification() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut observations = Vec::new();
        for mutate in [false, true] {
            let mut w = Workspace::default();
            let mut ids = Vec::new();
            let mut files = Vec::new();
            for side in ["a", "b"] {
                let file = temp.0.join(format!("equal-{mutate}-{side}.bin"));
                fs::File::create(&file)
                    .unwrap()
                    .set_len(EDIT_LIMIT + 1)
                    .unwrap();
                w.launch_open(OpenRequest::new(file.clone(), OpenOptions::default()), &ctx);
                pump(&mut w, &ctx, |w| !w.opening());
                let id = w.active.unwrap();
                assert_eq!(
                    w.tabs.iter().find(|t| t.id == id).unwrap().storage,
                    StorageKind::Paged
                );
                ids.push(id);
                files.push(file);
            }
            w.accept_pair(
                Pair {
                    ids: [ids[0], ids[1]],
                    bases: [0, 0],
                },
                &ctx,
            )
            .unwrap();
            let until = Instant::now() + Duration::from_secs(30);
            while !w.comparing.as_ref().unwrap().job.finished() {
                assert!(Instant::now() < until);
                thread::yield_now();
            }
            w.switch(ids[0]);
            if mutate {
                fs::OpenOptions::new()
                    .write(true)
                    .open(&files[1])
                    .unwrap()
                    .set_len(17)
                    .unwrap();
            }
            w.enter_comparison();
            assert!(!w.compare_valid());
            w.poll(&ctx);
            assert!(!w.compare_valid(), "old scan verified before reentry");
            // compare_central renders c.status.get(l) unconditionally.
            let pending_zero = w
                .comparison()
                .unwrap()
                .status
                .get(Lang::En)
                .contains("No differences");
            eprintln!(
                "mutate={mutate}, pending zero={pending_zero}, status={}",
                w.comparison().unwrap().status.get(Lang::En)
            );
            for _ in 0..4 {
                w.demand_comparison_view(&ctx);
                pump(&mut w, &ctx, |w| !w.busy());
            }
            let after = w
                .comparison()
                .unwrap()
                .status
                .get(Lang::En)
                .contains("No differences");
            let a_invalid = w.tabs.iter().find(|t| t.id == ids[0]).unwrap().invalid;
            let b_invalid = w.tabs.iter().find(|t| t.id == ids[1]).unwrap().invalid;
            eprintln!(
                "fresh check: mutate={mutate}, ready={}, A invalid={a_invalid}, B invalid={b_invalid}, final zero={after}",
                w.compare_valid()
            );
            assert!(!a_invalid);
            assert_eq!(b_invalid, mutate);
            assert_eq!(w.compare_valid(), !mutate);
            assert_eq!(
                after, !mutate,
                "legitimate zero only after fresh verification; real source failure must replace it"
            );
            observations.push((mutate, pending_zero));
        }
        assert!(
            observations.iter().all(|&(_, zero)| !zero),
            "comparison cannot announce verified zero while current verification is pending: {observations:?}"
        );
    }
    #[test]
    fn comparison_copy_permission_uses_current_side_known_coverage_and_recovery() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(
            &mut w,
            &ctx,
            &temp,
            "a.hex",
            b":01000000AA55\n:01000200BB42\n:00000001FF\n",
            false,
        );
        let b = open(&mut w, &ctx, &temp, "b.bin", &[0xaa, 0xff, 0xbb], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        let mut prospective = w.comparison().unwrap().view.clone();
        prospective.choose_range(ByteRange::new(0, 3).unwrap());
        assert!(matches!(
            w.compare_copy_permission(&prospective),
            Err(Error::UndefinedBytes)
        ));
        // Same aligned range on B is valid including real FF.
        prospective.set_side(1);
        prospective.choose_range(ByteRange::new(0, 3).unwrap());
        assert!(w.compare_copy_available(&prospective));
        assert_eq!(w.compare_copy_permission(&prospective).unwrap().id, b);
        // A still owns its actual previous selection. Merely querying a
        // prospective view cannot change that selection or authorization.
        assert_eq!(w.copy_target().unwrap().id, a);
        w.comparison.as_mut().unwrap().view = prospective;
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("AA FF BB"));
        w.comparison.as_mut().unwrap().view.set_side(0);
        w.comparison
            .as_mut()
            .unwrap()
            .view
            .choose_range(ByteRange::new(0, 3).unwrap());
        assert!(w.copy_target().is_none());
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
        assert!(!w.busy());
        w.comparison
            .as_mut()
            .unwrap()
            .view
            .choose_range(ByteRange::new(2, 3).unwrap());
        w.compare_interrupt();
        assert!(w.copy_target().is_none());
        verify_views(&mut w, &ctx);
        assert!(w.copy_target().is_some());
        w.copy(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("BB"));
    }

    #[test]
    fn comparison_copy_permission_readonly_count_and_limit() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(
            &mut w,
            &ctx,
            &temp,
            "readonly.hex",
            b":02000000AAFF55\n:01000300BB41\n:00000001FF\n",
            true,
        );
        let b = open(
            &mut w,
            &ctx,
            &temp,
            "dense.bin",
            &vec![0u8; CLIPBOARD_LIMIT as usize + 1],
            false,
        );
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        let c = w.comparison.as_mut().unwrap();
        c.view.choose_range(ByteRange::new(0, 2).unwrap());
        // Unknown exact defined amount before asynchronous count, no
        // optimistic authorization. Once known, FF is genuine data.
        assert!(w.copy_target().is_none());
        verify_views(&mut w, &ctx);
        assert!(w.copy_target().is_some());
        w.test_clipboard(Some("CD"), false);
        w.copy(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("AA FF"));
        w.comparison
            .as_mut()
            .unwrap()
            .view
            .choose_range(ByteRange::new(1, 4).unwrap());
        verify_views(&mut w, &ctx);
        assert!(matches!(
            w.compare_copy_permission(&w.comparison().unwrap().view),
            Err(Error::UndefinedBytes)
        ));
        let c = w.comparison.as_mut().unwrap();
        c.view.set_side(1);
        c.view
            .choose_range(ByteRange::new(0, CLIPBOARD_LIMIT).unwrap());
        assert!(w.copy_target().is_some());
        w.comparison
            .as_mut()
            .unwrap()
            .view
            .choose_range(ByteRange::new(0, CLIPBOARD_LIMIT + 1).unwrap());
        assert!(matches!(
            w.compare_copy_permission(&w.comparison().unwrap().view),
            Err(Error::ResourceLimit { .. })
        ));
    }

    #[test]
    fn comparison_new_round_retires_both_search_scopes_and_failed_retry_does_not() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "a.bin", &[1, 2, 1, 2], false);
        let b = open(&mut w, &ctx, &temp, "b.bin", &[3, 4, 3, 4], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        for (side, pattern) in [(0, "01"), (1, "03")] {
            let c = w.comparison.as_mut().unwrap();
            c.view.set_side(side);
            c.view.choose_range(ByteRange::new(0, 3).unwrap());
            let s = &mut c.searches[side];
            s.text = pattern.into();
            s.fixed = Some(ByteRange::new(0, 3).unwrap());
            s.changed();
            w.compare_search_submit(SearchRequest::All, 0, &ctx);
            pump(&mut w, &ctx, |w| !w.busy());
            assert_eq!(
                w.comparison().unwrap().searches[side]
                    .list
                    .as_ref()
                    .unwrap()
                    .starts,
                [0, 2]
            );
        }
        let before = w.comparison().unwrap().result.as_ref().unwrap().round();
        FAIL_START.with(|v| v.set(Some("compare-scan")));
        w.compare_retry(&ctx);
        assert!(
            w.comparison()
                .unwrap()
                .searches
                .iter()
                .all(|s| s.fixed.is_some() && !s.stale_scope && s.list.is_some())
        );
        // Accepting the failed Full invalidates source verification, not
        // the old round/scope. Reacquire current verification before the
        // next independent cancellation control.
        assert!(!w.compare_valid());
        verify_views(&mut w, &ctx);
        assert_eq!(
            w.comparison().unwrap().result.as_ref().unwrap().round(),
            before
        );
        let release = w.hold_comparison_progress_for_test(&ctx);
        let p = w
            .progress()
            .expect("active comparison progress must select comparison worker");
        w.cancel_compare_progress(p.id);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(
            w.comparison().unwrap().result.as_ref().unwrap().round(),
            before
        );
        assert!(
            w.comparison()
                .unwrap()
                .searches
                .iter()
                .all(|s| s.fixed.is_some() && !s.stale_scope && s.list.is_some())
        );
        w.compare_retry(&ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        verify_views(&mut w, &ctx);
        let c = w.comparison().unwrap();
        assert_ne!(c.result.as_ref().unwrap().round(), before);
        assert!(
            c.searches
                .iter()
                .all(|s| s.fixed.is_none() && s.stale_scope && s.list.is_none() && s.hit.is_none())
        );
        assert_eq!(c.searches[0].text, "01");
        assert_eq!(c.searches[1].text, "03");
        for side in [0, 1] {
            let c = w.comparison.as_mut().unwrap();
            c.view.set_side(side);
            w.compare_search_submit(SearchRequest::All, 0, &ctx);
            assert!(!w.busy());
            let s = &mut w.comparison.as_mut().unwrap().searches[side];
            s.fixed = Some(ByteRange::new(2, 4).unwrap());
            s.stale_scope = false;
            s.changed();
            w.compare_search_submit(SearchRequest::All, 0, &ctx);
            pump(&mut w, &ctx, |w| !w.busy());
            assert_eq!(
                w.comparison().unwrap().searches[side]
                    .list
                    .as_ref()
                    .unwrap()
                    .starts,
                [2]
            );
        }
    }

    #[test]
    fn comparison_summary_only_current_and_explicit_cancel_not_replaced() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        for nonzero in [false, true] {
            let mut w = Workspace::default();
            let a = open(
                &mut w,
                &ctx,
                &temp,
                &format!("summary-{nonzero}-a.bin"),
                &[1, 2],
                true,
            );
            let b = open(
                &mut w,
                &ctx,
                &temp,
                &format!("summary-{nonzero}-b.bin"),
                &[1, if nonzero { 3 } else { 2 }],
                true,
            );
            scan(
                &mut w,
                &ctx,
                Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
            );
            verify_views(&mut w, &ctx);
            let expected = if nonzero {
                "1 differences"
            } else {
                "No differences"
            };
            assert_eq!(w.comparison().unwrap().status.get(Lang::En), expected);
            w.compare_interrupt();
            assert!(!w.compare_valid());
            assert_eq!(
                w.comparison().unwrap().status.get(Lang::En),
                "Verifying sources"
            );
            FAIL_START.with(|v| v.set(Some("compare-visible")));
            w.demand_comparison_view(&ctx);
            assert!(!w.compare_valid());
            assert_eq!(
                w.comparison().unwrap().status.get(Lang::En),
                "Read failed. Retry."
            );
            w.compare_retry(&ctx);
            verify_views(&mut w, &ctx);
            assert_eq!(w.comparison().unwrap().status.get(Lang::En), expected);
            let release = w.hold_comparison_progress_for_test(&ctx);
            let progress = w.progress().unwrap();
            assert!(w.cancel_compare_progress(progress.id));
            release.send(()).unwrap();
            pump(&mut w, &ctx, |w| !w.busy());
            let cancel = w.comparison().unwrap().status.get(Lang::En).to_owned();
            assert!(cancel.to_ascii_lowercase().contains("cancel"));
            w.compare_interrupt();
            verify_views(&mut w, &ctx);
            assert_eq!(w.comparison().unwrap().status.get(Lang::En), cancel);
        }
    }
    #[test]
    #[ignore = "actual two 256 MiB+1 sparse files; focused manual regression"]
    fn comparison_nonzero_summary_and_page_require_current_both_sources() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        for mutate_a in [false, true] {
            let mut w = Workspace::default();
            let mut ids = Vec::new();
            let mut files = Vec::new();
            for (i, name) in ["a", "b"].into_iter().enumerate() {
                use std::io::Write;
                let file = temp.0.join(format!("nonzero-{mutate_a}-{name}.bin"));
                let mut f = fs::File::create(&file).unwrap();
                f.set_len(EDIT_LIMIT + 1).unwrap();
                if i == 1 {
                    f.write_all(&[0x55]).unwrap();
                }
                drop(f);
                w.launch_open(OpenRequest::new(file.clone(), OpenOptions::default()), &ctx);
                pump(&mut w, &ctx, |w| !w.opening());
                ids.push(w.active.unwrap());
                files.push(file);
            }
            w.accept_pair(
                Pair {
                    ids: [ids[0], ids[1]],
                    bases: [0, 0],
                },
                &ctx,
            )
            .unwrap();
            let end = Instant::now() + Duration::from_secs(30);
            while !w.comparing.as_ref().unwrap().job.finished() {
                assert!(Instant::now() < end);
                thread::yield_now();
            }
            w.switch(ids[1]);
            if mutate_a {
                fs::OpenOptions::new()
                    .write(true)
                    .open(&files[0])
                    .unwrap()
                    .set_len(1)
                    .unwrap();
            }
            w.enter_comparison();
            w.poll(&ctx);
            assert!(!w.compare_valid());
            assert_eq!(
                w.comparison().unwrap().status.get(Lang::En),
                "Verifying sources"
            );
            let old = w.comparison().unwrap().last_rank();
            w.compare_nav(false, &ctx);
            assert_eq!(w.comparison().unwrap().last_rank(), old);
            for _ in 0..4 {
                w.demand_comparison_view(&ctx);
                pump(&mut w, &ctx, |w| !w.busy());
            }
            assert_eq!(w.compare_valid(), !mutate_a);
            assert_eq!(
                w.tabs.iter().find(|t| t.id == ids[0]).unwrap().invalid,
                mutate_a
            );
            assert!(!w.tabs.iter().find(|t| t.id == ids[1]).unwrap().invalid);
            if !mutate_a {
                assert_eq!(
                    w.comparison().unwrap().status.get(Lang::En),
                    "1 differences"
                );
                w.compare_nav(false, &ctx);
                assert_eq!(w.comparison().unwrap().last_rank(), Some(0));
                assert_eq!(w.comparison().unwrap().view.cursor, Some(0));
            } else {
                assert!(
                    !w.comparison()
                        .unwrap()
                        .status
                        .get(Lang::En)
                        .contains("1 differences")
                );
                assert!(w.comparison().unwrap().result_total().is_none());
            }
        }
    }
    #[test]
    fn comparison_waiter_yields_only_at_source_handoff_and_restores_ordinary_read() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(
            &mut w,
            &ctx,
            &temp,
            "handoff-a.bin",
            &vec![0xa5; 4096],
            true,
        );
        let b = open(
            &mut w,
            &ctx,
            &temp,
            "handoff-b.bin",
            &vec![0x88; 4096],
            true,
        );
        let c = open(
            &mut w,
            &ctx,
            &temp,
            "handoff-c.bin",
            &vec![0x77; 4096],
            true,
        );
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        w.comparison.as_mut().unwrap().searches[0].text = "A5".into();
        // Hold a real list search before result collection; the waiting
        // step shares the same comparison round. A completely new Full
        // result would intentionally retire the old round and its waiter.
        w.compare_search_submit(SearchRequest::All, 0, &ctx);
        let mut work = w.comparing.take().unwrap();
        let output = work.job.join.join().unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        work.job = task_with_signal(&ctx, "held-before-handoff", work.job.signal, move |_| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            output
        })
        .unwrap();
        w.comparing = Some(work);
        let incumbent = w.compare_job_id().unwrap();
        w.compare_search_step(false, &ctx);
        assert!(w.comparison_pending().is_some());
        w.answer_compare(Some(false), &ctx);
        let waiting = w.queued.as_ref().unwrap().serial;
        w.switch(c);
        w.active_tab_mut().unwrap().position.top = 128;
        w.demand_view(1, &ctx);
        assert!(w.reading.as_ref().is_some_and(|r| r.key.id == c));
        pump(&mut w, &ctx, |w| w.reading.is_none());
        assert_eq!(w.active_tab().unwrap().cell(2048), Cell::Data(0x77));
        w.switch(a);
        w.active_tab_mut().unwrap().position.top = 128;
        w.demand_view(1, &ctx);
        assert!(w.reading.as_ref().is_some_and(|r| r.key.id == a));
        pump(&mut w, &ctx, |w| w.reading.is_none());
        assert_eq!(w.active_tab().unwrap().cell(2048), Cell::Data(0xa5));
        assert_eq!(w.compare_job_id(), Some(incumbent));
        assert_eq!(w.queued.as_ref().unwrap().serial, waiting);
        // An actual conflicting ordinary read is outstanding when the large
        // worker returns. It must yield internally and return its document
        // before the next job begins, not produce a user Cancelled error.
        let (read_release, read_cancelled) = w.hold_visible_read_for_test(&ctx);
        assert!(w.tabs.iter().find(|t| t.id == a).unwrap().doc.is_none());
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| w.compare_job_id() != Some(incumbent));
        assert!(read_cancelled());
        assert!(w.compare_job_id().is_none() && w.queued.is_some());
        eprintln!(
            "handoff previous={incumbent} waiter={waiting}: borrowed source A, internal yield before start"
        );
        read_release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        assert!(w.tabs.iter().find(|t| t.id == a).unwrap().doc.is_some());
        assert!(w.active_tab().unwrap().error.is_none());
        w.demand_view(1, &ctx);
        pump(&mut w, &ctx, |w| w.reading.is_none());
        assert_eq!(w.active_tab().unwrap().cell(2048), Cell::Data(0xa5));
    }

    #[test]
    fn comparison_equivalent_jobs_coalesce_without_revoking_direction_or_new_intent() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(
            &mut w,
            &ctx,
            &temp,
            "equivalent-a.bin",
            &[0x77, 0xa5, 0xa5],
            false,
        );
        let b = open(&mut w, &ctx, &temp, "equivalent-b.bin", &[0x88], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        w.comparison.as_mut().unwrap().searches[0].text = "A5".into();
        w.compare_search_step(false, &ctx);
        let original = w.compare_job_id().unwrap();
        w.compare_search_step(false, &ctx);
        assert_eq!(w.compare_job_id(), Some(original));
        assert!(w.comparison_pending().is_none() && w.queued.is_none());
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().view.cursor, Some(1));
        w.compare_search_step(false, &ctx);
        let next = w.compare_job_id().unwrap();
        assert_ne!(next, original);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().view.cursor, Some(2));
        w.compare_search_step(true, &ctx);
        let reverse = w.compare_job_id().unwrap();
        w.compare_search_step(true, &ctx);
        assert!(w.comparison_pending().is_none() && w.queued.is_none());
        assert_eq!(w.compare_job_id(), Some(reverse));
        // Opposite direction is distinct despite the same current cursor.
        w.compare_search_step(false, &ctx);
        assert!(w.comparison_pending().is_some());
        w.answer_compare(Some(false), &ctx);
        let waiter = w.queued.as_ref().unwrap().serial;
        w.compare_search_step(false, &ctx);
        assert_eq!(w.queued.as_ref().unwrap().serial, waiter);
        w.withdraw(waiter);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.comparison().unwrap().view.cursor, Some(1));
        eprintln!(
            "dispatch original={original}, next={next}, reverse={reverse}, distinct waiter={waiter}"
        );
    }

    #[test]
    fn comparison_explicit_visible_cancel_suppresses_only_exact_demand_and_can_resume() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "cancel-a.bin", &vec![0xa5; 1024], true);
        let b = open(&mut w, &ctx, &temp, "cancel-b.bin", &vec![0x88; 1024], true);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        fn hold(
            w: &mut Workspace,
            ctx: &egui::Context,
        ) -> (usize, u64, std::sync::mpsc::Sender<()>) {
            w.demand_comparison_view(ctx);
            let mut r = w.comparison_reading.take().unwrap();
            let side = r.side;
            let result = r.job.join.join().unwrap();
            let signal = Arc::new(Signal {
                id: operation_id(),
                since: Instant::now() - Duration::from_millis(510),
                progress: Mutex::new(None),
                shown: AtomicBool::new(false),
                cancel: AtomicBool::new(false),
            });
            let (release, wait) = std::sync::mpsc::channel();
            r.job = task_with_signal(ctx, "held-visible-cancel", signal, move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                result
            })
            .unwrap();
            let id = r.job.signal.id;
            w.comparison_reading = Some(r);
            (side, id, release)
        }
        w.comparison.as_mut().unwrap().view.choose(256, false);
        let (side, id, release) = hold(&mut w, &ctx);
        assert_eq!(w.progress().unwrap().id, id);
        w.cancel_progress(id);
        assert!(w.progress().unwrap().cancelling);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        assert!(w.comparison().unwrap().retry_needed());
        assert!(w.tabs.iter().all(|t| t.doc.is_some()));
        let mut served = Vec::new();
        for _ in 0..4 {
            w.demand_comparison_view(&ctx);
            if let Some(r) = &w.comparison_reading {
                served.push(r.side);
            }
            pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        }
        assert!(!served.contains(&side) && served.contains(&(1 - side)));
        eprintln!(
            "cancel id={id} side={side}; unchanged demand served={served:?}, own doc returned"
        );
        // A true new visible range, rather than a frame repaint, resumes.
        w.comparison.as_mut().unwrap().view.choose(768, false);
        w.demand_comparison_view(&ctx);
        let new_id = w.comparison_reading.as_ref().unwrap().job.signal.id;
        assert_ne!(id, new_id);
        w.cancel_progress(id);
        assert!(
            !w.comparison_reading
                .as_ref()
                .unwrap()
                .job
                .signal
                .cancelled()
        );
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        verify_views(&mut w, &ctx);
        assert_eq!(w.compare_cell(0, 768), Cell::Data(0xa5));
        assert_eq!(w.compare_cell(1, 768), Cell::Data(0x88));
        // Explicit Retry also releases a paused exact demand.
        w.comparison.as_mut().unwrap().view.choose(512, false);
        let (_, id, release) = hold(&mut w, &ctx);
        w.cancel_progress(id);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        w.compare_retry(&ctx);
        verify_views(&mut w, &ctx);
        assert_eq!(w.compare_cell(0, 512), Cell::Data(0xa5));
        assert_eq!(w.compare_cell(1, 512), Cell::Data(0x88));
        assert!(!w.comparison().unwrap().retry_needed());
    }

    #[test]
    fn comparison_panicking_worker_reports_original_pair_without_changing_new_owner() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        for next in [0, 1, 2] {
            let mut w = Workspace::default();
            let a = open(&mut w, &ctx, &temp, "old-a.bin", &[0xa5], false);
            let b = open(&mut w, &ctx, &temp, "old-b.bin", &[0x88], false);
            let c = open(&mut w, &ctx, &temp, "new-c.bin", &[1], false);
            let d = open(&mut w, &ctx, &temp, "new-d.bin", &[2], false);
            w.accept_pair(
                Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &ctx,
            )
            .unwrap();
            let mut old = w.comparing.take().unwrap();
            let old_id = old.job.signal.id;
            let _ = old.job.join.join().unwrap();
            let (release, wait) = std::sync::mpsc::channel::<()>();
            old.job = task_with_signal(&ctx, "old-panic", old.job.signal, move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                panic!("injected old failure")
            })
            .unwrap();
            w.comparing = Some(old);
            let expected = match next {
                0 => Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                1 => Pair {
                    ids: [c, d],
                    bases: [0, 0],
                },
                _ => Pair {
                    ids: [b, c],
                    bases: [0, 0],
                },
            };
            if next != 0 {
                w.accept_pair(expected, &ctx).unwrap();
                assert!(w.queued.is_some());
            }
            release.send(()).unwrap();
            pump(&mut w, &ctx, |w| w.compare_job_id() != Some(old_id));
            let error = w.failure.as_ref().unwrap().get(Lang::En);
            assert!(error.contains("old-a.bin") && error.contains("old-b.bin"));
            assert_eq!(
                error
                    .matches("Comparison worker ended unexpectedly")
                    .count(),
                1
            );
            let state = w.comparison().unwrap();
            assert_eq!(state.pair, expected);
            assert_eq!(state.needs_retry, next == 0);
            if next != 0 {
                assert!(!state.status.get(Lang::En).contains("unexpectedly"));
            } else {
                assert!(state.status.get(Lang::En).contains("unexpectedly"));
                w.compare_retry(&ctx);
            }
            pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
            verify_views(&mut w, &ctx);
            assert!(w.compare_valid() && w.tabs.iter().all(|t| !t.search_busy && t.doc.is_some()));
        }
    }
    #[test]
    #[ignore = "actual capacity-sized paged input; focused source/late cancellation fault"]
    fn comparison_cancelled_visible_read_preserves_real_source_invalidation() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let path = temp.0.join("invalid-visible.bin");
        fs::File::create(&path)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        w.launch_open(OpenRequest::new(path.clone(), OpenOptions::default()), &ctx);
        pump(&mut w, &ctx, |w| !w.opening());
        let a = w.active.unwrap();
        let b = open(&mut w, &ctx, &temp, "valid-other.bin", &[0x88], false);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        w.comparison.as_mut().unwrap().view.choose(4096, false);
        w.demand_comparison_view(&ctx);
        let mut r = w.comparison_reading.take().unwrap();
        assert_eq!(r.side, 0);
        let (mut doc, _) = r.job.join.join().unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(1)
            .unwrap();
        assert!(doc.read_range(ByteRange::new(0, 1).unwrap()).is_err());
        assert!(doc.source_invalid());
        // Inject a primary cancellation while retaining the true Document
        // final source invalidity just proved by real filesystem mutation.
        let signal = Arc::new(Signal {
            id: operation_id(),
            since: Instant::now() - Duration::from_millis(510),
            progress: Mutex::new(None),
            shown: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let (release, wait) = std::sync::mpsc::channel::<()>();
        r.job = task_with_signal(&ctx, "held-invalid-cancel", signal, move |_| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            (doc, Err(Error::Cancelled))
        })
        .unwrap();
        w.comparison_reading = Some(r);
        let id = w.progress().unwrap().id;
        w.cancel_progress(id);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        assert!(w.tabs.iter().find(|t| t.id == a).unwrap().invalid);
        assert!(!w.tabs.iter().find(|t| t.id == b).unwrap().invalid);
        assert!(!w.compare_valid());
        let error = w.failure.as_ref().unwrap().get(Lang::En);
        assert!(error.contains("invalid-visible.bin") && error.contains("Source invalid"));
        eprintln!(
            "read job={id} retained source invalidity despite injected primary Cancelled: {error}"
        );
    }
    #[test]
    fn comparison_canonical_pair_acceptance_reuses_live_and_completed_intents() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "canonical-a.bin", &[1, 2, 3], false);
        let b = open(&mut w, &ctx, &temp, "canonical-b.bin", &[1, 9, 3], false);
        let c = open(&mut w, &ctx, &temp, "canonical-c.bin", &[3, 2, 1], false);
        let ab = Pair {
            ids: [a, b],
            bases: [0, 0],
        };
        let ac = Pair {
            ids: [a, c],
            bases: [0, 0],
        };
        assert!(!w.pair_reusable(ab).unwrap());
        let CompareAcceptance::Started(first) = w.accept_pair(ab, &ctx).unwrap() else {
            panic!("initial Full must start")
        };
        let release = w.hold_initial_comparison_for_test(&ctx);
        let revision = w.comparison().unwrap().revision;
        let full = w.comparison().unwrap().full_revision;
        let fresh = w.comparison().unwrap().freshness;
        assert!(w.pair_reusable(ab).unwrap());
        assert_eq!(w.accept_pair(ab, &ctx).unwrap(), CompareAcceptance::Reused);
        assert_eq!(w.compare_job_id(), Some(first));
        assert!(w.queued.is_none());
        // True reentry changes verification freshness but not scan authority.
        w.switch(c);
        assert_eq!(w.accept_pair(ab, &ctx).unwrap(), CompareAcceptance::Reused);
        assert_ne!(w.comparison().unwrap().freshness, fresh);
        assert_eq!(w.comparison().unwrap().revision, revision);
        assert_eq!(w.comparison().unwrap().full_revision, full);
        w.compare_retry(&ctx);
        assert!(w.comparison_pending().is_none() && w.queued.is_none());
        assert_eq!(w.compare_job_id(), Some(first));

        // Changed canonical keys are not equivalent. Reserve exactly once,
        // then reuse the queued Full even though the queue is already full.
        assert!(!w.pair_reusable(ac).unwrap());
        let accepted = w.accept_pair(ac, &ctx).unwrap();
        let CompareAcceptance::Reserved {
            serial,
            incumbent: Some(owner),
        } = accepted
        else {
            panic!("changed pair must reserve behind original Full")
        };
        assert_eq!(owner, first);
        let revision = w.comparison().unwrap().revision;
        let full = w.comparison().unwrap().full_revision;
        let reused = w.accept_pair(ac, &ctx).unwrap();
        assert_eq!(reused, CompareAcceptance::Reused);
        assert_eq!(w.queued.as_ref().unwrap().serial, serial);
        assert_eq!(w.comparison().unwrap().revision, revision);
        assert_eq!(w.comparison().unwrap().full_revision, full);
        w.cancel_reserved_comparison_incumbent(reused, first);
        assert!(!w.comparing.as_ref().unwrap().job.signal.cancelled());
        assert!(
            w.accept_pair(ab, &ctx).is_err(),
            "unrelated pair must not replace occupied wait slot"
        );
        assert_eq!(w.queued.as_ref().unwrap().serial, serial);
        w.cancel_reserved_comparison_incumbent(accepted, first.wrapping_add(1));
        assert!(!w.comparing.as_ref().unwrap().job.signal.cancelled());
        w.cancel_reserved_comparison_incumbent(accepted, first);
        assert!(w.comparing.as_ref().unwrap().job.signal.cancelled());
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        verify_views(&mut w, &ctx);
        let round = w.comparison().unwrap().result.as_ref().unwrap().round();
        assert_eq!(w.comparison().unwrap().pair, ac);
        assert_eq!(w.accept_pair(ac, &ctx).unwrap(), CompareAcceptance::Reused);
        assert_eq!(
            w.comparison().unwrap().result.as_ref().unwrap().round(),
            round
        );
        assert!(!w.busy());
        // Explicit retry after successful Full actually starts a new scan.
        w.compare_retry(&ctx);
        assert!(w.compare_job_id().is_some());
        pump(&mut w, &ctx, |w| !w.busy());
        assert_ne!(
            w.comparison().unwrap().result.as_ref().unwrap().round(),
            round
        );
        assert!(w.tabs.iter().all(|t| t.doc.is_some() && !t.search_busy));
        eprintln!(
            "A1-A3 initial/reentry/retry-equivalent, reserved/reused/foreign rejection/cancel owner, completed/retry passed"
        );
    }

    #[test]
    fn comparison_canonical_cancel_failure_and_withdraw_are_not_live_intents() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "canonical-fail-a.bin", &[1], false);
        let b = open(&mut w, &ctx, &temp, "canonical-fail-b.bin", &[2], false);
        let pair = Pair {
            ids: [a, b],
            bases: [0, 0],
        };
        FAIL_START.with(|v| v.set(Some("compare-scan")));
        assert_eq!(
            w.accept_pair(pair, &ctx).unwrap(),
            CompareAcceptance::FailedToStart
        );
        assert!(!w.pair_reusable(pair).unwrap());
        let CompareAcceptance::Started(old) = w.accept_pair(pair, &ctx).unwrap() else {
            panic!("failed scan must restart")
        };
        let release = w.hold_initial_comparison_for_test(&ctx);
        w.cancel_compare_progress(old);
        assert!(!w.pair_reusable(pair).unwrap());
        let CompareAcceptance::Reserved {
            serial,
            incumbent: Some(owner),
        } = w.accept_pair(pair, &ctx).unwrap()
        else {
            panic!("cancelled incumbent requires real reservation")
        };
        assert_eq!(owner, old);
        w.withdraw(serial);
        assert!(!w.pair_reusable(pair).unwrap());
        assert!(w.comparison().unwrap().result.is_none());
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.busy());
        assert!(!w.compare_round_valid());
        assert!(!w.pair_reusable(pair).unwrap());
        let CompareAcceptance::Started(next) = w.accept_pair(pair, &ctx).unwrap() else {
            panic!("withdrawn Full cannot be reused")
        };
        assert_ne!(next, old);
        pump(&mut w, &ctx, |w| !w.busy());
        verify_views(&mut w, &ctx);
        assert_eq!(w.comparison().unwrap().result_total(), Some(1));
        eprintln!("A2 failed/cancelled/withdrawn Full new acceptance and recovery passed");
    }

    #[test]
    fn comparison_logical_view_cancel_cached_excursion_and_unchanged_repaint() {
        let ctx = egui::Context::default();
        let temp = super::super::tests::Temp::new();
        let mut w = Workspace::default();
        let a = open(&mut w, &ctx, &temp, "demand-a.bin", &vec![0xa5; 1024], true);
        let b = open(&mut w, &ctx, &temp, "demand-b.bin", &vec![0x88; 1024], true);
        scan(
            &mut w,
            &ctx,
            Pair {
                ids: [a, b],
                bases: [0, 0],
            },
        );
        verify_views(&mut w, &ctx);
        let p0 = w.comparison().unwrap().desired_read;
        w.comparison.as_mut().unwrap().view.choose(1, false);
        w.reconcile_comparison_view();
        assert_eq!(
            w.comparison().unwrap().desired_read,
            p0,
            "same visible BIN range/cursor-in-range"
        );
        w.comparison.as_mut().unwrap().view.choose(256, false);
        w.demand_comparison_view(&ctx);
        let (id, side, demand_generation) = {
            let r = w.comparison_reading.as_ref().unwrap();
            (r.job.signal.id, r.side, r.generation)
        };
        assert_eq!(side, 0);
        assert!(w.cancel_compare_progress(id));
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        assert_eq!(
            w.comparison().unwrap().suspended_read[side],
            Some(demand_generation)
        );
        for _ in 0..3 {
            w.demand_comparison_view(&ctx);
            assert!(w.comparison_reading.as_ref().is_none_or(|r| r.side != side));
            pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        }
        assert_eq!(w.compare_cell(1, 256), Cell::Data(0x88));
        assert_eq!(
            w.comparison().unwrap().suspended_read[side],
            Some(demand_generation)
        );
        // Return to A's still cached P0. A cache hit is a real demand
        // transition, not an excuse to leave the suspended generation.
        w.comparison.as_mut().unwrap().view.choose(0, false);
        w.demand_comparison_view(&ctx);
        assert!(w.comparison_reading.as_ref().is_none_or(|r| r.side != side));
        assert!(w.comparison().unwrap().suspended_read[side].is_none());
        assert_ne!(
            w.comparison().unwrap().desired_read[side].unwrap().0,
            demand_generation
        );
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        compare_values(&w, 0, (Cell::Data(0xa5), Cell::Data(0x88)));
        w.comparison.as_mut().unwrap().view.choose(256, false);
        w.demand_comparison_view(&ctx);
        let r = w.comparison_reading.as_ref().unwrap();
        assert_eq!(r.side, side);
        assert_ne!(r.job.signal.id, id);
        assert_ne!(r.generation, demand_generation);
        pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
        verify_views(&mut w, &ctx);
        compare_values(&w, 256, (Cell::Data(0xa5), Cell::Data(0x88)));
        assert!(w.tabs.iter().all(|t| t.doc.is_some()));
        eprintln!(
            "B1 cached excursion cleared exact pause; unchanged repaint and other side preserved"
        );
    }

    #[test]
    fn comparison_logical_view_changes_during_borrow_do_not_publish_stale_result_or_pause() {
        for fail in [false, true] {
            let ctx = egui::Context::default();
            let temp = super::super::tests::Temp::new();
            let mut w = Workspace::default();
            let a = open(&mut w, &ctx, &temp, "borrow-a.bin", &vec![0xa5; 1024], true);
            let b = open(&mut w, &ctx, &temp, "borrow-b.bin", &vec![0x88; 1024], true);
            scan(
                &mut w,
                &ctx,
                Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
            );
            verify_views(&mut w, &ctx);
            w.comparison.as_mut().unwrap().view.choose(256, false);
            w.demand_comparison_view(&ctx);
            let mut r = w.comparison_reading.take().unwrap();
            let old = r.generation;
            let side = r.side;
            let id = r.job.signal.id;
            let signal = r.job.signal.clone();
            let mut result = r.job.join.join().unwrap();
            if fail {
                result.1 = Err(Error::Io {
                    operation: "injected obsolete view",
                    source: std::io::Error::other("old diagnostic"),
                });
            }
            let (release, wait) = std::sync::mpsc::channel();
            r.job = task_with_signal(&ctx, "held-logical-demand", signal, move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                result
            })
            .unwrap();
            w.comparison_reading = Some(r);
            let former = w.comparison().unwrap().desired_read;
            // A->B->A committed while the read slot remains borrowed.
            // Both sides must observe both transitions, even without I/O.
            w.comparison.as_mut().unwrap().view.choose(0, false);
            w.demand_comparison_view(&ctx);
            let middle = w.comparison().unwrap().desired_read;
            w.comparison.as_mut().unwrap().view.choose(256, false);
            w.demand_comparison_view(&ctx);
            let current = w.comparison().unwrap().desired_read;
            for i in 0..2 {
                assert_ne!(former[i].unwrap().0, middle[i].unwrap().0);
                assert_ne!(middle[i].unwrap().0, current[i].unwrap().0);
                assert_eq!(former[i].unwrap().1, current[i].unwrap().1);
            }
            assert!(w.comparison_reading.as_ref().unwrap().generation == old);
            if !fail {
                assert!(w.cancel_compare_progress(id));
            }
            assert!(w.comparison().unwrap().suspended_read[side].is_none());
            release.send(()).unwrap();
            pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
            assert!(w.tabs.iter().all(|t| t.doc.is_some()));
            assert!(!w.comparison().unwrap().read_failed[side]);
            if fail {
                assert!(w.failure.is_some(), "obsolete true diagnostic is retained");
            }
            // Old result cannot masquerade as current despite returning to
            // same range. New source acquisition produces a new job.
            w.demand_comparison_view(&ctx);
            let r = w.comparison_reading.as_ref().unwrap();
            assert_eq!(r.side, side);
            assert_ne!(r.job.signal.id, id);
            assert_eq!(r.generation, current[side].unwrap().0);
            pump(&mut w, &ctx, |w| w.comparison_reading.is_none());
            verify_views(&mut w, &ctx);
            compare_values(&w, 256, (Cell::Data(0xa5), Cell::Data(0x88)));
            eprintln!(
                "B2/B3 busy excursion, obsolete {} result, exact new generation reacquired",
                if fail { "failure" } else { "cancelled" }
            );
        }
    }
}
