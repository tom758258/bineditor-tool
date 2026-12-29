use super::*;
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::{AsRawHandle, IntoRawHandle},
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::CloseHandle, Globalization::CompareStringOrdinal, Storage::FileSystem::*,
};
fn wide(p: &OsStr) -> Vec<u16> {
    p.encode_wide().chain([0]).collect()
}
pub(super) fn same(a: &OsStr, b: &OsStr) -> bool {
    // SAFETY: compare native, terminated names, never display strings.
    unsafe { CompareStringOrdinal(wide(a).as_ptr(), -1, wide(b).as_ptr(), -1, 1) == 2 }
}
pub(super) fn valid(p: &Path) -> bool {
    use std::path::{Component, Prefix};
    p.components().all(|part| match part {
        Component::Prefix(prefix) => {
            matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        }
        Component::Normal(n) => {
            let s = n.to_string_lossy();
            let stem = s.split('.').next().unwrap().trim_end().to_ascii_uppercase();
            !s.contains([':', '\0'])
                && !s.ends_with([' ', '.'])
                && !matches!(
                    stem.as_str(),
                    "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$"
                )
                && !["COM", "LPT"].iter().any(|x| {
                    stem.strip_prefix(x).is_some_and(|tail| {
                        tail.chars().count() == 1 && "0123456789¹²³".contains(tail)
                    })
                })
        }
        _ => true,
    })
}
pub(super) fn location(_: &File, p: &Path) -> PathBuf {
    p.into()
}
pub(super) fn configure(opts: &mut fs::OpenOptions, lock: bool) {
    opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    if lock {
        opts.share_mode(FILE_SHARE_READ);
    }
}
pub(super) fn attributes(f: &File) -> io::Result<(u64, u32, i64)> {
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    let mut basic = std::mem::MaybeUninit::<FILE_BASIC_INFO>::uninit();
    // SAFETY: each output has the specified layout and is read only after success.
    unsafe {
        if GetFileInformationByHandle(f.as_raw_handle(), info.as_mut_ptr()) == 0
            || GetFileInformationByHandleEx(
                f.as_raw_handle(),
                FileBasicInfo,
                basic.as_mut_ptr().cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let m = info.assume_init();
        if m.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok((
            m.nNumberOfLinks.into(),
            m.dwFileAttributes & FILE_ATTRIBUTE_READONLY,
            basic.assume_init().ChangeTime,
        ))
    }
}
pub(super) fn ordinary(f: &File) -> io::Result<()> {
    if f.metadata()?.file_attributes()
        & (FILE_ATTRIBUTE_ENCRYPTED | FILE_ATTRIBUTE_EA | FILE_ATTRIBUTE_SYSTEM)
        != 0
    {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(())
}
pub(super) fn protect(_: &File, _: u32) -> io::Result<()> {
    Ok(())
}
pub(super) fn create(p: &Path, _: Option<u32>) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(FILE_SHARE_READ)
        .open(p)
}
pub(super) fn space(_: &File, path: &Path) -> io::Result<(u64, u64)> {
    let mut p = wide(path.as_os_str());
    if !p.ends_with(&[92, 0]) {
        p.insert(p.len() - 1, 92);
    }
    let mut root = vec![0u16; 32768];
    let (mut sectors, mut bytes, mut free, mut total, mut available) = (0, 0, 0, 0, 0);
    // SAFETY: terminated directory and writable outputs. Use quota-aware free bytes.
    unsafe {
        if GetVolumePathNameW(p.as_ptr(), root.as_mut_ptr(), root.len() as u32) == 0
            || GetDiskFreeSpaceW(
                root.as_ptr(),
                &mut sectors,
                &mut bytes,
                &mut free,
                &mut total,
            ) == 0
            || GetDiskFreeSpaceExW(p.as_ptr(), &mut available, null_mut(), null_mut()) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let unit = u64::from(sectors) * u64::from(bytes);
    Ok((
        unit,
        available
            .checked_div(unit)
            .ok_or(io::ErrorKind::InvalidData)?,
    ))
}
pub(super) fn close(f: File) -> io::Result<()> {
    // SAFETY: ownership transferred to CloseHandle once.
    if unsafe { CloseHandle(f.into_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(super) fn publish(from: &Path, to: &Path, existing: bool) -> io::Result<()> {
    let a = wide(from.as_os_str());
    let b = wide(to.as_os_str());
    // SAFETY: same-directory terminated paths. No backup path that could clobber
    // a racing creator, no ignore-merge or cross-volume copy flags.
    let ok = unsafe {
        if existing {
            ReplaceFileW(b.as_ptr(), a.as_ptr(), null(), 0, null(), null())
        } else {
            MoveFileExW(a.as_ptr(), b.as_ptr(), MOVEFILE_WRITE_THROUGH)
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
pub(super) fn sync(_: &File) -> io::Result<()> {
    Ok(())
}
