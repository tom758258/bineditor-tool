//! The workspace transfers the Core document to one visible-read worker at a time.
//! Results are adopted only for their exact tab and current request. Saves use a separate immutable snapshot.
use crate::i18n::{Lang, Message};
use crate::model::{Position, Selection};
use bineditor_tool_core::{
    AddressUnit, ByteRange, Control, Document, EDIT_LIMIT, EditMode, EditOperation, EditPreview,
    EditRequest, EditResult, Error, Format, FormatChoice, Fragment, History, HistorySummary,
    NoControl, OpenOptions, Permission, PreparedEdit, Progress, ReadMode, SourceInfo, StorageKind,
    TransferPlan, TransferSource,
};
use eframe::egui;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// Reserve a leading quote for escaped native paths. Quote literal lookalikes
// too, so neither escape text nor a real U+FFFD can impersonate raw units.
pub(crate) fn source_text(path: &Path) -> String {
    match path.to_str() {
        Some(text) if !text.starts_with('"') => text.to_owned(),
        _ => format!("{path:?}"),
    }
}

pub(crate) type DocumentId = u64;
// Bulk preparation builds a replacement; bound synchronous work by the actual
// data involved, rather than the count of newly inserted bytes.
const SYNC_EDIT_BYTES: u64 = 256 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cell {
    Outside,
    Pending,
    Unavailable,
    Gap,
    Data(u8),
}
impl Cell {
    pub fn label(self, lang: Lang) -> String {
        match self {
            Self::Data(v) => format!("{v:02X}"),
            Self::Gap => lang.text("未定義", "Undefined").into(),
            Self::Outside => lang.text("範圍外", "Outside").into(),
            Self::Unavailable => lang.text("錯誤", "Error").into(),
            Self::Pending => lang.text("讀取中", "Pending").into(),
        }
    }
}
#[derive(Debug)]
pub(crate) struct View {
    pub range: ByteRange,
    cells: Vec<Cell>,
}
fn cursor_window(
    byte: u64,
    bounds: ByteRange,
    visible: ByteRange,
    inspect: bool,
) -> Option<ByteRange> {
    if byte < bounds.start() || byte >= bounds.end() {
        return None;
    }
    let len = (bounds.end() - byte).min(if inspect { 4 } else { 1 });
    let r = ByteRange::from_len(byte, len).ok()?;
    (byte < visible.start() || r.end() > visible.end()).then_some(r)
}
impl View {
    fn from_fragments(range: ByteRange, fragments: Vec<Fragment>) -> Self {
        let mut cells = vec![Cell::Pending; range.len() as usize];
        for f in fragments {
            match f {
                Fragment::Data { start, bytes } => {
                    let i = (start - range.start()) as usize;
                    for (cell, b) in cells[i..i + bytes.len()].iter_mut().zip(bytes) {
                        *cell = Cell::Data(b)
                    }
                }
                Fragment::Gap { start, len } => {
                    let i = (start - range.start()) as usize;
                    cells[i..i + len as usize].fill(Cell::Gap)
                }
            }
        }
        Self { range, cells }
    }
    pub fn cell(&self, byte: u64) -> Cell {
        byte.checked_sub(self.range.start())
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| self.cells.get(i))
            .copied()
            .unwrap_or(Cell::Pending)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Demand {
    serial: u64,
    id: DocumentId,
    version: u64,
    range: ByteRange,
    count: Option<ByteRange>,
    cursor: Option<ByteRange>,
}

pub(crate) enum ReadFailure {
    Cancelled,
    Failed(u64, Message),
    // The global report owns this event. Keep the tab's invalid state
    // without promoting the same failure again on close.
    Reported(Message),
}
impl ReadFailure {
    pub fn get(&self, lang: Lang) -> &str {
        match self {
            Self::Cancelled => lang.text("讀取已取消", "Read cancelled"),
            Self::Failed(_, message) | Self::Reported(message) => message.get(lang),
        }
    }
}
pub(crate) mod checksum;
mod compare;
mod search;
pub(crate) use compare::{CompareAcceptance, CompareState, Pair};
use compare::{CompareCopyOrigin, ComparePrompt, CompareReading, Comparing};
use search::{Action, Waiting};
pub(crate) use search::{PageAction, Query};
pub(crate) mod export;
mod external;
pub(crate) mod option_table;
pub(crate) struct Tab {
    pub pending_save: Option<export::save::Pending>,
    external_epoch: u64,
    external_notice_epoch: u64,
    external_notice_seen: bool,
    external: external::Status,
    requested_read_only: bool,
    check: u64,
    paused: bool,
    pub calculator: checksum::Calculator,
    pub search: search::Search,
    search_busy: bool,
    read_source: Option<bineditor_tool_core::SearchSource>,
    pub id: DocumentId,
    pub path: Option<PathBuf>,
    source: Option<SourceInfo>,
    pub format: Format,
    pub permission: Permission,
    pub storage: StorageKind,
    version: u64,
    core_id: u64,
    pub option_layout_epoch: u64,
    defined: u64,
    pub position: Position,
    doc: Option<Document>,
    pub view: Option<View>,
    pub error: Option<ReadFailure>,
    pub invalid: bool,
    count: Option<(ByteRange, u64)>,
    cursor_value: Option<View>,
    inspecting: bool,
    demand: Option<Demand>,
    pub visible_rows: u64,
    pub hex_input: bool,
    pub outside_input_blocked: bool,
    pub tail_stop: bool,
    pub mode: EditMode,
    edit_busy: bool,
}
impl Tab {
    fn new(id: DocumentId, doc: Document) -> Self {
        Self {
            id,
            pending_save: None,
            external_epoch: 0,
            external_notice_epoch: 0,
            external_notice_seen: false,
            external: Default::default(),
            requested_read_only: doc.permission() == Permission::RequestedReadOnly,
            check: 0,
            paused: false,
            calculator: Default::default(),
            search: Default::default(),
            search_busy: false,
            read_source: (!doc.can_edit()).then(|| doc.search_source()),
            path: doc.source_opt().map(|source| source.path().to_owned()),
            source: doc.source_opt().cloned(),
            format: doc.format(),
            permission: doc.permission(),
            storage: doc.storage_kind(),
            version: doc.version(),
            core_id: doc.id(),
            option_layout_epoch: 0,
            defined: doc.defined_bytes(),
            position: Position::new(doc.bounds()),
            doc: Some(doc),
            view: None,
            error: None,
            invalid: false,
            count: None,
            cursor_value: None,
            inspecting: false,
            demand: None,
            visible_rows: 1,
            hex_input: true,
            outside_input_blocked: false,
            tail_stop: false,
            mode: EditMode::Overwrite,
            edit_busy: false,
        }
    }
    pub fn name(&self) -> Message {
        self.path.as_ref().map_or_else(
            || msg!("未命名 {}", "Untitled {}", self.id),
            |path| source_text(Path::new(path.file_name().unwrap_or(path.as_os_str()))).into(),
        )
    }
    pub fn set_edit_mode(&mut self, mode: EditMode) {
        if self.mode != mode {
            self.mode = mode;
            self.search.invalidate_replacement_preview();
        }
    }
    pub fn set_address_unit(&mut self, unit: AddressUnit) {
        if self.position.unit != unit {
            self.position.unit = unit;
            self.search.invalidate_replacement_preview();
        }
    }
    pub fn source_label(&self) -> Message {
        self.path
            .as_ref()
            .map_or_else(|| self.name(), |path| source_text(path).into())
    }
    fn checking_capacity(&self) -> bool {
        self.check != 0 && self.permission == Permission::CapacityReadOnly
    }
    pub fn cell(&self, byte: u64) -> Cell {
        if !self.position.contains(byte) {
            return Cell::Outside;
        }
        if self.invalid || self.checking_capacity() || self.error.is_some() {
            return Cell::Unavailable;
        }
        if let Some(doc) = self.doc.as_ref().filter(|d| d.can_edit()) {
            return doc.editable_byte(byte).map_or(Cell::Gap, Cell::Data);
        }
        self.view.as_ref().map_or(Cell::Pending, |v| v.cell(byte))
    }
    pub fn status_cell(&self, byte: u64) -> Cell {
        match self.cell(byte) {
            Cell::Pending => self
                .cursor_value
                .as_ref()
                .map_or(Cell::Pending, |v| v.cell(byte)),
            cell => cell,
        }
    }
    pub fn defined_count(&self) -> u64 {
        self.defined
    }
    pub fn selection_defined(&self) -> Option<u64> {
        let r = self.position.selection?.range();
        if self.invalid || self.checking_capacity() || self.error.is_some() {
            return None;
        }
        if self.format == Format::Binary {
            return Some(r.len());
        }
        if r == self.position.bounds {
            return Some(self.defined);
        }
        if let Some(doc) = self.doc.as_ref().filter(|d| d.can_edit()) {
            return doc.defined_in(r, &mut NoControl).ok();
        }
        self.count.filter(|(range, _)| *range == r).map(|(_, n)| n)
    }
    fn count_request(&self) -> Option<ByteRange> {
        (self.format == Format::IntelHex && self.selection_defined().is_none())
            .then(|| self.position.selection.map(|s| s.range()))
            .flatten()
    }
    fn cursor_request(&self, range: ByteRange) -> Option<ByteRange> {
        let byte = self.position.selection?.cursor;
        let r = cursor_window(byte, self.position.bounds, range, self.inspecting)?;
        (!self.cursor_value.as_ref().is_some_and(|v| v.range == r)).then_some(r)
    }
    fn matches_demand(&self, key: Demand) -> bool {
        // A modal Apply can change the selection/viewport after demand_view
        // ran but before the worker is collected in this very frame.
        self.demand == Some(key)
            && self.position.visible_range(self.visible_rows) == key.range
            && self.count_request() == key.count
            && self.cursor_request(key.range) == key.cursor
    }
    pub fn bookmark_epoch(&self) -> u64 {
        self.external_epoch
    }
    pub fn content_version(&self) -> u64 {
        self.version
    }
    pub fn can_edit(&self) -> bool {
        !self.invalid && self.error.is_none() && self.doc.as_ref().is_some_and(Document::can_edit)
    }
    pub fn editable(&self) -> bool {
        self.can_edit() && !self.edit_busy && !self.search_busy
    }
    fn edit_committed(&mut self, result: EditResult, placement: &Placement) {
        if result.changed {
            if result.old_len != result.new_len {
                self.option_layout_epoch = operation_id();
            }
            self.pending_save = None;
            let doc = self.doc.as_ref().expect("editable document");
            self.calculator.invalidate();
            self.search.edited();
            self.version = doc.version();
            self.defined = doc.defined_bytes();
            self.position.set_bounds(doc.bounds(), self.visible_rows);
            self.refresh();
        }
        if let Some(summary) = result.replacement_summary {
            if result.changed
                && matches!(
                    placement,
                    Placement::Replacement(_)
                        | Placement::ReplacementHistory(_, _)
                        | Placement::Undo
                        | Placement::Redo
                )
            {
                self.position.choose_selection(
                    Selection {
                        anchor: summary.first.end() - 1,
                        cursor: summary.first.start(),
                    },
                    self.visible_rows,
                );
                self.position.reveal_column = true;
                self.tail_stop = false;
            }
            return;
        }
        match placement {
            Placement::Typed(_) => {
                // A valid same-value overwrite also advances the cursor.
                let byte = result.range.start();
                let end = self.position.bounds.end();
                if result.mode == EditMode::Insert || byte + 1 < end {
                    self.position.choose(byte + 1, false, self.visible_rows);
                    self.position.reveal_column = true;
                }
                self.tail_stop = result.mode == EditMode::Overwrite && byte + 1 == end;
            }
            Placement::Batch(selection, _) | Placement::Transfer(selection, ..)
                if result.changed =>
            {
                let moved_selection = selection.filter(|s| {
                    result.mode == EditMode::Insert
                        && s.range().len() > 1
                        && result.range.start() == s.range().start()
                });
                if let Some(s) = moved_selection {
                    let len = result.range.len();
                    self.position.choose_selection(
                        Selection {
                            anchor: s.anchor + len,
                            cursor: s.cursor + len,
                        },
                        self.visible_rows,
                    );
                } else if matches!(placement, Placement::Transfer(Some(s), ..) if s.anchor > s.cursor)
                {
                    self.position.choose_selection(
                        Selection {
                            anchor: result.range.end() - 1,
                            cursor: result.range.start(),
                        },
                        self.visible_rows,
                    );
                } else {
                    self.position.choose_range(result.range, self.visible_rows);
                }
                self.position.reveal_column = true;
                self.tail_stop = false;
            }
            Placement::Resize(_) | Placement::Undo | Placement::Redo if result.changed => {
                let end = self.position.bounds.end();
                if self.position.bounds.is_empty() {
                    self.position.set_selection(None);
                } else {
                    let start = result
                        .range
                        .start()
                        .clamp(self.position.bounds.start(), end - 1);
                    let end = if result.new_len < result.old_len {
                        start + 1
                    } else {
                        result.range.end().min(end).max(start + 1)
                    };
                    self.position.choose_range(
                        ByteRange::new(start, end).expect("bounded history placement"),
                        self.visible_rows,
                    );
                }
                self.position.reveal_column = true;
                self.tail_stop = false;
            }
            _ => {}
        }
    }
    pub fn modified(&self) -> bool {
        self.doc.as_ref().is_some_and(Document::modified)
    }
    pub fn modified_at(&self, byte: u64) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.modified_at(byte))
    }
    pub fn state_label(&self, lang: Lang) -> &'static str {
        match self.permission {
            Permission::Editable => match (self.mode, self.modified()) {
                (EditMode::Overwrite, true) => lang.text("覆寫 · 修改", "Overwrite · Modified"),
                (EditMode::Overwrite, false) => {
                    lang.text("覆寫 · 未修改", "Overwrite · Unmodified")
                }
                (EditMode::Insert, true) => lang.text("插入 · 修改", "Insert · Modified"),
                (EditMode::Insert, false) => lang.text("插入 · 未修改", "Insert · Unmodified"),
            },
            Permission::RequestedReadOnly => lang.text("指定唯讀", "Requested read-only"),
            Permission::CapacityReadOnly => {
                lang.text("超過 256 MiB，唯讀", "Over 256 MiB, read-only")
            }
        }
    }
    pub fn read_event(&self) -> Option<u64> {
        if let Some(ReadFailure::Failed(id, _)) = &self.error {
            Some(*id)
        } else {
            None
        }
    }
    fn invalidate(&mut self) {
        self.paused = false;
        self.invalid = true;
        self.calculator.invalidate();
        self.search.changed();
        self.read_source = None;
        self.refresh();
        if self.permission == Permission::CapacityReadOnly {
            self.doc = None
        }
    }
    fn refresh(&mut self) {
        self.demand = None;
        self.view = None;
        self.error = None;
        self.count = None;
        self.cursor_value = None;
    }
}

// Independent of file names and allocator addresses, including picker requests
// which can exist before the workspace sees them.
pub(crate) fn operation_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
struct Signal {
    id: u64,
    shown: AtomicBool,
    cancel: AtomicBool,
    progress: Mutex<Option<Progress>>,
    since: Instant,
}
impl Signal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            id: operation_id(),
            shown: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            progress: Mutex::new(None),
            since: Instant::now(),
        })
    }
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Release)
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}
struct Reporter {
    signal: Arc<Signal>,
    ctx: egui::Context,
    last: Option<Instant>,
    stage: Option<bineditor_tool_core::Stage>,
}
impl Reporter {
    fn new(signal: Arc<Signal>, ctx: egui::Context) -> Self {
        Self {
            signal,
            ctx,
            last: None,
            stage: None,
        }
    }
}
impl Control for Reporter {
    fn cancelled(&mut self) -> bool {
        self.signal.cancelled()
    }
    fn progress(&mut self, p: Progress) {
        self.report_at(p, Instant::now());
    }
}
impl Reporter {
    fn report_at(&mut self, p: Progress, now: Instant) {
        if self
            .last
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(150))
            || self.stage != Some(p.stage)
            || p.total == Some(p.processed)
        {
            if let Ok(mut slot) = self.signal.progress.lock() {
                *slot = Some(p)
            }
            self.last = Some(now);
            self.stage = Some(p.stage);
            self.ctx.request_repaint();
        }
    }
}
struct Task<T> {
    signal: Arc<Signal>,
    join: JoinHandle<T>,
}
impl<T> Task<T> {
    fn finished(&self) -> bool {
        self.join.is_finished()
    }
    fn cancel(&self) {
        self.signal.cancel()
    }
}
fn task<T: Send + 'static>(
    ctx: &egui::Context,
    name: &str,
    work: impl FnOnce(&mut Reporter) -> T + Send + 'static,
) -> std::io::Result<Task<T>> {
    task_with_signal(ctx, name, Signal::new(), work)
}
#[cfg(test)]
thread_local! {static FAIL_START:std::cell::Cell<Option<&'static str>>=const{std::cell::Cell::new(None)};}
fn task_with_signal<T: Send + 'static>(
    ctx: &egui::Context,
    name: &str,
    signal: Arc<Signal>,
    work: impl FnOnce(&mut Reporter) -> T + Send + 'static,
) -> std::io::Result<Task<T>> {
    #[cfg(test)]
    if FAIL_START.get() == Some(name) {
        FAIL_START.set(None);
        return Err(std::io::Error::from_raw_os_error(5));
    }
    let mut control = Reporter::new(signal.clone(), ctx.clone());
    let ctx = ctx.clone();
    let join = thread::Builder::new().name(name.into()).spawn(move || {
        let result = work(&mut control);
        ctx.request_repaint();
        result
    })?;
    Ok(Task { signal, join })
}

#[derive(Debug)]
pub(crate) struct OpenRequest {
    reload: Option<(DocumentId, u64, u64)>,
    pub serial: u64,
    pub path: PathBuf,
    pub options: OpenOptions,
    pub expected: Option<SourceInfo>,
    epoch: Option<u64>,
    pub recent: bool,
}
impl OpenRequest {
    #[cfg(test)]
    pub fn new(path: PathBuf, options: OpenOptions) -> Self {
        let expected = SourceInfo::probe(&path).ok();
        Self {
            path,
            options,
            expected,
            reload: None,
            epoch: None,
            serial: operation_id(),
            recent: false,
        }
    }
    /// Called on the native picker worker before publishing its selection.
    pub fn selected(path: PathBuf, options: OpenOptions) -> Result<Self, Error> {
        let expected = SourceInfo::probe(&path)?;
        Ok(Self {
            path: expected.path().to_owned(),
            options,
            expected: Some(expected),
            reload: None,
            epoch: None,
            serial: operation_id(),
            recent: false,
        })
    }
}
struct Existing {
    id: DocumentId,
    path: PathBuf,
    source: SourceInfo,
}
fn matching(probe: &SourceInfo, existing: &[Existing]) -> Result<Option<DocumentId>, Error> {
    // An existing named path replaced by a new identity must not silently open
    // as another version of the same tab, even if another alias also exists.
    if existing.iter().any(|e| {
        (e.path == probe.path() || e.source.canonical_path() == probe.canonical_path())
            && !e.source.same_snapshot(probe)
    }) {
        return Err(Error::SourceChanged);
    }
    // File identities can be recycled once the last handle is released.
    // A metadata change (including new hard-link creation) may be ambiguous;
    // reject reuse rather than silently select a potentially unrelated snapshot.
    if let Some(e) = existing
        .iter()
        .find(|e| e.source.identity() == probe.identity())
    {
        if !e.source.same_snapshot(probe) {
            return Err(Error::SourceChanged);
        }
        return Ok(Some(e.id));
    }
    Ok(None)
}
enum OpenOutcome {
    WindowState,
    Loaded(Box<Document>),
    Repeat(SourceInfo),
    Format(SourceInfo),
    Failed(Error),
    Checked(Box<OpenOutcome>),
}
fn open_request(
    request: &OpenRequest,
    existing: &[Existing],
    control: &mut dyn Control,
) -> OpenOutcome {
    let result = (|| {
        if control.cancelled() {
            return Err(Error::Cancelled);
        }
        let probe = SourceInfo::probe(&request.path)?;
        if request.expected.as_ref().is_some_and(|previous| {
            !previous.same_snapshot(&probe) || previous.canonical_path() != probe.canonical_path()
        }) {
            return Err(Error::SourceChanged);
        }
        if control.cancelled() {
            return Err(Error::Cancelled);
        }
        if matching(&probe, existing)?.is_some() {
            return Ok(OpenOutcome::Repeat(probe));
        }
        if matches!(
            request.options.format.resolve(&request.path),
            Err(Error::FormatRequired)
        ) {
            return Ok(OpenOutcome::Format(probe));
        }
        let doc = match Document::open_with_control(&request.path, request.options, control) {
            Err(e @ (Error::Hex { .. } | Error::Conflict { .. })) if request.recent => {
                // A format error can precede Core's final successful-open check.
                // Offer a new format only against the same source snapshot.
                let current = SourceInfo::probe(&request.path)?;
                if !probe.same_snapshot(&current)
                    || probe.canonical_path() != current.canonical_path()
                {
                    return Err(Error::SourceChanged);
                }
                return Err(e);
            }
            result => result?,
        };
        let source = doc.source_opt().ok_or(Error::SourceChanged)?;
        if !probe.same_snapshot(source) || probe.canonical_path() != source.canonical_path() {
            return Err(Error::SourceChanged);
        }
        Ok(OpenOutcome::Loaded(Box::new(doc)))
    })();
    result.unwrap_or_else(OpenOutcome::Failed)
}
struct Opening {
    job: Task<(OpenRequest, OpenOutcome)>,
    epoch: u64,
    path: PathBuf,
}
struct ReadResult {
    doc: Document,
    result: Result<(View, Option<u64>, Option<View>), Error>,
}
struct Reading {
    job: Task<ReadResult>,
    key: Demand,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EditTarget {
    core: u64,
    pub id: DocumentId,
    pub version: u64,
    pub selection: Option<Selection>,
    pub len: u64,
    pub bounds: ByteRange,
    pub append: u64,
    pub format: Format,
    pub mode: EditMode,
    pub unit: AddressUnit,
}
// Preview metadata is bounded; keep it inline rather than add an infallible
// heap allocation on the allocation-failure-sensitive preview path.
#[allow(
    clippy::large_enum_variant,
    reason = "bounded preview metadata; no extra heap allocation"
)]
pub(crate) enum PreviewResult {
    Ready(EditPreview),
    Pending(u64),
}
// Captured before dispatch; selection equality alone cannot detect a round trip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReplaceIntent {
    revision: u64,
    navigation: (u64, u64),
    selection: Option<Selection>,
}
impl ReplaceIntent {
    fn capture(t: &Tab) -> Self {
        Self {
            revision: t.search.replacement_revision(),
            navigation: t.search.control_key(),
            selection: t.position.selection,
        }
    }
}
// The UI receives an opaque one-shot plan carrying its originating serial.
// Even two plans for identical document versions cannot exchange approval.
pub(crate) struct ReplaceReady {
    serial: u64,
    plan: bineditor_tool_core::ReplacePlan,
}
impl ReplaceReady {
    pub fn preview(&self) -> &bineditor_tool_core::ReplacePreview {
        self.plan.preview()
    }
}
enum Placement {
    Replacement(ReplaceIntent),
    ReplacementHistory(ReplaceIntent, bool),
    ReplacementSilent,
    Typed(Option<u64>),
    Batch(Option<Selection>, EditMode),
    Resize(EditOperation),
    Transfer(Option<Selection>, u64, TransferKind),
    Undo,
    Redo,
}
mod transfer;
pub(crate) use transfer::message as transfer_error;
pub(crate) use transfer::{TransferInput, TransferOutcome, TransferReady, transfer_failure};

