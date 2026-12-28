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
        domain: Domain,
    ) -> Result<(), CompareFailure> {
        if page.round != self.round {
            return Err(CompareFailure::new(CompareFailureKind::Stale));
        }
        if !domain.page_fits(self.total, page.offset, &page.ranges)
            || !domain.pages_fit(first, page)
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
        let domain = Domain::from_sources(&sources);
        let first = self.first.as_ref().ok_or_else(invalid)?;
        if first.offset != 0 || first.round != self.round {
            return Err(invalid());
        }
        self.validate_page(first, first, domain)?;
        self.validate_page(current, first, domain)?;
        if let Some(target) = known_target {
            self.validate_page(target, first, domain)?;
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
        if let Some(target) = known_target
            && (target.offset != offset || !domain.pages_fit(current, target))
        {
            return Err(invalid());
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
                    offset,
                    total: self.total,
                    domain,
                    first,
                    current,
                    known_target,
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
// Model only facts available without reading data. Every source has at most
// four boundaries (HEX endpoints are defined, but its interior may have holes).
// The resulting ten boundaries describe at most nine constant-state intervals.
// This is not a difference index; it is a conservative feasibility model.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CellKind {
    Equal,
    Different,
    Free,
}
#[derive(Clone, Copy)]
struct Domain {
    parts: [(ByteRange, CellKind); 9],
    len: usize,
}
impl Domain {
    fn from_sources(sources: &[CompareSource; 2]) -> Self {
        Self::from_bounds(sources.each_ref().map(|s| (s.info.aligned, s.info.format)))
    }
    fn from_bounds(sources: [(ByteRange, Format); 2]) -> Self {
        Self::build(sources.map(|(r, f)| (r, Some(f))))
    }
    // The earlier free-cell oracle tests the unconstrained address union.
    #[cfg(test)]
    fn new(a: ByteRange, b: ByteRange) -> Self {
        Self::build([(a, None), (b, None)])
    }
    fn build(sources: [(ByteRange, Option<Format>); 2]) -> Self {
        let empty = ByteRange { start: 0, end: 0 };
        let mut edges = [0, u64::MAX, 0, 0, 0, 0, 0, 0, 0, 0];
        let mut n = 2;
        for (r, fmt) in sources {
            if r.is_empty() {
                continue;
            }
            edges[n] = r.start;
            edges[n + 1] = r.end;
            n += 2;
            if fmt == Some(Format::IntelHex) {
                edges[n] = r.start + 1;
                edges[n + 1] = r.end - 1;
                n += 2;
            }
        }
        edges[..n].sort_unstable();
        let mut d = Self {
            parts: [(empty, CellKind::Equal); 9],
            len: 0,
        };
        // Presence: absent, present, or unknown. Two present bytes can still
        // have either equal or different values, never infer their contents.
        let presence = |at: u64, (r, fmt): (ByteRange, Option<Format>)| {
            if at < r.start || at >= r.end {
                Some(false)
            } else if fmt == Some(Format::Binary)
                || (fmt == Some(Format::IntelHex) && (at == r.start || at == r.end - 1))
            {
                Some(true)
            } else {
                None
            }
        };
        for pair in edges[..n].windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if start == end {
                continue;
            }
            let kind = match (presence(start, sources[0]), presence(start, sources[1])) {
                (Some(false), Some(false)) => CellKind::Equal,
                (Some(true), Some(false)) | (Some(false), Some(true)) => CellKind::Different,
                _ => CellKind::Free,
            };
            if d.len > 0 && d.parts[d.len - 1].1 == kind {
                d.parts[d.len - 1].0.end = end;
            } else {
                d.parts[d.len] = (ByteRange { start, end }, kind);
                d.len += 1;
            }
        }
        d
    }
    fn contains(self, r: ByteRange) -> bool {
        r.start < r.end
            && !self.parts[..self.len]
                .iter()
                .any(|&(p, kind)| kind == CellKind::Equal && intersect(p, r).is_some())
    }
    fn can_equal(self, at: u64) -> bool {
        !self.parts[..self.len]
            .iter()
            .any(|&(p, kind)| kind == CellKind::Different && p.start <= at && at < p.end)
    }
    // Count transitions from equal to different in scan order. For a free
    // interval of n>0 bytes, given entering bit p and ending bit q, the
    // minimum is max(q-p,0), maximum floor((n+q-p)/2). Fixed intervals
    // contribute at most one transition. Keep the two possible end states
    // when crossing intervals, so adjacent mandatory differences merge.
    // Arithmetic is u128 even at the exclusive u64::MAX endpoint.
    fn run_bounds(self, window: ByteRange, reverse: bool, prior: bool) -> (u128, u128) {
        let mut states = [None, None];
        states[usize::from(prior)] = Some((0u128, 0u128));
        for i in 0..self.len {
            let (part, kind) = self.parts[if reverse { self.len - 1 - i } else { i }];
            let Some(r) = intersect(part, window) else {
                continue;
            };
            let n = u128::from(r.len());
            let mut next: [Option<(u128, u128)>; 2] = [None, None];
            for (p, state) in states.into_iter().enumerate() {
                let Some((lo, hi)) = state else {
                    continue;
                };
                for (q, slot) in next.iter_mut().enumerate() {
                    if (kind == CellKind::Equal && q != 0)
                        || (kind == CellKind::Different && q != 1)
                    {
                        continue;
                    }
                    let min = u128::from(p == 0 && q == 1);
                    let max = if kind == CellKind::Free {
                        (n + q as u128 - p as u128) / 2
                    } else {
                        min
                    };
                    let pair = (lo + min, hi + max);
                    *slot = Some(match *slot {
                        None => pair,
                        Some((a, b)) => (a.min(pair.0), b.max(pair.1)),
                    });
                }
            }
            states = next;
        }
        let lo = states.into_iter().flatten().map(|v| v.0).min().unwrap_or(0);
        let hi = states.into_iter().flatten().map(|v| v.1).max().unwrap_or(0);
        (lo, hi)
    }
    #[cfg(test)]
    fn capacity(self, window: ByteRange) -> u128 {
        self.run_bounds(window, false, false).1
    }
    // A known next complete run requires an equal separator immediately
    // before it. An observed pending run supplies an entering different bit,
    // not a fabricated equal byte: it can extend across unseen mandatory data.
    fn gap_fit(
        self,
        mut window: ByteRange,
        reverse: bool,
        prior: bool,
        end_equal: bool,
        count: u64,
    ) -> bool {
        if end_equal {
            if window.is_empty() {
                return !prior && count == 0;
            }
            let at = if reverse {
                window.start
            } else {
                window.end - 1
            };
            if !self.can_equal(at) {
                return false;
            }
            if reverse {
                window.start += 1;
            } else {
                window.end -= 1;
            }
        }
        let (lo, hi) = self.run_bounds(window, reverse, prior);
        (lo..=hi).contains(&u128::from(count))
    }
    fn between_fit(
        self,
        left: Option<ByteRange>,
        right: Option<ByteRange>,
        missing: u64,
        left_open: bool,
        right_open: bool,
    ) -> bool {
        let mut start = left.map_or(0, |l| l.end);
        let mut end = right.map_or(u64::MAX, |r| r.start);
        if end < start || (left.is_some() && right.is_some() && start == end) {
            return false;
        }
        // Exact known endpoints must be delimited by a possible equal byte,
        // except at the address-space edge. The same single separator can
        // serve both complete endpoints. An unfinished endpoint is open.
        if left.is_some() && !left_open && start < u64::MAX {
            if start == end || !self.can_equal(start) {
                return false;
            }
            start += 1;
        }
        if right.is_some() && !right_open && end > 0 {
            if start == end {
                return !left_open && left.is_some() && missing == 0;
            }
            if !self.can_equal(end - 1) {
                return false;
            }
            end -= 1;
        }
        let window = ByteRange { start, end };
        // When scanning away from an open endpoint, that endpoint may extend
        // until the next equality, while only new starts count as missing.
        let (lo, hi) = self.run_bounds(window, right_open, left_open || right_open);
        (lo..=hi).contains(&u128::from(missing))
    }
    fn missing_fit(self, left: Option<ByteRange>, right: Option<ByteRange>, missing: u64) -> bool {
        self.between_fit(left, right, missing, false, false)
    }
    fn page_fits(self, total: u64, offset: u64, ranges: &[ByteRange]) -> bool {
        if offset >= total
            || !offset.is_multiple_of(COMPARISON_PAGE as u64)
            || ranges.len() as u64 != (total - offset).min(COMPARISON_PAGE as u64)
            || ranges.iter().any(|&r| !self.contains(r))
            || ranges
                .windows(2)
                .any(|pair| !self.missing_fit(Some(pair[0]), Some(pair[1]), 0))
        {
            return false;
        }
        let Some((&first, &last)) = ranges.first().zip(ranges.last()) else {
            return false;
        };
        self.missing_fit(None, Some(first), offset)
            && self.missing_fit(Some(last), None, total - offset - ranges.len() as u64)
    }
    fn pages_fit(self, a: &ComparePage, b: &ComparePage) -> bool {
        if a.offset == b.offset {
            return a.ranges == b.ranges;
        }
        let (left, right) = if a.offset < b.offset { (a, b) } else { (b, a) };
        let Some(missing) = right
            .offset
            .checked_sub(left.offset)
            .and_then(|v| v.checked_sub(left.ranges.len() as u64))
        else {
            return false;
        };
        self.missing_fit(
            left.ranges.last().copied(),
            right.ranges.first().copied(),
            missing,
        )
    }
    fn segment_fits(
        self,
        total: u64,
        ordinal: u64,
        r: ByteRange,
        complete: bool,
        reverse: bool,
    ) -> bool {
        ordinal < total
            && self.between_fit(None, Some(r), ordinal, false, !complete && reverse)
            && self.between_fit(
                Some(r),
                None,
                total - ordinal - 1,
                !complete && !reverse,
                false,
            )
    }
    fn observation_fits(
        self,
        page: &ComparePage,
        ordinal: u64,
        r: ByteRange,
        complete: bool,
        reverse: bool,
    ) -> bool {
        if ordinal < page.offset {
            return self.between_fit(
                Some(r),
                page.ranges.first().copied(),
                page.offset - ordinal - 1,
                !complete && !reverse,
                false,
            );
        }
        let relative = ordinal - page.offset;
        if relative < page.ranges.len() as u64 {
            let known = page.ranges[relative as usize];
            return if complete {
                r == known
            } else if reverse {
                r.end == known.end && r.start >= known.start
            } else {
                r.start == known.start && r.end <= known.end
            };
        }
        self.between_fit(
            page.ranges.last().copied(),
            Some(r),
            relative - page.ranges.len() as u64,
            false,
            !complete && reverse,
        )
    }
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
#[derive(Clone, Copy)]
struct PageExpected<'a> {
    size: u64,
    remaining: u64,
    terminal: bool,
    offset: u64,
    total: u64,
    domain: Domain,
    first: &'a ComparePage,
    current: &'a ComparePage,
    known_target: Option<&'a ComparePage>,
}
impl PageExpected<'_> {
    fn ordinal(self, completed: u64, reverse: bool) -> Option<u64> {
        if reverse {
            self.current
                .offset
                .checked_sub(completed)
                .and_then(|v| v.checked_sub(1))
        } else {
            self.offset.checked_add(completed)
        }
    }
    // If the pending run is already retained, its unobserved extent is
    // constrained to remain different and its closing neighbor equal. This
    // is a feasibility constraint only; all returned bytes still get read.
    fn pending_anchor(self, completed: u64, reverse: bool) -> Option<ByteRange> {
        let ordinal = self.ordinal(completed, reverse)?;
        [Some(self.first), Some(self.current), self.known_target]
            .into_iter()
            .flatten()
            .find_map(|page| {
                let index = usize::try_from(ordinal.checked_sub(page.offset)?).ok()?;
                page.ranges.get(index).copied()
            })
    }
    fn observed(self, completed: u64, r: ByteRange, complete: bool, reverse: bool) -> bool {
        let ordinal = self.ordinal(completed, reverse);
        let Some(ordinal) = ordinal else {
            return false;
        };
        self.domain
            .segment_fits(self.total, ordinal, r, complete, reverse)
            && [Some(self.first), Some(self.current), self.known_target]
                .into_iter()
                .flatten()
                .all(|page| {
                    self.domain
                        .observation_fits(page, ordinal, r, complete, reverse)
                })
    }
    // Check the closest still-unobserved ordinal from each retained page.
    // A processed equal prefix cannot silently consume an expected range,
    // even if there is enough total space elsewhere for the old count.
    fn unseen_fit(self, observed: u64, remaining: ByteRange, reverse: bool, pending: bool) -> bool {
        let next = if reverse {
            self.current.offset.checked_sub(observed)
        } else {
            self.offset.checked_add(observed)
        };
        let Some(next) = next else {
            return false;
        };
        [Some(self.first), Some(self.current), self.known_target]
            .into_iter()
            .flatten()
            .all(|page| {
                let Some(page_end) = page.offset.checked_add(page.ranges.len() as u64) else {
                    return false;
                };
                if reverse {
                    if next <= page.offset {
                        return true;
                    }
                    let index = next.min(page_end) - 1;
                    let anchor = page.ranges[(index - page.offset) as usize];
                    if anchor.start < remaining.start || anchor.end > remaining.end {
                        return false;
                    }
                    let missing = next - 1 - index;
                    self.domain.gap_fit(
                        ByteRange {
                            start: anchor.end,
                            end: remaining.end,
                        },
                        true,
                        pending,
                        true,
                        missing,
                    )
                } else {
                    if next >= page_end {
                        return true;
                    }
                    let index = next.max(page.offset);
                    let anchor = page.ranges[(index - page.offset) as usize];
                    if anchor.start < remaining.start || anchor.end > remaining.end {
                        return false;
                    }
                    let missing = index - next;
                    self.domain.gap_fit(
                        ByteRange {
                            start: remaining.start,
                            end: anchor.start,
                        },
                        false,
                        pending,
                        true,
                        missing,
                    )
                }
            })
    }
}
struct ScanRequest<'a> {
    range: ByteRange,
    reverse: bool,
    expected: Option<PageExpected<'a>>,
}
struct ScanResult {
    ranges: Vec<ByteRange>,
    count: u64,
    processed: u64,
}
struct Scan<'a> {
    ranges: Vec<ByteRange>,
    count: u64,
    processed: u64,
    // Latest logically processed coordinate, separate from read prefetch.
    frontier: u64,
    pending: Option<ByteRange>,
    reverse: bool,
    limit: usize,
    domain: Domain,
    expected: Option<PageExpected<'a>>,
    contradiction: bool,
}
impl Scan<'_> {
    fn finish_run(&mut self) -> Result<(), Error> {
        if let Some(r) = self.pending.take() {
            if !self.domain.contains(r) {
                return Err(Error::InvalidRange);
            }
            if let Some(p) = self.expected {
                self.contradiction |= !p.observed(self.count, r, true, self.reverse);
            }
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
    fn advance_gap(&mut self, edge: u64) -> Result<(), Error> {
        if (self.reverse && edge > self.frontier) || (!self.reverse && edge < self.frontier) {
            return Err(Error::InvalidRange);
        }
        if edge != self.frontier {
            self.finish_run()?;
            self.frontier = edge;
        }
        Ok(())
    }
    fn logical_remaining(&self, range: ByteRange) -> ByteRange {
        if self.reverse {
            ByteRange {
                start: range.start,
                end: self.frontier,
            }
        } else {
            ByteRange {
                start: self.frontier,
                end: range.end,
            }
        }
    }
    // Only data actually processed by compare_window can supply a proof.
    // A pending difference already establishes another run, even if its
    // other endpoint is not known yet.
    fn proven(&self) -> Result<bool, Error> {
        if let Some(r) = self.pending {
            if !self.domain.contains(r) {
                return Err(Error::InvalidRange);
            }
            if let Some(p) = self.expected
                && !p.observed(self.count, r, false, self.reverse)
            {
                return Ok(true);
            }
        }
        Ok(self.contradiction)
    }
    // The remaining interval must begin at the logical proof frontier,
    // including when cancellation interrupts a window. Prefetched but
    // unprocessed bytes do not reduce its capacity.
    fn frontier_contradicts(
        &self,
        mut remaining: ByteRange,
        reached_edge: bool,
    ) -> Result<bool, Error> {
        if self.proven()? {
            return Ok(true);
        }
        let Some(p) = self.expected else {
            return Ok(false);
        };
        let observed = u128::from(self.count) + u128::from(self.pending.is_some());
        if observed > u128::from(p.remaining) {
            return Ok(true);
        }
        if reached_edge {
            return Ok(observed != u128::from(p.remaining));
        }
        let mut pending = self.pending.is_some();
        if pending && let Some(anchor) = p.pending_anchor(self.count, self.reverse) {
            // Constrain the previously retained run and its closing gap.
            // Do not advance the real logical frontier or progress counter.
            if self.reverse {
                if anchor.start < remaining.start || anchor.start > remaining.end {
                    return Ok(true);
                }
                remaining.end = anchor.start;
                if !remaining.is_empty() {
                    if !self.domain.can_equal(remaining.end - 1) {
                        return Ok(true);
                    }
                    remaining.end -= 1;
                }
            } else {
                if anchor.end < remaining.start || anchor.end > remaining.end {
                    return Ok(true);
                }
                remaining.start = anchor.end;
                if !remaining.is_empty() {
                    if !self.domain.can_equal(remaining.start) {
                        return Ok(true);
                    }
                    remaining.start += 1;
                }
            }
            pending = false;
        }
        let (lo, hi) = self.domain.run_bounds(remaining, self.reverse, pending);
        let needed = u128::from(p.remaining) - observed;
        Ok(!(lo..=hi).contains(&needed)
            || !p.unseen_fit(observed as u64, remaining, self.reverse, pending))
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
    scan: &mut Scan<'_>,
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
        if a.is_none() && b.is_none() {
            break;
        }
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
        scan.advance_gap(if reverse { end } else { start })?;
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
                        scan.frontier = if reverse {
                            end - i as u64
                        } else {
                            start + i as u64
                        };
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
        scan.frontier = if reverse { start } else { end };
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
) -> Result<ScanResult, CompareFailure> {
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
        frontier: if request.reverse {
            request.range.end
        } else {
            request.range.start
        },
        pending: None,
        reverse: request.reverse,
        limit: request
            .expected
            .as_ref()
            .map_or(COMPARISON_PAGE, |p| p.size as usize),
        domain: Domain::from_sources(sources),
        expected: request.expected,
        contradiction: false,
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
    let mut reached_edge: bool;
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
        // Skipping shared empty space is a logical observation, unlike
        // prefetch. It seals a pending run and advances the proof frontier.
        scan.advance_gap(edge).map_err(op)?;
        if request.reverse {
            remaining.end = edge;
        } else {
            remaining.start = edge;
        }
        if scan
            .frontier_contradicts(scan.logical_remaining(request.range), false)
            .map_err(op)?
        {
            return Err(CompareFailure::contradiction(sources));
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
        if let Err(error) = compare_window(&mut scan, &a, &b, sources, c) {
            // A completed observed segment or partial run may already
            // establish a contradiction before cancellation. Use only the
            // actual processed prefix, never the prefetched remainder.
            if matches!(error, Error::Cancelled)
                && scan
                    .frontier_contradicts(scan.logical_remaining(request.range), false)
                    .map_err(op)?
            {
                return Err(CompareFailure::contradiction(sources));
            }
            return Err(op(error));
        }
        reached_edge = remaining.is_empty()
            || !sources
                .iter()
                .any(|s| next_edge(s, remaining, request.reverse).is_some());
        scan.advance_gap(if request.reverse {
            chunk.start
        } else {
            chunk.end
        })
        .map_err(op)?;
        if reached_edge {
            scan.finish_run().map_err(op)?;
        }
        // Seal the logical proof *before* the final progress/cancel callback.
        // A callback can cancel or change a file, but it cannot erase already
        // established evidence. The finalizer will still verify both P sides.
        let contradiction = scan
            .frontier_contradicts(remaining, reached_edge)
            .map_err(op)?;
        progress(c, Stage::ReadRange, scan.processed, total);
        if contradiction {
            return Err(CompareFailure::contradiction(sources));
        }
        check_cancel(c).map_err(op)?;
        if reached_edge
            || request
                .expected
                .is_some_and(|p| !p.terminal && scan.count >= p.size)
        {
            break;
        }
    }
    if reached_edge {
        scan.finish_run().map_err(op)?;
    }
    if request.reverse {
        scan.ranges.reverse();
    }
    if let Some(p) = request.expected {
        if scan
            .frontier_contradicts(remaining, reached_edge)
            .map_err(op)?
            || !p.domain.page_fits(p.total, p.offset, &scan.ranges)
        {
            // Only a legal request with a successfully observed contradiction
            // can reach this classification.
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
    Ok(ScanResult {
        ranges: scan.ranges,
        count: scan.count,
        processed: scan.processed,
    })
}

fn run(
    sources: &[CompareSource; 2],
    request: ScanRequest<'_>,
    c: &mut dyn Control,
) -> Result<ScanResult, CompareFailure> {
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
        // A proven contradiction or primary I/O error survives late cancel.
        // Actual verification errors narrow the suspect reopen set.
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
