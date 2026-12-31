mod support;
use bineditor_tool_core::safe_output::{Observer, Problem, Progress, Reservations, Session, Stage};
use bineditor_tool_option_table::{
    Codec, Decision, Document,
    Kind::{self, *},
    storage::{
        Binding,
        Destination::{self, *},
        Failure, Save, Status,
    },
};
use std::{fs, path::Path};
use support::{Temp, Watch};
const TABLE: &[u8] = include_bytes!("../samples/routes.bopt.json");
const TEMPLATE: &[u8] = include_bytes!("../samples/stage.bopt-template.json");
fn open(path: &Path, k: Kind) -> Document {
    Binding::open(path, k, 0, &|| false).unwrap().0
}
fn counts(d: &Document) -> (usize, usize) {
    let Document::Table(t) = d else { panic!() };
    (
        t.features[0].options.len(),
        t.reviews
            .iter()
            .filter(|r| r.status == bineditor_tool_option_table::Status::Pending)
            .count(),
    )
}
fn saved(save: Save, session: &mut Session, watch: &mut dyn Observer) {
    let out = save.run(session, watch).unwrap();
    assert!(
        matches!(out.status, Status::Saved),
        "{:?} {:?}",
        out.status,
        out.disk
    );
}
fn routes() -> Document {
    Codec::default()
        .read(TABLE, OptionTable, &|| false)
        .unwrap()
}
fn change(d: &mut Document) {
    let Document::Table(t) = d else { panic!() };
    t.name = "Edited".into();
}
#[test]
fn independent_files_and_external_edit() {
    let tmp = Temp::new();
    let mut s = Session::default();
    let r = Reservations::default();
    let orig = tmp.path("原始 routes.bopt.json");
    let new = tmp.path("accepted.bopt.json");
    let safe = tmp.path("copy.bopt.json");
    let template = tmp.path("stage.bopt-template.json");
    for (kind, bytes, path) in [
        (OptionTable, TABLE, &orig),
        (ParseTemplate, TEMPLATE, &template),
    ] {
        let d = Codec::default()
            .read(bytes, kind.clone(), &|| false)
            .unwrap();
        let mut b = Binding::new(kind.clone());
        saved(
            b.prepare(&d, 1, New(path), &r, |_| false).unwrap(),
            &mut s,
            &mut (),
        );
        drop(b);
        let time = fs::metadata(path).unwrap().modified().unwrap();
        let before = fs::read(path).unwrap();
        assert_eq!(open(path, kind), d);
        assert_eq!(time, fs::metadata(path).unwrap().modified().unwrap());
        assert_eq!(before, fs::read(path).unwrap());
    }
    let before = fs::read(&orig).unwrap();
    let (d, mut b) = Binding::open(&orig, OptionTable, 1, &|| false).unwrap();
    assert_eq!(counts(&d), (1, 1));
    let Document::Table(t) = d else { panic!() };
    for (decision, path, expect) in [
        (Decision::SourceOnly, tmp.path("source.json"), (1, 0)),
        (Decision::Adopt, new.clone(), (2, 0)),
    ] {
        let d = Document::Table(Box::new(t.resolve("covered", decision, &|| false).unwrap()));
        saved(
            b.prepare(
                &d,
                if expect.0 == 1 { 2 } else { 3 },
                New(&path),
                &r,
                |_| false,
            )
            .unwrap(),
            &mut s,
            &mut (),
        );
        assert_eq!(open(&path, OptionTable), d);
        assert_eq!(counts(&d), expect);
    }
    assert_eq!(counts(&open(&orig, OptionTable)), (1, 1));
    let mut edit = open(&new, OptionTable);
    change(&mut edit);
    fs::write(&new, TABLE).unwrap();
    assert!(b.prepare(&edit, 4, Current, &r, |_| true).is_err());
    assert!(b.modified(4));
    assert_eq!(b.saved().unwrap().0.path(), new);
    saved(
        b.prepare(&edit, 4, New(&safe), &r, |_| false).unwrap(),
        &mut s,
        &mut (),
    );
    assert_eq!(fs::read(new).unwrap(), TABLE);
    assert_eq!(fs::read(orig).unwrap(), before);
    assert_eq!(open(&safe, OptionTable), edit);
    let (mut d, mut binding) = Binding::open(&template, ParseTemplate, 1, &|| false).unwrap();
    let old = d.clone();
    let Document::Template(t) = &mut d else {
        panic!()
    };
    assert_eq!(t.columns[4].offset, 4);
    t.columns[3].offset = 4;
    t.columns[4].offset = 3;
    for yes in [false, true] {
        let request = binding.prepare(&d, 2, Current, &r, |diff| {
            assert_eq!(diff.previous, &old);
            assert_eq!(diff.proposed, &d);
            yes
        });
        if yes {
            saved(request.unwrap(), &mut s, &mut ())
        } else {
            assert!(matches!(request, Err(Failure::Unconfirmed)));
            assert_eq!(open(&template, ParseTemplate), old)
        }
    }
    assert_eq!(open(&template, ParseTemplate), d);
    assert_eq!(open(&safe, OptionTable), edit);
}

