mod common;
use bineditor_tool_core::{
    Document, History, OpenOptions,
    output::{Scope, Target},
    safe_output::*,
};
use common::Temp;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};
fn edit(p: &Path, b: u8) -> Document {
    let mut d = Document::open(p, OpenOptions::default()).unwrap();
    let id = d.id();
    History::default()
        .overwrite(&mut d, id, 0, 0, b, 0)
        .unwrap();
    d
}
fn job(d: &Document, intent: Intent, target: Target, backup: bool, verify: bool) -> Request {
    let scope = if matches!(intent, Intent::Export(_)) {
        Scope::Selection(d.bounds())
    } else {
        Scope::Whole
    };
    Request::new(
        d.output_request(scope, target)
            .unwrap()
            .plan(&mut |_| false)
            .unwrap(),
        intent,
        Options { verify, backup },
    )
}
fn save(d: &Document) -> Request {
    job(d, Intent::Save, Target::Binary(None), true, true)
}
struct Watch<F>(F);
impl<F: FnMut(Progress)> Observer for Watch<F> {
    fn confirm(&mut self, _: Question) -> bool {
        true
    }
    fn progress(&mut self, p: Progress) {
        (self.0)(p)
    }
}
fn run(d: &Document, req: Request, watch: impl FnMut(Progress)) -> Report {
    let r = Session::default().write(d, req, &Reservations::default(), &mut Watch(watch));
    eprintln!(
        "main {:?}, backup {:?}, stage {:?}, error {:?}, native {:?}, cleanup {:?}, retained {:?}",
        r.state,
        r.backup.as_ref().map(|x| x.state),
        r.stage,
        r.problem,
        r.os_success,
        r.cleanup,
        r.retained
    );
    r
}
fn ok(r: Report) {
    assert_eq!(r.state, State::Success, "{r:?}");
    assert!(r.published && r.cleanup.is_empty() && r.retained.is_empty())
}
fn pair(t: &Temp, main: u8, bak: u8) {
    let a = fs::read(t.path("app.bin")).unwrap();
    let b = fs::read(t.path("app.bin.bak")).unwrap();
    eprintln!("main={a:?} backup={b:?}");
    assert_eq!(a, [main]);
    assert_eq!(b, [bak]);
    assert_eq!(fs::read(t.path("other")).unwrap(), b"S");
}
fn setup() -> Temp {
    let t = Temp::new();
    t.write("other", b"S");
    let p = t.write("app.bin", b"A");
    let d = edit(&p, b'B');
    ok(run(&d, save(&d), |_| {}));
    pair(&t, b'B', b'A');
    t
}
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

