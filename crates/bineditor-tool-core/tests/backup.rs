mod backup_support;
mod common;
use backup_support::{Watch, edit, job, ok, pair, run, save, setup};
use bineditor_tool_core::{Document, History, OpenOptions, output::Target, safe_output::*};
use common::Temp;
use std::{fs, io::Write};

#[test]
fn rotation_and_scope() {
    let t = setup();
    let p = t.path("app.bin");
    let d = edit(&p, b'C');
    ok(run(
        &d,
        job(&d, Intent::Save, Target::Binary(None), true, false),
        |_| {},
    ));
    pair(&t, b'C', b'B');
    assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 4);
    let clean = Document::open(&p, OpenOptions::default()).unwrap();
    assert_eq!(run(&clean, save(&clean), |_| {}).state, State::Unchanged);
    fs::write(&p, b"E").unwrap();
    ok(run(&clean, save(&clean), |_| {}));
    pair(&t, b'C', b'E');
    // Bind the later export to the published source. The previous file's
    // identity can be recycled for the newly created Save As destination.
    let mut d = edit(&p, b'D');
    let request = job(&d, Intent::Save, Target::Binary(None), false, true);
    let result = Session::default().save(
        &mut d,
        &mut History::default(),
        request,
        &Reservations::default(),
        &mut Watch(|_| {}),
    );
    assert!(matches!(result.document, Adoption::Installed));
    assert_eq!(
        d.source_opt().unwrap().identity(),
        result.disk.observed.target.as_ref().unwrap().id
    );
    ok(result.disk);
    pair(&t, b'D', b'E');
    let a = t.path("a");
    t.write("a.bak", b"S");
    for (intent, target) in [
        (Intent::SaveAs(a.clone()), Target::Binary(None)),
        (Intent::Export(a.clone()), Target::Binary(None)),
        (Intent::SaveAs(a.clone()), Target::IntelHex(None)),
    ] {
        ok(run(&d, job(&d, intent, target, true, true), |_| {}));
        assert_eq!(fs::read(t.path("a.bak")).unwrap(), b"S");
    }
    let d = edit(&p, b'F');
    assert!(matches!(
        run(
            &d,
            job(
                &d,
                Intent::SaveAs(p.clone()),
                Target::Binary(None),
                true,
                true
            ),
            |_| {}
        )
        .problem,
        Some(Problem::UseSave)
    ));
    fs::remove_file(&p).unwrap();
    ok(run(&d, save(&d), |_| {}));
    pair(&t, b'F', b'E');
    let hex = b":0100000041BE\r\n:0100010042BC\r\n:00000001FF\r\n";
    let h = t.write("raw.hex", hex);
    let d = edit(&h, 7);
    ok(run(
        &d,
        job(&d, Intent::Save, Target::IntelHex(None), true, true),
        |_| {},
    ));
    assert_eq!(fs::read(t.path("raw.hex.bak")).unwrap(), hex);
}
#[test]
fn conflicts_and_retry() {
    let t = Temp::new();
    let p = t.write("app.bin", b"A");
    let bak = t.write("app.bin.bak", b"S");
    let d = edit(&p, b'B');
    let rejected = |r: Report| {
        assert_eq!(r.state, State::NotPublished);
        assert_eq!(r.os_success, None);
        assert!(r.problem.is_some());
        assert_eq!(fs::read(&p).unwrap(), b"A")
    };
    rejected(run(&d, save(&d), |_| {}));
    assert_eq!(fs::read(&bak).unwrap(), b"S");
    fs::remove_file(&bak).unwrap();
    for name in [
        "app.bin.bak",
        "app.bin.bak.bineditor-id.tmp",
        "app.bin.bineditor-job.tmp",
    ] {
        let mut res = Reservations::default();
        res.reserve(&t.path(name)).unwrap();
        rejected(Session::default().write(&d, save(&d), &res, &mut ()));
    }
    ok(run(&d, save(&d), |_| {}));
    let d = edit(&p, b'C');
    let held = fs::File::open(&bak).unwrap();
    held.try_lock().unwrap();
    assert_eq!(run(&d, save(&d), |_| {}).os_success, None);
    drop(held);
    fs::rename(&bak, t.path("prior")).unwrap();
    t.write("app.bin.bak", b"A");
    assert_eq!(run(&d, save(&d), |_| {}).os_success, None);
    assert_eq!(fs::read(&p).unwrap(), b"B");
    fs::remove_file(&bak).unwrap();
    fs::rename(t.path("prior"), &bak).unwrap();
    ok(run(&d, save(&d), |_| {}));
}
#[test]
fn cancellation_and_partial_publication() {
    for stage in [
        Stage::BackupSync,
        Stage::Ready,
        Stage::BackupPublished,
        Stage::BackupVerified,
        Stage::Published,
    ] {
        let t = setup();
        let p = t.path("app.bin");
        let d = edit(&p, b'C');
        let req = save(&d);
        let cancel = req.cancellation();
        let mut hit = false;
        let early = matches!(stage, Stage::BackupSync | Stage::Ready);
        let r = run(&d, req, |x| {
            if !hit && x.stage == stage {
                hit = true;
                assert_eq!(cancel.cancel(), early);
                match stage {
                    Stage::BackupPublished => {
                        fs::rename(t.path("app.bin.bak.bineditor-id.tmp"), t.path("moved")).unwrap()
                    }
                    Stage::BackupVerified => fs::write(&p, b"E").unwrap(),
                    _ => {}
                }
            }
        });
        assert!(hit);
        if early {
            assert!(r.cancelled);
            pair(&t, b'B', b'A');
            assert_eq!(r.os_success, None);
            ok(run(&d, save(&d), |_| {}));
            continue;
        }
        assert!(!r.cancelled);
        if stage == Stage::Published {
            ok(r);
            pair(&t, b'C', b'B');
            continue;
        }
        assert_eq!(r.os_success, None);
        assert!(r.problem.is_some());
        pair(
            &t,
            if stage == Stage::BackupVerified {
                b'E'
            } else {
                b'B'
            },
            b'B',
        );
        let mut s = Session::default();
        let view = s.inspect_recovery(&p).unwrap().unwrap();
        assert_eq!(view.identified(), stage == Stage::BackupVerified);
        ok(s.rescue(
            view.rescue_request(Role::PreviousBackup, &t.path("copy")),
            &Reservations::default(),
            &mut (),
        ));
        assert_eq!(fs::read(t.path("copy")).unwrap(), b"A");
        assert!(matches!(
            run(&d, save(&d), |_| {}).problem,
            Some(Problem::RecoveryRequired(_))
        ));
    }
}

