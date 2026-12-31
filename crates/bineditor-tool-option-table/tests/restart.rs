mod support;
use bineditor_tool_core::safe_output::{Progress, Reservations, Session, Stage};
use bineditor_tool_option_table::{
    Decision, Document,
    Kind::OptionTable,
    Status,
    storage::{Binding, Candidate, Destination, Status as Saved},
};
use std::{fs, path::Path, process::Command};
use support::{Temp, Watch};

fn check(path: &Path, expected: (usize, usize)) {
    let (Document::Table(t), _) = Binding::open(path, OptionTable, 0, &|| false).unwrap() else {
        panic!()
    };
    assert_eq!(
        (
            t.features[0].options.len(),
            t.reviews
                .iter()
                .filter(|r| r.status == Status::Pending)
                .count()
        ),
        expected
    );
}
#[test]
fn interrupted_output() {
    let mut session = Session::default();
    let reserved = Reservations::default();
    if let Some(mode) = std::env::var_os("BINEDITOR_OPTION_INTERRUPT") {
        let (Document::Table(t), mut binding) =
            Binding::open(Path::new("main.json"), OptionTable, 1, &|| false).unwrap()
        else {
            panic!()
        };
        let mut accepted = t.resolve("covered", Decision::Adopt, &|| false).unwrap();
        accepted.features[0].options[0].description = "A".repeat(100_000);
        let doc = Document::Table(Box::new(accepted));
        binding
            .prepare(&doc, 2, Destination::Current, &reserved, |_| false)
            .unwrap()
            .run(
                &mut session,
                &mut Watch(|p: Progress| {
                    if (p.stage == Stage::Generate
                        && p.bytes > 0
                        && p.bytes < p.total
                        && mode == "partial")
                        || (p.stage == Stage::Ready && mode == "ready")
                        || (p.stage == Stage::Published && mode == "published")
                    {
                        std::process::exit(73)
                    }
                }),
            )
            .unwrap();
        panic!("missing interruption");
    }
    for mode in ["partial", "ready", "published"] {
        let tmp = Temp::new();
        let target = tmp.path("main.json");
        fs::write(&target, include_bytes!("../samples/routes.bopt.json")).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "interrupted_output"])
            .current_dir(tmp.path(""))
            .env("BINEDITOR_OPTION_INTERRUPT", mode)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(73));
        let published = mode == "published";
        check(&target, if published { (2, 0) } else { (1, 1) });
        let before = fs::read(&target).unwrap();
        let view = session.inspect_recovery(&target).unwrap().unwrap();
        assert_eq!(view.published(), published);
        let candidate = Candidate::inspect(&session, &target, OptionTable).unwrap();
        assert_eq!(candidate.is_some(), mode == "ready");
        if let Some(c) = candidate {
            let mut b = Binding::new(OptionTable);
            let dest = tmp.path("copy.json");
            assert!(c.copy(&mut b, 1, &target, &reserved).is_err());
            let out = c
                .copy(&mut b, 1, &dest, &reserved)
                .unwrap()
                .run(&mut session, &mut ())
                .unwrap();
            assert!(matches!(out.status, Saved::Saved), "{:?}", out.disk);
            check(&dest, (2, 0));
            assert!(c.copy(&mut b, 2, &dest, &reserved).is_err());
            let item = &view.remnants()[0];
            fs::write(&item.path, include_bytes!("../samples/routes.bopt.json")).unwrap();
            assert!(Candidate::inspect(&session, &target, OptionTable).is_err());
            assert!(
                c.copy(&mut b, 2, &tmp.path("other"), &reserved)
                    .unwrap()
                    .run(&mut session, &mut ())
                    .is_err()
            );
        }
        assert_eq!(fs::read(target).unwrap(), before);
    }
}
