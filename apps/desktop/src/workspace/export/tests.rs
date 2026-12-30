use super::*;
use crate::workspace::tests::Temp;
use std::fs;
fn pump(w: &mut Workspace, c: &egui::Context, until: impl Fn(&Workspace) -> bool) {
    let start = Instant::now();
    while !until(w) {
        w.poll(c);
        assert!(start.elapsed() < Duration::from_secs(20), "{:?}", w.failure);
        thread::yield_now()
    }
}
fn finish(w: &mut Workspace, c: &egui::Context) {
    pump(w, c, |w| !w.busy() && w.queued.is_none())
}
fn setup() -> (Workspace, egui::Context, Temp) {
    let mut w = Workspace::default();
    w.create_tab(
        Document::new_bin(4, &[1, 2, 3, 4]).unwrap(),
        AddressUnit::Byte,
        0,
    );
    w.active_tab_mut()
        .unwrap()
        .position
        .set_selection(Some(Selection {
            anchor: 2,
            cursor: 1,
        }));
    (w, egui::Context::default(), Temp::new())
}
fn spec(w: &Workspace, p: &Path) -> Spec {
    Spec {
        key: w.export_key().unwrap(),
        path: p.into(),
        target: out::Target::Binary(None),
        verify: true,
        gap_fill_draft: "FF".into(),
        serial: operation_id(),
    }
}
fn start(w: &mut Workspace, c: &egui::Context, p: &Path) {
    let s = spec(w, p);
    w.preview_export(s.clone(), None, c);
    finish(w, c);
    assert!(w.output.ready.is_some(), "{:?}", w.failure);
    w.send_export(&s, c);
    assert!(w.output.running.is_some())
}
fn question(w: &mut Workspace, c: &egui::Context, reason: disk::Reason) -> u64 {
    pump(w, c, |w| {
        w.output
            .running
            .as_ref()
            .is_none_or(|r| r.monitor.lock().unwrap().prompt.is_some())
    });
    let m = w
        .output
        .running
        .as_ref()
        .expect("expected question")
        .monitor
        .lock()
        .unwrap();
    let q = m.prompt.as_ref().unwrap();
    assert_eq!(q.reason, reason);
    q.id
}
#[test]
fn selection_files_wait_overwrite_protection_and_close() {
    let (mut w, c, t) = setup();
    let bg = t.0.join("other.bin");
    fs::write(&bg, [9]).unwrap();
    w.tabs.push(Tab::new(
        10,
        Document::open(&bg, Default::default()).unwrap(),
    ));
    let path = t.0.join("選區.hex");
    let backup = t.0.join("選區.hex.bak");
    fs::write(&backup, [77]).unwrap();
    start(&mut w, &c, &path);
    let run = w.output.running.as_ref().unwrap();
    let monitor = run.monitor.clone();
    let ticket = monitor.lock().unwrap().ticket.clone().unwrap();
    assert!(!w.active_tab().unwrap().editable());
    let second = t.0.join("queued.bin");
    let next = spec(&w, &second);
    w.preview_export(next.clone(), None, &c);
    assert!(w.queued.is_some());
    finish(&mut w, &c);
    assert_eq!(w.output.ready.as_ref().unwrap().0, next);
    assert!(!ticket.cancel() && !second.exists());
    assert_eq!(fs::read(&path).unwrap(), [2, 3]);
    w.send_export(&next, &c);
    finish(&mut w, &c);
    assert_eq!(fs::read(&second).unwrap(), [2, 3]);
    for yes in [false, true] {
        fs::write(&path, [8]).unwrap();
        start(&mut w, &c, &path);
        let q = question(&mut w, &c, disk::Reason::Overwrite);
        w.request_close(Close::Exit);
        w.answer_close(None);
        w.answer_output(q, yes);
        finish(&mut w, &c);
        assert_eq!(
            fs::read(&path).unwrap(),
            if yes { vec![2, 3] } else { vec![8] }
        )
    }
    fs::write(&path, [5]).unwrap();
    start(&mut w, &c, &path);
    question(&mut w, &c, disk::Reason::Overwrite);
    w.request_close(Close::Exit);
    w.answer_close(Some(true));
    finish(&mut w, &c);
    assert!(w.active_tab().unwrap().editable() && !w.exit_ready);
    assert_eq!(fs::read(&path).unwrap(), [5]);
    start(&mut w, &c, &bg);
    finish(&mut w, &c);
    let alias = t.0.join("alias.bin");
    fs::hard_link(&bg, &alias).unwrap();
    start(&mut w, &c, &alias);
    finish(&mut w, &c);
    assert_eq!(fs::read(&bg).unwrap(), [9]);
    assert_eq!(fs::read(&backup).unwrap(), [77]);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        start(&mut w, &c, &path);
        finish(&mut w, &c);
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), [5]);
        start(&mut w, &c, &path);
        let q = question(&mut w, &c, disk::Reason::Overwrite);
        w.answer_output(q, true);
        finish(&mut w, &c);
        assert_eq!(fs::read(path).unwrap(), [2, 3])
    }
}
#[test]
fn selection_recovery_after_interruption() {
    const MODE: &str = "BINEDITOR_SELECTION_CHILD";
    if let Ok(stage) = std::env::var(MODE) {
        struct Stop(String);
        impl disk::Observer for Stop {
            fn confirm(&mut self, _: disk::Question) -> bool {
                true
            }
            fn progress(&mut self, p: disk::Progress) {
                if format!("{:?}", p.stage) == self.0
                    && (p.stage != disk::Stage::Generate || p.bytes > 0 && p.bytes < p.total)
                {
                    std::process::exit(42)
                }
            }
        }
        let d = Document::new_bin(262144, &[7]).unwrap();
        let p = d
            .output_request(out::Scope::Selection(d.bounds()), out::Target::Binary(None))
            .unwrap()
            .plan(&mut |_| false)
            .unwrap();
        let (r, _) = d
            .selection_export(p, "out.bin".into(), false)
            .unwrap()
            .write(
                &mut Default::default(),
                &Default::default(),
                &mut Stop(stage),
            );
        panic!("missed stop {r:?}")
    }
    for mode in ["Generate", "Ready", "Published"] {
        let (mut w, c, t) = setup();
        let dest = t.0.join("out.bin");
        let existing = mode == "Ready";
        let late = mode == "Generate";
        let request = spec(&w, &dest);
        if late {
            w.preview_export(request.clone(), None, &c);
            finish(&mut w, &c);
            assert!(w.output.ready.is_some());
        }
        if existing {
            fs::write(&dest, [99]).unwrap()
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "workspace::export::tests::selection_recovery_after_interruption",
            ])
            .current_dir(&t.0)
            .env(MODE, mode)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
        if late {
            // The journal appeared after preview. A queued preview must
            // neither replace the recovery prompt nor publish either file.
            w.send_export(&request, &c);
            let next = spec(&w, &t.0.join("next.bin"));
            w.preview_export(next.clone(), None, &c);
            assert!(w.queued.is_some());
            finish(&mut w, &c);
            assert_eq!(w.output.ready.take().unwrap().0, next);
            assert!(!next.path.exists() && !dest.exists());
            assert_eq!(w.output.found.len(), 1);
        } else if existing {
            w.launch_open(OpenRequest::new(dest.clone(), Default::default()), &c)
        } else {
            w.preview_export(spec(&w, &dest), None, &c)
        }
        finish(&mut w, &c);
        let found = w.output.found.pop_front().unwrap();
        if mode == "Published" {
            assert!(found.1.published() && found.1.remnants().is_empty());
            w.output.found.push_back(found);
            w.recover(ActionRequest::Delete(None), &c);
            finish(&mut w, &c);
            assert_eq!(fs::read(&dest).unwrap(), vec![7; 262144]);
            assert!(w.output.found.is_empty());
            continue;
        }
        let item = &found.1.remnants()[0];
        assert_eq!(item.complete, existing);
        let p = item.path.clone();
        let raw = fs::read(&p).unwrap();
        assert!(!raw.is_empty() && raw.iter().all(|b| *b == 7));
        w.inspect_output(dest.clone(), false, &c);
        finish(&mut w, &c);
        let copy = t.0.join("copy");
        fs::write(&copy, [83]).unwrap();
        w.recover(ActionRequest::Rescue(item.role, copy.clone()), &c);
        finish(&mut w, &c);
        assert_eq!(fs::read(&copy).unwrap(), [83]);
        fs::remove_file(&copy).unwrap();
        w.inspect_output(dest.clone(), false, &c);
        finish(&mut w, &c);
        w.recover(ActionRequest::Rescue(item.role, copy.clone()), &c);
        finish(&mut w, &c);
        assert_eq!(fs::read(copy).unwrap(), raw);
        assert_eq!(fs::read(&p).unwrap(), raw);
        w.inspect_output(dest.clone(), false, &c);
        finish(&mut w, &c);
        let options = OpenOptions {
            format: FormatChoice::Explicit(Format::Binary),
            read_only: true,
        };
        w.create_tab(
            Document::open(&p, options).unwrap(),
            AddressUnit::Byte,
            w.epoch,
        );
        let id = w.active.unwrap();
        w.recover(ActionRequest::Delete(Some(item.role)), &c);
        finish(&mut w, &c);
        assert_eq!(fs::read(&p).unwrap(), raw);
        w.request_close(Close::Page(id));
        w.inspect_output(dest.clone(), false, &c);
        finish(&mut w, &c);
        w.recover(ActionRequest::Delete(Some(item.role)), &c);
        finish(&mut w, &c);
        assert!(!p.exists());
        w.recover(ActionRequest::Delete(None), &c);
        finish(&mut w, &c);
        assert!(w.output.found.is_empty());
        if existing {
            assert_eq!(fs::read(dest).unwrap(), [99])
        } else {
            assert!(!dest.exists())
        }
    }
}

