use super::*;
use crate::workspace::tests::Temp;
use std::fs;

const ROUTES: &[u8] =
    include_bytes!("../../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json");

fn wait<T>(ws: &mut Workspace, mut job: Job<T>) -> Result<Done<T>, Message> {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(r) = job.poll(ws) {
            return r;
        }
        assert!(Instant::now() < end, "task did not finish");
        thread::sleep(Duration::from_millis(1));
    }
}

fn send(ws: &mut Workspace, file: &File, request: Request) -> Result<Done<()>, Message> {
    let job = ws.table_file(&egui::Context::default(), file, None, request)?;
    wait(ws, job)
}

#[test]
fn replacement_waits_without_a_session_lock_and_rechecks_the_confirmed_file() {
    let tmp = Temp::new();
    let mut ws = Workspace::default();
    let ctx = egui::Context::default();
    let path = tmp.0.join("original.json");
    let target = tmp.0.join("other.json");
    for p in [&path, &target] {
        fs::write(p, ROUTES).unwrap();
    }
    let Done::Opened(mut table, file) =
        send(&mut ws, &File::default(), Request::Open(path.clone(), 7)).unwrap()
    else {
        panic!()
    };
    Arc::make_mut(&mut table).name = "Revised".into();
    for cancel in [true, false] {
        let request = Request::Save(table.clone(), 8, Some(target.clone()));
        let job: Job<()> = ws.table_file(&ctx, &file, None, request).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        while job.prompt().is_none() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
        assert_eq!(job.prompt(), Some(target.clone()));
        assert!(ws.output.session.try_lock().is_ok());
        assert!(ws.busy() && !ws.can_replace());
        assert!(ws.table_edit(&ctx, |_| ()).is_err());
        if cancel {
            job.cancel();
            assert!(wait(&mut ws, job).is_err());
            assert_eq!(fs::read(&target).unwrap(), ROUTES);
        } else {
            fs::rename(&target, tmp.0.join("moved")).unwrap();
            fs::write(&target, b"other writer").unwrap();
            job.answer(true);
            let Done::Saved(b, SaveResult::NotConfirmed, _) = wait(&mut ws, job).unwrap() else {
                panic!()
            };
            assert_eq!(b.saved(), Some((path.as_path(), 7)));
            assert!(b.modified(8));
            assert_eq!(fs::read(&target).unwrap(), b"other writer");
        }
        assert!(!ws.busy());
        assert_eq!(fs::read(&path).unwrap(), ROUTES);
    }
}

#[test]
fn protected_and_unreservable_names_block_table_output() {
    let tmp = Temp::new();
    let mut ws = Workspace::default();
    let source = tmp.0.join("background.bin");
    let alias = tmp.0.join("alias.json");
    fs::write(&source, ROUTES).unwrap();
    fs::hard_link(&source, &alias).unwrap();
    let binary = Document::open(
        &source,
        OpenOptions {
            read_only: true,
            ..Default::default()
        },
    )
    .unwrap();
    ws.tabs.push(Tab::new(42, binary));
    ws.state_root = Some(tmp.0.clone());
    let file = File::default();
    assert!(send(&mut ws, &file, Request::Open(alias.clone(), 1)).is_err());
    let save = |to| Request::Save(Arc::new(Table::new("New")), 1, Some(to));
    assert!(send(&mut ws, &file, save(alias)).is_err());
    assert_eq!(fs::read(&source).unwrap(), ROUTES);
    let settings = tmp.0.join("settings.json");
    assert!(matches!(
        send(&mut ws, &file, save(settings.clone())),
        Ok(Done::Saved(_, SaveResult::NotConfirmed, _))
    ));
    assert!(!settings.exists());
    // An unreservable auxiliary directory must not silently lose its reservations.
    ws.state_root = Some(tmp.0.join("invalid\0root"));
    let other = tmp.0.join("unused.json");
    assert!(send(&mut ws, &File::default(), save(other.clone())).is_err());
    assert!(!other.exists());
}

#[test]
fn option_reservations_allow_only_the_owning_current_binding() {
    let tmp = Temp::new();
    let mut ws = Workspace::default();
    let path = tmp.0.join("applied.bopt.json");
    let alias = tmp.0.join("alias.bopt.json");
    fs::write(&path, ROUTES).unwrap();
    let Done::Opened(mut table, file) =
        send(&mut ws, &File::default(), Request::Open(path.clone(), 1)).unwrap()
    else {
        panic!()
    };
    let own = file.owner();
    ws.option_files.push((own, file.version().unwrap()));
    let Done::Opened(_, other) =
        send(&mut ws, &File::default(), Request::Open(path.clone(), 1)).unwrap()
    else {
        panic!()
    };
    assert_ne!(other.owner(), own);
    Arc::make_mut(&mut table).name = "Current first save".into();
    for (binding, destination) in [(&other, None), (&File::default(), Some(path.clone()))] {
        assert!(
            send(
                &mut ws,
                binding,
                Request::Save(table.clone(), 2, destination)
            )
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), ROUTES);
    }
    // No overwrite acknowledgement is needed for the owner’s exact Current path.
    let Done::Saved(file, result, _) =
        send(&mut ws, &file, Request::Save(table.clone(), 2, None)).unwrap()
    else {
        panic!()
    };
    assert!(result.confirmed());
    assert_eq!(file.owner(), own); // new worker slot, same binding identity
    let first = fs::read(&path).unwrap();
    // The applied immutable snapshot still has the previous FileVersion.
    // A later explicit Current save must not block itself.
    ws.option_files.push((own, file.version().unwrap()));
    Arc::make_mut(&mut table).name = "Current second save".into();
    let Done::Saved(file, result, _) = send(&mut ws, &file, Request::Save(table, 3, None)).unwrap()
    else {
        panic!()
    };
    assert!(result.confirmed());
    assert_eq!(file.owner(), own);
    assert_ne!(fs::read(&path).unwrap(), first);
    let second = fs::read(&path).unwrap();
    fs::hard_link(&path, &alias).unwrap();
    // The current file has changed from the applied snapshot, but the
    // reservation protects live aliases as well as the original identity.
    let draft = Table::new("Cannot replace alias");
    assert!(
        send(
            &mut ws,
            &File::default(),
            Request::Save(Arc::new(draft), 4, Some(alias.clone()))
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), second);
    assert_eq!(fs::read(&alias).unwrap(), second);
}

