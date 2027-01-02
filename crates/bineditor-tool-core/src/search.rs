use super::*;
use std::io::{Seek, SeekFrom};

pub const SEARCH_PAGE: usize = 128;

#[derive(Clone)]
pub struct SearchSource {
    pub(super) bounds: ByteRange,
    data: Data,
}
#[derive(Clone)]
enum Data {
    Memory(Arc<Vec<u8>>),
    File(SourceInfo),
    Sparse(Arc<intel_hex::Sparse>),
    Edited(Arc<HexState>),
}
impl Document {
    /// Drop before committing an edit. Paged sources have no shared file cursor.
    pub fn search_source(&self) -> SearchSource {
        SearchSource {
            bounds: self.bounds,
            data: match &self.storage {
                Storage::Contiguous(v) => Data::Memory(v.clone()),
                Storage::Paged(_) => Data::File(self.source.clone().expect("paged source")),
                Storage::Sparse(s) => Data::Sparse(s.clone()),
                Storage::EditableHex(s) => Data::Edited(s.clone()),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchRequest {
    Next(u64),
    Previous(u64),
    /// Count the whole range, retaining only the first page.
    All,
    /// Inclusive candidate start. Backward pages are returned in ascending order too.
    Page {
        start: u64,
        reverse: bool,
        limit: usize,
    },
}
#[derive(Debug)]
pub struct SearchResult {
    pub starts: Vec<u64>,
    pub total: Option<u64>,
    pub length: u64,
    pub scanned: u64,
}
#[derive(Debug)]
pub struct SearchFailure {
    pub error: Error,
    pub verification: Option<Error>,
}

/// Shared bounded read window. Memory and independent file buffers are borrowed;
/// sparse windows own only their bounded fragments, never the address span.
pub(super) enum ReadChunk<'a> {
    Bytes { start: u64, bytes: &'a [u8] },
    Fragments(Vec<Fragment>),
}
struct CancelOnly<'a>(&'a mut dyn Control);
impl Control for CancelOnly<'_> {
    fn cancelled(&mut self) -> bool {
        self.0.cancelled()
    }
}
impl SearchSource {
    pub(super) fn starts(&self) -> &[crate::StartRecord] {
        match &self.data {
            Data::Sparse(s) => s.starts().records(),
            Data::Edited(s) => s.starts().records(),
            _ => &[],
        }
    }

    pub(super) fn file_info(&self) -> Option<&SourceInfo> {
        if let Data::File(info) = &self.data {
            Some(info)
        } else {
            None
        }
    }

    pub(super) fn sparse(&self) -> bool {
        matches!(self.data, Data::Sparse(_) | Data::Edited(_))
    }

    pub(super) fn skip_gap(&self, range: ByteRange, reverse: bool) -> Option<ByteRange> {
        match &self.data {
            Data::Sparse(index) => index.skip_gap(range, reverse),
            Data::Edited(index) => index.skip_gap(range, reverse),
            _ => Some(range),
        }
    }

    /// Read-only structural interval at an in-bounds address; no file read,
    /// allocation, cache change, or inference about the contained byte values.
    pub(super) fn coverage_at(&self, at: u64) -> (ByteRange, bool) {
        match &self.data {
            Data::Sparse(s) => s.coverage_at(at),
            Data::Edited(s) => s.coverage_at(at),
            _ => (self.bounds, true),
        }
    }

    pub(super) fn read_chunk<'a>(
        &'a self,
        chunk: ByteRange,
        file: Option<&mut std::fs::File>,
        buffer: &'a mut [u8],
        c: &mut dyn Control,
    ) -> Result<ReadChunk<'a>, Error> {
        chunk.within(self.bounds)?;
        let start = chunk.start();
        let len = usize::try_from(chunk.len()).map_err(|_| Error::Overflow)?;
        match &self.data {
            Data::Memory(data) => Ok(ReadChunk::Bytes {
                start,
                bytes: &data[usize::try_from(start).map_err(|_| Error::Overflow)?
                    ..usize::try_from(chunk.end()).map_err(|_| Error::Overflow)?],
            }),
            Data::File(info) => {
                let f = file.expect("independent handle");
                info.verify(f)?;
                #[cfg(test)]
                let mut reader = test_reads::Reader::new(f, info);
                #[cfg(test)]
                let f = &mut reader;
                f.seek(SeekFrom::Start(start))
                    .map_err(|e| Error::io("seek sequential", e))?;
                let bytes = &mut buffer[..len];
                binary::fill(f, bytes, c)?;
                Ok(ReadChunk::Bytes { start, bytes })
            }
            Data::Sparse(s) => Ok(ReadChunk::Fragments(s.read(chunk, &mut CancelOnly(c))?)),
            Data::Edited(s) => Ok(ReadChunk::Fragments(s.read(chunk, &mut CancelOnly(c))?)),
        }
    }

