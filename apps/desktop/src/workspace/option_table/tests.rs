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