enum TransferKind {
    Import(PathBuf),
    Paste,
}
impl TransferKind {
    fn path(&self) -> Option<&Path> {
        match self {
            Self::Import(path) => Some(path),
            Self::Paste => None,
        }
    }
    fn label(&self, lang: Lang) -> &'static str {
        match self {
            Self::Import(_) => lang.text("匯入檔案", "Import file"),
            Self::Paste => lang.text("貼上 HEX", "Paste HEX"),
        }
    }
}
enum EditWorkKind {
    Replace {
        target: EditTarget,
        current: bool,
        intent: ReplaceIntent,
        generation: u64,
    },
    Transfer {
        kind: TransferKind,
        target: EditTarget,
    },
    Publish {
        target: EditTarget,
    },
    Copy {
        target: EditTarget,
        slot: Arc<Mutex<Option<Document>>>,
    },
    Create {
        unit: AddressUnit,
        epoch: u64,
    },
    Preview {
        target: EditTarget,
    },
    Commit {
        target: EditTarget,
        placement: Placement,
        completion: bool,
    },
}
enum CopyData {
    Text(String),
    Snapshot(Vec<u8>),
}
enum EditWorkResult {
    Replace(Result<bineditor_tool_core::ReplaceOutcome, bineditor_tool_core::ReplaceFailure>),
    Transfer(Result<TransferReady, Error>),
    Copy(Result<CopyData, Error>),
    Published(Result<(), Error>),
    ClipboardReadFailed,
    Created(Result<Document, Error>),
    Preview(Result<EditPreview, Error>),
    Prepared(Result<PreparedEdit, Error>),
}
struct EditWork {
    serial: u64,
    kind: EditWorkKind,
    job: Task<EditWorkResult>,
}
impl EditWork {
    fn target(&self) -> Option<DocumentId> {
        match self.kind {
            EditWorkKind::Create { .. } => None,
            EditWorkKind::Publish { target }
            | EditWorkKind::Copy { target, .. }
            | EditWorkKind::Transfer { target, .. }
            | EditWorkKind::Replace { target, .. }
            | EditWorkKind::Preview { target }
            | EditWorkKind::Commit { target, .. } => Some(target.id),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum Close {
    Page(DocumentId),
    All,
    Exit,
}

#[derive(Clone)]
// Each occurrence owns two immutable byte ranges in the append-only
// status list. Only the current rendering accumulates visible fragments.
struct Offsets {
    zh: std::ops::Range<usize>,
    en: std::ops::Range<usize>,
}
impl Offsets {
    fn get(&self, lang: Lang) -> &std::ops::Range<usize> {
        match lang {
            Lang::Zh => &self.zh,
            Lang::En => &self.en,
        }
    }
}
struct UnseenTransferError {
    id: u64,
    message: Message,
    status: Option<Offsets>,
    tab_seen: Vec<std::ops::Range<usize>>,
    exit: Option<Offsets>,
    seen: Vec<std::ops::Range<usize>>,
}

impl UnseenTransferError {
    // Relative byte ranges survive scrolling, wrapping and rebuilding the exit list.
    fn presented(&mut self, visible: &std::ops::Range<usize>, exit: bool, lang: Lang) -> bool {
        let Some(offsets) = (if exit { &self.exit } else { &self.status }) else {
            return false;
        };
        Self::cover(&mut self.seen, visible, offsets.get(lang))
    }
    fn cover(
        seen: &mut Vec<std::ops::Range<usize>>,
        visible: &std::ops::Range<usize>,
        range: &std::ops::Range<usize>,
    ) -> bool {
        if visible.start <= range.start && visible.end >= range.end {
            return true;
        }
        if visible.end <= range.start || visible.start >= range.end {
            return false;
        }
        let mut part =
            visible.start.saturating_sub(range.start)..visible.end.min(range.end) - range.start;
        seen.retain(|old| {
            if old.end < part.start || old.start > part.end {
                return true;
            }
            part.start = part.start.min(old.start);
            part.end = part.end.max(old.end);
            false
        });
        let complete = part.len() == range.len();
        seen.push(part);
        complete
    }
}

#[derive(Default)]
pub(crate) struct Workspace {
    pub dirs: [Option<PathBuf>; 4],
    pub default_unit: bineditor_tool_core::AddressUnit,
    pub row_bytes: u64,
    pub default_backup: bool,
    pub default_verify: bool,
    pub default_stacked: bool,
    pub default_list: Option<bool>,
    pub bad_dir: bool,
    pub state_root: Option<PathBuf>,
    pub bookmarks: crate::layout::bookmarks::Bookmarks,
    pub output: export::Output,
    // The foreground owns its typed handle through collection, including on exit.
    table_job: std::sync::Weak<Signal>,
    pub option_files: Vec<(u64, bineditor_tool_core::safe_output::FileVersion)>,
    pub option_pending_paths: Vec<(u64, PathBuf)>,
    pub option_retained: usize,
    checks: external::Checks,
    #[cfg(test)]
    pub hold_source_checks: bool,
    reloading: Option<DocumentId>,
    pub reload_prompt: Option<OpenRequest>,
    pub(crate) lang: Lang,
    pub tabs: Vec<Tab>,
    history: History,
    pub discard_prompt: Option<Close>,
    pub active: Option<DocumentId>,
    pub(crate) comparison: Option<CompareState>,
    comparing: Option<Comparing>,
    compare_prompt: Option<ComparePrompt>,
    comparison_copy: Option<CompareCopyOrigin>,
    array_copy: Option<transfer::ArrayCopy>,
    comparison_reading: Option<CompareReading>,
    next: u64,
    epoch: u64,
    tab_revision: u64,
    opening: Option<Opening>,
    reading: Option<Reading>,
    edit_work: Option<EditWork>,
    transfer_result: Option<(u64, EditTarget, TransferOutcome)>,
    unseen_transfer_errors: Vec<UnseenTransferError>,
    pending_transfer_error: Option<Offsets>,
    field_read_failed: bool,
    clipboard_write_failed: bool,
    pending_copy: Option<(u64, EditTarget)>,
    paste_after_grid_copy: Option<egui::Id>,
    clipboard: Arc<Mutex<transfer::Clipboard>>,
    #[cfg(test)]
    copy_dispatches: u64,
    field_work: Option<transfer::FieldWork>,
    pub(crate) field_submit_blocked: bool,
    field_pending: Option<transfer::FieldRequest>,
    field_paste: Option<(egui::Id, String)>,
    replace_result: Option<(u64, bineditor_tool_core::ReplacePlan)>,
    replacement_approval: Option<(u64, EditTarget, ReplaceIntent, u64)>,
    replacement_generation: u64,
    preview_result: Option<(u64, EditTarget, Result<EditPreview, Error>)>,
    edit_completion: Option<Result<(), Message>>,
    pub queued: Option<Waiting>,
    calculation: Option<checksum::Running>,
    searching: Option<search::Running>,
    pub format_prompt: Option<OpenRequest>,
    pub recent_retry: Option<(OpenRequest, Message)>,
    pub opened_recent: Option<(u64, crate::layout::Recent)>,
    pub notice: Option<Message>,
    pub failure: Option<Message>,
    pub failure_revision: u64,
    pub close_prompt: Option<Close>,
    closing: Option<Close>,
    pub exit_ready: bool,
    pub exit_failure: Option<Message>,
    picker_exit_pending: bool,
    success_at: Option<Instant>,
}
impl Workspace {
    fn next_id(&mut self) -> u64 {
        self.next = self
            .next
            .checked_add(1)
            .expect("request identity exhaustion");
        self.next
    }
    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id) == self.active)
    }
    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| Some(t.id) == self.active)
    }
    fn existing(&self) -> Vec<Existing> {
        self.tabs
            .iter()
            .filter_map(|t| {
                Some(Existing {
                    id: t.id,
                    path: t.path.clone()?,
                    source: t.source.clone()?,
                })
            })
            .collect()
    }
    pub fn tab_revision(&self) -> u64 {
        self.tab_revision
    }
    pub fn switch(&mut self, id: DocumentId) {
        if self.active == Some(id) || !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        self.depart_page();
        self.active = Some(id);
        self.tab_revision = self.tab_revision.wrapping_add(1);
        self.refresh_active();
    }
    pub fn depart_to_manual(&mut self) {
        self.depart_page();
        self.active = None;
        self.tab_revision = self.tab_revision.wrapping_add(1);
    }
    fn depart_page(&mut self) {
        if self.reload_active() {
            self.cancel_open();
        }
        self.reload_prompt = None;
        if self.comparison_active() {
            self.compare_interrupt();
        }
        if self.array_modal() {
            self.cancel_array()
        } else {
            self.supersede_copy()
        }
        self.retire_replace();
        // Switching away retires unconfirmed results even after a round trip.
        if let Some((_, _, result)) = &mut self.preview_result
            && result.is_ok()
        {
            *result = Err(Error::StaleEdit);
        }
        if let Some((_, _, result)) = self.transfer_result.take() {
            self.report_discarded_transfer(result);
        }
        if let Some(w) = &self.edit_work
            && matches!(
                w.kind,
                EditWorkKind::Transfer { .. }
                    | EditWorkKind::Preview { .. }
                    | EditWorkKind::Replace { current: false, .. }
            )
        {
            w.job.cancel();
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.break_group();
        if let Some(old) = self.active_tab_mut() {
            old.search.interrupt();
            old.search.revoke_replacement();
            old.demand = None;
        }
    }
    pub fn retain_edit_focus(&mut self) {
        // An open accepted after editing began must not select another tab.
        // Use the existing request-focus epoch, just as an explicit tab
        // switch disqualifies an older open from stealing focus.
        if self.opening()
            || self.format_prompt.is_some()
            || self.queued.is_some()
            || self
                .edit_work
                .as_ref()
                .is_some_and(|work| matches!(work.kind, EditWorkKind::Create { .. }))
        {
            self.epoch = self.epoch.wrapping_add(1);
        }
    }
    pub fn refresh_active(&mut self) {
        if self.comparison_active() {
            self.compare_interrupt();
            return;
        }
        if let Some(id) = self.active_tab().filter(|t| !t.invalid).map(|t| t.id) {
            self.promote_read(id);
            self.active_tab_mut().unwrap().refresh()
        }
    }
    pub fn cycle(&mut self, reverse: bool) {
        let mut pages: Vec<_> = self.tabs.iter().map(|t| t.id).collect();
        if let Some(c) = &self.comparison {
            pages.push(c.page_id);
        }
        let Some(i) = pages.iter().position(|&id| Some(id) == self.active) else {
            return;
        };
        let n = pages.len();
        let id = pages[if reverse {
            (i + n - 1) % n
        } else {
            (i + 1) % n
        }];
        if self.comparison.as_ref().is_some_and(|c| c.page_id == id) {
            self.enter_comparison()
        } else {
            self.switch(id)
        }
    }
    pub fn opening(&self) -> bool {
        self.opening.is_some()
    }
    pub fn closing(&self) -> bool {
        self.closing.is_some() || self.exit_ready || self.discard_prompt.is_some()
    }
    pub fn open_incumbent(&self) -> bool {
        self.incumbent().is_some()
    }
    pub fn incumbent(&self) -> Option<u64> {
        self.output
            .running
            .as_ref()
            .map(|r| r.id())
            .or_else(|| self.table_job.upgrade().map(|s| s.id))
            .or_else(|| self.compare_job_id())
            .or_else(|| self.opening.as_ref().map(|o| o.job.signal.id))
            .or_else(|| self.format_prompt.as_ref().map(|r| r.serial))
            .or_else(|| self.recent_retry.as_ref().map(|(r, _)| r.serial))
            .or_else(|| self.edit_work.as_ref().map(|w| w.job.signal.id))
            .or_else(|| self.calculation.as_ref().map(|w| w.job.signal.id))
            .or_else(|| self.searching.as_ref().map(|w| w.job.signal.id))
            .or(self.pending_copy.map(|(id, _)| id))
    }
    pub fn can_replace(&self) -> bool {
        self.table_job.upgrade().is_none()
            && self.output.running.as_ref().is_none_or(|r| r.can_cancel())
            && !self
                .calculation
                .as_ref()
                .is_some_and(|w| w.job.signal.cancelled())
            && !self.compare_cancelled()
            && self.queued.is_none()
            && !self.edit_blocked()
            && self.incumbent().is_some()
            && !self
                .searching
                .as_ref()
                .is_some_and(|w| w.job.signal.cancelled())
            && !self
                .opening
                .as_ref()
                .is_some_and(|o| o.job.signal.cancelled())
            && !self.edit_work.as_ref().is_some_and(|w| {
                w.job.signal.cancelled() || matches!(w.kind, EditWorkKind::Publish { .. })
            })
    }
    pub fn replace_and_open(
        &mut self,
        expected: u64,
        request: OpenRequest,
        ctx: &egui::Context,
    ) -> Option<OpenRequest> {
        if self.incumbent() != Some(expected) || !self.can_replace() {
            return Some(request);
        }
        self.launch_open(request, ctx);
        self.cancel_incumbent();
        None
    }
    pub fn waiting_full(&mut self) -> bool {
        let Some(r) = &self.queued else { return false };
        let name = source_text(&r.path);
        if matches!(r.action, Action::Save(..)) {
            self.record_failure(msg!("已有等候儲存 {name}", "Save already waiting {name}"));
            return true;
        }
        if matches!(r.action, Action::Export(_)) {
            self.record_failure(msg!("已有等候匯出 {name}", "Export already waiting {name}"));
            return true;
        }
        if matches!(r.action, Action::Compare(_)) {
            self.record_failure(msg!(
                "已有一件等候比較 · {name}，請先撤回",
                "A comparison is waiting · {name}. Withdraw it first."
            ));
            return true;
        }
        if let Some(id) = r.checksum_id() {
            let label = self.tab_label(id);
            self.record_failure(msg!(
                "已有一件等候校驗 · {label}，請先撤回",
                "A checksum is waiting · {label}. Withdraw it first."
            ));
            return true;
        }
        if let Some(id) = r.search_id() {
            let label = self.tab_label(id);
            self.record_failure(msg!(
                "已有一件等候搜尋 · {label}，請先撤回",
                "A search is waiting · {label}. Withdraw it first."
            ));
            return true;
        }
        self.record_failure(msg!(
            "已有一件等候開啟 · {name}，請先撤回",
            "An open request is already waiting · {name}. Withdraw it first."
        ));
        true
    }
    pub fn withdraw(&mut self, serial: u64) {
        if self.queued.as_ref().is_some_and(|r| r.serial == serial) {
            let waiting = self.queued.take().unwrap();
            self.withdraw_search_waiter(waiting);
        }
    }
    pub fn busy(&self) -> bool {
        self.output.running.is_some()
            || self.table_job.upgrade().is_some()
            || self.comparing.is_some()
            || self.comparison_reading.is_some()
            || self.calculation.is_some()
            || self.searching()
            || self.opening()
            || self.reading.is_some()
            || self.editing()
            || self.field_work.is_some()
    }
    pub fn editing(&self) -> bool {
        self.edit_work.is_some()
    }
    pub fn cancel_edit_work(&mut self) {
        if let Some(work) = &self.edit_work {
            work.job.cancel();
        }
    }
    pub fn take_edit_completion(&mut self) -> Option<Result<(), Message>> {
        self.edit_completion.take()
    }
    pub fn launch_open(&mut self, mut request: OpenRequest, ctx: &egui::Context) {
        if self.closing() || self.picker_exit_pending || self.waiting_full() {
            return;
        }
        request.epoch.get_or_insert(self.epoch);
        if self.open_incumbent() || self.close_prompt.is_some() {
            self.queued = Some(Waiting::open(request));
            return;
        }
        self.start_open(request, self.epoch, ctx);
    }
    fn start_open(&mut self, mut request: OpenRequest, epoch: u64, ctx: &egui::Context) {
        let epoch = *request.epoch.get_or_insert(epoch);
        let mut existing = self.existing();
        if let Some((id, ..)) = request.reload {
            existing.retain(|e| e.id != id);
        }
        let path = request.path.clone();
        let probe = self.output.open_probe(path.clone());
        let inspect = request.reload.is_none();
        let root = self.state_root.clone();
        match task(ctx, "open-document", move |control| {
            if crate::layout::reserved(root.as_deref(), &request.path) {
                return (request, OpenOutcome::WindowState);
            }
            if inspect {
                probe()
            }
            let outcome = open_request(&request, &existing, control);
            (request, outcome)
        }) {
            Ok(job) => self.opening = Some(Opening { job, epoch, path }),
            Err(e) => self.record_failure(msg!(
                "{} · 無法開始開啟：{e}",
                "{} · Cannot start open: {e}",
                source_text(&path)
            )),
        }
    }
    pub fn answer_format(&mut self, format: Option<Format>, ctx: &egui::Context) {
        if let Some(mut r) = self.format_prompt.take()
            && let Some(f) = format
        {
            r.options.format = FormatChoice::Explicit(f);
            self.start_open(r, self.epoch, ctx)
        }
    }
    pub fn cancel_open(&mut self) {
        if let Some(o) = &self.opening {
            o.job.cancel()
        }
        self.format_prompt = None;
        self.recent_retry = None;
    }
    pub fn cancel_read(&mut self) {
        if let Some(r) = &self.reading {
            r.job.cancel()
        }
    }
    pub fn success(&mut self, text: impl Into<Message>) {
        self.notice = Some(text.into());
        self.success_at = Some(Instant::now());
    }
    fn remember(&mut self, slot: usize, path: &Path) {
        if let Some(dir) = path.parent().filter(|p| p.is_absolute()) {
            if dir.to_str().is_some() {
                self.dirs[slot] = Some(dir.to_owned());
            } else {
                self.dirs[slot] = None;
                self.bad_dir = true;
            }
        }
    }
    fn accepted_recent(&mut self, request: &OpenRequest, id: DocumentId) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
            self.opened_recent = Some((
                request.serial,
                crate::layout::Recent {
                    path: request.path.clone(),
                    format: tab.format,
                    read_only: tab.requested_read_only,
                },
            ));
        }
    }
    fn accept_open(
        &mut self,
        request_id_epoch: u64,
        mut request: OpenRequest,
        outcome: OpenOutcome,
        ctx: &egui::Context,
    ) {
        if request.reload.is_some() {
            self.accept_reload(request, outcome, ctx);
            return;
        }
        let focus = request_id_epoch == self.epoch;
        match outcome {
            OpenOutcome::WindowState => {
                self.record_failure(msg!("視窗狀態檔受保護", "Window state file is protected"))
            }
            OpenOutcome::Checked(outcome) => {
                self.accept_open(request_id_epoch, request, *outcome, ctx)
            }
            OpenOutcome::Failed(Error::Cancelled) => {}
            OpenOutcome::Failed(Error::SourceChanged) => self.record_failure(msg!(
                "{} · 開啟失敗，來源變更，請再次選檔，已開啟請回原頁重新檢查",
                "{} · Open failed: source changed. Select again, check any existing tab again.",
                source_text(&request.path)
            )),
            OpenOutcome::Failed(e @ (Error::Hex { .. } | Error::Conflict { .. }))
                if request.recent && !self.exit_pending() && !self.closing() =>
            {
                let message = msg!(
                    lang,
                    "{} · 開啟失敗：{}",
                    "{} · Open failed: {}",
                    source_text(&request.path),
                    lang.error(&e)
                );
                self.recent_retry = Some((request, message));
            }
            OpenOutcome::Failed(e) => self.record_failure(msg!(
                lang,
                "{} · 開啟失敗：{}",
                "{} · Open failed: {}",
                source_text(&request.path),
                lang.error(&e)
            )),
            OpenOutcome::Format(probe) => {
                request.epoch = Some(request_id_epoch);
                request.expected = Some(probe);
                self.format_prompt = Some(request)
            }
            OpenOutcome::Repeat(probe) => match matching(&probe, &self.existing()) {
                Ok(Some(id)) => {
                    self.remember(0, &request.path);
                    self.accepted_recent(&request, id);
                    if focus {
                        self.activate_result(id);
                    }
                    self.success(msg!(
                        "已開啟，沿用原格式與唯讀資格",
                        "Already open. Existing format and access retained."
                    ));
                }
                Ok(None) => {
                    request.expected = Some(probe);
                    self.start_open(request, request_id_epoch, ctx)
                }
                Err(e) => self.record_failure(msg!(
                    lang,
                    "{} · 來源變更，請回原頁重新檢查：{}",
                    "{} · Source changed. Check the original tab again: {}",
                    source_text(&request.path),
                    lang.error(&e)
                )),
            },
            OpenOutcome::Loaded(doc) => match doc
                .source_opt()
                .ok_or(Error::SourceChanged)
                .and_then(|source| matching(source, &self.existing()))
            {
                Ok(Some(id)) => {
                    self.remember(0, &request.path);
                    self.accepted_recent(&request, id);
                    if focus {
                        self.activate_result(id);
                    }
                    self.success(msg!(
                        "已開啟，沿用原格式與唯讀資格",
                        "Already open. Existing format and access retained."
                    ));
                }
                Ok(None) => {
                    let id = self.next_id();
                    let mut tab = Tab::new(id, *doc);
                    tab.position.unit = self.default_unit;
                    tab.position
                        .change_row_bytes(self.row_bytes, tab.visible_rows);
                    tab.requested_read_only = request.options.read_only;
                    self.tabs.push(tab);
                    self.remember(0, &request.path);
                    self.accepted_recent(&request, id);
                    if focus || self.active.is_none() {
                        self.activate_result(id);
                    }
                    self.success(msg!("開啟成功", "Opened"));
                }
                Err(e) => self.record_failure(msg!(
                    lang,
                    "{} · 來源變更，請回原頁重新檢查：{}",
                    "{} · Source changed. Check the original tab again: {}",
                    source_text(&request.path),
                    lang.error(&e)
                )),
            },
        }
    }
    pub fn picker_exit_pending(&self) -> bool {
        self.picker_exit_pending
    }
    pub fn begin_picker_exit(&mut self) {
        self.picker_exit_pending = true;
    }
    pub fn finish_picker_exit(&mut self) {
        self.picker_exit_pending = false;
        self.request_close(Close::Exit);
    }
    fn exit_pending(&self) -> bool {
        self.picker_exit_pending
            || self.close_prompt == Some(Close::Exit)
            || self.closing == Some(Close::Exit)
            || self.discard_prompt == Some(Close::Exit)
    }
    fn append_failure(slot: &mut Option<Message>, error: &Message) -> Offsets {
        let list = slot.get_or_insert_default();
        fn append(list: &mut String, text: &str) -> std::ops::Range<usize> {
            if !list.is_empty() {
                list.push('\n');
            }
            let start = list.len();
            list.push_str(text);
            start..list.len()
        }
        Offsets {
            zh: append(&mut list.zh, &error.zh),
            en: append(&mut list.en, &error.en),
        }
    }
    pub fn set_language(&mut self, lang: Lang) {
        if self.lang != lang {
            self.lang = lang;
            for event in &mut self.unseen_transfer_errors {
                event.seen.clear();
                event.tab_seen.clear();
            }
        }
    }
    pub(crate) fn record_failure(&mut self, error: Message) {
        if self.exit_pending() {
            // Returning from the prompt discards the exit report, not the
            // unread events used to build the next one.
            self.unseen_transfer_failure(error);
        } else {
            self.append_status_error(&error);
        }
    }
    fn append_status_error(&mut self, error: &Message) -> Offsets {
        // A new occurrence invalidates a held Dismiss, even for identical text.
        self.failure_revision = operation_id();
        Self::append_failure(&mut self.failure, error)
    }
    // The UI observes a completed parse/probe and authorizes a fresh lightweight
    // path identity check. No content read or filesystem wait on the UI thread.
    // The checked snapshot is the acceptance linearization point.
    fn check_acceptance(
        &mut self,
        ctx: &egui::Context,
        epoch: u64,
        path: PathBuf,
        signal: Arc<Signal>,
        request: OpenRequest,
        outcome: OpenOutcome,
    ) {
        // Clear the previous stage before the check thread can be delayed.
        if let Ok(mut slot) = signal.progress.lock() {
            *slot = Some(Progress {
                stage: bineditor_tool_core::Stage::VerifySource,
                processed: 0,
                total: None,
            });
        }
        match task_with_signal(ctx, "accept-open", signal, move |control| {
            let expected = match &outcome {
                OpenOutcome::Loaded(doc) => doc.source_opt(),
                OpenOutcome::Repeat(source) | OpenOutcome::Format(source) => Some(source),
                _ => unreachable!("only successful opens require acceptance checks"),
            };
            let result = if control.cancelled() {
                Err(Error::Cancelled)
            } else {
                SourceInfo::probe(&request.path).and_then(|current| {
                    if expected.is_some_and(|source| {
                        source.same_snapshot(&current)
                            && source.canonical_path() == current.canonical_path()
                    }) {
                        Ok(())
                    } else {
                        Err(Error::SourceChanged)
                    }
                })
            };
            let outcome = match result {
                Ok(()) => OpenOutcome::Checked(Box::new(outcome)),
                Err(err) => OpenOutcome::Failed(err),
            };
            (request, outcome)
        }) {
            Ok(job) => self.opening = Some(Opening { job, epoch, path }),
            Err(e) => self.record_failure(msg!(
                "{} · 無法查驗來源：{e}",
                "{} · Cannot verify source: {e}",
                source_text(&path)
            )),
        }
    }
    pub fn history_summary(&self) -> HistorySummary {
        self.history
            .summary(self.active_tab().map_or(0, |t| t.core_id))
    }
    pub fn break_group(&mut self) {
        self.history.break_group();
        // A command that intervenes while a typed insertion is preparing may
        // not be hidden by its eventual completion. Keep its cursor placement,
        // but commit it without a typing-group timestamp.
        if let Some(work) = &mut self.edit_work
            && let EditWorkKind::Commit {
                placement: Placement::Typed(time),
                ..
            } = &mut work.kind
        {
            *time = None;
        }
    }
    fn edit_blocked(&self) -> bool {
        self.closing() || self.close_prompt.is_some() || self.picker_exit_pending
    }
    fn large_available(&self) -> bool {
        !self.edit_blocked()
            && !self.open_incumbent()
            && self.queued.is_none()
            && self.edit_completion.is_none()
    }
    fn busy_error() -> Error {
        Error::Io {
            operation: "work in progress",
            source: std::io::Error::new(std::io::ErrorKind::WouldBlock, "retry after completion"),
        }
    }
    fn target_of(t: &Tab) -> EditTarget {
        EditTarget {
            core: t.core_id,
            id: t.id,
            version: t.version,
            selection: t.position.selection,
            len: t.position.bounds.len(),
            bounds: t.position.bounds,
            append: t
                .doc
                .as_ref()
                .map_or(t.position.bounds.end(), Document::append_address),
            format: t.format,
            mode: t.mode,
            unit: t.position.unit,
        }
    }
    pub fn edit_target(&self) -> Option<EditTarget> {
        (!self.edit_blocked())
            .then(|| {
                self.active_tab()
                    .filter(|t| t.editable())
                    .map(Self::target_of)
            })
            .flatten()
    }
    pub fn target_valid(&self, target: EditTarget) -> bool {
        !self.edit_blocked()
            && self
                .active_tab()
                .is_some_and(|t| t.can_edit() && Self::target_of(t) == target)
    }
    pub fn retry_target(&mut self, target: EditTarget) -> Result<(), Error> {
        if self.edit_blocked() {
            return Err(Self::busy_error());
        }
        let tab = self
            .tabs
            .iter()
            .find(|t| t.id == target.id)
            .filter(|t| t.can_edit() && Self::target_of(t) == target)
            .ok_or(Error::StaleEdit)?;
        if !tab.editable() {
            return Err(Self::busy_error());
        }
        self.switch(target.id);
        self.retain_edit_focus();
        Ok(())
    }
    pub fn retry_target_name(&self, target: EditTarget) -> Option<Message> {
        self.tabs
            .iter()
            .find(|t| t.id == target.id)
            .map(Tab::source_label)
    }
    fn target_failure(&self, target: EditTarget, error: Message) -> Message {
        match self.retry_target_name(target) {
            Some(name) => Message::new(|lang| format!("{} · {}", name.get(lang), error.get(lang))),
            None => error,
        }
    }
    pub fn replacement_failure(&mut self, target: Option<EditTarget>, reason: Message) {
        let message = msg!(
            lang,
            "取代失敗：{}",
            "Replacement failed: {}",
            reason.get(lang)
        );
        let message = target.map_or_else(
            || message.clone(),
            |target| self.target_failure(target, message.clone()),
        );
        self.unseen_transfer_failure(message);
    }
    fn target_tab(&self, target: EditTarget) -> Result<&Tab, Error> {
        if !self.target_valid(target) {
            return Err(Error::StaleEdit);
        }
        let t = self.active_tab().expect("validated active tab");
        if !t.editable() {
            return Err(Self::busy_error());
        }
        Ok(t)
    }
    pub fn bit_group(&self, target: EditTarget, byte: u64) -> Option<(u64, Vec<u8>)> {
        self.target_tab(target)
            .ok()?
            .doc
            .as_ref()?
            .editable_group(byte, target.unit)
    }
    pub fn toggle_mode(&mut self) -> bool {
        if self.edit_blocked() {
            return false;
        }
        let Some(t) = self.active_tab_mut().filter(|t| t.editable()) else {
            return false;
        };
        t.set_edit_mode(match t.mode {
            EditMode::Overwrite => EditMode::Insert,
            EditMode::Insert => EditMode::Overwrite,
        });
        // Changing operation mode alone does not explicitly reposition an
        // exhausted overwrite cursor; Insert ignores the overwrite-only latch.
        self.break_group();
        true
    }
    pub fn preview(
        &self,
        target: EditTarget,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
    ) -> Result<EditPreview, Error> {
        let t = self.target_tab(target)?;
        t.doc
            .as_ref()
            .unwrap()
            .preview_pattern(t.core_id, t.version, start, pattern, len, mode)
    }
    pub fn request_preview(
        &mut self,
        target: EditTarget,
        start: u64,
        pattern: Vec<u8>,
        len: u64,
        mode: EditMode,
        ctx: &egui::Context,
    ) -> Result<PreviewResult, Error> {
        let t = self.target_tab(target)?;
        t.doc.as_ref().unwrap().validate_pattern(
            t.core_id,
            target.version,
            start,
            pattern.len(),
            len,
            mode,
        )?;
        // Insertion preview only calculates moved range and bounded snippets;
        // overwrite scans its actual write span, and both hash the input.
        let scan = if mode == EditMode::Overwrite { len } else { 0 };
        if scan
            .saturating_add(pattern.len() as u64)
            .saturating_add(t.doc.as_ref().unwrap().edit_work_estimate())
            <= SYNC_EDIT_BYTES
        {
            return self
                .preview(target, start, &pattern, len, mode)
                .map(PreviewResult::Ready);
        }
        if !self.large_available() {
            return Err(Self::busy_error());
        }
        let core_id = t.core_id;
        let snapshot = t.doc.as_ref().unwrap().edit_snapshot()?;
        let serial = self.next_id();
        let job = task(ctx, "preview-edit", move |c| {
            EditWorkResult::Preview(snapshot.preview_pattern(
                core_id,
                target.version,
                start,
                &pattern,
                len,
                mode,
                c,
            ))
        })
        .map_err(|source| Error::Io {
            operation: "start preview",
            source,
        })?;
        self.preview_result = None;
        self.tabs
            .iter_mut()
            .find(|t| t.id == target.id)
            .unwrap()
            .edit_busy = true;
        self.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Preview { target },
            job,
        });
        self.retain_edit_focus();
        Ok(PreviewResult::Pending(serial))
    }
    pub fn request_resize_preview(
        &mut self,
        target: EditTarget,
        request: EditRequest,
        ctx: &egui::Context,
    ) -> Result<PreviewResult, Error> {
        let t = self.target_tab(target)?;
        if t.doc.as_ref().unwrap().edit_work_estimate() <= SYNC_EDIT_BYTES {
            return self
                .resize_preview(target, request)
                .map(PreviewResult::Ready);
        }
        if !self.large_available() {
            return Err(Self::busy_error());
        }
        let core_id = t.core_id;
        let snapshot = t.doc.as_ref().unwrap().edit_snapshot()?;
        let serial = self.next_id();
        let job = task(ctx, "preview-resize", move |c| {
            EditWorkResult::Preview(snapshot.preview_resize(core_id, target.version, request, c))
        })
        .map_err(|source| Error::Io {
            operation: "start preview",
            source,
        })?;
        self.preview_result = None;
        self.tabs
            .iter_mut()
            .find(|t| t.id == target.id)
            .unwrap()
            .edit_busy = true;
        self.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Preview { target },
            job,
        });
        self.retain_edit_focus();
        Ok(PreviewResult::Pending(serial))
    }
    pub fn take_preview(&mut self, serial: u64) -> Option<Result<EditPreview, Error>> {
        if self
            .preview_result
            .as_ref()
            .is_some_and(|(id, _, _)| *id == serial)
        {
            self.preview_result.take().map(|(_, target, result)| {
                if result.is_ok() && !self.target_valid(target) {
                    Err(Error::StaleEdit)
                } else {
                    result
                }
            })
        } else {
            None
        }
    }
    pub fn cancel_preview(&mut self, serial: u64) {
        if let Some(work) = &self.edit_work
            && work.serial == serial
            && matches!(work.kind, EditWorkKind::Preview { .. })
        {
            work.job.cancel();
        }
        if self
            .preview_result
            .as_ref()
            .is_some_and(|(id, _, _)| *id == serial)
        {
            self.preview_result = None;
        }
    }
    // Automatic activation is not a new navigation intent. A later accepted
    // open can still activate unless the user moved or edited in the meantime.
    fn activate_result(&mut self, id: DocumentId) {
        let epoch = self.epoch;
        self.switch(id);
        self.epoch = epoch;
    }
    fn create_tab(&mut self, doc: Document, unit: AddressUnit, epoch: u64) {
        let id = self.next_id();
        let mut tab = Tab::new(id, doc);
        tab.position.unit = unit;
        tab.position
            .change_row_bytes(self.row_bytes, tab.visible_rows);
        self.tabs.push(tab);
        if epoch == self.epoch || self.active.is_none() {
            self.activate_result(id);
        }
        self.success(msg!("新增成功", "Created"));
    }
    pub fn edit_work_serial(&self) -> Option<u64> {
        self.edit_work.as_ref().map(|w| w.serial)
    }
    pub fn cancel_edit_serial(&mut self, serial: u64) {
        if self.edit_work_serial() == Some(serial) {
            self.cancel_edit_work();
        }
    }
    pub fn dialog_work_serial(&self) -> Option<u64> {
        self.edit_work
            .as_ref()
            .filter(|_| self.completion_pending())
            .map(|w| w.serial)
    }
    pub fn cancel_dialog_work(&mut self, serial: u64) {
        if self.dialog_work_serial() == Some(serial) {
            self.cancel_edit_work();
        }
    }
    pub fn completion_pending(&self) -> bool {
        self.edit_work.as_ref().is_some_and(|w| {
            matches!(
                w.kind,
                EditWorkKind::Create { .. }
                    | EditWorkKind::Commit {
                        completion: true,
                        ..
                    }
            )
        })
    }
    pub fn new_bin(
        &mut self,
        size: u64,
        pattern: Vec<u8>,
        unit: AddressUnit,
        ctx: &egui::Context,
    ) -> Result<(), Error> {
        if self.edit_blocked() {
            return Err(Self::busy_error());
        }
        if size == 0 {
            return Err(Error::InvalidRange);
        }
        if size > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: size,
                limit: EDIT_LIMIT,
            });
        }
        if pattern.is_empty() {
            return Err(Error::InvalidPattern);
        }
        if size.max(pattern.len() as u64) <= SYNC_EDIT_BYTES {
            let doc = Document::new_bin(size, &pattern)?;
            self.retain_edit_focus();
            self.break_group();
            self.create_tab(doc, unit, self.epoch);
            return Ok(());
        }
        if !self.large_available() {
            return Err(Self::busy_error());
        }
        let serial = self.next_id();
        let job = task(ctx, "create-document", move |c| {
            EditWorkResult::Created(Document::new_bin_with_control(size, &pattern, c))
        })
        .map_err(|source| Error::Io {
            operation: "start document creation",
            source,
        })?;
        self.edit_completion = None;
        self.break_group();
        self.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Create {
                unit,
                epoch: self.epoch,
            },
            job,
        });
        Ok(())
    }
    fn commit_result(&mut self, id: DocumentId, result: EditResult, placement: Placement) {
        self.retain_edit_focus();
        self.apply_result(id, result, &placement);
    }
    fn apply_result(&mut self, id: DocumentId, result: EditResult, placement: &Placement) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            if result.replacement_summary.is_some() {
                t.observe_position();
            }
            let can_locate = self.active == Some(id)
                && match placement {
                    Placement::Replacement(intent) | Placement::ReplacementHistory(intent, _) => {
                        *intent == ReplaceIntent::capture(t)
                    }
                    _ => true,
                };
            t.edit_committed(
                result,
                if result.replacement_summary.is_some() && !can_locate {
                    &Placement::ReplacementSilent
                } else {
                    placement
                },
            );
            if let Some(s) = result.replacement_summary {
                let kind = match placement {
                    Placement::ReplacementHistory(_, true) | Placement::Redo => {
                        msg!("重做", "Redo")
                    }
                    Placement::ReplacementHistory(_, false) | Placement::Undo => {
                        msg!("復原", "Undo")
                    }
                    _ => msg!("完成", "Complete"),
                };
                self.success(msg!(
                    lang,
                    "{} · {} {} · {} {} · 已移除舊操作紀錄 {} 筆",
                    "{} · {} {} · {} {} · History entries removed: {}",
                    kind.get(lang),
                    s.hits,
                    lang.match_unit(s.hits),
                    s.written,
                    lang.bytes(s.written),
                    result.evicted
                ));
                return;
            }
            if let Placement::Transfer(_, written, kind) = placement {
                if let TransferKind::Import(path) = kind {
                    self.remember(2, path);
                }
                let status = if result.changed {
                    msg!("完成", "Complete")
                } else {
                    msg!("無變更", "No change")
                };
                self.success(msg!(
                    lang,
                    "{} · 寫入 {written} 位元組 · 已移除舊操作紀錄 {} 筆",
                    "{} · Written {written} B · Removed {} history entries",
                    status.get(lang),
                    result.evicted
                ));
                return;
            }
            let tail = t.tail_stop && matches!(placement, Placement::Typed(_));
            match (result.evicted > 0, tail) {
                (true, true) => self.success(msg!(
                    "已移除較早的操作紀錄 · 檔尾",
                    "Removed older history entries · End of file"
                )),
                (true, false) => self.success(msg!(
                    "已移除較早的操作紀錄",
                    "Removed older history entries"
                )),
                (false, true) => self.success(msg!("檔尾", "End of file")),
                (false, false) if !matches!(placement, Placement::Typed(_)) => {
                    if result.changed {
                        self.success(msg!("完成", "Complete"));
                    } else {
                        self.success(msg!("無變更", "No change"));
                    }
                }
                _ => {}
            }
        }
    }
    pub fn replacement_target(&self) -> Option<EditTarget> {
        self.active_tab()
            .filter(|t| t.can_edit())
            .map(Self::target_of)
    }
    pub fn retire_replace(&mut self) {
        self.replacement_generation = operation_id();
        self.replacement_approval = None;
        self.replace_result = None;
    }
    fn valid_replace_intent(
        &mut self,
        target: EditTarget,
        intent: ReplaceIntent,
        generation: u64,
    ) -> bool {
        if generation != self.replacement_generation || !self.target_valid(target) {
            return false;
        }
        let t = self.active_tab_mut().unwrap();
        t.observe_position();
        // Scrolling alone does not change the authorised Byte range. It
        // disqualifies auto-location only after an operation is confirmed.
        t.search.replacement_revision() == intent.revision
            && t.position.selection == intent.selection
    }
    pub fn replacement_pending(&self, serial: u64) -> bool {
        self.edit_work.as_ref().is_some_and(|w| w.serial == serial)
            || self
                .replace_result
                .as_ref()
                .is_some_and(|(id, _)| *id == serial)
    }
    pub fn cancel_replace_preview(&mut self, serial: u64) {
        if let Some(w) = &self.edit_work
            && w.serial == serial
            && matches!(w.kind, EditWorkKind::Replace { current: false, .. })
        {
            w.job.cancel();
            self.retire_replace();
        }
        if self
            .replace_result
            .as_ref()
            .is_some_and(|(id, _)| *id == serial)
        {
            self.retire_replace();
        }
        if self
            .replacement_approval
            .is_some_and(|(id, ..)| id == serial)
        {
            self.retire_replace();
        }
    }
    pub fn replace_available(&self) -> bool {
        self.large_available()
            && self.edit_target().is_some()
            && !self.field_submit_blocked
            && !self.field_read_pending()
    }
    pub fn start_replace(
        &mut self,
        current: bool,
        replacement: String,
        ctx: &egui::Context,
    ) -> Result<u64, Error> {
        if !self.replace_available() {
            return Err(Self::busy_error());
        }
        let t = self.active_tab_mut().ok_or(Error::EditUnavailable)?;
        t.observe_position();
        if t.search.stale {
            return Err(Error::StaleEdit);
        }
        let request = if current {
            let hit = t.search.replacement_hit().ok_or(Error::StaleEdit)?;
            bineditor_tool_core::ReplaceRequest::Current(hit)
        } else {
            bineditor_tool_core::ReplaceRequest::All
        };
        let target = Self::target_of(t);
        let intent = ReplaceIntent::capture(t);
        let range = t.search.fixed.unwrap_or(target.bounds);
        let find = t.search.text.clone();
        let snapshot = t
            .doc
            .as_ref()
            .ok_or(Error::EditUnavailable)?
            .edit_snapshot()?;
        let serial = self.next_id();
        let job = task(ctx, "prepare-replacement", move |c| {
            EditWorkResult::Replace(snapshot.plan_replace(range, &find, &replacement, request, c))
        })
        .map_err(|e| Error::Io {
            operation: "start replacement",
            source: e,
        })?;
        self.active_tab_mut().unwrap().edit_busy = true;
        self.retire_replace();
        self.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Replace {
                target,
                current,
                intent,
                generation: self.replacement_generation,
            },
            job,
        });
        self.retain_edit_focus();
        Ok(serial)
    }
    pub fn take_replace(&mut self, serial: u64) -> Option<ReplaceReady> {
        if !self
            .replace_result
            .as_ref()
            .is_some_and(|(id, _)| *id == serial)
        {
            return None;
        }
        if let Some((id, target, intent, generation)) = self.replacement_approval
            && id == serial
            && self.valid_replace_intent(target, intent, generation)
        {
            return self
                .replace_result
                .take()
                .map(|(serial, plan)| ReplaceReady { serial, plan });
        }
        self.retire_replace();
        None
    }
    pub fn replace_evictions(&self, plan: &ReplaceReady) -> Result<usize, Error> {
        plan.plan.evictions(&self.history)
    }
    pub fn submit_replace(
        &mut self,
        target: EditTarget,
        serial: u64,
        plan: ReplaceReady,
        evictions: usize,
        ctx: &egui::Context,
    ) -> Result<(), Error> {
        let (approved_serial, approved_target, intent, generation) =
            self.replacement_approval.take().ok_or(Error::StaleEdit)?;
        if plan.serial != serial
            || (approved_serial, approved_target) != (serial, target)
            || !self.valid_replace_intent(target, intent, generation)
        {
            return Err(Error::StaleEdit);
        }
        let t = self.target_tab(target)?;
        if !self.large_available()
            || !plan.plan.matches(t.doc.as_ref().unwrap())
            || self.replace_evictions(&plan)? != evictions
        {
            return Err(Error::StaleEdit);
        }
        let placement = Placement::Replacement(ReplaceIntent::capture(t));
        self.start_preparation(target, placement, false, ctx, move |c| {
            plan.plan.confirm(Some(evictions), c)
        })
    }
    fn start_preparation(
        &mut self,
        target: EditTarget,
        placement: Placement,
        completion: bool,
        ctx: &egui::Context,
        prepare: impl FnOnce(&mut Reporter) -> Result<PreparedEdit, Error> + Send + 'static,
    ) -> Result<(), Error> {
        if !self.large_available() {
            return Err(Self::busy_error());
        }
        let serial = self.next_id();
        let job = task(ctx, "prepare-edit", move |c| {
            EditWorkResult::Prepared(prepare(c))
        })
        .map_err(|source| Error::Io {
            operation: "start edit preparation",
            source,
        })?;
        self.tabs
            .iter_mut()
            .find(|t| t.id == target.id)
            .expect("validated tab")
            .edit_busy = true;
        if completion {
            self.edit_completion = None;
        }
        self.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Commit {
                target,
                placement,
                completion,
            },
            job,
        });
        self.retain_edit_focus();
        Ok(())
    }
    fn variable_work(t: &Tab, start: u64, new_len: u64) -> u64 {
        let old_len = t.position.bounds.len();
        if t.format == Format::IntelHex {
            return t.defined.saturating_add(
                t.doc
                    .as_ref()
                    .expect("editable document")
                    .edit_work_estimate(),
            );
        }
        let moved = old_len.saturating_sub(start);
        let changed_len = new_len.abs_diff(old_len);
        let mut work = moved.saturating_add(changed_len);
        if new_len > t.doc.as_ref().expect("editable document").data_capacity() {
            work = work.max(old_len.saturating_add(new_len));
        }
        work
    }
    pub fn submit(
        &mut self,
        target: EditTarget,
        preview: &EditPreview,
        pattern: Vec<u8>,
        ctx: &egui::Context,
    ) -> Result<(), Error> {
        let t = self.target_tab(target)?;
        let core_id = t.core_id;
        let start = preview.range.start();
        let len = preview.range.len();
        let mode = preview.mode;
        if preview.id != core_id
            || preview.version != target.version
            || preview.old_len != target.len
        {
            return Err(Error::StaleEdit);
        }
        t.doc.as_ref().unwrap().validate_pattern(
            core_id,
            target.version,
            start,
            pattern.len(),
            len,
            mode,
        )?;
        // The immutable background snapshot produces the exact prepared edit;
        // global history budget is not reserved until the UI commits it.
        let sparse = t.format == Format::IntelHex;
        if preview.operation != EditOperation::from(mode) {
            return Err(Error::StaleEdit);
        }
        let work_len = match mode {
            EditMode::Overwrite => len.saturating_add(t.doc.as_ref().unwrap().edit_work_estimate()),
            EditMode::Insert => Self::variable_work(t, start, preview.new_len)
                .saturating_add(if sparse { len } else { 0 }),
        };
        if work_len.max(pattern.len() as u64) > SYNC_EDIT_BYTES {
            let snapshot = t.doc.as_ref().unwrap().edit_snapshot()?;
            let expected = preview.clone();
            self.start_preparation(
                target,
                Placement::Batch(target.selection, mode),
                true,
                ctx,
                move |c| {
                    if sparse {
                        return snapshot.prepare_confirmed_sparse(&expected, &pattern, c);
                    }
                    let actual = snapshot.preview_pattern(
                        core_id,
                        target.version,
                        start,
                        &pattern,
                        len,
                        mode,
                        c,
                    )?;
                    if actual != expected {
                        return Err(Error::StaleEdit);
                    }
                    snapshot.prepare_pattern(core_id, target.version, start, &pattern, len, mode, c)
                },
            )
        } else {
            if sparse {
                let prepared = t
                    .doc
                    .as_ref()
                    .unwrap()
                    .edit_snapshot()?
                    .prepare_confirmed_sparse(
                        preview,
                        &pattern,
                        &mut bineditor_tool_core::NoControl,
                    )?;
                self.break_group();
                let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
                let result = self
                    .history
                    .commit_prepared(t.doc.as_mut().unwrap(), prepared)?;
                self.commit_result(target.id, result, Placement::Batch(target.selection, mode));
                return Ok(());
            }
            let actual = self.preview(target, start, &pattern, len, mode)?;
            if &actual != preview {
                return Err(Error::StaleEdit);
            }
            self.break_group();
            let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
            let result = self.history.apply_pattern(
                t.doc.as_mut().unwrap(),
                core_id,
                target.version,
                start,
                &pattern,
                len,
                mode,
            )?;
            self.commit_result(target.id, result, Placement::Batch(target.selection, mode));
            Ok(())
        }
    }
    pub fn resize_preview(
        &self,
        target: EditTarget,
        request: EditRequest,
    ) -> Result<EditPreview, Error> {
        let t = self.target_tab(target)?;
        t.doc
            .as_ref()
            .unwrap()
            .preview_resize(t.core_id, target.version, request)
    }
    pub fn submit_resize(
        &mut self,
        target: EditTarget,
        preview: &EditPreview,
        request: EditRequest,
        ctx: &egui::Context,
    ) -> Result<(), Error> {
        let t = self.target_tab(target)?;
        let core_id = t.core_id;
        // A resize preview reads bounded snippets and validates the entire
        // direction/range. Recompute from the captured revision before any
        // mutable work, including zero-length or same-size no-op requests.
        if preview.id != core_id
            || preview.version != target.version
            || preview.old_len != target.len
        {
            return Err(Error::StaleEdit);
        }
        let sparse = t.format == Format::IntelHex;
        if sparse
            && (request != EditRequest::Delete(preview.range)
                || preview.operation != EditOperation::Delete)
        {
            return Err(Error::StaleEdit);
        }
        let work_len = Self::variable_work(t, preview.range.start(), preview.new_len);
        if work_len > SYNC_EDIT_BYTES
            && (preview.old_len != preview.new_len || t.format == Format::IntelHex)
        {
            let snapshot = t.doc.as_ref().unwrap().edit_snapshot()?;
            let expected = preview.clone();
            self.start_preparation(
                target,
                Placement::Resize(preview.operation),
                true,
                ctx,
                move |c| {
                    if sparse {
                        return snapshot.prepare_confirmed_sparse(&expected, &[], c);
                    }
                    if snapshot.preview_resize(core_id, target.version, request, c)? != expected {
                        return Err(Error::StaleEdit);
                    }
                    snapshot.prepare_resize(core_id, target.version, request, c)
                },
            )
        } else {
            if sparse {
                let prepared = t
                    .doc
                    .as_ref()
                    .unwrap()
                    .edit_snapshot()?
                    .prepare_confirmed_sparse(preview, &[], &mut bineditor_tool_core::NoControl)?;
                self.break_group();
                let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
                let result = self
                    .history
                    .commit_prepared(t.doc.as_mut().unwrap(), prepared)?;
                self.commit_result(target.id, result, Placement::Resize(preview.operation));
                return Ok(());
            }
            let actual =
                t.doc
                    .as_ref()
                    .unwrap()
                    .preview_resize(core_id, target.version, request)?;
            if &actual != preview {
                return Err(Error::StaleEdit);
            }
            self.break_group();
            let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
            let result = self.history.apply_resize(
                t.doc.as_mut().unwrap(),
                core_id,
                target.version,
                request,
            )?;
            self.commit_result(target.id, result, Placement::Resize(preview.operation));
            Ok(())
        }
    }
    #[cfg(test)]
    pub fn overwrite(&mut self, byte: u64, value: u8, time: u64) -> bool {
        self.type_byte(byte, value, time, &egui::Context::default())
    }
    pub fn type_byte(&mut self, byte: u64, value: u8, time: u64, ctx: &egui::Context) -> bool {
        let result = (|| {
            let target = self.edit_target().ok_or(Error::EditUnavailable)?;
            let t = self.target_tab(target)?;
            if (t.mode == EditMode::Overwrite && t.tail_stop)
                || !t
                    .position
                    .selection
                    .is_some_and(|s| s.range().len() == 1 && s.cursor == byte)
            {
                return Err(Error::InvalidRange);
            }
            let mode = t.mode;
            let core_id = t.core_id;
            t.doc
                .as_ref()
                .unwrap()
                .validate_pattern(core_id, target.version, byte, 1, 1, mode)?;
            if (mode == EditMode::Insert
                && Self::variable_work(t, byte, target.len + 1) > SYNC_EDIT_BYTES)
                || t.doc.as_ref().unwrap().edit_work_estimate() > SYNC_EDIT_BYTES
            {
                let snapshot = t.doc.as_ref().unwrap().edit_snapshot()?;
                self.start_preparation(target, Placement::Typed(Some(time)), false, ctx, move |c| {
                    snapshot.prepare_pattern(core_id, target.version, byte, &[value], 1, mode, c)
                })
            } else {
                let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
                let result = self.history.type_byte(
                    t.doc.as_mut().unwrap(),
                    core_id,
                    target.version,
                    byte,
                    value,
                    mode,
                    time,
                )?;
                self.commit_result(target.id, result, Placement::Typed(None));
                Ok(())
            }
        })();
        if let Err(e) = result {
            self.record_failure(msg!(
                lang,
                "修改失敗：{}",
                "Edit failed: {}",
                lang.error(&e)
            ));
            false
        } else {
            true
        }
    }
    pub fn history_move_with_context(&mut self, redo: bool, ctx: &egui::Context) {
        self.break_group();
        let Some(target) = self.edit_target() else {
            return;
        };
        let result = (|| {
            let t = self.target_tab(target)?;
            let core_id = t.core_id;
            let summary = self.history.summary(core_id);
            if (redo && summary.redo == 0) || (!redo && summary.undo == 0) {
                return Ok(());
            }
            let replay = self.history.prepare_move(core_id, redo)?;
            if replay.replacement_summary().is_some() {
                self.active_tab_mut()
                    .ok_or(Error::StaleEdit)?
                    .observe_position();
            }
            let t = self.target_tab(target)?;
            let placement = if replay.replacement_summary().is_some() {
                Placement::ReplacementHistory(ReplaceIntent::capture(t), redo)
            } else if redo {
                Placement::Redo
            } else {
                Placement::Undo
            };
            let work_len = if let Some(work) = replay.sparse_work_estimate() {
                work.saturating_add(t.doc.as_ref().unwrap().edit_work_estimate())
            } else {
                match replay.operation() {
                    EditOperation::Overwrite => replay
                        .replacement_summary()
                        .map_or(replay.range().len(), |s| s.written)
                        .saturating_add(t.doc.as_ref().unwrap().edit_work_estimate()),
                    EditOperation::Insert
                    | EditOperation::Expand
                    | EditOperation::Delete
                    | EditOperation::Crop => {
                        let new_len = replay.resulting_len(target.len)?;
                        Self::variable_work(t, replay.range().start(), new_len)
                    }
                }
            };
            if work_len > SYNC_EDIT_BYTES {
                let snapshot = t.doc.as_ref().unwrap().edit_snapshot()?;
                self.start_preparation(target, placement, false, ctx, move |c| {
                    replay.prepare(&snapshot, target.version, c)
                })
            } else {
                drop(replay);
                let t = self.tabs.iter_mut().find(|t| t.id == target.id).unwrap();
                let d = t.doc.as_mut().unwrap();
                let result = if redo {
                    self.history.redo(d, core_id, target.version)
                } else {
                    self.history.undo(d, core_id, target.version)
                }?;
                self.commit_result(target.id, result, placement);
                Ok(())
            }
        })();
        if let Err(e) = result {
            self.record_failure(msg!(
                lang,
                "歷史失敗：{}",
                "History failed: {}",
                lang.error(&e)
            ));
        }
    }

    // An unanswered question does not revoke the copy. After confirmation,
    // collect affected work so closure can finish. Unrelated pages may still
    // have a discard decision pending before we can revalidate the selection.
    fn copy_waits_for_close(&self, source: DocumentId) -> bool {
        self.picker_exit_pending
            || self.close_prompt.is_some()
            || matches!(
                self.closing.or(self.discard_prompt),
                Some(Close::Page(other)) if other != source && !self.compare_copy_close_related(other)
            )
    }

    fn poll_edit(&mut self, ctx: &egui::Context) {
        if let Some(EditWork {
            kind: EditWorkKind::Publish { target },
            job,
            ..
        }) = &self.edit_work
            && (self.copy_target_for_publish() != Some(*target) || !self.array_current())
        {
            job.cancel();
        }
        let Some(work) = &self.edit_work else {
            return;
        };
        if !work.job.finished()
            || matches!(work.kind, EditWorkKind::Copy { target, .. } if self.copy_waits_for_close(target.id))
        {
            return;
        }
        let work = self.edit_work.take().unwrap();
        let target = work.target();
        if let Some(id) = target
            && let Some(t) = self.tabs.iter_mut().find(|t| t.id == id)
        {
            t.edit_busy = false;
        }
        let cancelled = work.job.signal.cancelled();
        let joined = work.job.join.join();
        let panic_error = || Error::Io {
            operation: "edit worker ended unexpectedly",
            source: std::io::Error::other("worker panic"),
        };
        // A genuine failure remains reportable even if cancellation raced it.
        let completion;
        let mut transfer = None;
        let mut replacement = None;
        let result: Result<(), Error> = match work.kind {
            EditWorkKind::Copy { target, slot } => {
                let result = match joined {
                    Ok(EditWorkResult::Copy(r)) => r,
                    _ => Err(panic_error()),
                };
                self.finish_copy(target, slot, result, work.job.signal, ctx);
                return;
            }
            EditWorkKind::Publish { target } => {
                match joined {
                    Ok(EditWorkResult::Published(Ok(()))) => {
                        self.success(if self.array_copy.is_some() {
                            msg!("已複製為 C 陣列", "Copied as C array")
                        } else {
                            msg!("已複製 HEX", "Copied HEX")
                        });
                        if !cancelled && let Some(id) = self.paste_after_grid_copy.take() {
                            self.read_field(id, ctx);
                        }
                    }
                    Ok(EditWorkResult::Published(Err(Error::Cancelled))) => {
                        self.success(msg!("已取消", "Cancelled"))
                    }
                    Ok(EditWorkResult::Published(Err(e))) => self.copy_failure(target, e),
                    _ => self.report_copy_failure(transfer::WRITE_FAILED.into()),
                }
                return;
            }
            EditWorkKind::Transfer { target, kind } => {
                let result = match joined {
                    Ok(EditWorkResult::ClipboardReadFailed) => {
                        self.unseen_transfer_failure(transfer::READ_FAILED.into());
                        return;
                    }
                    Ok(EditWorkResult::Transfer(r)) => r,
                    _ => Err(panic_error()),
                };
                // Capture both languages before handing the event to either
                // the dialog or the unread list. Cancellation owns no error.
                let result = match result {
                    Ok(ready) => TransferOutcome::Ready(ready),
                    Err(Error::Cancelled) => TransferOutcome::Cancelled,
                    Err(e) => TransferOutcome::Failed(transfer_failure(kind.path(), &e)),
                };
                if cancelled || !self.target_valid(target) {
                    self.report_discarded_transfer(result);
                } else {
                    self.transfer_result = Some((work.serial, target, result));
                }
                return;
            }
            EditWorkKind::Create { unit, epoch } => {
                completion = true;
                match joined {
                    Ok(EditWorkResult::Created(Ok(doc))) if !cancelled => {
                        self.create_tab(doc, unit, epoch);
                        Ok(())
                    }
                    Ok(EditWorkResult::Created(Ok(_))) => Err(Error::Cancelled),
                    Ok(EditWorkResult::Created(Err(e))) => Err(e),
                    _ => Err(panic_error()),
                }
            }
            EditWorkKind::Replace {
                target,
                current,
                intent,
                generation,
            } => {
                use bineditor_tool_core::{ReplaceFailure, ReplaceOutcome};
                let outcome = match joined {
                    Ok(EditWorkResult::Replace(r)) => r,
                    _ => Err(ReplaceFailure::Edit(panic_error())),
                };
                match outcome {
                    Err(
                        ReplaceFailure::Find(Error::Cancelled)
                        | ReplaceFailure::Replacement(Error::Cancelled)
                        | ReplaceFailure::Edit(Error::Cancelled),
                    ) => self.success(msg!("已取消", "Cancelled")),
                    Err(error) => {
                        let message = match error {
                            ReplaceFailure::Find(e) => {
                                msg!(lang, "搜尋格式：{}", "Find pattern: {}", lang.error(&e))
                            }
                            ReplaceFailure::Replacement(e) => msg!(
                                lang,
                                "取代格式：{}",
                                "Replacement pattern: {}",
                                lang.error(&e)
                            ),
                            ReplaceFailure::UnequalLength => {
                                msg!(
                                    "搜尋與取代的位元組數必須相同",
                                    "Find and replace patterns must have the same byte count"
                                )
                            }
                            ReplaceFailure::Edit(e) => Message::error(&e),
                        };
                        self.replacement_failure(Some(target), message);
                    }
                    Ok(_) if cancelled => self.success(msg!("已取消", "Cancelled")),
                    Ok(_) if !current && !self.valid_replace_intent(target, intent, generation) => {
                    }
                    Ok(ReplaceOutcome::NoMatches) => self.success(msg!("找不到", "No matches")),
                    Ok(ReplaceOutcome::SameValue(n)) => self.success(msg!(
                        lang,
                        "共 {n} {}，內容相同",
                        "{n} {}, no change",
                        lang.match_unit(n)
                    )),
                    Ok(ReplaceOutcome::Ready(plan)) if current => {
                        let result = match self.tabs.iter_mut().find(|t| {
                            t.id == target.id && t.can_edit() && t.version == target.version
                        }) {
                            Some(t) => plan
                                .confirm(None, &mut bineditor_tool_core::NoControl)
                                .and_then(|p| {
                                    self.history.commit_prepared(t.doc.as_mut().unwrap(), p)
                                }),
                            None => Err(Error::StaleEdit),
                        };
                        match result {
                            Ok(result) => self.apply_result(
                                target.id,
                                result,
                                &Placement::Replacement(intent),
                            ),
                            Err(e) => {
                                self.replacement_failure(Some(target), Message::error(&e));
                            }
                        }
                    }
                    Ok(ReplaceOutcome::Ready(plan))
                        if self.valid_replace_intent(target, intent, generation) =>
                    {
                        self.replacement_approval = Some((work.serial, target, intent, generation));
                        self.replace_result = Some((work.serial, plan))
                    }
                    Ok(ReplaceOutcome::Ready(_)) => {}
                }
                return;
            }
            EditWorkKind::Preview { target } => {
                let result = match joined {
                    Ok(EditWorkResult::Preview(Ok(preview)))
                        if !cancelled && self.target_valid(target) =>
                    {
                        Ok(preview)
                    }
                    Ok(EditWorkResult::Preview(Ok(_))) if cancelled => Err(Error::Cancelled),
                    Ok(EditWorkResult::Preview(Ok(_))) => Err(Error::StaleEdit),
                    Ok(EditWorkResult::Preview(Err(e))) => Err(e),
                    _ => Err(panic_error()),
                };
                // Keep only the newest keyed completion. The dialog consumes
                // by serial, never treating an old result as a new preview.
                if (self.edit_blocked() || cancelled || !self.target_valid(target))
                    && let Err(ref e) = result
                    && !matches!(e, Error::Cancelled | Error::StaleEdit)
                {
                    self.record_failure(self.target_failure(
                        target,
                        msg!(lang, "預覽失敗：{}", "Preview failed: {}", lang.error(e)),
                    ));
                }
                if self.active == Some(target.id) {
                    self.retain_edit_focus();
                }
                self.preview_result = Some((work.serial, target, result));
                return;
            }
            EditWorkKind::Commit {
                target,
                ref placement,
                completion: report,
            } => {
                completion = report;
                replacement = match placement {
                    Placement::Replacement(_) => Some(msg!("取代 HEX", "Replace HEX")),
                    Placement::ReplacementHistory(_, true) => {
                        Some(msg!("取代 HEX · 重做", "Replace HEX · Redo"))
                    }
                    Placement::ReplacementHistory(_, false) => {
                        Some(msg!("取代 HEX · 復原", "Replace HEX · Undo"))
                    }
                    _ => None,
                };
                if let Placement::Transfer(_, _, kind) = placement {
                    transfer = Some(kind);
                }
                match joined {
                    Ok(EditWorkResult::Prepared(Ok(_))) if cancelled => Err(Error::Cancelled),
                    Ok(EditWorkResult::Prepared(Err(e))) => Err(e),
                    Ok(EditWorkResult::Prepared(Ok(prepared))) => {
                        let prepared = match placement {
                            Placement::Typed(Some(time)) => prepared.with_typing_time(*time),
                            _ => prepared,
                        };
                        // The worker was joined, so its snapshot is gone. All
                        // fallible work has finished; Core revalidates the
                        // live history and destination version before commit.
                        match self.tabs.iter_mut().find(|t| {
                            t.id == target.id && t.version == target.version && t.can_edit()
                        }) {
                            Some(t) => match self.history.commit_prepared(
                                t.doc.as_mut().expect("validated editable document"),
                                prepared,
                            ) {
                                Ok(result) => {
                                    // Finishing on another tab must not move focus away
                                    // from the user's current editing session.
                                    if self.active != Some(target.id) {
                                        self.retain_edit_focus();
                                    }
                                    self.apply_result(target.id, result, placement);
                                    Ok(())
                                }
                                Err(e) => Err(e),
                            },
                            None => Err(Error::StaleEdit),
                        }
                    }
                    _ => Err(panic_error()),
                }
            }
        };
        if let Err(ref e) = result {
            // The pending origin may need to retry after cancellation or a
            // real failure. If still active, an older queued open must not
            // move the user away from that target.
            if target == self.active || (target.is_none() && completion) {
                self.retain_edit_focus();
            }
            if matches!(e, Error::Cancelled) {
                self.success(msg!("已取消", "Cancelled"));
            } else {
                let error = msg!(
                    lang,
                    "{} · 修改失敗：{}",
                    "{} · Edit failed: {}",
                    target
                        .and_then(|id| self.tabs.iter().find(|t| t.id == id))
                        .map_or_else(
                            || lang.text("未命名", "Untitled").into(),
                            |t| t.source_label().get(lang).to_owned()
                        ),
                    lang.error(e)
                );
                if let Some(kind) = transfer {
                    let error = match kind.path() {
                        Some(path) => transfer_failure(Some(path), e),
                        None => error,
                    };
                    self.pending_transfer_error = Some(self.global_failure(error));
                } else if let Some(operation) = replacement {
                    self.unseen_transfer_failure(msg!(
                        lang,
                        "{} · {}",
                        "{} · {}",
                        operation.get(lang),
                        error.get(lang)
                    ));
                } else {
                    self.record_failure(error);
                }
            }
        }
        if completion {
            self.edit_completion =
                Some(
                    result.map_err(|e| match transfer.and_then(TransferKind::path) {
                        Some(path) if !matches!(e, Error::Cancelled) => {
                            transfer_failure(Some(path), &e)
                        }
                        _ => Message::error(&e),
                    }),
                );
        }
    }
    pub fn dirty_names(&self, which: Close) -> Vec<Message> {
        self.tabs
            .iter()
            .filter(|t| {
                t.modified()
                    && match which {
                        Close::Page(id) => t.id == id,
                        _ => true,
                    }
            })
            .map(|t| {
                let name = t.name();
                if self.tabs.iter().any(|other| {
                    other.id != t.id && other.name().get(self.lang) == name.get(self.lang)
                }) {
                    t.source_label()
                } else {
                    name
                }
            })
            .collect()
    }
    pub fn answer_discard(&mut self, discard: bool) {
        if discard {
            self.next_file(true)
        } else {
            self.stop_batch()
        }
    }
    pub fn request_close(&mut self, which: Close) {
        if let Close::Page(id) = which
            && self.reloading == Some(id)
        {
            self.cancel_open();
        }

        if self.closing() || self.close_prompt.is_some() {
            return;
        }
        self.break_group();
        if let Some((serial, target, _)) = &self.transfer_result
            && !matches!(which, Close::Page(id) if id != target.id)
        {
            self.cancel_transfer(*serial);
        }
        if which == Close::Exit {
            self.clear_exit_report();
            for unseen in &mut self.unseen_transfer_errors {
                unseen.exit = Some(Self::append_failure(
                    &mut self.exit_failure,
                    &unseen.message,
                ));
            }
        }

        if matches!(&self.queued,Some(Waiting{action:Action::Save(k,_),..}) if !matches!(which,Close::Page(id) if id!=k.id))
        {
            self.queued = None
        }
        if matches!(&self.queued,Some(Waiting{action:Action::Export(s),..}) if s.key.related(which))
        {
            self.queued = None;
        }
        let blocked = self
            .output
            .running
            .as_ref()
            .is_some_and(|w| w.related(which))
            || match which {
                Close::Page(id) => {
                    self.calculating(id)
                        || self.searching.as_ref().is_some_and(|w| w.query.id == id)
                        || self.queued.as_ref().and_then(Waiting::scan_id) == Some(id)
                        || self.reading.as_ref().is_some_and(|r| r.key.id == id)
                        || self
                            .edit_work
                            .as_ref()
                            .is_some_and(|w| w.target() == Some(id))
                }
                Close::All | Close::Exit => {
                    self.busy() || self.queued.is_some() || self.format_prompt.is_some()
                }
            };
        if blocked
            || self.compare_copy_waiting_close(which)
            || self.compare_close_busy(which)
            || matches!(which, Close::Page(id) if self.compare_close_related(id) && self.tabs.iter().any(|t|t.id==id))
        {
            self.close_prompt = Some(which)
        } else {
            self.finish_close(which)
        }
    }
    pub fn answer_close(&mut self, wait: Option<bool>) {
        let Some(which) = self.close_prompt.take() else {
            return;
        };
        let Some(cancel) = wait else {
            if which == Close::Exit {
                self.clear_exit_report();
            }
            return;
        };
        if !matches!(which, Close::Page(id) if self.active != Some(id)) {
            self.pending_copy = None;
            self.paste_after_grid_copy = None;
        }
        if let Close::Page(id) = which
            && self.queued.as_ref().and_then(Waiting::scan_id) == Some(id)
        {
            let waiting = self.queued.take().unwrap();
            self.withdraw_search_waiter(waiting);
        }
        if cancel
            && let Some(w) = &self.searching
            && !matches!(which,Close::Page(id) if id!=w.query.id)
        {
            w.job.cancel()
        }
        if cancel
            && let Some(w) = &self.calculation
            && !matches!(which,Close::Page(id) if id!=w.request.id)
        {
            w.job.cancel();
        }
        self.close_compare_work(which, cancel);
        if cancel
            && let Some(w) = &self.output.running
            && w.related(which)
        {
            w.cancel()
        }
        self.closing = Some(which);
        if matches!(which, Close::All | Close::Exit) {
            if let Some(waiting) = self.queued.take() {
                self.withdraw_search_waiter(waiting);
            }
            self.format_prompt = None;
            self.recent_retry = None;
            if cancel {
                self.cancel_field_work();
                self.cancel_open()
            }
        }
        if cancel
            && self.edit_work.as_ref().is_some_and(|work| match which {
                Close::Page(id) => work.target() == Some(id),
                _ => true,
            })
        {
            self.cancel_edit_work();
        }
        if cancel
            && self.reading.as_ref().is_some_and(|r| match which {
                Close::Page(id) => id == r.key.id,
                _ => true,
            })
        {
            self.cancel_read()
        }
    }
    fn finish_close(&mut self, which: Close) {
        self.closing = None;
        if !self.dirty_names(which).is_empty() {
            self.begin_batch(which);
        } else {
            self.remove_closed(which);
        }
    }
    fn remove_closed(&mut self, which: Close) {
        self.remove_comparison_if_related(which);
        if which != Close::Exit {
            let events: Vec<_> = self
                .tabs
                .iter()
                .filter(|t| !matches!(which,Close::Page(id) if id!=t.id))
                .filter_map(Tab::read_event)
                .collect();
            for event in events {
                self.promote_event(event)
            }
        }
        self.break_group();
        match which {
            Close::Page(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.history.forget(self.tabs[i].core_id);
                    self.tabs.remove(i);
                    self.bookmarks.forget(id);
                    if self.active == Some(id) {
                        self.active = None;
                        self.tab_revision = self.tab_revision.wrapping_add(1);
                        self.epoch = self.epoch.wrapping_add(1);
                        if let Some(t) = self.tabs.get(i).or_else(|| self.tabs.last()) {
                            let id = t.id;
                            self.switch(id);
                        }
                    }
                }
            }
            Close::All | Close::Exit => {
                for t in &self.tabs {
                    self.bookmarks.forget(t.id);
                    self.history.forget(t.core_id);
                }
                self.tabs.clear();
                if self.active.take().is_some() {
                    self.tab_revision = self.tab_revision.wrapping_add(1);
                }
                self.epoch = self.epoch.wrapping_add(1);
                self.queued = None;
                self.format_prompt = None;
                self.recent_retry = None;
                if which == Close::Exit {
                    self.exit_ready = true
                }
            }
        }
        self.closing = None;
    }
    pub fn retry_key(&self) -> Option<(DocumentId, Option<u64>)> {
        let t = self.active_tab()?;
        (t.error.is_some() && !t.invalid).then_some((t.id, t.demand.map(|k| k.serial)))
    }
    pub fn retry_read(&mut self, key: (DocumentId, Option<u64>)) {
        if self.retry_key() == Some(key) {
            self.refresh_active();
            self.retain_edit_focus();
        }
    }
    pub fn cancel_progress(&mut self, id: u64) {
        if let Some(r) = self
            .progress()
            .filter(|r| r.id == id && r.cancellable && !r.cancelling)
        {
            if self.cancel_compare_progress(id) {
                return;
            }
            if let Some(w) = &self.calculation {
                w.job.cancel()
            } else if let Some(w) = &self.searching {
                w.job.cancel()
            } else if r.editing {
                self.cancel_edit_work()
            } else if r.opening {
                self.cancel_open()
            } else {
                self.cancel_read()
            }
        }
    }
    /// Return the tab needing input correction for this frame only.
    pub fn poll(&mut self, ctx: &egui::Context) -> Option<DocumentId> {
        self.poll_checks(ctx);
        if self.opening.as_ref().is_some_and(|r| r.job.finished()) {
            let opening = self.opening.take().unwrap();
            let signal = opening.job.signal.clone();
            let cancelled = signal.cancelled();
            match opening.job.join.join() {
                Ok((mut r, outcome)) => {
                    if cancelled {
                        r.recent = false;
                    }
                    // A real failure remains a failure even if cancel raced it.
                    if matches!(outcome, OpenOutcome::Failed(_) | OpenOutcome::WindowState) {
                        self.accept_open(opening.epoch, r, outcome, ctx)
                    } else if !cancelled && !matches!(self.closing, Some(Close::Exit | Close::All))
                    {
                        if matches!(outcome, OpenOutcome::Checked(_)) {
                            self.accept_open(opening.epoch, r, outcome, ctx)
                        } else {
                            self.check_acceptance(
                                ctx,
                                opening.epoch,
                                opening.path,
                                signal,
                                r,
                                outcome,
                            )
                        }
                    }
                }
                Err(_) => self.record_failure(msg!(
                    "{} · 開啟工作異常結束，請再次選檔",
                    "{} · Open worker ended unexpectedly. Select again.",
                    source_text(&opening.path)
                )),
            }
        }
        if self.opening.is_none() {
            self.reloading = None;
        }
        if self.reading.as_ref().is_some_and(|r| {
            r.job.finished()
                && !self
                    .tabs
                    .iter()
                    .any(|t| t.id == r.key.id && t.checking_capacity())
        }) {
            let reading = self.reading.take().unwrap();
            let cancelled = reading.job.signal.cancelled();
            let closing_tab = self.exit_pending()
                || self.closing.is_some_and(|which| match which {
                    Close::Page(id) => id == reading.key.id,
                    _ => true,
                });
            let mut failure = None;
            let mut orphan = None;
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == reading.key.id) {
                let current = t.matches_demand(reading.key);
                if !current && t.demand == Some(reading.key) {
                    t.demand = None;
                }
                match reading.job.join.join() {
                    Ok(ReadResult { doc, result })
                        if t.doc.is_none()
                            && doc.id() == t.core_id
                            && doc.version() == t.version =>
                    {
                        let invalid = doc.source_invalid();
                        if !t.invalid || t.paused {
                            t.doc = Some(doc);
                        }
                        match result {
                            Err(e) if invalid || !matches!(e, Error::Cancelled) => {
                                let lost = invalid
                                    || matches!(e, Error::SourceChanged | Error::SourceCheck(_));
                                let reason = if lost {
                                    msg!(
                                        lang,
                                        "讀取失敗，來源失效，請重新檢查並重載：{}",
                                        "Read failed. Source invalid. Check again and reload: {}",
                                        lang.error(&e)
                                    )
                                } else {
                                    msg!(lang, "讀取失敗：{}", "Read failed: {}", lang.error(&e))
                                };
                                if (t.invalid && !t.paused) || (!current && !lost) {
                                    orphan = Some(reason);
                                } else {
                                    t.view = None;
                                    if lost {
                                        t.invalidate()
                                    }
                                    failure = Some(reason);
                                }
                            }
                            _ if t.invalid => {}
                            Ok((view, count, cursor)) if current && !cancelled && !t.invalid => {
                                if cursor.is_some() {
                                    t.cursor_value = cursor;
                                }
                                t.view = Some(view);
                                if let (Some(range), Some(n)) = (reading.key.count, count) {
                                    t.count = Some((range, n))
                                }
                                t.error = None;
                            }
                            _ if current => {
                                t.view = None;
                                t.error = Some(ReadFailure::Cancelled);
                            }
                            _ => {}
                        }
                    }
                    other => {
                        let reason = if other.is_err() {
                            msg!(
                                "讀取工作異常結束，請關閉再開",
                                "Read worker ended unexpectedly. Reopen."
                            )
                        } else {
                            msg!("目標已變更", "Target changed")
                        };
                        if t.doc.is_none() && (!t.invalid || t.paused) {
                            t.invalidate();
                            failure = Some(reason);
                        } else {
                            orphan = Some(reason)
                        }
                    }
                }
            } else {
                let _ = reading.job.join.join();
            }
            if let Some(reason) = failure {
                self.read_failed(reading.key.id, reason, closing_tab)
            } else if let Some(reason) = orphan {
                let source = self
                    .tabs
                    .iter()
                    .find(|t| t.id == reading.key.id)
                    .unwrap()
                    .source_label();
                self.unseen_transfer_failure(msg!(
                    lang,
                    "{} · {}",
                    "{} · {}",
                    source.get(lang),
                    reason.get(lang)
                ))
            }
        }
        // The UI has now routed the input collected before the last error
        // could be drawn. Later paste commands are explicit retries.
        self.clipboard_write_failed = false;

        self.poll_edit(ctx);
        self.poll_field(ctx);
        if let Some((_, target)) = self.pending_copy
            && !self.edit_blocked()
            && !self.reading.as_ref().is_some_and(|r| r.key.id == target.id)
            && !self.compare_read_borrowed(target.id)
        {
            self.pending_copy = None;
            if self.copy_target() == Some(target) && self.array_current() {
                self.continue_copy(target, ctx);
            }
        }
        self.retire_array();
        self.retire_compare_copy_origin();
        // Only a successful publication above can release a dependent paste.
        if !self.grid_copy_pending() && self.paste_after_grid_copy.take().is_some() {
            self.field_read_failed = true;
        }
        self.collect_checksum();
        let correct_search = self.collect_search();
        self.poll_compare(ctx);
        self.poll_output(ctx);
        self.resume_checked_sources(ctx);

        if let Some(which) = self.closing {
            let ready = match which {
                Close::Page(id) => {
                    !self.calculating(id)
                        && !self.searching.as_ref().is_some_and(|w| w.query.id == id)
                        && !self.reading.as_ref().is_some_and(|r| r.key.id == id)
                        && !self
                            .edit_work
                            .as_ref()
                            .is_some_and(|w| w.target() == Some(id))
                }
                _ => !self.busy(),
            };
            if ready
                && !self
                    .output
                    .running
                    .as_ref()
                    .is_some_and(|r| r.related(which))
                && !self.compare_close_busy(which)
                && !self.compare_copy_waiting_close(which)
            {
                self.finish_close(which)
            }
        }
        self.yield_reads_for_compare_waiter();
        if !self.open_incumbent()
            && self.output.saves.ready.is_none()
            && self.output.saves.follow.is_none()
            && !self.closing()
            && !self.picker_exit_pending
            && self.close_prompt.is_none()
            && !matches!(&self.queued,Some(Waiting{action:Action::Export(s),..}) if self.export_borrowed(s.key))
            && !self.checksum_waits_for_check()
            && self.compare_can_start_waiter()
            && let Some(r) = self.queued.take()
        {
            match r.action {
                Action::Export(s) => self.start_export_preview(s, ctx),
                Action::Save(k, to) => self.start_save(k, to, true, ctx),
                Action::Open(r) => self.start_open(r, self.epoch, ctx),
                Action::Checksum(q) => self.start_checksum(q, ctx),
                Action::Search(q) => self.start_search(q, ctx),
                Action::Compare(q) => self.start_compare(q, ctx),
            }
        }
        if let Some(at) = self.success_at {
            let remaining = Duration::from_secs(3).saturating_sub(at.elapsed());
            if remaining.is_zero() {
                self.notice = None;
                self.success_at = None;
                // The status panel was already painted in this frame.
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(remaining);
            }
        }
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        correct_search
    }
    pub fn demand_view(&mut self, rows: u64, ctx: &egui::Context) {
        if self.reload_active() {
            return;
        }
        if self.closing() || self.picker_exit_pending || self.close_prompt.is_some() {
            return;
        }
        if self.comparison_reading.is_some()
            || self.active.is_some_and(|id| self.compare_waiter_needs(id))
        {
            return;
        }
        let Some(t) = self.active_tab_mut() else {
            return;
        };
        t.visible_rows = rows;
        t.position.top = t
            .position
            .top
            .clamp(t.position.first_row(), t.position.max_top(rows));
        if t.invalid || t.checking_capacity() || t.error.is_some() || t.position.bounds.is_empty() {
            return;
        }
        let range = t.position.visible_range(rows);
        // Editable contiguous data never leaves its owning tab. The grid
        // directly queries bounded cells; a small view is kept for matching
        // demand bookkeeping, refreshed only when needed.
        if t.can_edit() {
            t.demand = None;
            if t.view.as_ref().is_none_or(|v| v.range != range) {
                match t.doc.as_mut().unwrap().read_range(range) {
                    Ok(f) => t.view = Some(View::from_fragments(range, f)),
                    Err(e) => {
                        let id = t.id;
                        self.read_failed(
                            id,
                            msg!(lang, "讀取失敗：{}", "Read failed: {}", lang.error(&e)),
                            false,
                        )
                    }
                }
            }
            return;
        }
        let count = t.count_request();
        // Keep a bounded cursor window when scrolling the visible rows away.
        if let Some(byte) = t.position.selection.map(|s| s.cursor)
            && let Some(r) = cursor_window(byte, t.position.bounds, range, t.inspecting)
            && t.cursor_value.as_ref().is_none_or(|v| v.range != r)
            && (r.start()..r.end()).all(|b| t.status_cell(b) != Cell::Pending)
        {
            t.cursor_value = Some(View {
                range: r,
                cells: (r.start()..r.end()).map(|b| t.status_cell(b)).collect(),
            });
        }
        let cursor = t.cursor_request(range);
        let id = t.id;
        let version = t.version;
        // The existing result suffices if it covers exact current demand and count.
        if t.view.as_ref().is_some_and(|v| v.range == range) && count.is_none() && cursor.is_none()
        {
            // Even when no new worker is needed, retire stale count demands.
            t.demand = None;
            if let Some(r) = &self.reading {
                r.job.cancel();
            }
            return;
        }
        let previous = t.demand;
        let key = if let Some(k) =
            previous.filter(|k| k.range == range && k.count == count && k.cursor == cursor)
        {
            k
        } else {
            let serial = self.next_id();
            let k = Demand {
                serial,
                id,
                version,
                range,
                count,
                cursor,
            };
            let t = self.active_tab_mut().unwrap();
            t.demand = Some(k);
            k
        };
        if let Some(r) = &self.reading {
            if r.key != key {
                r.job.cancel()
            }
            return;
        }
        let t = self.active_tab_mut().unwrap();
        let Some(doc) = t.doc.take() else { return };
        let slot = Arc::new(Mutex::new(Some(doc)));
        let worker_slot = slot.clone();
        match task(ctx, "visible-read", move |c| {
            let mut doc = worker_slot.lock().unwrap().take().expect("owned document");
            let result = doc
                .read_with_control(key.range, ReadMode::Visible, c)
                .and_then(|fragments| {
                    let view = View::from_fragments(key.range, fragments);
                    let count = key
                        .count
                        .map(|range| doc.defined_in(range, c))
                        .transpose()?;
                    let cursor = key
                        .cursor
                        .map(|range| {
                            let fragments = doc.read_with_control(range, ReadMode::Visible, c)?;
                            Ok(View::from_fragments(range, fragments))
                        })
                        .transpose()?;
                    Ok((view, count, cursor))
                });
            ReadResult { doc, result }
        }) {
            Ok(job) => self.reading = Some(Reading { job, key }),
            Err(e) => {
                t.doc = slot.lock().unwrap().take();
                let id = t.id;
                self.read_failed(
                    id,
                    msg!("無法開始讀取：{e}", "Cannot start read: {e}"),
                    false,
                );
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn opening_finished_for_test(&self) -> bool {
        self.opening
            .as_ref()
            .is_some_and(|opening| opening.job.finished())
    }
    #[cfg(test)]
    pub(crate) fn reading_finished_for_test(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.job.finished())
    }
    #[cfg(test)]
    pub(crate) fn hold_count_result_for_test(
        &mut self,
        ctx: &egui::Context,
        result: Result<Option<u8>, Error>,
        show_progress: bool,
    ) -> std::sync::mpsc::Sender<()> {
        let serial = self.next_id();
        let t = self.active_tab_mut().unwrap();
        t.count = None;
        let key = Demand {
            serial,
            id: t.id,
            version: t.version,
            range: t.view.as_ref().unwrap().range,
            count: t.count_request(),
            cursor: None,
        };
        assert!(key.count.is_some());
        t.demand = Some(key);
        let mut doc = t.doc.take().unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let signal = if show_progress {
            Arc::new(Signal {
                id: operation_id(),
                since: Instant::now() - Duration::from_millis(500),
                progress: Mutex::new(None),
                shown: AtomicBool::new(false),
                cancel: AtomicBool::new(false),
            })
        } else {
            Signal::new()
        };
        let job = task_with_signal(ctx, "held-count-result", signal, move |control| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            let result = result.and_then(|marker| {
                let view = if let Some(marker) = marker {
                    // Distinguish an incorrectly adopted obsolete response.
                    View::from_fragments(
                        key.range,
                        vec![Fragment::Data {
                            start: key.range.start(),
                            bytes: vec![marker; key.range.len() as usize],
                        }],
                    )
                } else {
                    View::from_fragments(
                        key.range,
                        doc.read_with_control(key.range, ReadMode::Visible, control)?,
                    )
                };
                let count = doc.defined_in(key.count.unwrap(), control)?;
                Ok((view, Some(count), None))
            });
            ReadResult { doc, result }
        })
        .unwrap();
        self.reading = Some(Reading { job, key });
        release
    }
    #[cfg(test)]
    pub(crate) fn hold_visible_read_for_test(
        &mut self,
        ctx: &egui::Context,
    ) -> (std::sync::mpsc::Sender<()>, impl Fn() -> bool + use<>) {
        let serial = self.next_id();
        let t = self.active_tab_mut().unwrap();
        let key = Demand {
            serial,
            id: t.id,
            version: t.version,
            range: t.position.visible_range(t.visible_rows),
            count: None,
            cursor: None,
        };
        t.view = None;
        t.demand = Some(key);
        let mut doc = t.doc.take().unwrap();
        let (release, wait) = std::sync::mpsc::channel();
        let signal = Arc::new(Signal {
            id: operation_id(),
            since: Instant::now() - Duration::from_millis(500),
            progress: Mutex::new(None),
            shown: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let job = task_with_signal(ctx, "held-visible-read", signal.clone(), move |control| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            let result = doc
                .read_with_control(key.range, ReadMode::Visible, control)
                .map(|f| (View::from_fragments(key.range, f), None, None));
            ReadResult { doc, result }
        })
        .unwrap();
        self.reading = Some(Reading { job, key });
        (release, move || signal.cancelled())
    }
    // Use the shortest distinct suffix for live labels. Errors outlive the
    // competing request, so they always retain the full selected path.
    pub fn work_path(&self, path: &Path) -> String {
        let others = self
            .tabs
            .iter()
            .filter_map(|t| t.path.as_deref())
            .chain(self.opening.iter().map(|o| o.path.as_path()))
            .chain(
                self.queued
                    .iter()
                    .map(|r| r.path.as_path())
                    .chain(self.format_prompt.iter().map(|r| r.path.as_path())),
            );
        let shared = others
            .filter(|other| *other != path)
            .map(|other| {
                path.components()
                    .rev()
                    .zip(other.components().rev())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max()
            .unwrap_or(0);
        let mut parts = path.components();
        for _ in 0..=shared {
            parts.next_back();
        }
        source_text(path.strip_prefix(parts.as_path()).unwrap_or(path))
    }
    fn tab_label(&self, id: DocumentId) -> String {
        self.tabs
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.source_label().get(self.lang).to_owned())
            .unwrap_or_default()
    }
    fn edit_name(&self, w: &EditWork) -> &'static str {
        let l = self.lang;
        match &w.kind {
            EditWorkKind::Copy { .. } => self.copy_label(),
            EditWorkKind::Publish { .. } if self.array_copy.is_some() => self.copy_label(),
            EditWorkKind::Publish { .. } => l.text("寫入剪貼簿", "Write clipboard"),
            EditWorkKind::Transfer { kind, .. } => kind.label(l),
            EditWorkKind::Create { .. } => l.text("新增 BIN", "New BIN"),
            EditWorkKind::Replace { .. } => l.text("取代 HEX", "Replace HEX"),
            EditWorkKind::Preview { .. } => l.text("準備預覽", "Preparing preview"),
            EditWorkKind::Commit { placement, .. } => match placement {
                Placement::Resize(EditOperation::Delete) => l.text("範圍刪除", "Delete range"),
                Placement::Resize(EditOperation::Crop) => l.text("裁切", "Crop"),
                Placement::Resize(_) => l.text("擴充", "Expand"),
                Placement::Transfer(_, _, kind) => kind.label(l),
                Placement::ReplacementHistory(_, true) => l.text("重做", "Redo"),
                Placement::ReplacementHistory(_, false) => l.text("復原", "Undo"),
                Placement::Replacement(_) | Placement::ReplacementSilent => {
                    l.text("取代 HEX", "Replace HEX")
                }
                Placement::Undo => l.text("復原", "Undo"),
                Placement::Redo => l.text("重做", "Redo"),
                Placement::Batch(_, EditMode::Overwrite) => l.text("覆寫", "Overwrite"),
                Placement::Batch(_, EditMode::Insert) => l.text("插入", "Insert"),
                Placement::Typed(_) => l.text("準備修改", "Preparing edit"),
            },
        }
    }
    pub fn closing_labels(&self) -> Vec<(u64, String)> {
        self.closing
            .map_or_else(Vec::new, |which| self.work_labels(Some(which)).0)
    }
    pub fn work_labels(&self, which: Option<Close>) -> (Vec<(u64, String)>, bool) {
        let l = self.lang;
        let (mut labels, mut cancel) = self.compare_work_labels(which);
        if let Some(w) = &self.output.running
            && which.is_none_or(|c| w.related(c))
        {
            labels.push((
                w.id(),
                format!(
                    "{} · {}",
                    if w.save.is_some() {
                        l.text("儲存", "Save")
                    } else {
                        l.text("匯出或恢復", "Export or recovery")
                    },
                    source_text(&w.path)
                ),
            ));
            cancel = w.can_cancel();
        }
        let related = |id| !matches!(which,Some(Close::Page(page)) if id!=Some(page));
        if let Some(w) = &self.calculation
            && related(Some(w.request.id))
        {
            labels.push((
                w.job.signal.id,
                format!("CRC / Checksum · {}", self.tab_label(w.request.id)),
            ));
            cancel = !w.job.signal.cancelled();
        }
        if let Some(w) = &self.searching
            && related(Some(w.query.id))
        {
            labels.push((
                w.job.signal.id,
                format!(
                    "{} · {}",
                    l.text("搜尋", "Search"),
                    self.tab_label(w.query.id)
                ),
            ));
            cancel = !w.job.signal.cancelled();
        }
        if which.is_some()
            && let Some(w) = &self.queued
            && let Some(id) = w.scan_id()
            && related(Some(id))
        {
            labels.push((
                w.serial,
                format!(
                    "{} · {}",
                    if w.checksum_id().is_some() {
                        l.text("等候校驗", "Waiting for checksum")
                    } else {
                        l.text("等候搜尋", "Waiting to search")
                    },
                    self.tab_label(id)
                ),
            ));
        }
        if let Some(w) = &self.edit_work
            && related(w.target())
        {
            labels.push((
                w.job.signal.id,
                format!(
                    "{} · {}",
                    self.edit_name(w),
                    w.target().map_or_else(
                        || l.text("未命名", "Untitled").into(),
                        |id| self.tab_label(id)
                    )
                ),
            ));
            cancel = !w.job.signal.cancelled() && !matches!(w.kind, EditWorkKind::Publish { .. });
        }
        if let Some((id, target)) = self.pending_copy
            && related(Some(target.id))
        {
            labels.push((
                id,
                format!("{} · {}", self.copy_label(), self.tab_label(target.id)),
            ));
            cancel = true;
        }
        if related(None) {
            if let Some(o) = &self.opening {
                labels.push((
                    o.job.signal.id,
                    format!("{} · {}", l.text("開啟中", "Opening"), source_text(&o.path)),
                ));
                cancel |= !o.job.signal.cancelled();
            }
            if let Some(r) = &self.format_prompt {
                labels.push((
                    r.serial,
                    format!(
                        "{} · {}",
                        l.text("請選擇格式", "Choose source format"),
                        source_text(&r.path)
                    ),
                ));
                cancel = true;
            }
            if which.is_some() {
                if let Some(r) = &self.queued
                    && matches!(r.action, Action::Open(_))
                {
                    labels.push((
                        r.serial,
                        format!("{} · {}", l.text("等候", "Waiting"), source_text(&r.path)),
                    ));
                }
                if let Some(f) = &self.field_work {
                    labels.push((
                        f.job.signal.id,
                        if self.cut_pending() {
                            l.text("剪下 · 剪貼簿", "Cut · Clipboard")
                        } else {
                            l.text("剪貼簿", "Clipboard")
                        }
                        .into(),
                    ));
                    cancel |= !f.job.signal.cancelled();
                }
            }
        }
        if which.is_some()
            && let Some(r) = &self.reading
            && related(Some(r.key.id))
        {
            labels.push((
                r.job.signal.id,
                format!(
                    "{} · {}",
                    l.text("讀取中", "Reading"),
                    self.tab_label(r.key.id)
                ),
            ));
            cancel |= !r.job.signal.cancelled();
        }
        (labels, cancel && !(related(None) && self.cut_pending()))
    }
    pub fn progress(&self) -> Option<ProgressReport> {
        // A release on an already painted control still precedes collection.
        // Never flash a completed short task on a delayed first frame.
        let (signal, finished) = if let Some(pair) = self.compare_progress_signal() {
            pair
        } else if let Some(w) = &self.calculation {
            (&w.job.signal, w.job.finished())
        } else if let Some(w) = &self.searching {
            (&w.job.signal, w.job.finished())
        } else if let Some(w) = &self.edit_work {
            (&w.job.signal, w.job.finished())
        } else if let Some(o) = &self.opening {
            (&o.job.signal, o.job.finished())
        } else {
            let r = self.reading.as_ref()?;
            (&r.job.signal, r.job.finished())
        };
        if finished && !signal.shown.load(Ordering::Relaxed) && !signal.cancelled() {
            return None;
        }
        let report = self.progress_at(Instant::now())?;
        signal.shown.store(true, Ordering::Relaxed);
        Some(report)
    }
    fn progress_at(&self, now: Instant) -> Option<ProgressReport> {
        if self.compare_progress_signal().is_some() {
            return self.compare_progress(now);
        }
        let lang = self.lang;
        let (opening, editing, tab, signal) = if let Some(w) = &self.calculation {
            (
                false,
                false,
                Some(
                    self.tabs
                        .iter()
                        .find(|t| t.checksum_request() == Some(w.request))?,
                ),
                &w.job.signal,
            )
        } else if let Some(w) = &self.searching {
            (
                false,
                false,
                self.tabs.iter().find(|t| t.id == w.query.id),
                &w.job.signal,
            )
        } else if let Some(w) = &self.edit_work {
            let tab = w
                .target()
                .and_then(|id| self.tabs.iter().find(|t| t.id == id));
            (false, true, tab, &w.job.signal)
        } else if let Some(o) = &self.opening {
            (true, false, None, &o.job.signal)
        } else if let Some(r) = &self.reading {
            let tab = self.active_tab().filter(|t| t.demand == Some(r.key))?;
            (false, false, Some(tab), &r.job.signal)
        } else {
            return None;
        };
        let elapsed = now.saturating_duration_since(signal.since);
        if elapsed < Duration::from_millis(300) && !signal.cancelled() {
            return None;
        }
        let path = if opening {
            self.opening.as_ref().map(|o| o.path.as_path())
        } else {
            tab.and_then(|t| t.path.as_deref())
        };
        Some(ProgressReport {
            id: signal.id,
            serial: self.edit_work_serial(),
            operation: self.edit_work.as_ref().map_or_else(
                || {
                    if self.calculation.is_some() {
                        "CRC / Checksum"
                    } else if self.searching() {
                        lang.text("搜尋", "Search")
                    } else if opening {
                        lang.text("開啟中", "Opening")
                    } else {
                        lang.text("讀取中", "Reading")
                    }
                },
                |w| self.edit_name(w),
            ),
            cancellable: !self
                .edit_work
                .as_ref()
                .is_some_and(|w| matches!(w.kind, EditWorkKind::Publish { .. })),
            opening,
            editing,
            source: match (path, tab) {
                (Some(p), _) => self.work_path(p),
                (_, Some(t)) => t.name().get(lang).to_owned(),
                _ => lang.text("未命名", "Untitled").into(),
            },
            full_path: path.map(source_text),
            value: signal.progress.try_lock().ok().and_then(|p| *p),
            elapsed,
            cancelling: signal.cancelled(),
        })
    }
}
pub(crate) struct ProgressReport {
    pub id: u64,
    pub serial: Option<u64>,
    pub operation: &'static str,
    pub cancellable: bool,
    pub opening: bool,
    pub editing: bool,
    pub source: String,
    pub full_path: Option<String>,
    pub value: Option<Progress>,
    pub elapsed: Duration,
    pub cancelling: bool,
}
impl Drop for Workspace {
    fn drop(&mut self) {
        self.output.stop();
        self.checks.finish();
        self.drop_compare();
        // Normal window closure is deferred in UI. Defensive fallback for a
        // platform teardown: cancel and reap the owned tasks, not detach them.
        if let Some(w) = self.calculation.take() {
            w.job.cancel();
            let _ = w.job.join.join();
        }
        if let Some(w) = self.searching.take() {
            w.job.cancel();
            let _ = w.job.join.join();
        }
        if let Some(w) = self.field_work.take() {
            w.job.cancel();
            let _ = w.job.join.join();
        }
        if let Some(w) = self.edit_work.take() {
            w.job.cancel();
            let _ = w.job.join.join();
        }
        if let Some(o) = self.opening.take() {
            o.job.cancel();
            let _ = o.job.join.join();
        }
        if let Some(r) = self.reading.take() {
            r.job.cancel();
            let _ = r.job.join.join();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        fs,
        sync::{atomic::AtomicU64, mpsc},
        time::Duration,
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    pub(crate) struct Temp(pub PathBuf);
    impl Temp {
        pub(crate) fn new() -> Self {
            loop {
                let p = std::env::temp_dir().join(format!(
                    "bineditor-desktop-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&p) {
                    Ok(()) => return Self(p),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("temp: {e}"),
                }
            }
        }
        fn file(&self, name: &str, data: &[u8]) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, data).unwrap();
            p
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    // Hold the completion of the actual final source-checked open stage; the
    // caller controls which frame accepts the already-loaded valid result.
    pub(crate) fn hold_checked_open(
        ws: &mut Workspace,
        ctx: &egui::Context,
        path: PathBuf,
        repeat: bool,
    ) -> mpsc::Sender<()> {
        assert!(!ws.opening());
        let request = OpenRequest::new(path.clone(), OpenOptions::default());
        let doc = Document::open(&path, OpenOptions::default()).unwrap();
        let (release, wait) = mpsc::channel();
        ws.opening = Some(Opening {
            epoch: ws.epoch,
            path,
            job: task(ctx, "controlled-checked-open", move |_| {
                let outcome = if wait.recv().is_ok() {
                    let checked = if repeat {
                        OpenOutcome::Repeat(doc.source_opt().unwrap().clone())
                    } else {
                        OpenOutcome::Loaded(Box::new(doc))
                    };
                    OpenOutcome::Checked(Box::new(checked))
                } else {
                    OpenOutcome::Failed(Error::Cancelled)
                };
                (request, outcome)
            })
            .unwrap(),
        });
        release
    }
    pub(crate) fn wait_for_checked_open(ws: &Workspace) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ws.opening.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
    }
    fn pump(ws: &mut Workspace, ctx: &egui::Context, done: impl Fn(&Workspace) -> bool) {
        let timeout = Instant::now() + Duration::from_secs(5);
        while !done(ws) {
            ws.poll(ctx);
            assert!(Instant::now() < timeout, "worker not reaped");
            thread::sleep(Duration::from_millis(1));
        }
    }
    fn open(ws: &mut Workspace, p: PathBuf, opts: OpenOptions, ctx: &egui::Context) {
        ws.launch_open(OpenRequest::new(p, opts), ctx);
        pump(ws, ctx, |s| !s.opening());
    }
    fn view(ws: &mut Workspace, ctx: &egui::Context, rows: u64) {
        ws.demand_view(rows, ctx);
        pump(ws, ctx, |s| s.reading.is_none());
    }

    #[test]
    fn search_fixed_boundaries_and_content_revision() {
        use bineditor_tool_core::SearchRequest::*;
        let mut w = Workspace::default();
        let c = egui::Context::default();
        w.new_bin(303, vec![0x35, 0x46, 0xf7], AddressUnit::Byte, &c)
            .unwrap();
        for (lo, hi, n) in [(0, 300, 100), (0, 301, 100), (0, 302, 101), (1, 301, 99)] {
            for unit in [
                AddressUnit::Byte,
                AddressUnit::TwoBytes,
                AddressUnit::FourBytes,
            ] {
                let t = w.active_tab_mut().unwrap();
                t.position.unit = unit;
                t.position.choose_selection(
                    Selection {
                        anchor: hi,
                        cursor: lo,
                    },
                    12,
                );
                t.search.text = "35 46 f7".into();
                t.search.fixed = t.position.selection.map(|s| s.range());
                t.search.changed();
                let q = w.query(All, 0).unwrap();
                w.submit_search(q, None, &c);
                assert!(w.edit_target().is_none());
                pump(&mut w, &c, |w| !w.busy());
                let t = w.active_tab_mut().unwrap();
                let list = t.search.list.as_ref().unwrap();
                let answers: Vec<_> = (lo..=hi - 2).filter(|x| x % 3 == 0).collect();
                assert_eq!(list.starts, answers);
                assert_eq!(list.total, n);
                t.locate(ByteRange::from_len(answers[1], 3).unwrap());
                assert_eq!(t.step_request(true), Some(Previous(answers[1] - 1)));
                assert_eq!(t.search.fixed, Some(ByteRange::inclusive(lo, hi).unwrap()));
            }
        }
        let at = w.active_tab().unwrap().position.selection.unwrap().cursor;
        w.active_tab_mut().unwrap().position.choose(at, false, 12);
        assert!(w.type_byte(at, 0xab, 1, &c));
        let t = w.active_tab_mut().unwrap();
        assert!(t.search.list.is_none() && t.search.stale);
        t.search.fixed = None;
        t.search.stale = false;
        t.search.text = "ab".into();
        t.search.changed();
        let q = w.query(All, 0).unwrap();
        w.submit_search(q, None, &c);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(
            w.active_tab().unwrap().search.list.as_ref().unwrap().starts,
            [at]
        );
        w.history_move_with_context(false, &c);
        assert_eq!(w.active_tab().unwrap().cell(at), Cell::Data(0x35));
        assert!(w.active_tab().unwrap().search.list.is_none());
    }
    #[test]
    fn search_concurrent_view_and_late_intent() {
        use bineditor_tool_core::SearchRequest::*;
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(3, vec![1], AddressUnit::Byte, &c).unwrap();
        let other = w.active.unwrap();
        open(
            &mut w,
            tmp.file("A.bin", &[0, 0xaa, 0xbb]),
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &c,
        );
        let id = w.active.unwrap();
        w.active_tab_mut().unwrap().search.text = "aa".into();
        let (release, _) = w.hold_visible_read_for_test(&c);
        let q = w.query(Next(0), 0).unwrap();
        w.submit_search(q, None, &c);
        pump(&mut w, &c, |w| !w.searching());
        assert_eq!(
            w.active_tab().unwrap().position.selection.unwrap().cursor,
            1
        );
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy());
        let q = w.query(Previous(2), 0).unwrap();
        w.submit_search(q, None, &c);
        w.switch(other);
        assert!(w.type_byte(0, 5, 3, &c));
        w.switch(id);
        w.active_tab_mut().unwrap().position.choose(2, false, 10);
        w.demand_view(10, &c);
        pump(&mut w, &c, |w| !w.busy());
        let t = w.active_tab().unwrap();
        assert_eq!(t.position.selection.unwrap().cursor, 2);
        assert_eq!(t.cell(2), Cell::Data(0xbb));
        assert!(!t.editable());
        assert_eq!(w.tabs[0].cell(0), Cell::Data(5));
    }
    #[test]
    fn search_wait_revalidate_withdraw_start_failure_and_late_cancel() {
        use bineditor_tool_core::SearchRequest::*;
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(4, vec![1, 2], AddressUnit::Byte, &c).unwrap();
        let id = w.active.unwrap();
        let release = hold_checked_open(&mut w, &c, tmp.file("B.bin", &[4]), false);
        let current = w.incumbent().unwrap();
        for text in ["01", "02", "01"] {
            let t = w.active_tab_mut().unwrap();
            t.search.text = text.into();
            t.search.changed();
            let old = w.queued.as_ref().map(|r| r.serial);
            let q = w.query(All, 0).unwrap();
            w.submit_search(q, None, &c);
            if let Some(serial) = old {
                w.withdraw(serial)
            }
            assert_eq!(w.queued.as_ref().unwrap().search_id(), Some(id));
            assert_eq!(w.incumbent(), Some(current));
        }
        assert!(w.type_byte(0, 3, 3, &c));
        w.poll(&c);
        assert!(w.queued.is_none());
        let q = w.query(All, 0).unwrap();
        w.submit_search(q, None, &c);
        FAIL_START.set(Some("search"));
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
        w.switch(id);
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("Cannot start search")
        );
        let q = w.query(All, 0).unwrap();
        w.submit_search(q, None, &c);
        let old = w.incumbent().unwrap();
        w.launch_open(
            OpenRequest::new(tmp.file("C.bin", &[7]), OpenOptions::default()),
            &c,
        );
        assert!(w.query(Next(0), 0).is_none());
        assert!(!w.searching.as_ref().unwrap().job.signal.cancelled());
        w.request_close(Close::Page(id));
        assert!(w.close_prompt.is_some());
        w.answer_close(None);
        w.searching.as_ref().unwrap().job.cancel();
        pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
        w.switch(id);
        assert!(w.active_tab().unwrap().search.list.is_none());
        w.submit_search(q, None, &c);
        w.cancel_progress(old);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(
            w.active_tab().unwrap().search.list.as_ref().unwrap().starts,
            [2]
        );
        assert!(w.active_tab().unwrap().editable());
    }
    #[test]
    fn search_full_queue_rejects_new_conditions_without_cancelling() {
        use bineditor_tool_core::SearchRequest::*;
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(4, vec![0xaa, 0xbb], AddressUnit::Byte, &c)
            .unwrap();
        let id = w.active.unwrap();
        w.active_tab_mut().unwrap().search.text = "AA".into();
        let q = w.query(All, 0).unwrap();
        w.submit_search(q, None, &c);
        w.launch_open(
            OpenRequest::new(tmp.file("B.bin", &[7]), OpenOptions::default()),
            &c,
        );
        let serial = w.queued.as_ref().unwrap().serial;
        assert!(w.query(Next(0), 0).is_none());
        for fixed in [None, Some(ByteRange::new(0, 2).unwrap())] {
            let t = w.active_tab_mut().unwrap();
            t.search.text = "BB".into();
            t.search.fixed = fixed;
            t.search.changed();
            assert!(w.query(All, 0).is_none());
            assert_eq!(w.queued.as_ref().unwrap().serial, serial);
            assert!(!w.searching.as_ref().unwrap().job.signal.cancelled());
        }
        pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
        assert_eq!(w.tabs.len(), 2);
        w.switch(id);
        let t = w.active_tab().unwrap();
        assert!(t.search.list.is_none() && t.editable());
    }
    #[test]
    fn search_waiting_step_owns_final_position() {
        use bineditor_tool_core::SearchRequest::*;
        let c = egui::Context::default();
        for back in [true, false] {
            for (confirm_late, repeat_first) in [(false, false), (true, false), (false, true)] {
                let mut w = Workspace::default();
                w.new_bin(4, vec![0xaa, 0], AddressUnit::Byte, &c).unwrap();
                let t = w.active_tab_mut().unwrap();
                t.position.choose(1, false, 1);
                t.search.text = "aa".into();
                let step = |w: &mut Workspace, dir| {
                    let r = w.active_tab_mut().unwrap().step_request(dir).unwrap();
                    w.query(r, 0).unwrap()
                };
                let first = step(&mut w, back);
                w.submit_search(first, None, &c);
                let second = step(&mut w, !back);
                if confirm_late {
                    pump(&mut w, &c, |w| !w.busy());
                }
                w.submit_search(second, None, &c);
                assert_eq!(w.queued.is_some(), !confirm_late);
                if repeat_first {
                    let third = step(&mut w, back);
                    w.submit_search(third, None, &c);
                    assert!(w.queued.is_none());
                }
                pump(&mut w, &c, |w| !w.busy());
                let t = w.active_tab_mut().unwrap();
                let a = if back ^ repeat_first { 2 } else { 0 };
                assert_eq!(t.position.selection.unwrap().cursor, a);
                assert_eq!(t.search.hit.unwrap().start(), a);
                assert_eq!(t.step_request(false), Some(Next(a + 1)));
            }
        }
    }
    // Keep a real accepted request, source and cancellation signal. Only
    // change the completed worker's starts before the normal collection path.
    fn inject_batch(w: &mut Workspace, c: &egui::Context, starts: Vec<u64>) {
        let search::Running { query, job } = w.searching.take().unwrap();
        let mut result = job.join.join().unwrap().unwrap();
        assert!(!result.starts.is_empty());
        result.starts = starts;
        let job = task_with_signal(c, "batch", job.signal, move |_| Ok(result)).unwrap();
        w.searching = Some(search::Running { query, job });
    }

    #[test]
    fn search_page_boundaries_and_absolute_waiters() {
        use PageAction::*;
        let c = egui::Context::default();
        for (n, pattern) in [
            (0, "bb"),
            (1, "aa"),
            (128, "aa"),
            (129, "aa aa"),
            (130, "aa"),
            (256, "aa"),
            (257, "aa"),
            (385, "aa"),
        ] {
            let mut w = Workspace::default();
            w.new_bin(
                n.max(1) + u64::from(pattern == "aa aa"),
                vec![0xaa],
                AddressUnit::Byte,
                &c,
            )
            .unwrap();
            w.active_tab_mut().unwrap().search.text = pattern.into();
            let target = |w: &Workspace, a| {
                let t = w.active_tab().unwrap();
                t.search
                    .list
                    .as_ref()
                    .unwrap()
                    .page_target(a, t.position.bounds)
            };
            let run = |w: &mut Workspace, (r, o)| {
                let q = w.query(r, o).unwrap();
                w.submit_search(q, None, &c);
            };
            for late in [false, true] {
                run(&mut w, (bineditor_tool_core::SearchRequest::All, 0));
                pump(&mut w, &c, |w| !w.busy());
                let list = w.active_tab().unwrap().search.list.as_ref().unwrap();
                assert_eq!(list.total, n);
                assert_eq!(list.starts, (0..n.min(128)).collect::<Vec<_>>());
                assert!(target(&w, First).is_none() && target(&w, Back).is_none());
                if n <= 128 {
                    assert!(target(&w, More).is_none() && target(&w, Last).is_none());
                    break;
                }
                let more = target(&w, More).unwrap();
                let last = target(&w, Last).unwrap();
                let (first, second) = if n == 385 { (last, more) } else { (more, last) };
                run(&mut w, first);
                if n > 256 {
                    let q = w.query(second.0, second.1).unwrap();
                    if late {
                        pump(&mut w, &c, |w| !w.busy())
                    }
                    w.submit_search(q, None, &c);
                }
                pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
                let list = w.active_tab().unwrap().search.list.as_ref().unwrap();
                assert_eq!(list.offset, second.1);
                assert_eq!(
                    list.starts,
                    (second.1..n.min(second.1 + 128)).collect::<Vec<_>>()
                );
                let back = target(&w, if late { First } else { Back }).unwrap();
                run(&mut w, back);
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(
                    w.active_tab().unwrap().search.list.as_ref().unwrap().offset,
                    back.1
                );
            }
        }
    }

    #[test]
    fn search_page_conflicting_ranks_and_late_intent() {
        use bineditor_tool_core::SearchRequest::*;
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(385, vec![0xaa], AddressUnit::Byte, &c).unwrap();
        let t = w.active_tab_mut().unwrap();
        t.search.text = "aa".into();
        for bad in [127, 126, 255] {
            let q = w.query(All, 0).unwrap();
            w.submit_search(q, None, &c);
            pump(&mut w, &c, |w| !w.busy());
            let q = w
                .query(
                    Page {
                        start: 384,
                        reverse: true,
                        limit: 1,
                    },
                    384,
                )
                .unwrap();
            w.submit_search(q, None, &c);
            inject_batch(&mut w, &c, vec![bad]);
            pump(&mut w, &c, |w| !w.busy());
            let t = w.active_tab().unwrap();
            assert!(!t.invalid && t.search.list.is_none());
            assert_eq!(t.cell(bad), Cell::Data(0xaa));
        }
        let q = w.query(Next(42), 0).unwrap();
        w.submit_search(q, None, &c);
        w.active_tab_mut().unwrap().position.top = 1;
        pump(&mut w, &c, |w| !w.busy());
        let t = w.active_tab().unwrap();
        assert!(t.search.hit.is_none());
        assert_eq!(t.position.selection.unwrap().cursor, 0);
        assert!(t.search.status.get(Lang::En).contains("unchanged"));
        let q = w.query(Next(42), 0).unwrap();
        w.submit_search(q, None, &c);
        w.active_tab_mut().unwrap().search.lose_focus();
        pump(&mut w, &c, |w| !w.busy());
        assert!(w.active_tab().unwrap().search.hit.is_none());
    }

    #[test]
    fn unread_tab_errors_keep_identity_across_retry_clear_and_close() {
        let mut w = Workspace::default();
        let c = egui::Context::default();
        w.new_bin(2, vec![0], AddressUnit::Byte, &c).unwrap();
        let id = w.active.unwrap();
        w.set_language(Lang::En);
        w.read_failed(id, "read error".into(), false);
        let first = w.active_tab().unwrap().read_event().unwrap();
        w.tab_presented(first, 10, 0..4);
        w.set_language(Lang::Zh);
        w.tab_presented(first, 10, 4..10);
        assert_eq!(w.unseen_transfer_errors.len(), 1);
        w.tab_presented(first, 10, 0..4);
        w.retry_read(w.retry_key().unwrap());
        assert!(w.unseen_transfer_errors.is_empty() && w.failure.is_none());
        w.read_failed(id, "read error".into(), false);
        let second = w.active_tab().unwrap().read_event().unwrap();
        assert_ne!(first, second);
        w.new_bin(1, vec![1], AddressUnit::Byte, &c).unwrap();
        w.unseen_transfer_failure("global".into());
        w.dismiss_failures();
        assert_eq!(w.unseen_transfer_errors.len(), 1);
        w.request_close(Close::Page(id));
        assert_eq!(w.discard_prompt, Some(Close::Page(id)));
        w.answer_discard(false);
        assert!(w.failure.is_none());
        w.request_close(Close::Page(id));
        w.answer_discard(true);
        assert_eq!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .matches("read error")
                .count(),
            1
        );
        w.request_close(Close::Exit);
        assert_eq!(w.exit_failure, w.failure);
        assert_eq!(w.unseen_transfer_errors[0].id, second);
    }

    #[test]
    fn search_pages_require_the_original_list_and_count() {
        use bineditor_tool_core::SearchRequest::*;
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(130, vec![0xaa], AddressUnit::Byte, &c).unwrap();
        w.active_tab_mut().unwrap().search.text = "aa".into();
        let run = |w: &mut Workspace, r, offset| {
            let q = w.query(r, offset).unwrap();
            w.submit_search(q, None, &c);
            pump(w, &c, |w| !w.busy());
        };
        run(&mut w, All, 0);
        let more = Page {
            start: 128,
            reverse: false,
            limit: 2,
        };
        let stale = w.query(more, 128).unwrap();
        run(&mut w, All, 0);
        w.submit_search(stale, None, &c);
        assert!(!w.busy());
        run(&mut w, more, 128);
        assert_eq!(
            w.active_tab().unwrap().search.list.as_ref().unwrap().starts,
            [128, 129]
        );
        run(
            &mut w,
            Page {
                start: 127,
                reverse: true,
                limit: 128,
            },
            0,
        );
        for start in [129, 130] {
            assert!(
                w.query(
                    Page {
                        start,
                        reverse: false,
                        limit: 2
                    },
                    128
                )
                .is_none()
            );
            let q = w.query(more, 128).unwrap();
            w.submit_search(q, None, &c);
            inject_batch(&mut w, &c, (start..130).collect());
            pump(&mut w, &c, |w| !w.busy());
            let s = &w.active_tab().unwrap().search;
            assert!(s.list.is_none() && s.hit.is_none());
            assert!(!s.status.get(Lang::En).is_empty());
            run(&mut w, All, 0);
        }
    }
    #[test]
    fn search_and_view_failures_survive_invalidation_once() {
        let tmp = Temp::new();
        let mut w = Workspace::default();
        let c = egui::Context::default();
        open(&mut w, tmp.file("sample.bin", &[1]), Default::default(), &c);
        let q = w.query(bineditor_tool_core::SearchRequest::All, 0).unwrap();
        let t = w.active_tab_mut().unwrap();
        let id = t.id;
        w.read_failed(
            id,
            msg!("讀取失敗 view-error", "Read failed view-error"),
            false,
        );
        let job = task(&c, "failed-search", |_| {
            Err(bineditor_tool_core::SearchFailure {
                error: Error::SourceCheck(std::io::Error::other("scan-error")),
                verification: None,
            })
        })
        .unwrap();
        w.searching = Some(search::Running { query: q, job });
        pump(&mut w, &c, |w| !w.busy());
        assert!(w.active_tab().unwrap().invalid);
        w.request_close(Close::Page(q.id));
        for l in [Lang::Zh, Lang::En] {
            let m = w.failure.as_ref().unwrap().get(l);
            for e in ["view-error", "scan-error"] {
                assert_eq!(m.matches(e).count(), 1);
            }
            assert_eq!(m.matches("sample.bin").count(), 2);
        }
    }

    #[test]
    fn unread_failures_survive_return_from_exit_until_presented() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(1, vec![1], AddressUnit::Byte, &c).unwrap();
        let (release, _) = w.hold_visible_read_for_test(&c);
        w.request_close(Close::Exit);
        w.record_failure("open failed".into());
        w.unseen_transfer_failure("read failed".into());
        w.unseen_transfer_failure("search failed".into());
        w.answer_close(None);
        w.status_presented(0..3);
        w.request_close(Close::Exit);
        assert_eq!(w.exit_failure, w.failure);
        w.answer_close(None);
        w.status_presented(0..usize::MAX);
        w.request_close(Close::Exit);
        assert!(w.exit_failure.is_none());
        w.answer_close(None);
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy());
    }

    #[test]
    #[ignore = "physical paged BIN above the editing limit"]
    fn search_rejects_completed_hit_after_failed_view_verification() {
        let tmp = Temp::new();
        let p = tmp.file("paged.bin", &[0, 0xaa]);
        fs::OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, p.clone(), Default::default(), &c);
        let t = w.active_tab_mut().unwrap();
        t.search.text = "aa".into();
        t.search.fixed = Some(ByteRange::new(0, 2).unwrap());
        let q = w
            .query(bineditor_tool_core::SearchRequest::Next(0), 0)
            .unwrap();
        w.submit_search(q, None, &c);
        let end = Instant::now() + Duration::from_secs(5);
        while !w.searching.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        let key = Demand {
            serial: w.next_id(),
            id: q.id,
            version: 0,
            range: ByteRange::new(0, 2).unwrap(),
            count: None,
            cursor: None,
        };
        let t = w.active_tab_mut().unwrap();
        let mut doc = t.doc.take().unwrap();
        // Model a primary short read accompanied by an independently failed final check.
        fs::write(p, []).unwrap();
        assert!(doc.read_range(key.range).is_err());
        assert!(doc.source_invalid());
        let job = task(&c, "failed-view", move |_| ReadResult {
            doc,
            result: Err(Error::IncompleteRead {
                expected: 1048576,
                actual: 0,
            }),
        })
        .unwrap();
        w.reading = Some(Reading { key, job });
        while !w.reading_finished_for_test() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        w.poll(&c);
        let t = w.active_tab().unwrap();
        assert!(t.invalid && t.search.hit.is_none());
        assert_eq!(t.position.selection.unwrap().cursor, 0);
        assert!(t.error.as_ref().unwrap().get(Lang::En).contains("1048576"));
    }

    #[test]
    #[ignore = "physical paged BIN above the editing limit"]
    fn search_page_conflict_retires_cached_and_pending_views() {
        use bineditor_tool_core::SearchRequest::*;
        let tmp = Temp::new();
        let path = tmp.file("paged.bin", &[0xaa; 129]);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, path, Default::default(), &c);
        let t = w.active_tab_mut().unwrap();
        t.search.text = "aa".into();
        t.search.fixed = Some(ByteRange::new(0, 129).unwrap());
        view(&mut w, &c, 12);
        assert_eq!(w.active_tab().unwrap().cell(128), Cell::Data(0xaa));
        let all = w.query(All, 0).unwrap();
        w.submit_search(all, None, &c);
        pump(&mut w, &c, |w| !w.busy());
        let (release, cancelled) = w.hold_visible_read_for_test(&c);
        assert!(
            w.query(
                Page {
                    start: 129,
                    reverse: false,
                    limit: 1
                },
                128
            )
            .is_none()
        );
        let page = w
            .query(
                Page {
                    start: 128,
                    reverse: false,
                    limit: 1,
                },
                128,
            )
            .unwrap();
        w.submit_search(page, None, &c);
        inject_batch(&mut w, &c, vec![]);
        let next = w.query(Next(0), 0).unwrap();
        w.submit_search(next, None, &c);
        pump(&mut w, &c, |w| !w.searching());
        assert!(cancelled() && w.queued.is_none());
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy());
        let t = w.active_tab().unwrap();
        assert!(t.invalid && t.search.list.is_none() && t.search.hit.is_none());
        assert_eq!(t.cell(128), Cell::Unavailable);
        assert_eq!(t.status_cell(128), Cell::Unavailable);
        assert!(w.query(All, 0).is_none());
    }

    fn data(t: &Tab) -> Vec<u8> {
        (t.position.bounds.start()..t.position.bounds.end())
            .map(|b| match t.cell(b) {
                Cell::Data(v) => v,
                c => panic!("unexpected cell {c:?}"),
            })
            .collect()
    }
    fn preview_wait(
        w: &mut Workspace,
        ctx: &egui::Context,
        target: EditTarget,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
    ) -> EditPreview {
        match w
            .request_preview(target, start, pattern.to_vec(), len, mode, ctx)
            .unwrap()
        {
            PreviewResult::Ready(p) => p,
            PreviewResult::Pending(serial) => {
                pump(w, ctx, |w| !w.editing());
                w.take_preview(serial).unwrap().unwrap()
            }
        }
    }

    fn resize_preview(w: &mut Workspace, _c: &egui::Context, request: EditRequest) -> EditPreview {
        let target = w.edit_target().unwrap();
        w.resize_preview(target, request).unwrap()
    }
    fn resize(w: &mut Workspace, c: &egui::Context, request: EditRequest) {
        let target = w.edit_target().unwrap();
        let p = resize_preview(w, c, request);
        w.submit_resize(target, &p, request, c).unwrap();
    }
    #[test]
    fn phase3c_resize_placement_clear_replay_and_retry() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let source = tmp.file("3c.bin", &[0, 1, 2, 3, 4]);
        let mut w = Workspace::default();
        open(&mut w, source.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        let t = w.active_tab_mut().unwrap();
        t.position.unit = AddressUnit::FourBytes;
        t.position.choose_selection(
            Selection {
                anchor: 3,
                cursor: 1,
            },
            1,
        );
        t.mode = EditMode::Insert;
        let target = w.edit_target().unwrap();
        let del = EditRequest::Delete(ByteRange::new(1, 4).unwrap());
        let p = resize_preview(&mut w, &c, del);
        assert_eq!(p.before_first, [1, 2, 3]);
        assert_eq!(p.moved_bytes, 1);
        assert_eq!(w.edit_target(), Some(target));
        w.active_tab_mut().unwrap().position.unit = AddressUnit::Byte;
        assert!(matches!(
            w.submit_resize(target, &p, del, &c),
            Err(Error::StaleEdit)
        ));
        assert!(matches!(w.retry_target(target), Err(Error::StaleEdit)));
        w.active_tab_mut().unwrap().position.unit = AddressUnit::FourBytes;
        w.submit_resize(target, &p, del, &c).unwrap();
        assert_eq!(data(w.active_tab().unwrap()), [0, 4]);
        assert_eq!(
            w.active_tab().unwrap().position.selection,
            Some(Selection::single(1))
        );
        assert_eq!(
            w.history_summary().next_undo_operation,
            Some(EditOperation::Delete)
        );
        w.history_move_with_context(false, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 2, 3, 4]);
        assert_eq!(
            w.active_tab().unwrap().position.selection.unwrap().range(),
            ByteRange::new(1, 4).unwrap()
        );
        assert!(!w.active_tab().unwrap().modified());
        w.history_move_with_context(true, &c);
        assert_eq!(
            w.active_tab().unwrap().position.selection,
            Some(Selection::single(1))
        );
        w.history_move_with_context(false, &c);
        let h = w.history_summary();
        let target = w.edit_target().unwrap();
        resize(
            &mut w,
            &c,
            EditRequest::Expand {
                target: 5,
                fill: 0xff,
            },
        );
        assert_eq!(w.edit_target(), Some(target));
        assert_eq!(w.history_summary(), h);
        resize(
            &mut w,
            &c,
            EditRequest::Expand {
                target: 7,
                fill: 0xff,
            },
        );
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 2, 3, 4, 0xff, 0xff]);
        assert_eq!(
            w.active_tab().unwrap().position.selection.unwrap().range(),
            ByteRange::new(5, 7).unwrap()
        );
        resize(&mut w, &c, EditRequest::Crop { target: 3 });
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 2]);
        assert_eq!(
            w.active_tab().unwrap().position.selection,
            Some(Selection::single(2))
        );
        resize(&mut w, &c, EditRequest::Crop { target: 0 });
        let t = w.active_tab().unwrap();
        assert_eq!(t.id, a);
        assert_eq!(t.position.selection, None);
        assert_eq!(t.defined, 0);
        assert_eq!(t.mode, EditMode::Insert);
        assert_eq!(t.position.unit, AddressUnit::FourBytes);
        assert!(t.modified() && t.editable());
        w.history_move_with_context(false, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 2]);
        w.history_move_with_context(true, &c);
        assert_eq!(w.active_tab().unwrap().position.selection, None);
        resize(
            &mut w,
            &c,
            EditRequest::Expand {
                target: 2,
                fill: 0xaa,
            },
        );
        assert_eq!(data(w.active_tab().unwrap()), [0xaa; 2]);
        w.history_move_with_context(false, &c);
        assert_eq!(w.active_tab().unwrap().position.selection, None);
        assert_eq!(fs::read(source).unwrap(), [0, 1, 2, 3, 4]);
    }

    #[test]
    fn same_name_edit_failure_keeps_the_background_target() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let temp = Temp::new();
        fs::create_dir(temp.0.join("other")).unwrap();
        let a = temp.file("same.bin", &[1; 270_000]);
        let b = temp.file("other/same.bin", b"B");
        open(&mut w, b, OpenOptions::default(), &c);
        let other = w.active.unwrap();
        open(&mut w, a.clone(), OpenOptions::default(), &c);
        let release = hold_resize_edit(&mut w, &c, EditRequest::Crop { target: 0 }, true);
        w.switch(other);
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        for lang in [Lang::Zh, Lang::En] {
            assert!(
                w.failure
                    .as_ref()
                    .unwrap()
                    .get(lang)
                    .contains(a.to_string_lossy().as_ref())
            );
        }
        assert_eq!(w.active, Some(other));
        assert_eq!(data(w.active_tab().unwrap()), b"B");
    }

    #[test]
    fn phase3c_background_resize_cancel_failure_and_cross_tab() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(270_000, vec![0x44], AddressUnit::Byte, &c)
            .unwrap();
        pump(&mut w, &c, |w| !w.editing());
        w.take_edit_completion().unwrap().unwrap();
        let a = w.active.unwrap();
        w.new_bin(4, vec![0x11], AddressUnit::Byte, &c).unwrap();
        let b = w.active.unwrap();
        for fail in [false, true] {
            w.switch(a);
            let target = w.edit_target().unwrap();
            let req = EditRequest::Crop { target: 0 };
            let start = w.history_summary();
            let release = hold_resize_edit(&mut w, &c, req, fail);
            let serial = w.dialog_work_serial().unwrap();
            w.switch(b);
            w.active_tab_mut().unwrap().position.choose(0, false, 1);
            assert!(w.type_byte(0, if fail { 0x33 } else { 0x22 }, 0, &c));
            release.send(()).unwrap();
            wait_for_edit_finished(&w);
            w.cancel_dialog_work(serial);
            w.poll(&c);
            let err = w.take_edit_completion().unwrap().unwrap_err();
            assert!(
                err.get(Lang::En)
                    .contains(if fail { "allocate" } else { "cancelled" }),
                "{err:?}"
            );
            assert_eq!(w.active, Some(b));
            assert!(w.retry_target(target).is_ok());
            let h = w.history_summary();
            assert_eq!((h.undo, h.redo), (start.undo, start.redo));
            assert_eq!(w.active_tab().unwrap().position.bounds.len(), 270_000);
            assert_eq!(w.active_tab().unwrap().content_version(), target.version);
        }
        // Production submit uses genuine background preparation/reap.
        resize(&mut w, &c, EditRequest::Crop { target: 0 });
        assert!(w.editing());
        w.switch(b);
        pump(&mut w, &c, |w| !w.editing());
        w.take_edit_completion().unwrap().unwrap();
        assert_eq!(w.active, Some(b));
        assert_eq!(data(w.active_tab().unwrap()), [0x33, 0x11, 0x11, 0x11]);
        w.switch(a);
        assert_eq!(w.active_tab().unwrap().position.selection, None);
        w.history_move_with_context(false, &c);
        assert!(w.editing());
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.active_tab().unwrap().position.bounds.len(), 270_000);
        assert_eq!(w.active_tab().unwrap().cell(269_999), Cell::Data(0x44));
    }

    #[test]
    fn phase3c_delayed_resize_recomputes_global_eviction_after_other_tab_undo() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(4, vec![0x11], AddressUnit::Byte, &c).unwrap();
        let b = w.active.unwrap();
        assert!(w.type_byte(0, 0x22, 0, &c));
        w.new_bin(270_000, vec![0x44], AddressUnit::Byte, &c)
            .unwrap();
        pump(&mut w, &c, |w| !w.editing());
        w.take_edit_completion().unwrap().unwrap();
        let a = w.active.unwrap();
        for i in 0..199 {
            w.break_group();
            w.active_tab_mut().unwrap().position.choose(0, false, 1);
            assert!(w.type_byte(0, if i % 2 == 0 { 0x55 } else { 0x66 }, i, &c));
        }
        let a_target = w.edit_target().unwrap();
        let initial = w.history_summary();
        assert_eq!((initial.undo, initial.steps), (199, 200));
        let request = EditRequest::Crop { target: 0 };
        for (index, fail, cancel) in [(0, false, true), (1, true, false), (2, false, false)] {
            w.switch(a);
            let release = hold_resize_edit(&mut w, &c, request, fail);
            let serial = w.dialog_work_serial().unwrap();
            w.switch(b);
            if index == 0 {
                w.history_move_with_context(false, &c);
            }
            assert_eq!(
                (
                    w.history_summary().undo,
                    w.history_summary().redo,
                    w.history_summary().steps
                ),
                (0, 1, 200)
            );
            assert_eq!(data(w.active_tab().unwrap()), [0x11; 4]);
            release.send(()).unwrap();
            wait_for_edit_finished(&w);
            if cancel {
                w.cancel_dialog_work(serial);
            }
            w.poll(&c);
            let result = w.take_edit_completion().unwrap();
            assert_eq!(w.active, Some(b));
            assert_eq!(
                (
                    w.history_summary().undo,
                    w.history_summary().redo,
                    w.history_summary().steps
                ),
                (0, 1, 200)
            );
            if cancel || fail {
                assert!(result.is_err());
                w.switch(a);
                assert_eq!(w.edit_target(), Some(a_target));
                assert_eq!(w.history_summary().undo, 199);
                assert_eq!(w.history_summary().bytes, initial.bytes);
                assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0x55));
            } else {
                result.unwrap();
            }
        }
        // B's originally oldest operation moved to the most recent redo
        // entry while A prepared. A1, not B1, must be evicted.
        w.history_move_with_context(true, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0x22, 0x11, 0x11, 0x11]);
        assert_eq!(w.history_summary().steps, 200);
        w.switch(a);
        assert_eq!(w.history_summary().undo, 199);
        assert_eq!(w.active_tab().unwrap().position.selection, None);
        w.history_move_with_context(false, &c);
        pump(&mut w, &c, |w| !w.editing());
        for _ in 0..198 {
            w.history_move_with_context(false, &c);
        }
        assert_eq!(w.history_summary().undo, 0);
        assert_eq!(w.active_tab().unwrap().position.bounds.len(), 270_000);
        assert_eq!(
            w.active_tab().unwrap().cell(0),
            Cell::Data(0x55),
            "A1 is evicted, not B1"
        );
    }

    fn long_3c_pump(w: &mut Workspace, c: &egui::Context, done: impl Fn(&Workspace) -> bool) {
        let start = Instant::now();
        while !done(w) {
            w.poll(c);
            assert!(
                start.elapsed() < Duration::from_secs(180),
                "large worker not reaped"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }
    fn large_3c_source(tmp: &Temp, n: u64, alternating: bool) -> PathBuf {
        use std::io::Write;
        let path = tmp.0.join("large.bin");
        let chunk: Vec<u8> = (0..1_048_576)
            .map(|i| if alternating && i % 2 == 0 { 0 } else { 0xff })
            .collect();
        let mut f = fs::File::create(&path).unwrap();
        for _ in 0..n / (chunk.len() as u64) {
            f.write_all(&chunk).unwrap();
        }
        assert_eq!(f.metadata().unwrap().len(), n);
        path
    }
    fn verify_large_3c_data(w: &mut Workspace, n: u64, value: impl Fn(u64) -> u8) {
        let t = w.active_tab_mut().unwrap();
        assert_eq!(t.position.bounds.len(), n);
        assert_eq!(t.defined, n);
        let d = t.doc.as_mut().unwrap();
        for p in (0..n).step_by(1_048_576) {
            let range = ByteRange::new(p, (p + 1_048_576).min(n)).unwrap();
            let got = d.read_range(range).unwrap();
            assert_eq!(got.len(), 1);
            let Fragment::Data { start, bytes } = &got[0] else {
                panic!("editable BIN returned a gap");
            };
            assert_eq!(*start, p);
            assert_eq!(bytes.len() as u64, range.len());
            for (i, b) in bytes.iter().enumerate() {
                assert_eq!(*b, value(p + i as u64), "byte {}", p + i as u64);
            }
        }
    }
    fn verify_large_3c_source(path: &std::path::Path, n: u64, value: impl Fn(u64) -> u8) {
        use std::io::Read;
        let mut f = fs::File::open(path).unwrap();
        assert_eq!(f.metadata().unwrap().len(), n);
        let mut chunk = vec![0; 1_048_576];
        for p in (0..n).step_by(chunk.len()) {
            f.read_exact(&mut chunk).unwrap();
            for (i, b) in chunk.iter().enumerate() {
                assert_eq!(*b, value(p + i as u64));
            }
        }
        assert_eq!(f.read(&mut chunk).unwrap(), 0);
    }
    fn large_3c_dispatch(
        w: &mut Workspace,
        c: &egui::Context,
        label: &str,
        req: Option<EditRequest>,
        redo: bool,
        b: DocumentId,
    ) {
        let a = w.active.unwrap();
        let began = Instant::now();
        if let Some(req) = req {
            resize(w, c, req);
        } else {
            w.history_move_with_context(redo, c);
        }
        let dispatch = began.elapsed();
        let background = w.editing();
        let mut other_ms = 0.;
        if background {
            let tick = Instant::now();
            w.switch(b);
            w.active_tab_mut().unwrap().position.choose(0, false, 1);
            assert!(w.type_byte(0, 0x77, 0, c));
            assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0x77));
            other_ms = tick.elapsed().as_secs_f64() * 1000.;
        }
        long_3c_pump(w, c, |w| !w.editing());
        if let Some(r) = w.take_edit_completion() {
            r.unwrap();
        }
        if background {
            assert_eq!(w.active, Some(b));
            w.switch(a);
        }
        assert!(w.failure.is_none(), "{:?}", w.failure);
        let t = w.active_tab().unwrap();
        let m = t.doc.as_ref().unwrap().memory_usage();
        let h = w.history_summary();
        let peak = fs::read_to_string("/proc/self/status").ok().and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .map(str::to_owned)
        });
        println!(
            "{label} bg={background} dispatch_ms={:.3} total_ms={:.3} other_tab_ms={other_ms:.3} memory={m:?} history={h:?} peak={peak:?}",
            dispatch.as_secs_f64() * 1000.,
            began.elapsed().as_secs_f64() * 1000.
        );
    }
    #[test]
    #[ignore = "manual 240 MiB actual Workspace remove/replay"]
    fn phase3c_actual_large_front_and_tail_delete() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let n = 240 * 1024 * 1024;
        let src = large_3c_source(&tmp, n, true);
        let mut w = Workspace::default();
        w.launch_open(OpenRequest::new(src.clone(), OpenOptions::default()), &c);
        long_3c_pump(&mut w, &c, |w| !w.opening());
        let a = w.active.unwrap();
        w.new_bin(4, vec![0x22], AddressUnit::Byte, &c).unwrap();
        let b = w.active.unwrap();
        w.switch(a);
        let orig = |i: u64| if i % 2 == 0 { 0 } else { 0xff };
        let del = EditRequest::Delete(ByteRange::new(0, 1).unwrap());
        let target = w.edit_target().unwrap();
        let history = w.history_summary();
        resize(&mut w, &c, del);
        let work = w.edit_work.as_ref().unwrap();
        let started = Instant::now();
        while !work.job.finished()
            && work
                .job
                .signal
                .progress
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|p| p.processed == 0)
        {
            assert!(started.elapsed() < Duration::from_secs(180));
            thread::yield_now();
        }
        let progress = *work.job.signal.progress.lock().unwrap();
        let serial = w.dialog_work_serial().unwrap();
        let cancel = Instant::now();
        w.cancel_dialog_work(serial);
        long_3c_pump(&mut w, &c, |w| !w.editing());
        assert!(
            w.take_edit_completion()
                .unwrap()
                .unwrap_err()
                .get(Lang::En)
                .contains("cancelled")
        );
        assert_eq!(w.edit_target(), Some(target));
        assert_eq!(w.history_summary(), history);
        assert!(!w.active_tab().unwrap().modified());
        println!(
            "front-delete cancel progress={progress:?} reap_ms={:.3}",
            cancel.elapsed().as_secs_f64() * 1000.
        );
        large_3c_dispatch(&mut w, &c, "front-delete", Some(del), false, b);
        verify_large_3c_data(&mut w, n - 1, |i| orig(i + 1));
        assert_eq!(
            w.active_tab()
                .unwrap()
                .doc
                .as_ref()
                .unwrap()
                .memory_usage()
                .original_blocks,
            61_440
        );
        // Exactly one byte payload, not a stored copy of moved tail.
        assert!(w.history_summary().bytes < 1024);
        large_3c_dispatch(&mut w, &c, "front-undo", None, false, b);
        verify_large_3c_data(&mut w, n, orig);
        assert!(!w.active_tab().unwrap().modified());
        large_3c_dispatch(&mut w, &c, "front-redo", None, true, b);
        verify_large_3c_data(&mut w, n - 1, |i| orig(i + 1));
        large_3c_dispatch(&mut w, &c, "front-undo-again", None, false, b);
        let tail = EditRequest::Delete(ByteRange::new(n - 1, n).unwrap());
        large_3c_dispatch(&mut w, &c, "tail-delete", Some(tail), false, b);
        verify_large_3c_data(&mut w, n - 1, orig);
        assert_eq!(
            w.active_tab()
                .unwrap()
                .doc
                .as_ref()
                .unwrap()
                .memory_usage()
                .original_blocks,
            1
        );
        verify_large_3c_source(&src, n, orig);
    }
    #[test]
    #[ignore = "manual 256 MiB actual Workspace clear/replay"]
    fn phase3c_actual_large_clear_and_replay() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let n = 256 * 1024 * 1024;
        let src = large_3c_source(&tmp, n, false);
        let mut w = Workspace::default();
        w.launch_open(OpenRequest::new(src.clone(), OpenOptions::default()), &c);
        long_3c_pump(&mut w, &c, |w| !w.opening());
        let a = w.active.unwrap();
        w.new_bin(4, vec![0x22], AddressUnit::Byte, &c).unwrap();
        let b = w.active.unwrap();
        w.switch(a);
        let target = w.edit_target().unwrap();
        assert!(
            w.resize_preview(
                target,
                EditRequest::Expand {
                    target: n + 1,
                    fill: 0xff
                }
            )
            .is_err()
        );
        assert_eq!(w.edit_target(), Some(target));
        w.active_tab_mut().unwrap().position.choose(n - 1, false, 1);
        w.toggle_mode();
        assert!(!w.type_byte(n - 1, 0xaa, 0, &c));
        assert_eq!(w.active_tab().unwrap().position.bounds.len(), n);
        assert_eq!(w.active_tab().unwrap().cell(n - 1), Cell::Data(0xff));
        assert_eq!(w.history_summary().steps, 0);
        w.failure
            .take()
            .expect("over-limit insertion error retained");
        w.toggle_mode();
        assert!(w.type_byte(n - 1, 0xaa, 0, &c));
        assert_eq!(w.active_tab().unwrap().cell(n - 1), Cell::Data(0xaa));
        w.history_move_with_context(false, &c);
        assert!(!w.active_tab().unwrap().modified());
        resize(&mut w, &c, EditRequest::Crop { target: n - 1 });
        resize(
            &mut w,
            &c,
            EditRequest::Expand {
                target: n,
                fill: 0xff,
            },
        );
        assert!(!w.editing());
        assert!(!w.active_tab().unwrap().modified());
        assert_eq!(w.active_tab().unwrap().position.bounds.len(), n);
        println!("at 256MiB: growth refused, last overwrite/replay and crop/expand passed");
        large_3c_dispatch(
            &mut w,
            &c,
            "clear",
            Some(EditRequest::Crop { target: 0 }),
            false,
            b,
        );
        let t = w.active_tab().unwrap();
        assert_eq!(t.position.selection, None);
        assert_eq!(
            t.doc.as_ref().unwrap().memory_usage().original_blocks,
            65_536
        );
        assert!(t.modified());
        large_3c_dispatch(&mut w, &c, "clear-undo", None, false, b);
        verify_large_3c_data(&mut w, n, |_| 0xff);
        assert_eq!(
            w.active_tab()
                .unwrap()
                .doc
                .as_ref()
                .unwrap()
                .memory_usage()
                .original_blocks,
            0
        );
        assert!(!w.active_tab().unwrap().modified());
        large_3c_dispatch(&mut w, &c, "clear-redo", None, true, b);
        for i in 1..=4 {
            let started = Instant::now();
            resize(
                &mut w,
                &c,
                EditRequest::Expand {
                    target: i,
                    fill: 0xff,
                },
            );
            assert!(
                !w.editing(),
                "small expansion after clear unexpectedly started large work"
            );
            assert_eq!(data(w.active_tab().unwrap()), vec![0xff; i as usize]);
            w.history_move_with_context(false, &c);
            assert!(!w.editing());
            w.history_move_with_context(true, &c);
            assert!(!w.editing());
            println!(
                "small-refill-replay {i} total_ms={:.3}",
                started.elapsed().as_secs_f64() * 1000.
            );
        }
        verify_large_3c_source(&src, n, |_| 0xff);
    }

    #[test]
    #[ignore = "manual real 240 MiB Workspace timing"]
    fn phase3b_tail_work_benchmark() {
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let n = 240 * 1024 * 1024;
        let started = Instant::now();
        w.new_bin(n, vec![0x44], AddressUnit::Byte, &ctx).unwrap();
        while w.editing() {
            w.poll(&ctx);
            assert!(started.elapsed() < Duration::from_secs(90));
            thread::sleep(Duration::from_millis(1));
        }
        w.take_edit_completion().unwrap().unwrap();
        let a = w.active.unwrap();
        w.new_bin(8, vec![0x22], AddressUnit::Byte, &ctx).unwrap();
        let b = w.active.unwrap();
        w.switch(a);
        w.toggle_mode();
        for i in 0..4 {
            for step in ["insert", "undo", "redo"] {
                let old_len = w.active_tab().unwrap().position.bounds.len();
                let old_cap = w
                    .active_tab()
                    .unwrap()
                    .doc
                    .as_ref()
                    .unwrap()
                    .data_capacity();
                let start = if i % 2 == 0 { old_len } else { old_len - 3 };
                let begin = Instant::now();
                match step {
                    "insert" if i % 2 == 0 => {
                        let target = w.edit_target().unwrap();
                        let p = w
                            .preview(target, start, &[0xab], 1, EditMode::Insert)
                            .unwrap();
                        w.submit(target, &p, vec![0xab], &ctx).unwrap();
                    }
                    "insert" => {
                        w.active_tab_mut().unwrap().position.choose(start, false, 1);
                        assert!(w.type_byte(start, 0xab, i * 1000, &ctx));
                    }
                    "undo" => w.history_move_with_context(false, &ctx),
                    "redo" => w.history_move_with_context(true, &ctx),
                    _ => unreachable!(),
                }
                let dispatch_ms = begin.elapsed().as_secs_f64() * 1000.;
                let background = w.editing();
                let other_ms = if background {
                    let other = Instant::now();
                    w.switch(b);
                    assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0x22));
                    w.active_tab_mut().unwrap().position.choose(1, false, 1);
                    assert!(w.type_byte(1, 0x77 + i as u8, i * 1000, &ctx));
                    assert_eq!(w.active_tab().unwrap().cell(1), Cell::Data(0x77 + i as u8));
                    w.switch(a);
                    other.elapsed().as_secs_f64() * 1000.
                } else {
                    0.
                };
                while w.editing() {
                    w.poll(&ctx);
                    assert!(begin.elapsed() < Duration::from_secs(90));
                    thread::sleep(Duration::from_millis(1));
                }
                if let Some(result) = w.take_edit_completion() {
                    result.unwrap();
                }
                assert!(w.failure.is_none(), "{:?}", w.failure);
                let t = w.active_tab().unwrap();
                let len = t.position.bounds.len();
                let cap = t.doc.as_ref().unwrap().data_capacity();
                assert_eq!(
                    len,
                    if step == "undo" {
                        old_len - 1
                    } else {
                        old_len + 1
                    }
                );
                println!(
                    "i={i} {step}: len {old_len}->{len}; cap {old_cap}->{cap}; bg={background}; dispatch_ms={dispatch_ms:.3}; other_tab_ms={other_ms:.3}; total_ms={:.3}; rebuilt_data_bytes={}",
                    begin.elapsed().as_secs_f64() * 1000.,
                    if background { len } else { 0 }
                );
            }
        }
        assert_eq!(w.active_tab().unwrap().position.bounds.len(), n + 4);
    }

    #[test]
    fn phase3b_dialog_cancel_serial_does_not_cancel_next_work() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(4, vec![0x20], AddressUnit::Byte, &c).unwrap();
        let first = hold_dialog_edit(&mut w, &c, false);
        let first_id = w.dialog_work_serial().unwrap();
        first.send(()).unwrap();
        wait_for_edit_finished(&w);
        w.cancel_dialog_work(first_id);
        w.poll(&c);
        assert!(matches!(w.take_edit_completion(), Some(Err(_))));
        assert_eq!(w.dialog_work_serial(), None);
        assert_eq!(data(w.active_tab().unwrap()), [0x20; 4]);

        let second = hold_dialog_edit(&mut w, &c, false);
        let second_id = w.dialog_work_serial().unwrap();
        assert_ne!(first_id, second_id);
        w.cancel_dialog_work(first_id);
        second.send(()).unwrap();
        wait_for_edit_finished(&w);
        w.poll(&c);
        assert!(matches!(w.take_edit_completion(), Some(Ok(()))));
        assert_eq!(data(w.active_tab().unwrap()), [0xaa; 4]);
    }

    #[test]
    fn phase3b_retry_target_switches_only_exact_original() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let a_path = tmp.file("retry.bin", &[0, 1, 2, 3]);
        let mut w = Workspace::default();
        open(&mut w, a_path.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        w.active_tab_mut().unwrap().position.choose(1, false, 1);
        let target = w.edit_target().unwrap();
        w.new_bin(4, vec![0x20], AddressUnit::Byte, &c).unwrap();
        let b = w.active.unwrap();
        assert!(w.type_byte(0, 0x99, 0, &c));
        let b_version = w.active_tab().unwrap().version;
        assert!(w.retry_target(target).is_ok());
        assert_eq!(w.active, Some(a));
        assert_eq!(w.edit_target(), Some(target));
        w.switch(b);
        assert_eq!(w.active_tab().unwrap().version, b_version);
        assert_eq!(data(w.active_tab().unwrap()), [0x99, 0x20, 0x20, 0x20]);

        // Same document, changed selection/version: never redirect or submit.
        w.switch(a);
        w.active_tab_mut().unwrap().position.choose(2, false, 1);
        w.switch(b);
        assert!(matches!(w.retry_target(target), Err(Error::StaleEdit)));
        assert_eq!(w.active, Some(b));
        w.switch(a);
        w.active_tab_mut().unwrap().position.choose(1, false, 1);
        assert!(w.type_byte(1, 0x44, 0, &c));
        w.active_tab_mut().unwrap().position.choose(1, false, 1);
        w.switch(b);
        assert!(matches!(w.retry_target(target), Err(Error::StaleEdit)));
        assert_eq!(w.active, Some(b));

        w.request_close(Close::Page(a));
        w.answer_discard(true);
        open(&mut w, a_path, OpenOptions::default(), &c);
        assert_ne!(w.active, Some(a));
        w.switch(b);
        assert!(matches!(w.retry_target(target), Err(Error::StaleEdit)));
        assert_eq!(w.active, Some(b));
        assert_eq!(data(w.active_tab().unwrap()), [0x99, 0x20, 0x20, 0x20]);
    }

    #[test]
    fn phase3b_unnamed_modes_insert_and_batch_selection_roundtrip() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        w.new_bin(5, vec![0x20], AddressUnit::Byte, &c).unwrap();
        let unnamed = w.active.unwrap();
        assert_eq!(data(w.active_tab().unwrap()), [0x20; 5]);
        assert!(w.active_tab().unwrap().path.is_none());
        assert!(w.active_tab().unwrap().source.is_none());
        assert!(w.active_tab().unwrap().modified());
        assert!((0..5).all(|b| !w.active_tab().unwrap().modified_at(b)));
        assert_eq!(w.history_summary().steps, 0);
        w.new_bin(5, vec![0xff, 3], AddressUnit::FourBytes, &c)
            .unwrap();
        assert_eq!(data(w.active_tab().unwrap()), [0xff, 3, 0xff, 3, 0xff]);
        assert_ne!(w.active.unwrap(), unnamed);
        assert_ne!(
            w.active_tab().unwrap().name().get(Lang::En),
            w.tabs[0].name().get(Lang::En)
        );
        open(
            &mut w,
            tmp.file("a.otp", &[0, 1, 2, 3]),
            OpenOptions {
                format: FormatChoice::Explicit(Format::Binary),
                read_only: false,
            },
            &c,
        );
        let a = w.active.unwrap();
        assert!(w.toggle_mode());
        w.active_tab_mut().unwrap().position.choose(2, false, 1);
        assert!(w.type_byte(2, 0xff, 0, &c));
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 0xff, 2, 3]);
        assert_eq!(
            w.active_tab().unwrap().position.selection.unwrap().cursor,
            3
        );
        assert_eq!(
            (0..5)
                .filter(|b| w.active_tab().unwrap().modified_at(*b))
                .collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
        w.switch(unnamed);
        assert_eq!(w.active_tab().unwrap().mode, EditMode::Overwrite);
        w.switch(a);
        assert_eq!(w.active_tab().unwrap().mode, EditMode::Insert);
        w.history_move_with_context(false, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 2, 3]);
        w.history_move_with_context(true, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 0xff, 2, 3]);

        // A reverse selection follows its original data after an insertion.
        w.active_tab_mut().unwrap().position.choose_selection(
            Selection {
                anchor: 3,
                cursor: 1,
            },
            1,
        );
        let target = w.edit_target().unwrap();
        let p = preview_wait(&mut w, &c, target, 1, &[0xaa, 0xbb], 2, EditMode::Insert);
        w.submit(target, &p, vec![0xaa, 0xbb], &c).unwrap();
        assert_eq!(
            data(w.active_tab().unwrap()),
            [0, 0xaa, 0xbb, 1, 0xff, 2, 3]
        );
        assert_eq!(
            w.active_tab().unwrap().position.selection,
            Some(Selection {
                anchor: 5,
                cursor: 3
            })
        );
        w.history_move_with_context(false, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0, 1, 0xff, 2, 3]);
        w.history_move_with_context(true, &c);
        assert_eq!(
            data(w.active_tab().unwrap()),
            [0, 0xaa, 0xbb, 1, 0xff, 2, 3]
        );

        // New documents remain unsaved even at their baseline.
        w.switch(unnamed);
        assert!(w.type_byte(0, 0x77, 0, &c));
        w.history_move_with_context(false, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0x20; 5]);
        w.request_close(Close::Page(unnamed));
        assert!(w.discard_prompt.is_some());
        w.answer_discard(false);
        assert!(w.tabs.iter().any(|t| t.id == unnamed));
        w.request_close(Close::Page(unnamed));
        w.answer_discard(true);
        assert!(!w.tabs.iter().any(|t| t.id == unnamed));
        assert_eq!(fs::read(tmp.0.join("a.otp")).unwrap(), [0, 1, 2, 3]);

        open(
            &mut w,
            tmp.file("tail.bin", &[0]),
            OpenOptions::default(),
            &c,
        );
        assert!(w.type_byte(0, 0xaa, 0, &c));
        assert!(w.active_tab().unwrap().tail_stop);
        assert!(w.toggle_mode() && w.toggle_mode());
        assert!(!w.type_byte(0, 0xbb, 0, &c));
        assert_eq!(data(w.active_tab().unwrap()), [0xaa]);
        assert!(w.toggle_mode());
        assert!(w.type_byte(0, 0xbb, 0, &c));
        assert_eq!(data(w.active_tab().unwrap()), [0xbb, 0xaa]);
    }

    #[test]
    fn phase3b_empty_append_preview_revalidation_and_no_change() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        let path = tmp.file("empty.bin", &[]);
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        assert!(w.active_tab().unwrap().position.selection.is_none());
        let target = w.edit_target().unwrap();
        assert!(
            w.preview(target, 0, &[0xff], 1, EditMode::Overwrite)
                .is_err()
        );
        let p = preview_wait(&mut w, &c, target, 0, &[0xff, 3], 5, EditMode::Insert);
        w.submit(target, &p, vec![0xff, 3], &c).unwrap();
        assert_eq!(data(w.active_tab().unwrap()), [0xff, 3, 0xff, 3, 0xff]);
        assert!((0..5).all(|b| w.active_tab().unwrap().modified_at(b)));
        w.history_move_with_context(false, &c);
        assert!(w.active_tab().unwrap().position.selection.is_none());
        assert!(!w.active_tab().unwrap().modified());
        w.history_move_with_context(true, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0xff, 3, 0xff, 3, 0xff]);
        let target = w.edit_target().unwrap();
        let p = preview_wait(&mut w, &c, target, 0, &[0xff, 3], 5, EditMode::Overwrite);
        let state = w.history_summary();
        w.submit(target, &p, vec![0xff, 3], &c).unwrap();
        assert_eq!(w.history_summary(), state);
        assert_eq!(w.active_tab().unwrap().version, target.version);
        // A same-length pattern change must reject the old confirmation.
        let p = preview_wait(&mut w, &c, target, 0, &[0xaa, 3], 5, EditMode::Overwrite);
        assert!(w.submit(target, &p, vec![0xbb, 3], &c).is_err());
        assert_eq!(w.history_summary(), state);
        assert_eq!(data(w.active_tab().unwrap()), [0xff, 3, 0xff, 3, 0xff]);
        assert_eq!(fs::read(&path).unwrap(), [0u8; 0]);
        let id = w.active.unwrap();
        w.request_close(Close::Page(id));
        w.answer_discard(true);
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        assert_ne!(w.active, Some(id));
        assert!(w.submit(target, &p, vec![0xaa, 3], &c).is_err());
        assert!(w.active_tab().unwrap().position.bounds.is_empty());
        assert_eq!(fs::read(path).unwrap(), [0u8; 0]);
    }

    // Gate a genuine preparation worker to make the picker/commit race exact.
    pub(crate) fn hold_actual_edit(
        ws: &mut Workspace,
        ctx: &egui::Context,
    ) -> (mpsc::Sender<()>, impl Fn() -> bool + use<>) {
        let target = ws.edit_target().unwrap();
        let t = ws.active_tab().unwrap();
        let snapshot = t.doc.as_ref().unwrap().edit_snapshot().unwrap();
        let id = t.core_id;
        let (release, wait) = mpsc::channel();
        ws.start_preparation(
            target,
            Placement::Batch(target.selection, EditMode::Overwrite),
            false,
            ctx,
            move |c| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                snapshot.prepare_pattern(
                    id,
                    target.version,
                    0,
                    &[0xaa],
                    target.len,
                    EditMode::Overwrite,
                    c,
                )
            },
        )
        .unwrap();
        let signal = ws.edit_work.as_ref().unwrap().job.signal.clone();
        (release, move || signal.cancelled())
    }

    pub(crate) fn hold_dialog_edit(
        ws: &mut Workspace,
        ctx: &egui::Context,
        fail: bool,
    ) -> mpsc::Sender<()> {
        let target = ws.edit_target().unwrap();
        let t = ws.active_tab().unwrap();
        let snapshot = t.doc.as_ref().unwrap().edit_snapshot().unwrap();
        let id = t.core_id;
        let (release, wait) = mpsc::channel();
        ws.start_preparation(
            target,
            Placement::Batch(target.selection, EditMode::Overwrite),
            true,
            ctx,
            move |c| {
                wait.recv().map_err(|_| Error::Cancelled)?;
                let prepared = snapshot.prepare_pattern(
                    id,
                    target.version,
                    0,
                    &[0xaa],
                    target.len,
                    EditMode::Overwrite,
                    c,
                )?;
                if fail {
                    return Err(Error::Allocation {
                        requested: target.len,
                    });
                }
                Ok(prepared)
            },
        )
        .unwrap();
        release
    }
    pub(crate) fn wait_for_edit_finished(ws: &Workspace) {
        let end = Instant::now() + Duration::from_secs(5);
        while !ws.edit_work.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < end, "edit worker not finished");
            std::thread::yield_now();
        }
    }

    pub(crate) fn hold_resize_edit(
        ws: &mut Workspace,
        ctx: &egui::Context,
        request: EditRequest,
        fail: bool,
    ) -> mpsc::Sender<()> {
        let target = ws.edit_target().unwrap();
        let t = ws.active_tab().unwrap();
        let snapshot = t.doc.as_ref().unwrap().edit_snapshot().unwrap();
        let id = t.core_id;
        let (release, wait) = mpsc::channel();
        ws.start_preparation(
            target,
            Placement::Resize(match request {
                EditRequest::Delete(_) => EditOperation::Delete,
                EditRequest::Crop { .. } => EditOperation::Crop,
                EditRequest::Expand { .. } => EditOperation::Expand,
            }),
            true,
            ctx,
            move |c| {
                wait.recv().map_err(|_| Error::Cancelled)?;
                let prepared = snapshot.prepare_resize(id, target.version, request, c)?;
                if fail {
                    return Err(Error::Allocation {
                        requested: target.len,
                    });
                }
                Ok(prepared)
            },
        )
        .unwrap();
        release
    }

    pub(crate) fn hold_actual_open(
        ws: &mut Workspace,
        path: PathBuf,
        ctx: &egui::Context,
    ) -> (mpsc::Sender<()>, impl Fn() -> bool + use<>) {
        let request = OpenRequest::new(path.clone(), OpenOptions::default());
        let doc = Document::open(&path, OpenOptions::default()).unwrap();
        let (release, wait) = mpsc::channel();
        let signal = Arc::new(Signal {
            id: operation_id(),
            since: Instant::now() - Duration::from_secs(1),
            progress: Mutex::new(None),
            shown: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        let job = task_with_signal(ctx, "controlled-open", signal, move |_| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            (request, OpenOutcome::Loaded(Box::new(doc)))
        })
        .unwrap();
        let signal = job.signal.clone();
        ws.opening = Some(Opening {
            job,
            epoch: ws.epoch,
            path,
        });
        (release, move || signal.cancelled())
    }

    #[test]
    fn cancelled_batch_returns_reader_and_hands_off_once_without_stealing_focus() {
        let dir = Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let original = vec![0; 270000];
        let path = dir.file("A.bin", &original);
        let b = dir.file("B.bin", &[7]);
        let c = dir.file("C.bin", &[16, 32, 48]);
        let opts = OpenOptions::default();
        open(&mut w, c.clone(), opts, &ctx);
        let cid = w.active.unwrap();
        open(
            &mut w,
            dir.file(
                "R.bin",
                &(0..8192).map(|i| (i % 251) as u8).collect::<Vec<_>>(),
            ),
            OpenOptions {
                read_only: true,
                ..opts
            },
            &ctx,
        );
        let r = w.active.unwrap();
        open(&mut w, path.clone(), opts, &ctx);
        let a = w.active.unwrap();
        assert!(w.overwrite(0, 1, 0));
        pump(&mut w, &ctx, |w| !w.busy());
        w.history_move_with_context(false, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        let before = w.edit_target().unwrap();
        let (release, cancelled) = hold_actual_edit(&mut w, &ctx);
        w.launch_open(OpenRequest::new(b.clone(), opts), &ctx);
        w.switch(r);
        let (reader, _) = w.hold_visible_read_for_test(&ctx);
        w.launch_open(OpenRequest::new(dir.file("D.bin", &[8]), opts), &ctx);
        assert_eq!(w.queued.as_ref().unwrap().path, b);
        for top in [500, 100, 100] {
            w.active_tab_mut().unwrap().position.top = top;
            w.demand_view(8, &ctx);
        }
        reader.send(()).unwrap();
        pump(&mut w, &ctx, |w| w.reading.is_none());
        view(&mut w, &ctx, 8);
        assert_eq!(w.active_tab().unwrap().cell(1600), Cell::Data(0x5e));
        w.switch(cid);
        w.active_tab_mut().unwrap().position.selection = Some(Selection::single(1));
        assert!(w.overwrite(1, 0xbb, 1));
        release.send(()).unwrap();
        wait_for_edit_finished(&w);
        assert!(!w.opening());
        w.cancel_edit_work();
        assert!(cancelled());
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        assert_eq!(w.active, Some(cid));
        assert_eq!(data(w.active_tab().unwrap()), [16, 187, 48]);
        assert_eq!(w.tabs.len(), 4);
        assert_eq!(w.tabs.last().unwrap().path.as_ref(), Some(&b));
        w.switch(a);
        assert_eq!(before, w.edit_target().unwrap());
        assert_eq!(data(w.active_tab().unwrap()), original);
        assert_eq!(w.history_summary().redo, 1);
        let (release, _) = hold_actual_edit(&mut w, &ctx);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(data(w.active_tab().unwrap()), vec![0xaa; 270000]);
        assert_eq!((w.history_summary().undo, w.history_summary().redo), (1, 0));
        w.history_move_with_context(false, &ctx);
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(data(w.active_tab().unwrap()), original);
        w.switch(cid);
        w.history_move_with_context(false, &ctx);
        assert_eq!(data(w.active_tab().unwrap()), [16, 32, 48]);
        assert_eq!(std::fs::read(c).unwrap(), [16, 32, 48]);
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
    #[test]
    fn phase3b_background_cancel_wait_and_other_tab_write() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        let a_path = tmp.file("a.bin", &vec![0; (SYNC_EDIT_BYTES + 1) as usize]);
        let b_path = tmp.file("b.bin", &[0, 1]);
        open(&mut w, a_path.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        let target = w.edit_target().unwrap();
        let pending = w
            .request_preview(
                target,
                0,
                vec![0xee],
                SYNC_EDIT_BYTES + 1,
                EditMode::Overwrite,
                &c,
            )
            .unwrap();
        let PreviewResult::Pending(serial) = pending else {
            panic!("long preview must use worker")
        };
        assert!(w.active_tab().unwrap().can_edit());
        assert!(!w.active_tab().unwrap().editable());
        w.cancel_preview(serial);
        pump(&mut w, &c, |w| !w.editing());
        assert!(matches!(
            w.take_preview(serial),
            Some(Err(Error::Cancelled))
        ));
        assert_eq!(w.active_tab().unwrap().version, 0);
        open(&mut w, b_path.clone(), OpenOptions::default(), &c);
        let b = w.active.unwrap();
        w.switch(a);
        let target = w.edit_target().unwrap();
        let stale = w
            .request_preview(
                target,
                0,
                vec![0xee],
                SYNC_EDIT_BYTES + 1,
                EditMode::Overwrite,
                &c,
            )
            .unwrap();
        let PreviewResult::Pending(stale_serial) = stale else {
            panic!("long preview worker")
        };
        pump(&mut w, &c, |w| !w.editing());
        w.switch(b);
        w.switch(a);
        assert!(matches!(
            w.take_preview(stale_serial),
            Some(Err(Error::StaleEdit))
        ));
        w.switch(a);
        // Equal lengths, equal first/last snippets and equal changed count
        // are insufficient to approve a different interior pattern.
        let target = w.edit_target().unwrap();
        let pattern = vec![0xaa; 100];
        let approved = preview_wait(&mut w, &c, target, 0, &pattern, 100, EditMode::Insert);
        let mut changed = pattern;
        changed[50] = 0xbb;
        w.submit(target, &approved, changed, &c).unwrap();
        w.launch_open(
            OpenRequest::new(tmp.file("failed-queued.bin", &[6]), OpenOptions::default()),
            &c,
        );
        pump(&mut w, &c, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Err(_))));
        pump(&mut w, &c, |w| !w.opening() && w.queued.is_none());
        assert_eq!(w.active, Some(a)); // failure/retry keeps the origin active
        assert_eq!(w.active_tab().unwrap().version, 0);
        assert_eq!(w.history_summary().steps, 0);
        let p = preview_wait(&mut w, &c, target, 0, &[0xaa], 1, EditMode::Insert);
        w.submit(target, &p, vec![0xaa], &c).unwrap();
        assert!(w.completion_pending());
        // A is still browsable from its immutable live content while preparing.
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0));
        assert!(!w.type_byte(0, 1, 0, &c));
        w.switch(b);
        assert!(w.type_byte(0, 0xbb, 0, &c));
        w.launch_open(
            OpenRequest::new(tmp.file("queued.bin", &[7]), OpenOptions::default()),
            &c,
        );
        assert!(w.queued.is_some());
        w.launch_open(
            OpenRequest::new(tmp.file("rejected.bin", &[8]), OpenOptions::default()),
            &c,
        );
        assert_eq!(w.queued.as_ref().unwrap().path, tmp.0.join("queued.bin"));
        w.request_close(Close::Page(a));
        assert_eq!(w.close_prompt, Some(Close::Page(a)));
        w.answer_close(Some(false));
        pump(&mut w, &c, |w| !w.editing() && w.discard_prompt.is_some());
        assert!(matches!(w.take_edit_completion(), Some(Ok(()))));
        assert_eq!(w.active, Some(b));
        let t = w.tabs.iter().find(|t| t.id == a).unwrap();
        assert_eq!(t.cell(0), Cell::Data(0xaa));
        assert_eq!(t.position.bounds.len(), SYNC_EDIT_BYTES + 2);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xbb));
        w.answer_discard(false);
        pump(&mut w, &c, |w| !w.opening() && w.queued.is_none());
        assert_eq!(w.tabs.len(), 4);
        assert_eq!(w.active, Some(b)); // queued open did not steal editing focus
        w.switch(a);
        let target = w.edit_target().unwrap();
        let p = preview_wait(&mut w, &c, target, 0, &[0xcc], 1, EditMode::Insert);
        let old_version = w.active_tab().unwrap().version;
        let old_history = w.history_summary();
        w.submit(target, &p, vec![0xcc], &c).unwrap();
        // Cancel even after the worker has prepared, but before UI commit.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !w.edit_work.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        w.request_close(Close::Page(a));
        w.answer_close(Some(true));
        pump(&mut w, &c, |w| !w.editing() && w.discard_prompt.is_some());
        assert!(matches!(w.take_edit_completion(), Some(Err(_))));
        w.answer_discard(false);
        assert_eq!(w.active_tab().unwrap().version, old_version);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xaa));
        assert_eq!(w.history_summary(), old_history);
        assert_eq!(
            fs::read(a_path).unwrap(),
            vec![0; (SYNC_EDIT_BYTES + 1) as usize]
        );
        assert_eq!(fs::read(b_path).unwrap(), [0, 1]);
    }

    #[test]
    fn phase3b_async_typing_group_and_stale_replay_after_other_tab_eviction() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        let a_path = tmp.file("a.bin", &vec![0; (SYNC_EDIT_BYTES + 1) as usize]);
        let b_path = tmp.file("b.bin", &[0]);
        open(&mut w, a_path.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        assert!(w.toggle_mode());
        assert!(w.type_byte(0, 0xaa, 0, &c));
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.history_summary().undo, 1);
        assert!(w.type_byte(1, 0xbb, 900, &c));
        // Equivalent to navigation/focus interruption while the second insertion
        // is prepared. It must not merge with the previous completed insertion.
        w.break_group();
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.history_summary().undo, 2);
        assert!(w.type_byte(2, 0xcc, 950, &c));
        pump(&mut w, &c, |w| !w.editing());
        assert!(w.type_byte(3, 0xdd, 1000, &c));
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.history_summary().undo, 3);
        assert_eq!(
            (0..4)
                .map(|b| w.active_tab().unwrap().cell(b))
                .collect::<Vec<_>>(),
            [
                Cell::Data(0xaa),
                Cell::Data(0xbb),
                Cell::Data(0xcc),
                Cell::Data(0xdd)
            ]
        );
        open(&mut w, b_path.clone(), OpenOptions::default(), &c);
        let b = w.active.unwrap();
        w.switch(a);
        let before = w.active_tab().unwrap().version;
        w.history_move_with_context(false, &c);
        assert!(w.editing());
        w.switch(b);
        // The prepared Undo's HistoryMove token points to the earliest old A
        // entry sequence after enough new B changes. Core must reject it if
        // its target was evicted or the slot reused before acceptance.
        for i in 0..=bineditor_tool_core::HISTORY_STEPS {
            w.break_group();
            w.active_tab_mut().unwrap().tail_stop = false;
            assert!(w.type_byte(0, (1 + i % 2) as u8, i as u64, &c));
        }
        pump(&mut w, &c, |w| !w.editing());
        assert!(
            w.failure
                .as_ref()
                .map(|m| m.get(Lang::En))
                .is_some_and(|s| s.contains("history") || s.contains("changed"))
        );
        assert_eq!(w.active, Some(b));
        w.switch(a);
        assert_eq!(w.active_tab().unwrap().version, before);
        assert_eq!(
            w.active_tab().unwrap().position.bounds.len(),
            SYNC_EDIT_BYTES + 5
        );
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xaa));
        assert_eq!(w.active_tab().unwrap().cell(3), Cell::Data(0xdd));
        assert_eq!(w.history_summary().undo, 0);
        assert_eq!(
            fs::read(a_path).unwrap(),
            vec![0; (SYNC_EDIT_BYTES + 1) as usize]
        );
        assert_eq!(fs::read(b_path).unwrap(), [0]);
    }

    #[test]
    fn phase3b_new_worker_cancel_progress_and_idle_activation() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(1, vec![0xff], AddressUnit::Byte, &c).unwrap();
        let old = w.active.unwrap();
        // Long creation validates without replacing the existing active tab.
        w.new_bin(
            SYNC_EDIT_BYTES + 1,
            vec![0x20, 3],
            AddressUnit::TwoBytes,
            &c,
        )
        .unwrap();
        assert!(w.completion_pending());
        assert_eq!(w.tabs.len(), 1);
        let since = w.edit_work.as_ref().unwrap().job.signal.since;
        assert!(w.progress_at(since + Duration::from_millis(299)).is_none());
        assert!(
            w.progress_at(since + Duration::from_millis(300))
                .unwrap()
                .editing
        );
        assert!(
            w.new_bin(SYNC_EDIT_BYTES + 1, vec![0x33], AddressUnit::Byte, &c)
                .is_err()
        );
        w.cancel_edit_work();
        assert!(w.progress().unwrap().cancelling);
        pump(&mut w, &c, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Err(_))));
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active, Some(old));
        assert_eq!(w.history_summary().steps, 0);
        // Retry succeeds. Cancel after the UI commit has no retroactive effect.
        w.new_bin(
            SYNC_EDIT_BYTES + 1,
            vec![0xaa, 0xbb],
            AddressUnit::TwoBytes,
            &c,
        )
        .unwrap();
        pump(&mut w, &c, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Ok(()))));
        w.cancel_edit_work();
        assert_eq!(w.tabs.len(), 2);
        assert_ne!(w.active, Some(old));
        assert!(w.active_tab().unwrap().path.is_none());
        assert_eq!(w.active_tab().unwrap().position.unit, AddressUnit::TwoBytes);
        assert_eq!(
            w.active_tab().unwrap().position.bounds.len(),
            SYNC_EDIT_BYTES + 1
        );
        assert_eq!(
            w.active_tab().unwrap().cell(SYNC_EDIT_BYTES),
            Cell::Data(0xaa)
        );
        assert!(w.active_tab().unwrap().modified());
        assert_eq!(w.history_summary().steps, 0);
    }

    #[test]
    fn duplicate_dirty_names_include_paths_and_eof_eviction_reports_both() {
        let ctx = egui::Context::default();
        let temp = Temp::new();
        for parent in ["left", "right"] {
            fs::create_dir(temp.0.join(parent)).unwrap();
            fs::write(temp.0.join(parent).join("same.bin"), [0]).unwrap();
        }
        let mut w = Workspace::default();
        // Construct parent paths portably.
        let a = temp.0.join("left").join("same.bin");
        let b = temp.0.join("right").join("same.bin");
        open(&mut w, a.clone(), OpenOptions::default(), &ctx);
        let a_id = w.active.unwrap();
        assert!(w.overwrite(0, 1, 0));
        open(&mut w, b.clone(), OpenOptions::default(), &ctx);
        assert_eq!(
            w.dirty_names(Close::Page(a_id)),
            vec![Message::from(a.display().to_string())]
        );
        assert!(w.overwrite(0, 2, 0));
        let names = w.dirty_names(Close::All);
        assert_eq!(
            names,
            vec![
                Message::from(a.display().to_string()),
                Message::from(b.display().to_string())
            ]
        );
        assert_eq!(w.dirty_names(Close::Exit), names);
        w.request_close(Close::All);
        w.answer_discard(false);
        assert_eq!(w.tabs.len(), 2);
        assert!(w.tabs.iter().all(Tab::modified));
        w.request_close(Close::All);
        w.answer_discard(true);
        assert_eq!(w.tabs.len(), 2);
        w.answer_discard(true);
        assert_eq!(fs::read(a).unwrap(), [0]);
        assert_eq!(fs::read(b).unwrap(), [0]);

        let n = bineditor_tool_core::HISTORY_STEPS;
        let path = temp.file("eof.bin", &vec![0; n + 1]);
        open(&mut w, path.clone(), OpenOptions::default(), &ctx);
        for i in 0..=n {
            w.break_group();
            assert!(w.overwrite(i as u64, 1, i as u64));
        }
        assert_eq!(w.history_summary().steps, n);
        assert!(w.active_tab().unwrap().tail_stop);
        assert_eq!(w.active_tab().unwrap().cell(n as u64), Cell::Data(1));
        let notice = w.notice.as_ref().map(|m| m.get(Lang::En)).unwrap();
        assert!(notice.contains("Removed older history entries") && notice.contains("End of file"));
        assert_eq!(w.dirty_names(Close::All), vec![Message::from("eof.bin")]);
        assert_eq!(fs::read(path).unwrap(), vec![0; n + 1]);
    }
    #[test]
    fn actual_files_duplicate_alias_unknown_format_and_snapshot() {
        let temp = Temp::new();
        let a = temp.file("測試.bin", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let b = temp.file("other.bin", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 0xa5]);
        let alias = temp.0.join("alias.otp");
        fs::hard_link(&a, &alias).unwrap();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, a.clone(), OpenOptions::default(), &c);
        let id = w.active.unwrap();
        view(&mut w, &c, 4);
        assert_eq!(w.active_tab().unwrap().cell(9), Cell::Data(9));
        w.active_tab_mut().unwrap().position.choose(5, false, 4);
        open(
            &mut w,
            b.clone(),
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &c,
        );
        assert_ne!(w.active, id.into());
        view(&mut w, &c, 4);
        assert_eq!(w.active_tab().unwrap().cell(9), Cell::Data(0xa5));
        assert_eq!(
            w.active_tab().unwrap().permission,
            Permission::RequestedReadOnly
        );
        open(
            &mut w,
            alias,
            OpenOptions {
                format: FormatChoice::Explicit(Format::IntelHex),
                read_only: true,
            },
            &c,
        );
        assert_eq!(w.active, Some(id));
        assert_eq!(w.tabs.len(), 2);
        assert_eq!(w.active_tab().unwrap().permission, Permission::Editable);
        assert_eq!(
            w.active_tab().unwrap().position.selection.unwrap().cursor,
            5
        );
        let unknown = temp.file("new.otp", &[0xff]);
        open(&mut w, unknown, OpenOptions::default(), &c);
        assert!(w.format_prompt.is_some());
        w.answer_format(Some(Format::Binary), &c);
        pump(&mut w, &c, |s| !s.opening());
        assert_eq!(w.tabs.len(), 3);
        view(&mut w, &c, 1);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xff));
        let old = temp.0.join("old.bin");
        fs::rename(&a, &old).unwrap();
        fs::write(&a, [88]).unwrap();
        open(&mut w, a.clone(), OpenOptions::default(), &c);
        assert_eq!(w.tabs.len(), 3);
        assert!(w.failure.is_some());
        assert_eq!(fs::read(b).unwrap()[9], 0xa5);
        w.request_close(Close::All);
        assert!(w.tabs.is_empty());
        assert!(w.active.is_none());
    }
    #[test]
    fn sparse_gap_count_and_malformed_open_are_atomic() {
        let temp = Temp::new();
        let good = temp.file("actual.hex", b":01100000AA45\n:01100300BB31\n:00000001FF\n");
        let bad = temp.file("bad.hex", b":01100000AA45\n:01100300BB30\n:00000001FF\n");
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, good.clone(), OpenOptions::default(), &c);
        let id = w.active.unwrap();
        w.active_tab_mut()
            .unwrap()
            .position
            .choose_range(ByteRange::inclusive(0x1001, 0x1003).unwrap(), 1);
        view(&mut w, &c, 1);
        let t = w.active_tab().unwrap();
        assert_eq!(t.cell(0x1000), Cell::Data(0xaa));
        assert_eq!(t.cell(0x1001), Cell::Gap);
        assert_eq!(t.cell(0x1003), Cell::Data(0xbb));
        assert_eq!(t.selection_defined(), Some(1));
        assert_eq!(t.cell(0x1004), Cell::Outside);
        open(&mut w, bad, OpenOptions::default(), &c);
        assert_eq!(w.active, Some(id));
        assert_eq!(w.tabs.len(), 1);
        assert!(w.failure.as_ref().unwrap().get(Lang::En).contains("line 2"));
        assert_eq!(fs::read(good).unwrap().len(), 40);
    }
    #[test]
    fn pending_open_one_slot_cancel_and_late_success() {
        let temp = Temp::new();
        let a = temp.file("a.bin", b"a");
        let b = temp.file("b.bin", b"b");
        let z = temp.file("z.bin", b"z");
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let (release, wait) = mpsc::channel();
        let r = OpenRequest::new(a.clone(), OpenOptions::default());
        let doc = Document::open(&a, OpenOptions::default()).unwrap();
        w.opening = Some(Opening {
            epoch: w.epoch,
            path: PathBuf::from("controlled.bin"),
            job: task(&c, "controlled-open", move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                (r, OpenOutcome::Loaded(Box::new(doc)))
            })
            .unwrap(),
        });
        w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &c);
        w.launch_open(OpenRequest::new(z, OpenOptions::default()), &c);
        assert_eq!(w.queued.as_ref().unwrap().path, b);
        assert!(w.failure.is_some());
        w.cancel_open();
        release.send(()).unwrap();
        pump(&mut w, &c, |s| s.opening.is_none() && s.queued.is_none());
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active_tab().unwrap().path, Some(b));
        // A non-current completion cannot steal focus from a user-selected tab.
        let id = w.active.unwrap();
        let doc = Document::open(&a, OpenOptions::default()).unwrap();
        w.accept_open(
            w.epoch.wrapping_sub(1),
            OpenRequest::new(a, OpenOptions::default()),
            OpenOutcome::Loaded(Box::new(doc)),
            &c,
        );
        assert_eq!(w.active, Some(id));
        assert_eq!(w.tabs.len(), 2);
    }
    #[test]
    fn stale_visible_read_returns_document_but_source_error_invalidates_old_tab() {
        let temp = Temp::new();
        let a = temp.file("a.bin", &(0..64u8).collect::<Vec<_>>());
        let b = temp.file("b.bin", b"X");
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, a.clone(), OpenOptions::default(), &c);
        let id = w.active.unwrap();
        open(&mut w, b, OpenOptions::default(), &c);
        let other = w.active.unwrap();
        w.switch(id);
        let serial = w.next_id();
        let key = Demand {
            serial,
            id,
            version: 0,
            range: ByteRange::new(0, 16).unwrap(),
            count: None,
            cursor: None,
        };
        let tab = w.active_tab_mut().unwrap();
        let doc = tab.doc.take().unwrap();
        tab.demand = Some(key);
        let (release, wait) = mpsc::channel();
        w.reading = Some(Reading {
            key,
            job: task(&c, "controlled-read", move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                ReadResult {
                    doc,
                    result: Ok((
                        View::from_fragments(
                            key.range,
                            vec![Fragment::Data {
                                start: 0,
                                bytes: vec![0xfe; 16],
                            }],
                        ),
                        None,
                        None,
                    )),
                }
            })
            .unwrap(),
        });
        w.switch(other);
        w.switch(id);
        w.active_tab_mut().unwrap().position.choose(63, false, 1);
        w.demand_view(1, &c);
        release.send(()).unwrap();
        pump(&mut w, &c, |s| s.reading.is_none());
        assert!(w.active_tab().unwrap().view.is_none());
        assert!(w.active_tab().unwrap().doc.is_some());
        view(&mut w, &c, 1);
        assert_eq!(w.active_tab().unwrap().cell(63), Cell::Data(63));
        let serial = w.next_id();
        let key = Demand { serial, ..key };
        let tab = w.active_tab_mut().unwrap();
        let doc = tab.doc.take().unwrap();
        let (release, wait) = mpsc::channel();
        w.reading = Some(Reading {
            key,
            job: task(&c, "controlled-source-error", move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                ReadResult {
                    doc,
                    result: Err(Error::SourceChanged),
                }
            })
            .unwrap(),
        });
        w.switch(other);
        release.send(()).unwrap();
        pump(&mut w, &c, |s| s.reading.is_none());
        assert!(w.tabs.iter().find(|t| t.id == id).unwrap().invalid);
        assert!(!w.active_tab().unwrap().invalid);
        w.switch(id);
        assert_eq!(w.active_tab().unwrap().cell(63), Cell::Unavailable);
        w.request_close(Close::Page(id));
        open(&mut w, a, OpenOptions::default(), &c);
        assert_ne!(w.active, Some(id));
        assert!(!w.active_tab().unwrap().invalid);
    }
    #[test]
    fn close_wait_cancel_and_worker_panic_are_bounded() {
        let temp = Temp::new();
        let a = temp.file("a.bin", b"abc");
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, a, OpenOptions::default(), &c);
        let id = w.active.unwrap();
        let key = Demand {
            serial: w.next_id(),
            id,
            version: 0,
            range: ByteRange::new(0, 3).unwrap(),
            count: None,
            cursor: None,
        };
        let doc = w.active_tab_mut().unwrap().doc.take().unwrap();
        let (release, wait) = mpsc::channel();
        w.reading = Some(Reading {
            key,
            job: task(&c, "controlled-close", move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                ReadResult {
                    doc,
                    result: Err(Error::Cancelled),
                }
            })
            .unwrap(),
        });
        w.request_close(Close::Page(id));
        assert_eq!(w.close_prompt, Some(Close::Page(id)));
        w.answer_close(None);
        assert_eq!(w.active, Some(id));
        w.request_close(Close::Page(id));
        w.answer_close(Some(true));
        assert!(w.closing());
        release.send(()).unwrap();
        pump(&mut w, &c, |s| s.reading.is_none());
        assert!(w.tabs.is_empty());
        assert!(!w.closing());
        w.opening = Some(Opening {
            epoch: w.epoch,
            path: PathBuf::from("controlled.bin"),
            job: task(&c, "controlled-panic", move |_| {
                panic!("injected worker panic")
            })
            .unwrap(),
        });
        pump(&mut w, &c, |s| s.opening.is_none());
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("unexpectedly")
        );
        assert!(w.tabs.is_empty());
        w.request_close(Close::Exit);
        assert!(w.exit_ready);
    }
    #[test]
    fn progress_delay_and_stale_view_report_are_bounded() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let temp = Temp::new();
        let p = temp.file("actual.bin", b"1234");
        let t_path = p.display().to_string();
        open(&mut w, p, OpenOptions::default(), &c);
        let id = w.active.unwrap();
        let key = Demand {
            serial: w.next_id(),
            id,
            version: 0,
            range: ByteRange::new(0, 4).unwrap(),
            count: None,
            cursor: None,
        };
        let t = w.active_tab_mut().unwrap();
        let doc = t.doc.take().unwrap();
        t.demand = Some(key);
        let (release, wait) = mpsc::channel();
        let job = task(&c, "controlled-progress", move |_| {
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            ReadResult {
                doc,
                result: Err(Error::Cancelled),
            }
        })
        .unwrap();
        let since = job.signal.since;
        *job.signal.progress.lock().unwrap() = Some(Progress {
            stage: bineditor_tool_core::Stage::ReadRange,
            processed: 4,
            total: None,
        });
        w.reading = Some(Reading { key, job });
        assert!(w.progress_at(since + Duration::from_millis(299)).is_none());
        let p = w.progress_at(since + Duration::from_millis(300)).unwrap();
        assert_eq!(p.source, "actual.bin");
        assert_eq!(p.full_path, Some(t_path));
        assert!(w.progress_at(since + Duration::from_millis(301)).is_some());
        w.cancel_read();
        assert!(w.progress_at(since).unwrap().cancelling);
        assert_eq!(p.value.unwrap().total, None);
        w.active_tab_mut().unwrap().demand = None;
        assert!(w.progress_at(since + Duration::from_secs(20)).is_none());
        release.send(()).unwrap();
        pump(&mut w, &c, |s| s.reading.is_none());
        assert!(w.active_tab().unwrap().doc.is_some());
    }
    #[test]
    fn structured_open_errors_leave_prior_tab_and_source_unchanged() {
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let temp = Temp::new();
        let p = temp.file("actual.bin", b"1234");
        open(&mut w, p.clone(), OpenOptions::default(), &c);
        let id = w.active;
        let byte = w.active_tab().unwrap().position.selection;
        for e in [
            Error::Io {
                operation: "open source",
                source: std::io::ErrorKind::PermissionDenied.into(),
            },
            Error::IncompleteRead {
                expected: 4,
                actual: 3,
            },
            Error::ResourceLimit {
                requested: 100,
                limit: 99,
            },
            Error::Allocation { requested: 100 },
        ] {
            let expected = match &e {
                Error::Io { source, .. } => format!("open source: {source}"),
                Error::IncompleteRead { .. } => "Incomplete read: expected 4 B, got 3 B".into(),
                Error::ResourceLimit { .. } => "Resource budget exceeded: 100 > 99 B".into(),
                Error::Allocation { .. } => "Cannot allocate 100 B".into(),
                _ => unreachable!(),
            };
            w.accept_open(
                w.epoch,
                OpenRequest::new(p.clone(), OpenOptions::default()),
                OpenOutcome::Failed(e),
                &c,
            );
            assert_eq!(w.active, id);
            assert_eq!(w.tabs.len(), 1);
            assert_eq!(w.active_tab().unwrap().position.selection, byte);
            assert!(
                w.failure
                    .as_ref()
                    .unwrap()
                    .get(Lang::En)
                    .contains(&expected)
            );
        }
        assert_eq!(std::fs::read(p).unwrap(), b"1234");
    }

    fn wait_open_worker(w: &Workspace) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !w.opening.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn native_source_text_distinguishes_raw_units_and_literal_escapes() {
        #[cfg(unix)]
        let raw = {
            use std::os::unix::ffi::OsStringExt;
            [0xfe, 0xff].map(|b| std::ffi::OsString::from_vec(vec![b]))
        };
        #[cfg(windows)]
        let raw = {
            use std::os::windows::ffi::OsStringExt;
            [0xd800, 0xd801].map(|unit| std::ffi::OsString::from_wide(&[unit]))
        };
        let [a, b] = raw.map(|s| source_text(Path::new(&s)));
        assert_ne!(a, b);
        for escaped in [a, b] {
            assert!(!escaped.contains('�'));
            assert_ne!(source_text(Path::new(&escaped)), escaped);
            for literal in [
                "�",
                r"\xFE",
                r"\xFF",
                r"\u{d800}",
                "%FE",
                "目錄/韌體 🦀.bin",
            ] {
                assert_eq!(source_text(Path::new(literal)), literal);
                assert_ne!(escaped, literal);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn native_sources_survive_wait_close_and_failed_final_check() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

        let temp = Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let make = |byte| {
            let dir = temp.0.join(OsStr::from_bytes(&[byte]));
            fs::create_dir(&dir).unwrap();
            let path = dir.join("same.bin");
            fs::write(&path, [byte]).unwrap();
            path
        };
        let a = make(0xfe);
        let b = make(0xff);
        let (release, _) = hold_actual_open(&mut w, a.clone(), &ctx);
        let single = w.progress().unwrap();
        assert_eq!(single.source, "same.bin");
        w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &ctx);
        let both = w.progress().unwrap();
        let waiting = w.work_path(&b);
        let labels = w.work_labels(Some(Close::Exit)).0;
        w.withdraw(w.queued.as_ref().unwrap().serial);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.opening());
        let first = w.active_tab().unwrap().source_label();

        w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &ctx);
        wait_open_worker(&w);
        fs::remove_file(&b).unwrap();
        let os = fs::File::open(&b).unwrap_err().to_string();
        pump(&mut w, &ctx, |w| !w.opening());
        let error = w.failure.as_ref().unwrap();
        assert_ne!(both.source, waiting, "{labels:?} {error:?}");
        let second = source_text(&b);
        assert_ne!(first.get(Lang::En), second);
        for name in ["�", r"\xFE", r"\xFF", "%FE", "韌體"] {
            let literal = temp.0.join(name).join("same.bin");
            let short = w.work_path(&literal);
            assert_eq!(short, format!("{name}/same.bin"));
            assert_ne!(short, both.source);
            assert_ne!(short, waiting);
            assert_ne!(source_text(&literal), second);
        }
        assert_eq!(both.full_path, single.full_path);
        assert_eq!(labels.len(), 2);
        for lang in [Lang::En, Lang::Zh] {
            assert_eq!(first.get(lang), single.full_path.as_deref().unwrap());
            assert!(labels[0].1.contains(first.get(lang)));
            assert!(labels[1].1.contains(&second));
            assert!(error.get(lang).contains(&second));
            assert!(error.get(lang).contains(&os));
            assert!(!error.get(lang).contains(first.get(lang)));
        }
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(data(w.active_tab().unwrap()), [0xfe]);
    }

    #[test]
    fn same_name_open_and_final_check_keep_distinct_sources_after_withdrawal() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let make = |dir: &str, bytes: &[u8]| {
            let parent = temp.0.join(dir).join("shared");
            fs::create_dir_all(&parent).unwrap();
            let path = parent.join("same.bin");
            fs::write(&path, bytes).unwrap();
            path
        };
        let a = make("first", b"A");
        let b = make("second", b"B");
        open(&mut w, a.clone(), OpenOptions::default(), &ctx);
        w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &ctx);
        wait_open_worker(&w);
        w.launch_open(OpenRequest::new(a.clone(), OpenOptions::default()), &ctx);
        let report = w
            .progress_at(Instant::now() + Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            w.work_path(&a),
            a.strip_prefix(&temp.0).unwrap().display().to_string()
        );
        assert_eq!(
            report.source,
            b.strip_prefix(&temp.0).unwrap().display().to_string()
        );
        assert_eq!(report.full_path, Some(b.display().to_string()));
        w.withdraw(w.queued.as_ref().unwrap().serial);
        fs::remove_file(&b).unwrap();
        let os = fs::File::open(&b).unwrap_err().to_string();
        pump(&mut w, &ctx, |w| !w.opening());
        let failure = w.failure.as_ref().unwrap();
        for lang in [Lang::Zh, Lang::En] {
            let text = failure.get(lang);
            assert!(
                text.contains(b.to_string_lossy().as_ref()) && text.contains(&os),
                "{text}"
            );
        }
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active_tab().unwrap().path.as_ref(), Some(&a));
        assert_eq!(data(w.active_tab().unwrap()), b"A");
    }

    #[test]
    fn acceptance_rechecks_actual_path_and_alias_after_initial_worker() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let path = temp.file("late.bin", b"old");
        w.launch_open(OpenRequest::new(path.clone(), OpenOptions::default()), &ctx);
        wait_open_worker(&w);
        fs::rename(&path, temp.0.join("old.bin")).unwrap();
        fs::write(&path, b"new").unwrap();
        pump(&mut w, &ctx, |w| !w.opening());
        assert!(w.tabs.is_empty());
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("source changed")
        );

        let a = temp.file("a.bin", b"A");
        let b = temp.file("b.bin", b"B");
        let alias = temp.0.join("alias.otp");
        fs::hard_link(&a, &alias).unwrap();
        open(&mut w, a, OpenOptions::default(), &ctx);
        open(&mut w, b.clone(), OpenOptions::default(), &ctx);
        let prior = w.active;
        w.launch_open(
            OpenRequest::new(alias.clone(), OpenOptions::default()),
            &ctx,
        );
        wait_open_worker(&w);
        fs::remove_file(&alias).unwrap();
        fs::hard_link(&b, &alias).unwrap();
        pump(&mut w, &ctx, |w| !w.opening());
        assert_eq!(w.active, prior);
        assert_eq!(w.tabs.len(), 2);
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("source changed")
        );

        // A completed check is a snapshot acceptance, not a perpetual
        // guarantee: replace after acknowledgement, then reopen explicitly.
        let c = temp.file("c.bin", b"C");
        w.launch_open(OpenRequest::new(c.clone(), OpenOptions::default()), &ctx);
        wait_open_worker(&w);
        w.poll(&ctx);
        assert!(w.opening());
        wait_open_worker(&w);
        fs::rename(&c, temp.0.join("accepted.bin")).unwrap();
        fs::write(&c, b"D").unwrap();
        pump(&mut w, &ctx, |w| !w.opening());
        view(&mut w, &ctx, 1);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(b'C'));
        open(&mut w, c, OpenOptions::default(), &ctx);
        assert!(w.failure.is_some());
        assert_eq!(w.tabs.len(), 3);

        w.failure = None; // user dismisses the preceding source replacement warning
        let d = temp.file("d.bin", b"D");
        w.launch_open(OpenRequest::new(d, OpenOptions::default()), &ctx);
        wait_open_worker(&w);
        w.poll(&ctx);
        wait_open_worker(&w);
        w.cancel_open();
        pump(&mut w, &ctx, |w| !w.opening());
        assert_eq!(w.tabs.len(), 3);
        assert!(w.failure.is_none());
    }

    #[test]
    fn format_incumbent_queue_cancel_and_explicit_resolution_are_ordered() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        for choose in [Some(Format::Binary), None] {
            let mut w = Workspace::default();
            let a = temp.file("a.otp", b"A");
            let b = temp.file("b.fpga", b"B");
            let z = temp.file("z.bin", b"Z");
            open(&mut w, a.clone(), OpenOptions::default(), &ctx);
            assert_eq!(w.format_prompt.as_ref().unwrap().path, a);
            w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &ctx);
            w.launch_open(OpenRequest::new(z, OpenOptions::default()), &ctx);
            assert_eq!(w.queued.as_ref().unwrap().path, b);
            assert_eq!(w.format_prompt.as_ref().unwrap().path, a);
            w.answer_format(choose, &ctx);
            pump(&mut w, &ctx, |w| !w.opening() && w.queued.is_none());
            assert_eq!(w.format_prompt.as_ref().unwrap().path, b);
            assert_eq!(w.tabs.len(), usize::from(choose.is_some()));
            w.answer_format(Some(Format::Binary), &ctx);
            pump(&mut w, &ctx, |w| !w.opening());
            assert_eq!(w.active_tab().unwrap().path, Some(b));
        }
    }

    #[test]
    fn close_preserves_primary_errors_and_combines_open_read_failures() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        for (which_all, cancel, before_answer) in [
            (false, true, false),
            (true, true, false),
            (true, false, false),
            (true, true, true),
            (false, true, true),
        ] {
            let mut w = Workspace::default();
            let p = temp.file("a.bin", b"ABC");
            open(&mut w, p, OpenOptions::default(), &ctx);
            let key = Demand {
                serial: w.next_id(),
                id: w.active.unwrap(),
                version: 0,
                range: ByteRange::new(0, 3).unwrap(),
                count: None,
                cursor: None,
            };
            let t = w.active_tab_mut().unwrap();
            t.demand = Some(key);
            let doc = t.doc.take().unwrap();
            let (release, wait) = mpsc::channel();
            w.reading = Some(Reading {
                key,
                job: task(&ctx, "controlled-close-read-error", move |_| {
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                    ReadResult {
                        doc,
                        result: Err(Error::SourceChanged),
                    }
                })
                .unwrap(),
            });
            let (release_open, wait_open) = mpsc::channel();
            let path = temp.0.join("missing.bin");
            let request = OpenRequest::new(path.clone(), OpenOptions::default());
            w.opening = Some(Opening {
                epoch: w.epoch,
                path,
                job: task(&ctx, "controlled-close-open-error", move |_| {
                    wait_open.recv().unwrap();
                    (request, OpenOutcome::Failed(Error::SourceChanged))
                })
                .unwrap(),
            });
            if before_answer && !which_all {
                w.request_close(Close::Exit);
                release.send(()).unwrap();
                pump(&mut w, &ctx, |w| w.reading.is_none());
                w.answer_close(None);
                w.request_close(Close::All);
                w.answer_close(Some(false));
                release_open.send(()).unwrap();
                pump(&mut w, &ctx, |w| !w.busy() && !w.closing());
                assert!(w.tabs.is_empty());
                assert_eq!(
                    w.failure
                        .as_ref()
                        .unwrap()
                        .get(Lang::En)
                        .matches("a.bin")
                        .count(),
                    1
                );
                continue;
            }
            w.request_close(if which_all {
                Close::All
            } else {
                Close::Page(key.id)
            });
            if before_answer {
                release.send(()).unwrap();
                release_open.send(()).unwrap();
                pump(&mut w, &ctx, |w| !w.busy());
                assert!(w.close_prompt.is_some());
                w.answer_close(Some(cancel));
            } else {
                w.answer_close(Some(cancel));
                release.send(()).unwrap();
                release_open.send(()).unwrap();
            }
            pump(&mut w, &ctx, |w| !w.closing() && !w.busy());
            assert!(w.tabs.is_empty());
            let failure = w.failure.as_ref().unwrap();
            for lang in [Lang::En, Lang::Zh] {
                assert!(
                    failure
                        .get(lang)
                        .contains(temp.0.join("a.bin").to_string_lossy().as_ref())
                );
            }
            assert!(
                (failure.get(Lang::En).contains("Read failed")
                    || failure.get(Lang::En).contains("Source invalid"))
                    && failure.get(Lang::En).contains("Open failed"),
                "{failure:?}"
            );
            assert_eq!(
                failure
                    .get(Lang::En)
                    .to_lowercase()
                    .matches("source changed")
                    .count(),
                2
            );
        }
    }

    #[test]
    fn expired_notice_keeps_error_and_deadline_is_requested_before_idle() {
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        w.success("Opened");
        w.record_failure("keep error".into());
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
            w.poll(&ctx);
        });
        out.textures_delta.clear();
        assert_eq!(w.notice.as_ref().map(|m| m.get(Lang::En)), Some("Opened"));
        w.success_at = Some(Instant::now() - Duration::from_secs(3));
        // Observe explicit requests (rather than egui's own initial repaint)
        // even when the previous frame already requested an immediate paint.
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        ctx.set_repaint_observer(move |info| {
            if info.delay == Duration::ZERO {
                observed.fetch_add(1, Ordering::SeqCst);
            }
        });
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
            let before = calls.load(Ordering::SeqCst);
            w.poll(&ctx);
            assert_eq!(calls.load(Ordering::SeqCst), before + 1);
            w.poll(&ctx);
            assert_eq!(calls.load(Ordering::SeqCst), before + 1);
        });
        out.textures_delta.clear();
        assert!(w.notice.is_none());
        assert_eq!(
            w.failure.as_ref().map(|m| m.get(Lang::En)),
            Some("keep error")
        );
    }
    #[test]
    fn same_identity_changed_snapshot_and_waiting_replacement_are_rejected() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let a = temp.file("a.bin", b"AA");
        let alias = temp.0.join("old.otp");
        fs::hard_link(&a, &alias).unwrap();
        open(&mut w, a.clone(), OpenOptions::default(), &ctx);
        let first = w.active;
        let prior = SourceInfo::probe(&a).unwrap();
        open(&mut w, alias.clone(), OpenOptions::default(), &ctx);
        assert_eq!(w.active, first);
        assert!(w.failure.is_none());
        // Deterministic same identity but a different snapshot, without relying
        // on filesystem inode allocation or timestamp granularity.
        fs::write(&a, b"BBB").unwrap();
        let now = SourceInfo::probe(&a).unwrap();
        assert_eq!(prior.identity(), now.identity());
        assert!(!prior.same_snapshot(&now));
        open(&mut w, a.clone(), OpenOptions::default(), &ctx);
        assert_eq!(w.active, first);
        assert_eq!(w.tabs.len(), 1);
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("source changed")
        );
        // A separately named alias with the same recycled/changed metadata
        // also cannot skip format resolution and reuse the old tab.
        w.failure = None;
        open(&mut w, alias, OpenOptions::default(), &ctx);
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active, first);
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("source changed")
        );
        view(&mut w, &ctx, 1);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(b'A'));

        let hold = temp.file("hold.otp", b"hold");
        open(&mut w, hold, OpenOptions::default(), &ctx);
        assert!(w.format_prompt.is_some());
        let b = temp.file("waiting.bin", b"chosen");
        let request = OpenRequest::selected(b.clone(), OpenOptions::default()).unwrap();
        w.launch_open(request, &ctx);
        fs::rename(&b, temp.0.join("old-waiting.bin")).unwrap();
        fs::write(&b, b"replacement").unwrap();
        w.answer_format(None, &ctx);
        w.poll(&ctx);
        pump(&mut w, &ctx, |w| !w.opening() && w.queued.is_none());
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active, first);
        let failure = w.failure.as_ref().unwrap();
        assert!(failure.get(Lang::En).contains("waiting.bin"));
        assert!(failure.get(Lang::En).contains("source changed"));
        // Old errors remain until the operator dismisses them; a valid retry
        // still opens the selected new file without altering the old tab.
        open(&mut w, b, OpenOptions::default(), &ctx);
        assert_eq!(w.tabs.len(), 2);
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("waiting.bin")
        );
        view(&mut w, &ctx, 1);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(b'r'));
    }

    #[test]
    fn cached_visible_range_retires_stale_count_and_status_cursor_is_bounded() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        let hex = temp.file("sparse.hex", b":01100000AA45\n:01100300BB31\n:00000001FF\n");
        for error in [
            Error::Cancelled,
            Error::Allocation { requested: 32 },
            Error::SourceChanged,
        ] {
            let source_error = matches!(error, Error::SourceChanged);
            let mut w = Workspace::default();
            open(
                &mut w,
                hex.clone(),
                OpenOptions {
                    read_only: true,
                    ..Default::default()
                },
                &ctx,
            );
            view(&mut w, &ctx, 1);
            let serial = w.next_id();
            let t = w.active_tab_mut().unwrap();
            t.position
                .choose_range(ByteRange::inclusive(0x1001, 0x1002).unwrap(), 1);
            let key = Demand {
                serial,
                id: t.id,
                version: t.version,
                range: t.view.as_ref().unwrap().range,
                count: Some(t.position.selection.unwrap().range()),
                cursor: None,
            };
            t.demand = Some(key);
            let doc = t.doc.take().unwrap();
            let (release, wait) = mpsc::channel();
            let job = task(&ctx, "controlled-old-count", move |_| {
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                ReadResult {
                    doc,
                    result: Err(error),
                }
            })
            .unwrap();
            let signal = job.signal.clone();
            w.reading = Some(Reading { key, job });
            w.active_tab_mut().unwrap().position.all(1);
            w.demand_view(1, &ctx);
            assert!(signal.cancelled());
            assert!(w.active_tab().unwrap().demand.is_none());
            assert!(
                w.progress_at(Instant::now() + Duration::from_secs(1))
                    .is_none()
            );
            release.send(()).unwrap();
            pump(&mut w, &ctx, |w| w.reading.is_none());
            let t = w.active_tab().unwrap();
            assert!(t.doc.is_some());
            assert_eq!(t.invalid, source_error);
            if !source_error {
                assert!(t.error.is_none());
                assert_eq!(t.selection_defined(), Some(2));
                assert_eq!(t.cell(0x1000), Cell::Data(0xaa));
            }
        }
        let bin = temp.file("status.bin", &(0..96u8).collect::<Vec<_>>());
        let mut w = Workspace::default();
        open(
            &mut w,
            bin,
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &ctx,
        );
        // First request starts with the cursor already offscreen.
        w.active_tab_mut().unwrap().position.scroll(3, 1);
        view(&mut w, &ctx, 1);
        assert_eq!(w.active_tab().unwrap().cell(48), Cell::Data(48));
        assert_eq!(w.active_tab().unwrap().status_cell(0), Cell::Data(0));
        let serial = w.next;
        for _ in 0..3 {
            w.demand_view(1, &ctx);
            assert!(w.reading.is_none());
        }
        assert_eq!(w.next, serial);
        // Switch the cursor to another actual value and scroll it offscreen.
        let t = w.active_tab_mut().unwrap();
        t.position.choose(53, false, 1);
        t.position.scroll(2, 1);
        view(&mut w, &ctx, 1);
        assert_eq!(w.active_tab().unwrap().status_cell(53), Cell::Data(53));
        w.refresh_active();
        assert_eq!(w.active_tab().unwrap().status_cell(53), Cell::Pending);
    }

    #[test]
    fn dirty_exit_wait_and_cancel_preserve_error_history_and_source() {
        let ctx = egui::Context::default();
        let temp = Temp::new();
        for cancel in [false, true] {
            let mut w = Workspace::default();
            let original = temp.file("original.bin", b"ab");
            open(&mut w, original.clone(), OpenOptions::default(), &ctx);
            assert!(w.overwrite(0, 0xff, 0));
            let original_id = w.active.unwrap();
            let path = temp.0.join("closing.bin");
            let request = OpenRequest::new(path.clone(), OpenOptions::default());
            let (release, wait) = mpsc::channel();
            w.opening = Some(Opening {
                epoch: w.epoch,
                path,
                job: task(&ctx, "dirty-exit", move |_| {
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                    (request, OpenOutcome::Failed(Error::SourceChanged))
                })
                .unwrap(),
            });
            w.request_close(Close::Exit);
            w.answer_close(Some(cancel));
            release.send(()).unwrap();
            pump(&mut w, &ctx, |w| w.discard_prompt.is_some());
            assert!(!w.exit_ready);
            assert!(w.exit_failure.is_some() && w.failure.is_some());
            w.answer_discard(false);
            assert_eq!(w.active, Some(original_id));
            assert!(w.active_tab().unwrap().modified());
            assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xff));
            assert_eq!(w.history_summary().undo, 1);
            assert!(w.failure.is_some());
            w.request_close(Close::All);
            assert_eq!(w.discard_prompt, Some(Close::All));
            w.answer_discard(true);
            assert!(w.tabs.is_empty());
            assert_eq!(w.history_summary().steps, 0);
            assert_eq!(fs::read(&original).unwrap(), b"ab");
            open(&mut w, original, OpenOptions::default(), &ctx);
            assert_ne!(w.active, Some(original_id));
            assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(b'a'));
            assert!(!w.active_tab().unwrap().modified());
        }
    }
    #[test]
    fn exit_wait_or_cancel_retains_real_failure_for_acknowledgement() {
        let ctx = egui::Context::default();
        let temp = Temp::new();
        for cancel in [false, true] {
            for real_failure in [false, true] {
                let mut w = Workspace::default();
                let path = temp.0.join("closing.bin");
                let request = OpenRequest::new(path.clone(), OpenOptions::default());
                let (release, wait) = mpsc::channel();
                w.opening = Some(Opening {
                    epoch: w.epoch,
                    path,
                    job: task(&ctx, "controlled-exit", move |_| {
                        wait.recv_timeout(Duration::from_secs(10)).unwrap();
                        (
                            request,
                            OpenOutcome::Failed(if real_failure {
                                Error::SourceChanged
                            } else {
                                Error::Cancelled
                            }),
                        )
                    })
                    .unwrap(),
                });
                w.request_close(Close::Exit);
                w.answer_close(Some(cancel));
                release.send(()).unwrap();
                pump(&mut w, &ctx, |w| w.exit_ready);
                assert!(!w.busy());
                assert_eq!(w.exit_failure.is_some(), real_failure);
                assert_eq!(w.failure.is_some(), real_failure);
            }
        }
    }
    #[test]
    fn replace_workspace_cancel_late_preview_and_cross_page_commit() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        let ap = tmp.file("replace-a.bin", &[0xaa; 6]);
        let bp = tmp.file("replace-b.bin", &[0x55]);
        open(&mut w, ap.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        open(&mut w, bp.clone(), OpenOptions::default(), &c);
        let b = w.active.unwrap();
        w.switch(a);
        w.active_tab_mut().unwrap().search.text = "AA AA".into();
        let serial = w.start_replace(false, "11 22".into(), &c).unwrap();
        wait_for_edit_finished(&w);
        w.cancel_replace_preview(serial);
        pump(&mut w, &c, |w| !w.editing());
        assert!(w.take_replace(serial).is_none());
        assert_eq!(w.active_tab().unwrap().version, 0);
        let serial = w.start_replace(false, "11 22".into(), &c).unwrap();
        wait_for_edit_finished(&w);
        w.switch(b);
        w.switch(a);
        pump(&mut w, &c, |w| !w.editing());
        assert!(w.take_replace(serial).is_none());
        let serial = w.start_replace(false, "11 22".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let p = w.take_replace(serial).unwrap();
        let target = w.edit_target().unwrap();
        let n = w.replace_evictions(&p).unwrap();
        w.switch(b);
        w.switch(a);
        assert!(matches!(
            w.submit_replace(target, serial, p, n, &c),
            Err(Error::StaleEdit)
        ));
        for cancel in [true, false] {
            let serial = w.start_replace(false, "11 22".into(), &c).unwrap();
            pump(&mut w, &c, |w| !w.editing());
            let p = w.take_replace(serial).unwrap();
            let target = w.edit_target().unwrap();
            let n = w.replace_evictions(&p).unwrap();
            w.submit_replace(target, serial, p, n, &c).unwrap();
            w.switch(b);
            wait_for_edit_finished(&w);
            if cancel {
                w.cancel_edit_work();
            }
            pump(&mut w, &c, |w| !w.editing());
            assert_eq!(w.active, Some(b));
            assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0x55));
            w.switch(a);
            let t = w.active_tab().unwrap();
            assert_eq!(t.version, u64::from(!cancel));
            assert_eq!(t.cell(0), Cell::Data(if cancel { 0xaa } else { 0x11 }));
        }
        assert_eq!(w.history_summary().steps, 1);
        assert_eq!(fs::read(ap).unwrap(), [0xaa; 6]);
        assert_eq!(fs::read(bp).unwrap(), [0x55]);
    }

    #[test]
    fn re_replace_late_plan_must_not_reauthorize_old_find() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            tmp.file("re-identity.bin", &[0xaa, 0x55]),
            OpenOptions::default(),
            &c,
        );
        w.active_tab_mut().unwrap().search.text = "AA".into();
        w.active_tab_mut().unwrap().search.changed();
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        wait_for_edit_finished(&w);
        // Change the field through its real revision path, before consuming the worker.
        w.active_tab_mut().unwrap().search.text = "55".into();
        w.active_tab_mut().unwrap().search.changed();
        pump(&mut w, &c, |w| !w.editing());
        if let Some(p) = w.take_replace(serial) {
            let n = w.replace_evictions(&p).unwrap();
            let target = w.edit_target().unwrap();
            let accepted = w.submit_replace(target, serial, p, n, &c).is_ok();
            if accepted {
                pump(&mut w, &c, |w| !w.editing());
            }
            assert!(
                !accepted,
                "old plan acquired a new revision and was accepted; old byte={:?}",
                w.active_tab().unwrap().cell(0)
            );
        }
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xaa));
        assert_eq!(w.history_summary().steps, 0);
    }

    #[test]
    fn re_replace_confirmed_roundtrip_must_not_steal_position() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            tmp.file("re-round-a.bin", &[0xaa, 0, 0xaa]),
            OpenOptions::default(),
            &c,
        );
        let a = w.active.unwrap();
        open(
            &mut w,
            tmp.file("re-round-b.bin", &[0x55]),
            OpenOptions::default(),
            &c,
        );
        let b = w.active.unwrap();
        w.switch(a);
        let t = w.active_tab_mut().unwrap();
        t.position.choose_range(ByteRange::new(1, 2).unwrap(), 20);
        t.search.text = "AA".into();
        t.search.changed();
        let before = t.position.selection;
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let p = w.take_replace(serial).unwrap();
        let n = w.replace_evictions(&p).unwrap();
        w.submit_replace(w.edit_target().unwrap(), serial, p, n, &c)
            .unwrap();
        wait_for_edit_finished(&w);
        w.switch(b);
        w.switch(a);
        pump(&mut w, &c, |w| !w.editing());
        let t = w.active_tab().unwrap();
        assert_eq!(t.cell(0), Cell::Data(0xbb));
        assert_eq!(
            t.position.selection, before,
            "confirmed result must not steal selection after tab roundtrip"
        );
    }

    #[test]
    fn replace_retires_same_value_roundtrips_and_preserves_scroll_only() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let path = tmp.file("roundtrips.bin", &[0xaa; 128]);
        let mut w = Workspace::default();
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        let t = w.active_tab_mut().unwrap();
        t.search.text = "AA".into();
        t.search.changed();
        for after_delivery in [false, true] {
            for change in 0..4 {
                let serial = w.start_replace(false, "BB".into(), &c).unwrap();
                wait_for_edit_finished(&w);
                let delivered = if after_delivery {
                    pump(&mut w, &c, |w| !w.editing());
                    Some(w.take_replace(serial).unwrap())
                } else {
                    None
                };
                match change {
                    0 => {
                        let t = w.active_tab_mut().unwrap();
                        t.search.text = "55".into();
                        t.search.changed();
                        t.search.text = "AA".into();
                        t.search.changed();
                    }
                    1 => {
                        let t = w.active_tab_mut().unwrap();
                        t.search.fixed = Some(ByteRange::new(0, 1).unwrap());
                        t.search.changed();
                        t.search.fixed = None;
                        t.search.changed();
                    }
                    2 => w.retire_replace(), // Q / window generation invalidated
                    _ => {
                        let t = w.active_tab_mut().unwrap();
                        let before = t.position.selection;
                        t.position.choose_range(ByteRange::new(8, 9).unwrap(), 1);
                        t.observe_position();
                        t.position.selection = before;
                        t.observe_position();
                    }
                }
                if let Some(p) = delivered {
                    let n = w.replace_evictions(&p).unwrap();
                    assert!(matches!(
                        w.submit_replace(w.edit_target().unwrap(), serial, p, n, &c),
                        Err(Error::StaleEdit)
                    ));
                } else {
                    pump(&mut w, &c, |w| !w.editing());
                    assert!(w.take_replace(serial).is_none());
                }
                assert_eq!(w.active_tab().unwrap().version, 0);
                assert_eq!(w.history_summary().steps, 0);
            }
        }
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        wait_for_edit_finished(&w);
        let t = w.active_tab_mut().unwrap();
        t.position.scroll(1, 1);
        t.observe_position();
        pump(&mut w, &c, |w| !w.editing());
        let p = w
            .take_replace(serial)
            .expect("scroll alone preserves preview");
        let n = w.replace_evictions(&p).unwrap();
        w.submit_replace(w.edit_target().unwrap(), serial, p, n, &c)
            .unwrap();
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xbb));
        assert_eq!(w.history_summary().steps, 1);
        assert_eq!(fs::read(path).unwrap(), [0xaa; 128]);
    }

    #[test]
    fn replace_cannot_substitute_an_older_plan_with_new_serial() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            tmp.file("old-plan.bin", &[0xaa; 2]),
            OpenOptions::default(),
            &c,
        );
        w.active_tab_mut().unwrap().search.text = "AA".into();
        let serial = w.start_replace(false, "11".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let old = w.take_replace(serial).unwrap();
        let new_serial = w.start_replace(false, "22".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let new = w.take_replace(new_serial).unwrap();
        let n = w.replace_evictions(&new).unwrap();
        assert!(matches!(
            w.submit_replace(w.edit_target().unwrap(), new_serial, old, n, &c),
            Err(Error::StaleEdit)
        ));
        assert_eq!(w.history_summary().steps, 0);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xaa));
        assert!(
            w.submit_replace(w.edit_target().unwrap(), new_serial, new, n, &c)
                .is_err()
        );
    }
    #[test]
    fn replace_boundary_suspends_only_a_still_authorized_hit() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        for back in [false, true] {
            for case in ["valid", "switched", "unlocated"] {
                let mut w = Workspace::default();
                let mut data = [0u8; 128];
                data[1] = 0xaa;
                if case == "unlocated" {
                    data[3] = 0xaa;
                }
                let ap = tmp.file("boundary-a.bin", &data);
                let bp = tmp.file("boundary-b.bin", &[0x55]);
                open(&mut w, bp.clone(), OpenOptions::default(), &c);
                let b = w.active.unwrap();
                open(&mut w, ap.clone(), OpenOptions::default(), &c);
                let a = w.active.unwrap();
                w.active_tab_mut().unwrap().search.text = "AA".into();
                w.active_tab_mut().unwrap().search.changed();
                let request = if back {
                    bineditor_tool_core::SearchRequest::Previous(127)
                } else {
                    bineditor_tool_core::SearchRequest::Next(0)
                };
                let q = w.query(request, 0).unwrap();
                w.submit_search(q, None, &c);
                pump(&mut w, &c, |w| !w.busy());
                let initial = w.active_tab().unwrap().search.replacement_hit().unwrap();
                if case == "switched" {
                    w.switch(b);
                    w.switch(a);
                }
                if case == "unlocated" {
                    let req = w.active_tab_mut().unwrap().step_request(back).unwrap();
                    let q = w.query(req, 0).unwrap();
                    w.submit_search(q, None, &c);
                    w.active_tab_mut().unwrap().position.scroll(1, 1);
                    pump(&mut w, &c, |w| !w.busy());
                    assert!(
                        w.active_tab()
                            .unwrap()
                            .search
                            .status
                            .get(Lang::En)
                            .contains("cursor unchanged")
                    );
                }
                let boundary = if case == "unlocated" { !back } else { back };
                let req = w.active_tab_mut().unwrap().step_request(boundary).unwrap();
                let q = w.query(req, 0).unwrap();
                w.submit_search(q, None, &c);
                assert!(w.active_tab().unwrap().search.replacement_hit().is_none());
                pump(&mut w, &c, |w| !w.busy());
                assert_eq!(
                    w.active_tab().unwrap().search.replacement_hit().is_some(),
                    case == "valid"
                );
                let accepted = w.start_replace(true, "BB".into(), &c).is_ok();
                assert_eq!(accepted, case == "valid");
                pump(&mut w, &c, |w| !w.busy());
                if !accepted {
                    let t = w.active_tab().unwrap();
                    assert_eq!(t.version, 0);
                    assert!(!t.modified());
                    assert_eq!(t.cell(initial.start()), Cell::Data(0xaa));
                    assert_eq!(w.history_summary().steps, 0);
                    let q = w.query(request, 0).unwrap();
                    w.submit_search(q, None, &c);
                    pump(&mut w, &c, |w| !w.busy());
                    assert_eq!(
                        w.active_tab().unwrap().search.replacement_hit(),
                        Some(initial)
                    );
                    w.start_replace(true, "BB".into(), &c).unwrap();
                    pump(&mut w, &c, |w| !w.busy());
                }
                assert_eq!(
                    w.active_tab().unwrap().cell(initial.start()),
                    Cell::Data(0xbb)
                );
                assert_eq!(w.active_tab().unwrap().version, 1);
                assert_eq!(w.history_summary().steps, 1);
                assert_eq!(fs::read(ap).unwrap(), data);
                assert_eq!(fs::read(bp).unwrap(), [0x55]);
            }
        }
    }

    #[test]
    fn replace_pending_preview_rejects_selection_roundtrip_without_frame_observation() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let path = tmp.file("selection-roundtrip.bin", &[0xfe, 0xaa]);
        let mut w = Workspace::default();
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        w.active_tab_mut().unwrap().search.text = "AA".into();
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        wait_for_edit_finished(&w);
        // A→B→A selection changes before the next observer runs.
        let t = w.active_tab_mut().unwrap();
        let before = t.position.selection;
        t.position.choose(1, false, 1);
        t.position.choose(0, false, 1);
        assert_eq!(t.position.selection, before);
        pump(&mut w, &c, |w| !w.editing());
        assert!(w.take_replace(serial).is_none());
        assert_eq!(w.active_tab().unwrap().version, 0);
        assert_eq!(w.history_summary().steps, 0);
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let p = w.take_replace(serial).unwrap();
        let n = w.replace_evictions(&p).unwrap();
        w.submit_replace(w.edit_target().unwrap(), serial, p, n, &c)
            .unwrap();
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.active_tab().unwrap().cell(1), Cell::Data(0xbb));
        assert_eq!(w.history_summary().steps, 1);
        assert_eq!(fs::read(path).unwrap(), [0xfe, 0xaa]);
    }
    #[test]
    fn replace_valid_boundary_reused_incumbent_and_withdrawn_waiter() {
        use bineditor_tool_core::SearchRequest::{Next, Previous};
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut failures = Vec::new();
        for revoked in [false, true] {
            for back in [false, true] {
                for action in ["control", "repeat", "withdraw"] {
                    let mut w = Workspace::default();
                    let bp = tmp.file("other.bin", &[0x55]);
                    open(&mut w, bp.clone(), OpenOptions::default(), &c);
                    let b_id = w.active.unwrap();
                    let path = tmp.file("valid-boundary.bin", &[0, 0xaa, 0]);
                    open(&mut w, path.clone(), OpenOptions::default(), &c);
                    let a_id = w.active.unwrap();
                    let t = w.active_tab_mut().unwrap();
                    t.search.text = "AA".into();
                    t.search.changed();
                    let initial = w.query(Next(0), 0).unwrap();
                    w.submit_search(initial, None, &c);
                    pump(&mut w, &c, |w| !w.busy());
                    let hit = Some(ByteRange::new(1, 2).unwrap());
                    assert_eq!(w.active_tab().unwrap().search.replacement_hit(), hit);
                    if revoked {
                        w.switch(b_id);
                        w.switch(a_id);
                        assert!(w.active_tab().unwrap().search.replacement_hit().is_none());
                    }
                    let (a, b) = if back {
                        (Previous(0), Next(2))
                    } else {
                        (Next(2), Previous(0))
                    };
                    let first = w.query(a, 0).unwrap();
                    w.submit_search(first, None, &c);
                    if action != "control" {
                        let second = w.query(b, 0).unwrap();
                        w.submit_search(second, None, &c);
                        let serial = w.queued.as_ref().unwrap().serial;
                        if action == "repeat" {
                            let third = w.query(a, 0).unwrap();
                            w.submit_search(third, None, &c);
                        } else {
                            w.withdraw(serial);
                        }
                        assert!(w.queued.is_none());
                    }
                    pump(&mut w, &c, |w| !w.busy());
                    let t = w.active_tab().unwrap();
                    let authorized = t.search.replacement_hit().is_some();
                    assert_eq!(t.search.hit, hit);
                    let status = t.search.status.get(Lang::En).to_owned();
                    let accepted = w.start_replace(true, "BB".into(), &c).is_ok();
                    pump(&mut w, &c, |w| !w.busy());
                    let t = w.active_tab().unwrap();
                    eprintln!(
                        "revoked={revoked} back={back} action={action} status={status} authorized={authorized} accepted={accepted} cell={:?} version={} dirty={} steps={}",
                        t.cell(1),
                        t.version,
                        t.modified(),
                        w.history_summary().steps
                    );
                    assert_eq!(accepted, authorized);
                    assert_eq!(t.cell(1), Cell::Data(if accepted { 0xbb } else { 0xaa }));
                    assert_eq!(t.version, u64::from(accepted));
                    assert_eq!(t.modified(), accepted);
                    assert_eq!(w.history_summary().steps, usize::from(accepted));
                    if accepted == revoked {
                        failures.push((revoked, back, action));
                    }
                    assert_eq!(fs::read(path).unwrap(), [0, 0xaa, 0]);
                    assert_eq!(fs::read(bp).unwrap(), [0x55]);
                    assert_eq!(w.tabs.iter().find(|t| t.id == b_id).unwrap().version, 0);
                }
            }
        }
        assert!(
            failures.is_empty(),
            "boundary authorization mismatches: {failures:?}"
        );
    }

    #[test]
    fn replace_mode_return_does_not_reuse_preview() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut cases = Vec::new();
        for changes in [0, 1, 2] {
            let mut w = Workspace::default();
            let path = tmp.file("mode-roundtrip.bin", &[0xfe, 0xaa]);
            open(&mut w, path.clone(), OpenOptions::default(), &c);
            let t = w.active_tab_mut().unwrap();
            t.search.text = "AA".into();
            t.search.changed();
            let serial = w.start_replace(false, "BB".into(), &c).unwrap();
            pump(&mut w, &c, |w| !w.editing());
            let plan = w.take_replace(serial).unwrap();
            let n = w.replace_evictions(&plan).unwrap();
            for _ in 0..changes {
                assert!(w.toggle_mode());
            }
            let accepted = w
                .submit_replace(w.edit_target().unwrap(), serial, plan, n, &c)
                .is_ok();
            pump(&mut w, &c, |w| !w.busy());
            let t = w.active_tab().unwrap();
            eprintln!(
                "changes={changes}, mode={:?}, accepted={accepted}, byte={:?}, version={}, history={}",
                t.mode,
                t.cell(1),
                t.version,
                w.history_summary().steps
            );
            assert_eq!(fs::read(&path).unwrap(), [0xfe, 0xaa]);
            if accepted != (changes == 0) {
                cases.push(changes);
            }
        }
        assert!(
            cases.is_empty(),
            "mode change must retire preview: {cases:?}"
        );
    }

    #[test]
    fn replace_accepted_replacement_survives_other_tab_mode_change() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        let bp = tmp.file("b-mode.bin", &[0x55]);
        open(&mut w, bp.clone(), OpenOptions::default(), &c);
        let b = w.active.unwrap();
        let ap = tmp.file("a-mode.bin", &[0xfe, 0xaa]);
        open(&mut w, ap.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        let t = w.active_tab_mut().unwrap();
        t.search.text = "AA".into();
        t.search.changed();
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let p = w.take_replace(serial).unwrap();
        let n = w.replace_evictions(&p).unwrap();
        w.submit_replace(w.edit_target().unwrap(), serial, p, n, &c)
            .unwrap();
        wait_for_edit_finished(&w);
        assert!(
            !w.toggle_mode(),
            "conflicting A mode change during confirmed work must be blocked"
        );
        w.switch(b);
        assert!(w.toggle_mode());
        assert_eq!(w.active_tab().unwrap().mode, EditMode::Insert);
        let b_sel = w.active_tab().unwrap().position.selection;
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.active, Some(b));
        let t = w.active_tab().unwrap();
        assert_eq!(t.mode, EditMode::Insert);
        assert_eq!(t.position.selection, b_sel);
        assert_eq!(t.cell(0), Cell::Data(0x55));
        assert_eq!(t.version, 0);
        w.switch(a);
        let t = w.active_tab().unwrap();
        assert_eq!(t.cell(1), Cell::Data(0xbb));
        assert_eq!(t.version, 1);
        assert_eq!(t.position.selection.unwrap().cursor, 0);
        assert_eq!(w.history_summary().steps, 1);
        assert_eq!(fs::read(ap).unwrap(), [0xfe, 0xaa]);
        assert_eq!(fs::read(bp).unwrap(), [0x55]);
    }

    #[test]
    fn replace_unstarted_step_withdrawal_and_list_supersession() {
        use bineditor_tool_core::SearchRequest::{All, Next};
        let c = egui::Context::default();
        let tmp = Temp::new();
        for revoked in [false, true] {
            for supersede in [false, true] {
                let mut w = Workspace::default();
                open(
                    &mut w,
                    tmp.file("held-b.bin", &[0x55]),
                    OpenOptions::default(),
                    &c,
                );
                let b = w.active.unwrap();
                let path = tmp.file("held-a.bin", &[0, 0xaa, 0]);
                open(&mut w, path.clone(), OpenOptions::default(), &c);
                let a = w.active.unwrap();
                w.active_tab_mut().unwrap().search.text = "AA".into();
                w.active_tab_mut().unwrap().search.changed();
                let q = w.query(Next(0), 0).unwrap();
                w.submit_search(q, None, &c);
                pump(&mut w, &c, |w| !w.busy());
                let first = Some(ByteRange::new(1, 2).unwrap());
                assert_eq!(w.active_tab().unwrap().search.replacement_hit(), first);
                if revoked {
                    w.switch(b);
                    w.switch(a);
                }
                let release = hold_checked_open(&mut w, &c, tmp.file("held-c.bin", &[0x66]), false);
                let q = w.query(Next(2), 0).unwrap();
                w.submit_search(q, None, &c);
                assert!(w.active_tab().unwrap().search.replacement_hit().is_none());
                let queued = w.queued.as_ref().unwrap().serial;
                if supersede {
                    let q = w.query(All, 0).unwrap();
                    w.submit_search(q, None, &c);
                    assert_ne!(w.queued.as_ref().unwrap().serial, queued);
                } else {
                    w.withdraw(queued);
                    assert!(w.queued.is_none());
                }
                assert_eq!(
                    w.active_tab().unwrap().search.replacement_hit(),
                    if revoked { None } else { first }
                );
                w.retain_edit_focus();
                release.send(()).unwrap();
                pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
                assert_eq!(w.active, Some(a));
                let accepted = w.start_replace(true, "BB".into(), &c).is_ok();
                assert_eq!(accepted, !revoked);
                pump(&mut w, &c, |w| !w.busy());
                let t = w.active_tab().unwrap();
                assert_eq!(t.cell(1), Cell::Data(if revoked { 0xaa } else { 0xbb }));
                assert_eq!(t.version, u64::from(!revoked));
                assert_eq!(w.history_summary().steps, usize::from(!revoked));
                assert_eq!(fs::read(path).unwrap(), [0, 0xaa, 0]);
            }
        }
    }

    #[test]
    fn replace_unstarted_waiter_removed_for_close_return_keeps_valid_origin() {
        use bineditor_tool_core::SearchRequest::Next;
        let c = egui::Context::default();
        let tmp = Temp::new();
        for exit in [false, true] {
            let mut w = Workspace::default();
            let path = tmp.file("return-a.bin", &[0, 0xaa, 0]);
            open(&mut w, path.clone(), OpenOptions::default(), &c);
            let a = w.active.unwrap();
            assert!(w.type_byte(0, 0x33, 0, &c)); // modified A requires discard decision
            w.active_tab_mut().unwrap().search.text = "AA".into();
            w.active_tab_mut().unwrap().search.changed();
            let q = w.query(Next(0), 0).unwrap();
            w.submit_search(q, None, &c);
            pump(&mut w, &c, |w| !w.busy());
            let hit = Some(ByteRange::new(1, 2).unwrap());
            assert_eq!(w.active_tab().unwrap().search.replacement_hit(), hit);
            let release = hold_checked_open(&mut w, &c, tmp.file("return-b.bin", &[0x55]), false);
            let q = w.query(Next(2), 0).unwrap();
            w.submit_search(q, None, &c);
            assert!(w.active_tab().unwrap().search.replacement_hit().is_none());
            let which = if exit { Close::Exit } else { Close::Page(a) };
            w.request_close(which);
            assert_eq!(w.close_prompt, Some(which));
            w.answer_close(Some(true));
            assert!(w.queued.is_none());
            w.retain_edit_focus();
            // For page-close the unrelated open can finish later; for Exit
            // it was cancelled. In both cases let the worker actually settle.
            release.send(()).unwrap();
            pump(&mut w, &c, |w| !w.busy() && w.discard_prompt == Some(which));
            w.answer_discard(false);
            assert_eq!(w.active, Some(a));
            assert_eq!(w.active_tab().unwrap().search.replacement_hit(), hit);
            w.start_replace(true, "BB".into(), &c).unwrap();
            pump(&mut w, &c, |w| !w.busy());
            assert_eq!(w.active_tab().unwrap().cell(1), Cell::Data(0xbb));
            assert_eq!(w.history_summary().steps, 2);
            assert_eq!(fs::read(path).unwrap(), [0, 0xaa, 0]);
        }
    }
    #[test]
    fn replace_old_step_does_not_own_later_explicit_location() {
        use bineditor_tool_core::SearchRequest::{All, Next};
        let c = egui::Context::default();
        let tmp = Temp::new();
        for accepted_before_location in [false, true] {
            let mut w = Workspace::default();
            let path = tmp.file("late-location.bin", &[0, 0xaa, 0, 0xaa]);
            open(&mut w, path.clone(), OpenOptions::default(), &c);
            w.active_tab_mut().unwrap().search.text = "AA".into();
            w.active_tab_mut().unwrap().search.changed();
            let q = w.query(All, 0).unwrap();
            w.submit_search(q, None, &c);
            pump(&mut w, &c, |w| !w.busy());
            let q = w.query(Next(2), 0).unwrap();
            if accepted_before_location {
                w.submit_search(q, None, &c);
            }
            let t = w.active_tab_mut().unwrap();
            let list = t.search.list.as_ref().unwrap();
            let hit = ByteRange::from_len(list.starts[0], list.length).unwrap();
            t.locate(hit);
            if !accepted_before_location {
                w.confirm_search(q, None, &c);
            }
            pump(&mut w, &c, |w| !w.busy());
            let t = w.active_tab().unwrap();
            assert!(t.search.status.get(Lang::En).contains("cursor unchanged"));
            assert_eq!(t.search.replacement_hit(), Some(hit));
            assert_eq!(t.position.selection.unwrap().cursor, 1);
            w.start_replace(true, "BB".into(), &c).unwrap();
            pump(&mut w, &c, |w| !w.busy());
            let t = w.active_tab().unwrap();
            assert_eq!(t.cell(1), Cell::Data(0xbb));
            assert_eq!(t.cell(3), Cell::Data(0xaa));
            assert_eq!(t.version, 1);
            assert_eq!(w.history_summary().steps, 1);
            assert_eq!(fs::read(path).unwrap(), [0, 0xaa, 0, 0xaa]);
        }
    }

    #[test]
    fn replace_actual_unit_roundtrip_retires_pending_and_delivered_plan() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        for delivered in [false, true] {
            for change in [false, true] {
                let mut w = Workspace::default();
                let path = tmp.file("unit-roundtrip.bin", &[0xfe, 0xaa]);
                open(&mut w, path.clone(), OpenOptions::default(), &c);
                w.active_tab_mut().unwrap().search.text = "AA".into();
                let serial = w.start_replace(false, "BB".into(), &c).unwrap();
                wait_for_edit_finished(&w);
                let plan = if delivered {
                    pump(&mut w, &c, |w| !w.editing());
                    Some(w.take_replace(serial).unwrap())
                } else {
                    None
                };
                let t = w.active_tab_mut().unwrap();
                if change {
                    t.set_address_unit(AddressUnit::TwoBytes);
                }
                t.set_address_unit(AddressUnit::Byte);
                let plan = if let Some(plan) = plan {
                    Some(plan)
                } else {
                    pump(&mut w, &c, |w| !w.editing());
                    w.take_replace(serial)
                };
                if let Some(plan) = plan {
                    let n = w.replace_evictions(&plan).unwrap();
                    let accepted = w
                        .submit_replace(w.edit_target().unwrap(), serial, plan, n, &c)
                        .is_ok();
                    assert_eq!(accepted, !change);
                    pump(&mut w, &c, |w| !w.busy());
                } else {
                    assert!(change && !delivered);
                }
                let t = w.active_tab().unwrap();
                assert_eq!(t.cell(1), Cell::Data(if change { 0xaa } else { 0xbb }));
                assert_eq!(t.version, u64::from(!change));
                assert_eq!(w.history_summary().steps, usize::from(!change));
                assert_eq!(fs::read(path).unwrap(), [0xfe, 0xaa]);
            }
        }
    }
    #[test]
    fn replace_background_history_navigation_roundtrips_do_not_relocate() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let path = tmp.file("large-a.bin", &vec![0xaa; 300_000]);
        let mut w = Workspace::default();
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        let a = w.active.unwrap();
        open(
            &mut w,
            tmp.file("large-b.bin", &[0x55]),
            OpenOptions::default(),
            &c,
        );
        let b = w.active.unwrap();
        w.switch(a);
        let t = w.active_tab_mut().unwrap();
        t.search.text = "AA".into();
        t.search.changed();
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let p = w.take_replace(serial).unwrap();
        let n = w.replace_evictions(&p).unwrap();
        w.submit_replace(w.edit_target().unwrap(), serial, p, n, &c)
            .unwrap();
        wait_for_edit_finished(&w);
        let t = w.active_tab_mut().unwrap();
        t.position.choose_range(ByteRange::new(7, 8).unwrap(), 20);
        t.observe_position();
        t.position.choose_range(ByteRange::new(5, 6).unwrap(), 20);
        t.observe_position();
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(
            w.active_tab().unwrap().position.selection.unwrap().cursor,
            5
        );
        for redo in [false, true] {
            w.history_move_with_context(redo, &c);
            assert!(w.editing());
            wait_for_edit_finished(&w);
            w.switch(b);
            w.switch(a);
            let t = w.active_tab_mut().unwrap();
            t.position.choose_range(ByteRange::new(11, 12).unwrap(), 20);
            t.observe_position();
            pump(&mut w, &c, |w| !w.editing());
            assert_eq!(
                w.active_tab().unwrap().position.selection.unwrap().cursor,
                11
            );
            assert_eq!(
                w.active_tab().unwrap().cell(0),
                Cell::Data(if redo { 0xbb } else { 0xaa })
            );
            assert_eq!(w.tabs.iter().find(|t| t.id == b).unwrap().version, 0);
            assert_eq!(w.history_summary().steps, 1);
        }
        assert_eq!(fs::read(path).unwrap(), vec![0xaa; 300_000]);
    }
    #[test]
    fn replace_real_failure_survives_cancellation_and_other_diagnostic() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let path = tmp.file("source-failure.bin", &[0xaa, 0xaa]);
        let mut w = Workspace::default();
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        let target = w.edit_target().unwrap();
        let t = w.active_tab_mut().unwrap();
        t.observe_position();
        let intent = ReplaceIntent::capture(t);
        let serial = w.next_id();
        // Inject distinctly identifiable OS diagnostics at the real worker boundary.
        let job = task(&c, "replacement-error", move |_| {
            EditWorkResult::Replace(Err(bineditor_tool_core::ReplaceFailure::Edit(Error::Io {
                operation: "replacement preparation",
                source: std::io::Error::other("independent replacement fault"),
            })))
        })
        .unwrap();
        w.edit_work = Some(EditWork {
            serial,
            kind: EditWorkKind::Replace {
                target,
                current: false,
                intent,
                generation: w.replacement_generation,
            },
            job,
        });
        wait_for_edit_finished(&w);
        w.cancel_replace_preview(serial);
        w.unseen_transfer_failure("independent read fault".into());
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.unseen_transfer_errors.len(), 2);
        for lang in [Lang::En, Lang::Zh] {
            let text = w.failure.as_ref().unwrap().get(lang);
            assert!(
                text.contains("source-failure.bin")
                    && text.contains("independent replacement fault"),
                "{text}"
            );
            assert!(
                text.contains(lang.text("取代失敗", "Replacement failed")),
                "{text}"
            );
            assert!(text.contains("independent read fault"), "{text}");
        }
        assert_eq!(w.active_tab().unwrap().version, 0);
        assert_eq!(w.history_summary().steps, 0);
        assert_eq!(fs::read(path).unwrap(), [0xaa, 0xaa]);
    }
    #[test]
    fn replace_rechecks_global_eviction_at_commit_after_other_page_edit() {
        let c = egui::Context::default();
        let tmp = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            tmp.file("replace-a.bin", &[0xaa; 2]),
            OpenOptions::default(),
            &c,
        );
        let a = w.active.unwrap();
        open(
            &mut w,
            tmp.file("replace-b.bin", &[0]),
            OpenOptions::default(),
            &c,
        );
        let b = w.active.unwrap();
        for i in 0..199 {
            w.break_group();
            let t = w.active_tab_mut().unwrap();
            t.tail_stop = false;
            t.position
                .choose_range(ByteRange::new(0, 1).unwrap(), t.visible_rows);
            assert!(w.type_byte(0, if i % 2 == 0 { 1 } else { 0 }, 0, &c));
        }
        assert_eq!(w.history_summary().steps, 199);
        w.switch(a);
        w.active_tab_mut().unwrap().search.text = "AA".into();
        let serial = w.start_replace(false, "BB".into(), &c).unwrap();
        pump(&mut w, &c, |w| !w.editing());
        let p = w.take_replace(serial).unwrap();
        let target = w.edit_target().unwrap();
        let n = w.replace_evictions(&p).unwrap();
        assert_eq!(n, 0);
        w.submit_replace(target, serial, p, n, &c).unwrap();
        w.switch(b);
        w.break_group();
        let t = w.active_tab_mut().unwrap();
        t.tail_stop = false;
        t.position
            .choose_range(ByteRange::new(0, 1).unwrap(), t.visible_rows);
        assert!(w.type_byte(0, 0, 0, &c));
        wait_for_edit_finished(&w);
        pump(&mut w, &c, |w| !w.editing());
        assert_eq!(w.history_summary().steps, 200);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0));
        w.switch(a);
        assert_eq!(w.active_tab().unwrap().version, 0);
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xaa));
    }
    #[test]
    fn sparse_background_prepare_cancel_and_cross_page_commit() {
        let tmp = Temp::new();
        let source = b":01000000AA55\n:020000040010EA\n:01000300BB41\n:00000001FF\n";
        let a_path = tmp.file("sparse-work.hex", source);
        let b_path = tmp.file("other.bin", b"\x00\x01");
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, a_path.clone(), OpenOptions::default(), &ctx);
        let a = w.active.unwrap();
        open(&mut w, b_path.clone(), OpenOptions::default(), &ctx);
        let b = w.active.unwrap();
        w.switch(a);
        let target = w.edit_target().unwrap();
        let len = SYNC_EDIT_BYTES + 17;
        let p = preview_wait(&mut w, &ctx, target, 1, &[0xff], len, EditMode::Overwrite);
        w.submit(target, &p, vec![0xff], &ctx).unwrap();
        assert!(w.editing());
        w.switch(b);
        assert!(w.type_byte(0, 0x22, 0, &ctx));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !w.edit_work.as_ref().unwrap().job.finished() {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        w.cancel_edit_work();
        pump(&mut w, &ctx, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Err(_))));
        assert_eq!(w.active, Some(b));
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0x22));
        let t = w.tabs.iter().find(|t| t.id == a).unwrap();
        assert_eq!(t.cell(1), Cell::Gap);
        assert_eq!(t.defined_count(), 2);
        assert_eq!(t.version, 0);
        assert_eq!(w.history_summary().steps, 1);
        w.switch(a);
        let target = w.edit_target().unwrap();
        let p = preview_wait(&mut w, &ctx, target, 1, &[0xff], len, EditMode::Overwrite);
        w.submit(target, &p, vec![0xff], &ctx).unwrap();
        w.switch(b);
        w.history_move_with_context(false, &ctx);
        pump(&mut w, &ctx, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Ok(()))));
        assert_eq!(w.active, Some(b));
        assert_eq!(w.history_summary().redo, 1);
        let t = w.tabs.iter().find(|t| t.id == a).unwrap();
        assert_eq!(t.cell(1), Cell::Data(0xff));
        assert_eq!(t.cell(len), Cell::Data(0xff));
        assert_eq!(t.cell(len + 1), Cell::Gap);
        assert_eq!(t.defined_count(), len + 2);
        assert_eq!(t.version, 1);
        assert!(t.modified());
        w.switch(a);
        w.history_move_with_context(false, &ctx);
        pump(&mut w, &ctx, |w| !w.editing());
        assert_eq!(w.active_tab().unwrap().defined_count(), 2);
        assert!(!w.active_tab().unwrap().modified());
        assert_eq!(fs::read(a_path).unwrap(), source);
        assert_eq!(fs::read(b_path).unwrap(), [0, 1]);
    }
    #[test]
    fn sparse_review_large_empty_insert_and_clear_replay_are_background() {
        let tmp = Temp::new();
        let source = b":00000001FF\n";
        let path = tmp.file("empty.hex", source);
        let bpath = tmp.file("other.bin", &[1, 2]);
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        open(&mut w, path.clone(), OpenOptions::default(), &ctx);
        let a = w.active.unwrap();
        open(&mut w, bpath.clone(), OpenOptions::default(), &ctx);
        let b = w.active.unwrap();
        w.switch(a);
        let len = SYNC_EDIT_BYTES + 17;
        let target = w.edit_target().unwrap();
        let p = preview_wait(&mut w, &ctx, target, 0, &[0xaa], len, EditMode::Insert);
        w.submit(target, &p, vec![0xaa], &ctx).unwrap();
        assert!(
            w.editing(),
            "large empty insertion must be cancellable before adoption"
        );
        w.switch(b);
        assert!(w.type_byte(0, 0x22, 1, &ctx));
        w.cancel_edit_work();
        pump(&mut w, &ctx, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Err(_))));
        w.switch(a);
        assert_eq!(w.active_tab().unwrap().defined_count(), 0);
        assert_eq!(w.active_tab().unwrap().version, 0);
        let target = w.edit_target().unwrap();
        let p = preview_wait(&mut w, &ctx, target, 0, &[0xaa], len, EditMode::Insert);
        w.submit(target, &p, vec![0xaa], &ctx).unwrap();
        pump(&mut w, &ctx, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Ok(()))));
        assert_eq!(w.active_tab().unwrap().defined_count(), len);
        let target = w.edit_target().unwrap();
        let req = EditRequest::Delete(ByteRange::new(0, len).unwrap());
        let p = w.resize_preview(target, req).unwrap();
        w.submit_resize(target, &p, req, &ctx).unwrap();
        pump(&mut w, &ctx, |w| !w.editing());
        assert!(matches!(w.take_edit_completion(), Some(Ok(()))));
        assert_eq!(w.active_tab().unwrap().defined_count(), 0);
        let version = w.active_tab().unwrap().version;
        let summary = w.history_summary();
        w.history_move_with_context(false, &ctx);
        assert!(
            w.editing(),
            "large clear Undo must be cancellable before adoption"
        );
        w.cancel_edit_work();
        pump(&mut w, &ctx, |w| !w.editing());
        assert_eq!(w.active_tab().unwrap().defined_count(), 0);
        assert_eq!(w.active_tab().unwrap().version, version);
        assert_eq!(w.history_summary(), summary);
        w.history_move_with_context(false, &ctx);
        assert!(w.editing());
        w.switch(b);
        w.history_move_with_context(false, &ctx);
        pump(&mut w, &ctx, |w| !w.editing());
        assert_eq!(w.active, Some(b));
        assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(1));
        w.switch(a);
        assert_eq!(w.active_tab().unwrap().defined_count(), len);
        assert_eq!(w.active_tab().unwrap().cell(len - 1), Cell::Data(0xaa));
        w.history_move_with_context(true, &ctx);
        pump(&mut w, &ctx, |w| !w.editing());
        assert_eq!(w.active_tab().unwrap().defined_count(), 0);
        assert_eq!(fs::read(path).unwrap(), source);
        assert_eq!(fs::read(bpath).unwrap(), [1, 2]);
    }

    fn calculate(w: &mut Workspace, ctx: &egui::Context, method: bineditor_tool_core::Checksum) {
        let t = w.active_tab_mut().unwrap();
        t.calculator.method = method;
        let q = t.checksum_request().unwrap();
        w.submit_checksum(q, None, ctx);
        pump(w, ctx, |w| w.calculation.is_none());
    }
    #[test]
    fn checksum_edits_and_clipboard_order() {
        use bineditor_tool_core::Checksum::*;
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        let path = tmp.file("data.bin", &[255, 0]);
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        w.active_tab_mut().unwrap().position.choose(1, false, 1);
        assert!(w.type_byte(1, 2, 1, &c));
        let pos = w.active_tab().unwrap().position.selection;
        let history = w.history_summary().steps;
        for (m, value) in [
            (Sum8, "0x01"),
            (Sum16, "0x0101"),
            (IsoHdlc, "0x3CF38EA1"),
            (Sum32, "0x00000101"),
        ] {
            w.test_clipboard(Some("KEEP"), false);
            calculate(&mut w, &c, m);
            assert_eq!(w.clipboard_text().as_deref(), Some("KEEP"));
            assert_eq!(
                w.active_tab().unwrap().calculator.text().as_deref(),
                Some(value)
            );
            w.copy_checksum(&c);
            pump(&mut w, &c, |w| !w.busy());
            assert_eq!(w.clipboard_text().as_deref(), Some(value));
        }
        w.test_clipboard(Some("KEEP"), true);
        w.copy_checksum(&c);
        w.read_field(egui::Id::unique("field"), &c);
        pump(&mut w, &c, |w| !w.busy());
        assert!(w.failure.take().is_some() && w.field_paste.is_none());
        w.test_clipboard(Some("KEEP"), false);
        w.copy_checksum(&c);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("0x00000101"));
        let clipboard = w.clipboard_for_test();
        let guard = clipboard.lock().unwrap();
        w.copy_checksum(&c);
        w.write_field("NEW".into(), &c);
        drop(guard);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("NEW"));
        assert_eq!(w.active_tab().unwrap().position.selection, pos);
        assert_eq!(history, w.history_summary().steps);
        assert!(w.active_tab().unwrap().modified());
        let guard = clipboard.lock().unwrap();
        w.copy_checksum(&c);
        w.history_move_with_context(false, &c);
        drop(guard);
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.clipboard_text().as_deref(), Some("NEW"));
        assert!(w.active_tab().unwrap().calculator.result.is_none());
        calculate(&mut w, &c, Sum16);
        assert_eq!(
            w.active_tab().unwrap().calculator.text().as_deref(),
            Some("0x00FF")
        );
        w.history_move_with_context(true, &c);
        assert!(w.active_tab().unwrap().calculator.result.is_none());
        assert_eq!(std::fs::read(path).unwrap(), [255, 0]);
    }
    #[test]
    fn checksum_waiting_and_close() {
        use bineditor_tool_core::Checksum::*;
        let tmp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        w.new_bin(4, vec![170, 18, 52, 187], AddressUnit::Byte, &c)
            .unwrap();
        let id = w.active.unwrap();
        let release = hold_checked_open(&mut w, &c, tmp.file("B.bin", &[4]), false);
        let incumbent = w.incumbent().unwrap();
        let t = w.active_tab_mut().unwrap();
        t.calculator.method = Sum8;
        t.calculator.select(Some(ByteRange::new(1, 3).unwrap()));
        let q = t.checksum_request().unwrap();
        w.submit_checksum(q, None, &c);
        let serial = w.queued.as_ref().unwrap().serial;
        w.submit_checksum(q, None, &c);
        assert_eq!(w.queued.as_ref().unwrap().serial, serial);
        w.withdraw(serial);
        let q = w.active_tab().unwrap().checksum_request().unwrap();
        w.submit_checksum(q, Some(incumbent), &c);
        w.active_tab_mut().unwrap().position.choose(3, false, 1);
        w.poll(&c);
        assert_eq!(w.incumbent(), Some(incumbent));
        assert!(w.opening.as_ref().unwrap().job.signal.cancelled());
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy() && w.queued.is_none());
        w.switch(id);
        assert_eq!(
            w.active_tab().unwrap().calculator.text().as_deref(),
            Some("0x46")
        );
        let q = w.active_tab().unwrap().checksum_request().unwrap();
        w.submit_checksum(q, None, &c);
        assert!(!w.active_tab().unwrap().editable());
        w.request_close(Close::Page(id));
        assert!(w.close_prompt.is_some());
        w.answer_close(None);
        assert!(!w.calculation.as_ref().unwrap().job.signal.cancelled());
        w.cancel_incumbent();
        pump(&mut w, &c, |w| !w.busy());
        assert!(w.active_tab().unwrap().calculator.result.is_none());
        calculate(&mut w, &c, Sum8);
        assert_eq!(
            w.active_tab().unwrap().calculator.text().as_deref(),
            Some("0x46")
        );
        let release = hold_checked_open(&mut w, &c, tmp.file("C.bin", &[7]), false);
        let q = w.active_tab().unwrap().checksum_request().unwrap();
        w.submit_checksum(q, None, &c);
        w.active_tab_mut().unwrap().position.choose(1, false, 1);
        assert!(w.type_byte(1, 0, 3, &c));
        w.poll(&c);
        assert!(w.queued.is_none() && w.active_tab().unwrap().checksum_request().is_none());
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy());
    }
    #[test]
    fn array_limit_and_delivery() {
        let temp = Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let n = 1 << 20;
        let mut data = (0..=n).map(|i| i as u8).collect::<Vec<_>>();
        data[0] = 0xe1;
        data[n / 2] = 0x7c;
        data[n - 1] = 0x3a;
        data[n] = 0x5d;
        open(
            &mut w,
            temp.file("selection.bin", &data),
            OpenOptions::default(),
            &ctx,
        );
        w.test_clipboard(Some("KEEP"), false);
        for len in [n + 1, n] {
            w.active_tab_mut().unwrap().position.choose_selection(
                Selection {
                    anchor: len as u64 - 1,
                    cursor: 0,
                },
                1,
            );
            w.prepare_array(&ctx);
            if len > n {
                assert!(!w.grid_copy_pending() && !w.array_modal());
                assert_eq!(w.clipboard_text().as_deref(), Some("KEEP"));
                continue;
            }
            pump(&mut w, &ctx, |w| w.array_preview().is_some());
            assert_eq!(w.clipboard_writes_for_test(), 0);
            w.confirm_array(&ctx);
            pump(&mut w, &ctx, |w| !w.grid_copy_pending());
        }
        assert_eq!(w.clipboard_writes_for_test(), 1);
        let text = w.clipboard_text().unwrap();
        let body = text
            .strip_prefix("const unsigned char data[] = {\n")
            .unwrap()
            .strip_suffix("\n};")
            .unwrap();
        let mut rows = body.split(",\n");
        for row in data[..n].chunks(16) {
            let line = rows.next().unwrap().strip_prefix("    ").unwrap();
            let mut items = line.split(", ");
            for b in row {
                assert_eq!(items.next().unwrap(), format!("0x{b:02X}"));
            }
            assert!(items.next().is_none());
        }
        assert!(rows.next().is_none());
    }

    #[test]
    fn array_borrow_cancel_reselect_and_newer_write() {
        let ctx = egui::Context::default();
        let temp = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            temp.file("bytes.bin", &[0, 255]),
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &ctx,
        );
        view(&mut w, &ctx, 1);
        w.test_clipboard(Some("KEEP"), false);
        for case in 0..5 {
            let release = w.hold_visible_read_for_test(&ctx).0;
            w.prepare_array(&ctx);
            assert!(w.pending_copy.is_some());
            if case == 0 {
                w.cancel_array();
            }
            release.send(()).unwrap();
            pump(&mut w, &ctx, |w| {
                w.reading.is_none() && !w.grid_copy_pending()
            });
            if case == 0 {
                continue;
            }
            assert_eq!(w.array_preview().unwrap().1, &[0]);
            assert_eq!(w.clipboard_text().as_deref(), Some("KEEP"));
            if case == 1 {
                let p = &mut w.active_tab_mut().unwrap().position;
                p.choose(1, false, 1);
                p.choose(0, false, 1);
            }
            if case == 2 {
                w.cancel_array();
                continue;
            }
            w.confirm_array(&ctx);
            if case == 3 {
                w.write_field("NEW".into(), &ctx);
            }
            pump(&mut w, &ctx, |w| {
                !w.grid_copy_pending() && !w.field_clipboard_busy()
            });
            if case == 3 {
                assert_eq!(w.clipboard_text().as_deref(), Some("NEW"));
                w.test_clipboard(Some("KEEP"), false);
            }
        }
        assert_eq!(
            w.clipboard_text().as_deref(),
            Some("const unsigned char data[] = {0x00};")
        );
        assert_eq!(w.clipboard_writes_for_test(), 2);
    }

    #[test]
    #[ignore = "physical paged BIN above the editing limit"]
    fn array_paged_snapshot_rechecked_before_publication() {
        use std::io::{Seek, SeekFrom, Write};
        let ctx = egui::Context::default();
        let temp = Temp::new();
        let mut w = Workspace::default();
        let path = temp.file("paged.bin", &[]);
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(EDIT_LIMIT + 1).unwrap();
        let start = 1048575;
        file.seek(SeekFrom::Start(start)).unwrap();
        file.write_all(&[0x12, 0x34, 0x56, 0x78]).unwrap();
        drop(file);
        open(&mut w, path.clone(), OpenOptions::default(), &ctx);
        w.set_inspecting(true);
        let p = &mut w.active_tab_mut().unwrap().position;
        p.unit = AddressUnit::FourBytes;
        p.choose_selection(
            Selection {
                anchor: start + 3,
                cursor: start,
            },
            1,
        );
        for top in [start / 16, 0] {
            w.active_tab_mut().unwrap().position.top = top;
            view(&mut w, &ctx, 1);
            let t = w.active_tab().unwrap();
            for (i, b) in [0x12, 0x34, 0x56, 0x78].into_iter().enumerate() {
                assert_eq!(t.status_cell(start + i as u64), Cell::Data(b));
            }
            w.demand_view(1, &ctx);
            assert!(w.reading.is_none());
        }
        w.test_clipboard(Some("KEEP"), false);
        w.prepare_array(&ctx);
        pump(&mut w, &ctx, |w| w.array_preview().is_some());
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.seek(SeekFrom::Start(start + 1)).unwrap();
        file.write_all(&[0x99]).unwrap();
        file.set_modified(modified).unwrap();
        drop(file);
        w.confirm_array(&ctx);
        pump(&mut w, &ctx, |w| !w.grid_copy_pending());
        assert!(w.active_tab().unwrap().invalid);
        assert_eq!(w.clipboard_writes_for_test(), 0);
        assert_eq!(w.clipboard_text().as_deref(), Some("KEEP"));
    }
    #[test]
    fn transfer_copy_survives_closing_another_tab() {
        let ctx = egui::Context::default();
        for (dirty, reading, discard, late) in [
            (false, true, false, false),
            (false, false, false, false),
            (true, true, false, false),
            (true, false, false, false),
            (true, true, true, true),
            (true, false, true, true),
        ] {
            let t = Temp::new();
            let mut w = Workspace::default();
            open(
                &mut w,
                t.file("other.bin", &[0]),
                OpenOptions::default(),
                &ctx,
            );
            let other = w.active.unwrap();
            if dirty {
                assert!(w.overwrite(0, 1, 0));
            }
            open(
                &mut w,
                t.file("source.bin", &[0xa5]),
                OpenOptions {
                    read_only: true,
                    ..Default::default()
                },
                &ctx,
            );
            view(&mut w, &ctx, 8);
            w.test_clipboard(Some("CD"), false);
            let release = reading.then(|| w.hold_visible_read_for_test(&ctx).0);
            w.copy(&ctx);
            w.request_close(Close::Page(other));
            w.set_language(Lang::Zh);
            if late {
                assert_eq!(w.discard_prompt, Some(Close::Page(other)));
                w.answer_discard(discard);
            }
            if let Some(release) = release {
                release.send(()).unwrap();
                pump(&mut w, &ctx, |w| w.reading.is_none());
            } else {
                wait_for_edit_finished(&w);
                w.poll(&ctx);
            }
            if dirty && !late {
                assert_eq!(w.discard_prompt, Some(Close::Page(other)));
                w.answer_discard(false);
            }
            pump(&mut w, &ctx, |w| !w.grid_copy_pending());
            assert_eq!(w.clipboard_text().as_deref(), Some("A5"));
            assert_eq!(w.history_summary().steps, usize::from(dirty && !discard));
            assert_eq!(w.tabs.iter().any(|t| t.id == other), dirty && !discard);
        }
    }

    #[test]
    fn copy_completion_waits_for_close_decision() {
        let ctx = egui::Context::default();
        let temp = Temp::new();
        let owner = egui::Id::unique("paste");
        for scope in 0..3 {
            for answer in [None, Some(false), Some(true)] {
                for receive_first in [false, true] {
                    let mut w = Workspace::default();
                    open(
                        &mut w,
                        temp.file("src.bin", &[0xa5]),
                        OpenOptions::default(),
                        &ctx,
                    );
                    w.test_clipboard(Some("CD"), false);
                    w.copy(&ctx);
                    assert!(w.read_field(owner, &ctx));
                    let which = [Close::Page(w.active.unwrap()), Close::All, Close::Exit][scope];
                    w.request_close(which);
                    wait_for_edit_finished(&w);
                    if receive_first {
                        w.poll(&ctx);
                        assert_eq!(w.clipboard_text().as_deref(), Some("CD"));
                    }
                    w.answer_close(answer);
                    pump(&mut w, &ctx, |w| !w.busy() && w.closing.is_none());
                    let returned = answer.is_none();
                    assert_eq!(
                        w.clipboard_text().as_deref(),
                        Some(if returned { "A5" } else { "CD" })
                    );
                    assert_eq!(
                        w.take_field_paste(owner).as_deref(),
                        returned.then_some("A5")
                    );
                    w.test_clipboard(Some("new"), false);
                    w.poll(&ctx);
                    assert_eq!(w.clipboard_text().as_deref(), Some("new"));
                    assert!(w.take_field_paste(owner).is_none());
                }
            }
        }
    }

    #[test]
    fn transfer_close_cancels_unstarted_copies_or_waits_for_delivery() {
        let ctx = egui::Context::default();
        for cancel in [true, false] {
            let mut w = Workspace::default();
            w.test_clipboard(Some("original"), false);
            let clipboard = w.clipboard.clone();
            let hold = clipboard.lock().unwrap();
            w.write_field("first".into(), &ctx);
            w.write_field("second".into(), &ctx);
            w.request_close(Close::Exit);
            w.answer_close(Some(cancel));
            assert!(!w.exit_ready);
            drop(hold);
            pump(&mut w, &ctx, |w| w.exit_ready);
            let expected = if cancel { "original" } else { "second" };
            assert_eq!(w.clipboard_text().as_deref(), Some(expected));
            assert!(w.exit_failure.is_none());
        }
    }

    #[test]
    fn transfer_close_reports_clipboard_failure_only_until_presented() {
        let ctx = egui::Context::default();
        for shown in [true, false] {
            let mut w = Workspace::default();
            w.test_clipboard(Some("original"), true);
            w.write_field("new".into(), &ctx);
            pump(&mut w, &ctx, |w| !w.busy());
            let failure = w.failure.clone().unwrap();
            if shown {
                w.status_presented(0..failure.get(Lang::En).len());
            }
            w.request_close(Close::Exit);
            assert_eq!(w.exit_failure, (!shown).then_some(failure));
            assert_eq!(w.clipboard_text().as_deref(), Some("original"));
        }
    }

    #[test]
    fn language_unread_occurrences_and_deadline() {
        let ctx = egui::Context::default();
        let t = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            t.file("Open.bin", &[1]),
            OpenOptions::default(),
            &ctx,
        );
        assert!(w.overwrite(0, 2, 0));
        w.success(msg!("已開啟", "Opened"));
        let deadline = Instant::now() - Duration::from_secs(2);
        w.success_at = Some(deadline);
        let m = msg!("甲\n乙", "abc\ndef");
        w.unseen_transfer_failure(m.clone());
        w.unseen_transfer_failure(m.clone());
        w.status_presented(0..12);
        w.set_language(Lang::Zh);
        assert_eq!(w.success_at, Some(deadline));
        assert_eq!(w.notice.as_ref().unwrap().get(w.lang), "已開啟");
        w.status_presented(12..15);
        w.request_close(Close::Exit);
        assert_eq!(w.exit_failure.as_ref(), Some(&m));
        w.answer_discard(false);
        w.set_language(Lang::En);
        w.status_presented(12..15);
        w.request_close(Close::Exit);
        assert_eq!(w.exit_failure.as_ref(), Some(&m));
        w.answer_discard(false);
        w.set_language(Lang::En);
        w.status_presented(8..12);
        w.set_language(Lang::Zh);
        w.request_close(Close::Exit);
        assert!(w.exit_failure.is_none());
        w.answer_discard(false);
        w.unseen_transfer_failure(m);
        w.dismiss_failures();
        w.set_language(Lang::En);
        assert!(w.unseen_transfer_errors.is_empty());
        w.success_at = Some(Instant::now() - Duration::from_secs(3));
        w.poll(&ctx);
        w.set_language(Lang::Zh);
        assert!(w.notice.is_none());
    }
    #[test]
    fn transfer_exit_tracks_visible_parts_across_cancel_and_reopen() {
        let ctx = egui::Context::default();
        let t = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            t.file("dst.bin", &[0]),
            OpenOptions::default(),
            &ctx,
        );
        assert!(w.overwrite(0, 0xaa, 0));
        let message = "alpha\n中\nomega";
        w.unseen_transfer_failure("earlier".into());
        w.unseen_transfer_failure(message.into());
        w.request_close(Close::Exit);
        let joined = w.exit_failure.clone().unwrap();
        w.exit_errors_presented(
            joined.get(Lang::En).find("omega").unwrap()..joined.get(Lang::En).len(),
        );
        w.exit_errors_presented(0..joined.get(Lang::En).find('中').unwrap());
        w.answer_discard(false);
        w.request_close(Close::Exit);
        assert_eq!(
            w.exit_failure.as_ref().map(|m| m.get(Lang::En)),
            Some(message)
        );
        w.exit_errors_presented("alpha\n".len().."alpha\n中\n".len());
        w.answer_discard(false);
        w.request_close(Close::Exit);
        assert!(w.exit_failure.is_none());
    }

    #[test]
    fn transfer_cancel_preserves_unseen_error_once_on_exit() {
        let ctx = egui::Context::default();
        for collected in [false, true] {
            let t = Temp::new();
            let mut w = Workspace::default();
            open(
                &mut w,
                t.file("dst.bin", &[0; 4]),
                OpenOptions::default(),
                &ctx,
            );
            let target = w.edit_target().unwrap();
            let path = t.file("bad.hex", b":01100000AA45\n:01100300BB30\n:00000001FF\n");
            let serial = w
                .request_transfer(
                    target,
                    TransferInput::File(path, FormatChoice::Auto, None),
                    &ctx,
                )
                .unwrap();
            wait_for_edit_finished(&w);
            if collected {
                w.poll(&ctx);
            }
            w.cancel_transfer(serial);
            w.poll(&ctx);
            w.cancel_transfer(serial);
            assert_eq!(w.edit_target(), Some(target));
            assert_eq!(w.history_summary().steps, 0);
            assert_eq!(data(w.active_tab().unwrap()), [0; 4]);
            let failure = w.failure.clone().unwrap();
            assert_eq!(failure.get(Lang::En).lines().count(), 1);
            for (lang, action) in [(Lang::En, "Import"), (Lang::Zh, "匯入")] {
                let text = failure.get(lang);
                assert!(
                    text.contains(action) && text.contains("bad.hex") && text.contains('2'),
                    "{text}"
                );
            }
            w.request_close(Close::Exit);
            assert_eq!(w.exit_failure, Some(failure));
        }
    }

    #[test]
    fn transfer_cancel_keeps_os_reason_only_on_failure() {
        let ctx = egui::Context::default();
        for missing in [false, true] {
            let t = Temp::new();
            let mut w = Workspace::default();
            open(
                &mut w,
                t.file("dst.bin", &[0]),
                OpenOptions::default(),
                &ctx,
            );
            let path = t.file("input.bin", &[0xaa]);
            if missing {
                fs::remove_file(&path).unwrap();
            }
            let serial = w
                .request_transfer(
                    w.edit_target().unwrap(),
                    TransferInput::File(path.clone(), FormatChoice::Auto, None),
                    &ctx,
                )
                .unwrap();
            wait_for_edit_finished(&w);
            w.cancel_transfer(serial);
            w.poll(&ctx);
            w.request_close(Close::Exit);
            assert_eq!(w.failure.is_some(), missing);
            assert_eq!(w.failure, w.exit_failure);
            if missing {
                let os = fs::read(&path).unwrap_err().to_string();
                for lang in [Lang::Zh, Lang::En] {
                    let text = w.failure.as_ref().unwrap().get(lang);
                    assert!(
                        text.contains(&os) && text.contains(&source_text(&path)),
                        "{text}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "physical paged BIN above the editing limit"]
    fn transfer_paged_copy_rechecks_before_publication() {
        let mut counts = Vec::new();
        for all in [false, true] {
            for collect_first in [false, true] {
                let t = Temp::new();
                let ctx = egui::Context::default();
                let mut w = Workspace::default();
                let path = t.file("paged.bin", &[0xaa]);
                fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_len(EDIT_LIMIT + 1)
                    .unwrap();
                open(&mut w, path.clone(), OpenOptions::default(), &ctx);
                view(&mut w, &ctx, 8);
                w.test_clipboard(Some("sentinel"), false);
                w.copy(&ctx);
                wait_for_edit_finished(&w);
                w.request_close(Close::Page(w.active.unwrap()));
                w.poll(&ctx);
                fs::write(&path, [0xbb]).unwrap();
                w.answer_close(None);
                w.poll(&ctx);
                wait_for_edit_finished(&w);
                w.request_close(if all {
                    Close::All
                } else {
                    Close::Page(w.active.unwrap())
                });
                if collect_first {
                    w.poll(&ctx);
                    let tab = w.active_tab().unwrap();
                    assert!(
                        tab.invalid
                            && tab.doc.is_none()
                            && tab.read_source.is_none()
                            && tab.view.is_none()
                    );
                }
                w.answer_close(Some(false));
                pump(&mut w, &ctx, |w| !w.busy() && !w.closing());
                assert!(w.tabs.is_empty());
                for lang in [Lang::En, Lang::Zh] {
                    counts.push(
                        w.failure
                            .as_ref()
                            .unwrap()
                            .get(lang)
                            .matches("paged.bin")
                            .count(),
                    );
                }

                assert!(w.failure.is_some());
                assert_eq!(w.clipboard_text().as_deref(), Some("sentinel"));
                assert_eq!(fs::read(&path).unwrap(), [0xbb]);
            }
        }
        assert_eq!(counts, [1; 8]);
    }

    #[test]
    fn queued_open_follows_automatic_activation_unless_user_intervenes() {
        let ctx = egui::Context::default();
        let dir = Temp::new();
        for intervene in [false, true] {
            let mut w = Workspace::default();
            w.new_bin(3, vec![0], AddressUnit::Byte, &ctx).unwrap();
            let first = w.active;
            w.new_bin(SYNC_EDIT_BYTES + 1, vec![7], AddressUnit::Byte, &ctx)
                .unwrap();
            let path = dir.file("later.bin", &[8]);
            w.launch_open(OpenRequest::new(path.clone(), OpenOptions::default()), &ctx);
            if intervene {
                assert!(w.overwrite(0, 0xbb, 0));
            }
            pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
            assert_eq!(w.tabs.len(), 3);
            if intervene {
                assert_eq!(w.active, first);
                assert_eq!(w.active_tab().unwrap().cell(0), Cell::Data(0xbb));
            } else {
                assert_eq!(w.active_tab().unwrap().path.as_ref(), Some(&path));
            }
        }
    }

    #[test]
    fn waiting_open_cannot_displace_accepted_copy_or_cancel_a_new_incumbent() {
        let ctx = egui::Context::default();
        let dir = Temp::new();
        let mut w = Workspace::default();
        open(
            &mut w,
            dir.file("source.bin", &[0xa5]),
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &ctx,
        );
        view(&mut w, &ctx, 8);
        w.test_clipboard(Some("CD"), false);
        let (release, cancelled) = w.hold_visible_read_for_test(&ctx);
        w.copy(&ctx);
        let first = w.incumbent().unwrap();
        let b = dir.file("B.bin", &[7]);
        let d = dir.file("D.bin", &[8]);
        w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &ctx);
        let later = OpenRequest::new(d.clone(), OpenOptions::default());
        let later = w.replace_and_open(first, later, &ctx).unwrap();
        assert_eq!(w.queued.as_ref().unwrap().path, b);
        assert!(!cancelled());
        w.request_close(Close::Exit);
        w.answer_close(None);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| w.editing());
        assert!(!w.opening());
        assert!(w.replace_and_open(first, later, &ctx).is_some());
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        assert_eq!(w.clipboard_text().as_deref(), Some("A5"));
        assert_eq!(w.tabs.len(), 2);
        assert_eq!(w.active_tab().unwrap().path.as_ref(), Some(&b));

        let (release, cancelled) = hold_actual_open(&mut w, d.clone(), &ctx);
        let next = w.incumbent().unwrap();
        assert!(
            w.replace_and_open(first, OpenRequest::new(b, OpenOptions::default()), &ctx)
                .is_some()
        );
        assert!(!cancelled());
        assert_ne!(first, next);
        release.send(()).unwrap();
        pump(&mut w, &ctx, |w| !w.busy());
        assert_eq!(w.tabs.len(), 3);
    }

    #[test]
    fn format_answer_rejects_changed_source_and_releases_the_waiter() {
        let ctx = egui::Context::default();
        let dir = Temp::new();
        let mut w = Workspace::default();
        let a = dir.file("A.otp", &[1]);
        let b = dir.file("B.bin", &[7]);
        open(&mut w, a.clone(), OpenOptions::default(), &ctx);
        w.launch_open(OpenRequest::new(b.clone(), OpenOptions::default()), &ctx);
        std::fs::rename(&a, dir.0.join("prior")).unwrap();
        std::fs::write(&a, [8]).unwrap();
        w.answer_format(Some(Format::Binary), &ctx);
        pump(&mut w, &ctx, |w| !w.busy() && w.queued.is_none());
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.tabs[0].path.as_ref(), Some(&b));
        assert!(
            w.failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("source changed")
        );
        assert_eq!(std::fs::read(a).unwrap(), [8]);
    }
    #[test]
    fn start_failures_return_reader_and_do_not_publish_unverified_open() {
        let temp = Temp::new();
        let c = egui::Context::default();
        let mut w = Workspace::default();
        open(
            &mut w,
            temp.file("R.bin", &[7; 17]),
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &c,
        );
        FAIL_START.set(Some("visible-read"));
        w.demand_view(2, &c);
        assert!(!w.busy());
        let tab = w.active_tab().unwrap();
        assert!(tab.doc.is_some() && !tab.invalid);
        let diagnostic = std::io::Error::from_raw_os_error(5).to_string();
        assert!(
            tab.error
                .as_ref()
                .unwrap()
                .get(Lang::Zh)
                .contains(&diagnostic)
        );
        w.retry_read(w.retry_key().unwrap());
        view(&mut w, &c, 2);
        assert_eq!(w.active_tab().unwrap().cell(16), Cell::Data(7));
        assert_eq!(w.active_tab().unwrap().cell(17), Cell::Outside);
        let path = temp.file("B.bin", &[8]);
        FAIL_START.set(Some("accept-open"));
        open(&mut w, path.clone(), OpenOptions::default(), &c);
        assert_eq!(w.tabs.len(), 1);
        let failure = w.failure.as_ref().unwrap().get(Lang::En);
        assert!(failure.contains("B.bin") && failure.contains(&diagnostic));
        open(&mut w, path, OpenOptions::default(), &c);
        assert_eq!(w.tabs.len(), 2);
        assert!(!w.busy());
    }

    #[test]
    fn worker_panics_preserve_independent_commit_and_both_shutdown_errors() {
        let c = egui::Context::default();
        let temp = Temp::new();
        for read_first in [true, false] {
            let mut w = Workspace::default();
            open(
                &mut w,
                temp.file("R.bin", &[3; 32]),
                OpenOptions {
                    read_only: true,
                    ..Default::default()
                },
                &c,
            );
            let id = w.active.unwrap();
            let key = Demand {
                serial: w.next_id(),
                id,
                version: 0,
                range: ByteRange::new(0, 16).unwrap(),
                count: None,
                cursor: None,
            };
            let t = w.active_tab_mut().unwrap();
            t.demand = Some(key);
            t.cursor_value = Some(View {
                range: ByteRange::from_len(0, 1).unwrap(),
                cells: vec![Cell::Data(3)],
            });
            let doc = t.doc.take().unwrap();
            let (release, wait) = mpsc::channel();
            w.reading = Some(Reading {
                key,
                job: task(&c, "panic-read", move |_| {
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    drop(doc);
                    panic!("injected read failure")
                })
                .unwrap(),
            });
            let path = temp.0.join("missing.bin");
            let request = OpenRequest::new(path.clone(), OpenOptions::default());
            let (fail, gate) = mpsc::channel();
            w.opening = Some(Opening {
                path,
                epoch: w.epoch,
                job: task(&c, "late-open", move |_| {
                    gate.recv_timeout(Duration::from_secs(5)).unwrap();
                    (
                        request,
                        OpenOutcome::Failed(Error::Io {
                            operation: "open source",
                            source: std::io::Error::from_raw_os_error(5),
                        }),
                    )
                })
                .unwrap(),
            });
            w.request_close(Close::Exit);
            w.answer_close(Some(true));
            if read_first {
                release.send(()).unwrap();
                pump(&mut w, &c, |w| w.reading.is_none());
                let t = w.active_tab().unwrap();
                assert!(
                    t.invalid && t.cursor_value.is_none() && t.view.is_none() && t.count.is_none()
                );
                fail.send(()).unwrap();
            } else {
                fail.send(()).unwrap();
                pump(&mut w, &c, |w| !w.opening());
                release.send(()).unwrap();
            }
            pump(&mut w, &c, |w| w.exit_ready);
            let errors = w.exit_failure.as_ref().unwrap().get(Lang::En);
            for text in ["R.bin", "missing.bin", "unexpectedly", "os error 5"] {
                assert_eq!(errors.matches(text).count(), 1, "{errors}");
            }
            assert!(!w.busy());
        }
        let mut w = Workspace::default();
        open(
            &mut w,
            temp.file("A.bin", &[0; 32]),
            OpenOptions::default(),
            &c,
        );
        let target = w.edit_target().unwrap();
        w.start_preparation(
            target,
            Placement::Batch(None, EditMode::Overwrite),
            false,
            &c,
            |_| panic!("injected edit failure"),
        )
        .unwrap();
        pump(&mut w, &c, |w| !w.busy());
        assert_eq!(w.edit_target(), Some(target));
        assert_eq!(w.history_summary().undo, 0);
        assert!(w.failure.as_ref().unwrap().get(Lang::En).contains("A.bin"));
        open(
            &mut w,
            temp.file("R2.bin", &[7]),
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
            &c,
        );
        let key = Demand {
            serial: w.next_id(),
            id: w.active.unwrap(),
            version: 0,
            range: ByteRange::new(0, 1).unwrap(),
            count: None,
            cursor: None,
        };
        let doc = w.active_tab_mut().unwrap().doc.take().unwrap();
        w.reading = Some(Reading {
            key,
            job: task(&c, "panic-read", move |_| {
                drop(doc);
                panic!("lost reader")
            })
            .unwrap(),
        });
        w.switch(target.id);
        let (release, _) = hold_actual_edit(&mut w, &c);
        release.send(()).unwrap();
        pump(&mut w, &c, |w| !w.busy());
        assert!(w.tabs[1].invalid);
        assert_eq!(w.history_summary().undo, 1);
        assert_eq!(data(w.active_tab().unwrap()), [0xaa; 32]);
        w.history_move_with_context(false, &c);
        assert_eq!(data(w.active_tab().unwrap()), [0; 32]);
    }

    #[test]
    fn work_thresholds_and_throttle_use_actual_cost_and_stage() {
        let ctx = egui::Context::default();
        for n in [262143, 262144, 262145] {
            let mut w = Workspace::default();
            w.new_bin(n, vec![0], AddressUnit::Byte, &ctx).unwrap();
            assert_eq!(w.editing(), n > 262144);
            pump(&mut w, &ctx, |w| !w.busy());
            assert_eq!(w.tabs[0].position.bounds.len(), n);
        }
        let signal = Signal::new();
        let mut reporter = Reporter::new(signal.clone(), ctx);
        for (ms, processed, expected) in [(0, 0, 0), (149, 10, 0), (150, 11, 11), (151, 256, 256)] {
            reporter.report_at(
                Progress {
                    stage: bineditor_tool_core::Stage::ReadSource,
                    processed,
                    total: Some(256),
                },
                signal.since + Duration::from_millis(ms),
            );
            assert_eq!(signal.progress.lock().unwrap().unwrap().processed, expected);
        }
    }
    #[test]
    fn sparse_review_reporter_resets_completed_previous_stage() {
        use bineditor_tool_core::Stage;
        let signal = Signal::new();
        let mut reporter = Reporter::new(signal.clone(), egui::Context::default());
        reporter.progress(Progress {
            stage: Stage::PreviewEdit,
            processed: 10,
            total: Some(10),
        });
        assert_eq!(signal.progress.lock().unwrap().unwrap().processed, 10);
        reporter.progress(Progress {
            stage: Stage::PrepareEdit,
            processed: 0,
            total: None,
        });
        let p = signal.progress.lock().unwrap().unwrap();
        assert_eq!(p.stage, Stage::PrepareEdit);
        assert_eq!(p.processed, 0);
        assert_eq!(p.total, None);
    }
}

#[cfg(test)]
mod row_width_tests {
    use super::*;
    #[test]
    fn late_read_cannot_publish_an_obsolete_row_width() {
        let tmp = tests::Temp::new();
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let path = tmp.0.join("rows.bin");
        std::fs::write(&path, (0..64).collect::<Vec<u8>>()).unwrap();
        w.launch_open(
            OpenRequest::new(
                path,
                OpenOptions {
                    read_only: true,
                    ..Default::default()
                },
            ),
            &ctx,
        );
        while w.opening() {
            w.poll(&ctx);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        w.demand_view(1, &ctx);
        while w.busy() {
            w.poll(&ctx);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let (release, _) = w.hold_visible_read_for_test(&ctx);
        let t = w.active_tab_mut().unwrap();
        t.position.change_row_bytes(32, 1);
        t.layout_adjusted();
        w.demand_view(1, &ctx);
        release.send(()).unwrap();
        while w.reading.is_some() {
            w.poll(&ctx);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        w.demand_view(1, &ctx);
        while w.busy() {
            w.poll(&ctx);
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let t = w.active_tab().unwrap();
        assert_eq!(t.position.visible_range(1), ByteRange::new(0, 32).unwrap());
        assert_eq!(t.cell(31), Cell::Data(31));
    }
}
