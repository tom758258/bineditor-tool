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
        loop {
            let dir = std::env::temp_dir().join(format!(
                "bineditor-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create disposable test folder: {e}"),
            }
        }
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
        fs::read_to_string("/proc/self/status")
            .unwrap()
            .lines()
            .filter(|s| s.starts_with("VmRSS:") || s.starts_with("VmHWM:"))
            .collect::<Vec<_>>()
            .join("; ")
    }
    #[cfg(not(target_os = "linux"))]
    {
        "RSS not collected on this platform".to_owned()
    }
}
pub fn metadata_size(path: &Path) -> String {
    let metadata = fs::metadata(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!(
            "logical={} allocated={}",
            metadata.len(),
            metadata.blocks() * 512
        )
    }
    #[cfg(not(unix))]
    {
        format!("logical={}", metadata.len())
    }
}
