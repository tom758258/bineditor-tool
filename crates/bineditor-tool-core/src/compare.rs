//! Read-only comparison of two current documents. Results retain identity and
//! a bounded page, never document snapshots or independent file handles.
// Keep the primary and both verification errors inline. Boxing an error
// would require another infallible allocation when reporting allocation failure.
#![allow(clippy::result_large_err)]
use super::*;
use search::ReadChunk;
use std::{fs::File, sync::atomic::AtomicBool};

pub const COMPARISON_PAGE: usize = 200;
static NEXT_COMPARISON_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompareSide {
    A,
    B,
}
impl CompareSide {
    fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }
}
#[cfg(test)]
thread_local! {
    static TEST_BLOCK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}
const SIDES: [CompareSide; 2] = [CompareSide::A, CompareSide::B];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompareDirection {
    Next,
    Previous,
}

/// A single document's verified identity and checked coordinate mapping.
/// The original and aligned spans distinguish gaps from out-of-range bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompareSourceInfo {
    id: u64,
    version: u64,
    format: Format,
    bounds: ByteRange,
    aligned: ByteRange,
    defined: u64,
    base: u64,
}
impl CompareSourceInfo {
    pub fn id(self) -> u64 {
        self.id
    }
    pub fn version(self) -> u64 {
        self.version
    }
    pub fn format(self) -> Format {
        self.format
    }
    pub fn bounds(self) -> ByteRange {
        self.bounds
    }
    pub fn aligned_bounds(self) -> ByteRange {
        self.aligned
    }
    pub fn defined_bytes(self) -> u64 {
        self.defined
    }
    pub fn bin_base(self) -> u64 {
        self.base
    }
    pub fn to_aligned(self, address: u64) -> Option<u64> {
        (self.bounds.start <= address && address < self.bounds.end)
            .then(|| address.checked_add(self.base))
            .flatten()
    }
    pub fn to_original(self, address: u64) -> Option<u64> {
        (self.aligned.start <= address && address < self.aligned.end)
            .then(|| address.checked_sub(self.base))
            .flatten()
    }
}

/// A short-lived read source. Acquire immediately before execution; dropping
/// the source releases any editable snapshot, without changing the document.
pub struct CompareSource {
    info: CompareSourceInfo,
    data: SearchSource,
    invalid: bool,
}
impl CompareSource {
    pub fn info(&self) -> CompareSourceInfo {
        self.info
    }
    fn is_paged(&self) -> bool {
        self.data.file_info().is_some()
    }
}
impl Document {
    /// For Intel HEX, `bin_base` must be zero; its addresses are absolute.
    pub fn compare_source(&self, bin_base: u64) -> Result<CompareSource, Error> {
        if self.format == Format::IntelHex && bin_base != 0 {
            return Err(Error::InvalidRange);
        }
        let aligned = ByteRange::new(
            self.bounds
                .start
                .checked_add(bin_base)
                .ok_or(Error::Overflow)?,
            self.bounds
                .end
                .checked_add(bin_base)
                .ok_or(Error::Overflow)?,
        )?;
        Ok(CompareSource {
            info: CompareSourceInfo {
                id: self.id,
                version: self.version,
                format: self.format,
                bounds: self.bounds,
                aligned,
                defined: self.defined,
                base: bin_base,
            },
            data: self.search_source(),
            invalid: self.source_invalid(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompareFailureKind {
    InvalidRequest,
    Stale,
    Operation,
    Contradiction,
}
#[derive(Debug)]
pub struct CompareIssue {
    pub side: Option<CompareSide>,
    /// Original byte offset, when a read interval can be identified.
    pub address: Option<u64>,
    pub stage: Stage,
    pub error: Error,
}
#[derive(Debug)]
pub struct CompareFailure {
    pub kind: CompareFailureKind,
    pub primary: Option<CompareIssue>,
    /// Additional final verification failures, indexed by A and B.
    pub verification: [Option<Error>; 2],
    pub reopen: [bool; 2],
    /// The old comparison (if any) cannot be reused.
    pub discard: bool,
}
impl CompareFailure {
    fn new(kind: CompareFailureKind) -> Self {
        Self {
            kind,
            primary: None,
            verification: [None, None],
            reopen: [false; 2],
            discard: false,
        }
    }
    fn operation(
        error: Error,
        side: Option<CompareSide>,
        address: Option<u64>,
        stage: Stage,
    ) -> Self {
        let mut f = Self::new(CompareFailureKind::Operation);
        if let Some(s) = side
            && is_source_error(&error)
        {
            f.reopen[s.index()] = true;
            f.discard = true;
        }
        f.primary = Some(CompareIssue {
            side,
            address,
            stage,
            error,
        });
        f
    }
    fn cancelled() -> Self {
        Self::operation(Error::Cancelled, None, None, Stage::ReadRange)
    }
    fn contradiction(sources: &[CompareSource; 2]) -> Self {
        let mut f = Self::new(CompareFailureKind::Contradiction);
        f.discard = true;
        f.reopen = [sources[0].is_paged(), sources[1].is_paged()];
        f
    }
}
fn is_source_error(e: &Error) -> bool {
    matches!(e, Error::SourceChanged | Error::SourceCheck(_))
}
impl fmt::Display for CompareFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "comparison {:?}", self.kind)?;
        if let Some(p) = &self.primary {
            write!(f, ": {:?} {:?}: {}", p.side, p.stage, p.error)?;
        }
        for side in SIDES {
            if let Some(error) = &self.verification[side.index()] {
                write!(f, "; {side:?} verification: {error}")?;
            }
        }
        Ok(())
    }
}
impl std::error::Error for CompareFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.primary
            .as_ref()
            .map(|p| &p.error as &dyn std::error::Error)
    }
}

