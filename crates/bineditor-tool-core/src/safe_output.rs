//! One synchronous transaction per workspace. Keep the same Session and reserve
//! all other open, incoming and auxiliary paths for the entire call. Changing
//! the reservation or request requires cancelling and waiting for completion.
//! Existing-name replacement has a residual race with external writers between
//! the last check and the OS call. Recovery never adopts a document.
use crate::{
    Document, Error, FileIdentity, Permission, SourceInfo,
    output::{self, Effect, Plan, Scope},
    source::{self, directory_id, identity},
};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::SystemTime,
};
mod adoption;
pub use adoption::{Adoption, Handoff, PendingSave, SaveResult, SaveWork};
mod backup;
mod bytes;
pub use bytes::{ByteRequest, FileVersion, OutputProof};
mod files;
mod recovery;
pub use backup::Backup;
use recovery::Journal;
pub use recovery::{Recovery, Remnant, RescueRequest, Role};

#[cfg(unix)]
#[path = "safe_output/linux.rs"]
mod os;
#[cfg(windows)]
#[path = "safe_output/windows.rs"]
mod os;
use files::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Inspect,
    Source,
    Target,
    Create,
    Generate,
    Flush,
    Sync,
    Close,
    Verify,
    Integrity,
    Ready,
    Publish,
    Directory,
    Reconcile,
    Backup,
    BackupSync,
    BackupPublished,
    BackupVerified,
    Published,
}
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    pub stage: Stage,
    pub bytes: u64,
    pub total: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Overwrite,
    External,
    Recreate,
    ResidentSnapshot,
    KeepStartRecords,
}
#[derive(Debug)]
pub struct Question<'a> {
    pub reason: Reason,
    pub path: &'a Path,
    pub current: Option<&'a Version>,
    pub preview: &'a output::Preview,
}
pub trait Observer {
    fn confirm(&mut self, _: Question<'_>) -> bool {
        false
    }
    fn progress(&mut self, _: Progress) {}
}
impl Observer for () {}
#[derive(Debug)]
pub enum Intent {
    Save,
    SaveAs(PathBuf),
    Export(PathBuf),
}
#[derive(Debug, Default)]
pub struct Options {
    pub verify: bool,
    pub backup: bool,
}
#[derive(Debug)]
pub enum Problem {
    Io(io::Error),
    Core(Error),
    Plan(output::Problem),
    Stream(Box<output::Failure>),
    Cancelled,
    Declined(Reason),
    UseSave,
    ChooseDestination,
    InvalidIntent,
    Protected,
    Changed,
    Unsafe,
    Space,
    Frozen,
    RecoveryRequired(PathBuf),
}
impl From<io::Error> for Problem {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<Error> for Problem {
    fn from(e: Error) -> Self {
        Self::Core(e)
    }
}
type Result<T> = std::result::Result<T, Problem>;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Unchanged,
    NotPublished,
    OriginalDisplaced,
    PublishedWithIssue,
    Unknown,
    Success,
    SuccessWithWarning,
}
#[derive(Debug, Default)]
pub struct Evidence {
    pub target: Option<Version>,
    pub candidate: Option<Version>,
    pub rescue: Option<Version>,
    pub errors: Vec<(PathBuf, Problem)>,
}
#[derive(Debug)]
pub struct Report {
    pub backup: Option<Backup>,
    pub journal: Option<PathBuf>,
    pub state: State,
    pub destination: PathBuf,
    pub stage: Stage,
    pub problem: Option<Problem>,
    pub source_error: Option<Error>,
    pub cancelled: bool,
    pub cleanup: Vec<(PathBuf, Problem)>,
    pub retained: Vec<PathBuf>,
    pub accepted: u64,
    pub digest: Option<[u8; 32]>,
    pub previous: Option<Version>,
    pub observed: Evidence,
    /// True only when publication is supported by evidence. Consult state for ambiguity.
    pub published: bool,
    pub os_success: Option<bool>,
    pub sync_error: Option<io::Error>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub id: FileIdentity,
    pub length: u64,
    pub modified: SystemTime,
    pub created: Option<SystemTime>,
    pub digest: [u8; 32],
    stamp: Stamp,
}

