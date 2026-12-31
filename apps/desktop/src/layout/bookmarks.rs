//! Independent, path-keyed fixed Byte bookmarks. Document bytes and history
//! are never stored here.
use super::*;
use std::{collections::BTreeMap, path::Path};

pub(crate) type Marks = BTreeMap<u64, String>;
#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct Files(BTreeMap<PathBuf, Marks>);
impl store::Stored for Files {
    const MAIN: &'static str = "bookmarks.json";
    const BACKUP: &'static str = "bookmarks.json.bak";
    fn allowed(key: &str) -> bool {
        key == "files"
    }
    fn valid_root(fields: &serde_json::Map<String, serde_json::Value>) -> bool {
        fields.get("files").is_some_and(serde_json::Value::is_array)
    }
    fn decode(v: serde_json::Map<String, serde_json::Value>) -> (Self, bool) {
        let mut files = Self::default();
        let mut bad = false;
        if let Some(rows) = v.get("files") {
            if let Some(rows) = rows.as_array() {
                for row in rows {
                    let path = row
                        .get("path")
                        .and_then(|p| p.as_str())
                        .filter(|p| !p.contains('\0'))
                        .map(PathBuf::from)
                        .filter(|p| p.is_absolute() && p.file_name().is_some());
                    let Some(path) = path else {
                        bad = true;
                        continue;
                    };
                    let Some(marks) = row.get("marks").and_then(|m| m.as_array()) else {
                        bad = true;
                        continue;
                    };
                    let out = files.0.entry(path).or_default();
                    for m in marks {
                        let Some(byte) = m.get("byte").and_then(|n| n.as_u64()) else {
                            bad = true;
                            continue;
                        };
                        let name = match m.get("name") {
                            None => String::new(),
                            Some(n) => match n.as_str().and_then(clean_name) {
                                Some(n) => n,
                                None => {
                                    bad = true;
                                    String::new()
                                }
                            },
                        };
                        if let std::collections::btree_map::Entry::Vacant(e) = out.entry(byte) {
                            e.insert(name);
                        } else {
                            bad = true;
                        }
                    }
                }
            } else {
                bad = true;
            }
        }
        files.0.retain(|_, marks| !marks.is_empty());
        (files, bad)
    }
    fn recovered(&mut self) -> Message {
        msg!(
            "已從備份恢復書籤，可能是較早一代",
            "Recovered bookmarks from backup; they may be older"
        )
    }
    fn encode(&self) -> Result<Vec<u8>, Problem> {
        let files: Option<Vec<_>> = self
            .0
            .iter()
            .map(|(path, marks)| {
                let marks: Vec<_> = marks
                    .iter()
                    .map(|(byte, name)| {
                        if name.is_empty() {
                            serde_json::json!({"byte":byte})
                        } else {
                            serde_json::json!({"byte":byte,"name":name})
                        }
                    })
                    .collect();
                Some(serde_json::json!({"path":path.to_str()?, "marks":marks}))
            })
            .collect();
        let bytes = serde_json::to_vec_pretty(
            &serde_json::json!({"schema_version":1,"files":files.ok_or(Problem::Write)?}),
        )
        .map_err(|_| Problem::Write)?;
        if bytes.len() > 1024 * 1024 {
            return Err(Problem::Write);
        }
        Ok(bytes)
    }
}
pub(crate) fn clean_name(name: &str) -> Option<String> {
    (!name.chars().any(char::is_control)).then(|| name.trim().to_owned())
}
type Job = JoinHandle<(Store<Files>, Result<(), Problem>, Files)>;

