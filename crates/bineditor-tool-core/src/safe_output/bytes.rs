//! Strict create or compare-and-replace for bounded, independently validated bytes.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileVersion {
    path: PathBuf,
    parent: FileIdentity,
    version: Version,
}

fn read(path: &Path, limit: usize, cancel: &dyn Fn() -> bool) -> Result<(Vec<u8>, Version)> {
    let mut file = open(path, false, true)?;
    let stamp = Stamp::read(&file)?;
    if stamp.len > limit as u64 {
        return Err(Problem::Space);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(stamp.len as usize)
        .map_err(|_| Problem::Space)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        if cancel() {
            return Err(Problem::Cancelled);
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        if n > stamp.len as usize - bytes.len() {
            return Err(Problem::Changed);
        }
        bytes.extend_from_slice(&buffer[..n]);
        hash.update(&buffer[..n]);
    }
    if bytes.len() as u64 != stamp.len || Stamp::read(&file)? != stamp {
        return Err(Problem::Changed);
    }
    exact(path, Some(&stamp))?;
    Ok((bytes, stamp.version(hash.finalize().into())))
}

impl FileVersion {
    pub fn read(path: &Path, limit: usize, cancel: &dyn Fn() -> bool) -> Result<(Vec<u8>, Self)> {
        let f = Folder::new(path)?;
        let (bytes, version) = read(&f.target, limit, cancel)?;
        f.check()?;
        Ok((
            bytes,
            Self {
                path: f.native,
                parent: f.id,
                version,
            },
        ))
    }
    /// Check again after decoding, before adopting the read.
    pub fn check(&self) -> Result<()> {
        let f = Folder::new(&self.path)?;
        if f.id != self.parent {
            return Err(Problem::Changed);
        }
        exact(&f.target, Some(&self.version.stamp))
    }
    pub fn check_destination(&self, reserved: &Reservations) -> Result<()> {
        ordinary_name(&self.path)?;
        if reserved
            .0
            .iter()
            .any(|r| r.conflicts(&self.path, self.parent, Some(self.version.id)))
        {
            return Err(Problem::Protected);
        }
        Ok(())
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn version(&self) -> &Version {
        &self.version
    }
    fn protection(&self) -> Protected {
        Protected::new(&self.path, Some(self.version.id), Some(self.parent))
    }
    pub fn reserve(&self, reserved: &mut Reservations) {
        reserved.0.push(self.protection());
    }
}

pub struct OutputProof {
    expected: FileVersion,
    // Keep the candidate ID from being recycled while awaiting a recheck.
    _pin: File,
}
impl OutputProof {
    pub fn expected(&self) -> &FileVersion {
        &self.expected
    }
    /// Publication can change metadata, but must preserve the staged object and content.
    pub fn matches_output(&self, other: &FileVersion) -> bool {
        self.expected.parent == other.parent
            && self.expected.path == other.path
            && self.expected.version.id == other.version.id
            && self.expected.version.length == other.version.length
            && self.expected.version.digest == other.version.digest
    }
}

pub struct ByteRequest {
    path: PathBuf,
    parent: FileIdentity,
    old: Option<Version>,
    ticket: Ticket,
}
impl ByteRequest {
    pub fn create(path: &Path) -> Result<Self> {
        let f = Folder::new(path)?;
        if stat(&f.target)?.is_some() {
            return Err(Problem::Changed);
        }
        Ok(Self {
            path: f.native,
            parent: f.id,
            old: None,
            ticket: Ticket::default(),
        })
    }
    pub fn replace(file: &FileVersion) -> Self {
        Self {
            path: file.path.clone(),
            parent: file.parent,
            old: Some(file.version.clone()),
            ticket: Ticket::default(),
        }
    }
    pub fn cancellation(&self) -> Cancellation {
        self.ticket.cancellation()
    }
}

impl Session {
    /// Returns the transaction report and, once verified, the expected identity at
    /// the destination. The latter alone says nothing about publication.
    pub fn write_bytes(
        &mut self,
        request: ByteRequest,
        bytes: &[u8],
        reserved: &Reservations,
        observer: &mut dyn Observer,
        verify: impl FnOnce(&[u8]) -> bool,
        check: impl Fn() -> Result<()>,
    ) -> (Report, Option<OutputProof>) {
        let ByteRequest {
            path,
            parent,
            old,
            ticket,
        } = request;
        let mut w = Work::new(observer, ticket, path);
        let mut staged = None;
        let result = (|| {
            w.step(Stage::Inspect, 0, 0)?;
            let folder = Folder::new(&w.report.destination)?;
            if folder.id != parent {
                return Err(Problem::Changed);
            }
            let id = old.as_ref().map(|v| v.id);
            w.scan_limit = old.as_ref().map_or(0, |v| v.length).max(bytes.len() as u64);
            let ctx = Context {
                folder,
                reserved,
                own: vec![],
                old,
                readonly: None,
            };
            let f = &ctx.folder;
            self.available(&ctx, &f.native, id)?;
            ctx.check()?;
            let previous = id.map(|id| pin(&f.target, id)).transpose()?;
            w.report.previous = scan(&f.target, Stage::Target, &mut w)?;
            if w.report.previous != ctx.old {
                return Err(Problem::Changed);
            }
            check()?;
            let len = bytes.len() as u64;
            self.transaction(
                &ctx,
                previous,
                len,
                false,
                &mut w,
                |c, w| {
                    for chunk in bytes.chunks(65536) {
                        w.step(Stage::Generate, w.report.accepted, len)?;
                        c.file.as_mut().unwrap().write_all(chunk)?;
                        w.report.accepted += chunk.len() as u64;
                    }
                    let digest = Sha256::digest(bytes).into();
                    w.report.digest = Some(digest);
                    let v = c.seal(&ctx, len, digest, w)?;
                    w.step(Stage::Verify, len, len)?;
                    let (actual, seen) = read(&c.path, bytes.len(), &|| w.ticket.check().is_err())?;
                    if seen != v || actual != bytes || !verify(&actual) {
                        return Err(Problem::Changed);
                    }
                    c.check(&ctx, &v)?;
                    staged = Some(OutputProof {
                        _pin: c._pin.try_clone()?,
                        expected: FileVersion {
                            path: f.native.clone(),
                            parent,
                            version: v.clone(),
                        },
                    });
                    Ok(v)
                },
                || {
                    check()?;
                    ctx.check()
                },
            )
        })();
        (w.finish(result), staged)
    }
}
