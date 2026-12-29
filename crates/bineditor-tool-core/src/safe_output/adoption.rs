use super::*;
use crate::{
    Control, Format, FormatChoice, History, OpenOptions,
    document::SavedModel,
    output::{Preview, Target},
};

pub struct SaveResult {
    pub disk: Report,
    pub document: Adoption,
}
pub enum Adoption {
    Unchanged,
    Installed,
    Pending {
        reason: Problem,
        retry: Box<PendingSave>,
    },
}

/// Only created after final verification. No publication or confirmation can
/// be replayed by retrying the document handoff.
pub struct PendingSave {
    origin: output::Origin,
    path: PathBuf,
    version: Version,
    model: SavedModel,
}
struct Check<'a>(&'a Ticket);
impl Control for Check<'_> {
    fn cancelled(&mut self) -> bool {
        self.0.check().is_err()
    }
}

pub(super) fn prepare(
    doc: &Document,
    p: &Preview,
    path: &Path,
    v: &Version,
    ticket: &Ticket,
) -> Result<SavedModel> {
    #[cfg(test)]
    if FAIL_PREPARE.replace(false) {
        return Err(Error::Allocation { requested: 1 }.into());
    }
    let mut check = Check(ticket);
    match p.effect {
        Effect::Export => Err(Problem::InvalidIntent),
        Effect::Compatible => Ok(doc.prepare_baseline(&mut check)?),
        Effect::Rebuild { .. } => {
            let format = match p.target {
                Target::Binary(_) => Format::Binary,
                Target::IntelHex(_) => Format::IntelHex,
            };
            let limits = crate::document::Limits::default();
            #[cfg(test)]
            let limits = crate::document::Limits {
                edit: TEST_EDIT_LIMIT.get(),
                ..limits
            };
            let next = Document::open_limited(
                path,
                OpenOptions {
                    format: FormatChoice::Explicit(format),
                    read_only: false,
                },
                &mut check,
                limits,
            )?;
            let info = next.source_opt().unwrap();
            if info.identity() != v.id
                || info.original_len() != v.length
                || info.fingerprint().is_some_and(|d| d != v.digest)
            {
                return Err(Problem::Changed);
            }
            exact(path, Some(&v.stamp))?;
            Ok(SavedModel::Replacement(Box::new(next)))
        }
    }
}
impl Session {
    /// Keep the same workspace history and reservations throughout the handoff.
    pub fn save(
        &mut self,
        doc: &mut Document,
        history: &mut History,
        request: Request,
        reserved: &Reservations,
        observer: &mut dyn Observer,
    ) -> SaveResult {
        let preview = *request.plan.preview();
        let adopt = preview.scope == Scope::Whole;
        if adopt {
            history.break_group()
        }
        let (disk, pending) = self.publish_save(doc, request, reserved, observer, adopt);
        let document = pending.map_or(Adoption::Unchanged, |p| {
            p.check(false).install(doc, history)
        });
        SaveResult { disk, document }
    }
    fn publish_save(
        &mut self,
        doc: &Document,
        request: Request,
        reserved: &Reservations,
        observer: &mut dyn Observer,
        adopt: bool,
    ) -> (Report, Option<Box<PendingSave>>) {
        let preview = *request.plan.preview();
        let (disk, model) = self.run_write(doc, request, reserved, observer, adopt);
        let pending = if matches!(disk.state, State::Success | State::SuccessWithWarning)
            && disk.problem.is_none()
            && adopt
        {
            Some(Box::new(PendingSave {
                origin: preview.origin,
                path: disk.destination.clone(),
                version: disk.observed.target.clone().expect("verified target"),
                model: model.expect("prepared before publication"),
            }))
        } else {
            None
        };
        (disk, pending)
    }
}