#[test]
fn option_pending_destinations_guard_template_and_recheck_by_owner() {
    let tmp = Temp::new();
    let mut ws = Workspace::default();
    let initial = tmp.0.join("original.bopt.json");
    let pending = tmp.0.join("pending.bopt.json");
    let moved = tmp.0.join("published.bin");
    let template = tmp.0.join("pending.bopt-template.json");
    fs::write(&initial, ROUTES).unwrap();

    let (doc, mut binding) = Binding::open(&initial, OptionTable, 1, &|| false).unwrap();
    struct MoveOnPublish<'a>(&'a Path, &'a Path);
    impl disk::Observer for MoveOnPublish<'_> {
        fn progress(&mut self, p: disk::Progress) {
            if p.stage == disk::Stage::Published {
                fs::rename(self.0, self.1).unwrap();
            }
        }
    }
    let outcome = binding
        .prepare(
            &doc,
            2,
            Destination::New(&pending),
            &Reservations::default(),
            |_| true,
        )
        .unwrap()
        .run(
            &mut ws.output.session.lock().unwrap(),
            &mut MoveOnPublish(&pending, &moved),
        )
        .unwrap();
    assert!(matches!(outcome.status, Status::WrittenPending(_)));
    let file = File::new(binding);
    assert_eq!(file.pending().unwrap().0, pending);
    fs::rename(&moved, &pending).unwrap();
    ws.option_files
        .push((file.owner(), file.version().unwrap()));
    ws.option_pending_paths
        .push((file.owner(), pending.clone()));
    let original = fs::read(&pending).unwrap();
    let other = File::default();
    ws.option_pending_paths
        .push((other.owner(), pending.clone()));
    assert!(send(&mut ws, &file, Request::Recheck).is_err());
    assert_eq!(fs::read(&pending).unwrap(), original);
    ws.option_pending_paths
        .retain(|(id, _)| *id != other.owner());
    let Done::Checked(file, 2) = send(&mut ws, &file, Request::Recheck).unwrap() else {
        panic!()
    };
    assert_eq!(file.saved().unwrap().0, pending);

    let sample = include_bytes!(
        "../../../../../crates/bineditor-tool-option-table/samples/stage.bopt-template.json"
    );
    let Definition::Template(def) = Codec::default()
        .read(sample, opt::Kind::ParseTemplate, &|| false)
        .unwrap()
    else {
        panic!()
    };
    ws.option_pending_paths
        .push((other.owner(), template.clone()));
    let result = send(&mut ws, &file, Request::SaveTemplate(def, template.clone()));
    assert!(!matches!(
        result,
        Ok(Done::Saved(
            _,
            SaveResult::Saved | SaveResult::SavedWithWarning,
            _
        ))
    ));
    assert!(!template.exists());
    // Existing pending target (and aliases) reject before prompting, too.
    fs::write(&template, sample).unwrap();
    let alias = tmp.0.join("template-alias.json");
    fs::hard_link(&template, &alias).unwrap();
    let Definition::Template(def) = Codec::default()
        .read(sample, opt::Kind::ParseTemplate, &|| false)
        .unwrap()
    else {
        panic!()
    };
    let ctx = egui::Context::default();
    let mut job: Job<()> = ws
        .table_file(&ctx, &file, None, Request::SaveTemplate(def, alias.clone()))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            job.prompt().is_none(),
            "reserved template alias offered overwrite"
        );
        if let Some(result) = job.poll(&mut ws) {
            assert!(result.is_err());
            break;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert_eq!(fs::read(&template).unwrap(), sample);
    assert_eq!(fs::read(&alias).unwrap(), sample);
}

#[test]
fn reopening_verified_binding_keeps_owner_and_cancelled_authority() {
    let tmp = Temp::new();
    let mut ws = Workspace::default();
    let path = tmp.0.join("applied.bopt.json");
    fs::write(&path, ROUTES).unwrap();
    let Done::Opened(_, file) =
        send(&mut ws, &File::default(), Request::Open(path.clone(), 7)).unwrap()
    else {
        panic!()
    };
    let expected = file.version().unwrap();
    let ctx = egui::Context::default();
    let mut job: Job<()> = ws
        .table_file(&ctx, &file, None, Request::Reopen(1))
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !job.ready_for_test() {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    // Completion before adoption, then cancellation. Existing binding must
    // remain usable rather than moving out of the panel's only slot.
    job.cancel();
    assert!(job.poll(&mut ws).unwrap().is_err());
    assert_eq!(file.version(), Some(expected));
    let Done::Opened(table, reopened) = send(&mut ws, &file, Request::Reopen(1)).unwrap() else {
        panic!()
    };
    assert_eq!(reopened.owner(), file.owner());
    assert_eq!(reopened.saved(), Some((path.as_path(), 1)));
    assert_eq!(table.name, "Routes");
    fs::write(&path, b"external").unwrap();
    assert!(send(&mut ws, &reopened, Request::Reopen(1)).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"external");
}
