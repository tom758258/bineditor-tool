#[path = "compare.rs"]
mod compare;
#[path = "output.rs"]
pub mod output;
pub use compare::{
    COMPARISON_PAGE, CompareDirection, CompareFailure, CompareFailureKind, CompareIssue,
    ComparePage, CompareSide, CompareSource, CompareSourceInfo, Comparison, cells_differ, compare,
};
#[path = "checksum.rs"]
mod checksum;
#[path = "search.rs"]
mod search;
use crate::{AddressUnit, SourceInfo, StartAddresses, binary, intel_hex};
pub use checksum::{Checksum, ChecksumResult};
pub use search::{SEARCH_PAGE, SearchFailure, SearchRequest, SearchResult, SearchSource};
use std::{
    fmt, io,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[path = "history.rs"]
mod history;
pub use history::{
    C_ARRAY_LIMIT, CLIPBOARD_LIMIT, EditMode, EditOperation, EditPreview, EditRequest, EditResult,
    EditSnapshot, HISTORY_BYTES, HISTORY_STEPS, History, HistoryMove, HistorySummary, MemoryUsage,
    PreparedEdit, ReplaceFailure, ReplaceOutcome, ReplacePlan, ReplacePreview, ReplaceRequest,
    ReplacementSummary, SparsePreview, TransferPlan, TransferPreview, TransferSource,
    encode_c_array, hex_pattern_length, parse_hex_pattern, unsigned_value,
};
use history::{HexState, Originals, allocate_bytes};
static NEXT_DOCUMENT_ID: AtomicU64 = AtomicU64::new(0);
fn document_id() -> Result<u64, Error> {
    NEXT_DOCUMENT_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
        .map(|v| v + 1)
        .map_err(|_| Error::Overflow)
}

pub const EDIT_LIMIT: u64 = 256 * 1024 * 1024;
pub const PAGE_SIZE: u64 = 1024 * 1024;
pub const MAX_CACHED_PAGES: usize = 8;
/// Maximum defined bytes returned in a single range request. Large sparse gaps
/// count only as fragment descriptors, not allocated bytes.
pub const MAX_READ_BYTES: u64 = PAGE_SIZE * MAX_CACHED_PAGES as u64;
/// Budget for HEX input, index, provenance and sorting/merging allocations.
/// Includes requested transient old/new capacities on vector growth.
pub const HEX_WORK_BUDGET: usize = 1024 * 1024 * 1024;
const RESULT_BUDGET: usize = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Binary,
    IntelHex,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FormatChoice {
    #[default]
    Auto,
    Explicit(Format),
}

impl FormatChoice {
    pub fn resolve(self, path: &Path) -> Result<Format, Error> {
        if let Self::Explicit(format) = self {
            return Ok(format);
        }
        match path.extension().and_then(|s| s.to_str()) {
            Some(s) if s.eq_ignore_ascii_case("bin") => Ok(Format::Binary),
            Some(s) if s.eq_ignore_ascii_case("hex") => Ok(Format::IntelHex),
            _ => Err(Error::FormatRequired),
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OpenOptions {
    pub format: FormatChoice,
    pub read_only: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permission {
    Editable,
    RequestedReadOnly,
    CapacityReadOnly,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageKind {
    Contiguous,
    Paged,
    Sparse,
}

/// A checked half-open byte interval, distinct from displayed group addresses.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct ByteRange {
    start: u64,
    end: u64,
}

impl ByteRange {
    pub fn new(start: u64, end: u64) -> Result<Self, Error> {
        if start > end {
            return Err(Error::InvalidRange);
        }
        Ok(Self { start, end })
    }

    pub fn from_len(start: u64, len: u64) -> Result<Self, Error> {
        Self::new(start, start.checked_add(len).ok_or(Error::Overflow)?)
    }

    pub fn inclusive(start: u64, end: u64) -> Result<Self, Error> {
        if start > end {
            return Err(Error::InvalidRange);
        }
        Self::new(start, end.checked_add(1).ok_or(Error::Overflow)?)
    }

    pub const fn start(self) -> u64 {
        self.start
    }

    pub const fn end(self) -> u64 {
        self.end
    }

    pub const fn len(self) -> u64 {
        self.end - self.start
    }

    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }

    fn within(self, bounds: Self) -> Result<(), Error> {
        if self.start < bounds.start || self.end > bounds.end {
            Err(Error::OutOfBounds {
                requested: self,
                bounds,
            })
        } else {
            Ok(())
        }
    }

    /// Convert inclusive displayed groups within an actual byte span. Only
    /// existing edge groups may be clipped; internal holes remain addressable.
    pub fn displayed_groups(self, unit: AddressUnit, first: u64, last: u64) -> Result<Self, Error> {
        if first > last {
            return Err(Error::InvalidRange);
        }
        let start = unit.group_start(first).map_err(|_| Error::Overflow)?;
        let last_start = unit.group_start(last).map_err(|_| Error::Overflow)?;
        // A real final group can extend beyond the representable exclusive
        // address while its actual bytes still fit within this span. Clip
        // only that existing group; an out-of-range group remains invalid.
        let end = last_start
            .checked_add(unit.bytes())
            .or_else(|| (last_start < self.end).then_some(self.end))
            .ok_or(Error::Overflow)?;
        if self.is_empty()
            || last_start >= self.end
            || end <= self.start
            || start / unit.bytes() < self.start / unit.bytes()
        {
            return Err(Error::OutOfBounds {
                requested: Self { start, end },
                bounds: self,
            });
        }
        Self::new(start.max(self.start), end.min(self.end))
    }
}

/// A structured Intel HEX format error, independent of display wording.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HexErrorKind {
    MissingColon,
    InvalidRecordLength,
    NonHexDigit,
    LengthMismatch,
    ChecksumMismatch,
    RecordTooLong,
    EmptyDataRecord,
    AddressOutOfRange,
    InvalidRecordFields,
    UnknownRecordType,
    RecordAfterEof,
    MissingEof,
}

impl fmt::Display for HexErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingColon => "missing colon",
            Self::InvalidRecordLength => "invalid record length",
            Self::NonHexDigit => "non-hexadecimal character",
            Self::LengthMismatch => "declared length mismatch",
            Self::ChecksumMismatch => "checksum mismatch",
            Self::RecordTooLong => "record too long",
            Self::EmptyDataRecord => "empty data record",
            Self::AddressOutOfRange => "data address exceeds 32-bit range",
            Self::InvalidRecordFields => "invalid record fields",
            Self::UnknownRecordType => "unknown record type",
            Self::RecordAfterEof => "record after EOF",
            Self::MissingEof => "missing EOF at end of input",
        })
    }
}

