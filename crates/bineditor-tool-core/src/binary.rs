use crate::{
    ByteRange, Control, Error, Fragment, MAX_CACHED_PAGES, PAGE_SIZE, ReadMode, ReadStats,
    SourceInfo, Stage,
    document::{Budget, check_cancel, enforce_read_limit, progress, single_fragment},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};

fn fill<R: Read>(
    reader: &mut R,
    buffer: &mut [u8],
    control: &mut dyn Control,
) -> Result<(), Error> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => {
                return Err(Error::IncompleteRead {
                    expected: buffer.len() as u64,
                    actual: filled as u64,
                });
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                check_cancel(control)?;
            }
            Err(e) => return Err(Error::io("read bytes", e)),
        }
        // Avoid an uninterruptible stream of tiny short reads.
        check_cancel(control)?;
    }
    Ok(())
}

pub(crate) fn load(
    reader: &mut impl Read,
    length: u64,
    limit: usize,
    control: &mut dyn Control,
) -> Result<(Vec<u8>, [u8; 32]), Error> {
    check_cancel(control)?;
    let length_usize = usize::try_from(length).map_err(|_| Error::Overflow)?;
    let mut data = Vec::new();
    Budget::new(limit).reserve(&mut data, length_usize)?;
    data.resize(length_usize, 0);
    progress(control, Stage::ReadSource, 0, Some(length));
    let mut hasher = Sha256::new();
    let mut done = 0;
    for chunk in data.chunks_mut(PAGE_SIZE as usize) {
        check_cancel(control)?;
        fill(reader, chunk, control)?;
        hasher.update(&*chunk);
        done += chunk.len() as u64;
        progress(control, Stage::ReadSource, done, Some(length));
    }
    check_cancel(control)?;
    Ok((data, hasher.finalize().into()))
}

struct Page {
    index: u64,
    bytes: Vec<u8>,
}

pub(crate) struct Paged {
    file: File,
    pages: Vec<Page>, // least recent first; at most eight entries
    invalid: bool,
    limit: usize,
    page_reads: u64,
    sequential_bytes: u64,
}

impl Paged {
    pub(crate) fn new(file: File, limit: usize) -> Self {
        Self {
            file,
            pages: Vec::new(),
            invalid: false,
            limit,
            page_reads: 0,
            sequential_bytes: 0,
        }
    }

    pub(crate) fn stats(&self) -> ReadStats {
        ReadStats {
            cached_pages: self.pages.len(),
            cached_bytes: self.pages.iter().map(|p| p.bytes.len() as u64).sum(),
            page_reads: self.page_reads,
            sequential_bytes: self.sequential_bytes,
        }
    }

    fn verify(&mut self, source: &SourceInfo) -> Result<(), Error> {
        if self.invalid {
            return Err(Error::SourceChanged);
        }
        if let Err(err) = source.verify(&self.file) {
            self.pages.clear();
            self.invalid = true;
            return Err(err);
        }
        Ok(())
    }

    fn page(
        &mut self,
        index: u64,
        length: u64,
        control: &mut dyn Control,
        read: &mut impl FnMut(&mut File, &mut [u8], &mut dyn Control) -> Result<(), Error>,
    ) -> Result<&[u8], Error> {
        if let Some(i) = self.pages.iter().position(|p| p.index == index) {
            let page = self.pages.remove(i);
            self.pages.push(page);
        } else {
            let start = index.checked_mul(PAGE_SIZE).ok_or(Error::Overflow)?;
            let n = (length - start).min(PAGE_SIZE) as usize;
            // Evict before allocating to keep the eight-page bound even during
            // replacement. A failed or cancelled read never inserts a half page.
            if self.pages.len() == MAX_CACHED_PAGES {
                self.pages.remove(0);
            }
            let live = self.pages.iter().map(|p| p.bytes.capacity()).sum::<usize>();
            let mut budget = Budget::new(self.limit.saturating_sub(live));
            let mut bytes = Vec::new();
            budget.reserve(&mut bytes, n)?;
            bytes.resize(n, 0);
            self.file
                .seek(SeekFrom::Start(start))
                .map_err(|e| Error::io("seek page", e))?;
            self.page_reads = self.page_reads.saturating_add(1);
            read(&mut self.file, &mut bytes, control)?;
            self.pages.try_reserve(1).map_err(|_| Error::Allocation {
                requested: std::mem::size_of::<Page>() as u64,
            })?;
            self.pages.push(Page { index, bytes });
        }
        Ok(&self.pages.last().expect("page inserted").bytes)
    }