    /// Read bounded, exact units from the same verified snapshot. A missing
    /// unit stays absent instead of being padded with zeros.
    pub fn read_small_units(
        &self,
        ranges: &[ByteRange],
        c: &mut dyn Control,
    ) -> Result<Vec<Option<Vec<u8>>>, SearchFailure> {
        self.verified_scan(c, |mut file, c| {
            if ranges.len() > 8192 || ranges.iter().any(|r| r.len() > 4) {
                return Err(Error::InvalidRange);
            }
            let mut values = Vec::with_capacity(ranges.len());
            let mut buffer = [0; 4];
            for range in ranges {
                check_cancel(c)?;
                let value = if range.within(self.bounds).is_err() {
                    None
                } else {
                    match self.read_chunk(*range, file.as_deref_mut(), &mut buffer, c)? {
                        ReadChunk::Bytes { bytes, .. } => Some(bytes.to_vec()),
                        ReadChunk::Fragments(_) => None,
                    }
                };
                values.push(value);
            }
            Ok(values)
        })
    }

    pub fn search(
        &self,
        range: ByteRange,
        text: &str,
        request: SearchRequest,
        c: &mut dyn Control,
    ) -> Result<SearchResult, SearchFailure> {
        self.verified_scan(c, |file, c| {
            self.scan(range, text, request, file, c, PAGE_SIZE)
        })
    }

    pub(super) fn verified_scan<T>(
        &self,
        c: &mut dyn Control,
        scan: impl FnOnce(Option<&mut std::fs::File>, &mut dyn Control) -> Result<T, Error>,
    ) -> Result<T, SearchFailure> {
        let mut file = if let Data::File(info) = &self.data {
            progress(c, Stage::VerifySource, 0, None);
            Some(info.scan_file().map_err(|error| SearchFailure {
                error,
                verification: None,
            })?)
        } else {
            None
        };
        let result = scan(file.as_mut(), c);
        // A failed identity check already terminates the scan. Repeating it
        // would publish the same invalidation as a second failure.
        if let Err(error @ (Error::SourceChanged | Error::SourceCheck(_))) = result {
            return Err(SearchFailure {
                error,
                verification: None,
            });
        }
        if file.is_some() {
            progress(c, Stage::VerifySource, 1, Some(1));
        }
        let cancelled = c.cancelled();
        // Last check follows even the cancellation callback and early matches.
        let verification = match (&self.data, file) {
            (Data::File(info), Some(f)) => info.verify(&f).err(),
            _ => None,
        };
        match result {
            Err(error) if !matches!(error, Error::Cancelled) => Err(SearchFailure {
                error,
                verification,
            }),
            _ if verification.is_some() => Err(SearchFailure {
                error: verification.unwrap(),
                verification: None,
            }),
            _ if cancelled => Err(SearchFailure {
                error: Error::Cancelled,
                verification: None,
            }),
            other => other.map_err(|error| SearchFailure {
                error,
                verification: None,
            }),
        }
    }

