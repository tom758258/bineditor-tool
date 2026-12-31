// Keep subprocess creation separate from ordinary backup tests: on Linux a
// child can briefly inherit another test's open file descriptions before exec.
mod backup_support;
mod common;
use backup_support::{Watch, edit, job, ok, pair, save, setup};
use bineditor_tool_core::{Document, output::Target, safe_output::*};
use common::Temp;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
};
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
