//! Typed tasks for the foreground editor. Only the worker owns the live
//! binding. An overwrite prompt holds neither the session nor a UI lock.
use super::*;
use bineditor_tool_core::safe_output::{self as disk, Problem, Reservations};
use bineditor_tool_option_table::{
    self as opt, Codec, Document as Definition,
    Kind::OptionTable,
    Table,
    storage::{Binding, Candidate, Destination, Failure, Outcome, Save, Status},
};
use std::sync::mpsc;

#[derive(Clone)]
pub(crate) struct File {
    owner: u64,
    slot: Arc<Mutex<Option<Binding>>>,
    saved: Option<(PathBuf, u64)>,
    pending: Option<(PathBuf, u64)>,
    sources: Vec<disk::FileVersion>,
}
impl Default for File {
    fn default() -> Self {
        Self::new(Binding::new(OptionTable))
    }
}
impl File {
    fn new(binding: Binding) -> Self {
        Self {
            owner: operation_id(),
            saved: binding.saved().map(|(v, r)| (v.path().to_owned(), r)),
            pending: binding.pending().map(|(p, r)| (p.to_owned(), r)),
            slot: Arc::new(Mutex::new(Some(binding))),
            sources: vec![],
        }
    }
    pub fn extracted(source: disk::FileVersion) -> Self {
        Self {
            sources: vec![source],
            ..Self::default()
        }
    }
    pub fn saved(&self) -> Option<(&Path, u64)> {
        self.saved.as_ref().map(|(p, r)| (p.as_path(), *r))
    }
    pub fn pending(&self) -> Option<(&Path, u64)> {
        self.pending.as_ref().map(|(p, r)| (p.as_path(), *r))
    }
    pub fn owner(&self) -> u64 {
        self.owner
    }
    pub fn version(&self) -> Option<disk::FileVersion> {
        self.slot
            .lock()
            .ok()?
            .as_ref()?
            .saved()
            .map(|(v, _)| v.clone())
    }
    pub fn modified(&self, revision: u64) -> bool {
        self.pending.is_some() || self.saved().is_none_or(|(_, r)| r != revision)
    }
}

pub(crate) enum Request {
    Open(PathBuf, u64),
    Reopen(u64),
    Save(Arc<Table>, u64, Option<PathBuf>),
    SaveTemplate(opt::Template, PathBuf),
    Recheck,
    Inspect(PathBuf),
    Copy(Arc<Candidate>, PathBuf),
}