#[derive(Debug)]
pub struct ComparePage {
    round: u64,
    offset: u64,
    ranges: Vec<ByteRange>,
}
impl ComparePage {
    pub fn round(&self) -> u64 {
        self.round
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn ranges(&self) -> &[ByteRange] {
        &self.ranges
    }
}
#[derive(Debug)]
pub struct Comparison {
    round: u64,
    sources: [CompareSourceInfo; 2],
    total: u64,
    first: Option<ComparePage>,
    invalidated: AtomicBool,
}
impl Comparison {
    pub fn total(&self) -> u64 {
        self.total
    }
    pub fn first(&self) -> Option<&ComparePage> {
        self.first.as_ref()
    }
    pub fn sources(&self) -> [CompareSourceInfo; 2] {
        self.sources
    }
    pub fn round(&self) -> u64 {
        self.round
    }
    pub fn invalidated(&self) -> bool {
        self.invalidated.load(Ordering::Relaxed)
    }

    // Validate every supplied page before deriving a scan range, including
    // calls at either navigation edge. A malformed cursor is a caller/program
    // error, not evidence that either source changed.
    fn validate_page(
        &self,
        page: &ComparePage,
        first: &ComparePage,
        whole: ByteRange,
    ) -> Result<(), CompareFailure> {
        if page.round != self.round {
            return Err(CompareFailure::new(CompareFailureKind::Stale));
        }
        if page.offset >= self.total
            || !page.offset.is_multiple_of(COMPARISON_PAGE as u64)
            || page.ranges.len() as u64 != (self.total - page.offset).min(COMPARISON_PAGE as u64)
            || page.ranges.is_empty()
            || page
                .ranges
                .iter()
                .any(|r| r.start >= r.end || r.start < whole.start || r.end > whole.end)
            || page
                .ranges
                .windows(2)
                .any(|pair| pair[0].end >= pair[1].start)
            || if page.offset == 0 {
                page.ranges != first.ranges
            } else {
                first
                    .ranges
                    .last()
                    .is_none_or(|r| r.end >= page.ranges[0].start)
            }
        {
            return Err(CompareFailure::new(CompareFailureKind::InvalidRequest));
        }
        Ok(())
    }

    /// Reacquire both sources for every request; the page must belong to this
    /// exact result round, not merely the same pair of document versions.
    pub fn page(
        &self,
        a: CompareSource,
        b: CompareSource,
        current: &ComparePage,
        direction: CompareDirection,
        c: &mut dyn Control,
    ) -> Result<Option<ComparePage>, CompareFailure> {
        self.page_checked(a, b, current, direction, None, c)
    }