#[test]
fn output_diagnostics_distinguish_pure_cancellation_and_final_check_failure() {
    let path = Path::new("test.bin");
    let stream = |final_check| {
        disk::Problem::Stream(Box::new(out::Failure {
            origin: out::Origin {
                id: 1,
                version: 0,
                permission: bineditor_tool_core::Permission::Editable,
                format: Format::Binary,
            },
            status: out::Status {
                operation: out::Operation::Verify,
                done: 1,
                total: 2,
            },
            problem: out::Problem::Core(Error::Cancelled),
            final_check,
        }))
    };
    let pure = problem(path, &stream(None));
    let mixed = problem(path, &stream(Some(Box::new(Error::SourceChanged))));
    assert!(pure.get(Lang::En).contains("Cancelled"));
    assert!(!pure.get(Lang::En).contains("Operation failed"));
    assert!(!pure.get(Lang::Zh).contains("作業失敗"));
    assert!(mixed.get(Lang::En).contains("Operation failed"));
    assert!(mixed.get(Lang::En).contains("SourceChanged"));
    assert!(mixed.get(Lang::Zh).contains("作業失敗"));
    assert!(mixed.get(Lang::Zh).contains("SourceChanged"));
}

#[test]
fn bookmark_path_adoption_follows_actual_save_and_reopen() {
    let (mut w, c, t) = setup();
    let id = w.active.unwrap();
    let a = t.0.join("A.bin");
    let b = t.0.join("B.bin");
    w.bookmarks.set(id, None, 2, Some("source mark".into()));
    w.bookmarks
        .set(id, Some(&b), 1, Some("destination mark".into()));
    let save_to = |w: &mut Workspace, path: &Path| {
        let k = w.save_key(id).unwrap();
        w.plan_save(k, Some(path.to_owned()), &c);
        finish(w, &c);
        let p = w.output.saves.ready.take().expect("save preview");
        w.send_save(p, &c);
        finish(w, &c);
        assert_eq!(w.active_tab().unwrap().path.as_deref(), Some(path));
        assert_eq!(fs::read(path).unwrap(), [1, 2, 3, 4]);
    };
    save_to(&mut w, &a);
    assert!(w.bookmarks.marks(id, None).is_none());
    assert_eq!(w.bookmarks.marks(id, Some(&a)).unwrap()[&2], "source mark");
    #[cfg(unix)]
    {
        let alias = t.0.join("alias.bin");
        fs::hard_link(&a, &alias).unwrap();
        let count = w.tabs.len();
        w.launch_open(OpenRequest::new(alias.clone(), OpenOptions::default()), &c);
        finish(&mut w, &c);
        assert_eq!(w.tabs.len(), count);
        assert_eq!(w.active_tab().unwrap().path.as_deref(), Some(a.as_path()));
        assert!(w.bookmarks.marks(id, Some(&alias)).is_none());
    }
    save_to(&mut w, &b);
    assert_eq!(
        w.bookmarks.marks(id, Some(&b)).unwrap()[&1],
        "destination mark"
    );
    assert!(!w.bookmarks.marks(id, Some(&b)).unwrap().contains_key(&2));
    assert_eq!(w.bookmarks.marks(id, Some(&a)).unwrap()[&2], "source mark");
    w.request_close(Close::All);
    finish(&mut w, &c);
    for (path, byte) in [(&a, 2), (&b, 1)] {
        w.launch_open(OpenRequest::new(path.clone(), OpenOptions::default()), &c);
        finish(&mut w, &c);
        let tab = w.active_tab().unwrap();
        assert_eq!(tab.path.as_ref(), Some(path));
        assert!(
            w.bookmarks
                .marks(tab.id, tab.path.as_deref())
                .unwrap()
                .contains_key(&byte)
        );
    }
}