pub(crate) struct Inspection {
    pub summary: Message,
    pub candidate: Option<Arc<Candidate>>,
}
pub(crate) enum Done<T> {
    Edit(T),
    Opened(Arc<Table>, File),
    Saved(File, SaveResult, Message),
    Checked(File, u64),
    Inspected(Inspection),
    Copied(File, SaveResult, Message),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveResult {
    Saved,
    SavedWithWarning,
    NotConfirmed,
}

impl SaveResult {
    pub(crate) fn confirmed(self) -> bool {
        self != Self::NotConfirmed
    }
}

#[derive(Default)]
struct Monitor {
    ticket: Option<disk::Cancellation>,
    question: Option<(PathBuf, mpsc::Sender<bool>)>,
    progress: Option<disk::Progress>,
    template_changes: Option<(String, String)>,
}

struct Watch(Arc<Mutex<Monitor>>);
impl disk::Observer for Watch {
    fn progress(&mut self, p: disk::Progress) {
        self.0.lock().unwrap().progress = Some(p);
    }
}

pub(crate) struct Job<T> {
    task: Option<Task<Result<Done<T>, Message>>>,
    monitor: Arc<Mutex<Monitor>>,
    recheck: bool,
    writing: bool,
}

impl<T> Job<T> {
    #[cfg(test)]
    pub(crate) fn ready_for_test(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.finished())
    }
    pub fn cancellable(&self) -> bool {
        !self.recheck
            && self.task.as_ref().is_some_and(|t| !t.signal.cancelled())
            && self
                .monitor
                .lock()
                .unwrap()
                .ticket
                .as_ref()
                .is_none_or(|t| t.can_cancel())
    }
    pub fn cancelling(&self) -> bool {
        self.task.as_ref().is_some_and(|t| t.signal.cancelled())
    }
    pub fn progress(&self) -> Option<disk::Progress> {
        self.monitor.lock().unwrap().progress
    }
    pub fn prompt(&self) -> Option<PathBuf> {
        self.monitor
            .lock()
            .unwrap()
            .question
            .as_ref()
            .map(|(p, _)| p.clone())
    }
    pub fn template_changes(&self) -> Option<(String, String)> {
        self.monitor.lock().unwrap().template_changes.clone()
    }
    pub fn answer(&self, yes: bool) {
        if let Some((_, tx)) = self.monitor.lock().unwrap().question.take() {
            let _ = tx.send(yes);
        }
    }
    pub fn cancel(&self) {
        let mut m = self.monitor.lock().unwrap();
        if !self.recheck
            && let Some(t) = &self.task
            && m.ticket.as_ref().is_none_or(|ticket| ticket.cancel())
        {
            t.cancel();
            m.question = None;
        }
    }
    pub fn poll(&mut self, ws: &mut Workspace) -> Option<Result<Done<T>, Message>> {
        if !self.task.as_ref()?.finished() {
            return None;
        }
        let task = self.task.take()?;
        let cancelled = task.signal.cancelled();
        Some(match task.join.join() {
            Err(_) if self.writing => {
                ws.output.disabled = true;
                Err(msg!(
                    "工作中斷，結果不明。已停用寫入。",
                    "Worker failed. Outcome unknown. Writes disabled."
                ))
            }
            Err(_) => Err(msg!("工作意外中止", "Worker stopped unexpectedly")),
            Ok(Ok(Done::Edit(_) | Done::Opened(..) | Done::Inspected(_))) if cancelled => {
                Err(stopped())
            }
            Ok(result) => result,
        })
    }
}
impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
        if let Some(t) = self.task.take() {
            let _ = t.join.join();
        }
    }
}