    pub(crate) fn read(
        &mut self,
        source: &SourceInfo,
        range: ByteRange,
        mode: ReadMode,
        control: &mut dyn Control,
    ) -> Result<Vec<Fragment>, Error> {
        self.read_using(source, range, mode, control, &mut fill::<File>)
    }

    fn read_using(
        &mut self,
        source: &SourceInfo,
        range: ByteRange,
        mode: ReadMode,
        control: &mut dyn Control,
        read: &mut impl FnMut(&mut File, &mut [u8], &mut dyn Control) -> Result<(), Error>,
    ) -> Result<Vec<Fragment>, Error> {
        let initial = check_cancel(control).and_then(|()| {
            progress(control, Stage::ReadRange, 0, Some(range.len()));
            check_cancel(control)
        });
        self.verify(source)?;
        initial?;
        enforce_read_limit(range.len())?;
        let result = self.read_checked(source, range, mode, control, read);
        // The last callback must precede final verification. Confirm even on
        // cancellation or read failure so a changed source clears cached pages.
        // Preserve a confirmed primary read error, but never let cancellation
        // hide a failed source check or leave a stale cache valid.
        let cancellation = if result.is_ok() {
            check_cancel(control)
        } else {
            Ok(())
        };
        let verification = self.verify(source);
        let bytes = match result {
            Err(Error::Cancelled) => {
                verification?;
                return Err(Error::Cancelled);
            }
            Err(error) => return Err(error),
            Ok(bytes) => bytes,
        };
        verification?;
        cancellation?;
        single_fragment(range.start(), bytes)
    }

