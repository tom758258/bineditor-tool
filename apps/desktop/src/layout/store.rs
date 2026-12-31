use super::*;
use bineditor_tool_core::{FileIdentity, SourceInfo};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write as _},
    path::Path,
};

const MAIN: &str = "state.json";
const BACKUP: &str = "state.json.bak";
const LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Problem {
    Location,
    Flag,
    Access,
    Changed,
    VersionConflict,
    Newer,
    Preserve,
    Write,
    Backup,
    Replace,
    Unknown,
    Cleanup,
    Sync,
}
use Problem::*;
type Result<T> = std::result::Result<T, Problem>;

pub(super) fn location(
    exe: Option<PathBuf>,
    get: impl Fn(&str) -> Option<PathBuf>,
) -> Result<(Mode, PathBuf)> {
    let file = if cfg!(target_os = "linux") {
        match get("APPIMAGE") {
            Some(p) if p.is_absolute() && p.is_file() => p,
            Some(_) => return Err(Location),
            None if get("APPDIR").is_some() => return Err(Location),
            None => exe.ok_or(Location)?,
        }
    } else {
        exe.ok_or(Location)?
    };
    let parent = file.parent().filter(|p| p.is_absolute()).ok_or(Location)?;
    match fs::symlink_metadata(parent.join("local-config.flag")) {
        Ok(m) if m.is_file() => return Ok((Mode::LocalSettings, parent.join("config"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(Flag),
    }
    let absolute = |name| get(name).filter(|p| p.is_absolute());
    let root = if cfg!(windows) {
        absolute("APPDATA")
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")))
    };
    Ok((Mode::Standard, root.ok_or(Location)?.join("bineditor-tool")))
}

#[derive(PartialEq, Debug)]
struct Image {
    id: FileIdentity,
    bytes: Vec<u8>,
}
fn identity(path: &Path) -> Result<FileIdentity> {
    SourceInfo::probe(path)
        .map(|s| s.identity())
        .map_err(|_| Access)
}
fn check_root(root: &Path) -> Result<()> {
    for dir in root.ancestors() {
        match fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && !linked(&m) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return Err(Access),
        }
    }
    Ok(())
}
#[cfg(windows)]
fn linked(m: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes() & 0x400 != 0
}
#[cfg(not(windows))]
fn linked(m: &fs::Metadata) -> bool {
    m.is_symlink()
}

fn read(path: &Path) -> Result<Option<Image>> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        m => m.map_err(|_| Access)?,
    };
    if !meta.is_file() || linked(&meta) || meta.len() > LIMIT {
        return Err(Access);
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
        return Err(Access);
    }
    let id = identity(path)?;
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|_| Access)?;
    if bytes.len() as u64 != meta.len() || identity(path)? != id {
        return Err(Changed);
    }
    Ok(Some(Image { id, bytes }))
}