/// Immutable whole-document output. The caller reserves the original and all
/// other sources until collection, keeping the live edit history on the UI.
pub struct SaveWork(Document, Request);
impl Document {
    pub fn save_work(&self, request: Request) -> Result<SaveWork> {
        let p = request.plan.preview();
        if p.scope != Scope::Whole
            || !(p.effect == Effect::Compatible
                || matches!(
                    (p.effect, &request.intent),
                    (Effect::Rebuild { .. }, Intent::SaveAs(_))
                ))
            || !self.can_edit()
            || matches!(request.intent, Intent::Export(_))
        {
            return Err(Problem::InvalidIntent);
        }
        self.accept_output(request.plan).map_err(Problem::Plan)?;
        Ok(SaveWork(
            self.output_snapshot().map_err(Problem::Plan)?,
            request,
        ))
    }
}
impl SaveWork {
    pub fn cancellation(&self) -> Cancellation {
        self.1.cancellation()
    }
    pub fn run(
        self,
        session: &mut Session,
        reserved: &Reservations,
        observer: &mut dyn Observer,
    ) -> (Report, Option<Handoff>) {
        let (disk, p) = session.publish_save(&self.0, self.1, reserved, observer, true);
        (disk, p.map(|v| v.check(false)))
    }
}
pub struct Handoff(Box<PendingSave>, Result<(File, SourceInfo)>);
impl Handoff {
    pub fn install(self, doc: &mut Document, history: &mut History) -> Adoption {
        let Self(p, checked) = self;
        if doc.id() != p.origin.id || doc.version() != p.origin.version {
            return Adoption::Pending {
                reason: Error::StaleEdit.into(),
                retry: p,
            };
        }
        match checked {
            Err(reason) => Adoption::Pending { reason, retry: p },
            Ok((file, info)) => {
                doc.install_saved(p.model, info, file, history);
                Adoption::Installed
            }
        }
    }
}
impl PendingSave {
    pub fn retry(self: Box<Self>, doc: &mut Document, history: &mut History) -> Adoption {
        self.recheck().install(doc, history)
    }
    pub fn recheck(self: Box<Self>) -> Handoff {
        self.check(true)
    }
    fn check(self: Box<Self>, retry: bool) -> Handoff {
        let check = || -> Result<_> {
            #[cfg(test)]
            if FAIL_OPEN.replace(false) {
                return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
            }
            let (file, mut info) = SourceInfo::open(&self.path)?;
            if Stamp::read(&file)? != self.version.stamp {
                return Err(Problem::Changed);
            }
            if retry {
                info.set_fingerprint(self.version.digest);
                info.verify_content(&mut crate::NoControl)?;
            }
            if matches!(&self.model,SavedModel::Replacement(d) if d.permission()==Permission::CapacityReadOnly && d.format()==Format::Binary)
            {
                info = SourceInfo::probe(&self.path)?;
            } else {
                info.set_fingerprint(self.version.digest)
            }
            info.verify(&file)?;
            exact(&self.path, Some(&self.version.stamp))?;
            Ok((file, info))
        };
        let result = check();
        Handoff(self, result)
    }
}

