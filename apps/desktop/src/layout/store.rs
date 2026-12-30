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
    match fs::symlink_metadata(parent.join("portable.flag")) {
        Ok(m) if m.is_file() => return Ok((Mode::Portable, parent.join("config"))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        _ => return Err(Flag),
    }
    let absolute = |name| get(name).filter(|p| p.is_absolute());
    let root = if cfg!(windows) {
        absolute("APPDATA")
    } else {
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")))
    };
    Ok((Mode::Personal, root.ok_or(Location)?.join("bineditor-tool")))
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
        match serde_json::from_str(raw.get()) {
            Ok(value) => {
                v.insert(key, value);
            }
            Err(_) => bad = true,
        }
    }
    let (state, invalid) = T::decode(v);
    Ok(Data::Current(state, bad || invalid))
}

pub(super) trait Stored: Default + Clone {
    const MAIN: &'static str;
    const BACKUP: &'static str;
    fn allowed(key: &str) -> bool;
    fn decode(v: serde_json::Map<String, serde_json::Value>) -> (Self, bool);
    fn encode(&self) -> Result<Vec<u8>>;
}

impl Stored for State {
    const MAIN: &'static str = MAIN;
    const BACKUP: &'static str = BACKUP;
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
            |v: &serde_json::Value| v.as_u64().filter(|n| *n <= 2).map(|n| n as u8)
        );
        field!("toolbar", s.toolbar, serde_json::Value::as_bool);
        (s, bad)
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
            if !matches!(current, Data::Current(..)) {
                if let Data::Current(s, false) = previous {
                    state = s;
                    notice = Some(msg!(
                        "主檔損壞或不存在，已讀取備份",
                        "Main file missing or damaged. Loaded backup."
                    ));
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
                #[cfg(test)]
                fault: None,
            })
        })();
        match result {
            Ok(store) => (Some(store), state, notice),
            Err(e) => (None, state, Some(reason(e))),
        }
    }
    fn verify(&self) -> Result<()> {
        check_root(&self.root)?;
        for (name, expected) in [(T::MAIN, &self.main), (T::BACKUP, &self.backup)] {
            let now = read(&self.root.join(name))?;
            if &now != expected {
                decode::<T>(&now)?;
                return Err(Changed);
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
                }
                _ => {}
            }
        }
        self.main = Some(self.publish(tmp, T::MAIN, &bytes, Replace)?);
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