#[derive(Debug)]
pub enum Error {
    FormatRequired,
    EmptySource,
    UndefinedBytes,
    InvalidRange,
    Overflow,
    OutOfBounds {
        requested: ByteRange,
        bounds: ByteRange,
    },
    HexShiftOverflow {
        last: u64,
        shift: u64,
    },
    Io {
        operation: &'static str,
        source: io::Error,
    },
    IncompleteRead {
        expected: u64,
        actual: u64,
    },
    Hex {
        line: u64,
        reason: HexErrorKind,
    },
    Conflict {
        address: u64,
        first_line: u64,
        second_line: u64,
    },
    SourceChanged,
    SourceCheck(io::Error),
    ResourceLimit {
        requested: u64,
        limit: u64,
    },
    Allocation {
        requested: u64,
    },
    Cancelled,
    EditUnavailable,
    StaleEdit,
    NoHistory,
    InvalidPattern,
}

impl Error {
    pub(crate) fn io(operation: &'static str, source: io::Error) -> Self {
        Self::Io { operation, source }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySource => f.write_str("source has no data"),
            Self::UndefinedBytes => f.write_str("selection contains undefined bytes"),
            Self::FormatRequired => write!(f, "explicit source format required"),
            Self::InvalidRange => write!(f, "invalid byte range"),
            Self::Overflow => write!(f, "byte address or length overflow"),
            Self::OutOfBounds { requested, bounds } => {
                write!(f, "range {requested:?} outside {bounds:?}")
            }
            Self::HexShiftOverflow { last, shift } => write!(
                f,
                "Shifted last address 0x{last:X} exceeds 0xFFFFFFFF (shift {shift} Bytes)"
            ),
            Self::Io { operation, source } => write!(f, "{operation}: {source}"),
            Self::IncompleteRead { expected, actual } => write!(
                f,
                "incomplete read: expected {expected}, got {actual} bytes"
            ),
            Self::Hex { line, reason } => write!(f, "Intel HEX line {line}: {reason}"),
            Self::Conflict {
                address,
                first_line,
                second_line,
            } => write!(
                f,
                "Intel HEX conflict at {address:#X}: lines {first_line} and {second_line}"
            ),
            Self::SourceChanged => write!(f, "source changed; reopen the document"),
            Self::SourceCheck(source) => {
                write!(f, "cannot verify source; reopen the document: {source}")
            }
            Self::ResourceLimit { requested, limit } => {
                write!(f, "resource budget exceeded: {requested} > {limit} bytes")
            }
            Self::Allocation { requested } => write!(f, "cannot allocate {requested} bytes"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::EditUnavailable => f.write_str("editing unavailable for this document"),
            Self::StaleEdit => f.write_str("document identity or version changed"),
            Self::NoHistory => f.write_str("no matching history operation"),
            Self::InvalidPattern => f.write_str("pattern must contain complete hexadecimal bytes"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } | Self::SourceCheck(source) => Some(source),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Open,
    ReadSource,
    OrganizeHex,
    VerifySource,
    ReadRange,
    PrepareEdit,
    CreateDocument,
    PreviewEdit,
    ValidateHexText,
    DecodeHexText,
    PrepareSearch,
    Search,
    Checksum,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    pub processed: u64,
    pub total: Option<u64>,
}

/// Synchronous checkpoints; callbacks run only during the operation. Cancellation
/// cannot interrupt an OS read already in progress.
pub trait Control {
    fn cancelled(&mut self) -> bool {
        false
    }
    fn progress(&mut self, _progress: Progress) {}
}

pub struct NoControl;
impl Control for NoControl {}

pub(crate) fn check_cancel(control: &mut dyn Control) -> Result<(), Error> {
    if control.cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn progress(
    control: &mut dyn Control,
    stage: Stage,
    processed: u64,
    total: Option<u64>,
) {
    control.progress(Progress {
        stage,
        processed,
        total,
    });
}

#[derive(Debug, Eq, PartialEq)]
pub enum Fragment {
    Data { start: u64, bytes: Vec<u8> },
    Gap { start: u64, len: u64 },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReadMode {
    #[default]
    Visible,
    Sequential,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ReadStats {
    pub cached_pages: usize,
    pub cached_bytes: u64,
    pub page_reads: u64,
    pub sequential_bytes: u64,
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub edit: u64,
    pub work: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            edit: EDIT_LIMIT,
            work: HEX_WORK_BUDGET,
        }
    }
}

/// Fallible Vec growth with conservative transient old+new capacity charging.
/// No infallibly growing address tree or full-span allocation.
pub(crate) struct Budget {
    limit: usize,
    live: usize,
}

#[cfg(test)]
thread_local! {
    // One-shot limit on a selected real allocation budget constructor.
    static TEST_BUDGET: std::cell::Cell<Option<(usize, usize)>> =
        const { std::cell::Cell::new(None) };
}
impl Budget {
    pub(crate) fn new(limit: usize) -> Self {
        #[cfg(test)]
        let limit = TEST_BUDGET.with(|v| match v.get() {
            Some((0, cap)) => {
                v.set(None);
                limit.min(cap)
            }
            Some((n, cap)) => {
                v.set(Some((n - 1, cap)));
                limit
            }
            None => limit,
        });
        Self { limit, live: 0 }
    }
    #[cfg(test)]
    pub(crate) fn test_limit_after(skip: usize, limit: usize) {
        TEST_BUDGET.with(|v| v.set(Some((skip, limit))));
    }

    pub(crate) fn reserve<T>(&mut self, vec: &mut Vec<T>, additional: usize) -> Result<(), Error> {
        let needed = vec.len().checked_add(additional).ok_or(Error::Overflow)?;
        let current = vec.capacity();
        if needed <= current {
            return Ok(());
        }
        let target = needed.max(current.saturating_add(current / 2)).max(1);
        let size = std::mem::size_of::<T>();
        let bytes = needed.checked_mul(size).ok_or(Error::Overflow)?;
        let requested = self.live.checked_add(bytes).ok_or(Error::Overflow)?;
        if requested > self.limit {
            return Err(Error::ResourceLimit {
                requested: requested as u64,
                limit: self.limit as u64,
            });
        }
        let target = target
            .min((self.limit - self.live) / size.max(1))
            .max(needed);
        let bytes = target.checked_mul(size).ok_or(Error::Overflow)?;
        vec.try_reserve_exact(target - vec.len())
            .map_err(|_| Error::Allocation {
                requested: bytes as u64,
            })?;
        let actual = vec.capacity().checked_mul(size).ok_or(Error::Overflow)?;
        let requested = self.live.checked_add(actual).ok_or(Error::Overflow)?;
        if requested > self.limit {
            return Err(Error::ResourceLimit {
                requested: requested as u64,
                limit: self.limit as u64,
            });
        }
        self.live = requested - current * size;
        Ok(())
    }

    pub(crate) fn push<T>(&mut self, vec: &mut Vec<T>, item: T) -> Result<(), Error> {
        self.reserve(vec, 1)?;
        vec.push(item);
        Ok(())
    }
}

enum Storage {
    Contiguous(Arc<Vec<u8>>),
    Paged(binary::Paged),
    Sparse(Arc<intel_hex::Sparse>),
    EditableHex(Arc<HexState>),
}

pub struct Document {
    id: u64,
    version: u64,
    pub(crate) output_invalid: std::sync::atomic::AtomicBool,
    original: Arc<Originals>,
    format: Format,
    source: Option<SourceInfo>,
    permission: Permission,
    bounds: ByteRange,
    defined: u64,
    storage: Storage,
}

impl Document {
    pub fn open(path: impl AsRef<Path>, options: OpenOptions) -> Result<Self, Error> {
        Self::open_with_control(path, options, &mut NoControl)
    }

    pub fn open_with_control(
        path: impl AsRef<Path>,
        options: OpenOptions,
        control: &mut dyn Control,
    ) -> Result<Self, Error> {
        Self::open_limited(path.as_ref(), options, control, Limits::default())
    }

    pub(crate) fn open_limited(
        path: &Path,
        options: OpenOptions,
        control: &mut dyn Control,
        limits: Limits,
    ) -> Result<Self, Error> {
        check_cancel(control)?;
        let format = options.format.resolve(path)?;
        progress(control, Stage::Open, 0, None);
        check_cancel(control)?;
        let (mut file, mut source) = SourceInfo::open(path)?;
        let length = source.original_len();
        let (storage, bounds, defined, digest) = match format {
            Format::Binary if length > limits.edit => {
                progress(control, Stage::VerifySource, 0, Some(1));
                source.verify(&file)?;
                progress(control, Stage::VerifySource, 1, Some(1));
                let cancellation = check_cancel(control);
                source.verify(&file)?;
                cancellation?;
                return Ok(Self {
                    id: document_id()?,
                    version: 0,
                    output_invalid: false.into(),
                    original: Arc::new(Originals::new(0)?),
                    format,
                    source: Some(source),
                    permission: Permission::CapacityReadOnly,
                    bounds: ByteRange::from_len(0, length)?,
                    defined: length,
                    storage: Storage::Paged(binary::Paged::new(file, limits.work)),
                });
            }
            Format::Binary => {
                let (data, digest) = binary::load(&mut file, length, limits.work, control)?;
                (
                    Storage::Contiguous(Arc::new(data)),
                    ByteRange::from_len(0, length)?,
                    length,
                    digest,
                )
            }
            Format::IntelHex => {
                let (sparse, digest) = intel_hex::parse(&mut file, length, limits.work, control)?;
                let bounds = sparse.bounds();
                let defined = sparse.defined();
                (Storage::Sparse(Arc::new(sparse)), bounds, defined, digest)
            }
        };
        let storage = match storage {
            Storage::Sparse(s) if defined <= limits.edit && !options.read_only => {
                Storage::EditableHex(Arc::new(HexState::new(
                    Arc::into_inner(s).expect("new index"),
                    control,
                )?))
            }
            other => other,
        };
        progress(control, Stage::VerifySource, 0, Some(1));
        source.verify(&file)?;
        progress(control, Stage::VerifySource, 1, Some(1));
        // All caller callbacks must finish before the last source check: a
        // callback can change the source, even when it does not cancel.
        let cancellation = check_cancel(control);
        source.verify(&file)?;
        cancellation?;
        source.set_fingerprint(digest);
        // LastWriteTime alone cannot detect an in-place rewrite during parsing.
        #[cfg(windows)]
        source.verify_content(control)?;
        let permission = if defined > limits.edit {
            Permission::CapacityReadOnly
        } else if options.read_only {
            Permission::RequestedReadOnly
        } else {
            Permission::Editable
        };
        Ok(Self {
            id: document_id()?,
            version: 0,
            output_invalid: false.into(),
            original: Arc::new(Originals::new(
                if format == Format::Binary && permission == Permission::Editable {
                    defined
                } else {
                    0
                },
            )?),
            format,
            source: Some(source),
            permission,
            bounds,
            defined,
            storage,
        })
    }

    pub fn format(&self) -> Format {
        self.format
    }
    /// Source metadata for file-backed documents; unnamed documents have none.
    pub fn source_opt(&self) -> Option<&SourceInfo> {
        self.source.as_ref()
    }
    pub fn new_bin(len: u64, pattern: &[u8]) -> Result<Self, Error> {
        Self::new_bin_with_control(len, pattern, &mut NoControl)
    }
    pub fn new_bin_with_control(
        len: u64,
        pattern: &[u8],
        control: &mut dyn Control,
    ) -> Result<Self, Error> {
        if pattern.is_empty() {
            return Err(Error::InvalidPattern);
        }
        if len == 0 {
            return Err(Error::InvalidRange);
        }
        if len > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: len,
                limit: EDIT_LIMIT,
            });
        }
        check_cancel(control)?;
        let size = usize::try_from(len).map_err(|_| Error::Overflow)?;
        let mut data = allocate_bytes(size)?;
        let original = Originals::new(len)?;
        let mut i = 0usize;
        progress(control, Stage::CreateDocument, 0, Some(len));
        while i < size {
            check_cancel(control)?;
            let end = (i + 65536).min(size);
            data.extend((i..end).map(|offset| pattern[offset % pattern.len()]));
            i = end;
            progress(control, Stage::CreateDocument, i as u64, Some(len));
        }
        check_cancel(control)?;
        Ok(Self {
            id: document_id()?,
            version: 0,
            output_invalid: false.into(),
            original: Arc::new(original),
            format: Format::Binary,
            source: None,
            permission: Permission::Editable,
            bounds: ByteRange::from_len(0, len)?,
            defined: len,
            storage: Storage::Contiguous(Arc::new(data)),
        })
    }
    pub fn permission(&self) -> Permission {
        self.permission
    }
    pub fn bounds(&self) -> ByteRange {
        self.bounds
    }
    pub fn first_address(&self) -> Option<u64> {
        (!self.bounds.is_empty()).then_some(self.bounds.start)
    }
    pub fn last_address(&self) -> Option<u64> {
        self.bounds
            .end
            .checked_sub(1)
            .filter(|_| !self.bounds.is_empty())
    }
    pub fn defined_bytes(&self) -> u64 {
        self.defined
    }
    /// Count defined bytes in a checked interval without copying data or gaps.
    pub fn defined_in(&self, range: ByteRange, control: &mut dyn Control) -> Result<u64, Error> {
        range.within(self.bounds)?;
        if self
            .output_invalid
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::SourceChanged);
        }
        check_cancel(control)?;
        match &self.storage {
            Storage::Sparse(s) if range != self.bounds => s.count_defined(range, control),
            Storage::Sparse(_) => Ok(self.defined),
            Storage::EditableHex(s) => Ok(s.count(range)),
            _ => Ok(range.len()),
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn can_edit(&self) -> bool {
        self.permission == Permission::Editable
            && self.defined <= EDIT_LIMIT
            && matches!(
                self.storage,
                Storage::Contiguous(_) | Storage::EditableHex(_)
            )
    }
    pub fn modified(&self) -> bool {
        if let Storage::EditableHex(h) = &self.storage {
            return h.dirty;
        }
        self.can_edit()
            && (self.source.is_none()
                || self.bounds.len() != self.original.base_len()
                || self.original.has_diffs())
    }
    pub fn modified_at(&self, address: u64) -> bool {
        if let Storage::EditableHex(h) = &self.storage {
            return h.modified_at(address);
        }
        let Some(value) = self.editable_byte(address) else {
            return false;
        };
        address >= self.original.base_len()
            || self
                .original
                .baseline(address)
                .is_some_and(|original| original != value)
    }
    /// A lightweight memory-only query; never accesses a paged or sparse source.
    pub fn editable_byte(&self, address: u64) -> Option<u8> {
        if !self.can_edit() {
            return None;
        }
        match &self.storage {
            Storage::Contiguous(bytes) => bytes.get(usize::try_from(address).ok()?).copied(),
            Storage::EditableHex(s) => s.byte(address),
            _ => None,
        }
    }
    pub fn storage_kind(&self) -> StorageKind {
        match self.storage {
            Storage::Contiguous(_) => StorageKind::Contiguous,
            Storage::Paged(_) => StorageKind::Paged,
            Storage::Sparse(_) | Storage::EditableHex(_) => StorageKind::Sparse,
        }
    }
    pub fn start_addresses(&self) -> Option<&StartAddresses> {
        match &self.storage {
            Storage::Sparse(s) => Some(s.starts()),
            Storage::EditableHex(s) => Some(s.starts()),
            _ => None,
        }
    }
    /// A paged read can fail before its final source check also fails.
    /// The read error remains primary, but the document can no longer be used.
    pub fn source_invalid(&self) -> bool {
        self.output_invalid
            .load(std::sync::atomic::Ordering::Acquire)
            || matches!(&self.storage, Storage::Paged(p) if p.invalid())
    }

    pub fn read_stats(&self) -> ReadStats {
        match &self.storage {
            Storage::Paged(p) => p.stats(),
            _ => ReadStats::default(),
        }
    }

    pub fn read_range(&mut self, range: ByteRange) -> Result<Vec<Fragment>, Error> {
        self.read_with_control(range, ReadMode::Visible, &mut NoControl)
    }

    /// No fragments are returned unless the complete bounded request succeeds.
    /// Sequential mode bypasses the visible page cache. Call again in bounded
    /// ranges for a long scan.
    pub fn read_with_control(
        &mut self,
        range: ByteRange,
        mode: ReadMode,
        control: &mut dyn Control,
    ) -> Result<Vec<Fragment>, Error> {
        range.within(self.bounds)?;
        if self
            .output_invalid
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(Error::SourceChanged);
        }
        // Paged documents own the source checks around every callback, even
        // when cancellation occurs at the very start of a request.
        if let Storage::Paged(p) = &mut self.storage {
            return p.read(
                self.source.as_ref().expect("paged source"),
                range,
                mode,
                control,
            );
        }
        check_cancel(control)?;
        progress(control, Stage::ReadRange, 0, Some(range.len()));
        check_cancel(control)?;
        match &mut self.storage {
            Storage::Paged(_) => unreachable!("paged request handled above"),
            Storage::Contiguous(data) => {
                enforce_read_limit(range.len())?;
                let mut bytes = Vec::new();
                let mut budget = Budget::new(RESULT_BUDGET);
                let start = usize::try_from(range.start()).map_err(|_| Error::Overflow)?;
                let end = usize::try_from(range.end()).map_err(|_| Error::Overflow)?;
                budget.reserve(&mut bytes, end - start)?;
                for chunk in data[start..end].chunks(PAGE_SIZE as usize) {
                    check_cancel(control)?;
                    bytes.extend_from_slice(chunk);
                    progress(
                        control,
                        Stage::ReadRange,
                        bytes.len() as u64,
                        Some(range.len()),
                    );
                }
                check_cancel(control)?;
                single_fragment(range.start(), bytes)
            }
            Storage::Sparse(s) => s.read(range, control),
            Storage::EditableHex(s) => s.read(range, control),
        }
    }
}