#[cfg(test)]
thread_local! {
    static TEST_EDIT_LIMIT:std::cell::Cell<u64>=const{std::cell::Cell::new(crate::EDIT_LIMIT)};
    static FAIL_OPEN:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static FAIL_PREPARE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    pub(super) static FAIL_CLEANUP:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    #[derive(Default)]
    struct Count(usize);
    impl Observer for Count {
        fn progress(&mut self, p: Progress) {
            if p.stage == Stage::Published {
                self.0 += 1
            }
        }
        fn confirm(&mut self, _: Question) -> bool {
            true
        }
    }
    #[test]
    fn baseline_small_capacity_handoff() {
        let t = Temp::new();
        let path = t.write("source.hex", b":0100100011DE\n:0100120022CB\n:00000001FF\n");
        let mut doc = Document::open_limited(
            &path,
            Default::default(),
            &mut crate::NoControl,
            crate::document::Limits {
                edit: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(doc.permission(), Permission::CapacityReadOnly);
        assert_eq!(doc.storage_kind(), crate::StorageKind::Sparse);
        assert!(
            doc.output_request(Scope::Whole, Target::Binary(None))
                .is_err()
        );
        for limit in [3, 2] {
            doc = Document::open(&path, Default::default()).unwrap();
            let plan = doc
                .output_request(Scope::Whole, Target::Binary(None))
                .unwrap()
                .plan(&mut |_| false)
                .unwrap();
            TEST_EDIT_LIMIT.set(limit);
            let dest = t.path(&format!("limit{limit}.hex"));
            let r = Session::default().save(
                &mut doc,
                &mut History::default(),
                Request::new(plan, Intent::SaveAs(dest.clone()), Default::default()),
                &Default::default(),
                &mut Count::default(),
            );
            TEST_EDIT_LIMIT.set(crate::EDIT_LIMIT);
            assert!(matches!(r.document, Adoption::Installed), "{:?}", r.disk);
            assert_eq!(
                doc.storage_kind(),
                if limit == 2 {
                    crate::StorageKind::Paged
                } else {
                    crate::StorageKind::Contiguous
                }
            );
            assert_eq!(
                doc.source_opt().unwrap().fingerprint().is_none(),
                limit == 2
            );
            assert_eq!(doc.can_edit(), limit == 3);
            assert_eq!(fs::read(dest).unwrap(), [17, 255, 34]);
            assert_eq!(
                doc.read_range(doc.bounds()).unwrap(),
                vec![crate::Fragment::Data {
                    start: 0,
                    bytes: vec![17, 255, 34]
                }]
            );
            eprintln!(
                "controlled limit={limit} model={:?} bytes=11 FF 22",
                doc.storage_kind()
            );
        }
    }
    #[test]
    fn compatible_save_handoff_checks_revision_and_never_republishes() {
        for edit in [true, false] {
            let t = Temp::new();
            let p = t.write("work.bin", [7, 1]);
            let mut d = Document::open(&p, Default::default()).unwrap();
            let id = d.id();
            let mut h = History::default();
            h.overwrite(&mut d, id, 0, 0, 8, 0).unwrap();
            let plan = d
                .output_request(Scope::Whole, Target::Binary(None))
                .unwrap()
                .plan(&mut |_| false)
                .unwrap();
            let work = d
                .save_work(Request::new(plan, Intent::Save, Default::default()))
                .unwrap();
            FAIL_OPEN.set(true);
            let mut count = Count::default();
            let (disk, next) = work.run(&mut Session::default(), &Default::default(), &mut count);
            assert_eq!(disk.state, State::Success);
            assert_eq!(fs::read(&p).unwrap(), [8, 1]);
            let Adoption::Pending { retry, .. } = next.unwrap().install(&mut d, &mut h) else {
                panic!("expected pending")
            };
            assert!(d.modified());
            let checked = retry.recheck();
            if edit {
                h.overwrite(&mut d, id, 1, 1, 2, 1).unwrap();
            }
            let result = checked.install(&mut d, &mut h);
            assert_eq!(matches!(result, Adoption::Installed), !edit);
            assert_eq!(d.modified(), edit);
            assert_eq!(count.0, 1);
            assert_eq!(fs::read(&p).unwrap(), [8, 1]);
            assert_eq!(
                SourceInfo::probe(&p).unwrap().identity(),
                disk.observed.target.unwrap().id
            );
        }
    }
    #[test]
    fn converted_save_handoff_checks_revision_and_never_republishes() {
        for edit in [true, false] {
            let t = Temp::new();
            let p = t.write("work.bin", [7, 1]);
            let mut d = Document::open(&p, Default::default()).unwrap();
            let id = d.id();
            let mut h = History::default();
            h.overwrite(&mut d, id, 0, 0, 8, 0).unwrap();
            let plan = d
                .output_request(Scope::Whole, Target::IntelHex(Some(0x1000)))
                .unwrap()
                .plan(&mut |_| false)
                .unwrap();
            assert!(
                d.save_work(Request::new(plan, Intent::Save, Default::default()))
                    .is_err()
            );
            let dest = t.path("copy.bin");
            let work = d
                .save_work(Request::new(
                    plan,
                    Intent::SaveAs(dest.clone()),
                    Default::default(),
                ))
                .unwrap();
            FAIL_OPEN.set(true);
            let mut count = Count::default();
            let (disk, next) = work.run(&mut Session::default(), &Default::default(), &mut count);
            assert_eq!(disk.state, State::Success);
            assert_eq!(fs::read(&p).unwrap(), [7, 1]);
            let Adoption::Pending { retry, .. } = next.unwrap().install(&mut d, &mut h) else {
                panic!("expected pending")
            };
            assert!(d.modified());
            assert_eq!(d.id(), id);
            assert_eq!(d.format(), Format::Binary);
            let checked = retry.recheck();
            if edit {
                h.overwrite(&mut d, id, 1, 1, 2, 1).unwrap();
            }
            let result = checked.install(&mut d, &mut h);
            assert_eq!(matches!(result, Adoption::Installed), !edit);
            assert_eq!(d.modified(), edit);
            assert_eq!(count.0, 1);
            assert_eq!(d.id() == id, edit);
            assert_eq!(d.format() == Format::IntelHex, !edit);
            assert!(
                fs::read_to_string(&dest)
                    .unwrap()
                    .contains(":021000000801E5")
            );
            assert_eq!(fs::read(&p).unwrap(), [7, 1]);
            assert_eq!(
                SourceInfo::probe(&dest).unwrap().identity(),
                disk.observed.target.unwrap().id
            );
        }
    }
    #[test]
    fn baseline_publication_and_retry_are_separate() {
        for case in ["prepare", "cleanup", "retry", "replace", "edited", "other"] {
            let t = Temp::new();
            let p = t.write("a.bin", [7]);
            let mut d = Document::open(&p, Default::default()).unwrap();
            let id = d.id();
            let mut h = History::default();
            h.overwrite(&mut d, id, 0, 0, 8, 0).unwrap();
            let before = h.summary(id);
            let ordinary = matches!(case, "prepare" | "cleanup");
            let dest = if ordinary {
                p.clone()
            } else {
                t.path("out.hex")
            };
            let plan = d
                .output_request(
                    Scope::Whole,
                    if ordinary {
                        Target::Binary(None)
                    } else {
                        Target::IntelHex(None)
                    },
                )
                .unwrap()
                .plan(&mut |_| false)
                .unwrap();
            let request = Request::new(
                plan,
                if ordinary {
                    Intent::Save
                } else {
                    Intent::SaveAs(dest.clone())
                },
                Options {
                    backup: true,
                    verify: true,
                },
            );
            let mut count = Count::default();
            FAIL_PREPARE.set(case == "prepare");
            FAIL_CLEANUP.set(case == "cleanup");
            FAIL_OPEN.set(!ordinary);
            let r = Session::default().save(
                &mut d,
                &mut h,
                request,
                &Reservations::default(),
                &mut count,
            );
            eprintln!(
                "{case} published={} state={:?} history={} dirty={}",
                count.0,
                r.disk.state,
                h.summary(id).steps,
                d.modified()
            );
            assert_eq!(h.summary(id), before);
            if case == "prepare" {
                assert!(matches!(
                    r.disk.problem,
                    Some(Problem::Core(Error::Allocation { .. }))
                ));
                assert_eq!(count.0, 0);
                assert_eq!(fs::read(&p).unwrap(), [7]);
                assert!(!t.path("a.bin.bak").exists());
                h.undo(&mut d, id, 1).unwrap();
                assert_eq!(d.editable_byte(0), Some(7));
                continue;
            }
            assert_eq!(count.0, 1);
            if case == "cleanup" {
                assert_eq!(r.disk.state, State::SuccessWithWarning);
                assert!(!r.disk.cleanup.is_empty() && !d.modified());
                assert_eq!(fs::read(p).unwrap(), [8]);
                assert_eq!(fs::read(t.path("a.bin.bak")).unwrap(), [7]);
                continue;
            }
            assert_eq!(r.disk.state, State::Success);
            assert!(d.modified());
            let Adoption::Pending {
                retry,
                reason: Problem::Io(_),
            } = r.document
            else {
                panic!()
            };
            let raw = fs::read(&dest).unwrap();
            match case {
                "replace" => {
                    fs::rename(&dest, t.path("old")).unwrap();
                    fs::write(&dest, &raw).unwrap()
                }
                "edited" => {
                    h.overwrite(&mut d, id, 1, 0, 9, 0).unwrap();
                    h.undo(&mut d, id, 2).unwrap();
                    assert_eq!(d.editable_byte(0), Some(8))
                }
                "other" => d = Document::new_bin(1, &[8]).unwrap(),
                _ => {}
            }
            let result = retry.retry(&mut d, &mut h);
            assert_eq!(matches!(result, Adoption::Installed), case == "retry");
            if case == "retry" {
                assert_ne!(d.id(), id);
                assert!(!d.modified());
                assert_eq!(h.summary(id).undo, 0);
                assert_eq!(d.editable_byte(0), Some(8))
            } else {
                assert!(d.modified());
                assert_eq!(h.summary(id).undo, 1)
            }
            assert_eq!(count.0, 1);
            assert_eq!(fs::read(dest).unwrap(), raw);
        }
    }
}