    fn scan(
        &self,
        mut range: ByteRange,
        text: &str,
        request: SearchRequest,
        mut file: Option<&mut std::fs::File>,
        c: &mut dyn Control,
        block: u64,
    ) -> Result<SearchResult, Error> {
        range.within(self.bounds)?;
        let mut pattern = history::parse_bytes(text, EDIT_LIMIT, c)?;
        let n = pattern.len() as u64;
        let (reverse, start, limit) = match request {
            SearchRequest::All => (false, range.start, SEARCH_PAGE),
            SearchRequest::Next(a) => (false, a, 1),
            SearchRequest::Previous(a) => (true, a, 1),
            SearchRequest::Page {
                start,
                reverse,
                limit,
            } if (1..=SEARCH_PAGE).contains(&limit) => (reverse, start, limit),
            _ => return Err(Error::InvalidRange),
        };
        let mut out = SearchResult {
            starts: Vec::new(),
            total: (request == SearchRequest::All).then_some(0),
            length: n,
            scanned: 0,
        };
        if range.len() < n
            || (reverse && start < range.start)
            || (!reverse && start > range.end - n)
        {
            return Ok(out);
        }
        if reverse {
            range.end = start.min(range.end - n) + n;
            for i in 0..pattern.len() / 2 {
                if i % 65536 == 0 {
                    check_cancel(c)?
                }
                pattern.swap(i, n as usize - i - 1);
            }
        } else {
            range.start = range.start.max(start)
        }
        progress(c, Stage::PrepareSearch, 0, Some(n));
        check_cancel(c)?;
        let mut budget = Budget::new(HEX_WORK_BUDGET);
        Budget::new(RESULT_BUDGET).reserve(&mut out.starts, limit)?;
        let mut matcher = Matcher::new(&pattern, &mut budget, c)?;
        let sparse = self.sparse();
        let total = (!sparse).then_some(range.len());
        let size = if sparse {
            block.min(64 * 1024)
        } else {
            block.min(MAX_READ_BYTES)
        };
        let mut buffer = Vec::new();
        if file.is_some() {
            Budget::new(RESULT_BUDGET).reserve(&mut buffer, size as usize)?;
            buffer.resize(size as usize, 0);
        }
        progress(c, Stage::Search, 0, total);
        while !range.is_empty() {
            check_cancel(c)?;
            let Some(remaining) = self.skip_gap(range, reverse) else {
                break;
            };
            range = remaining;
            if range.is_empty() {
                break;
            }
            let len = size.min(range.len());
            let a = if reverse {
                range.end -= len;
                range.end
            } else {
                range.start += len;
                range.start - len
            };
            let chunk = ByteRange::from_len(a, len)?;
            let mut feed = |base: u64, bytes: &[u8], c: &mut dyn Control| {
                let stopped = matcher.feed(base, bytes, reverse, limit, &mut out, c)?;

                Ok::<_, Error>(stopped)
            };
            let stop = match self.read_chunk(chunk, file.as_deref_mut(), &mut buffer, c)? {
                ReadChunk::Bytes { start, bytes } => feed(start, bytes, c)?,
                ReadChunk::Fragments(mut fragments) => {
                    if reverse {
                        fragments.reverse()
                    }
                    let mut done = false;
                    for fragment in fragments {
                        if let Fragment::Data { start, bytes } = fragment
                            && feed(start, &bytes, c)?
                        {
                            done = true;
                            break;
                        }
                    }
                    done
                }
            };
            progress(c, Stage::Search, out.scanned, total);
            if stop {
                break;
            }
        }
        if reverse {
            out.starts.reverse()
        }
        Ok(out)
    }
}

