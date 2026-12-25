#![allow(dead_code)]
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
pub struct Temp(PathBuf);
impl Temp {
    pub fn new() -> Self {
        Self::create_from(std::iter::from_fn(|| {
            Some(std::env::temp_dir().join(format!(
                "bineditor-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            )))
        }))
        .expect("cannot create disposable test folder")
    }
    pub fn create_from(candidates: impl IntoIterator<Item = PathBuf>) -> std::io::Result<Self> {
        for dir in candidates {
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "no available disposable test folder",
        ))
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    pub fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let p = self.path(name);
        fs::write(&p, bytes).unwrap();
        p
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("disposable test cleanup failed: {e}");
            if !std::thread::panicking() {
                panic!("test cleanup failed");
            }
        }
    }
}
pub fn hex_record(offset: u16, kind: u8, data: &[u8]) -> String {
    let mut out = Vec::new();
    write_record(&mut out, offset, kind, data);
    String::from_utf8(out).unwrap()
}
pub fn write_record(mut out: impl std::io::Write, offset: u16, kind: u8, data: &[u8]) {
    assert!(data.len() <= 255);
    let head = [data.len() as u8, (offset >> 8) as u8, offset as u8, kind];
    let checksum = head
        .iter()
        .chain(data)
        .copied()
        .fold(0u8, u8::wrapping_add)
        .wrapping_neg();
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut line = [0u8; 522];
    line[0] = b':';
    let mut pos = 1;
    for b in head
        .into_iter()
        .chain(data.iter().copied())
        .chain([checksum])
    {
        line[pos] = DIGITS[(b >> 4) as usize];
        line[pos + 1] = DIGITS[(b & 15) as usize];
        pos += 2;
    }
    line[pos] = b'\n';
    out.write_all(&line[..pos + 1]).unwrap();
}
pub fn rss() -> String {
    #[cfg(target_os = "linux")]
    {
        let status = fs::read_to_string("/proc/self/status").expect("query process memory");
        let rss = status
            .lines()
            .find(|s| s.starts_with("VmRSS:"))
            .expect("missing VmRSS");
        let peak = status
            .lines()
            .find(|s| s.starts_with("VmHWM:"))
            .expect("missing VmHWM");
        format!("{rss}; {peak}")
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::GetCurrentProcess,
        };
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        // SAFETY: the current-process pseudo-handle and the writable buffer are valid.
        if unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) } == 0
        {
            panic!(
                "query process working set: {}",
                std::io::Error::last_os_error()
            );
        }
        format!(
            "WorkingSetSize={} bytes; PeakWorkingSetSize={} bytes",
            counters.WorkingSetSize, counters.PeakWorkingSetSize
        )
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        panic!("process memory measurement unsupported")
    }
}
#[cfg(windows)]
fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub fn join_size(low: u32, high: u32, error: Option<std::io::Error>) -> std::io::Result<u64> {
    if low == u32::MAX
        && let Some(error) = error
    {
        return Err(error);
    }
    Ok((u64::from(high) << 32) | u64::from(low))
}

pub fn allocated_size(path: &Path) -> std::io::Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(fs::metadata(path)?.blocks() * 512)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{GetLastError, SetLastError},
            Storage::FileSystem::GetCompressedFileSizeW,
        };
        let path = wide_path(path);
        let mut high = 0;
        // SAFETY: nul-terminated UTF-16 path and writable high word; capture the error immediately.
        let (low, code) = unsafe {
            SetLastError(0);
            let low = GetCompressedFileSizeW(path.as_ptr(), &mut high);
            (low, GetLastError())
        };
        join_size(
            low,
            high,
            (code != 0).then(|| std::io::Error::from_raw_os_error(code as i32)),
        )
    }
}

pub fn metadata_size(path: &Path) -> String {
    format!(
        "logical={} bytes allocated={} bytes",
        fs::metadata(path).unwrap().len(),
        allocated_size(path).expect("query allocated file size")
    )
}

pub fn prepare_sparse(
    file: &fs::File,
    len: u64,
    mark: impl FnOnce(&fs::File) -> std::io::Result<()>,
    confirmed: impl FnOnce(&fs::File) -> std::io::Result<bool>,
) -> std::io::Result<()> {
    mark(file)?;
    if !confirmed(file)? {
        return Err(std::io::Error::other("sparse allocation not confirmed"));
    }
    file.set_len(len)
}

pub fn extend_sparse(file: &fs::File, path: &Path, len: u64) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
        use windows_sys::Win32::{
            Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE,
            System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_SPARSE},
        };
        let _ = path;
        prepare_sparse(
            file,
            len,
            |f| {
                let mut returned = 0;
                // SAFETY: open file handle, no input/output buffer for enabling sparse, synchronous call.
                let ok = unsafe {
                    DeviceIoControl(
                        f.as_raw_handle().cast(),
                        FSCTL_SET_SPARSE,
                        std::ptr::null(),
                        0,
                        std::ptr::null_mut(),
                        0,
                        &mut returned,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            },
            |f| Ok(f.metadata()?.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0),
        )
    }
    #[cfg(unix)]
    {
        // Prove that this file/volume supports holes with a bounded probe.
        const PROBE: u64 = 16 * 1024 * 1024;
        file.set_len(PROBE)?;
        let sparse = allocated_size(path)? < PROBE / 4;
        file.set_len(0)?;
        prepare_sparse(file, len, |_| Ok(()), |_| Ok(sparse))
    }
}

/// Fail before generating a large input if the actual temporary volume or
/// available memory cannot safely accommodate this manual case.
pub fn preflight(path: &Path, disk: u64, memory: u64) {
    #[cfg(unix)]
    let (disk_free, mem_free) = {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: valid path and writable statvfs buffer.
        if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            panic!(
                "query temporary volume: {}",
                std::io::Error::last_os_error()
            );
        }
        let stat = unsafe { stat.assume_init() };
        let available = u64::try_from(stat.f_bavail as u128 * stat.f_frsize as u128).unwrap();
        let meminfo = fs::read_to_string("/proc/meminfo").expect("query available memory");
        let kib = meminfo
            .lines()
            .find_map(|line| line.strip_prefix("MemAvailable:"))
            .expect("missing MemAvailable")
            .split_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap();
        (available, kib * 1024)
    };
    #[cfg(windows)]
    let (disk_free, mem_free) = {
        use windows_sys::Win32::{
            Storage::FileSystem::GetDiskFreeSpaceExW,
            System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        };
        let path = wide_path(path);
        let mut disk = 0;
        let mut memory = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: valid nul-terminated path and initialized writable outputs.
        if unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut disk,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            panic!(
                "query temporary volume: {}",
                std::io::Error::last_os_error()
            );
        }
        if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 {
            panic!(
                "query available memory: {}",
                std::io::Error::last_os_error()
            );
        }
        (disk, memory.ullAvailPhys)
    };
    println!("preflight: disk_free={disk_free} bytes, memory_available={mem_free} bytes");
    require_capacity(disk_free, mem_free, disk, memory)
        .expect("insufficient capacity for manual test");
}

pub fn require_capacity(
    disk_free: u64,
    mem_free: u64,
    disk: u64,
    memory: u64,
) -> std::io::Result<()> {
    if disk_free < disk || mem_free < memory {
        return Err(std::io::Error::other(format!(
            "need disk={disk} and memory={memory} bytes"
        )));
    }
    Ok(())
}
