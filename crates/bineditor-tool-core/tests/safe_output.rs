mod common;
use bineditor_tool_core::*;
use common::Temp;
use std::fs;

#[test]
fn resident_load_rejects_mixed_versions_with_restored_time() {
    struct Change<'a>(&'a std::path::Path, Vec<u8>, bool);
    impl Control for Change<'_> {
        fn cancelled(&mut self) -> bool {
            false
        }
        fn progress(&mut self, p: Progress) {
            if !self.2
                && p.stage == Stage::ReadSource
                && p.processed > 0
                && p.processed < self.1.len() as u64
            {
                let time = fs::metadata(self.0).unwrap().modified().unwrap();
                fs::write(self.0, &self.1).unwrap();
                fs::File::options()
                    .write(true)
                    .open(self.0)
                    .unwrap()
                    .set_modified(time)
                    .unwrap();
                self.2 = true;
                eprintln!("changed at {} of {}", p.processed, self.1.len());
            }
        }
    }
    let t = Temp::new();
    for name in ["mixed.bin", "mixed.hex"] {
        let data = |v| {
            if name.ends_with("bin") {
                vec![v; PAGE_SIZE as usize + 3]
            } else {
                (common::hex_record(0, 0, &[v])
                    + &"\n".repeat(150000)
                    + &common::hex_record(2, 0, &[v])
                    + ":00000001FF\n")
                    .into_bytes()
            }
        };
        let path = t.write(name, data(1));
        let mut change = Change(&path, data(2), false);
        let result = Document::open_with_control(&path, OpenOptions::default(), &mut change);
        assert!(change.2);
        assert!(matches!(
            result,
            Err(Error::SourceChanged | Error::SourceCheck(_))
        ));
        assert!(Document::open(path, OpenOptions::default()).is_ok());
    }
}

use bineditor_tool_core::{
    output::{Scope, Target},
    safe_output as safe,
};
use safe::{Intent, Options, Request, Reservations, Session, State};
fn request(d: &Document, intent: Intent, verify: bool) -> Request {
    let scope = if matches!(intent, Intent::Export(_)) {
        Scope::Selection(d.bounds())
    } else {
        Scope::Whole
    };
    let p = d
        .output_request(scope, Target::Binary(None))
        .unwrap()
        .plan(&mut |_| false)
        .unwrap();
    Request::new(
        p,
        intent,
        Options {
            verify,
            backup: false,
        },
    )
}
struct Yes;
impl safe::Observer for Yes {
    fn confirm(&mut self, _: safe::Question) -> bool {
        true
    }
}
#[test]
fn save_and_export_recheck_versions_without_adopting_or_replaying() {
    let t = Temp::new();
    let a = t.write("a.bin", [1, 2, 3]);
    let b = t.write("b.bin", [7]);
    let mut d = Document::open(&a, OpenOptions::default()).unwrap();
    let mut session = Session::default();
    let mut locked = Reservations::default();
    let mut history = History::default();
    let stale = request(&d, Intent::Save, false);
    let id = d.id();
    history.overwrite(&mut d, id, 0, 1, 9, 0).unwrap();
    assert_eq!(
        session.write(&d, stale, &locked, &mut Yes).state,
        State::NotPublished
    );
    let r = session.write(&d, request(&d, Intent::Save, true), &locked, &mut ());
    assert_eq!(r.state, State::Success, "{r:?}");
    assert_ne!(
        r.observed.target.unwrap().id,
        d.source_opt().unwrap().identity()
    );
    assert_eq!(fs::read(&a).unwrap(), [1, 9, 3]);
    assert!(d.modified());
    let r = session.write(
        &d,
        request(&d, Intent::Export(b.clone()), false),
        &locked,
        &mut (),
    );
    assert!(matches!(
        r.problem,
        Some(safe::Problem::Declined(safe::Reason::Overwrite))
    ));
    let r = session.write(
        &d,
        request(&d, Intent::Export(b.clone()), false),
        &locked,
        &mut Yes,
    );
    assert_eq!(r.state, State::Success, "{r:?}");
    assert_eq!(fs::read(&b).unwrap(), [1, 9, 3]);
    locked.reserve(&b).unwrap();
    let r = session.write(&d, request(&d, Intent::SaveAs(b), true), &locked, &mut Yes);
    assert!(matches!(r.problem, Some(safe::Problem::Protected)));
    let v = d.version();
    history.undo(&mut d, id, v).unwrap();
    assert!(!d.modified());
    assert_eq!(d.editable_byte(1), Some(2));
}
#[test]
fn cancellation_after_readback_preserves_the_old_version_and_allows_new_request() {
    struct Stop(safe::Cancellation);
    impl safe::Observer for Stop {
        fn progress(&mut self, p: safe::Progress) {
            if p.stage == safe::Stage::Ready {
                assert!(self.0.cancel());
                assert!(!self.0.cancel())
            }
        }
        fn confirm(&mut self, _: safe::Question) -> bool {
            true
        }
    }
    let t = Temp::new();
    let path = t.write("first.bin", [1]);
    let d = Document::new_bin(65539, &[3]).unwrap();
    let mut session = Session::default();
    let lock = Reservations::default();
    let make = || request(&d, Intent::SaveAs(path.clone()), true);
    let job = make();
    let mut stop = Stop(job.cancellation());
    let r = session.write(&d, job, &lock, &mut stop);
    assert!(r.cancelled && !r.published && r.cleanup.is_empty(), "{r:?}");
    assert_eq!(fs::read(&path).unwrap(), [1]);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    let job = make();
    let cancel = job.cancellation();
    let r = session.write(&d, job, &lock, &mut Yes);
    assert_eq!(r.state, State::Success, "{r:?}");
    assert!(!cancel.cancel());
    assert_eq!(fs::read(&path).unwrap(), vec![3; 65539]);
}

