use super::*;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    io::{AsRawFd, IntoRawFd},
};

pub(super) fn location(dir: &File, _: &Path) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd()))
}
pub(super) fn same(a: &OsStr, b: &OsStr) -> bool {
    a == b
}
pub(super) fn valid(_: &Path) -> bool {
    true
}
pub(super) fn configure(opts: &mut fs::OpenOptions, _: bool) {
    opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
}
pub(super) fn attributes(f: &File) -> io::Result<(u64, u32, i64)> {
    let m = f.metadata()?;
    Ok((m.nlink(), m.mode() & 0o7777, m.ctime_nsec()))
}
pub(super) fn protect(f: &File, mode: u32) -> io::Result<()> {
    f.set_permissions(fs::Permissions::from_mode(mode & 0o777))
}
pub(super) fn ordinary(f: &File) -> io::Result<()> {
    // Refuse to discard ACLs or extended data that normal rename cannot transfer.
    // SAFETY: a null buffer with size zero queries the required size.
    let n = unsafe { libc::flistxattr(f.as_raw_fd(), std::ptr::null_mut(), 0) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if n != 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}
pub(super) fn create(p: &Path, mode: Option<u32>) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(mode.unwrap_or(0o666) & 0o777)
        .open(p)
}
pub(super) fn space(dir: &File, _: &Path) -> io::Result<(u64, u64)> {
    let mut info = std::mem::MaybeUninit::uninit();
    // SAFETY: borrowed directory descriptor and writable statvfs buffer.
    unsafe {
        if libc::fstatvfs(dir.as_raw_fd(), info.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let s = info.assume_init();
        Ok((s.f_frsize, s.f_bavail))
    }
}
pub(super) fn close(f: File) -> io::Result<()> {
    // SAFETY: consume the descriptor exactly once, even on EINTR.
    if unsafe { libc::close(f.into_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(super) fn publish(from: &Path, to: &Path, existing: bool) -> io::Result<()> {
    if existing {
        return fs::rename(from, to);
    }
    let a = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both strings are terminated and live through the call.
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(super) fn sync(dir: &File) -> io::Result<()> {
    dir.sync_all()
}
