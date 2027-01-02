// Selection intents expire before acceptance. Once accepted the worker owns
// the fixed read source and the workspace must always collect its report.
use super::*;
pub(crate) mod save;
use bineditor_tool_core::{output as out, safe_output as disk};
use save::*;
use std::{collections::VecDeque, sync::mpsc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub tab: u64,
    core: u64,
    version: u64,
    activation: u64,
    selection: u64,
    pub range: ByteRange,
    external: u64,
    pub comparison: Option<ComparisonOrigin>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ComparisonOrigin {
    page: u64,
    revision: u64,
    freshness: u64,
    active: usize,
    other: u64,
    other_external: u64,
    bases: [u64; 2],
    pub side: usize,
    pub aligned: ByteRange,
}
impl Key {
    pub(super) fn related(self, close: Close) -> bool {
        !matches!(close, Close::Page(id) if id != self.tab && !self.comparison.is_some_and(|c| id == c.page || id == c.other))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Spec {
    pub key: Key,
    pub target: out::Target,
    pub path: PathBuf,
    pub verify: bool,
    pub gap_fill_draft: String,
    pub serial: u64,
}
pub(crate) struct Prompt {
    pub id: u64,
    pub path: PathBuf,
    pub reason: disk::Reason,
    pub version: Option<disk::Version>,
    answer: mpsc::Sender<bool>,
}
#[derive(Default)]
pub(crate) struct Monitor {
    pub prompt: Option<Prompt>,
    pub progress: Option<disk::Progress>,
    ticket: Option<disk::Cancellation>,
    cancelled: bool,
}
impl Monitor {
    pub fn cancellable(&self) -> bool {
        self.ticket.as_ref().is_some_and(|t| t.can_cancel())
    }
    fn cancel(&mut self) {
        if self.ticket.as_ref().is_some_and(|t| t.cancel()) {
            self.cancelled = true;
            self.prompt = None;
        }
    }
}
struct Watch(Arc<Mutex<Monitor>>, egui::Context);
impl disk::Observer for Watch {
    fn confirm(&mut self, q: disk::Question) -> bool {
        if !matches!(
            q.reason,
            disk::Reason::ResidentSnapshot
                | disk::Reason::KeepStartRecords
                | disk::Reason::Overwrite
                | disk::Reason::External
                | disk::Reason::Recreate
        ) {
            return false;
        }
        let (answer, rx) = mpsc::channel();
        {
            let mut m = self.0.lock().unwrap();
            if !m.cancellable() {
                return false;
            }
            m.prompt = Some(Prompt {
                id: operation_id(),
                reason: q.reason,
                path: q.path.into(),
                version: q.current.cloned(),
                answer,
            });
        }
        self.1.request_repaint();
        rx.recv().unwrap_or(false)
    }
    fn progress(&mut self, p: disk::Progress) {
        self.0.lock().unwrap().progress = Some(p)
    }
}
pub(crate) struct Found(pub PathBuf, pub disk::Recovery);
pub(crate) enum ActionRequest {
    Delete(Option<disk::Role>),
    Rescue(disk::Role, PathBuf),
}
enum Done {
    Planned(Box<Prepared>, bool),
    Saved(Box<Saved>),
    Preview(Box<Spec>, Box<out::Plan>),
    Report(Box<disk::Report>, bool),
    Inspect(PathBuf, Option<Box<disk::Recovery>>, Option<bool>),
    Error(Message, bool),
}
type JobResult = Result<Done, disk::Problem>;
pub(crate) struct Running {
    pub key: Option<Key>,
    pub save: Option<Save>,
    pub path: PathBuf,
    pub monitor: Arc<Mutex<Monitor>>,
    pub preview: bool,
    job: Task<JobResult>,
}
pub(crate) enum Activity {
    Cancellable,
    Cancelling,
    Finalizing,
    Checking,
}
impl Running {
    pub fn target(&self) -> Option<u64> {
        self.save.map(|k| k.id).or_else(|| self.key.map(|k| k.tab))
    }
    pub fn show_progress(&self) -> bool {
        self.elapsed() >= Duration::from_millis(300) && !self.job.finished()
    }
    pub fn activity(&self) -> Activity {
        let m = self.monitor.lock().unwrap();
        if m.cancelled || self.preview && self.job.signal.cancelled() {
            Activity::Cancelling
        } else if self.preview || m.cancellable() {
            Activity::Cancellable
        } else if m.ticket.is_some() {
            Activity::Finalizing
        } else {
            Activity::Checking
        }
    }
    pub fn id(&self) -> u64 {
        self.job.signal.id
    }
    pub fn elapsed(&self) -> Duration {
        self.job.signal.since.elapsed()
    }
    pub fn related(&self, c: Close) -> bool {
        self.key.map_or_else(
            || !matches!(c,Close::Page(id) if self.target()!=Some(id)),
            |k| k.related(c),
        )
    }
    pub fn cancel(&self) {
        if self.preview {
            self.job.cancel()
        }
        self.monitor.lock().unwrap().cancel()
    }
    pub fn can_cancel(&self) -> bool {
        matches!(self.activity(), Activity::Cancellable)
    }
}
#[derive(Default)]
pub(crate) struct Output {
    pub saves: Saves,
    pub(super) session: Arc<Mutex<disk::Session>>,
    pub running: Option<Running>,
    pub ready: Option<(Spec, out::Plan)>,
    pub found: VecDeque<Found>,
    pub frozen: Vec<PathBuf>,
    pub completed: Option<Message>,
    #[cfg(test)]
    pub last_core_options: Option<(bool, bool)>,
    opened: Arc<Mutex<VecDeque<Result<Found, Message>>>>,
    pub(super) disabled: bool,
}
impl Output {
    pub(super) fn open_probe(&self, path: PathBuf) -> impl FnOnce() + use<> {
        let session = self.session.clone();
        let queue = self.opened.clone();
        move || {
            let Ok(session) = session.lock() else { return };
            match session.inspect_recovery(&path) {
                Ok(None) => {}
                Ok(Some(v)) => queue.lock().unwrap().push_back(Ok(Found(path, v))),
                Err(e) => queue.lock().unwrap().push_back(Err(problem(&path, &e))),
            }
        }
    }
    pub(super) fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.cancel();
            let _ = r.job.join.join();
        }
    }
}
fn problem(path: &Path, e: &disk::Problem) -> Message {
    use disk::Problem::*;
    Message::new(|l| {
        format!(
            "{} · {} · {e:?}",
            source_text(path),
            match e {
                Protected => l.text("受保護，請另選新檔", "Protected. Choose a new file"),
                Changed => l.text("版本已變更，請重查", "Version changed. Check again"),
                Frozen => l.text("結果未明，請重查", "Outcome unknown. Recheck"),
                Declined(_)
                | Cancelled
                | Core(Error::Cancelled)
                | Plan(out::Problem::Core(Error::Cancelled)) => l.text("已停止", "Stopped"),
                Stream(f)
                    if f.final_check.is_none()
                        && matches!(f.problem, out::Problem::Core(Error::Cancelled)) =>
                    l.text("已取消", "Cancelled"),
                _ => l.text(
                    "作業失敗，請檢查路徑與檔案",
                    "Operation failed. Check the path and file"
                ),
            }
        )
    })
}
fn summary(r: &disk::Report) -> Message {
    use disk::State::*;
    Message::new(|l| {
        let label = match r.state {
            Success => l.text("匯出完成", "Export complete"),
            SuccessWithWarning => l.text("已寫入，清理有警告", "Written with cleanup warning"),
            Unknown => l.text("結果不明，請重查", "Unknown outcome. Recheck"),
            OriginalDisplaced => l.text(
                "原件已移位，請檢查恢復紀錄",
                "Original displaced. Inspect recovery",
            ),
            PublishedWithIssue => l.text(
                "已建立或替換檔案，但發生問題，請檢查",
                "File created or replaced with issues. Check the file",
            ),
            _ if r.cancelled => l.text(
                "已取消，未建立或替換目標檔",
                "Cancelled before creating or replacing the destination",
            ),
            _ => l.text("未建立或替換目標檔", "Destination not created or replaced"),
        };
        let mut s = format!("{label} · {}", source_text(&r.destination));
        if let Some(b) = &r.backup {
            s.push_str(&format!(
                " · {} {:?} {:?}",
                source_text(&b.path),
                b.state,
                b.errors
            ));
        }
        if let Some(e) = &r.problem {
            s.push_str(&format!(" · {}", problem(&r.destination, e).get(l)))
        }
        if let Some(e) = &r.source_error {
            s.push_str(&format!(" · {}", l.error(e)))
        }
        if let Some(e) = &r.sync_error {
            s.push_str(&format!(" · {} {e}", l.text("同步", "Sync")))
        }
        for (p, e) in r.cleanup.iter().chain(&r.observed.errors) {
            s.push_str(&format!(" · {} {e:?}", source_text(p)))
        }
        for p in r.retained.iter().chain(&r.journal) {
            s.push_str(&format!(
                " · {} {}",
                l.text("請查核", "Inspect"),
                source_text(p)
            ))
        }
        s
    })
}
impl Workspace {
    pub fn export_checking(&self, key: Key) -> bool {
        if key.comparison.is_some() {
            return self.comparison_rechecking();
        }
        self.active_tab().is_some_and(|t| {
            t.id == key.tab && t.core_id == key.core && t.checking_capacity() && !t.invalid
        })
    }
    pub fn export_key(&self) -> Option<Key> {
        if self.comparison_active() {
            return self.export_side(self.comparison()?.view.side);
        }
        let t = self.active_tab()?;
        if t.invalid
            || t.error.is_some()
            || t.defined == 0
            || (t.permission == Permission::CapacityReadOnly && t.check != 0)
            || self.output.disabled
        {
            return None;
        }
        let range = t.position.selection?.range();
        if t.selection_defined() == Some(0)
            || range.len() == 1 && matches!(t.status_cell(range.start()), Cell::Gap | Cell::Outside)
        {
            return None;
        }
        Some(Key {
            tab: t.id,
            core: t.core_id,
            version: t.version,
            activation: self.tab_revision,
            selection: t.position.selection_revision(),
            range,
            external: t.external_epoch,
            comparison: None,
        })
    }

    pub fn export_side(&self, side: usize) -> Option<Key> {
        if !self.comparison_active() || !self.compare_valid() || self.comparison_rechecking() {
            return None;
        }
        self.comparison_origin(side)
    }

    // The round owns both source keys (including document versions).
    // A focus check can retire permission without changing this selection.
    fn comparison_origin(&self, side: usize) -> Option<Key> {
        let c = self.comparison()?;
        let aligned = c.view.selection_for(side)?.range();
        let range = c.keys[side].original_range(aligned)?;
        let source = |i: usize| {
            self.tabs
                .iter()
                .find(|t| t.id == c.pair.ids[i] && !t.invalid && t.error.is_none())
        };
        let t = source(side)?;
        let other = source(1 - side)?;
        if self.output.disabled
            || t.defined == 0
            || self.compare_defined(side, aligned) == Some(0)
            || range.len() == 1
                && matches!(
                    self.compare_cell(side, aligned.start()),
                    Cell::Gap | Cell::Outside
                )
        {
            return None;
        }
        Some(Key {
            tab: t.id,
            core: t.core_id,
            version: t.version,
            activation: self.tab_revision,
            selection: c.view.selection_epoch,
            range,
            external: t.external_epoch,
            comparison: Some(ComparisonOrigin {
                page: c.page_id,
                revision: c.revision(),
                freshness: c.gesture_freshness(),
                active: c.view.side,
                other: other.id,
                other_external: other.external_epoch,
                bases: c.pair.bases,
                side,
                aligned,
            }),
        })
    }
    pub fn refresh_draft(&self, mut key: Key) -> Option<Key> {
        if let Some(ref mut origin) = key.comparison {
            if !self.comparison_active() || !self.compare_round_valid() {
                return None;
            }
            origin.freshness = self.comparison()?.gesture_freshness();
            if self.comparison_origin(origin.side) != Some(key) {
                return None;
            }
        }
        Some(key)
    }
    pub fn current_export(&self, key: Key) -> bool {
        key.comparison
            .map_or_else(|| self.export_key(), |c| self.export_side(c.side))
            == Some(key)
    }
    pub fn export_tab(&self, key: Key) -> Option<&Tab> {
        self.tabs
            .iter()
            .find(|t| t.id == key.tab && t.core_id == key.core)
    }
    pub(super) fn export_borrowed(&self, key: Key) -> bool {
        self.export_tab(key).is_some_and(|t| t.doc.is_none())
    }
    pub fn answer_output(&mut self, id: u64, yes: bool) {
        if let Some(r) = &self.output.running {
            let mut m = r.monitor.lock().unwrap();
            if m.prompt.as_ref().is_some_and(|q| q.id == id) {
                let q = m.prompt.take().unwrap();
                let _ = q.answer.send(
                    yes && r.save.map_or_else(
                        || {
                            r.key.map_or_else(
                                || self.export_key().is_none(),
                                |k| self.current_export(k),
                            )
                        },
                        |k| self.tabs.iter().any(|t| k.matches(t)),
                    ),
                );
            }
        }
    }
    fn launch_output(
        &mut self,
        ctx: &egui::Context,
        key: Option<Key>,
        path: PathBuf,
        preview: bool,
        ticket: Option<disk::Cancellation>,
        run: impl FnOnce(&mut disk::Session, &mut Watch, &Signal) -> JobResult + Send + 'static,
    ) {
        let session = self.output.session.clone();
        let monitor = Arc::new(Mutex::new(Monitor {
            ticket,
            ..Default::default()
        }));
        let mut watch = Watch(monitor.clone(), ctx.clone());
        let probe = self.output.open_probe(path.clone());
        let root = self.state_root.clone();
        let destination = path.clone();
        match task(ctx, "selection-output", move |control| {
            if crate::layout::reserved(root.as_deref(), &destination) {
                return Err(disk::Problem::Protected);
            }
            let result = run(&mut session.lock().unwrap(), &mut watch, &control.signal);
            // Inspect before releasing this worker slot. A waiting request
            // must not displace recovery or cause a write to be replayed.
            if let Some(r) = match &result {
                Ok(Done::Report(r, _)) => Some(r),
                Ok(Done::Saved(s)) => Some(&s.report),
                _ => None,
            } && matches!(r.problem, Some(disk::Problem::RecoveryRequired(_)))
            {
                probe();
            }
            result
        }) {
            Ok(job) => {
                if !preview && let Some(k) = key {
                    self.tabs
                        .iter_mut()
                        .find(|t| t.id == k.tab)
                        .unwrap()
                        .edit_busy = true;
                }
                self.output.running = Some(Running {
                    key,
                    save: None,
                    path,
                    monitor,
                    preview,
                    job,
                })
            }
            Err(e) => {
                self.unseen_transfer_failure(msg!("無法啟動工作 {e}", "Cannot start worker {e}"))
            }
        }
    }
    pub fn preview_export(&mut self, s: Spec, replace: Option<u64>, ctx: &egui::Context) {
        if self.edit_blocked() || self.waiting_full() || !self.current_export(s.key) {
            return;
        }
        if self.open_incumbent() || self.export_borrowed(s.key) {
            if replace.is_some() && (replace != self.incumbent() || !self.can_replace()) {
                return;
            }
            self.queued = Some(Waiting {
                path: s.path.clone(),
                serial: s.serial,
                action: Action::Export(s),
            });
            if replace.is_some() {
                self.cancel_incumbent()
            }
            return;
        }
        self.start_export_preview(s, ctx)
    }
    pub(super) fn start_export_preview(&mut self, s: Spec, ctx: &egui::Context) {
        if !self.current_export(s.key) {
            self.stale_export();
            return;
        }
        let Some(doc) = self.export_tab(s.key).and_then(|t| t.doc.as_ref()) else {
            self.stale_export();
            return;
        };
        let req = match doc.output_request(out::Scope::Selection(s.key.range), s.target) {
            Ok(q) => q,
            Err(e) => {
                self.record_failure(Message::error(&e));
                return;
            }
        };
        self.output.ready = None;
        self.launch_output(
            ctx,
            Some(s.key),
            s.path.clone(),
            true,
            None,
            move |session, watch, signal| {
                if let Some(found) = session.inspect_recovery(&s.path)? {
                    return Ok(Done::Inspect(s.path, Some(Box::new(found)), None));
                }
                match req.plan(&mut |p| {
                    watch.0.lock().unwrap().progress = Some(disk::Progress {
                        stage: disk::Stage::Inspect,
                        bytes: p.done,
                        total: p.total,
                    });
                    signal.cancelled()
                }) {
                    Ok(plan) => Ok(Done::Preview(Box::new(s), Box::new(plan))),
                    Err(e) => Ok(Done::Error(
                        msg!(
                            "無法預覽，請檢查選區及位址 {e:?}",
                            "Cannot preview. Check selection and address {e:?}"
                        ),
                        e.final_check.is_some()
                            || matches!(e.problem, out::Problem::Core(Error::SourceChanged)),
                    )),
                }
            },
        )
    }
    fn stale_export(&mut self) {
        self.record_failure(msg!(
            "選區或來源已變，請重新預覽",
            "Selection or source unavailable. Preview again"
        ))
    }
    fn reservations(&self) -> impl FnOnce() -> disk::Reservations + use<> {
        self.reservations_except(None)
    }
    fn reservations_except(
        &self,
        except: Option<u64>,
    ) -> impl FnOnce() -> disk::Reservations + use<> {
        let sources: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| Some(t.id) != except)
            .filter_map(|t| t.source.clone())
            .collect();
        let root = self.state_root.clone();
        let option_files = self.option_files.clone();
        let option_pending = self.option_pending_paths.clone();
        move || {
            let mut res = disk::Reservations::default();
            if let Some(root) = root {
                for name in crate::layout::RESERVED_FILES {
                    let _ = res.reserve(&root.join(name));
                }
            }
            for s in sources {
                res.protect(&s)
            }
            for (_, v) in option_files {
                v.reserve(&mut res);
            }
            for (_, path) in option_pending {
                let _ = res.reserve(&path);
            }
            res
        }
    }
    pub fn send_export(&mut self, s: &Spec, ctx: &egui::Context) {
        let Some((old, plan)) = self.output.ready.take() else {
            return;
        };
        if old != *s || !self.current_export(s.key) {
            self.stale_export();
            return;
        }
        if self.export_borrowed(s.key) || self.open_incumbent() {
            self.preview_export(old, None, ctx);
            return;
        }
        if !self.large_available() {
            self.stale_export();
            return;
        }
        let Some(doc) = self.export_tab(s.key).and_then(|t| t.doc.as_ref()) else {
            self.stale_export();
            return;
        };
        let Ok(work) = doc.selection_export(plan, s.path.clone(), s.verify) else {
            self.stale_export();
            return;
        };
        #[cfg(test)]
        {
            self.output.last_core_options = Some((s.verify, false));
        }
        let res = self.reservations();
        self.launch_output(
            ctx,
            Some(s.key),
            s.path.clone(),
            false,
            Some(work.cancellation()),
            move |session, w, _| {
                let (r, bad) = work.write(session, &res(), w);
                Ok(Done::Report(Box::new(r), bad))
            },
        )
    }
    pub fn inspect_output(&mut self, path: PathBuf, recheck: bool, ctx: &egui::Context) {
        if !self.large_available() || self.output.disabled {
            return;
        }
        self.launch_output(
            ctx,
            None,
            path.clone(),
            false,
            None,
            move |session, w, _| {
                if recheck {
                    let e = session.recheck(&path, w)?;
                    if let Some((_, err)) = e.errors.into_iter().next() {
                        return Err(err);
                    }
                }
                Ok(Done::Inspect(
                    path.clone(),
                    session.inspect_recovery(&path)?.map(Box::new),
                    recheck.then(|| session.frozen_target(&path)),
                ))
            },
        )
    }
    pub fn recover(&mut self, action: ActionRequest, ctx: &egui::Context) {
        if !self.large_available() || self.output.disabled {
            return;
        }
        let Some(Found(path, v)) = self.output.found.pop_front() else {
            return;
        };
        let res = self.reservations();
        let dest = match &action {
            ActionRequest::Rescue(_, p) => p.clone(),
            _ => path.clone(),
        };
        self.launch_output(ctx, None, dest, false, None, move |session, w, _| {
            let res = res();
            if !v.conflicts().is_empty() {
                return Err(disk::Problem::Protected);
            }
            match action {
                ActionRequest::Delete(role) => {
                    v.confirm_delete(role, &res)?;
                    let next = session.inspect_recovery(&path)?;
                    Ok(Done::Inspect(path, next.map(Box::new), None))
                }
                ActionRequest::Rescue(role, to) => {
                    let req = v.rescue_request(role, &to);
                    w.0.lock().unwrap().ticket = Some(req.cancellation());
                    Ok(Done::Report(Box::new(session.rescue(req, &res, w)), false))
                }
            }
        })
    }
}
impl Workspace {
    fn show_recovery(&mut self, f: Found) {
        self.output.found.retain(|v| v.0 != f.0);
        self.output.found.push_back(f);
    }
    pub(super) fn poll_output(&mut self, ctx: &egui::Context) {
        self.collect_output(ctx);
        let events = std::mem::take(&mut *self.output.opened.lock().unwrap());
        for event in events {
            match event {
                Ok(f) => self.show_recovery(f),
                Err(e) => self.unseen_transfer_failure(e),
            }
        }
    }
    fn collect_output(&mut self, ctx: &egui::Context) {
        if let Some(Waiting {
            action: Action::Export(s),
            ..
        }) = &self.queued
            && !self.current_export(s.key)
        {
            self.queued = None;
            self.stale_export();
        }
        let Some(w) = &self.output.running else {
            return;
        };
        if let Some(key) = w.key {
            let stale = !self.current_export(key);
            if self.tabs.iter().any(|t| t.id == key.tab && t.invalid)
                || stale && (w.preview || w.monitor.lock().unwrap().prompt.is_some())
            {
                w.cancel()
            }
        }
        if !w.job.finished() {
            return;
        }
        let w = self.output.running.take().unwrap();
        let cancelled = w.job.signal.cancelled();
        let closing_related = self.closing.is_some_and(|c| w.related(c));
        let prompt_related = self.close_prompt.is_some_and(|c| w.related(c));
        let done = w.job.join.join();
        let mut failed = true;
        let mut invalid = false;
        if let Some(k) = w.key
            && let Some(t) = self
                .tabs
                .iter_mut()
                .find(|t| t.id == k.tab && t.core_id == k.core)
        {
            if !w.preview {
                t.edit_busy = false
            }
            if t.permission == Permission::CapacityReadOnly
                && matches!(done, Ok(Ok(Done::Report(_, true) | Done::Error(_, true))))
            {
                t.invalidate();
                if let Some(c) = self
                    .comparison
                    .as_mut()
                    .filter(|c| c.pair.ids.contains(&k.tab))
                {
                    c.clear_round()
                }
            }
            if t.invalid {
                invalid = true;
                self.unseen_transfer_failure(msg!(
                    "來源失效或暫停，請重查或重新載入",
                    "Source invalid or paused. Recheck or reload"
                ))
            }
        }
        if let Some(k) = w.save
            && let Some(t) = self.tabs.iter_mut().find(|t| t.id == k.id)
        {
            t.edit_busy = false
        }
        match done {
            Ok(Ok(Done::Planned(p, waited))) => {
                if !cancelled {
                    if p.to.is_some() || waited {
                        self.output.saves.ready = Some(*p)
                    } else {
                        self.send_save(*p, ctx)
                    }
                    failed = self.output.running.is_none() && self.output.saves.ready.is_none()
                }
            }
            Ok(Ok(Done::Saved(s))) => failed = !self.collect_save(w.save.unwrap(), *s, ctx),

            Err(_) => {
                self.output.disabled = true;
                self.unseen_transfer_failure(msg!(
                    "工作異常，結果未明，已停用寫入",
                    "Worker failed. Outcome unknown, writes disabled"
                ))
            }
            Ok(Err(e)) => {
                // Only a failed planning attempt can return an editable draft.
                if w.preview
                    && !cancelled
                    && matches!(
                        e,
                        disk::Problem::Io(_)
                            | disk::Problem::Unsafe
                            | disk::Problem::Plan(out::Problem::Core(_))
                    )
                    && let Some(k) = w.save
                    && let Some((generation, _)) = k.draft
                    && self.valid_save(k)
                {
                    self.output.saves.failed_draft = Some(generation);
                }
                self.unseen_transfer_failure(problem(&w.path, &e))
            }
            Ok(Ok(Done::Error(e, _))) => self.unseen_transfer_failure(e),
            Ok(Ok(Done::Preview(s, p))) => {
                if !cancelled && self.current_export(s.key) {
                    self.output.ready = Some((*s, *p));
                    failed = false
                } else if !cancelled {
                    self.stale_export()
                }
            }
            Ok(Ok(Done::Inspect(path, result, frozen))) => {
                if frozen == Some(false) {
                    self.output.frozen.retain(|p| p != &path)
                }
                if let Some(v) = result {
                    self.show_recovery(Found(path, *v))
                } else if frozen == Some(true) {
                    self.unseen_transfer_failure(problem(&path, &disk::Problem::Frozen))
                } else {
                    self.success(msg!(
                        "檢查完成，沒有待處理的紀錄",
                        "Checked. No pending record"
                    ));
                    failed = false
                }
            }
            Ok(Ok(Done::Report(r, _))) => {
                if w.key.is_some()
                    && matches!(
                        r.state,
                        disk::State::Success
                            | disk::State::SuccessWithWarning
                            | disk::State::PublishedWithIssue
                    )
                {
                    self.remember(3, &r.destination);
                }
                let message = summary(&r);
                self.output.completed = None;
                if r.state == disk::State::Success {
                    // An unread error outlives the normal success timeout.
                    if self.failure.is_some() {
                        self.output.completed = Some(message.clone());
                    }
                    self.success(message);
                    failed = false
                } else {
                    if r.state == disk::State::Unknown
                        && !self.output.frozen.contains(&r.destination)
                    {
                        self.output.frozen.push(r.destination.clone())
                    }
                    self.unseen_transfer_failure(message)
                }
                if matches!(r.problem, Some(disk::Problem::RecoveryRequired(_))) {
                    self.closing = None;
                    self.close_prompt = None;
                }
            }
        }
        if let Some(k) = w.save
            && (self.output.saves.ready.is_some() || self.output.saves.follow.is_some())
            && self
                .closing
                .or(self.close_prompt)
                .is_some_and(|c| !matches!(c,Close::Page(page) if page!=k.id))
        {
            // A new destination needs a fresh decision, including a new close request.
            self.closing = None;
            self.close_prompt = None;
        }
        if self.output.saves.batch.saving
            && w.save.is_some_and(|k| {
                self.output
                    .saves
                    .batch
                    .current
                    .is_some_and(|item| item.id == k.id)
            })
        {
            if failed {
                self.stop_batch()
            } else if self.output.running.is_none()
                && self.output.saves.ready.is_none()
                && self.output.saves.follow.is_none()
                && self.output.saves.batch.warning.is_none()
            {
                self.next_file(false)
            }
        }
        if failed || invalid {
            if closing_related {
                self.closing = None
            }
            if prompt_related {
                self.close_prompt = None
            }
        }
        ctx.request_repaint()
    }
}
#[cfg(test)]
mod tests;