const OPEN: u8 = 0;
const CANCEL: u8 = 1;
const COMMIT: u8 = 2;
const DONE: u8 = 3;
#[derive(Default)]
struct Ticket(Arc<AtomicU8>);
#[derive(Clone)]
pub struct Cancellation(Arc<AtomicU8>);
impl Ticket {
    fn cancellation(&self) -> Cancellation {
        Cancellation(self.0.clone())
    }
    fn check(&self) -> Result<()> {
        if self.0.load(Ordering::Acquire) == CANCEL {
            Err(Problem::Cancelled)
        } else {
            Ok(())
        }
    }
    fn commit(&self) -> Result<()> {
        self.0
            .compare_exchange(OPEN, COMMIT, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| Problem::Cancelled)
    }
}
impl Cancellation {
    pub fn can_cancel(&self) -> bool {
        self.0.load(Ordering::Acquire) == OPEN
    }
    /// True only for the request winning the single transition out of preparation.
    pub fn cancel(&self) -> bool {
        self.0
            .compare_exchange(OPEN, CANCEL, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}
#[derive(Default)]
pub struct Session {
    frozen: Vec<Pending>,
}
#[derive(Default, Clone)]
pub struct Reservations(Vec<Protected>);
impl Reservations {
    pub fn reserve(&mut self, path: &Path) -> io::Result<()> {
        let p = std::path::absolute(path)?;
        let id = match fs::metadata(&p) {
            Ok(m) if m.is_file() => Some(identity(&File::open(&p)?)?),
            Ok(_) => None,
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        self.0.push(Protected::new(&p, id, None));
        Ok(())
    }
    pub fn protect(&mut self, s: &SourceInfo) {
        self.0.extend(protection(s))
    }
}
struct Work<'a> {
    observer: &'a mut dyn Observer,
    ticket: Ticket,
    report: Report,
    scan_limit: u64,
    adopt: bool,
    model: Option<crate::document::SavedModel>,
}
impl Work<'_> {
    fn finish(mut self, result: Result<()>) -> Report {
        if let Err(e) = result {
            self.report.problem = Some(e)
        }
        self.report.cancelled = self.ticket.0.swap(DONE, Ordering::AcqRel) == CANCEL;
        if self.report.cancelled && self.report.problem.is_none() {
            self.report.state = State::NotPublished;
            self.report.problem = Some(Problem::Cancelled)
        }
        self.report
    }
    fn step(&mut self, stage: Stage, bytes: u64, total: u64) -> Result<()> {
        self.report.stage = stage;
        self.observer.progress(Progress {
            stage,
            bytes,
            total,
        });
        self.ticket.check()
    }
    fn ask(
        &mut self,
        plan: &Plan,
        reason: Reason,
        path: &Path,
        current: Option<&Version>,
    ) -> Result<()> {
        if !self.observer.confirm(Question {
            reason,
            path,
            current,
            preview: plan.preview(),
        }) {
            return Err(Problem::Declined(reason));
        }
        self.ticket.check()
    }
}
impl Session {
    pub fn write(
        &mut self,
        doc: &Document,
        request: Request,
        reserved: &Reservations,
        observer: &mut dyn Observer,
    ) -> Report {
        self.run_write(doc, request, reserved, observer, false).0
    }
    fn run_write(
        &mut self,
        doc: &Document,
        request: Request,
        reserved: &Reservations,
        observer: &mut dyn Observer,
        adopt: bool,
    ) -> (Report, Option<crate::document::SavedModel>) {
        let Request {
            plan,
            intent,
            options,
            ticket,
        } = request;
        let source = doc.source_opt();
        let path = match &intent {
            Intent::Save => source.map(|s| s.path().to_owned()).unwrap_or_default(),
            Intent::Export(p) | Intent::SaveAs(p) => p.clone(),
        };
        let mut w = Work::new(observer, ticket, path);
        w.adopt = adopt;
        let result = self.prepare(doc, &plan, intent, options, reserved, &mut w);
        let model = w.model.take();
        (w.finish(result), model)
    }
}
/// Sealed content parameters, no document storage or transferable confirmation.
pub struct Request {
    plan: Plan,
    intent: Intent,
    options: Options,
    ticket: Ticket,
}
impl Request {
    pub fn new(plan: Plan, intent: Intent, options: Options) -> Self {
        Self {
            plan,
            intent,
            options,
            ticket: Ticket::default(),
        }
    }
    pub fn cancellation(&self) -> Cancellation {
        self.ticket.cancellation()
    }
}

struct Context<'a> {
    folder: Folder,
    reserved: &'a Reservations,
    own: Vec<Protected>,
    old: Option<Version>,
    readonly: Option<(&'a SourceInfo, Option<Version>)>,
}
impl Context<'_> {
    fn fresh(&self, path: &Path, id: FileIdentity) -> Result<()> {
        if self
            .reserved
            .0
            .iter()
            .chain(&self.own)
            .any(|r| r.live(path, self.folder.id, Some(id)))
        {
            return Err(Problem::Protected);
        }
        Ok(())
    }
    fn clear(&self, path: &Path, id: Option<FileIdentity>) -> Result<()> {
        if self
            .reserved
            .0
            .iter()
            .chain(&self.own)
            .any(|r| r.conflicts(path, self.folder.id, id))
        {
            return Err(Problem::Protected);
        }
        Ok(())
    }
    fn check(&self) -> Result<()> {
        let f = &self.folder;
        f.check()?;
        self.clear(&f.native, self.old.as_ref().map(|v| v.id))?;
        let expected = self.old.as_ref().map(|v| &v.stamp);
        exact(&f.target, expected)?;
        if let Some(s) = expected {
            writable(&f.target, s)?
        }
        if let Some((info, version)) = &self.readonly {
            exact(info.path(), version.as_ref().map(|v| &v.stamp))?;
        }
        Ok(())
    }
}
fn matches_source(s: &SourceInfo, v: &Version) -> bool {
    s.identity() == v.id
        && s.original_len() == v.length
        && s.fingerprint() == Some(v.digest)
        && s.entry.created == v.created
}
impl Session {
    fn prepare(
        &mut self,
        doc: &Document,
        plan: &Plan,
        intent: Intent,
        options: Options,
        reserved: &Reservations,
        w: &mut Work,
    ) -> Result<()> {
        w.ticket.check()?;
        if !w.report.destination.as_os_str().is_empty() {
            w.report.destination = destination(&w.report.destination)?;
        }
        w.step(Stage::Inspect, 0, 0)?;
        let preview = plan.preview();
        let save = matches!(intent, Intent::Save);
        if matches!(intent, Intent::Export(_)) != matches!(preview.scope, Scope::Selection(_))
            || save && preview.effect != Effect::Compatible
        {
            return Err(Problem::InvalidIntent);
        }
        let generate = doc.accept_output(*plan).map_err(Problem::Plan)?;
        let verify = options
            .verify
            .then(|| doc.accept_output(*plan))
            .transpose()
            .map_err(Problem::Plan)?;
        let source = doc.source_opt();
        if save && source.is_none() {
            return Err(Problem::ChooseDestination);
        }
        let capacity = doc.permission() == Permission::CapacityReadOnly;
        // Keep the paged reader protected even between the two content jobs.
        let guard = if capacity {
            let s = source.ok_or(Problem::Unsafe)?;
            Some(
                s.open_verified()
                    .inspect_err(|_| doc.output_invalid.store(true, Ordering::Release))?,
            )
        } else {
            None
        };
        let result = (|| {
            let folder = Folder::new(&w.report.destination)?;
            w.report.destination = folder.native.clone();
            let p = &folder.target;
            let initial = stat(p)?;
            let id = initial.as_ref().map(|s| s.id);
            let previous = id.map(|id| pin(p, id)).transpose()?;
            if self.blocked(&folder.native, folder.id, id) {
                return Err(Problem::Frozen);
            }
            if reserved
                .0
                .iter()
                .any(|r| r.conflicts(&folder.native, folder.id, id))
            {
                return Err(Problem::Protected);
            }
            let mut own = vec![];
            let mut readonly = None;
            if let Some(s) = source {
                let original = s.entry.ordinary
                    && folder.native == s.path()
                    && s.entry.parent == Some(folder.id);
                if save {
                    if !original {
                        return Err(Problem::Unsafe);
                    }
                } else {
                    own.extend(protection(s));
                    if own
                        .iter()
                        .any(|r| r.conflicts(&folder.native, folder.id, id))
                    {
                        if original
                            && preview.effect == Effect::Compatible
                            && initial.as_ref().is_some_and(|m| m.links == 1)
                        {
                            return Err(Problem::UseSave);
                        }
                        return Err(Problem::Protected);
                    }
                    if !doc.can_edit() && s.fingerprint().is_some() {
                        let current = scan(s.path(), Stage::Source, w)?;
                        if !current.as_ref().is_some_and(|v| matches_source(s, v)) {
                            if capacity {
                                doc.output_invalid.store(true, Ordering::Release);
                                return Err(Error::SourceChanged.into());
                            }
                            w.ask(plan, Reason::ResidentSnapshot, s.path(), current.as_ref())?
                        }
                        readonly = Some((s, current));
                    }
                }
            }
            if let Some(s) = &initial {
                writable(p, s)?
            }
            let old = scan(p, Stage::Target, w)?;
            if old.as_ref().map(|v| &v.stamp) != initial.as_ref() {
                return Err(Problem::Changed);
            }
            w.report.previous = old.clone();
            let ctx = Context {
                folder,
                reserved,
                own,
                old,
                readonly,
            };
            let path = &ctx.folder.native;
            let reason = match (&ctx.old, save) {
                (None, true) => Some(Reason::Recreate),
                (Some(v), true) if !matches_source(source.unwrap(), v) => Some(Reason::External),
                (Some(_), false) => Some(Reason::Overwrite),
                _ => None,
            };
            if let Some(reason) = reason {
                w.ask(plan, reason, path, ctx.old.as_ref())?
            }
            if preview.confirm_unchanged_starts {
                w.ask(plan, Reason::KeepStartRecords, path, ctx.old.as_ref())?
            }
            ctx.check()?;
            if save && reason.is_none() && !doc.modified() {
                w.report.state = State::Unchanged;
                return Ok(());
            }
            self.transaction(
                &ctx,
                previous,
                preview.length,
                save && options.backup && ctx.old.is_some(),
                w,
                |candidate, w| {
                    let v = candidate.generate(&ctx, generate, verify, preview.length, w)?;
                    if w.adopt {
                        w.model = Some(adoption::prepare(
                            doc,
                            preview,
                            &candidate.path,
                            &v,
                            &w.ticket,
                        )?);
                    }
                    Ok(v)
                },
                || {
                    if let Some(file) = &guard {
                        source.unwrap().verify(file)?;
                    }
                    Ok(())
                },
            )
        })();
        if let Some(file) = guard
            && let Err(err) = source.unwrap().verify(&file)
        {
            doc.output_invalid.store(true, Ordering::Release);
            w.report.source_error = Some(err);
            if matches!(w.report.state, State::Success | State::SuccessWithWarning) {
                w.report.state = State::PublishedWithIssue
            }
        }
        result
    }
    fn blocked(&self, path: &Path, parent: FileIdentity, id: Option<FileIdentity>) -> bool {
        self.frozen
            .iter()
            .any(|x| x.names.iter().any(|n| n.conflicts(path, parent, id)))
    }
    fn create(&self, ctx: &Context, w: &mut Work, name: PathBuf) -> Result<Candidate> {
        self.available(ctx, &name, None)?;
        let path = ctx.folder.path.join(name.file_name().unwrap());
        let file = os::create(&path, ctx.old.as_ref().map(|v| v.stamp.mode))?;
        let stamp = Stamp::read(&file).inspect_err(|_| w.report.retained.push(name.clone()))?;
        let pin = pin(&path, stamp.id).inspect_err(|_| w.report.retained.push(name.clone()))?;
        let mut c = Candidate {
            _pin: pin,
            name,
            path,
            id: stamp.id,
            file: Some(file),
            rescue: None,
        };
        if let Err(e) = c.check(ctx, &stamp.version([0; 32])) {
            c.finish(ctx, w);
            return Err(e);
        }
        Ok(c)
    }
}
struct Candidate {
    _pin: File,
    name: PathBuf,
    path: PathBuf,
    id: FileIdentity,
    file: Option<File>,
    rescue: Option<PathBuf>,
}
struct MeasuredFile<'a> {
    file: &'a mut File,
    hash: Sha256,
    count: u64,
}
impl<'a> MeasuredFile<'a> {
    fn new(file: &'a mut File) -> Self {
        Self {
            file,
            hash: Sha256::new(),
            count: 0,
        }
    }
    fn record(&mut self, bytes: &[u8]) {
        self.hash.update(bytes);
        self.count += bytes.len() as u64;
    }
}
impl Read for MeasuredFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.record(&buf[..n]);
        Ok(n)
    }
}
impl Write for MeasuredFile<'_> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.file.write(b)?;
        self.record(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl Candidate {
    fn clear_name(&self, ctx: &Context) -> Result<()> {
        ctx.fresh(&self.name, self.id)
    }
    fn check(&self, ctx: &Context, v: &Version) -> Result<()> {
        ctx.folder.check()?;
        self.clear_name(ctx)?;
        if v.id != self.id || v.stamp.links != 1 || v.stamp.readonly {
            return Err(Problem::Unsafe);
        }
        exact(&self.path, Some(&v.stamp))
    }
    fn seal(
        &mut self,
        ctx: &Context,
        length: u64,
        digest: [u8; 32],
        w: &mut Work,
    ) -> Result<Version> {
        let f = self.file.as_mut().unwrap();
        w.step(Stage::Flush, length, length)?;
        f.flush()?;
        if let Some(old) = &ctx.old {
            os::protect(f, old.stamp.mode)?
        }
        w.step(Stage::Sync, length, length)?;
        f.sync_all()?;
        let stamp = Stamp::read(f)?;
        if stamp.id != self.id || stamp.len != length || stamp.links != 1 {
            return Err(Problem::Changed);
        }
        w.report.stage = Stage::Close;
        os::close(self.file.take().unwrap())?;
        let current = stat(&self.path)?.ok_or(Problem::Changed)?;
        if current.id != self.id || current.len != length || current.mode != stamp.mode {
            return Err(Problem::Changed);
        }
        let v = current.version(digest);
        self.check(ctx, &v)?;
        Ok(v)
    }
    fn generate(
        &mut self,
        ctx: &Context,
        job: output::Job,
        verify: Option<output::Job>,
        length: u64,
        w: &mut Work,
    ) -> Result<Version> {
        let f = self.file.as_mut().unwrap();
        let mut sink = MeasuredFile::new(f);
        let result = job.generate(&mut sink, &mut |s| {
            w.step(Stage::Generate, s.done, s.total).is_err()
        });
        let digest = sink.hash.finalize().into();
        w.report.accepted = sink.count;
        w.report.digest = Some(digest);
        result.map_err(|e| Problem::Stream(Box::new(e)))?;
        if sink.count != length {
            return Err(Problem::Changed);
        }
        let v = self.seal(ctx, length, digest, w)?;
        if let Some(job) = verify {
            let mut f = open(&self.path, false, true)?;
            if Stamp::read(&f)? != v.stamp {
                return Err(Problem::Changed);
            }
            // The semantic verifier reads through physical EOF. Hash those same
            // bytes because equivalent HEX records can have different encodings.
            let mut reader = MeasuredFile::new(&mut f);
            job.verify(&mut reader, &mut |s| {
                w.step(Stage::Verify, s.done, s.total).is_err()
            })
            .map_err(|e| Problem::Stream(Box::new(e)))?;
            if reader.count != length
                || <[u8; 32]>::from(reader.hash.finalize()) != digest
                || Stamp::read(&f)? != v.stamp
            {
                return Err(Problem::Changed);
            }
            self.check(ctx, &v)?;
        } else if scan(&self.path, Stage::Integrity, w)?.as_ref() != Some(&v) {
            // Without semantic readback, still check continuity across writer close.
            return Err(Problem::Changed);
        }
        Ok(v)
    }
}

struct Pending {
    names: Vec<Protected>,
    old: Option<Version>,
    new: Version,
    candidate: PathBuf,
    rescue: Option<PathBuf>,
}
impl Pending {
    fn inspect(&self, f: &Folder, w: &mut Work) -> Evidence {
        let mut evidence = Evidence::default();
        let mut read = |path: &Path| {
            let p = f.path.join(path.file_name().unwrap());
            match scan(&p, Stage::Reconcile, w) {
                Ok(version) => version,
                Err(e) => {
                    evidence.errors.push((path.into(), e));
                    None
                }
            }
        };
        evidence.target = read(&f.native);
        evidence.candidate = read(&self.candidate);
        evidence.rescue = self.rescue.as_ref().and_then(|p| read(p));
        // A later recovery scan can run callbacks after an earlier name was read.
        for (path, version) in [
            (&f.native, &evidence.target),
            (&self.candidate, &evidence.candidate),
        ]
        .into_iter()
        .chain(self.rescue.as_ref().map(|p| (p, &evidence.rescue)))
        {
            let p = f.path.join(path.file_name().unwrap());
            if let Err(e) = exact(&p, version.as_ref().map(|v| &v.stamp)) {
                evidence.errors.push((path.clone(), e))
            }
        }
        if let Err(e) = f.check() {
            evidence.errors.push((f.native.clone(), e))
        }
        evidence
    }
    fn classify(&self, e: &Evidence) -> State {
        let same =
            |a: &Version, b: &Version| a.id == b.id && a.length == b.length && a.digest == b.digest;
        if !e.errors.is_empty() {
            return State::Unknown;
        }
        if e.target.as_ref().is_some_and(|v| same(v, &self.new)) && e.candidate.is_none() {
            return State::PublishedWithIssue;
        }
        if e.candidate.as_ref().is_some_and(|v| same(v, &self.new)) {
            return match (&self.old, &e.target) {
                (None, _) => State::NotPublished,
                (Some(a), Some(b)) if same(a, b) && a.stamp.mode == b.stamp.mode => {
                    State::NotPublished
                }
                (Some(_), None) => State::OriginalDisplaced,
                _ => State::Unknown,
            };
        }
        State::Unknown
    }
}
impl Session {
    /// Exact destination from a previous report, for display after rechecking.
    pub fn frozen_target(&self, path: &Path) -> bool {
        self.frozen.iter().any(|p| p.names[0].path == path)
    }

    /// Inspect only. Clearing a freeze never replays a write or asserts what
    /// happened while disconnected. Retained files are left for recovery.
    pub fn recheck(&mut self, path: &Path, observer: &mut dyn Observer) -> Result<Evidence> {
        self.recheck_bounded(path, observer, u64::MAX)
    }
    pub fn recheck_bounded(
        &mut self,
        path: &Path,
        observer: &mut dyn Observer,
        limit: u64,
    ) -> Result<Evidence> {
        let f = Folder::new(path)?;
        let i = self
            .frozen
            .iter()
            .position(|p| p.names[0].parent == Some(f.id) && p.names[0].path == f.native)
            .ok_or(Problem::InvalidIntent)?;
        let pending = &self.frozen[i];
        let mut w = Work::new(observer, Ticket::default(), f.native.clone());
        w.scan_limit = limit;
        let e = pending.inspect(&f, &mut w);
        // A matching target alone cannot clear a multi-file transaction.
        if e.errors.is_empty()
            && stat(&recovery::log(&f.target))?.is_none()
            && e.target.as_ref().is_some_and(|v| {
                pending
                    .old
                    .iter()
                    .chain([&pending.new])
                    .any(|x| x.id == v.id && x.digest == v.digest && x.length == v.length)
            })
        {
            self.frozen.remove(i);
        }
        Ok(e)
    }
    fn publish(
        &mut self,
        ctx: &Context,
        c: &mut Candidate,
        new: Version,
        previous: Option<File>,
        journal: &mut Journal,
        w: &mut Work,
    ) -> Result<()> {
        let f = &ctx.folder;
        #[cfg(windows)]
        if let Some(old) = &ctx.old {
            // ReplaceFileW without a backup may lose the old name on partial failure.
            // An exclusive hard link preserves that exact object without copying data.
            let name = journal.name(Role::Original);
            self.available(ctx, &name, None)?;
            journal.register(Role::Original, &old.stamp, Some(old.digest))?;
            let path = f.path.join(name.file_name().unwrap());
            ctx.check()?;
            fs::hard_link(&f.target, &path)?;
            c.rescue = Some(name);
            let mut expected = old.stamp.clone();
            expected.links = 2;
            let actual = stat(&path)?.ok_or(Problem::Changed)?;
            if !expected.relocated(&actual) {
                return Err(Problem::Changed);
            }
            exact(&f.target, Some(&actual))?;
            c.check(ctx, &new)?;
        }
        // Release the last reference to the old file before native replacement.
        // The directory entry (and on Windows the checked rescue link) remain.
        drop(previous);
        let mut pending = Pending {
            names: vec![
                Protected::new(&f.native, ctx.old.as_ref().map(|v| v.id), Some(f.id)),
                Protected::new(&c.name, Some(new.id), Some(f.id)),
            ],
            old: ctx.old.clone(),
            new,
            candidate: c.name.clone(),
            rescue: c.rescue.clone(),
        };
        if let Some(path) = &c.rescue {
            pending.names.push(Protected::new(path, None, Some(f.id)))
        }
        journal.check(f)?;
        if w.ticket.0.load(Ordering::Acquire) != COMMIT {
            w.ticket.commit()?;
        }
        w.report.stage = Stage::Publish;
        let result = os::publish(&c.path, &f.target, ctx.old.is_some());
        w.report.os_success = Some(result.is_ok());
        if result.is_ok() {
            w.report.sync_error = os::sync(&f.dir).err();
            if w.report.sync_error.is_some() {
                w.report.stage = Stage::Directory
            }
        }
        let normal = (|| {
            f.check()?;
            let s = stat(&f.target)?.ok_or(Problem::Changed)?;
            if !pending.new.stamp.relocated(&s) {
                return Err(Problem::Changed);
            }
            exact(&c.path, None)?;
            if let Some(path) = &c.rescue {
                let old = stat(&f.path.join(path.file_name().unwrap()))?.ok_or(Problem::Changed)?;
                if !ctx.old.as_ref().unwrap().stamp.relocated(&old) {
                    return Err(Problem::Changed);
                }
            }
            Ok(s.version(pending.new.digest))
        })();
        if result.is_ok()
            && w.report.sync_error.is_none()
            && let Ok(v) = &normal
        {
            w.report.observed.target = Some(v.clone());
            w.report.published = true;
            w.report.state = State::Success;
            return Ok(());
        }
        let collision = ctx.old.is_none()
            && result
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::AlreadyExists);
        w.report.problem = result.err().map(Problem::Io).or_else(|| normal.err());
        let stage = w.report.stage;
        let e = pending.inspect(f, w);
        w.report.stage = stage;
        let mut state = pending.classify(&e);
        if collision && e.candidate.as_ref() == Some(&pending.new) && f.check().is_ok() {
            state = State::NotPublished
        }
        if w.report.os_success == Some(true) && state != State::PublishedWithIssue {
            state = State::Unknown
        }
        if state == State::PublishedWithIssue {
            w.report.published = true
        }
        if state != State::NotPublished {
            if let Some(v) = &e.target {
                pending
                    .names
                    .push(Protected::new(&f.native, Some(v.id), Some(f.id)))
            }
            self.frozen.push(pending);
        }
        w.report.observed = e;
        w.report.state = state;
        Ok(())
    }
}
impl Candidate {
    fn finish(&mut self, ctx: &Context, w: &mut Work) {
        let r = &mut w.report;
        if let Some(file) = self.file.take()
            && let Err(e) = os::close(file)
        {
            r.cleanup.push((self.name.clone(), e.into()))
        }
        if matches!(
            r.state,
            State::OriginalDisplaced | State::Unknown | State::PublishedWithIssue
        ) {
            if r.observed.candidate.is_some() || !r.observed.errors.is_empty() {
                r.retained.push(self.name.clone());
            }
            r.retained.extend(self.rescue.clone());
            return;
        }
        let mut clean = |name: &Path, id: FileIdentity, links: u64| {
            let path = ctx.folder.path.join(name.file_name().unwrap());
            let result = (|| {
                ctx.folder.check()?;
                if name == self.name {
                    self.clear_name(ctx)?
                } else {
                    ctx.clear(name, Some(id))?
                }
                let s = stat(&path)?.ok_or(Problem::Changed)?;
                if s.id != id || s.links != links {
                    return Err(Problem::Changed);
                }
                if links == 2 && stat(&ctx.folder.target)?.is_none_or(|v| v.id != id) {
                    return Err(Problem::Changed);
                }
                fs::remove_file(&path)?;
                Ok(())
            })();
            if let Err(e) = result {
                r.retained.push(name.into());
                r.cleanup.push((name.into(), e))
            }
        };
        if !r.published {
            clean(&self.name, self.id, 1)
        }
        if let Some(p) = &self.rescue {
            clean(
                p,
                ctx.old.as_ref().unwrap().id,
                if r.published { 1 } else { 2 },
            )
        }
        if r.state == State::Success && !r.cleanup.is_empty() {
            r.state = State::SuccessWithWarning
        }
    }
}

impl<'a> Work<'a> {
    fn new(observer: &'a mut dyn Observer, ticket: Ticket, path: PathBuf) -> Self {
        Work {
            observer,
            ticket,
            scan_limit: u64::MAX,
            adopt: false,
            model: None,
            report: Report {
                state: State::NotPublished,
                backup: None,
                journal: None,
                destination: path,
                stage: Stage::Inspect,
                problem: None,
                source_error: None,
                cancelled: false,
                cleanup: vec![],
                retained: vec![],
                accepted: 0,
                digest: None,
                previous: None,
                observed: Evidence::default(),
                published: false,
                os_success: None,
                sync_error: None,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    #[test]
    fn competing_creator_after_absence_check_keeps_its_bytes() {
        let t = Temp::new();
        let f = Folder::new(&t.path("new.bin")).unwrap();
        let candidate = t.write("candidate", [1, 2]);
        exact(&f.target, None).unwrap();
        let mut other = File::create_new(&f.native).unwrap();
        other.write_all(&[3, 4]).unwrap();
        drop(other);
        assert_eq!(
            os::publish(&candidate, &f.target, false)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(f.native).unwrap(), [3, 4]);
        assert_eq!(fs::read(candidate).unwrap(), [1, 2]);
    }
}