enum Data<T> {
    Missing,
    Broken,
    Current(T, bool),
}
fn decode<T: Stored>(image: &Option<Image>) -> Result<Data<T>> {
    let Some(image) = image else {
        return Ok(Data::Missing);
    };
    // RawValue scans nested syntax iteratively without converting numbers or
    // building a recursive tree. Read the version before interpreting any field.
    type Fields<'a> = std::collections::BTreeMap<String, &'a serde_json::value::RawValue>;
    let fields = match serde_json::from_slice::<Fields<'_>>(&image.bytes) {
        Ok(fields) => fields,
        Err(e) if e.is_io() => return Err(Access),
        Err(_) => {
            // A syntactically intact object with undecodable keys is not a
            // damaged file we can safely rebuild.
            if let Ok(raw) = serde_json::from_slice::<&serde_json::value::RawValue>(&image.bytes)
                && raw.get().starts_with('{')
            {
                return Err(Access);
            }
            return Ok(Data::Broken);
        }
    };
    let Some(version) = fields.get("schema_version").map(|v| v.get()) else {
        return Ok(Data::Broken);
    };
    if version != "1" {
        if version != "0" && version.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Newer);
        }
        return Ok(Data::Broken);
    }
    let mut bad = false;
    let mut v = serde_json::Map::new();
    for (key, raw) in fields {
        if key == "schema_version" {
            continue;
        }
        if !T::allowed(&key) {
            bad = true;
            continue;
        }
        // Recent records are independent; a single undecodable JSON value
        // (e.g. an out-of-range number) must not discard otherwise valid rows.
        if key == "recent"
            && T::MAIN == MAIN
            && let Ok(rows) = serde_json::from_str::<Vec<&serde_json::value::RawValue>>(raw.get())
        {
            let rows = rows
                .into_iter()
                .map(|row| match serde_json::from_str(row.get()) {
                    Ok(row) => row,
                    Err(_) => {
                        bad = true;
                        serde_json::Value::Null
                    }
                })
                .collect::<Vec<_>>();
            v.insert(key, serde_json::Value::Array(rows));
            continue;
        }
        if T::MAIN == "bookmarks.json"
            && key == "files"
            && let Ok(rows) = serde_json::from_str::<Vec<&serde_json::value::RawValue>>(raw.get())
        {
            let rows = rows
                .into_iter()
                .map(|row| {
                    let Ok(group) = serde_json::from_str::<Fields<'_>>(row.get()) else {
                        bad = true;
                        return serde_json::Value::Null;
                    };
                    let mut out = serde_json::Map::new();
                    if let Some(path) = group
                        .get("path")
                        .and_then(|v| serde_json::from_str(v.get()).ok())
                    {
                        out.insert("path".into(), path);
                    }
                    if let Some(marks) = group.get("marks").and_then(|v| {
                        serde_json::from_str::<Vec<&serde_json::value::RawValue>>(v.get()).ok()
                    }) {
                        let marks = marks
                            .into_iter()
                            .map(|mark| {
                                let Ok(fields) = serde_json::from_str::<Fields<'_>>(mark.get())
                                else {
                                    bad = true;
                                    return serde_json::Value::Null;
                                };
                                let mut item = serde_json::Map::new();
                                for key in ["byte", "name"] {
                                    if let Some(value) = fields.get(key) {
                                        item.insert(
                                            key.into(),
                                            serde_json::from_str(value.get()).unwrap_or_else(
                                                |_| {
                                                    bad = true;
                                                    serde_json::Value::Null
                                                },
                                            ),
                                        );
                                    }
                                }
                                serde_json::Value::Object(item)
                            })
                            .collect();
                        out.insert("marks".into(), serde_json::Value::Array(marks));
                    }
                    serde_json::Value::Object(out)
                })
                .collect();
            v.insert(key, serde_json::Value::Array(rows));
            continue;
        }
        match serde_json::from_str(raw.get()) {
            Ok(value) => {
                v.insert(key, value);
            }
            Err(_) => bad = true,
        }
    }
    if !T::valid_root(&v) {
        return Ok(Data::Broken);
    }
    let (state, invalid) = T::decode(v);
    Ok(Data::Current(state, bad || invalid))
}

pub(super) trait Stored: Default + Clone {
    const MAIN: &'static str;
    const BACKUP: &'static str;
    // Only state persistence handles a verified main/backup mismatch as a
    // quiet session conflict. Other stores retain their existing error.
    const VERSION_CONFLICT: Problem = Changed;
    fn allowed(key: &str) -> bool;
    fn valid_root(_fields: &serde_json::Map<String, serde_json::Value>) -> bool {
        true
    }
    fn decode(v: serde_json::Map<String, serde_json::Value>) -> (Self, bool);
    fn encode(&self) -> Result<Vec<u8>>;
    fn recovered(&mut self) -> Message {
        msg!(
            "主檔損壞或不存在，已讀取備份",
            "Main file missing or damaged. Loaded backup."
        )
    }
}