    fn read_checked(
        &mut self,
        source: &SourceInfo,
        range: ByteRange,
        mode: ReadMode,
        control: &mut dyn Control,
        read: &mut impl FnMut(&mut File, &mut [u8], &mut dyn Control) -> Result<(), Error>,
    ) -> Result<Vec<u8>, Error> {
        let mut result = Vec::new();
        Budget::new(self.limit).reserve(&mut result, range.len() as usize)?;
        let mut address = range.start();
        while address < range.end() {
            check_cancel(control)?;
            let chunk = (range.end() - address).min(PAGE_SIZE - address % PAGE_SIZE) as usize;
            if mode == ReadMode::Visible {
                let page = self.page(address / PAGE_SIZE, source.original_len(), control, read)?;
                let offset = (address % PAGE_SIZE) as usize;
                result.extend_from_slice(&page[offset..offset + chunk]);
            } else {
                self.file
                    .seek(SeekFrom::Start(address))
                    .map_err(|e| Error::io("seek sequential", e))?;
                let offset = result.len();
                result.resize(offset + chunk, 0);
                read(&mut self.file, &mut result[offset..], control)?;
                self.sequential_bytes = self.sequential_bytes.saturating_add(chunk as u64);
            }
            address += chunk as u64;
            progress(
                control,
                Stage::ReadRange,
                address - range.start(),
                Some(range.len()),
            );
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoControl;
    struct ShortRead {
        data: Vec<u8>,
        pos: usize,
        calls: usize,
        fail: bool,
    }
    impl Read for ShortRead {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            self.calls += 1;
            if self.fail && self.pos >= 3 {
                return Err(io::Error::other("injected read failure"));
            }
            if self.calls % 3 == 0 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = out
                .len()
                .min(self.data.len() - self.pos)
                .min(self.calls % 3 + 1);
            out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }
    #[test] // 21: failure in a real two-page request, then retry; 29 primary error precedence
    fn second_page_failure_never_commits_partial_result_or_page() {
        use std::{
            fs,
            io::Write,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        struct Temp(std::path::PathBuf);
        impl Drop for Temp {
            fn drop(&mut self) {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
        let t = Temp(std::env::temp_dir().join(format!(
            "bineditor-page-fault-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        fs::create_dir(&t.0).unwrap();
        let path = t.0.join("source.bin");
        let mut f = File::create(&path).unwrap();
        f.set_len(2 * PAGE_SIZE).unwrap();
        f.seek(SeekFrom::Start(PAGE_SIZE - 1)).unwrap();
        f.write_all(&[0xa1, 0xb2]).unwrap();
        drop(f);
        let (file, source) = SourceInfo::open(&path).unwrap();
        let mut paged = Paged::new(file, 16 * PAGE_SIZE as usize);
        let range = ByteRange::new(PAGE_SIZE - 1, PAGE_SIZE + 1).unwrap();
        let mut calls = 0;
        let outcome = paged.read_using(
            &source,
            range,
            ReadMode::Visible,
            &mut NoControl,
            &mut |file, buffer, control| {
                calls += 1;
                if calls == 2 {
                    file.read_exact(&mut buffer[..8]).unwrap();
                    return Err(Error::io("injected", io::Error::other("partial-page I/O")));
                }
                fill(file, buffer, control)
            },
        );
        assert!(matches!(
            outcome,
            Err(Error::Io {
                operation: "injected",
                ..
            })
        ));
        assert_eq!(paged.stats().cached_pages, 1);
        assert_eq!(paged.stats().page_reads, 2);
        assert_eq!(
            paged
                .read(&source, range, ReadMode::Visible, &mut NoControl)
                .unwrap(),
            vec![Fragment::Data {
                start: PAGE_SIZE - 1,
                bytes: vec![0xa1, 0xb2]
            }]
        );
        assert_eq!(paged.stats().page_reads, 3);
        let outcome = paged.read_using(
            &source,
            range,
            ReadMode::Sequential,
            &mut NoControl,
            &mut |_, _, _| {
                fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_len(1)
                    .unwrap();
                Err(Error::io(
                    "injected",
                    io::Error::other("primary failure with invalidated source"),
                ))
            },
        );
        assert!(matches!(
            outcome,
            Err(Error::Io {
                operation: "injected",
                ..
            })
        ));
        assert_eq!(paged.stats().cached_pages, 0);
        assert!(matches!(
            paged.read(&source, range, ReadMode::Visible, &mut NoControl),
            Err(Error::SourceChanged)
        ));
    }

    #[test] // 20, 28
    fn short_reads_interruption_eof_and_budget() {
        let bytes: Vec<u8> = (0..20).collect();
        let new = || ShortRead {
            data: bytes.clone(),
            pos: 0,
            calls: 0,
            fail: false,
        };
        let (actual, digest) = load(&mut new(), 20, 1024, &mut NoControl).unwrap();
        assert_eq!(actual, bytes);
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(&bytes)));
        assert!(matches!(
            load(&mut new(), 21, 1024, &mut NoControl),
            Err(Error::IncompleteRead { .. })
        ));
        let mut reader = new();
        reader.fail = true;
        assert!(matches!(
            load(&mut reader, 20, 1024, &mut NoControl),
            Err(Error::Io { .. })
        ));
        assert!(matches!(
            load(&mut new(), 20, 19, &mut NoControl),
            Err(Error::ResourceLimit { .. })
        ));
        // A failed partial-page fill does not produce a completed buffer.
        let mut page = [0; 20];
        let mut reader = new();
        reader.fail = true;
        assert!(matches!(
            fill(&mut reader, &mut page, &mut NoControl),
            Err(Error::Io { .. })
        ));
        fill(&mut new(), &mut page, &mut NoControl).unwrap();
        assert_eq!(page, bytes.as_slice());
    }
}