#[test]
fn backup_creation_and_cleanup_outcomes() {
    for stage in [Stage::Verify, Stage::Ready, Stage::Published] {
        let t = setup();
        let p = t.path("app.bin");
        let d = edit(&p, b'C');
        let mut hit = false;
        let mut conflict = None;
        let mut publishes = 0;
        let r = run(&d, save(&d), |x| {
            if x.stage == Stage::Published {
                publishes += 1
            }
            if hit || x.stage != stage {
                return;
            }
            hit = true;
            let path = if stage == Stage::Verify {
                let output = fs::read_dir(p.parent().unwrap())
                    .unwrap()
                    .map(|x| x.unwrap().file_name().into_string().unwrap())
                    .find(|x| x.ends_with("-0.tmp"))
                    .unwrap();
                t.path(&output.replace("-0.tmp", "-1.tmp"))
            } else {
                let log = t.path("app.bin.bineditor-job.tmp");
                fs::rename(&log, t.path("held")).unwrap();
                log
            };
            fs::File::create_new(&path)
                .unwrap()
                .write_all(b"S")
                .unwrap();
            conflict = Some(path);
        });
        assert!(hit);
        assert_eq!(fs::read(conflict.as_ref().unwrap()).unwrap(), b"S");
        assert_eq!(publishes, usize::from(stage == Stage::Published));
        if stage == Stage::Published {
            assert_eq!(r.state, State::SuccessWithWarning);
            assert!(r.published && r.problem.is_none() && !r.cleanup.is_empty());
            pair(&t, b'C', b'B');
        } else {
            assert!(r.problem.is_some() && r.os_success.is_none());
            pair(&t, b'B', b'A');
            if stage == Stage::Verify {
                assert!(
                    matches!(r.problem,Some(Problem::Io(e)) if e.kind()==std::io::ErrorKind::AlreadyExists)
                );
                fs::remove_file(conflict.unwrap()).unwrap();
                ok(run(&d, save(&d), |_| {}));
            } else {
                assert!(!r.cleanup.is_empty())
            }
        }
    }
}