#[derive(Default)]
pub(crate) struct Bookmarks {
    files: Files,
    saved: Files,
    session: BTreeMap<PathBuf, Marks>,
    unnamed: BTreeMap<u64, Marks>,
    store: Option<Store<Files>>,
    writer: Option<Job>,
    notice: Option<Message>,
    failed: bool,
    sync_pending: bool,
    visible: bool,
    exit_without: bool,
    // Default workspaces in controlled tests have no configured location.
    configured: bool,
}
impl Bookmarks {
    pub fn load(root: Option<PathBuf>) -> Self {
        let (store, files, notice) = match root {
            Some(root) => {
                let (store, files, notice) = Store::<Files>::load(root);
                // An unreadable collection without a valid backup cannot
                // establish that a destination path has no bookmarks. Keep
                // this session's marks in memory; do not replace either file.
                (store.filter(Store::loaded_known), files, notice)
            }
            None => (None, Files::default(), Some(reason(Problem::Location))),
        };
        Self {
            saved: files.clone(),
            files,
            store,
            visible: notice.is_some(),
            notice,
            configured: true,
            ..Self::default()
        }
    }
    pub fn marks(&self, id: u64, path: Option<&Path>) -> Option<&Marks> {
        match path {
            None => self.unnamed.get(&id),
            Some(p) if p.to_str().is_none() => self.session.get(p),
            Some(p) => self.files.0.get(p),
        }
    }
    pub fn set(&mut self, id: u64, path: Option<&Path>, byte: u64, name: Option<String>) {
        let m = match path {
            None => self.unnamed.entry(id).or_default(),
            Some(p) if p.to_str().is_none() => {
                self.visible = true;
                self.notice = Some(msg!(
                    "此路徑的書籤僅本次有效",
                    "Bookmarks for this path are session only"
                ));
                self.session.entry(p.to_owned()).or_default()
            }
            Some(p) => self.files.0.entry(p.to_owned()).or_default(),
        };
        if let Some(name) = name {
            m.insert(byte, name);
        } else {
            m.remove(&byte);
        }
        if m.is_empty() {
            self.clear(id, path);
        }
        if self.configured && self.locked() && path.is_some() {
            self.visible = true;
        }
    }
    pub fn clear(&mut self, id: u64, path: Option<&Path>) {
        if self.configured && self.locked() && path.is_some() {
            self.visible = true;
        }
        match path {
            None => {
                self.unnamed.remove(&id);
            }
            Some(p) if p.to_str().is_none() => {
                self.session.remove(p);
            }
            Some(p) => {
                self.files.0.remove(p);
            }
        }
    }
    pub fn forget(&mut self, id: u64) {
        self.unnamed.remove(&id);
    }
    fn unknown(&self) -> bool {
        self.configured && self.store.is_none() && self.writer.is_none()
    }
    pub fn first_save_note(
        &self,
        id: u64,
        destination: &Path,
        compatible: bool,
    ) -> Option<Message> {
        self.unnamed.get(&id).filter(|m| !m.is_empty())?;
        if !compatible {
            Some(msg!(
                "轉換或改址：本次書籤不移植",
                "Conversion or relocation: session bookmarks will not transfer"
            ))
        } else if self.marks(id, Some(destination)).is_some() {
            Some(msg!(
                "目的已有書籤：使用目的書籤，本次書籤不移植",
                "Destination already has bookmarks. Session bookmarks will not transfer."
            ))
        } else if self.unknown() || destination.to_str().is_none() {
            Some(msg!(
                "無法確認或保存目的書籤，變更僅本次有效",
                "Cannot confirm or save destination bookmarks; changes are session only"
            ))
        } else {
            None
        }
    }
    pub fn adopt_first(&mut self, id: u64, destination: &Path, compatible: bool) {
        let Some(marks) = self.unnamed.remove(&id) else {
            return;
        };
        if !compatible || self.marks(id, Some(destination)).is_some() {
            return;
        }
        for (byte, name) in marks {
            self.set(id, Some(destination), byte, Some(name));
        }
    }
    fn locked(&self) -> bool {
        self.store.is_none() && self.writer.is_none()
    }
    pub fn tick(&mut self, ctx: &egui::Context) {
        if let Some(job) = self.writer.take() {
            if !job.is_finished() {
                self.writer = Some(job);
                ctx.request_repaint_after(Duration::from_millis(40));
                return;
            }
            let result = match job.join() {
                Ok((store, status, snapshot)) => {
                    if !matches!(
                        status,
                        Err(Problem::Changed | Problem::Newer | Problem::Unknown)
                    ) {
                        self.store = Some(store);
                    }
                    self.sync_pending = status == Err(Problem::Cleanup);
                    if status.is_ok() || self.sync_pending {
                        self.saved = snapshot;
                    }
                    status
                }
                Err(_) => Err(Problem::Unknown),
            };
            if let Err(e) = result {
                self.failed = true;
                self.visible = true;
                self.notice = Some(reason(e));
            }
        }
        if self.files == self.saved && !self.sync_pending || self.failed {
            return;
        }
        if let Some(mut store) = self.store.take() {
            let snapshot = self.files.clone();
            match std::thread::Builder::new()
                .name("bookmarks".into())
                .spawn(move || {
                    let status = store.save(&snapshot);
                    (store, status, snapshot)
                }) {
                Ok(job) => {
                    self.writer = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
                Err(_) => {
                    self.failed = true;
                    self.visible = true;
                    self.notice = Some(reason(Problem::Write));
                }
            }
        }
    }
    fn warning(&mut self, ui: &mut egui::Ui, l: Lang) {
        if let Some(m) = &self.notice {
            ui.label(m.get(l));
        }
        if self.files != self.saved || self.sync_pending {
            ui.label(l.text(
                "書籤尚未保存，重新啟動可能恢復舊紀錄",
                "Bookmarks not saved. Restarting may restore previous marks.",
            ));
        }
        if self.locked() {
            ui.label(l.text(
                "無法保存，變更僅本次有效",
                "Cannot save. Changes apply to this session only.",
            ));
        } else if self.failed && ui.button(l.text("重試", "Retry")).clicked() {
            self.failed = false;
            self.notice = None;
            self.visible = false;
            ui.ctx().request_repaint();
        }
    }
    pub fn update(&mut self, ctx: &egui::Context, l: Lang) {
        self.tick(ctx);
        if self.visible {
            egui::Window::new(l.text("書籤保存", "Bookmark storage"))
                .id(egui::Id::unique("bookmark-storage"))
                .show(ctx, |ui| {
                    self.warning(ui, l);
                    if ui.button(l.text("確定", "OK")).clicked() {
                        self.visible = false;
                    }
                });
        }
    }
    pub fn finish(&mut self, ctx: &egui::Context, l: Lang) -> bool {
        self.tick(ctx);
        if self.writer.is_some() {
            return false;
        }
        if self.exit_without
            || !self.configured
            || (!self.failed && self.files == self.saved && !self.sync_pending)
        {
            return true;
        }
        egui::Modal::new(egui::Id::unique("bookmarks-exit")).show(ctx, |ui| {
            crate::app::title_band(ui, l.text("書籤尚未保存", "Bookmarks not saved"), false);
            self.warning(ui, l);
            if (self.locked() || self.failed)
                && ui
                    .button(l.text("不保存書籤並結束", "Exit without saving bookmarks"))
                    .clicked()
            {
                self.exit_without = true;
            }
        });
        self.exit_without
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::fs;
    use std::sync::mpsc;
    fn drain(b: &mut Bookmarks, ctx: &egui::Context) {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let mut finished = false;
            ctx.run_ui(Default::default(), |ui| {
                finished = b.finish(ui.ctx(), Lang::En)
            })
            .textures_delta
            .clear();
            assert!(!b.failed && !b.locked());
            if finished {
                assert_eq!(b.files, b.saved);
                assert!(!b.sync_pending && b.writer.is_none());
                return;
            }
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
    }
    #[test]
    fn bookmarks_independent_groups_and_latest_empty_persist() {
        let t = Temp::new();
        let root = t.0.join("cfg");
        let a = t.0.join("甲/Test.bin");
        let b = t.0.join("乙/Test.bin");
        let ctx = egui::Context::default();
        let mut book = Bookmarks::load(Some(root.clone()));
        book.set(1, Some(&a), 0x1_0000_0001, Some("校正".into()));
        book.set(2, Some(&b), 4, Some(String::new()));
        drain(&mut book, &ctx);
        let saved = fs::read(root.join("bookmarks.json")).unwrap();
        let mut copy = Bookmarks::load(Some(root.clone()));
        assert_eq!(copy.marks(2, Some(&b)).unwrap().get(&4).unwrap(), "");
        assert_eq!(
            copy.marks(1, Some(&a))
                .unwrap()
                .get(&0x1_0000_0001)
                .unwrap(),
            "校正"
        );
        copy.set(1, Some(&a), 1, Some("first".into()));
        let mut store = copy.store.take().unwrap();
        let snapshot = copy.files.clone();
        let (go, wait) = mpsc::channel();
        copy.writer = Some(std::thread::spawn(move || {
            wait.recv().unwrap();
            let result = store.save(&snapshot);
            (store, result, snapshot)
        }));
        copy.clear(1, Some(&a));
        assert!(!copy.finish(&ctx, Lang::En));
        go.send(()).unwrap();
        drain(&mut copy, &ctx);
        let current: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("bookmarks.json")).unwrap()).unwrap();
        assert_eq!(current["files"].as_array().unwrap().len(), 1);
        assert_eq!(current["files"][0]["path"], b.to_str().unwrap());
        let backup = fs::read(root.join("bookmarks.json.bak")).unwrap();
        assert_ne!(backup, saved);
        let loaded = Bookmarks::load(Some(root.clone()));
        assert!(loaded.marks(1, Some(&a)).is_none());
        assert!(loaded.marks(2, Some(&b)).unwrap().contains_key(&4));
        copy.clear(2, Some(&b));
        drain(&mut copy, &ctx);
        let empty: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("bookmarks.json")).unwrap()).unwrap();
        assert!(empty["files"].as_array().unwrap().is_empty());
        let reloaded = Bookmarks::load(Some(root));
        assert!(reloaded.files.0.is_empty());
    }
    #[test]
    fn bookmarks_recover_valid_neighbors_preserve_newer_and_protected_files() {
        let t = Temp::new();
        let root = t.0.join("cfg");
        fs::create_dir(&root).unwrap();
        let path = t.0.join("Test.bin");
        let p = serde_json::to_string(path.to_str().unwrap()).unwrap();
        let main = root.join("bookmarks.json");
        let backup = root.join("bookmarks.json.bak");
        let raw = format!(
            r#"{{"schema_version":1,"files":[{{"path":{p},"marks":[{{"byte":2,"name":"A"}},{{"byte":18446744073709551616000000000000000000000}},{{"byte":4,"name":123}},{{"byte":2,"name":"B"}},{{"byte":6}}]}}]}}"#
        );
        fs::write(&main, &raw).unwrap();
        let b = Bookmarks::load(Some(root.clone()));
        assert_eq!(b.marks(1, Some(&path)).unwrap().len(), 3);
        assert_eq!(b.marks(1, Some(&path)).unwrap()[&2], "A");
        assert_eq!(b.marks(1, Some(&path)).unwrap()[&4], "");
        assert!(b.notice.is_some());
        let valid =
            format!(r#"{{"schema_version":1,"files":[{{"path":{p},"marks":[{{"byte":7}}]}}]}}"#);
        fs::write(&backup, &valid).unwrap();
        fs::write(&main, b"BROKEN").unwrap();
        let mut b = Bookmarks::load(Some(root.clone()));
        assert!(b.marks(1, Some(&path)).unwrap().contains_key(&7));
        b.set(1, Some(&path), 8, Some(String::new()));
        drain(&mut b, &egui::Context::default());
        assert!(
            fs::read_dir(&root)
                .unwrap()
                .any(|f| fs::read(f.unwrap().path()).is_ok_and(|x| x == b"BROKEN"))
        );
        fs::write(&backup, b"{\"schema_version\":2}").unwrap();
        let mut b = Bookmarks::load(Some(root.clone()));
        assert!(b.locked());
        b.set(1, Some(&path), 9, Some("session".into()));
        b.tick(&egui::Context::default());
        assert_eq!(fs::read(&backup).unwrap(), b"{\"schema_version\":2}");
        assert!(super::super::reserved(Some(&root), &main));
        assert!(super::super::reserved(Some(&root), &backup));
        assert!(!super::super::reserved(
            Some(&root),
            &t.0.join("bookmarks.json")
        ));
    }
    #[test]
    fn bookmarks_oversize_and_external_replacement_do_not_publish() {
        let t = Temp::new();
        let root = t.0.join("cfg");
        let file = t.0.join("firmware.bin");
        let ctx = egui::Context::default();
        let mut b = Bookmarks::load(Some(root.clone()));
        b.set(1, Some(&file), 1, Some(String::new()));
        drain(&mut b, &ctx);
        let main = root.join("bookmarks.json");
        let initial = fs::read(&main).unwrap();
        b.set(1, Some(&file), 2, Some("a".repeat(1024 * 1024)));
        let until = Instant::now() + Duration::from_secs(10);
        while !b.failed {
            b.tick(&ctx);
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        assert_eq!(fs::read(&main).unwrap(), initial);
        b.set(1, Some(&file), 2, Some("short".into()));
        b.failed = false;
        drain(&mut b, &ctx);
        let external = b"{\"schema_version\":1,\"files\":[]}";
        fs::write(&main, external).unwrap();
        b.clear(1, Some(&file));
        let until = Instant::now() + Duration::from_secs(10);
        while !b.failed {
            b.tick(&ctx);
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        assert!(b.locked());
        assert_eq!(fs::read(main).unwrap(), external);
    }
    #[test]
    fn unknown_collection_never_publishes_first_save_session_marks() {
        for (main, backup) in [
            (Some(&b"BROKEN"[..]), None),
            (None, Some(&b"BROKEN"[..])),
            (Some(&b"BROKEN"[..]), Some(&b"BROKEN backup"[..])),
            (Some(&br#"{"schema_version":1}"#[..]), None),
            (Some(&br#"{"schema_version":1,"files":null}"#[..]), None),
            (Some(&br#"{"schema_version":9,"files":[]}"#[..]), None),
        ] {
            let t = Temp::new();
            let root = t.0.join("cfg");
            fs::create_dir(&root).unwrap();
            let main_path = root.join("bookmarks.json");
            let backup_path = root.join("bookmarks.json.bak");
            if let Some(bytes) = main {
                fs::write(&main_path, bytes).unwrap();
            }
            if let Some(bytes) = backup {
                fs::write(&backup_path, bytes).unwrap();
            }
            let destination = t.0.join("new.bin");
            let ctx = egui::Context::default();
            let mut book = Bookmarks::load(Some(root.clone()));
            assert!(book.notice.is_some() && book.locked());
            book.set(1, None, 5, Some("session".into()));
            let note = book.first_save_note(1, &destination, true).unwrap();
            assert!(note.get(Lang::En).contains("session only"));
            assert!(note.get(Lang::Zh).contains("僅本次有效"));
            book.adopt_first(1, &destination, true);
            book.tick(&ctx);
            assert!(book.writer.is_none());
            assert_eq!(book.marks(1, Some(&destination)).unwrap()[&5], "session");
            let mut ready = true;
            ctx.run_ui(Default::default(), |ui| {
                ready = book.finish(ui.ctx(), Lang::En);
            })
            .textures_delta
            .clear();
            assert!(!ready);
            assert_eq!(fs::read(&main_path).ok().as_deref(), main);
            assert_eq!(fs::read(&backup_path).ok().as_deref(), backup);
            assert!(
                Bookmarks::load(Some(root))
                    .marks(1, Some(&destination))
                    .is_none()
            );
        }
    }

    #[test]
    fn valid_collection_sources_still_accept_and_recover_known_groups() {
        for mode in [
            "fresh",
            "current",
            "partial records",
            "recovered",
            "recovered root",
        ] {
            let t = Temp::new();
            let root = t.0.join("cfg");
            fs::create_dir(&root).unwrap();
            let old = t.0.join("old.bin");
            let new = t.0.join("new.bin");
            let main = root.join("bookmarks.json");
            let backup = root.join("bookmarks.json.bak");
            let value = if mode == "partial records" {
                serde_json::json!({"schema_version":1,"files":[
                    {"path":old,"marks":[{"byte":8,"name":123},{"byte":"broken"},{"byte":9}]},
                    {"path":"relative","marks":[{"byte":1}]}
                ]})
            } else {
                serde_json::json!({"schema_version":1,"files":[{"path":old,"marks":[{"byte":8,"name":"existing"}]}]})
            };
            let damaged = if mode == "recovered root" {
                &br#"{"schema_version":1,"files":null}"#[..]
            } else {
                &b"BROKEN"[..]
            };
            if mode.starts_with("recovered") {
                fs::write(&main, damaged).unwrap();
                fs::write(&backup, serde_json::to_vec(&value).unwrap()).unwrap();
            } else if mode != "fresh" {
                fs::write(&main, serde_json::to_vec(&value).unwrap()).unwrap();
            }
            let mut book = Bookmarks::load(Some(root.clone()));
            assert!(!book.locked(), "{mode}");
            if mode != "fresh" {
                book.set(1, None, 5, Some("do not mix".into()));
                assert!(book.first_save_note(1, &old, true).is_some());
                book.adopt_first(1, &old, true);
                assert!(book.marks(1, Some(&old)).unwrap().contains_key(&8));
                assert!(!book.marks(1, Some(&old)).unwrap().contains_key(&5));
                if mode == "partial records" {
                    assert_eq!(book.marks(1, Some(&old)).unwrap()[&8], "");
                    assert!(book.notice.is_some());
                }
            }
            book.set(2, None, 7, Some("new".into()));
            assert!(book.first_save_note(2, &new, true).is_none(), "{mode}");
            book.adopt_first(2, &new, true);
            drain(&mut book, &egui::Context::default());
            let restored = Bookmarks::load(Some(root.clone()));
            assert_eq!(restored.marks(2, Some(&new)).unwrap()[&7], "new");
            if mode.starts_with("recovered") {
                assert_eq!(
                    fs::read(&backup).unwrap(),
                    serde_json::to_vec(&value).unwrap()
                );
                assert!(fs::read_dir(&root).unwrap().any(|entry| {
                    fs::read(entry.unwrap().path()).is_ok_and(|bytes| bytes == damaged)
                }));
            }
        }
    }

    #[test]
    fn first_save_moves_only_compatible_unnamed_group_to_empty_destination() {
        let t = Temp::new();
        let a = t.0.join("A.bin");
        let b = t.0.join("B.bin");
        let mut marks = Bookmarks::default();
        marks.set(1, None, 30, Some("A".into()));
        marks.set(2, None, 40, Some("B".into()));
        marks.set(3, Some(&b), 3, Some("existing".into()));
        assert!(marks.first_save_note(1, &a, true).is_none());
        marks.adopt_first(1, &a, true);
        assert!(marks.marks(1, None).is_none());
        assert!(marks.marks(1, Some(&a)).unwrap().contains_key(&30));
        assert!(marks.first_save_note(2, &b, true).is_some());
        marks.adopt_first(2, &b, true);
        assert_eq!(marks.marks(2, Some(&b)).unwrap()[&3], "existing");
        marks.set(4, None, 8, Some(String::new()));
        assert!(
            marks
                .first_save_note(4, &t.0.join("C.hex"), false)
                .is_some()
        );
        marks.adopt_first(4, &t.0.join("C.hex"), false);
        assert!(marks.marks(4, None).is_none());
        assert!(marks.marks(4, Some(&t.0.join("C.hex"))).is_none());
    }
    #[test]
    fn bookmark_write_failure_retains_latest_and_original() {
        let t = Temp::new();
        let root = t.0.join("cfg");
        let original = t.0.join("source.bin");
        fs::write(&original, [0x12, 0x34]).unwrap();
        let ctx = egui::Context::default();
        let mut book = Bookmarks::load(Some(root.clone()));
        fs::write(&root, b"KEEP").unwrap();
        book.set(1, Some(&original), 1, Some("session".into()));
        let until = Instant::now() + Duration::from_secs(10);
        while !book.failed {
            book.tick(&ctx);
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        assert!(book.writer.is_none());
        assert_eq!(fs::read(&root).unwrap(), b"KEEP");
        assert_eq!(fs::read(&original).unwrap(), [0x12, 0x34]);
        assert_eq!(book.marks(1, Some(&original)).unwrap()[&1], "session");
        assert!(book.notice.is_some());
    }
}
