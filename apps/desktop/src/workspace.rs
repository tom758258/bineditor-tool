//! The workspace transfers the Core document to one visible-read worker at a time.
//! Results are adopted only for their exact tab and current request. No source writes.
use crate::model::Position;
use bineditor_tool_core::{
    ByteRange, Control, Document, Error, Format, FormatChoice, Fragment, History, HistorySummary,
    OpenOptions, Permission, Progress, ReadMode, SourceInfo, StorageKind,
};
use eframe::egui;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) type DocumentId = u64;
const READ_CANCELLED: &str = "讀取已取消 / Read cancelled";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Cell {
    Outside,
    Pending,
    Unavailable,
    Gap,
    Data(u8),
}
impl Cell {
    pub fn label(self) -> String {
        match self {
            Self::Data(v) => format!("{v:02X}"),
            Self::Gap => "未定義 / Undefined".into(),
            Self::Outside => "範圍外 / Outside".into(),
            Self::Unavailable => "錯誤 / Error".into(),
            Self::Pending => "讀取中 / Pending".into(),
        }
    }
}
#[derive(Debug)]
pub(crate) struct View {
    pub range: ByteRange,
    cells: Vec<Cell>,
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
    cursor: Option<u64>,
}

pub(crate) struct Tab {
    pub id: DocumentId,
    pub path: PathBuf,
    source: SourceInfo,
    pub format: Format,
    pub permission: Permission,
    pub storage: StorageKind,
    version: u64,
    core_id: u64,
    defined: u64,
    pub position: Position,
    doc: Option<Document>,
    pub view: Option<View>,
    pub error: Option<String>,
    pub invalid: bool,
    count: Option<(ByteRange, u64)>,
    cursor_value: Option<(u64, Cell)>,
    demand: Option<Demand>,
    pub visible_rows: u64,
    pub hex_input: bool,
    pub tail_stop: bool,
}
impl Tab {
    fn new(id: DocumentId, doc: Document) -> Self {
        Self {
            id,
            path: doc.source().path().to_owned(),
            source: doc.source().clone(),
            format: doc.format(),
            permission: doc.permission(),
            storage: doc.storage_kind(),
            version: doc.version(),
            core_id: doc.id(),
            defined: doc.defined_bytes(),
            position: Position::new(doc.bounds()),
            doc: Some(doc),
            view: None,
            error: None,
            invalid: false,
            count: None,
            cursor_value: None,
            demand: None,
            visible_rows: 1,
            hex_input: true,
            tail_stop: false,
        }
    }
    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
    pub fn cell(&self, byte: u64) -> Cell {
        if !self.position.contains(byte) {
            return Cell::Outside;
        }
        if self.invalid || self.error.is_some() {
            return Cell::Unavailable;
        }
        if let Some(value) = self.doc.as_ref().and_then(|doc| doc.editable_byte(byte)) {
            return Cell::Data(value);
        }
        self.view.as_ref().map_or(Cell::Pending, |v| v.cell(byte))
    }
    pub fn status_cell(&self, byte: u64) -> Cell {
        match self.cell(byte) {
            Cell::Pending => self
                .cursor_value
                .filter(|(b, _)| *b == byte)
                .map_or(Cell::Pending, |(_, value)| value),
            cell => cell,
        }
    }
    pub fn selection_defined(&self) -> Option<u64> {
        let r = self.position.selection?.range();
        if self.invalid || self.error.is_some() {
            return None;
        }
        if self.format == Format::Binary {
            return Some(r.len());
        }
        if r == self.position.bounds {
            return Some(self.defined);
        }
        self.count.filter(|(range, _)| *range == r).map(|(_, n)| n)
    }
    fn count_request(&self) -> Option<ByteRange> {
        (self.format == Format::IntelHex && self.selection_defined().is_none())
            .then(|| self.position.selection.map(|s| s.range()))
            .flatten()
    }
    fn cursor_request(&self, range: ByteRange) -> Option<u64> {
        self.position.selection.map(|s| s.cursor).filter(|b| {
            (*b < range.start() || *b >= range.end()) && self.status_cell(*b) == Cell::Pending
        })
    }
    fn matches_demand(&self, key: Demand) -> bool {
        // A modal Apply can change the selection/viewport after demand_view
        // ran but before the worker is collected in this very frame.
        self.demand == Some(key)
            && self.position.visible_range(self.visible_rows) == key.range
            && self.count_request() == key.count
            && self.cursor_request(key.range) == key.cursor
    }
    pub fn content_version(&self) -> u64 {
        self.version
    }
    pub fn editable(&self) -> bool {
        !self.invalid && self.error.is_none() && self.doc.as_ref().is_some_and(Document::can_edit)
    }
    pub fn modified(&self) -> bool {
        self.doc.as_ref().is_some_and(Document::modified)
    }
    pub fn modified_at(&self, byte: u64) -> bool {
        self.doc.as_ref().is_some_and(|doc| doc.modified_at(byte))
    }
    pub fn state_label(&self) -> &'static str {
        match self.permission {
            Permission::Editable
                if self.format == Format::Binary && self.storage == StorageKind::Contiguous =>
            {
                if self.modified() {
                    "覆寫 · 修改 / Overwrite · Modified"
                } else {
                    "覆寫 / Overwrite · Memory only"
                }
            }
            Permission::Editable => "僅瀏覽 / Browse only",
            Permission::RequestedReadOnly => "指定唯讀 / Requested read-only",
            Permission::CapacityReadOnly => "超過 256 MiB，唯讀 / Capacity read-only",
        }
    }
    fn refresh(&mut self) {
        self.demand = None;
        self.view = None;
        self.error = None;
        self.cursor_value = None;
    }
}

