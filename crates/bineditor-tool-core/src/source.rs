use crate::Error;
use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// An operating-system file identity, independent of its path or spelling.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct FileIdentity {
    volume: u64,
    index: u128,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Snapshot {
    identity: FileIdentity,
    len: u64,
    modified: SystemTime,
    #[cfg(unix)]
    changed: (i64, i64),
}

#[cfg(unix)]
pub(crate) fn identity(file: &File) -> std::io::Result<FileIdentity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    Ok(FileIdentity {
        volume: metadata.dev(),
        index: metadata.ino().into(),
    })
}

#[cfg(windows)]
pub(crate) fn identity(file: &File) -> std::io::Result<FileIdentity> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
    };
    let mut result = std::mem::MaybeUninit::<FILE_ID_INFO>::uninit();
    // SAFETY: the borrowed file owns a valid handle; the API initializes all fields on success.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileIdInfo,
            result.as_mut_ptr().cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let result = unsafe { result.assume_init() };
    Ok(FileIdentity {
        volume: result.VolumeSerialNumber,
        index: u128::from_le_bytes(result.FileId.Identifier),
    })
}

#[derive(Debug)]
struct NotRegularFile;

impl std::fmt::Display for NotRegularFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("source is not a regular file")
    }
}

impl std::error::Error for NotRegularFile {}

impl Error {
    /// Distinguish our file-type check from OS errors with the same I/O kind.
    pub fn is_non_regular_source(&self) -> bool {
        match self {
            Self::Io { source, .. } | Self::SourceCheck(source) => {
                source.get_ref().is_some_and(|e| e.is::<NotRegularFile>())
            }
            _ => false,
        }
    }
}

fn require_regular(metadata: &fs::Metadata) -> std::io::Result<()> {
    if metadata.is_file() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            NotRegularFile,
        ))
    }
}