    /// If the caller retained the target page, supply it to also verify its
    /// exact ranges. The first page is always retained and checked internally.
    pub fn page_checked(
        &self,
        a: CompareSource,
        b: CompareSource,
        current: &ComparePage,
        direction: CompareDirection,
        known_target: Option<&ComparePage>,
        c: &mut dyn Control,
    ) -> Result<Option<ComparePage>, CompareFailure> {
        let sources = [a, b];
        if self.invalidated()
            || self.sources != [sources[0].info, sources[1].info]
            || current.round != self.round
            || known_target.is_some_and(|target| target.round != self.round)
        {
            return Err(CompareFailure::new(CompareFailureKind::Stale));
        }
        let invalid = || CompareFailure::new(CompareFailureKind::InvalidRequest);
        let whole = span(&sources);
        let first = self.first.as_ref().ok_or_else(invalid)?;
        if first.offset != 0 || first.round != self.round {
            return Err(invalid());
        }
        self.validate_page(first, first, whole)?;
        self.validate_page(current, first, whole)?;
        if let Some(target) = known_target {
            self.validate_page(target, first, whole)?;
        }
        let reverse = direction == CompareDirection::Previous;
        let offset = if reverse {
            current.offset.checked_sub(COMPARISON_PAGE as u64)
        } else {
            let next = current
                .offset
                .checked_add(COMPARISON_PAGE as u64)
                .ok_or_else(invalid)?;
            (next < self.total).then_some(next)
        };
        let Some(offset) = offset else {
            return if known_target.is_some() {
                Err(invalid())
            } else {
                Ok(None)
            };
        };
        if let Some(target) = known_target {
            let (earlier, later) = if reverse {
                (target, current)
            } else {
                (current, target)
            };
            if target.offset != offset
                || earlier.ranges.last().unwrap().end >= later.ranges[0].start
            {
                return Err(invalid());
            }
        }
        let boundary = if reverse {
            current.ranges[0].start
        } else {
            current.ranges.last().unwrap().end
        };
        let size = (self.total - offset).min(COMPARISON_PAGE as u64);
        let remaining = if reverse {
            current.offset
        } else {
            self.total - offset
        };
        let terminal = remaining == size;
        let range = if reverse {
            ByteRange::new(whole.start, boundary)
        } else {
            ByteRange::new(boundary, whole.end)
        }
        .map_err(|_| invalid())?;
        if range.is_empty() {
            return Err(invalid());
        }
        let scan = run(
            &sources,
            ScanRequest {
                range,
                reverse,
                expected: Some(PageExpected {
                    size,
                    remaining,
                    terminal,
                    boundary,
                    after_first: (offset != 0).then(|| first.ranges.last().unwrap().end),
                    known_ranges: if offset == 0 {
                        self.first.as_ref().map(|p| p.ranges.as_slice())
                    } else {
                        known_target.map(|p| p.ranges.as_slice())
                    },
                }),
            },
            c,
        );
        match scan {
            Ok(_) if self.invalidated() => Err(CompareFailure::new(CompareFailureKind::Stale)),
            Ok(scan) => Ok(Some(ComparePage {
                round: self.round,
                offset,
                ranges: scan.ranges,
            })),
            Err(failure) => {
                if failure.discard {
                    self.invalidated.store(true, Ordering::Relaxed);
                }
                Err(failure)
            }
        }
    }
}

/// Whether two cells differ. Missing values include both sparse gaps and
/// out-of-range addresses; a failed or pending read is not a cell value.
pub fn cells_differ(a: Option<u8>, b: Option<u8>) -> bool {
    a != b
}

pub fn compare(
    a: CompareSource,
    b: CompareSource,
    c: &mut dyn Control,
) -> Result<Comparison, CompareFailure> {
    let sources = [a, b];
    if sources[0].info.id == sources[1].info.id {
        return Err(CompareFailure::new(CompareFailureKind::InvalidRequest));
    }
    let count = sources[0]
        .info
        .defined
        .checked_add(sources[1].info.defined)
        .ok_or_else(|| CompareFailure::operation(Error::Overflow, None, None, Stage::ReadRange))?;
    let scan = run(
        &sources,
        ScanRequest {
            range: span(&sources),
            reverse: false,
            expected: None,
        },
        c,
    )?;
    debug_assert_eq!(scan.processed, count);
    let round = NEXT_COMPARISON_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        .map(|v| v + 1)
        .map_err(|_| CompareFailure::operation(Error::Overflow, None, None, Stage::ReadRange))?;
    let first = (!scan.ranges.is_empty()).then_some(ComparePage {
        round,
        offset: 0,
        ranges: scan.ranges,
    });
    Ok(Comparison {
        round,
        sources: [sources[0].info, sources[1].info],
        total: scan.count,
        first,
        invalidated: AtomicBool::new(false),
    })
}

fn span(sources: &[CompareSource; 2]) -> ByteRange {
    let a = sources[0].info.aligned;
    let b = sources[1].info.aligned;
    if a.is_empty() {
        return b;
    }
    if b.is_empty() {
        return a;
    }
    ByteRange {
        start: a.start.min(b.start),
        end: a.end.max(b.end),
    }
}
fn intersect(a: ByteRange, b: ByteRange) -> Option<ByteRange> {
    let start = a.start.max(b.start);
    let end = a.end.min(b.end);
    (start < end).then_some(ByteRange { start, end })
}
fn next_edge(s: &CompareSource, range: ByteRange, reverse: bool) -> Option<u64> {
    let r = intersect(range, s.info.aligned)?;
    let base = s.info.base;
    let r = s.data.skip_gap(
        ByteRange {
            start: r.start - base,
            end: r.end - base,
        },
        reverse,
    )?;
    (!r.is_empty()).then(|| base + if reverse { r.end } else { r.start })
}
struct PageExpected<'a> {
    size: u64,
    remaining: u64,
    terminal: bool,
    boundary: u64,
    after_first: Option<u64>,
    known_ranges: Option<&'a [ByteRange]>,
}
struct ScanRequest<'a> {
    range: ByteRange,
    reverse: bool,
    expected: Option<PageExpected<'a>>,
}
struct Scan {
    ranges: Vec<ByteRange>,
    count: u64,
    processed: u64,
    pending: Option<ByteRange>,
    reverse: bool,
    limit: usize,
}
impl Scan {
    fn finish_run(&mut self) -> Result<(), Error> {
        if let Some(r) = self.pending.take() {
            self.count = self.count.checked_add(1).ok_or(Error::Overflow)?;
            if self.ranges.len() < self.limit {
                self.ranges.push(r);
            }
        }
        Ok(())
    }
    fn different(&mut self, range: ByteRange) -> Result<(), Error> {
        if let Some(r) = self.pending.as_mut() {
            if self.reverse && range.end == r.start {
                r.start = range.start;
                return Ok(());
            }
            if !self.reverse && r.end == range.start {
                r.end = range.end;
                return Ok(());
            }
            self.finish_run()?;
        }
        self.pending = Some(range);
        Ok(())
    }
    fn processed(&mut self, n: u64) -> Result<(), Error> {
        self.processed = self.processed.checked_add(n).ok_or(Error::Overflow)?;
        Ok(())
    }
}