// Address continuity, rather than chunk boundaries, determines when a partial
// match must be discarded. Reversing both streams preserves candidate starts.
pub(super) struct Matcher<'a> {
    pattern: &'a [u8],
    prefix: Vec<u32>,
    matched: usize,
    edge: Option<u64>,
}
impl<'a> Matcher<'a> {
    pub(super) fn new(
        pattern: &'a [u8],
        budget: &mut Budget,
        c: &mut dyn Control,
    ) -> Result<Self, Error> {
        let mut prefix = Vec::new();
        budget.reserve(&mut prefix, pattern.len())?;
        prefix.push(0u32);
        let mut k = 0;
        for i in 1..pattern.len() {
            if i % 65536 == 0 {
                progress(
                    c,
                    Stage::PrepareSearch,
                    i as u64,
                    Some(pattern.len() as u64),
                );
                check_cancel(c)?
            }
            while k > 0 && pattern[k] != pattern[i] {
                k = prefix[k - 1] as usize
            }
            if pattern[k] == pattern[i] {
                k += 1
            }
            prefix.push(k as u32);
        }
        Ok(Self {
            pattern,
            prefix,
            matched: 0,
            edge: None,
        })
    }
    fn feed(
        &mut self,
        base: u64,
        bytes: &[u8],
        reverse: bool,
        limit: usize,
        out: &mut SearchResult,
        c: &mut dyn Control,
    ) -> Result<bool, Error> {
        let total = &mut out.total;
        let starts = &mut out.starts;
        self.feed_hits(base, bytes, reverse, &mut out.scanned, c, |at| {
            if let Some(count) = total {
                *count = count.checked_add(1).ok_or(Error::Overflow)?;
            }
            if starts.len() < limit {
                starts.push(at);
            }
            Ok(total.is_none() && starts.len() == limit)
        })
    }