fn child(t: &Temp, mode: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", "restart", "--nocapture"])
        .env("BINEDITOR_TEST_CHILD_MODE", mode)
        .current_dir(t.path(""));
    cmd
}
fn rescue_checks(session: &mut Session, view: &Recovery) {
    let res = Reservations::default();
    let source = &view.remnants()[0].path;
    let log = Path::new("app.bin.bineditor-job.tmp");
    let raw = fs::read(source).unwrap();
    let record = fs::read(log).unwrap();
    let snapshot = || {
        let mut names = fs::read_dir(".")
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    let before = snapshot();
    let d = Document::new_bin(1, &[7]).unwrap();
    assert!(matches!(
        session.write(&d, save(&d), &res, &mut ()).problem,
        Some(Problem::ChooseDestination)
    ));
    for suffix in ["/", "/."] {
        let invalid = format!("app.bin{suffix}");
        let lookup = session.inspect_recovery(Path::new(&invalid));
        let name = format!("copy.bin{suffix}");
        let plain = job(
            &d,
            Intent::SaveAs(name.clone().into()),
            Target::Binary(None),
            false,
            false,
        );
        assert!(matches!(
            session.write(&d, plain, &res, &mut ()).problem,
            Some(Problem::Unsafe)
        ));
        let req = view.rescue_request(Role::Output, Path::new(&name));
        let cancel = req.cancellation();
        let r = session.rescue(req, &res, &mut ());
        eprintln!(
            "name={name:?} lookup_rejected={} outcome={:?} error={:?} published={} native={:?} shortened={}",
            lookup.is_err(),
            r.state,
            r.problem,
            r.published,
            r.os_success,
            Path::new("copy.bin").exists()
        );
        assert!(matches!(lookup, Err(Problem::Unsafe)));
        assert!(
            matches!(r.problem, Some(Problem::Unsafe)) && !r.published && r.os_success.is_none()
        );
        assert!(!cancel.cancel());
        assert_eq!(before, snapshot());
    }
    let to = Path::new("./copy.bin");
    for stage in [
        None,
        Some(Stage::Reconcile),
        Some(Stage::Backup),
        Some(Stage::Integrity),
        Some(Stage::Ready),
        Some(Stage::Published),
    ] {
        let req = view.rescue_request(Role::Output, to);
        let cancel = req.cancellation();
        let mut hit = stage.is_none();
        if hit {
            assert!(cancel.cancel())
        }
        let mut published = 0;
        let late = stage == Some(Stage::Published);
        let r = session.rescue(
            req,
            &res,
            &mut Watch(|p: Progress| {
                if p.stage == Stage::Published {
                    published += 1
                }
                if stage == Some(p.stage)
                    && !hit
                    && p.bytes > 0
                    && (p.bytes < p.total || matches!(p.stage, Stage::Ready | Stage::Published))
                {
                    hit = true;
                    let won = cancel.cancel();
                    eprintln!("cancel {:?} {}/{} won={won}", stage, p.bytes, p.total);
                    assert_ne!(won, late);
                }
            }),
        );
        eprintln!(
            "rescue stage={stage:?} state={:?} error={:?} native={:?} published={published} cancelled={}",
            r.state, r.problem, r.os_success, r.cancelled
        );
        assert!(hit && !cancel.cancel() && r.cleanup.is_empty() && r.retained.is_empty());
        assert_eq!(published, usize::from(late));
        if late {
            assert!(!r.cancelled && r.os_success == Some(true));
            assert_eq!(r.destination, std::path::absolute(to).unwrap());
            assert_eq!(fs::read(&r.destination).unwrap(), raw);
            ok(r);
        } else {
            assert_eq!(r.state, State::NotPublished);
            assert!(
                matches!(r.problem, Some(Problem::Cancelled))
                    && r.cancelled
                    && !r.published
                    && r.os_success.is_none()
            );
            assert_eq!(before, snapshot());
        }
        assert_eq!(fs::read(source).unwrap(), raw);
        assert_eq!(fs::read(log).unwrap(), record);
        assert_eq!(
            &session
                .inspect_recovery(Path::new("./app.bin"))
                .unwrap()
                .unwrap(),
            view
        );
    }
    let r = session.rescue(view.rescue_request(Role::Output, to), &res, &mut ());
    assert!(matches!(r.problem, Some(Problem::Protected)) && r.os_success.is_none());
    assert_eq!(fs::read(to).unwrap(), raw);
    fs::remove_file(to).unwrap();
    assert_eq!(before, snapshot());
}

fn restarted(mode: &str) {
    let p = Path::new("app.bin");
    let mut session = Session::default();
    let res = Reservations::default();
    if mode == "check" {
        let view = session.inspect_recovery(p).unwrap().unwrap();
        eprintln!(
            "reopened published={} identified={} items={:?}",
            view.published(),
            view.identified(),
            view.remnants()
                .iter()
                .map(|x| (x.role, x.complete, x.version.length))
                .collect::<Vec<_>>()
        );
        assert!(view.conflicts().is_empty());
        if let Some(x) = view.remnants().iter().find(|x| x.role == Role::Output) {
            if x.complete {
                assert_eq!(fs::read(&x.path).unwrap(), b"C")
            } else {
                rescue_checks(&mut session, &view);
                assert!(!p.exists());
                assert!((1..262144).contains(&x.version.length));
                assert_eq!(
                    fs::read(&x.path).unwrap(),
                    vec![7; x.version.length as usize]
                );
            }
        } else {
            assert!(view.published());
            assert_eq!(fs::read(p).unwrap(), b"C")
        }
        return;
    }
    let (d, req) = if mode == "Generate" {
        let d = Document::new_bin(262144, &[7]).unwrap();
        let req = job(
            &d,
            Intent::SaveAs(p.into()),
            Target::Binary(None),
            false,
            true,
        );
        (d, req)
    } else {
        let d = edit(p, b'C');
        let req = save(&d);
        (d, req)
    };
    let r = session.write(
        &d,
        req,
        &res,
        &mut Watch(|x: Progress| {
            if format!("{:?}", x.stage) == mode
                && (x.stage != Stage::Generate || x.bytes >= x.total / 2 && x.bytes < x.total)
            {
                println!("STOP {:?} {}", x.stage, x.bytes);
                std::io::stdout().flush().unwrap();
                loop {
                    std::thread::park()
                }
            }
        }),
    );
    assert_eq!(mode, "rotate", "{r:?}");
    ok(r)
}
#[test]
fn restart() {
    if let Ok(mode) = std::env::var("BINEDITOR_TEST_CHILD_MODE") {
        restarted(&mode);
        return;
    }
    let t = setup();
    assert!(child(&t, "rotate").status().unwrap().success());
    pair(&t, b'C', b'B');
    for mode in ["Generate", "Ready", "BackupVerified", "Published"] {
        let t = if mode == "Generate" {
            let t = Temp::new();
            t.write("other", b"S");
            t
        } else {
            setup()
        };
        let p = t.path("app.bin");
        let mut worker = child(&t, mode).stdout(Stdio::piped()).spawn().unwrap();
        let mut hit = false;
        for line in BufReader::new(worker.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if line.contains(&format!("STOP {mode} ")) {
                eprintln!("{line}");
                hit = true;
                break;
            }
        }
        let mut s = Session::default();
        let busy = s.inspect_recovery(&p);
        if hit {
            worker.kill().unwrap()
        }
        let status = worker.wait().unwrap();
        assert!(
            hit && !status.success() && busy.is_err(),
            "{status:?} {busy:?}"
        );
        assert!(child(&t, "check").status().unwrap().success());
        let view = s.inspect_recovery(&p).unwrap().unwrap();
        let res = Reservations::default();
        view.defer();
        let view = s.inspect_recovery(&p).unwrap().unwrap();
        assert_eq!(view.published(), mode == "Published");
        if mode == "Generate" {
            let item = &view.remnants()[0];
            assert!(!item.complete);
            for path in [
                &p,
                &item.path,
                &t.path("app.bin.bak"),
                &t.path("app.bin.bineditor-job.tmp"),
            ] {
                assert_eq!(
                    s.rescue(view.rescue_request(item.role, path), &res, &mut ())
                        .state,
                    State::NotPublished
                )
            }
            let copy = t.path("copy");
            ok(s.rescue(view.rescue_request(item.role, &copy), &res, &mut ()));
            assert_eq!(fs::read(copy).unwrap(), fs::read(&item.path).unwrap());
            let unrelated = t.write(".bineditor-unregistered.tmp", b"S");
            let moved = t.path("moved");
            fs::rename(&item.path, &moved).unwrap();
            fs::write(&item.path, b"S").unwrap();
            assert!(view.confirm_delete(Some(item.role), &res).is_err());
            assert_eq!(fs::read(&item.path).unwrap(), b"S");
            let bad = s.inspect_recovery(&p).unwrap().unwrap();
            assert!(bad.remnants().is_empty() && !bad.conflicts().is_empty());
            fs::remove_file(&item.path).unwrap();
            fs::rename(moved, &item.path).unwrap();
            let log = t.path("app.bin.bineditor-job.tmp");
            let other = Temp::new();
            fs::copy(&log, other.path("app.bin.bineditor-job.tmp")).unwrap();
            assert!(s.inspect_recovery(&other.path("app.bin")).is_err());
            fs::rename(&log, t.path("old")).unwrap();
            fs::copy(t.path("old"), &log).unwrap();
            assert!(s.inspect_recovery(&p).is_err());
            fs::remove_file(&log).unwrap();
            fs::rename(t.path("old"), log).unwrap();
            assert_eq!(fs::read(unrelated).unwrap(), b"S");
        } else {
            pair(
                &t,
                if mode == "Published" { b'C' } else { b'B' },
                if mode == "Ready" { b'A' } else { b'B' },
            );
            assert!(view.identified());
            ok(s.rescue(
                view.rescue_request(Role::PreviousBackup, &t.path("prior")),
                &res,
                &mut (),
            ));
            assert_eq!(fs::read(t.path("prior")).unwrap(), b"A");
        }
        let main = fs::read(&p).ok();
        loop {
            let view = s.inspect_recovery(&p).unwrap().unwrap();
            let role = view.remnants().first().map(|x| x.role);
            view.confirm_delete(role, &res).unwrap();
            if role.is_none() {
                break;
            }
        }
        assert_eq!(fs::read(&p).ok(), main);
        assert!(s.inspect_recovery(&p).unwrap().is_none());
        assert_eq!(fs::read(t.path("other")).unwrap(), b"S");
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