impl Workspace {
    pub fn table_ready(&self) -> bool {
        self.large_available() && !self.busy()
    }
    pub fn cancel_for_table(&mut self, expected: u64) -> bool {
        if self.incumbent() != Some(expected) || !self.can_replace() {
            return false;
        }
        self.cancel_incumbent();
        true
    }
    fn start_table<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        recheck: bool,
        writing: bool,
        run: impl FnOnce(&mut Reporter, Watch) -> Result<Done<T>, Message> + Send + 'static,
    ) -> Result<Job<T>, Message> {
        if !self.table_ready() {
            return Err(Message::error(&Self::busy_error()));
        }
        let monitor = Arc::new(Mutex::new(Monitor::default()));
        let watch = Watch(monitor.clone());
        let task = task(ctx, "option-table", move |r| run(r, watch))
            .map_err(|e| msg!("無法開始工作：{e}", "Could not start task: {e}"))?;
        self.table_job = Arc::downgrade(&task.signal);
        Ok(Job {
            task: Some(task),
            monitor,
            recheck,
            writing,
        })
    }
    pub fn table_edit<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce(&dyn Fn() -> bool) -> T + Send + 'static,
    ) -> Result<Job<T>, Message> {
        self.start_table(ctx, false, false, move |r, _| {
            Ok(Done::Edit(work(&|| r.signal.cancelled())))
        })
    }

    pub fn option_read(
        &mut self,
        ctx: &egui::Context,
        id: DocumentId,
        ranges: Vec<ByteRange>,
    ) -> Result<Job<Vec<Option<Vec<u8>>>>, Message> {
        let tab = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .filter(|t| !t.invalid && t.error.is_none())
            .ok_or_else(|| msg!("來源失效", "Source invalid"))?;
        let source = tab
            .read_source
            .clone()
            .ok_or_else(|| msg!("來源失效", "Source invalid"))?;
        let info = tab.source.clone();
        self.start_table(ctx, false, false, move |r, _| {
            if let Some(info) = &info {
                info.verify_snapshot().map_err(|e| Message::error(&e))?;
            }
            let result = source.read_small_units(&ranges, r).map_err(|e| {
                if matches!(e.error, Error::Cancelled) && e.verification.is_none() {
                    return stopped();
                }
                if let Some(v) = e.verification {
                    msg!(
                        lang,
                        "讀取失敗：{}；核對失敗：{}",
                        "Read failed: {}; verification failed: {}",
                        lang.error(&e.error),
                        lang.error(&v)
                    )
                } else {
                    Message::error(&e.error)
                }
            });
            if let Some(info) = &info
                && let Err(verification) = info.verify_snapshot()
            {
                return Err(match result {
                    Err(primary) if primary != stopped() => msg!(
                        lang,
                        "{}；核對失敗：{}",
                        "{}; verification failed: {}",
                        primary.get(lang),
                        lang.error(&verification)
                    ),
                    _ => Message::error(&verification),
                });
            }
            result.map(Done::Edit)
        })
    }
    pub fn verify_option_source(&self, id: DocumentId) -> Result<(), Message> {
        let tab = self
            .tabs
            .iter()
            .find(|t| t.id == id)
            .filter(|t| !t.invalid && t.error.is_none())
            .ok_or_else(|| msg!("來源失效", "Source invalid"))?;
        if !tab.can_edit()
            && let Some(info) = &tab.source
        {
            info.verify_snapshot().map_err(|e| Message::error(&e))?;
        }
        Ok(())
    }

    pub fn table_file<T: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        file: &File,
        copy_pending: Option<&File>,
        request: Request,
    ) -> Result<Job<T>, Message> {
        let writing = matches!(
            request,
            Request::Save(..) | Request::Copy(..) | Request::SaveTemplate(..)
        );
        if writing && self.output.disabled {
            return Err(msg!(
                "工作中斷，已停用寫入",
                "Writes disabled after a worker failure"
            ));
        }
        let session = self.output.session.clone();
        let file = file.clone();
        let sources: Vec<_> = self.tabs.iter().filter_map(|t| t.source.clone()).collect();
        let mut paths = self.output.frozen.clone();
        // Only a binding's current Save or its own pending Recheck may
        // bypass its own exact-path reservation. A copied File keeps the
        // owner across successful writes, while a separately opened Table
        // has a different owner even if its contents/path match.
        let exempt = match &request {
            Request::Save(_, _, None) => file.saved(),
            Request::Recheck => file.pending(),
            _ => None,
        }
        .map(|(path, _)| (file.owner(), path.to_owned()));
        let permitted = |owner: u64, path: &Path| {
            exempt
                .as_ref()
                .is_some_and(|(id, target)| *id == owner && target == path)
        };
        let option_versions = if writing || matches!(request, Request::Recheck) {
            paths.extend(
                self.option_pending_paths
                    .iter()
                    .filter(|(owner, path)| !permitted(*owner, path))
                    .map(|(_, path)| path.clone()),
            );
            self.option_files
                .iter()
                .filter(|(owner, v)| !permitted(*owner, v.path()))
                .map(|(_, v)| v.clone())
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if let Some((path, _)) = copy_pending.and_then(File::pending) {
            paths.push(path.to_owned());
        }
        for t in &self.tabs {
            if let Some((_, report, _, _)) = &t.pending_save {
                paths.push(report.destination.clone());
            }
        }
        if let Some(root) = &self.state_root {
            paths.extend(crate::layout::RESERVED_FILES.iter().map(|n| root.join(n)));
        }

        self.start_table(
            ctx,
            matches!(request, Request::Recheck),
            writing,
            move |r, mut watch| {
                let mut reserved = Reservations::default();
                for src in sources {
                    reserved.protect(&src);
                }
                for path in paths {
                    reserved.reserve(&path).map_err(|e| {
                        msg!(
                            "無法預留受保護路徑：{e}",
                            "Cannot reserve protected path: {e}"
                        )
                    })?;
                }
                for source in &file.sources {
                    source.reserve(&mut reserved);
                }
                for version in option_versions {
                    version.reserve(&mut reserved);
                }
                let mut io = Worker {
                    session,
                    reserved,
                    r,
                    watch: &mut watch,
                };
                io.execute(file, request).map_err(|f| failure(&f))
            },
        )
    }
}