    pub(super) fn feed_hits(
        &mut self,
        base: u64,
        bytes: &[u8],
        reverse: bool,
        scanned: &mut u64,
        c: &mut dyn Control,
        mut hit: impl FnMut(u64) -> Result<bool, Error>,
    ) -> Result<bool, Error> {
        let end = base
            .checked_add(bytes.len() as u64)
            .ok_or(Error::Overflow)?;
        if self.edge != Some(if reverse { end } else { base }) {
            self.matched = 0
        }
        self.edge = Some(if reverse { base } else { end });
        for i in 0..bytes.len() {
            if (*scanned).is_multiple_of(65536) {
                check_cancel(c)?
            }
            let j = if reverse { bytes.len() - 1 - i } else { i };
            let b = bytes[j];
            while self.matched > 0 && self.pattern[self.matched] != b {
                self.matched = self.prefix[self.matched - 1] as usize
            }
            if self.pattern[self.matched] == b {
                self.matched += 1
            }
            *scanned = scanned.checked_add(1).ok_or(Error::Overflow)?;
            if self.matched == self.pattern.len() {
                let at = base + j as u64;
                if hit(if reverse {
                    at
                } else {
                    at + 1 - self.pattern.len() as u64
                })? {
                    return Ok(true);
                }
                self.matched = self.prefix[self.matched - 1] as usize;
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    use SearchRequest::*;

    #[test]
    fn small_unit_reads_are_exact_bounded_and_verified() {
        let tmp = Temp::new();
        let path = tmp.write("units.bin", [0x10, 0x20, 0x30, 0x40, 0x50]);
        let d = Document::open_limited(
            &path,
            OpenOptions::default(),
            &mut NoControl,
            Limits {
                edit: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let source = d.search_source();
        let units = [
            ByteRange::from_len(1, 2).unwrap(),
            ByteRange::from_len(4, 2).unwrap(),
            ByteRange::from_len(0, 1).unwrap(),
        ];
        assert_eq!(
            source.read_small_units(&units, &mut NoControl).unwrap(),
            vec![Some(vec![0x20, 0x30]), None, Some(vec![0x10])]
        );
        assert!(matches!(
            source
                .read_small_units(&[ByteRange::from_len(0, 5).unwrap()], &mut NoControl)
                .unwrap_err()
                .error,
            Error::InvalidRange
        ));
        struct Cancel;
        impl Control for Cancel {
            fn cancelled(&mut self) -> bool {
                true
            }
        }
        assert!(matches!(
            source
                .read_small_units(&units, &mut Cancel)
                .unwrap_err()
                .error,
            Error::Cancelled
        ));
        std::fs::write(path, [0x10]).unwrap();
        assert!(matches!(
            source
                .read_small_units(&units, &mut NoControl)
                .unwrap_err()
                .error,
            Error::SourceChanged | Error::SourceCheck(_)
        ));
    }

    #[test]
    fn search_sparse_records_edits_gaps_and_high_end() {
        use crate::test_support::hex_record;
        let tmp = Temp::new();
        for read_only in [false, true] {
            for mid in [None, Some(0xff), Some(0x55)] {
                let mut data = hex_record(16, 0, &[0xaa]);
                if let Some(b) = mid {
                    data += &hex_record(17, 0, &[b])
                }
                data += &hex_record(18, 0, &[0xaa]);
                data += &hex_record(0, 4, &[0xff, 0xff]);
                data += &hex_record(0xffff, 0, &[0xff]);
                data += &hex_record(0, 1, &[]);
                let mut doc = Document::open(
                    tmp.write("gaps.hex", data),
                    OpenOptions {
                        read_only,
                        ..Default::default()
                    },
                )
                .unwrap();
                let source = doc.search_source();
                for q in [All, Next(0), Previous(u64::MAX)] {
                    for (text, expected) in [
                        ("AA AA", false),
                        ("AA 55 AA", mid == Some(0x55)),
                        ("AA FF AA", mid == Some(0xff)),
                    ] {
                        let result = source
                            .scan(doc.bounds(), text, q, None, &mut NoControl, 1)
                            .unwrap();
                        assert_eq!(result.starts, if expected { vec![16] } else { vec![] });
                    }
                }
                assert_eq!(
                    source
                        .search(doc.bounds(), "FF", Previous(u64::MAX), &mut NoControl)
                        .unwrap()
                        .starts,
                    [0xffffffff]
                );
                assert_eq!(
                    source
                        .search(
                            ByteRange::new(19, 0xffffffff).unwrap(),
                            "00",
                            All,
                            &mut NoControl
                        )
                        .unwrap()
                        .scanned,
                    0
                );
                drop(source);
                if !read_only {
                    let id = doc.id();
                    let version = doc.version();
                    History::default()
                        .overwrite(&mut doc, id, version, 17, 0x33, 0)
                        .unwrap();
                    assert_eq!(
                        doc.search_source()
                            .search(doc.bounds(), "AA33AA", All, &mut NoControl)
                            .unwrap()
                            .starts,
                        [16]
                    );
                }
            }
        }
    }
    #[test]
    fn search_cancellable_stages_and_large_counts() {
        struct Stop(Stage, bool);
        impl Control for Stop {
            fn progress(&mut self, p: Progress) {
                self.1 |= p.stage == self.0 && p.processed > 0
            }
            fn cancelled(&mut self) -> bool {
                self.1
            }
        }
        let s = Document::new_bin(150000, &[0xaa]).unwrap().search_source();
        for stage in [
            Stage::ValidateHexText,
            Stage::DecodeHexText,
            Stage::PrepareSearch,
            Stage::Search,
        ] {
            let result = s
                .search(s.bounds, &"aa".repeat(70000), All, &mut Stop(stage, false))
                .unwrap_err();
            assert!(matches!(result.error, Error::Cancelled));
        }
        let mut out = SearchResult {
            starts: vec![],
            total: Some(u32::MAX as u64),
            length: 1,
            scanned: 0,
        };
        let mut matcher = Matcher::new(&[1], &mut Budget::new(1024), &mut NoControl).unwrap();
        matcher
            .feed(u64::MAX - 1, &[1], false, 1, &mut out, &mut NoControl)
            .unwrap();
        assert_eq!(out.total, Some(1 << 32));
        assert_eq!(out.starts, [u64::MAX - 1]);
        assert!(matches!(
            matcher.feed(u64::MAX, &[1], false, 1, &mut out, &mut NoControl),
            Err(Error::Overflow)
        ));
    }
    #[test]
    fn search_direction_overlap_and_exact_bounds() {
        for (bytes, text, needle) in [
            (
                &[0, 0xaa, 0xbb, 0xcc][..],
                "aaBB\tCc",
                &[0xaa, 0xbb, 0xcc][..],
            ),
            (&[0xaa; 5], "AA\nAA", &[0xaa; 2]),
            (
                &[0xaa, 0x55, 0xaa, 0x55, 0xaa],
                "aa55Aa",
                &[0xaa, 0x55, 0xaa],
            ),
            (
                &[0, 0, 0, 1, 2, 3, 4, 5, 6],
                "010203040506",
                &[1, 2, 3, 4, 5, 6],
            ),
            (&[0xaa], "AA", &[0xaa]),
        ] {
            let source = Document::new_bin(bytes.len() as u64, bytes)
                .unwrap()
                .search_source();
            for a in 0..=bytes.len() {
                for b in a..=bytes.len() {
                    let r = ByteRange::new(a as u64, b as u64).unwrap();
                    let expected: Vec<_> = bytes[a..b]
                        .windows(needle.len())
                        .enumerate()
                        .filter(|(_, v)| *v == needle)
                        .map(|(i, _)| (i + a) as u64)
                        .collect();
                    for block in [1, 4, 6] {
                        let scan = |q| {
                            source
                                .scan(r, text, q, None, &mut NoControl, block)
                                .unwrap()
                                .starts
                        };
                        assert_eq!(scan(All), expected);
                        for p in 0..=bytes.len() as u64 {
                            assert_eq!(scan(Next(p)).first(), expected.iter().find(|&&x| x >= p));
                            assert_eq!(
                                scan(Previous(p)).first(),
                                expected.iter().rfind(|&&x| x <= p)
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn search_input_and_paging() {
        let s = Document::new_bin(516, &[0xaa]).unwrap().search_source();
        for bad in ["", " ", "0", "F F", "AA B", "0xFF", "ＡＡ", "AA??", "GG"] {
            assert!(matches!(
                s.search(s.bounds, bad, All, &mut NoControl)
                    .unwrap_err()
                    .error,
                Error::InvalidPattern
            ));
        }
        for count in [127, 128, 129, 515] {
            let run = |q| {
                s.search(
                    ByteRange::new(0, count + 1).unwrap(),
                    " AA aa ",
                    q,
                    &mut NoControl,
                )
                .unwrap()
            };
            let first = run(All);
            assert_eq!(first.total, Some(count));
            assert_eq!(first.starts.len(), SEARCH_PAGE.min(count as usize));
            let last = run(Page {
                start: u64::MAX,
                reverse: true,
                limit: SEARCH_PAGE,
            });
            assert_eq!(last.starts.last(), Some(&(count - 1)));
            if count > 128 {
                assert_eq!(
                    run(Page {
                        start: 128,
                        reverse: false,
                        limit: SEARCH_PAGE
                    })
                    .starts[0],
                    128
                );
                assert_eq!(
                    run(Page {
                        start: 127,
                        reverse: true,
                        limit: SEARCH_PAGE
                    })
                    .starts,
                    first.starts
                );
            }
        }
        assert!(matches!(
            history::parse_bytes("AAAA", 1, &mut NoControl),
            Err(Error::ResourceLimit {
                requested: 2,
                limit: 1
            })
        ));
        assert!(matches!(
            Matcher::new(&[1, 2], &mut Budget::new(7), &mut NoControl),
            Err(Error::ResourceLimit { .. })
        ));
    }
    #[test]
    fn search_paged_final_check_beats_cancel() {
        let tmp = Temp::new();
        let path = tmp.write("test.bin", [1, 2, 3]);
        let d = Document::open_limited(
            &path,
            OpenOptions::default(),
            &mut NoControl,
            Limits {
                edit: 1,
                ..Default::default()
            },
        )
        .unwrap();
        struct Truncate<'a>(&'a Path);
        impl Control for Truncate<'_> {
            fn progress(&mut self, p: Progress) {
                if p.stage == Stage::Search && p.processed == 0 {
                    std::fs::write(self.0, [1]).unwrap();
                }
            }
        }
        let failure = d
            .search_source()
            .search(d.bounds(), "01", All, &mut Truncate(&path))
            .unwrap_err();
        assert!(matches!(failure.error, Error::SourceChanged));
        assert!(failure.verification.is_none());
        let path = tmp.write("late.bin", [1, 2, 3]);
        let d = Document::open_limited(
            &path,
            OpenOptions::default(),
            &mut NoControl,
            Limits {
                edit: 1,
                ..Default::default()
            },
        )
        .unwrap();
        struct Replace<'a>(&'a Path, bool);
        impl Control for Replace<'_> {
            fn progress(&mut self, p: Progress) {
                if p.stage == Stage::VerifySource && p.processed == 1 {
                    std::fs::write(self.0, [1]).unwrap();
                    self.1 = true;
                }
            }
            fn cancelled(&mut self) -> bool {
                self.1
            }
        }
        let e = d
            .search_source()
            .search(d.bounds(), "01", Next(0), &mut Replace(&path, false))
            .unwrap_err();
        assert!(matches!(e.error, Error::SourceChanged));
    }
}

#[cfg(test)]
pub(super) mod test_reads {
    use super::*;
    use std::{
        cell::RefCell,
        io::{Read, Seek},
        path::PathBuf,
    };
    #[derive(Clone, Debug)]
    pub enum Fault {
        Seek,
        Read,
        Eof,
        InterruptOnce,
        InterruptAlways,
        Short(usize),
    }
    pub struct State {
        pub path: PathBuf,
        pub at: u64,
        pub fault: Option<Fault>,
        pub changes: Vec<(u64, u8)>,
        pub reads: Vec<(PathBuf, u64, usize)>,
        pub fail_action: Option<Box<dyn FnOnce()>>,
    }
    thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }
    pub fn set(state: State) {
        STATE.with(|s| {
            *s.borrow_mut() = Some(state);
        });
    }
    pub fn take() -> State {
        STATE.with(|s| s.borrow_mut().take().unwrap())
    }
    pub struct Reader<'a> {
        file: &'a mut std::fs::File,
        path: &'a Path,
        position: u64,
    }
    impl<'a> Reader<'a> {
        pub fn new(file: &'a mut std::fs::File, info: &'a SourceInfo) -> Self {
            Self {
                file,
                path: info.path(),
                position: 0,
            }
        }
        fn err() -> io::Error {
            io::Error::other("injected comparison I/O error")
        }
    }
    impl Seek for Reader<'_> {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            let failed = STATE.with(|s| {
                s.borrow().as_ref().is_some_and(|s| {
                    s.path == self.path
                        && matches!(s.fault, Some(Fault::Seek))
                        && matches!(pos, SeekFrom::Start(at) if at >= s.at)
                })
            });
            if failed {
                return Err(Self::err());
            }
            self.position = self.file.seek(pos)?;
            Ok(self.position)
        }
    }
    impl Read for Reader<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let (fault, action) = STATE.with(|s| {
                let mut s = s.borrow_mut();
                let Some(s) = s
                    .as_mut()
                    .filter(|s| s.path == self.path && self.position >= s.at)
                else {
                    return (None, None);
                };
                let f = s.fault.clone();
                if matches!(f, Some(Fault::InterruptOnce)) {
                    s.fault = None;
                }
                (f, s.fail_action.take())
            });
            if let Some(action) = action {
                action();
            }
            let max = match fault {
                Some(Fault::Read) => return Err(Self::err()),
                Some(Fault::Eof) => return Ok(0),
                Some(Fault::InterruptOnce | Fault::InterruptAlways) => {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Some(Fault::Short(max)) => max.min(bytes.len()),
                _ => bytes.len(),
            };
            let n = self.file.read(&mut bytes[..max])?;
            STATE.with(|s| {
                if let Some(s) = s.borrow_mut().as_mut() {
                    s.reads.push((self.path.to_owned(), self.position, n));
                    if s.path == self.path {
                        for &(pos, value) in &s.changes {
                            if pos >= self.position && pos - self.position < n as u64 {
                                bytes[(pos - self.position) as usize] = value;
                            }
                        }
                    }
                }
            });
            self.position += n as u64;
            Ok(n)
        }
    }
}