impl Stored for State {
    const MAIN: &'static str = MAIN;
    const BACKUP: &'static str = BACKUP;
    const VERSION_CONFLICT: Problem = VersionConflict;
    fn allowed(key: &str) -> bool {
        KEYS.contains(&key)
            || matches!(
                key,
                "width"
                    | "height"
                    | "maximized"
                    | "outer_px"
                    | "inspector"
                    | "inspector_width"
                    | "difference_height"
                    | "settings_category"
                    | "toolbar"
                    | "recent"
            )
    }
    fn decode(v: serde_json::Map<String, serde_json::Value>) -> (Self, bool) {
        let mut s = State::default();
        let mut bad = false;
        macro_rules! field {
            ($name:literal,$out:expr,$convert:expr) => {
                if let Some(value) = v.get($name) {
                    if let Some(x) = ($convert)(value) {
                        $out = x;
                    } else {
                        bad = true;
                    }
                }
            };
        }
        let number = |min: f32| {
            move |v: &serde_json::Value| {
                v.as_f64()
                    .map(|x| x as f32)
                    .filter(|x| *x >= min && *x <= 32768.)
            }
        };
        field!("width", s.width, number(320.));
        field!("height", s.height, number(240.));
        field!("maximized", s.maximized, serde_json::Value::as_bool);
        field!("inspector", s.inspector, serde_json::Value::as_bool);
        field!("inspector_width", s.inspector_width, number(160.));
        field!("difference_height", s.list, |v| number(60.)(v).map(Some));
        field!("outer_px", s.pos, |v: &serde_json::Value| {
            let a = v.as_array().filter(|a| a.len() == 2)?;
            Some(Some([
                i32::try_from(a[0].as_i64()?).ok()?,
                i32::try_from(a[1].as_i64()?).ok()?,
            ]))
        });
        for (slot, key) in s.dirs.iter_mut().zip(KEYS) {
            if let Some(value) = v.get(key) {
                *slot = value
                    .as_str()
                    .filter(|p| !p.contains('\0'))
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute());
                bad |= slot.is_none();
            }
        }
        field!(
            "settings_category",
            s.settings_category,
            |v: &serde_json::Value| v.as_u64().filter(|n| *n <= 3).map(|n| n as u8)
        );
        field!("toolbar", s.toolbar, serde_json::Value::as_bool);
        if let Some(raw) = v.get("recent") {
            if let Some(items) = raw.as_array() {
                for item in items {
                    let parse = || {
                        let path = item.get("path")?.as_str()?;
                        let path = (!path.contains('\0')).then(|| PathBuf::from(path))?;
                        if !path.is_absolute() || path.file_name().is_none() {
                            return None;
                        }
                        let format = match item.get("format")?.as_str()? {
                            "bin" => bineditor_tool_core::Format::Binary,
                            "hex" => bineditor_tool_core::Format::IntelHex,
                            _ => return None,
                        };
                        Some(Recent {
                            path,
                            format,
                            read_only: item.get("read_only")?.as_bool()?,
                        })
                    };
                    if let Some(entry) = parse()
                        && s.recent.len() < 10
                        && !s.recent.iter().any(|e| e.path == entry.path)
                    {
                        s.recent.push(entry);
                    } else {
                        bad = true;
                    }
                }
            } else {
                bad = true;
            }
        }
        (s, bad)
    }
    fn recovered(&mut self) -> Message {
        self.recent.clear();
        msg!(
            "已從備份恢復視窗狀態，最近清單已留空",
            "Recovered window state from backup. Recent files left empty."
        )
    }
    fn encode(&self) -> Result<Vec<u8>> {
        let s = self;
        let mut v = serde_json::json!({"schema_version":1,"width":s.width,"height":s.height,"maximized":s.maximized,"inspector":s.inspector,"inspector_width":s.inspector_width});
        if let Some(pos) = s.pos {
            v["outer_px"] = pos.into();
        }
        if let Some(h) = s.list {
            v["difference_height"] = h.into();
        }
        for (dir, key) in s.dirs.iter().zip(KEYS) {
            if let Some(path) = dir.as_ref().and_then(|p| p.to_str()) {
                v[key] = path.into();
            }
        }
        v["settings_category"] = s.settings_category.into();
        v["toolbar"] = s.toolbar.into();
        let recent: Option<Vec<_>> = s.recent.iter().map(|e| {
            Some(serde_json::json!({"path":e.path.to_str()?, "format":match e.format { bineditor_tool_core::Format::Binary => "bin", bineditor_tool_core::Format::IntelHex => "hex" }, "read_only":e.read_only}))
        }).collect();
        v["recent"] = recent.ok_or(Write)?.into();
        let bytes = serde_json::to_vec_pretty(&v).map_err(|_| Write)?;
        if bytes.len() as u64 > LIMIT {
            return Err(Write);
        }
        Ok(bytes)
    }
}