struct Worker<'a> {
    session: Arc<Mutex<disk::Session>>,
    reserved: Reservations,
    r: &'a Reporter,
    watch: &'a mut Watch,
}
impl Worker<'_> {
    fn execute<T>(&mut self, file: File, req: Request) -> Result<Done<T>, Failure> {
        let cancel = || self.r.signal.cancelled();
        if cancel() {
            return Err(opt::Error::Cancelled.into());
        }
        match req {
            Request::Open(path, revision) => {
                if let Some((p, _)) = file.pending() {
                    self.reserved.reserve(p).map_err(Problem::Io)?;
                }
                let (doc, b) = Binding::open(&path, OptionTable, revision, &cancel)?;
                let (v, _) = b.saved().unwrap();
                v.check_destination(&self.reserved)?;
                v.check()?;
                let Definition::Table(t) = doc else {
                    return Err(opt::Error::WrongKind.into());
                };
                Ok(Done::Opened(Arc::from(t), File::new(b)))
            }
            Request::Reopen(revision) => {
                // The panel may hold an old immutable snapshot. Only restore
                // editing authority after decoding the latest confirmed
                // saved version of this same binding.
                if file.pending().is_some() {
                    return Err(Failure::Pending);
                }
                let expected = file.version().ok_or(Failure::Pending)?;
                let (doc, binding) =
                    Binding::open(expected.path(), OptionTable, revision, &cancel)?;
                let (version, _) = binding.saved().unwrap();
                version.check_destination(&self.reserved)?;
                if version != &expected {
                    return Err(Problem::Changed.into());
                }
                version.check()?;
                let Definition::Table(table) = doc else {
                    return Err(opt::Error::WrongKind.into());
                };
                // Keep the previous binding until UI adoption. Cancellation
                // after decoding must not consume the panel's only authority.
                if file.version().as_ref() != Some(&expected) || file.pending().is_some() {
                    return Err(Failure::Mismatch);
                }
                let file = File {
                    owner: file.owner(),
                    sources: file.sources.clone(),
                    ..File::new(binding)
                };
                Ok(Done::Opened(Arc::from(table), file))
            }
            Request::Inspect(path) => {
                let session = self.session.lock().unwrap();
                Ok(Done::Inspected(inspect(&session, &path, &cancel)?))
            }
            Request::Copy(candidate, path) => {
                // A recovered copy never changes the open editor's binding.
                if let Some((p, _)) = file.pending() {
                    self.reserved.reserve(p).map_err(Problem::Io)?;
                }
                if let Some((v, _)) = file
                    .slot
                    .lock()
                    .unwrap()
                    .as_ref()
                    .ok_or(Failure::Pending)?
                    .saved()
                {
                    v.reserve(&mut self.reserved);
                }
                let mut copy = Binding::new(match candidate.preview() {
                    Definition::Table(_) => OptionTable,
                    Definition::Template(_) => opt::Kind::ParseTemplate,
                });
                let save = candidate.copy(&mut copy, 1, &path, &self.reserved)?;
                let out = self.run(save)?;
                let (result, msg) = saved(&out);
                Ok(Done::Copied(File::new(copy), result, msg))
            }
            Request::SaveTemplate(template, path) => {
                let mut binding = Binding::new(opt::Kind::ParseTemplate);
                let doc = Definition::Template(template);
                let dest = if path.try_exists().map_err(Problem::Io)? {
                    Destination::Replace(&path)
                } else {
                    Destination::New(&path)
                };
                let save = binding.prepare(&doc, 1, dest, &self.reserved, |q| {
                    self.watch.0.lock().unwrap().template_changes =
                        Some((format!("{:#?}", q.previous), format!("{:#?}", q.proposed)));
                    self.confirm(q.target.path())
                })?;
                let out = self.run(save)?;
                let (result, msg) = saved(&out);
                Ok(Done::Saved(File::new(binding), result, msg))
            }
            Request::Save(table, revision, to) => {
                let doc = Definition::Table(Box::new((*table).clone()));
                let dest = match &to {
                    None => Destination::Current,
                    Some(p) if p.try_exists().map_err(Problem::Io)? => Destination::Replace(p),
                    Some(p) => Destination::New(p),
                };
                let (b, out) = file.update(|binding| {
                    let save = binding.prepare(&doc, revision, dest, &self.reserved, |q| {
                        self.confirm(q.target.path())
                    })?;
                    self.run(save)
                })?;
                let (result, msg) = saved(&out);
                Ok(Done::Saved(b, result, msg))
            }
            Request::Recheck => {
                let (target, expected) = file.pending().ok_or(Problem::InvalidIntent)?;
                let (_, version) =
                    disk::FileVersion::read(target, Codec::default().bytes, &cancel)?;
                version.check_destination(&self.reserved)?;
                let (b, revision) = file.update(|binding| {
                    if binding.pending() != Some((target, expected)) {
                        return Err(Failure::Mismatch);
                    }
                    binding.recheck(&mut self.session.lock().unwrap())
                })?;
                Ok(Done::Checked(b, revision))
            }
        }
    }

    fn confirm(&self, path: &Path) -> bool {
        let (tx, rx) = mpsc::channel();
        {
            let mut m = self.watch.0.lock().unwrap();
            if self.r.signal.cancelled() {
                return false;
            }
            m.question = Some((path.to_owned(), tx));
        }
        self.r.ctx.request_repaint();
        rx.recv().unwrap_or(false)
    }

    fn run(&mut self, save: Save<'_>) -> Result<Outcome, Failure> {
        {
            let mut m = self.watch.0.lock().unwrap();
            if self.r.signal.cancelled() {
                return Err(opt::Error::Cancelled.into());
            }
            m.ticket = Some(save.cancellation());
        }
        save.run(&mut self.session.lock().unwrap(), self.watch)
    }
}