pub(crate) fn enforce_read_limit(bytes: u64) -> Result<(), Error> {
    if bytes > MAX_READ_BYTES {
        Err(Error::ResourceLimit {
            requested: bytes,
            limit: MAX_READ_BYTES,
        })
    } else {
        Ok(())
    }
}

pub(crate) fn single_fragment(start: u64, bytes: Vec<u8>) -> Result<Vec<Fragment>, Error> {
    let mut result = Vec::new();
    if !bytes.is_empty() {
        let mut budget = Budget::new(RESULT_BUDGET);
        budget.push(&mut result, Fragment::Data { start, bytes })?;
    }
    Ok(result)
}

pub(crate) enum SavedModel {
    Binary(Arc<Originals>),
    Hex(Arc<HexState>),
    Replacement(Box<Document>),
}
impl Document {
    pub(crate) fn prepare_baseline(&self, control: &mut dyn Control) -> Result<SavedModel, Error> {
        self.version.checked_add(1).ok_or(Error::Overflow)?;
        match &self.storage {
            Storage::Contiguous(_) => {
                Ok(SavedModel::Binary(Arc::new(Originals::new(self.defined)?)))
            }
            Storage::EditableHex(s) => {
                let base = intel_hex::Sparse::saved(
                    s.geom.bounds,
                    s.geom.defined,
                    s.starts(),
                    |a| s.chunk_or_gap(a, s.geom.bounds.end),
                    control,
                )?;
                let mut state = HexState::new(base, control)?;
                state.geom.anchor = s.geom.anchor;
                Ok(SavedModel::Hex(Arc::new(state)))
            }
            _ => Err(Error::EditUnavailable),
        }
    }
    pub(crate) fn install_saved(
        &mut self,
        model: SavedModel,
        info: SourceInfo,
        file: std::fs::File,
        history: &mut History,
    ) {
        history.break_group();
        match model {
            SavedModel::Binary(base) => self.original = base,
            SavedModel::Hex(s) => self.storage = Storage::EditableHex(s),
            SavedModel::Replacement(mut next) => {
                if matches!(next.storage, Storage::Paged(_)) {
                    next.storage = Storage::Paged(binary::Paged::new(file, HEX_WORK_BUDGET));
                }
                next.source = Some(info);
                history.forget(self.id);
                *self = *next;
                return;
            }
        }
        self.source = Some(info);
        self.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    use std::{
        fs,
        io::{Seek, SeekFrom, Write},
    };
    fn range(a: u64, b: u64) -> ByteRange {
        ByteRange::new(a, b).unwrap()
    }
    fn data(a: u64, b: &[u8]) -> Vec<Fragment> {
        vec![Fragment::Data {
            start: a,
            bytes: b.to_vec(),
        }]
    }

    struct CancelAfterFirstPage {
        done: bool,
        calls: usize,
    }
    impl Control for CancelAfterFirstPage {
        fn cancelled(&mut self) -> bool {
            if self.done {
                self.calls += 1;
            }
            self.calls >= 2
        }
        fn progress(&mut self, p: Progress) {
            if p.stage == Stage::ReadRange && p.processed > 0 {
                self.done = true;
            }
        }
    }

    #[test] // 07,08,21,28
    fn paged_limits_lru_sequential_and_cancelled_second_page() {
        let t = Temp::new();
        let p = t.path("tiny.bin");
        for n in [7, 8, 9] {
            fs::write(&p, vec![7; n]).unwrap();
            let d = Document::open_limited(
                &p,
                OpenOptions::default(),
                &mut NoControl,
                Limits {
                    edit: 8,
                    work: 16 * PAGE_SIZE as usize,
                },
            )
            .unwrap();
            assert_eq!(
                d.permission(),
                if n <= 8 {
                    Permission::Editable
                } else {
                    Permission::CapacityReadOnly
                }
            );
        }
        // Eight whole pages and a 17-byte tail.
        let p = t.path("paged.bin");
        let mut f = fs::File::create(&p).unwrap();
        f.set_len(8 * PAGE_SIZE + 17).unwrap();
        for i in 0..=8 {
            f.seek(SeekFrom::Start(i * PAGE_SIZE)).unwrap();
            f.write_all(&[i as u8]).unwrap();
        }
        f.seek(SeekFrom::Start(PAGE_SIZE - 1)).unwrap();
        f.write_all(&[0xaa]).unwrap();
        drop(f);
        let limits = Limits {
            edit: 8,
            work: HEX_WORK_BUDGET,
        };
        let mut d =
            Document::open_limited(&p, OpenOptions::default(), &mut NoControl, limits).unwrap();
        for i in 0..8 {
            assert_eq!(
                d.read_range(range(i * PAGE_SIZE, i * PAGE_SIZE + 1))
                    .unwrap(),
                data(i * PAGE_SIZE, &[i as u8])
            );
        }
        assert_eq!(d.read_stats().page_reads, 8);
        d.read_range(range(0, 1)).unwrap();
        d.read_range(range(8 * PAGE_SIZE, 8 * PAGE_SIZE + 17))
            .unwrap();
        assert_eq!(d.read_stats().cached_pages, 8);
        assert_eq!(d.read_stats().cached_bytes, 7 * PAGE_SIZE + 17);
        d.read_range(range(0, 1)).unwrap();
        assert_eq!(d.read_stats().page_reads, 9);
        d.read_range(range(PAGE_SIZE, PAGE_SIZE + 1)).unwrap();
        assert_eq!(d.read_stats().page_reads, 10);
        let prior = d.read_stats();
        d.read_with_control(
            range(2 * PAGE_SIZE, 6 * PAGE_SIZE),
            ReadMode::Sequential,
            &mut NoControl,
        )
        .unwrap();
        assert_eq!(d.read_stats().page_reads, prior.page_reads);
        assert_eq!(d.read_stats().cached_pages, prior.cached_pages);
        assert_eq!(d.read_stats().sequential_bytes, 4 * PAGE_SIZE);
        let other_path = t.path("other.bin");
        let mut f = fs::File::create(&other_path).unwrap();
        f.set_len(8 * PAGE_SIZE + 17).unwrap();
        f.seek(SeekFrom::Start(PAGE_SIZE - 1)).unwrap();
        f.write_all(&[0x55, 0x66]).unwrap();
        drop(f);
        let mut other =
            Document::open_limited(&other_path, OpenOptions::default(), &mut NoControl, limits)
                .unwrap();
        assert_eq!(
            other
                .read_range(range(PAGE_SIZE - 1, PAGE_SIZE + 1))
                .unwrap(),
            data(PAGE_SIZE - 1, &[0x55, 0x66])
        );
        assert_eq!(other.read_stats().page_reads, 2);
        assert_eq!(
            d.read_range(range(PAGE_SIZE - 1, PAGE_SIZE + 1)).unwrap(),
            data(PAGE_SIZE - 1, &[0xaa, 1])
        );
        let mut fresh =
            Document::open_limited(&p, OpenOptions::default(), &mut NoControl, limits).unwrap();
        let mut cancel = CancelAfterFirstPage {
            done: false,
            calls: 0,
        };
        assert!(matches!(
            fresh.read_with_control(
                range(PAGE_SIZE - 1, PAGE_SIZE + 1),
                ReadMode::Visible,
                &mut cancel
            ),
            Err(Error::Cancelled)
        ));
        assert_eq!(fresh.read_stats().cached_pages, 1);
        assert_eq!(
            fresh
                .read_range(range(PAGE_SIZE - 1, PAGE_SIZE + 1))
                .unwrap(),
            data(PAGE_SIZE - 1, &[0xaa, 1])
        );
        let mut limited = Document::open_limited(
            &p,
            OpenOptions::default(),
            &mut NoControl,
            Limits { edit: 8, work: 128 },
        )
        .unwrap();
        assert!(matches!(
            limited.read_range(range(0, 1)),
            Err(Error::ResourceLimit { .. })
        ));
        assert_eq!(limited.read_stats().cached_pages, 0);
        // Verify both exact-page and one-byte tail cases.
        for size in [PAGE_SIZE, PAGE_SIZE + 1] {
            let p = t.path(&format!("{size}.bin"));
            fs::File::create(&p).unwrap().set_len(size).unwrap();
            let mut d =
                Document::open_limited(&p, OpenOptions::default(), &mut NoControl, limits).unwrap();
            d.read_range(range(size - 1, size)).unwrap();
            assert_eq!(
                d.read_stats().cached_bytes,
                if size == PAGE_SIZE { PAGE_SIZE } else { 1 }
            );
        }
    }

    #[test] // 14,28
    fn hex_effective_bytes_and_resource_budget() {
        let t = Temp::new();
        let p = t.path("sample.hex");
        fs::write(&p, ":02100000AA1133\n:0210010011FFDD\n:00000001FF\n").unwrap();
        for edit in [2, 3, 4] {
            let doc = Document::open_limited(
                &p,
                OpenOptions::default(),
                &mut NoControl,
                Limits { edit, work: 4096 },
            )
            .unwrap();
            assert_eq!(doc.defined_bytes(), 3);
            assert_eq!(
                doc.permission(),
                if edit < 3 {
                    Permission::CapacityReadOnly
                } else {
                    Permission::Editable
                }
            );
        }
        assert!(matches!(
            Document::open_limited(
                &p,
                OpenOptions::default(),
                &mut NoControl,
                Limits { edit: 3, work: 10 }
            ),
            Err(Error::ResourceLimit { .. })
        ));
        assert!(
            Document::open_limited(
                &p,
                OpenOptions::default(),
                &mut NoControl,
                Limits {
                    edit: 3,
                    work: 4096
                }
            )
            .is_ok()
        );
    }
}
