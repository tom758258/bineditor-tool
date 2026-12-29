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
        let (disk, model) = self.run_write(doc, request, reserved, observer, adopt);
        let document = if matches!(disk.state, State::Success | State::SuccessWithWarning)
            && disk.problem.is_none()
            && adopt
        {
            Box::new(PendingSave {
                origin: preview.origin,
                path: disk.destination.clone(),
                version: disk.observed.target.clone().expect("verified target"),
                model: model.expect("prepared before publication"),
            })
            .install(doc, history, false)
        } else {
            Adoption::Unchanged
        };
        SaveResult { disk, document }
    }
}
impl PendingSave {
    pub fn retry(self: Box<Self>, doc: &mut Document, history: &mut History) -> Adoption {
        self.install(doc, history, true)
    }
    fn install(
        self: Box<Self>,
        doc: &mut Document,
        history: &mut History,
        retry: bool,
    ) -> Adoption {
        let check = || -> Result<_> {
            if doc.id() != self.origin.id || doc.version() != self.origin.version {
                return Err(Error::StaleEdit.into());
            }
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
        match check() {
            Err(reason) => Adoption::Pending {
                reason,
                retry: self,
            },
            Ok((file, info)) => {
                doc.install_saved(self.model, info, file, history);
                Adoption::Installed
            }
        }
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