#[test]
fn exact_version_and_protected_names() {
    let tmp = Temp::new();
    let target = tmp.path("existing");
    let copy = tmp.path("copy");
    let mut s = Session::default();
    let r = Reservations::default();
    let mut d = routes();
    change(&mut d);
    for bytes in [TEMPLATE, b"BIN", b"sheet", b"settings"] {
        fs::write(&target, bytes).unwrap();
        assert!(
            Binding::new(OptionTable)
                .prepare(&d, 1, Replace(&target), &r, |_| panic!())
                .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), bytes);
    }
    fs::write(&target, TABLE).unwrap();
    let mut b = Binding::new(OptionTable);
    assert!(b.prepare(&d, 1, New(&target), &r, |_| true).is_err());
    assert!(b.prepare(&d, 1, Replace(&target), &r, |_| false).is_err());
    let mut protected = Reservations::default();
    protected.reserve(&target).unwrap();
    protected.reserve(&copy).unwrap();
    let out = b
        .prepare(&d, 1, New(&copy), &protected, |_| panic!())
        .unwrap()
        .run(&mut s, &mut ())
        .unwrap();
    assert!(matches!(out.disk.problem, Some(Problem::Protected)));
    fs::hard_link(&target, &copy).unwrap();
    for path in [&target, &copy] {
        assert!(matches!(
            b.prepare(&d, 1, Replace(path), &protected, |_| panic!()),
            Err(Failure::Disk(Problem::Protected))
        ));
    }
    assert_eq!(fs::read(&target).unwrap(), TABLE);
    fs::remove_file(&copy).unwrap();
    let stale = b.prepare(&d, 1, Replace(&target), &r, |_| true).unwrap();
    fs::rename(&target, &copy).unwrap();
    fs::write(&target, TABLE).unwrap();
    assert!(matches!(
        stale.run(&mut s, &mut ()).unwrap().status,
        Status::NotSaved
    ));
    saved(
        b.prepare(&d, 1, Replace(&target), &r, |_| true).unwrap(),
        &mut s,
        &mut (),
    );
    let next = routes();
    let before = fs::read(&target).unwrap();
    let external = String::from_utf8(before.clone())
        .unwrap()
        .replace("Edited", "Extern");
    assert_eq!(before.len(), external.len());
    assert_ne!(before, external.as_bytes());
    fs::write(&target, &external).unwrap();
    assert!(b.prepare(&next, 2, Current, &r, |_| true).is_err());
    fs::remove_file(&target).unwrap();
    assert!(b.prepare(&next, 2, Current, &r, |_| true).is_err());
    assert!(!target.exists());
    let req = b.prepare(&next, 2, New(&target), &r, |_| true).unwrap();
    assert!(matches!(
        req.run(&mut s, &mut ()).unwrap().status,
        Status::NotSaved
    ));

    assert_eq!(fs::read(copy).unwrap(), TABLE);
}

#[test]
fn cancel_collision_and_reconcile() {
    let tmp = Temp::new();
    let mut s = Session::default();
    let r = Reservations::default();
    let path = tmp.path("main");
    fs::write(&path, TABLE).unwrap();
    let (mut d, mut b) = Binding::open(&path, OptionTable, 7, &|| false).unwrap();
    change(&mut d);
    for stage in [Stage::Generate, Stage::Ready, Stage::Published] {
        let req = b.prepare(&d, 8, Current, &r, |_| false).unwrap();
        let token = req.cancellation();
        let mut hit = false;
        let out = req
            .run(
                &mut s,
                &mut Watch(|p: Progress| {
                    if p.stage == stage && !hit {
                        hit = true;
                        assert_eq!(token.cancel(), stage != Stage::Published)
                    }
                }),
            )
            .unwrap();
        assert!(hit && !token.cancel());
        if stage != Stage::Published {
            assert!(out.disk.cancelled && out.disk.cleanup.is_empty());
            assert_eq!(fs::read(&path).unwrap(), TABLE);
            assert_eq!(b.saved().unwrap().1, 7);
        } else {
            assert!(matches!(out.status, Status::Saved));
            assert_eq!(b.saved().unwrap().1, 8);
            assert!(b.modified(9) && !b.modified(8));
        }
    }
    let other = tmp.path("new");
    let req = b.prepare(&d, 9, New(&other), &r, |_| true).unwrap();
    let out = req
        .run(
            &mut s,
            &mut Watch(|p: Progress| {
                if p.stage == Stage::Ready {
                    fs::write(&other, b"other").unwrap()
                }
            }),
        )
        .unwrap();
    assert!(matches!(out.status, Status::NotSaved));
    assert_eq!(fs::read(&other).unwrap(), b"other");
    fs::remove_file(&other).unwrap();
    let moved = tmp.path("moved");
    let out = b
        .prepare(&d, 9, New(&other), &r, |_| true)
        .unwrap()
        .run(
            &mut s,
            &mut Watch(|p: Progress| {
                if p.stage == Stage::Published {
                    fs::rename(&other, &moved).unwrap();
                }
            }),
        )
        .unwrap();
    assert!(matches!(out.status, Status::WrittenPending(_)));
    assert_eq!(b.saved().unwrap().0.path(), path);
    assert!(b.modified(9) && b.recheck(&mut s).is_err());
    assert!(
        b.prepare(&d, 10, Destination::Current, &r, |_| true)
            .is_err()
    );
    fs::write(&other, TABLE).unwrap();
    assert!(b.recheck(&mut s).is_err());
    assert_eq!(fs::read(&other).unwrap(), TABLE);
    fs::remove_file(&other).unwrap();
    fs::rename(moved, &other).unwrap();
    let time = fs::metadata(&other).unwrap().modified().unwrap();
    assert_eq!(b.recheck(&mut s).unwrap(), 9);
    assert_eq!(b.saved().unwrap().0.path(), other);
    assert_eq!(time, fs::metadata(other).unwrap().modified().unwrap());
}