impl File {
    // Move the binding out before waiting on the user. On failure the
    // original file remains usable. A completed request gets a fresh slot,
    // so an earlier handle can no longer act on a later revision.
    fn update<T>(
        &self,
        run: impl FnOnce(&mut Binding) -> Result<T, Failure>,
    ) -> Result<(Self, T), Failure> {
        let mut b = self.slot.lock().unwrap().take().ok_or(Failure::Pending)?;
        match run(&mut b) {
            Ok(result) => Ok((
                Self {
                    owner: self.owner,
                    sources: self.sources.clone(),
                    ..Self::new(b)
                },
                result,
            )),
            Err(e) => {
                *self.slot.lock().unwrap() = Some(b);
                Err(e)
            }
        }
    }
}

pub(crate) fn stopped() -> Message {
    msg!("已取消", "Cancelled")
}
fn failure(e: &Failure) -> Message {
    use opt::Error::*;
    match e {
        Failure::Data(Cancelled) | Failure::Unconfirmed => stopped(),
        Failure::Data(WrongKind) => msg!(
            "檔案類型不符，需為 Option Table",
            "Wrong file type. Expected an Option Table"
        ),
        Failure::Data(Unsupported(_, v)) => msg!("不支援版本 {v}", "Unsupported version {v}"),
        Failure::Data(InvalidVersion) => msg!("格式版本無效", "Invalid format version"),
        Failure::Data(DuplicateKey) => msg!("JSON 欄位重複", "Duplicate JSON key"),
        Failure::Data(Syntax(line, col) | Structure(line, col)) => msg!(
            "定義格式無效（第 {line} 行，第 {col} 欄）",
            "Invalid definition (line {line}, column {col})"
        ),
        Failure::Data(Limit(limit)) => msg!("超過限制：{limit}", "Limit exceeded: {limit}"),
        Failure::Data(Invalid(field)) => {
            msg!("定義內容無效：{field}", "Invalid definition: {field}")
        }
        Failure::Pending => msg!(
            "請先核對或另存新名稱",
            "Recheck first or save under a new name"
        ),
        Failure::Mismatch => msg!(
            "檔案不符，無法確認儲存",
            "File mismatch. Save could not be verified"
        ),
        Failure::Disk(e) => problem(e),
    }
}