// The same run collector consumes the aligned intervals in either direction.
// Each slice is bounded by the read window; gaps never become synthetic FF.
struct Segment<'a> {
    start: u64,
    bytes: &'a [u8],
}
impl Segment<'_> {
    fn end(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }
}
struct Segments<'a> {
    single: Option<Segment<'a>>,
    fragments: std::slice::Iter<'a, Fragment>,
    base: u64,
    reverse: bool,
}
impl<'a> Segments<'a> {
    fn new(chunk: &'a Option<ReadChunk<'_>>, base: u64, reverse: bool) -> Self {
        let (single, fragments) = match chunk {
            Some(ReadChunk::Bytes { start, bytes }) => (
                Some(Segment {
                    start: start + base,
                    bytes,
                }),
                [].iter(),
            ),
            Some(ReadChunk::Fragments(f)) => (None, f.iter()),
            None => (None, [].iter()),
        };
        Self {
            single,
            fragments,
            base,
            reverse,
        }
    }
    fn next(&mut self) -> Option<Segment<'a>> {
        if let Some(s) = self.single.take() {
            return Some(s);
        }
        loop {
            let f = if self.reverse {
                self.fragments.next_back()
            } else {
                self.fragments.next()
            }?;
            if let Fragment::Data { start, bytes } = f {
                return Some(Segment {
                    start: start + self.base,
                    bytes,
                });
            }
        }
    }
}
fn consume(segment: &mut Option<Segment<'_>>, start: u64, end: u64, reverse: bool) {
    if let Some(s) = segment {
        if reverse {
            let kept = (start - s.start) as usize;
            s.bytes = &s.bytes[..kept];
        } else {
            s.bytes = &s.bytes[(end - s.start) as usize..];
            s.start = end;
        }
        if s.bytes.is_empty() {
            *segment = None;
        }
    }
}
fn compare_window(
    scan: &mut Scan,
    a: &Option<ReadChunk<'_>>,
    b: &Option<ReadChunk<'_>>,
    sources: &[CompareSource; 2],
    c: &mut dyn Control,
) -> Result<(), Error> {
    let reverse = scan.reverse;
    let mut ai = Segments::new(a, sources[0].info.base, reverse);
    let mut bi = Segments::new(b, sources[1].info.base, reverse);
    let mut a = ai.next();
    let mut b = bi.next();
    loop {
        check_cancel(c)?;
        let (start, end, has_a, has_b) = match (&a, &b) {
            (None, None) => break,
            (Some(s), None) => (s.start, s.end(), true, false),
            (None, Some(s)) => (s.start, s.end(), false, true),
            (Some(a), Some(b)) => {
                if reverse {
                    let edge = a.end().max(b.end());
                    let ha = a.end() == edge;
                    let hb = b.end() == edge;
                    let start = if ha && hb {
                        a.start.max(b.start)
                    } else if ha {
                        a.start.max(b.end())
                    } else {
                        b.start.max(a.end())
                    };
                    (start, edge, ha, hb)
                } else {
                    let edge = a.start.min(b.start);
                    let ha = a.start == edge;
                    let hb = b.start == edge;
                    let end = if ha && hb {
                        a.end().min(b.end())
                    } else if ha {
                        a.end().min(b.start)
                    } else {
                        b.end().min(a.start)
                    };
                    (edge, end, ha, hb)
                }
            }
        };
        debug_assert!(start < end);
        let range = ByteRange { start, end };
        if has_a && has_b {
            let a = a.as_ref().unwrap();
            let b = b.as_ref().unwrap();
            let aa = &a.bytes[(start - a.start) as usize..(end - a.start) as usize];
            let bb = &b.bytes[(start - b.start) as usize..(end - b.start) as usize];
            // Equal chunks need only a bounded slice comparison, not a
            // per-byte callback. Differing chunks retain exact run boundaries.
            if aa == bb {
                scan.finish_run()?;
            } else {
                for i in 0..aa.len() {
                    if i.is_multiple_of(65536) {
                        check_cancel(c)?;
                    }
                    let j = if reverse { aa.len() - 1 - i } else { i };
                    let at = start + j as u64;
                    if cells_differ(Some(aa[j]), Some(bb[j])) {
                        scan.different(ByteRange {
                            start: at,
                            end: at + 1,
                        })?;
                    } else {
                        scan.finish_run()?;
                    }
                }
            }
        } else {
            scan.different(range)?;
        }
        scan.processed(range.len() * (u64::from(has_a) + u64::from(has_b)))?;
        if has_a {
            consume(&mut a, start, end, reverse);
            if a.is_none() {
                a = ai.next();
            }
        }
        if has_b {
            consume(&mut b, start, end, reverse);
            if b.is_none() {
                b = bi.next();
            }
        }
    }
    Ok(())
}
fn read_aligned<'a>(
    source: &'a CompareSource,
    range: ByteRange,
    file: Option<&mut File>,
    buffer: &'a mut [u8],
    c: &mut dyn Control,
    side: CompareSide,
) -> Result<Option<ReadChunk<'a>>, CompareFailure> {
    let Some(r) = intersect(range, source.info.aligned) else {
        return Ok(None);
    };
    let r = ByteRange {
        start: r.start - source.info.base,
        end: r.end - source.info.base,
    };
    source
        .data
        .read_chunk(r, file, buffer, c)
        .map(Some)
        .map_err(|e| CompareFailure::operation(e, Some(side), Some(r.start), Stage::ReadRange))
}