#[test]
fn changed_parent_cannot_inherit_save_even_when_file_moves_back() {
    let t = Temp::new();
    let parent = t.path("parent");
    fs::create_dir(&parent).unwrap();
    let p = t.write("parent/original.bin", [1, 2, 3]);
    let d = Document::open(&p, OpenOptions::default()).unwrap();
    let old = t.path("old");
    fs::rename(&parent, &old).unwrap();
    fs::create_dir(&parent).unwrap();
    fs::rename(old.join("original.bin"), &p).unwrap();
    let mut session = Session::default();
    let lock = Reservations::default();
    let r = session.write(&d, request(&d, Intent::Save, false), &lock, &mut Yes);
    assert!(matches!(r.problem, Some(safe::Problem::Unsafe)));
    let rescue = t.path("rescue.bin");
    let r = session.write(
        &d,
        request(&d, Intent::SaveAs(rescue.clone()), true),
        &lock,
        &mut (),
    );
    assert_eq!(r.state, State::Success, "{r:?}");
    assert_eq!(fs::read(rescue).unwrap(), [1, 2, 3]);
    assert_eq!(fs::read(p).unwrap(), [1, 2, 3]);
}

#[cfg(windows)]
#[test]
fn native_sharing_violation_and_reserved_device_names_are_not_overwritable() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
    let t = Temp::new();
    let p = t.write("old.bin", [3]);
    let d = Document::new_bin(2, &[1]).unwrap();
    let mut session = Session::default();
    let lock = Reservations::default();
    let save =
        |s: &mut Session, p| s.write(&d, request(&d, Intent::SaveAs(p), true), &lock, &mut Yes);
    for name in ["nul.bin", "COM1", "old.bin:data", "old.bin."] {
        assert!(matches!(
            save(&mut session, t.path(name)).problem,
            Some(safe::Problem::Unsafe)
        ));
    }
    let held = fs::File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(&p)
        .unwrap();
    let r = save(&mut session, p.clone());
    assert!(matches!(r.problem,Some(safe::Problem::Io(e)) if e.raw_os_error()==Some(32)));
    assert_eq!(fs::read(&p).unwrap(), [3]);
    drop(held);
    let r = save(&mut session, p.clone());
    assert_eq!(r.state, State::Success, "{r:?}");
    assert_eq!(fs::read(p).unwrap(), [1, 1]);
}