fn problem(e: &Problem) -> Message {
    match e {
        Problem::Cancelled | Problem::Declined(_) => stopped(),
        Problem::Io(e) => msg!("無法存取檔案：{e}", "Cannot access file: {e}"),
        Problem::Core(e) => Message::error(e),
        Problem::Changed => msg!(
            "檔案已變更，請重新核對或另存新名稱",
            "File changed. Check again or save under a new name"
        ),
        Problem::Protected => msg!(
            "此路徑受保護，請選其他檔案",
            "Protected path. Choose a different file"
        ),
        Problem::RecoveryRequired(_) => msg!(
            "請先檢查殘留暫存檔",
            "Inspect leftover temporary files first"
        ),
        Problem::Frozen => msg!("結果不明，請重新核對", "Unknown outcome. Recheck the file"),
        Problem::Space => msg!("檔案過大或空間不足", "File too large or insufficient space"),
        _ => msg!(
            "無法安全使用該檔案，請選其他檔案",
            "Cannot safely use this file. Choose another file"
        ),
    }
}

fn saved(out: &Outcome) -> (SaveResult, Message) {
    let r = &out.disk;
    let result = match out.status {
        Status::Saved => SaveResult::Saved,
        Status::SavedWithCleanupWarning => SaveResult::SavedWithWarning,
        _ => SaveResult::NotConfirmed,
    };
    let summary = Message::new(|l| {
        let title = match &out.status {
            Status::NotSaved => l.text("未儲存", "Not saved"),
            Status::Unknown => l.text(
                "結果不明，請核對或另存新名稱",
                "Unknown outcome. Recheck or save under a new name",
            ),
            Status::WrittenPending(_) => l.text(
                "已寫出，待核對。請核對或另存新名稱",
                "Written, verification pending. Recheck or save under a new name",
            ),
            Status::Saved | Status::SavedWithCleanupWarning => l.text("已儲存", "Saved"),
        };
        let mut text = format!("{} · {}", title, source_text(&r.destination));
        if let Some(e) = &r.problem {
            text.push_str(&format!(" · {}", problem(e).get(l)));
        } else if let Status::WrittenPending(e) = &out.status {
            text.push_str(&format!(" · {}", failure(e).get(l)));
        }
        if let Some(e) = &r.sync_error {
            text.push_str(&tr!(l, " · 同步失敗：{e}", " · Sync failed: {e}"));
        }
        for (path, e) in &r.cleanup {
            text.push_str(&tr!(
                l,
                "\n清理失敗：{} · {}",
                "\nCleanup failed: {} · {}",
                source_text(path),
                problem(e).get(l)
            ));
        }
        if !r.retained.is_empty() {
            text.push_str(l.text(" · 可檢查殘留暫存檔", " · Inspect leftover temporary files"));
        }
        text
    });
    (result, summary)
}