#[test]
fn bookmarks_do_not_shift_on_edits_or_undo_and_reappear_after_growth() {
    let mut w = Workspace::default();
    let c = egui::Context::default();
    let t = Temp::new();
    let original = t.0.join("fixed.bin");
    let bytes: Vec<_> = (0..64u8).collect();
    fs::write(&original, &bytes).unwrap();
    w.launch_open(
        OpenRequest::new(original.clone(), OpenOptions::default()),
        &c,
    );
    finish(&mut w, &c);
    let id = w.active.unwrap();
    w.bookmarks
        .set(id, Some(&original), 0x20, Some("fixed".into()));
    let target = w.edit_target().unwrap();
    let data = vec![0xA1, 0xA2, 0xA3];
    let preview = w.preview(target, 0, &data, 3, EditMode::Insert).unwrap();
    w.submit(target, &preview, data.clone(), &c).unwrap();
    assert_eq!(w.active_tab().unwrap().cell(0x20), Cell::Data(0x1D));
    assert_eq!(w.active_tab().unwrap().cell(0x23), Cell::Data(0x20));
    assert_eq!(
        w.bookmarks.marks(id, Some(&original)).unwrap()[&0x20],
        "fixed"
    );
    let key = w.save_key(id).unwrap();
    w.plan_save(key, None, &c);
    finish(&mut w, &c);
    let expected: Vec<_> = data.into_iter().chain(bytes).collect();
    assert_eq!(fs::read(&original).unwrap(), expected);
    w.request_close(Close::All);
    finish(&mut w, &c);
    w.launch_open(
        OpenRequest::new(original.clone(), OpenOptions::default()),
        &c,
    );
    finish(&mut w, &c);
    let id = w.active.unwrap();
    assert_eq!(w.active_tab().unwrap().cell(0x20), Cell::Data(0x1D));
    let target = w.edit_target().unwrap();
    let request = EditRequest::Crop { target: 32 };
    let preview = w.resize_preview(target, request).unwrap();
    w.submit_resize(target, &preview, request, &c).unwrap();
    assert!(!w.active_tab().unwrap().position.contains(0x20));
    assert_eq!(
        w.bookmarks.marks(id, Some(&original)).unwrap()[&0x20],
        "fixed"
    );
    w.history_move_with_context(false, &c);
    assert!(w.active_tab().unwrap().position.contains(0x20));
    assert_eq!(
        w.bookmarks.marks(id, Some(&original)).unwrap()[&0x20],
        "fixed"
    );
    w.history_move_with_context(true, &c);
    assert!(!w.active_tab().unwrap().position.contains(0x20));
    assert_eq!(
        w.bookmarks.marks(id, Some(&original)).unwrap()[&0x20],
        "fixed"
    );
}

