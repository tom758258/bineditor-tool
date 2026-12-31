//! A locked, append-only log. No paths are decoded from disk. Each complete
//! frame authenticates its prefix against accidental damage or a copied log.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Output,
    Backup,
    Identification,
    PreviousBackup,
    PreviousIdentification,
    Original,
}
pub(super) const ROLES: [Role; 6] = [
    Role::Output,
    Role::Backup,
    Role::Identification,
    Role::PreviousBackup,
    Role::PreviousIdentification,
    Role::Original,
];
pub(super) const LIMIT: u64 = 2048;
const FRAME: usize = 2 + 32 + 24 + 8 + 32 + 32;

pub(super) fn suffix(p: &Path, s: &str) -> PathBuf {
    let mut n = p.file_name().unwrap().to_owned();
    n.push(s);
    p.with_file_name(n)
}
pub(super) fn log(p: &Path) -> PathBuf {
    suffix(p, ".bineditor-job.tmp")
}
pub(super) fn binding(f: &Folder) -> Sha256 {
    let mut h = Sha256::new();
    h.update(b"BinEditor/1");
    h.update(f.id.bytes());
    h.update(f.native.file_name().unwrap().as_encoded_bytes());
    h
}
pub(super) fn token(s: &Stamp) -> Result<[u8; 32]> {
    // File IDs can be recycled after process exit. Refuse automatic ownership
    // where the filesystem does not expose a birth timestamp.
    let birth = s
        .created
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .ok_or(Problem::Unsafe)?;
    Ok(Sha256::new()
        .chain_update(s.id.bytes())
        .chain_update(birth.as_nanos().to_le_bytes())
        .finalize()
        .into())
}
fn lock(file: &File) -> Result<()> {
    file.try_lock().map_err(|e| Problem::Io(e.into()))
}
pub(super) struct Journal {
    pub path: PathBuf,
    file: File,
    pub(super) stamp: Stamp,
    bytes: Vec<u8>,
}
impl Journal {
    pub fn begin(ctx: &Context) -> Result<Self> {
        let f = &ctx.folder;
        let path = log(&f.native);
        let actual = log(&f.target);
        let file = File::create_new(&actual).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                Problem::RecoveryRequired(path.clone())
            } else {
                e.into()
            }
        })?;
        lock(&file)?;
        let stamp = Stamp::read(&file)?;
        let mut bytes = binding(f).chain_update(token(&stamp)?).finalize().to_vec();
        bytes.extend_from_slice(&stamp.id.bytes());
        let mut j = Self {
            path,
            file,
            stamp,
            bytes,
        };
        j.append(0)?;
        Ok(j)
    }
    fn append(&mut self, start: usize) -> Result<()> {
        let hash = Sha256::digest(&self.bytes);
        self.bytes.extend_from_slice(&hash);
        self.file.write_all(&self.bytes[start..])?;
        self.file.sync_all()?;
        self.stamp = Stamp::read(&self.file)?;
        Ok(())
    }
    pub fn register(&mut self, r: Role, s: &Stamp, d: Option<[u8; 32]>) -> Result<()> {
        if Stamp::read(&self.file)? != self.stamp {
            return Err(Problem::Changed);
        }
        let n = self.bytes.len();
        self.bytes.extend_from_slice(&[r as u8, d.is_some() as u8]);
        self.bytes.extend_from_slice(&token(s)?);
        self.bytes.extend_from_slice(&s.id.bytes());
        self.bytes.extend_from_slice(&s.len.to_le_bytes());
        self.bytes.extend_from_slice(&d.unwrap_or_default());
        self.append(n)
    }
    pub fn name(&self, r: Role) -> PathBuf {
        let key = u128::from_le_bytes(self.bytes[..16].try_into().unwrap());
        self.path
            .with_file_name(format!(".bineditor-{key:032x}-{}.tmp", r as u8))
    }
    pub fn check(&self, f: &Folder) -> Result<()> {
        f.check()?;
        if self.stamp.links != 1 || self.stamp.len != self.bytes.len() as u64 {
            return Err(Problem::Changed);
        }
        exact(&log(&f.target), Some(&self.stamp))
    }
    fn remove(&self, f: &Folder) -> Result<()> {
        #[cfg(test)]
        if super::adoption::FAIL_CLEANUP.replace(false) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        self.check(f)?;
        fs::remove_file(log(&f.target))?;
        Ok(())
    }
    pub fn finish(self, ctx: &Context, w: &mut Work, keep: bool) {
        if !keep && w.report.retained.is_empty() {
            match ctx
                .fresh(&self.path, self.stamp.id)
                .and_then(|_| self.remove(&ctx.folder))
            {
                Ok(()) => {
                    w.report.journal = None;
                    return;
                }
                Err(e) => w.report.cleanup.push((self.path.clone(), e)),
            }
        }
        w.report.retained.push(self.path)
    }
    fn load(f: &Folder) -> Result<Self> {
        let mut file = open(&log(&f.target), true, false)?;
        lock(&file)?;
        let stamp = Stamp::read(&file)?;
        let mut bytes = Vec::new();
        (&mut file).take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() < 88
            || bytes.len() > LIMIT as usize
            || !(bytes.len() - 88).is_multiple_of(FRAME)
            || bytes[..32] != binding(f).chain_update(token(&stamp)?).finalize()[..]
            || bytes[32..56] != stamp.id.bytes()
        {
            return Err(Problem::Changed);
        }
        for end in (88..=bytes.len()).step_by(FRAME) {
            if Sha256::digest(&bytes[..end - 32])[..] != bytes[end - 32..end] {
                return Err(Problem::Changed);
            }
        }
        let j = Self {
            file,
            stamp,
            bytes,
            path: log(&f.native),
        };
        j.check(f)?;
        Ok(j)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Remnant {
    pub role: Role,
    pub path: PathBuf,
    pub version: Version,
    /// False means incomplete raw bytes, even for an Intel HEX destination.
    pub complete: bool,
}
/// Immutable observation. Dropping it defers handling without touching disk.
/// Each requested action locks and compares a fresh observation.
#[derive(Debug, PartialEq, Eq)]
pub struct Recovery {
    target: PathBuf,
    record: Stamp,
    items: Vec<Remnant>,
    conflicts: Vec<PathBuf>,
    current: Option<Version>,
    backup: Option<Version>,
    identified: bool,
    published: bool,
}
impl Recovery {
    pub fn conflicts(&self) -> &[PathBuf] {
        &self.conflicts
    }
    pub fn remnants(&self) -> &[Remnant] {
        &self.items
    }
    pub fn target(&self) -> Option<&Version> {
        self.current.as_ref()
    }
    pub fn published(&self) -> bool {
        self.published
    }
    pub fn backup(&self) -> Option<&Version> {
        self.backup.as_ref()
    }
    pub fn identified(&self) -> bool {
        self.identified
    }
    pub fn defer(self) {}
    /// Bind one cancellable raw copy to this observation.
    pub fn rescue_request(&self, role: Role, to: &Path) -> RescueRequest<'_> {
        RescueRequest {
            recovery: self,
            role,
            to: to.into(),
            ticket: Ticket::default(),
        }
    }
    fn read(f: &Folder, j: &Journal, w: &mut Work) -> Result<Self> {
        let mut conflicts = vec![];
        let mut observe =
            |path: &Path, conflicts: &mut Vec<PathBuf>| match scan(path, Stage::Reconcile, w) {
                Err(Problem::Cancelled) => Err(Problem::Cancelled),
                Err(_) => {
                    conflicts.push(f.native.with_file_name(path.file_name().unwrap()));
                    Ok(None)
                }
                Ok(v) => Ok(v),
            };
        let current = observe(&f.target, &mut conflicts)?;
        let mut items = vec![];
        let mut published = false;
        let mut records = [None; 6];
        for b in j.bytes[88..].as_chunks::<FRAME>().0 {
            let slot = records.get_mut(b[0] as usize).ok_or(Problem::Changed)?;
            *slot = Some(b);
        }
        let mut backup = None;
        let mut identified = false;
        if records[Role::Backup as usize].is_some() {
            backup = observe(&suffix(&f.target, ".bak"), &mut conflicts)?;
            identified = backup
                .as_ref()
                .is_some_and(|v| backup::identified(f, v).is_ok());
        }
        for (role, record) in ROLES.into_iter().zip(records) {
            let Some(b) = record else { continue };
            let complete = b[1] == 1;
            let matches = |v: &Version| {
                b[34..58] == v.id.bytes()
                    && b[58..66] == v.length.to_le_bytes()
                    && b[66..98] == v.digest
            };
            if role == Role::Output && complete && current.as_ref().is_some_and(matches) {
                published = true
            }
            let path = j.name(role);
            let p = f.path.join(path.file_name().unwrap());
            if let Some(v) = observe(&p, &mut conflicts)? {
                if !token(&v.stamp).is_ok_and(|key| key == b[2..34])
                    || check_links(f, role, &v).is_err()
                    || complete && !matches(&v)
                    || current.as_ref().is_some_and(|x| x.id == v.id) && role != Role::Original
                {
                    conflicts.push(path);
                    continue;
                }
                items.push(Remnant {
                    role,
                    path,
                    version: v,
                    complete,
                })
            }
        }
        j.check(f)?;
        Ok(Self {
            target: f.native.clone(),
            record: j.stamp.clone(),
            items,
            conflicts,
            current,
            backup,
            identified,
            published,
        })
    }
    fn acquire(&self, w: &mut Work) -> Result<(Folder, Journal)> {
        let f = Folder::new(&self.target)?;
        let j = Journal::load(&f)?;
        if Self::read(&f, &j, w)? != *self {
            return Err(Problem::Changed);
        }
        Ok((f, j))
    }
    fn protected(f: &Folder, j: &Journal) -> Vec<Protected> {
        let mut own = vec![];
        for p in [
            f.native.clone(),
            j.path.clone(),
            suffix(&f.native, ".bak"),
            suffix(&f.native, ".bak.bineditor-id.tmp"),
        ]
        .into_iter()
        .chain(ROLES.map(|role| j.name(role)))
        {
            own.push(Protected::new(&p, None, Some(f.id)));
        }
        own
    }

    /// Hold the journal lock across a validated copy and protect every related name.
    pub fn guard_copy(
        &self,
        reserved: &mut Reservations,
        limit: u64,
    ) -> Result<impl Fn() -> Result<()> + use<>> {
        let mut observer = ();
        let mut w = Work::new(&mut observer, Ticket::default(), self.target.clone());
        w.scan_limit = limit;
        let (f, j) = self.acquire(&mut w)?;
        reserved.0.extend(Self::protected(&f, &j));
        Ok(move || j.check(&f))
    }
    fn item(&self, r: Role) -> Result<&Remnant> {
        self.items
            .iter()
            .find(|x| x.role == r)
            .ok_or(Problem::InvalidIntent)
    }
    /// Explicit confirmation applies only to this observed file. None confirms
    /// the record alone after every registered temporary name is gone.
    pub fn confirm_delete(&self, role: Option<Role>, reserved: &Reservations) -> Result<()> {
        let (f, j) = self.acquire(&mut Work::new(
            &mut (),
            Ticket::default(),
            self.target.clone(),
        ))?;
        let (path, v) = match role {
            Some(r) => {
                let x = self.item(r)?;
                (&x.path, &x.version.stamp)
            }
            None if self.items.is_empty() && self.conflicts.is_empty() => (&j.path, &j.stamp),
            None => return Err(Problem::Protected),
        };
        if reserved
            .0
            .iter()
            .any(|x| x.conflicts(path, f.id, Some(v.id)))
        {
            return Err(Problem::Protected);
        }
        if let Some(r) = role {
            let p = f.path.join(path.file_name().unwrap());
            check_links(&f, r, &self.item(r)?.version)?;
            j.check(&f)?;
            exact(&p, Some(v))?;
            fs::remove_file(p)?;
            Ok(())
        } else {
            j.remove(&f)
        }
    }
}
fn check_links(f: &Folder, r: Role, v: &Version) -> Result<()> {
    if v.stamp.links == 1 {
        return Ok(());
    }
    let p = match r {
        Role::Original => f.target.clone(),
        Role::PreviousBackup => suffix(&f.target, ".bak"),
        Role::PreviousIdentification => suffix(&f.target, ".bak.bineditor-id.tmp"),
        _ => return Err(Problem::Unsafe),
    };
    if v.stamp.links != 2 || stat(&p)?.is_none_or(|s| s.id != v.id) {
        return Err(Problem::Changed);
    }
    Ok(())
}
impl Session {
    /// Probe only the specified target. An error leaves the job untouched.
    pub fn inspect_recovery(&self, target: &Path) -> Result<Option<Recovery>> {
        self.inspect_bounded(target, u64::MAX)
    }