pub(crate) fn snapshot(file: &File) -> std::io::Result<Snapshot> {
    let metadata = file.metadata()?;
    require_regular(&metadata)?;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Ok(Snapshot {
        identity: identity(file)?,
        len: metadata.len(),
        modified: metadata.modified()?,
        #[cfg(unix)]
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
}

fn open_regular(path: &Path, options: &mut OpenOptions) -> std::io::Result<File> {
    // Reject e.g. directories and FIFOs before opening. O_NONBLOCK also protects
    // the Unix race between this check and opening a newly substituted FIFO.
    require_regular(&fs::metadata(path)?)?;
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    require_regular(&file.metadata()?)?;
    Ok(file)
}

/// The original opening baseline. Does not retain an OS file handle.
#[derive(Clone, Debug)]
pub struct SourceInfo {
    path: PathBuf,
    canonical_path: PathBuf,
    baseline: Snapshot,
    pub(crate) entry: std::sync::Arc<Entry>,
    fingerprint: Option<[u8; 32]>,
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub parent: Option<FileIdentity>,
    pub created: Option<SystemTime>,
    pub ordinary: bool,
}
impl SourceInfo {
    /// Lightweight identity and metadata check, without parsing or retaining a handle.
    pub fn probe(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::open(path.as_ref()).map(|(_, info)| info)
    }

    /// Compare the opening snapshots, including identity and available change metadata.
    pub fn same_snapshot(&self, other: &Self) -> bool {
        self.baseline == other.baseline
    }

    pub(crate) fn open(path: &Path) -> Result<(File, Self), Error> {
        let path = std::path::absolute(path).map_err(|e| Error::io("resolve path", e))?;
        let parent = path.parent().and_then(|p| directory_id(p).ok());
        let file = open_regular(&path, &mut OpenOptions::new())
            .map_err(|e| Error::io("open source", e))?;
        let baseline = snapshot(&file).map_err(|e| Error::io("identify source", e))?;
        let canonical_path = fs::canonicalize(&path).map_err(|e| Error::io("resolve source", e))?;
        let info = Self {
            entry: std::sync::Arc::new(Entry {
                parent,
                created: file.metadata().ok().and_then(|m| m.created().ok()),
                ordinary: fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()),
            }),
            path,
            canonical_path,
            baseline,
            fingerprint: None,
        };
        info.verify(&file)?;
        Ok((file, info))
    }

    pub(crate) fn verify(&self, file: &File) -> Result<(), Error> {
        if let Some(id) = self.entry.parent
            && self
                .path
                .parent()
                .map(directory_id)
                .transpose()
                .map_err(Error::SourceCheck)?
                != Some(id)
        {
            return Err(Error::SourceChanged);
        }
        let query = |f: &File| snapshot(f).map_err(Error::SourceCheck);
        if query(file)? != self.baseline {
            return Err(Error::SourceChanged);
        }
        for path in std::iter::once(&self.path).chain(
            (self.path.as_os_str() != self.canonical_path.as_os_str())
                .then_some(&self.canonical_path),
        ) {
            let named = open_regular(path, &mut OpenOptions::new()).map_err(Error::SourceCheck)?;
            if query(&named)? != self.baseline {
                return Err(Error::SourceChanged);
            }
        }
        Ok(())
    }

    pub(crate) fn scan_file(&self) -> Result<File, Error> {
        let file =
            open_regular(self.path(), &mut OpenOptions::new()).map_err(Error::SourceCheck)?;
        self.verify(&file)?;
        Ok(file)
    }

    /// Recheck the original file identity and change metadata without reading its contents.
    pub fn verify_snapshot(&self) -> Result<(), Error> {
        self.scan_file().map(drop)
    }

    pub(crate) fn open_verified(&self) -> Result<File, Error> {
        let mut options = OpenOptions::new();
        #[cfg(windows)]
        {
            // A writer can restore LastWriteTime after changing a chunk already checked.
            // Exclude writes and replacement until the final identity check completes.
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
        }
        let file = open_regular(self.path(), &mut options).map_err(Error::SourceCheck)?;
        self.verify(&file)?;
        Ok(file)
    }

    pub(crate) fn verify_content(&self, c: &mut dyn crate::Control) -> Result<(), Error> {
        use crate::document::{Stage, check_cancel, progress};
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut file = self.open_verified()?;
        let mut hash = Sha256::new();
        let mut buf = [0u8; 65536];
        let mut done = 0;
        loop {
            progress(c, Stage::VerifySource, done, Some(self.original_len()));
            check_cancel(c)?;
            let n = file.read(&mut buf).map_err(Error::SourceCheck)?;
            if n == 0 {
                break;
            }
            done += n as u64;
            if done > self.original_len() {
                return Err(Error::SourceChanged);
            }
            hash.update(&buf[..n]);
        }
        if Some(hash.finalize().into()) != self.fingerprint {
            return Err(Error::SourceChanged);
        }
        self.verify(&file)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn canonical_path(&self) -> &Path {
        &self.canonical_path
    }

    pub fn identity(&self) -> FileIdentity {
        self.baseline.identity
    }

    pub fn original_len(&self) -> u64 {
        self.baseline.len
    }

    pub fn modified(&self) -> SystemTime {
        self.baseline.modified
    }

    pub fn fingerprint(&self) -> Option<[u8; 32]> {
        self.fingerprint
    }

    pub(crate) fn set_fingerprint(&mut self, digest: [u8; 32]) {
        self.fingerprint = Some(digest);
    }
}

pub(crate) fn directory(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
            .access_mode(0);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_DIRECTORY);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_dir() {
        return Err(std::io::ErrorKind::NotADirectory.into());
    }
    Ok(file)
}
pub(crate) fn directory_id(path: &Path) -> std::io::Result<FileIdentity> {
    identity(&directory(path)?)
}

impl FileIdentity {
    pub(crate) fn bytes(self) -> [u8; 24] {
        let mut bytes = [0; 24];
        bytes[..8].copy_from_slice(&self.volume.to_le_bytes());
        bytes[8..].copy_from_slice(&self.index.to_le_bytes());
        bytes
    }
}
