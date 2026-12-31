use super::*;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub id: FileIdentity,
    pub len: u64,
    pub time: SystemTime,
    pub created: Option<SystemTime>,
    pub mode: u32,
    pub links: u64,
    pub readonly: bool,
    change: i64,
    snapshot: source::Snapshot,
}
impl Stamp {
    pub fn read(f: &File) -> Result<Self> {
        let m = f.metadata()?;
        if !m.is_file() {
            return Err(Problem::Unsafe);
        }
        let (links, mode, change) = os::attributes(f)?;
        Ok(Self {
            id: identity(f)?,
            len: m.len(),
            time: m.modified()?,
            created: m.created().ok(),
            mode,
            links,
            readonly: m.permissions().readonly(),
            change,
            snapshot: source::snapshot(f)?,
        })
    }
    pub fn version(self, digest: [u8; 32]) -> Version {
        Version {
            id: self.id,
            length: self.len,
            modified: self.time,
            created: self.created,
            digest,
            stamp: self,
        }
    }
    pub fn relocated(&self, b: &Self) -> bool {
        self.id == b.id
            && self.len == b.len
            && self.time == b.time
            && self.mode == b.mode
            && self.links == b.links
            && !b.readonly
    }
}
pub(super) fn open(p: &Path, write: bool, lock: bool) -> Result<File> {
    if !fs::symlink_metadata(p)?.is_file() {
        return Err(Problem::Unsafe);
    }
    let mut opts = File::options();
    opts.read(true).write(write);
    os::configure(&mut opts, lock);
    Ok(opts.open(p)?)
}
pub(super) fn stat(p: &Path) -> Result<Option<Stamp>> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
        Ok(_) => Stamp::read(&open(p, false, false)?).map(Some),
    }
}
pub(super) fn exact(p: &Path, s: Option<&Stamp>) -> Result<()> {
    if stat(p)?.as_ref() != s {
        return Err(Problem::Changed);
    }
    Ok(())
}
pub(super) fn writable(p: &Path, s: &Stamp) -> Result<()> {
    if s.links != 1 || s.readonly {
        return Err(Problem::Unsafe);
    }
    let f = open(p, true, false)?;
    if Stamp::read(&f)? != *s {
        return Err(Problem::Changed);
    }
    os::ordinary(&f)?;
    os::close(f)?;
    Ok(())
}
pub(super) fn scan(p: &Path, stage: Stage, w: &mut Work) -> Result<Option<Version>> {
    let Some(s) = stat(p)? else { return Ok(None) };
    if s.len > w.scan_limit {
        return Err(Problem::Space);
    }
    let mut file = open(p, false, true)?;
    if Stamp::read(&file)? != s {
        return Err(Problem::Changed);
    }
    let mut buf = [0; 65536];
    let mut hash = Sha256::new();
    let mut done = 0;
    loop {
        w.step(stage, done, s.len)?;
        let n = match file.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            x => x?,
        };
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > s.len {
            return Err(Problem::Changed);
        }
        hash.update(&buf[..n]);
    }
    if done != s.len || Stamp::read(&file)? != s {
        return Err(Problem::Changed);
    }
    exact(p, Some(&s))?;
    Ok(Some(s.version(hash.finalize().into())))
}
#[derive(Clone)]
pub(super) struct Protected {
    pub path: PathBuf,
    pub parent: Option<FileIdentity>,
    pub id: Option<FileIdentity>,
}
impl Protected {
    pub fn new(path: &Path, id: Option<FileIdentity>, parent: Option<FileIdentity>) -> Self {
        Self {
            path: path.into(),
            id,
            parent: parent.or_else(|| path.parent().and_then(|p| directory_id(p).ok())),
        }
    }
    pub fn conflicts(&self, path: &Path, parent: FileIdentity, id: Option<FileIdentity>) -> bool {
        id.is_some() && id == self.id || self.live(path, parent, id)
    }
    // A pinned, exclusively created file can reuse a deleted source ID.
    // Current names and aliases are still protected.
    pub fn live(&self, path: &Path, parent: FileIdentity, id: Option<FileIdentity>) -> bool {
        if os::same(path.as_os_str(), self.path.as_os_str()) {
            return true;
        }
        if os::same(
            path.file_name().unwrap_or_default(),
            self.path.file_name().unwrap_or_default(),
        ) && (self.parent == Some(parent)
            || self.path.parent().and_then(|p| directory_id(p).ok()) == Some(parent))
        {
            return true;
        }
        if let Some(id) = id
            && fs::metadata(&self.path).is_ok_and(|m| m.is_file())
        {
            return File::open(&self.path)
                .and_then(|f| identity(&f))
                .ok()
                .is_none_or(|i| i == id);
        }
        false
    }
}
pub(super) fn protection(s: &SourceInfo) -> [Protected; 2] {
    [
        Protected::new(s.path(), Some(s.identity()), s.entry.parent),
        Protected::new(s.canonical_path(), Some(s.identity()), None),
    ]
}
pub(super) struct Folder {
    pub dir: File,
    pub id: FileIdentity,
    pub path: PathBuf,
    pub target: PathBuf,
    pub native: PathBuf,
}
// Path::file_name and absolute can discard trailing separators and
// single-dot components. Validate the caller's native spelling first.
pub(super) fn destination(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().ok_or(Problem::Unsafe)?;
    if !os::valid(path)
        || !path
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
    {
        return Err(Problem::Unsafe);
    }
    Ok(std::path::absolute(path)?)
}
impl Folder {
    pub fn new(path: &Path) -> Result<Self> {
        let native = destination(path)?;
        let parent = native.parent().ok_or(Problem::Unsafe)?;
        let name = native.file_name().ok_or(Problem::Unsafe)?;
        let dir = source::directory(parent)?;
        let id = identity(&dir)?;
        let path = os::location(&dir, &fs::canonicalize(parent)?);
        let target = path.join(name);
        let folder = Self {
            dir,
            id,
            path,
            target,
            native,
        };
        folder.check()?;
        Ok(folder)
    }
    pub fn check(&self) -> Result<()> {
        if directory_id(self.native.parent().unwrap())? != self.id
            || directory_id(&self.path)? != self.id
        {
            return Err(Problem::Changed);
        }
        Ok(())
    }
    pub fn space(&self, sizes: &[u64]) -> Result<()> {
        let (unit, blocks) = os::space(&self.dir, &self.path)?;
        capacity(sizes, unit, blocks)
    }
}
pub(super) fn capacity(sizes: &[u64], unit: u64, blocks: u64) -> Result<()> {
    if unit == 0 {
        return Err(Problem::Space);
    }
    let need = sizes.iter().try_fold(0u64, |n, len| {
        n.checked_add(len.div_ceil(unit)).ok_or(Problem::Space)
    })?;
    if need > blocks || need.checked_mul(unit).is_none() {
        return Err(Problem::Space);
    }
    Ok(())
}

// Keep an identity reference so an unlinked file ID cannot be recycled during
// the operation. It carries no write access or exclusive sharing.
pub(super) fn pin(p: &Path, id: FileIdentity) -> Result<File> {
    let mut opts = File::options();
    opts.read(true);
    os::configure(&mut opts, false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.access_mode(0);
    }
    let file = opts.open(p)?;
    if identity(&file)? != id {
        return Err(Problem::Changed);
    }
    Ok(file)
}

pub(super) fn ordinary_name(path: &Path) -> Result<()> {
    let name = path
        .file_name()
        .ok_or(Problem::Unsafe)?
        .as_encoded_bytes()
        .to_ascii_lowercase();
    if name.ends_with(b".bineditor-id.tmp")
        || name.ends_with(b".bineditor-job.tmp")
        || name.starts_with(b".bineditor-") && name.ends_with(b".tmp")
    {
        return Err(Problem::Protected);
    }
    Ok(())
}