    pub fn inspect_bounded(&self, target: &Path, limit: u64) -> Result<Option<Recovery>> {
        let f = Folder::new(target)?;
        if stat(&log(&f.target))?.is_none() {
            return Ok(None);
        }
        let j = Journal::load(&f)?;
        let mut observer = ();
        let mut w = Work::new(&mut observer, Ticket::default(), f.native.clone());
        w.scan_limit = limit;
        Recovery::read(&f, &j, &mut w).map(Some)
    }
}

pub struct RescueRequest<'a> {
    recovery: &'a Recovery,
    role: Role,
    to: PathBuf,
    ticket: Ticket,
}
impl RescueRequest<'_> {
    pub fn cancellation(&self) -> Cancellation {
        self.ticket.cancellation()
    }
}

impl Session {
    /// Copy raw bytes to a new name only. The original observation remains usable.
    pub fn rescue(
        &mut self,
        request: RescueRequest<'_>,
        reserved: &Reservations,
        observer: &mut dyn Observer,
    ) -> Report {
        let RescueRequest {
            recovery: r,
            role,
            to,
            ticket,
        } = request;
        let mut w = Work::new(observer, ticket, to);
        let result = (|| {
            w.ticket.check()?;
            let folder = Folder::new(&w.report.destination)?;
            w.report.destination = folder.native.clone();
            let (f, j) = r.acquire(&mut w)?;
            let x = r.item(role)?;
            if stat(&folder.target)?.is_some() {
                return Err(Problem::Protected);
            }
            let own = Recovery::protected(&f, &j);
            let ctx = Context {
                folder,
                reserved,
                own,
                old: None,
                readonly: None,
            };
            self.available(&ctx, &ctx.folder.native, None)?;
            let p = f.path.join(x.path.file_name().unwrap());
            self.raw(&ctx, &p, &x.version, &mut w, || {
                j.check(&f)?;
                exact(&p, Some(&x.version.stamp))
            })
        })();
        w.finish(result)
    }
}