#[test]
fn bookmarks_store_paths_are_protected_through_open_save_and_export() {
    let (mut w, c, t) = setup();
    let root = t.0.join("settings");
    fs::create_dir(&root).unwrap();
    let main = root.join("bookmarks.json");
    let backup = root.join("bookmarks.json.bak");
    fs::write(&main, b"KEEP").unwrap();
    w.state_root = Some(root);
    let id = w.active.unwrap();
    w.launch_open(
        OpenRequest::new(
            main.clone(),
            OpenOptions {
                format: FormatChoice::Explicit(Format::Binary),
                ..Default::default()
            },
        ),
        &c,
    );
    finish(&mut w, &c);
    assert_eq!(w.active, Some(id));
    assert_eq!(w.tabs.len(), 1);
    for protected in [&main, &backup] {
        let k = w.save_key(id).unwrap();
        w.plan_save(k, Some(protected.clone()), &c);
        finish(&mut w, &c);
        assert!(w.output.saves.ready.is_none());
        let s = spec(&w, protected);
        w.preview_export(s, None, &c);
        finish(&mut w, &c);
        assert!(w.output.ready.is_none());
    }
    assert_eq!(fs::read(&main).unwrap(), b"KEEP");
    assert!(!backup.exists());
    let safe = t.0.join("bookmarks.json");
    fs::write(&safe, [1, 2, 3]).unwrap();
    w.launch_open(
        OpenRequest::new(
            safe,
            OpenOptions {
                format: FormatChoice::Explicit(Format::Binary),
                ..Default::default()
            },
        ),
        &c,
    );
    finish(&mut w, &c);
    assert_eq!(w.tabs.len(), 2);
}