pub(super) struct Store<T: Stored = State> {
    marker: std::marker::PhantomData<T>,
    pub root: PathBuf,
    main: Option<Image>,
    backup: Option<Image>,
    loaded_known: bool,
    #[cfg(test)]
    pub fault: Option<Problem>,
}
impl<T: Stored> Store<T> {
    pub fn load(root: PathBuf) -> (Option<Self>, T, Option<Message>) {
        let mut state = T::default();
        let mut notice = None;
        let result = (|| {
            check_root(&root)?;
            let main = read(&root.join(T::MAIN))?;
            let current = decode::<T>(&main)?;
            if let Data::Current(s, bad) = &current {
                state = s.clone();
                if *bad {
                    notice = Some(msg!(
                        "部分欄位無效，已用預設值",
                        "Invalid fields reset to defaults"
                    ));
                }
            }
            let backup = read(&root.join(T::BACKUP))?;
            let previous = decode::<T>(&backup)?;
            let loaded_known = matches!(current, Data::Current(..))
                || matches!(previous, Data::Current(_, false))
                || (main.is_none() && backup.is_none());
            if !matches!(current, Data::Current(..)) {
                if let Data::Current(s, false) = previous {
                    state = s;
                    notice = Some(state.recovered());
                } else if main.is_some() || backup.is_some() {
                    notice = Some(msg!(
                        "無有效狀態，已用預設值",
                        "No valid state. Using defaults."
                    ));
                }
            }
            Ok(Self {
                root,
                marker: std::marker::PhantomData,
                main,
                backup,
                loaded_known,
                #[cfg(test)]
                fault: None,
            })
        })();
        match result {
            Ok(store) => (Some(store), state, notice),
            Err(e) => (None, state, Some(reason(e))),
        }
    }
    // The ordinary state/settings callers may recover by saving their defaults.
    // Bookmarks must distinguish a fresh empty store from unknown path groups.
    pub(super) fn loaded_known(&self) -> bool {
        self.loaded_known
    }
    fn verify(&self) -> Result<()> {
        check_root(&self.root)?;
        if T::VERSION_CONFLICT == VersionConflict {
            // A quiet State conflict requires two safely read observations,
            // not merely the first differing image. On an unchanged pair,
            // preserve normal recovery of the originally observed damaged data.
            let main = read(&self.root.join(T::MAIN))?;
            let backup = read(&self.root.join(T::BACKUP))?;
            if main == self.main && backup == self.backup {
                return Ok(());
            }
            let mut compatible = true;
            for (now, expected) in [(&main, &self.main), (&backup, &self.backup)] {
                // A missing image is compatible only if it was already absent.
                // A broken file or rejected fields are not a normal version,
                // and decoding a newer version remains a distinct error.
                compatible &= match decode::<T>(now)? {
                    Data::Current(_, false) => true,
                    Data::Missing => expected.is_none(),
                    Data::Broken | Data::Current(_, true) => false,
                };
            }
            return Err(if compatible { VersionConflict } else { Changed });
        }
        for (name, expected) in [(T::MAIN, &self.main), (T::BACKUP, &self.backup)] {
            let now = read(&self.root.join(name))?;
            if &now != expected {
                decode::<T>(&now)?;
                return Err(T::VERSION_CONFLICT);
            }
        }
        Ok(())
    }
    fn guard(&self, _stage: Problem) -> Result<()> {
        #[cfg(test)]
        if self.fault == Some(_stage) {
            return Err(_stage);
        }
        Ok(())
    }
    fn stage(&self, bytes: &[u8], kind: &str) -> Result<Temporary> {
        self.guard(Write)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = self
            .root
            .join(format!("{}.{kind}-{stamp}-{}", T::MAIN, std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path).map_err(|_| Write)?;
        let tmp = Temporary {
            id: identity(&path)?,
            path,
            owned: true,
        };
        self.guard(Access)?;
        file.write_all(bytes).map_err(|_| Write)?;
        self.guard(Sync)?;
        file.sync_all().map_err(|_| Sync)?;
        drop(file);
        if read(&tmp.path)?.is_none_or(|i| i.id != tmp.id || i.bytes != bytes) {
            return Err(Write);
        }
        Ok(tmp)
    }
    fn publish(
        &self,
        mut tmp: Temporary,
        name: &str,
        bytes: &[u8],
        stage: Problem,
    ) -> Result<Image> {
        self.guard(stage)?;
        self.verify()?;
        #[cfg(test)]
        if stage == Replace {
            // Simulate a confirmed version mismatch at final publication.
            self.guard(VersionConflict)?;
        }
        if read(&tmp.path)?.is_none_or(|i| i.id != tmp.id || i.bytes != bytes) {
            return Err(Changed);
        }
        let target = self.root.join(name);
        if fs::rename(&tmp.path, &target).is_err() {
            return Err(if self.verify().is_ok() {
                stage
            } else {
                Unknown
            });
        }
        tmp.owned = false;
        read(&target)
            .ok()
            .flatten()
            .filter(|i| i.id == tmp.id && i.bytes == bytes)
            .ok_or(Unknown)
    }
    pub fn save(&mut self, state: &T) -> Result<()> {
        self.verify()?;
        fs::create_dir_all(&self.root).map_err(|_| Access)?;
        self.verify()?;
        let bytes = state.encode()?;
        // Retrying a directory sync must not rotate the just-published state.
        if self.main.as_ref().is_some_and(|i| i.bytes == bytes) {
            return self.sync_directory();
        }
        let tmp = self.stage(&bytes, "tmp")?;
        let current = decode::<T>(&self.main)?;
        let mut backup_published = false;
        if let Some(old) = &self.main {
            match current {
                Data::Broken => {
                    self.guard(Preserve)?;
                    self.stage(&old.bytes, "damaged")
                        .map_err(|_| Preserve)?
                        .owned = false;
                }
                Data::Current(_, false) => {
                    if matches!(decode::<T>(&self.backup)?, Data::Broken)
                        && let Some(b) = &self.backup
                    {
                        self.stage(&b.bytes, "damaged-backup")
                            .map_err(|_| Preserve)?
                            .owned = false;
                    }
                    let backup = self.stage(&old.bytes, "tmp")?;
                    self.backup = Some(self.publish(backup, T::BACKUP, &old.bytes, Backup)?);
                    backup_published = true;
                }
                _ => {}
            }
        }
        self.main = Some(
            self.publish(tmp, T::MAIN, &bytes, Replace)
                .map_err(|error| {
                    // A verified conflict found only after this write published the
                    // backup is not a purely rejected automatic save. Keep the
                    // original visible failure for partial publication.
                    if backup_published && error == VersionConflict {
                        Changed
                    } else {
                        error
                    }
                })?,
        );
        self.sync_directory()
    }
    fn sync_directory(&self) -> Result<()> {
        self.guard(Cleanup)?;
        #[cfg(unix)]
        File::open(&self.root)
            .and_then(|f| f.sync_all())
            .map_err(|_| Cleanup)?;
        Ok(())
    }
}
struct Temporary {
    path: PathBuf,
    id: FileIdentity,
    owned: bool,
}
impl Drop for Temporary {
    fn drop(&mut self) {
        if self.owned && identity(&self.path) == Ok(self.id) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use bineditor_tool_core::Format;
    #[test]
    fn recent_fields_validate_per_entry_and_recovery_does_not_resurrect() {
        let t = Temp::new();
        let path = t.0.join("sample.otp");
        let good = serde_json::json!({"path":path,"format":"hex","read_only":false});
        let value = serde_json::json!({"width":1050,"recent":[good.clone(),{"path":"relative","format":"bin","read_only":false},good.clone(),{"path":path,"format":"auto","read_only":true},{"path":path,"format":"bin","read_only":"false"}]});
        let (state, bad) = State::decode(value.as_object().unwrap().clone());
        assert!(bad);
        assert_eq!(state.width, 1050.);
        assert_eq!(state.recent.len(), 1);
        assert_eq!(state.recent[0].format, Format::IntelHex);
        assert!(!state.recent[0].read_only);
        let bytes = state.encode().unwrap();
        fs::write(t.0.join(BACKUP), &bytes).unwrap();
        fs::write(t.0.join(MAIN), b"broken").unwrap();
        let (store, restored, notice) = Store::<State>::load(t.0.clone());
        assert!(store.is_some());
        assert_eq!(restored.width, 1050.);
        assert!(restored.recent.is_empty());
        assert!(notice.is_some());
        assert_eq!(fs::read(t.0.join(MAIN)).unwrap(), b"broken");
        assert_eq!(fs::read(t.0.join(BACKUP)).unwrap(), bytes);
    }
    #[test]
    fn recent_list_caps_at_ten_and_leaves_old_schema_default() {
        let t = Temp::new();
        let items:Vec<_>=(0..12).map(|n|serde_json::json!({"path":t.0.join(format!("{n}.bin")),"format":"bin","read_only":true})).collect();
        let mut map = serde_json::Map::new();
        map.insert("recent".into(), items.into());
        let (state, bad) = State::decode(map);
        assert!(bad);
        assert_eq!(state.recent.len(), 10);
        assert!(state.recent.iter().all(|e| e.read_only));
        let (old, bad) = State::decode(serde_json::Map::new());
        assert!(!bad);
        assert!(old.recent.is_empty());
    }
}