struct Signal {
    cancel: AtomicBool,
    progress: Mutex<Option<Progress>>,
    since: Instant,
}
impl Signal {
    fn new() -> Arc<Self> {
        Arc::new(Self {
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
}
impl Reporter {
    fn new(signal: Arc<Signal>, ctx: egui::Context) -> Self {
        Self {
            signal,
            ctx,
            last: None,
        }
    }
}
impl Control for Reporter {
    fn cancelled(&mut self) -> bool {
        self.signal.cancelled()
    }
    fn progress(&mut self, p: Progress) {
        let now = Instant::now();
        if self
            .last
            .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(150))
            || p.total == Some(p.processed)
        {
            if let Ok(mut slot) = self.signal.progress.lock() {
                *slot = Some(p)
            }
            self.last = Some(now);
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
fn task_with_signal<T: Send + 'static>(
    ctx: &egui::Context,
    name: &str,
    signal: Arc<Signal>,
    work: impl FnOnce(&mut Reporter) -> T + Send + 'static,
) -> std::io::Result<Task<T>> {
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
    pub path: PathBuf,
    pub options: OpenOptions,
    expected: Option<SourceInfo>,
    epoch: Option<u64>,
}
impl OpenRequest {
    #[cfg(test)]
    pub fn new(path: PathBuf, options: OpenOptions) -> Self {
        let expected = SourceInfo::probe(&path).ok();
        Self {
            path,
            options,
            expected,
            epoch: None,
        }
    }
    /// Called on the native picker worker before publishing its selection.
    pub fn selected(path: PathBuf, options: OpenOptions) -> Result<Self, Error> {
        let expected = SourceInfo::probe(&path)?;
        Ok(Self {
            path,
            options,
            expected: Some(expected),
            epoch: None,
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
        let doc = Document::open_with_control(&request.path, request.options, control)?;
        if !probe.same_snapshot(doc.source())
            || probe.canonical_path() != doc.source().canonical_path()
        {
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
    result: Result<(View, Option<u64>, Option<Cell>), Error>,
}
struct Reading {
    job: Task<ReadResult>,
    key: Demand,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Close {
    Page(DocumentId),
    All,
    Exit,
}

#[derive(Default)]
pub(crate) struct Workspace {
    pub tabs: Vec<Tab>,
    history: History,
    pub discard_prompt: Option<Close>,
    pub active: Option<DocumentId>,
    next: u64,
    epoch: u64,
    opening: Option<Opening>,
    reading: Option<Reading>,
    pub queued: Option<OpenRequest>,
    pub format_prompt: Option<OpenRequest>,
    pub notice: Option<String>,
    pub failure: Option<String>,
    pub close_prompt: Option<Close>,
    closing: Option<Close>,
    pub exit_ready: bool,
    pub exit_failure: Option<String>,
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
            .map(|t| Existing {
                id: t.id,
                path: t.path.clone(),
                source: t.source.clone(),
            })
            .collect()
    }
    pub fn switch(&mut self, id: DocumentId) {
        if self.active == Some(id) || !self.tabs.iter().any(|t| t.id == id) {
            return;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.history.break_group();
        if let Some(old) = self.active_tab_mut() {
            old.demand = None;
        }
        self.active = Some(id);
        self.refresh_active();
    }
    pub fn retain_edit_focus(&mut self) {
        // An open accepted after editing began must not select another tab.
        // Use the existing request-focus epoch, just as an explicit tab
        // switch disqualifies an older open from stealing focus.
        if self.opening.is_some() || self.queued.is_some() {
            self.epoch = self.epoch.wrapping_add(1);
        }
    }
    pub fn refresh_active(&mut self) {
        if let Some(t) = self.active_tab_mut()
            && !t.invalid
        {
            t.refresh()
        }
    }
    pub fn cycle(&mut self, reverse: bool) {
        let Some(i) = self.tabs.iter().position(|t| Some(t.id) == self.active) else {
            return;
        };
        let n = self.tabs.len();
        self.switch(
            self.tabs[if reverse {
                (i + n - 1) % n
            } else {
                (i + 1) % n
            }]
            .id,
        );
    }
    pub fn opening(&self) -> bool {
        self.opening.is_some()
    }
    pub fn closing(&self) -> bool {
        self.closing.is_some() || self.exit_ready || self.discard_prompt.is_some()
    }
    pub fn open_incumbent(&self) -> bool {
        self.opening() || self.format_prompt.is_some()
    }
    pub fn busy(&self) -> bool {
        self.opening.is_some() || self.reading.is_some()
    }
    pub fn launch_open(&mut self, mut request: OpenRequest, ctx: &egui::Context) {
        if self.closing() {
            return;
        }
        request.epoch.get_or_insert(self.epoch);
        if self.open_incumbent() {
            if self.queued.is_some() {
                self.record_failure("已有一件等候開啟 / An open request is already waiting".into())
            } else {
                self.queued = Some(request)
            }
            return;
        }
        self.start_open(request, self.epoch, ctx);
    }
    fn start_open(&mut self, mut request: OpenRequest, epoch: u64, ctx: &egui::Context) {
        let epoch = *request.epoch.get_or_insert(epoch);
        let existing = self.existing();
        let path = request.path.clone();
        match task(ctx, "open-document", move |control| {
            let outcome = open_request(&request, &existing, control);
            (request, outcome)
        }) {
            Ok(job) => self.opening = Some(Opening { job, epoch, path }),
            Err(e) => self.record_failure(format!("無法開始開啟 / Cannot start open: {e}")),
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
    }
    pub fn cancel_read(&mut self) {
        if let Some(r) = &self.reading {
            r.job.cancel()
        }
    }
    pub fn success(&mut self, text: &str) {
        self.notice = Some(text.into());
        self.success_at = Some(Instant::now());
    }
    fn accept_open(
        &mut self,
        request_id_epoch: u64,
        mut request: OpenRequest,
        outcome: OpenOutcome,
        ctx: &egui::Context,
    ) {
        let focus = request_id_epoch == self.epoch;
        match outcome {
            OpenOutcome::Checked(outcome) => {
                self.accept_open(request_id_epoch, request, *outcome, ctx)
            }
            OpenOutcome::Failed(Error::Cancelled) => {}
            OpenOutcome::Failed(Error::SourceChanged) => self.record_failure(format!(
                "{} · 開啟失敗，來源變更，請再次選檔；已開啟請先關閉舊頁 / Open failed: source changed; select again, close existing tab first",
                request.path.file_name().unwrap_or_default().to_string_lossy()
            )),
            OpenOutcome::Failed(e) => self.record_failure(format!(
                "{} · 開啟失敗 / Open failed: {e}",
                request
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )),
            OpenOutcome::Format(probe) => {
                request.epoch = Some(request_id_epoch);
                request.expected = Some(probe);
                self.format_prompt = Some(request)
            }
            OpenOutcome::Repeat(probe) => match matching(&probe, &self.existing()) {
                Ok(Some(id)) => {
                    if focus {
                        self.switch(id);
                        self.epoch = request_id_epoch;
                    }
                    self.success("已開啟，沿用原格式與唯讀資格 / Already open; existing format and access retained");
                }
                Ok(None) => {
                    request.expected = Some(probe);
                    self.start_open(request, request_id_epoch, ctx)
                }
                Err(e) => self.record_failure(format!(
                    "來源變更，請關閉舊頁再開 / Source changed; close old tab and reopen: {e}"
                )),
            },
            OpenOutcome::Loaded(doc) => match matching(doc.source(), &self.existing()) {
                Ok(Some(id)) => {
                    if focus {
                        self.switch(id);
                        self.epoch = request_id_epoch;
                    }
                    self.success("已開啟，沿用原格式與唯讀資格 / Already open; existing format and access retained");
                }
                Ok(None) => {
                    let id = self.next_id();
                    self.tabs.push(Tab::new(id, *doc));
                    if focus || self.active.is_none() {
                        let epoch = self.epoch;
                        self.switch(id);
                        self.epoch = epoch;
                    }
                    self.success("開啟成功 / Opened");
                }
                Err(e) => self.record_failure(format!(
                    "來源變更，請關閉舊頁再開 / Source changed; close old tab and reopen: {e}"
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
    pub(crate) fn record_failure(&mut self, error: String) {
        fn append(slot: &mut Option<String>, error: &str) {
            match slot {
                Some(primary) => {
                    primary.push('\n');
                    primary.push_str(error);
                }
                None => *slot = Some(error.into()),
            }
        }
        if self.exit_pending() {
            append(&mut self.exit_failure, &error);
        }
        append(&mut self.failure, &error);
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
        match task_with_signal(ctx, "accept-open", signal, move |control| {
            control.progress(Progress {
                stage: bineditor_tool_core::Stage::VerifySource,
                processed: 0,
                total: None,
            });
            let expected = match &outcome {
                OpenOutcome::Loaded(doc) => doc.source(),
                OpenOutcome::Repeat(source) | OpenOutcome::Format(source) => source,
                _ => unreachable!("only successful opens require acceptance checks"),
            };
            let result = if control.cancelled() {
                Err(Error::Cancelled)
            } else {
                SourceInfo::probe(&request.path).and_then(|current| {
                    if expected.same_snapshot(&current)
                        && expected.canonical_path() == current.canonical_path()
                    {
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
            Err(e) => self.record_failure(format!("無法查驗來源 / Cannot verify source: {e}")),
        }
    }
    pub fn history_summary(&self) -> HistorySummary {
        self.history
            .summary(self.active_tab().map_or(0, |t| t.core_id))
    }
    pub fn break_group(&mut self) {
        self.history.break_group();
    }
    pub fn overwrite(&mut self, byte: u64, value: u8, time: u64) -> bool {
        if self.closing() || self.close_prompt.is_some() || self.picker_exit_pending {
            return false;
        }
        let Some(t) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active) else {
            return false;
        };
        if !t.editable()
            || t.tail_stop
            || !t
                .position
                .selection
                .is_some_and(|s| s.range().len() == 1 && s.cursor == byte)
        {
            self.success("選一格 / Select one editable Byte");
            return false;
        }
        let result = self.history.overwrite(
            t.doc.as_mut().unwrap(),
            t.core_id,
            t.version,
            byte,
            value,
            time,
        );
        match result {
            Ok(result) => {
                t.version = result.version;
                if result.changed {
                    t.refresh();
                }
                let end = t.position.bounds.end() - 1;
                if byte < end {
                    t.position.choose(byte + 1, false, t.visible_rows);
                    t.position.reveal_column = true;
                }
                t.tail_stop = byte == end;
                match (result.evicted > 0, byte == end) {
                    (true, true) => {
                        self.success("歷史已淘汰 / Older history removed · 檔尾 / End of file")
                    }
                    (true, false) => self.success("歷史已淘汰 / Older history removed"),
                    (false, true) => self.success("檔尾 / End of file"),
                    (false, false) => {}
                }
                true
            }
            Err(e) => {
                self.record_failure(format!("覆寫失敗 / Overwrite failed: {e}"));
                false
            }
        }
    }
    pub fn history_move(&mut self, redo: bool) {
        if self.closing() || self.close_prompt.is_some() || self.picker_exit_pending {
            return;
        }
        self.history.break_group();
        let Some(t) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active) else {
            return;
        };
        if !t.editable() {
            return;
        }
        let summary = self.history.summary(t.core_id);
        if (redo && summary.redo == 0) || (!redo && summary.undo == 0) {
            return;
        }
        let d = t.doc.as_mut().unwrap();
        let result = if redo {
            self.history.redo(d, t.core_id, t.version)
        } else {
            self.history.undo(d, t.core_id, t.version)
        };
        match result {
            Ok(result) => {
                t.version = result.version;
                t.tail_stop = false;
                t.refresh();
                t.position.choose_range(result.range, t.visible_rows);
                t.position.reveal_column = true;
                self.retain_edit_focus();
            }
            Err(e) => self.record_failure(format!("歷史失敗 / History failed: {e}")),
        }
    }
    pub fn dirty_names(&self, which: Close) -> Vec<String> {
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
                if self
                    .tabs
                    .iter()
                    .any(|other| other.id != t.id && other.name() == name)
                {
                    t.path.display().to_string()
                } else {
                    name
                }
            })
            .collect()
    }
    pub fn answer_discard(&mut self, discard: bool) {
        if let Some(which) = self.discard_prompt.take() {
            if discard {
                self.remove_closed(which);
            } else if which == Close::Exit {
                self.exit_failure = None;
            }
        }
    }
    pub fn request_close(&mut self, which: Close) {
        if self.closing() || self.close_prompt.is_some() {
            return;
        }
        self.history.break_group();
        let blocked = match which {
            Close::Page(id) => self.reading.as_ref().is_some_and(|r| r.key.id == id),
            Close::All | Close::Exit => {
                self.busy() || self.queued.is_some() || self.format_prompt.is_some()
            }
        };
        if blocked {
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
                self.exit_failure = None;
            }
            return;
        };
        self.closing = Some(which);
        let completed_errors: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| {
                which != Close::Exit
                    && match which {
                        Close::Page(id) => id == t.id,
                        _ => true,
                    }
                    && !self.reading.as_ref().is_some_and(|r| r.key.id == t.id)
            })
            .filter_map(|t| {
                t.error
                    .as_ref()
                    .filter(|e| e.as_str() != READ_CANCELLED)
                    .map(|e| format!("{} · {e}", t.name()))
            })
            .collect();
        for error in completed_errors {
            self.record_failure(error);
        }
        if matches!(which, Close::All | Close::Exit) {
            self.queued = None;
            self.format_prompt = None;
            if cancel {
                self.cancel_open()
            }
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
            self.discard_prompt = Some(which);
        } else {
            self.remove_closed(which);
        }
    }
    fn remove_closed(&mut self, which: Close) {
        self.history.break_group();
        match which {
            Close::Page(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.history.forget(self.tabs[i].core_id);
                    self.tabs.remove(i);
                    if self.active == Some(id) {
                        self.active = None;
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
                    self.history.forget(t.core_id);
                }
                self.tabs.clear();
                self.active = None;
                self.epoch = self.epoch.wrapping_add(1);
                self.queued = None;
                self.format_prompt = None;
                if which == Close::Exit {
                    self.exit_ready = true
                }
            }
        }
        self.closing = None;
    }
    pub fn retry_read(&mut self) {
        self.refresh_active();
    }
    pub fn poll(&mut self, ctx: &egui::Context) {
        if self.opening.as_ref().is_some_and(|r| r.job.finished()) {
            let opening = self.opening.take().unwrap();
            let signal = opening.job.signal.clone();
            let cancelled = signal.cancelled();
            match opening.job.join.join() {
                Ok((r, outcome)) => {
                    // A real failure remains a failure even if cancel raced it.
                    if matches!(outcome, OpenOutcome::Failed(_)) {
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
                Err(_) => {
                    self.record_failure("開啟工作異常結束 / Open worker ended unexpectedly".into())
                }
            }
        }
        if self.reading.as_ref().is_some_and(|r| r.job.finished()) {
            let reading = self.reading.take().unwrap();
            let cancelled = reading.job.signal.cancelled();
            let closing_tab = self.exit_pending()
                || self.closing.is_some_and(|which| match which {
                    Close::Page(id) => id == reading.key.id,
                    _ => true,
                });
            let mut closing_error = None;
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
                        t.doc = Some(doc);
                        if closing_tab
                            && let Err(e) = &result
                            && !matches!(e, Error::Cancelled)
                        {
                            closing_error =
                                Some(format!("{} · 讀取失敗 / Read failed: {e}", t.name()));
                        }
                        match result {
                            Err(e @ (Error::SourceChanged | Error::SourceCheck(_))) => {
                                t.invalid = true;
                                t.view = None;
                                t.count = None;
                                t.cursor_value = None;
                                t.error = Some(format!(
                                    "來源失效，請關閉再開 / Source invalid; close and reopen: {e}"
                                ));
                            }
                            Ok((view, count, cursor)) if current && !cancelled && !t.invalid => {
                                if let (Some(byte), Some(cell)) = (reading.key.cursor, cursor) {
                                    t.cursor_value = Some((byte, cell));
                                } else if let Some(byte) = t.position.selection.map(|s| s.cursor) {
                                    let value = view.cell(byte);
                                    if value != Cell::Pending {
                                        t.cursor_value = Some((byte, value));
                                    }
                                }
                                t.view = Some(view);
                                if let (Some(range), Some(n)) = (reading.key.count, count) {
                                    t.count = Some((range, n))
                                }
                                t.error = None;
                            }
                            Err(e) if current && !matches!(e, Error::Cancelled) => {
                                t.view = None;
                                t.error = Some(format!("讀取失敗 / Read failed: {e}"));
                            }
                            _ if current => {
                                t.view = None;
                                t.error = Some(READ_CANCELLED.into());
                            }
                            _ => {}
                        }
                    }
                    Ok(_) => {
                        // An obsolete identity must never replace an existing
                        // document; if ownership was unexpectedly lost fail closed.
                        if t.doc.is_none() {
                            t.invalid = true;
                            t.error = Some("目標已變更 / Target changed".into());
                        }
                        if closing_tab {
                            closing_error =
                                Some(format!("{} · 目標已變更 / Target changed", t.name()));
                        }
                    }
                    Err(_) => {
                        if closing_tab {
                            closing_error = Some(format!(
                                "{} · 讀取工作異常結束 / Read worker ended unexpectedly",
                                t.name()
                            ));
                        }
                        if t.doc.is_none() {
                            t.invalid = true;
                            t.view = None;
                            t.count = None;
                            t.error = Some(
                                "讀取工作異常結束，請關閉再開 / Read worker ended unexpectedly; reopen".into(),
                            );
                        }
                    }
                }
            } else {
                let _ = reading.job.join.join();
            }
            if let Some(error) = closing_error {
                self.record_failure(error);
            }
        }
        if let Some(which) = self.closing {
            let ready = match which {
                Close::Page(id) => !self.reading.as_ref().is_some_and(|r| r.key.id == id),
                _ => !self.busy(),
            };
            if ready {
                self.finish_close(which)
            }
        }
        if self.opening.is_none()
            && self.format_prompt.is_none()
            && !self.closing()
            && !self.picker_exit_pending
            && self.close_prompt.is_none()
            && let Some(r) = self.queued.take()
        {
            self.start_open(r, self.epoch, ctx)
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
    }
    pub fn demand_view(&mut self, rows: u64, ctx: &egui::Context) {
        if self.closing() || self.picker_exit_pending || self.close_prompt.is_some() {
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
        if t.invalid || t.error.is_some() || t.position.bounds.is_empty() {
            return;
        }
        let range = t.position.visible_range(rows);
        // Editable contiguous data never leaves its owning tab. The grid
        // directly queries bounded cells; a small view is kept for matching
        // demand bookkeeping, refreshed only when needed.
        if t.editable() {
            if t.view.as_ref().is_none_or(|v| v.range != range) {
                match t.doc.as_mut().unwrap().read_range(range) {
                    Ok(f) => t.view = Some(View::from_fragments(range, f)),
                    Err(e) => t.error = Some(format!("讀取失敗 / Read failed: {e}")),
                }
            }
            t.demand = None;
            return;
        }
        let count = t.count_request();
        let cursor = t.position.selection.map(|s| s.cursor);
        // Preserve the actual cursor cell before discarding a scrolled-away view.
        if let Some(byte) = cursor {
            let value = t.cell(byte);
            if matches!(value, Cell::Gap | Cell::Data(_)) {
                t.cursor_value = Some((byte, value));
            } else if t.cursor_value.is_some_and(|(b, _)| b != byte) {
                t.cursor_value = None;
            }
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
                        .map(|byte| {
                            let range = ByteRange::from_len(byte, 1)?;
                            let fragments = doc.read_with_control(range, ReadMode::Visible, c)?;
                            Ok(View::from_fragments(range, fragments).cell(byte))
                        })
                        .transpose()?;
                    Ok((view, count, cursor))
                });
            ReadResult { doc, result }
        }) {
            Ok(job) => self.reading = Some(Reading { job, key }),
            Err(e) => {
                t.doc = slot.lock().unwrap().take();
                t.error = Some(format!("無法開始讀取 / Cannot start read: {e}"));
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
                since: Instant::now() - Duration::from_millis(500),
                progress: Mutex::new(None),
                cancel: AtomicBool::new(false),
            })
        } else {
            Signal::new()
        };
        let job = task_with_signal(ctx, "held-count-result", signal, move |control| {
            wait.recv().unwrap();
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
            since: Instant::now() - Duration::from_millis(500),
            progress: Mutex::new(None),
            cancel: AtomicBool::new(false),
        });
        let job = task_with_signal(ctx, "held-visible-read", signal.clone(), move |control| {
            wait.recv().unwrap();
            let result = doc
                .read_with_control(key.range, ReadMode::Visible, control)
                .map(|f| (View::from_fragments(key.range, f), None, None));
            ReadResult { doc, result }
        })
        .unwrap();
        self.reading = Some(Reading { job, key });
        (release, move || signal.cancelled())
    }
    pub fn progress(&self) -> Option<ProgressReport> {
        self.progress_at(Instant::now())
    }
    fn progress_at(&self, now: Instant) -> Option<ProgressReport> {
        let (opening, path, signal) = if let Some(o) = &self.opening {
            (true, o.path.as_path(), &o.job.signal)
        } else if let Some(r) = &self.reading {
            let tab = self.active_tab().filter(|t| t.demand == Some(r.key))?;
            (false, tab.path.as_path(), &r.job.signal)
        } else {
            return None;
        };
        let elapsed = now.saturating_duration_since(signal.since);
        if elapsed < Duration::from_millis(300) && !signal.cancelled() {
            return None;
        }
        Some(ProgressReport {
            opening,
            source: path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            value: signal.progress.try_lock().ok().and_then(|p| *p),
            elapsed,
            cancelling: signal.cancelled(),
        })
    }
}
pub(crate) struct ProgressReport {
    pub opening: bool,
    pub source: String,
    pub value: Option<Progress>,
    pub elapsed: Duration,
    pub cancelling: bool,
}
impl Drop for Workspace {
    fn drop(&mut self) {
        // Normal window closure is deferred in UI. Defensive fallback for a
        // platform teardown: cancel and reap the owned tasks, not detach them.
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
                        OpenOutcome::Repeat(doc.source().clone())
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
            vec![a.display().to_string()]
        );
        assert!(w.overwrite(0, 2, 0));
        let names = w.dirty_names(Close::All);
        assert_eq!(
            names,
            vec![a.display().to_string(), b.display().to_string()]
        );
        assert_eq!(w.dirty_names(Close::Exit), names);
        w.request_close(Close::All);
        w.answer_discard(false);
        assert_eq!(w.tabs.len(), 2);
        assert!(w.tabs.iter().all(Tab::modified));
        w.request_close(Close::All);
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
        let notice = w.notice.as_deref().unwrap();
        assert!(notice.contains("Older history removed") && notice.contains("End of file"));
        assert_eq!(w.dirty_names(Close::All), vec!["eof.bin"]);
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
        assert!(w.failure.as_ref().unwrap().contains("line 2"));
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
                wait.recv().unwrap();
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
        assert_eq!(w.active_tab().unwrap().path, b);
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
                wait.recv().unwrap();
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
                wait.recv().unwrap();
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
                wait.recv().unwrap();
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
        assert!(w.failure.as_ref().unwrap().contains("unexpectedly"));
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
            wait.recv().unwrap();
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
            let expected = e.to_string();
            w.accept_open(
                w.epoch,
                OpenRequest::new(p.clone(), OpenOptions::default()),
                OpenOutcome::Failed(e),
                &c,
            );
            assert_eq!(w.active, id);
            assert_eq!(w.tabs.len(), 1);
            assert_eq!(w.active_tab().unwrap().position.selection, byte);
            assert!(w.failure.as_ref().unwrap().contains(&expected));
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
        assert!(w.failure.as_ref().unwrap().contains("source changed"));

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
        assert!(w.failure.as_ref().unwrap().contains("source changed"));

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
            assert_eq!(w.active_tab().unwrap().path, b);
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
                    wait.recv().unwrap();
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
            assert!(
                (failure.contains("Read failed") || failure.contains("Source invalid"))
                    && failure.contains("Open failed"),
                "{failure}"
            );
            assert_eq!(failure.matches("source changed").count(), 2);
        }
    }

    #[test]
    fn expired_notice_keeps_error_and_deadline_is_requested_before_idle() {
        let ctx = egui::Context::default();
        let mut w = Workspace::default();
        w.success("Opened");
        w.record_failure("keep error".into());
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| w.poll(&ctx));
        out.textures_delta.clear();
        assert_eq!(w.notice.as_deref(), Some("Opened"));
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
        assert_eq!(w.failure.as_deref(), Some("keep error"));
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
        assert!(w.failure.as_ref().unwrap().contains("source changed"));
        // A separately named alias with the same recycled/changed metadata
        // also cannot skip format resolution and reuse the old tab.
        w.failure = None;
        open(&mut w, alias, OpenOptions::default(), &ctx);
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(w.active, first);
        assert!(w.failure.as_ref().unwrap().contains("source changed"));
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
        assert!(failure.contains("waiting.bin"));
        assert!(failure.contains("source changed"));
        // Old errors remain until the operator dismisses them; a valid retry
        // still opens the selected new file without altering the old tab.
        open(&mut w, b, OpenOptions::default(), &ctx);
        assert_eq!(w.tabs.len(), 2);
        assert!(w.failure.as_ref().unwrap().contains("waiting.bin"));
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
            open(&mut w, hex.clone(), OpenOptions::default(), &ctx);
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
                wait.recv().unwrap();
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
                    wait.recv().unwrap();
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
                        wait.recv().unwrap();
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
}