fn scan(
    sources: &[CompareSource; 2],
    files: &mut [Option<File>; 2],
    request: &ScanRequest<'_>,
    c: &mut dyn Control,
) -> Result<Scan, CompareFailure> {
    let op = |e| CompareFailure::operation(e, None, None, Stage::ReadRange);
    let block = if sources.iter().any(|s| s.data.sparse()) {
        64 * 1024
    } else {
        PAGE_SIZE
    };
    #[cfg(test)]
    let block = TEST_BLOCK.with(|v| v.get().unwrap_or(block).min(block));
    let mut buffers = [Vec::new(), Vec::new()];
    let mut budget = Budget::new(RESULT_BUDGET);
    let mut scan = Scan {
        ranges: Vec::new(),
        count: 0,
        processed: 0,
        pending: None,
        reverse: request.reverse,
        limit: request
            .expected
            .as_ref()
            .map_or(COMPARISON_PAGE, |p| p.size as usize),
    };
    check_cancel(c).map_err(op)?;
    budget.reserve(&mut scan.ranges, scan.limit).map_err(op)?;
    for (i, buf) in buffers.iter_mut().enumerate() {
        if files[i].is_some() {
            check_cancel(c).map_err(op)?;
            budget.reserve(buf, block as usize).map_err(op)?;
            buf.resize(block as usize, 0);
        }
    }
    let total = if request.expected.is_none() {
        Some(sources[0].info.defined + sources[1].info.defined)
    } else {
        None
    };
    progress(c, Stage::ReadRange, 0, total);
    let mut remaining = request.range;
    let mut reached_edge = false;
    loop {
        check_cancel(c).map_err(op)?;
        if remaining.is_empty() {
            reached_edge = true;
            break;
        }
        let edges = sources
            .iter()
            .filter_map(|s| next_edge(s, remaining, request.reverse));
        let edge = if request.reverse {
            edges.max()
        } else {
            edges.min()
        };
        let Some(edge) = edge else {
            reached_edge = true;
            break;
        };
        // Skipping shared empty space itself ends a pending difference run.
        if request.reverse {
            if edge != remaining.end {
                scan.finish_run().map_err(op)?;
            }
            remaining.end = edge;
        } else {
            if edge != remaining.start {
                scan.finish_run().map_err(op)?;
            }
            remaining.start = edge;
        }
        check_cancel(c).map_err(op)?;
        let len = remaining.len().min(block);
        let chunk = if request.reverse {
            let r = ByteRange {
                start: remaining.end - len,
                end: remaining.end,
            };
            remaining.end -= len;
            r
        } else {
            let r = ByteRange {
                start: remaining.start,
                end: remaining.start + len,
            };
            remaining.start += len;
            r
        };
        let [fa, fb] = files;
        let [ba, bb] = &mut buffers;
        let a = read_aligned(&sources[0], chunk, fa.as_mut(), ba, c, CompareSide::A)?;
        check_cancel(c).map_err(op)?;
        let b = read_aligned(&sources[1], chunk, fb.as_mut(), bb, c, CompareSide::B)?;
        compare_window(&mut scan, &a, &b, sources, c).map_err(op)?;
        progress(c, Stage::ReadRange, scan.processed, total);
        check_cancel(c).map_err(op)?;
        if let Some(p) = &request.expected
            && !p.terminal
            && scan.count >= p.size
        {
            // A whole bounded window has been consumed, possibly ending in
            // gaps. If the actual boundary is already known, count to it.
            if remaining.is_empty()
                || !sources
                    .iter()
                    .any(|s| next_edge(s, remaining, request.reverse).is_some())
            {
                reached_edge = true;
            }
            break;
        }
    }
    if reached_edge {
        scan.finish_run().map_err(op)?;
    }
    if request.reverse {
        scan.ranges.reverse();
    }
    if let Some(p) = &request.expected {
        let adjacent = if request.reverse {
            scan.ranges.last().is_some_and(|r| r.end >= p.boundary)
        } else {
            scan.ranges.first().is_some_and(|r| r.start <= p.boundary)
        };
        if scan.ranges.len() as u64 != p.size
            || adjacent
            || p.after_first
                .is_some_and(|end| scan.ranges.first().is_some_and(|r| r.start <= end))
            || scan.count > p.remaining
            || (reached_edge && scan.count != p.remaining)
            || p.known_ranges.is_some_and(|r| r != scan.ranges)
        {
            // Flag as contradiction only after a successful logical scan. The
            // common finalizer can narrow this to actually invalid sources.
            return Err(CompareFailure::contradiction(sources));
        }
    } else if scan.processed != total.unwrap() {
        // A scan implementation defect is not evidence of external changes.
        return Err(CompareFailure::operation(
            Error::InvalidRange,
            None,
            None,
            Stage::ReadRange,
        ));
    }
    Ok(scan)
}