fn inspect(
    session: &disk::Session,
    path: &Path,
    cancel: &dyn Fn() -> bool,
) -> Result<Inspection, Failure> {
    let empty = |summary| {
        Ok(Inspection {
            summary,
            candidate: None,
        })
    };
    let limit = Codec::default().bytes as u64;
    let Some(view) = session.inspect_bounded(path, limit)? else {
        return empty(msg!("未找到殘留紀錄", "No recovery record found"));
    };
    if !view.conflicts().is_empty() {
        return empty(msg!(
            "殘留紀錄與檔案不符，無法復原",
            "Recovery record conflicts with files. Cannot recover"
        ));
    }
    if cancel() {
        return Err(opt::Error::Cancelled.into());
    }
    let found = match Candidate::inspect(session, path, OptionTable) {
        Err(Failure::Data(opt::Error::WrongKind)) => {
            Candidate::inspect(session, path, opt::Kind::ParseTemplate)
        }
        other => other,
    };
    let candidate = match found {
        Ok(Some(c)) => c,
        Ok(None) => {
            return empty(if view.published() {
                msg!(
                    "主檔已寫出，無可復原的暫存副本",
                    "File already published. No temporary copy to recover"
                )
            } else {
                msg!(
                    "找到殘留紀錄，沒有完整的暫存副本",
                    "Recovery record found without a complete temporary copy"
                )
            });
        }
        Err(e) => {
            let reason = failure(&e);
            return empty(msg!(
                l,
                "暫存副本無法復原：{}",
                "Cannot recover temporary copy: {}",
                reason.get(l)
            ));
        }
    };
    let to = candidate.preview();
    let kind = match to {
        Definition::Table(_) => OptionTable,
        Definition::Template(_) => opt::Kind::ParseTemplate,
    };
    let main = if let Some(expected) = view.target() {
        match Binding::open(path, kind, 0, cancel) {
            Ok((t, b)) if b.saved().unwrap().0.version() == expected => Ok(t),
            Err(Failure::Data(opt::Error::Cancelled)) => return Err(opt::Error::Cancelled.into()),
            Err(e) => Err(failure(&e)),
            _ => return Err(Problem::Changed.into()),
        }
    } else {
        Err(msg!("不存在", "Missing"))
    };
    if session.inspect_bounded(path, limit)?.as_ref() != Some(&view) {
        return Err(Problem::Changed.into());
    }
    let summary = Message::new(|l| {
        let describe = |doc: &Definition| {
            let Definition::Table(t) = doc else {
                let Definition::Template(t) = doc else {
                    unreachable!()
                };
                return tr!(
                    l,
                    "{} · 模板欄位 {}",
                    "{} · Template columns {}",
                    t.name,
                    t.columns.len()
                );
            };
            let mut chars = t.name.chars().map(|c| if c.is_control() { ' ' } else { c });
            let mut name: String = chars.by_ref().take(80).collect();
            if chars.next().is_some() {
                name.push('…');
            }
            let features = t.features.len();
            let options = t.features.iter().map(|f| f.options.len()).sum::<usize>();
            let pending = t
                .reviews
                .iter()
                .filter(|r| r.status == opt::Status::Pending)
                .count();
            tr!(
                l,
                "{name} · 功能 {features} · 選項 {options} · 待確認 {pending}",
                "{name} · Features {features} · Options {options} · Pending {pending}"
            )
        };
        let from = match &main {
            Ok(t) => {
                let diff = if t == to {
                    l.text("內容相同", "Identical content")
                } else {
                    l.text("內容不同", "Content differs")
                };
                format!("{} · {diff}", describe(t))
            }
            Err(e) => e.get(l).to_owned(),
        };
        tr!(
            l,
            "主檔：{from}\n復原副本：{}",
            "Main file: {from}\nRecovery copy: {}",
            describe(to)
        )
    });
    Ok(Inspection {
        summary,
        candidate: Some(Arc::new(candidate)),
    })
}

#[cfg(test)]
mod tests;