fn run(
    sources: &[CompareSource; 2],
    request: ScanRequest<'_>,
    c: &mut dyn Control,
) -> Result<Scan, CompareFailure> {
    if c.cancelled() {
        return Err(CompareFailure::cancelled());
    }
    let mut files = [None, None];
    let mut result = Ok(());
    let has_paged = sources.iter().any(CompareSource::is_paged);
    if has_paged {
        progress(c, Stage::VerifySource, 0, Some(1));
    }
    for side in SIDES {
        if c.cancelled() {
            result = Err(CompareFailure::cancelled());
            break;
        }
        let i = side.index();
        let s = &sources[i];
        if let Some(info) = s.data.file_info() {
            let opened = if s.invalid {
                Err(Error::SourceChanged)
            } else {
                info.scan_file()
            };
            match opened {
                Ok(file) => files[i] = Some(file),
                Err(e) => {
                    result = Err(CompareFailure::operation(
                        e,
                        Some(side),
                        None,
                        Stage::VerifySource,
                    ));
                    break;
                }
            }
        }
    }
    let mut result = result.and_then(|()| scan(sources, &mut files, &request, c));
    if has_paged {
        progress(c, Stage::VerifySource, 1, Some(1));
    }
    let cancelled = c.cancelled();
    // No more caller callbacks after this point. The two file checks are
    // independent, including an unopened side after an early error.
    let mut verification = [None, None];
    let mut confirmed = [false; 2];
    for side in SIDES {
        let i = side.index();
        let s = &sources[i];
        if let Some(info) = s.data.file_info() {
            if result
                .as_ref()
                .err()
                .is_some_and(|f| f.kind == CompareFailureKind::Operation && f.reopen[i])
            {
                confirmed[i] = true;
                continue;
            }
            let verified = if s.invalid {
                Err(Error::SourceChanged)
            } else if let Some(file) = &files[i] {
                info.verify(file)
            } else {
                info.verify_snapshot()
            };
            if let Err(e) = verified {
                confirmed[i] = true;
                verification[i] = Some(e);
            }
        }
    }
    if result.is_ok() && cancelled {
        result = Err(CompareFailure::cancelled());
    }
    if let Err(f) = &mut result {
        // A cancellation observable before final verification supersedes an
        // inferred count contradiction, but not a concrete I/O failure.
        if cancelled && f.kind == CompareFailureKind::Contradiction {
            *f = CompareFailure::cancelled();
        }
        if confirmed.iter().any(|b| *b) {
            f.reopen = confirmed;
            f.discard = true;
        }
        f.verification = verification;
    } else if confirmed.iter().any(|b| *b) {
        let mut f = CompareFailure::new(CompareFailureKind::Operation);
        // In a successful scan, use the first concrete verification error
        // as primary, retaining any other side in the secondary slots.
        for side in SIDES {
            if let Some(error) = verification[side.index()].take() {
                f = CompareFailure::operation(error, Some(side), None, Stage::VerifySource);
                break;
            }
        }
        f.verification = verification;
        f.reopen = confirmed;
        f.discard = true;
        return Err(f);
    }
    result
}

#[cfg(test)]
#[path = "compare_tests.rs"]
mod tests;
