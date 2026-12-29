//! Transactional memory editing. Originals compare fixed Byte addresses;
//! history retains one exchange payload, independent of baseline data.
use super::*;
use sha2::{Digest, Sha256};
use std::mem::size_of;
#[path = "replace.rs"]
mod replace;
#[path = "sparse_edit.rs"]
mod sparse_edit;
#[path = "transfer.rs"]
mod transfer;
pub use replace::{ReplaceFailure, ReplaceOutcome, ReplacePlan, ReplacePreview, ReplaceRequest};
use sparse_edit::Exchange;
pub(super) use sparse_edit::HexState;
pub use sparse_edit::SparsePreview;
pub use transfer::{
    C_ARRAY_LIMIT, CLIPBOARD_LIMIT, TransferPlan, TransferPreview, TransferSource, encode_c_array,
    unsigned_value,
};
use transfer::{WriteMask, mask_cost};

pub const HISTORY_STEPS: usize = 200;
pub const HISTORY_BYTES: u64 = 512 * 1024 * 1024;
const BLOCK: usize = 4096;
const CHUNK: usize = 65536;

#[cfg(test)]
thread_local! {
    // Inject allocation failure at an exact local preparation step, without
    // stressing the host allocator or affecting parallel tests.
    static FAIL_ALLOC: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}
fn allocation(requested: u64) -> Result<(), Error> {
    #[cfg(test)]
    {
        if FAIL_ALLOC.with(|f| {
            if let Some(n) = f.get() {
                if n == 0 {
                    return true;
                }
                f.set(Some(n - 1));
            }
            false
        }) {
            return Err(Error::Allocation { requested });
        }
    }
    let _ = requested;
    Ok(())
}
fn allocate<T>(count: usize) -> Result<Vec<T>, Error> {
    let requested = (count as u64)
        .checked_mul(size_of::<T>() as u64)
        .ok_or(Error::Overflow)?;
    allocation(requested)?;
    let mut v = Vec::new();
    v.try_reserve_exact(count)
        .map_err(|_| Error::Allocation { requested })?;
    Ok(v)
}
pub(super) fn allocate_bytes(count: usize) -> Result<Vec<u8>, Error> {
    allocate(count)
}

struct OriginalBlock {
    bytes: Vec<u8>,
    different: usize,
}
pub(crate) struct Originals {
    base: u64,
    slots: Vec<Option<OriginalBlock>>,
    count: usize,
}
impl Originals {
    pub(super) fn new(base: u64) -> Result<Self, Error> {
        let n = usize::try_from(base.div_ceil(BLOCK as u64)).map_err(|_| Error::Overflow)?;
        let mut slots = allocate(n)?;
        slots.resize_with(n, || None);
        Ok(Self {
            base,
            slots,
            count: 0,
        })
    }
    pub(super) fn base_len(&self) -> u64 {
        self.base
    }
    pub(super) fn has_diffs(&self) -> bool {
        self.count != 0
    }
    pub(super) fn baseline(&self, address: u64) -> Option<u8> {
        if address >= self.base {
            return None;
        }
        let a = address as usize;
        self.slots
            .get(a / BLOCK)?
            .as_ref()?
            .bytes
            .get(a % BLOCK)
            .copied()
    }
    fn apply(&mut self, changes: Vec<BlockChange>) {
        for c in changes {
            match c {
                BlockChange::Add(i, block) => {
                    debug_assert!(self.slots[i].is_none());
                    self.slots[i] = Some(block);
                    self.count += 1;
                }
                BlockChange::Count(i, different) => {
                    self.slots[i].as_mut().expect("existing block").different = different
                }
                BlockChange::Remove(i) => {
                    self.slots[i] = None;
                    self.count -= 1;
                }
            }
        }
    }
}
enum BlockChange {
    Add(usize, OriginalBlock),
    Count(usize, usize),
    Remove(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditMode {
    Overwrite,
    Insert,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditOperation {
    Overwrite,
    Insert,
    Delete,
    Expand,
    Crop,
}
impl EditOperation {
    fn mode(self) -> EditMode {
        if self == Self::Overwrite {
            EditMode::Overwrite
        } else {
            EditMode::Insert
        }
    }
    fn is_removal(self) -> bool {
        matches!(self, Self::Delete | Self::Crop)
    }
}
impl From<EditMode> for EditOperation {
    fn from(mode: EditMode) -> Self {
        match mode {
            EditMode::Overwrite => Self::Overwrite,
            EditMode::Insert => Self::Insert,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditRequest {
    Delete(ByteRange),
    Expand { target: u64, fill: u8 },
    Crop { target: u64 },
}
impl EditRequest {
    fn validate(self, old_len: u64) -> Result<(EditOperation, ByteRange, u64), Error> {
        let (op, range, new_len) = match self {
            Self::Delete(range) => {
                if range.is_empty() {
                    return Err(Error::InvalidRange);
                }
                range.within(ByteRange::from_len(0, old_len)?)?;
                (EditOperation::Delete, range, old_len - range.len())
            }
            Self::Expand { target, .. } => {
                let len = target.checked_sub(old_len).ok_or(Error::InvalidRange)?;
                (
                    EditOperation::Expand,
                    ByteRange::from_len(old_len, len)?,
                    target,
                )
            }
            Self::Crop { target } => {
                let len = old_len.checked_sub(target).ok_or(Error::InvalidRange)?;
                (
                    EditOperation::Crop,
                    ByteRange::from_len(target, len)?,
                    target,
                )
            }
        };
        if new_len > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: new_len,
                limit: EDIT_LIMIT,
            });
        }
        Ok((op, range, new_len))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditPreview {
    pub id: u64,
    pub version: u64,
    pub range: ByteRange,
    pub mode: EditMode,
    pub operation: EditOperation,
    pub old_len: u64,
    pub new_len: u64,
    pub changed_bytes: u64,
    pub moved_bytes: u64,
    pub moved_range: Option<ByteRange>,
    /// Current values in the overwritten range; insertion replaces no bytes.
    pub before_first: Vec<u8>,
    pub before_last: Vec<u8>,
    pub before_omitted: u64,
    /// Payload bytes of the prospective history entry, excluding metadata.
    pub history_payload_bytes: u64,
    pub first: Vec<u8>,
    pub last: Vec<u8>,
    pub omitted: u64,
    pub pattern_sha256: [u8; 32],
    pub sparse: Option<SparsePreview>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    pub data_len: u64,
    pub data_capacity: u64,
    pub baseline_len: u64,
    pub original_blocks: usize,
    pub original_bytes: u64,
    pub original_capacity: u64,
    pub original_index_bytes: u64,
    /// Sparse live reference count and allocated index bytes. For HEX, the
    /// immutable parsed baseline is reported separately from live owned writes.
    pub sparse_run_count: usize,
    pub sparse_run_index_bytes: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplacementSummary {
    pub first: ByteRange,
    pub hits: u64,
    pub written: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditResult {
    pub replacement_summary: Option<ReplacementSummary>,
    pub range: ByteRange,
    pub version: u64,
    pub changed: bool,
    pub evicted: usize,
    pub mode: EditMode,
    pub operation: EditOperation,
    pub old_len: u64,
    pub new_len: u64,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistorySummary {
    pub next_undo_replacement: Option<ReplacementSummary>,
    pub next_redo_replacement: Option<ReplacementSummary>,
    pub undo: usize,
    pub redo: usize,
    pub steps: usize,
    pub bytes: u64,
    pub next_undo: Option<ByteRange>,
    pub next_redo: Option<ByteRange>,
    pub next_undo_mode: Option<EditMode>,
    pub next_redo_mode: Option<EditMode>,
    pub next_undo_defined: Option<(u64, u64)>,
    pub next_redo_defined: Option<(u64, u64)>,
    pub next_undo_operation: Option<EditOperation>,
    pub next_redo_operation: Option<EditOperation>,
}
pub fn parse_hex_pattern(text: &str) -> Result<Vec<u8>, Error> {
    parse_bytes(text, EDIT_LIMIT, &mut NoControl)
}

fn hex_digit(b: u8) -> Result<u8, Error> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(Error::InvalidPattern),
    }
}
fn hex_text_pass(
    text: &str,
    limit: u64,
    stage: Stage,
    c: &mut dyn Control,
    mut byte: impl FnMut(u8),
) -> Result<usize, Error> {
    let mut count = 0usize;
    let mut high = None;
    let total = Some(text.len() as u64);
    let mut processed = 0u64;
    progress(c, stage, 0, total);
    for chunk in text.as_bytes().chunks(CHUNK) {
        check_cancel(c)?;
        for &b in chunk {
            if high.is_none() && b.is_ascii_whitespace() {
                continue;
            }
            let n = hex_digit(b)?;
            if let Some(h) = high.take() {
                count = count.checked_add(1).ok_or(Error::Overflow)?;
                if count as u64 > limit {
                    return Err(Error::ResourceLimit {
                        requested: count as u64,
                        limit,
                    });
                }
                byte(h | n);
            } else {
                high = Some(n << 4);
            }
        }
        processed += chunk.len() as u64;
        progress(c, stage, processed, total);
    }
    check_cancel(c)?;
    if count == 0 || high.is_some() {
        return Err(Error::InvalidPattern);
    }
    Ok(count)
}
pub fn hex_pattern_length(text: &str) -> Result<u64, Error> {
    hex_text_pass(
        text,
        EDIT_LIMIT,
        Stage::ValidateHexText,
        &mut NoControl,
        |_| {},
    )
    .map(|n| n as u64)
}
pub(super) fn parse_bytes(text: &str, limit: u64, c: &mut dyn Control) -> Result<Vec<u8>, Error> {
    let count = hex_text_pass(text, limit, Stage::ValidateHexText, c, |_| {})?;
    let mut bytes = allocate_bytes(count)?;
    hex_text_pass(text, limit, Stage::DecodeHexText, c, |b| bytes.push(b))?;
    Ok(bytes)
}
fn bounds_for(
    old_len: u64,
    start: u64,
    len: u64,
    mode: EditMode,
) -> Result<(ByteRange, u64), Error> {
    if len == 0 {
        return Err(Error::InvalidRange);
    }
    let range = ByteRange::from_len(start, len)?;
    let bounds = ByteRange::from_len(0, old_len)?;
    let new_len = match mode {
        EditMode::Overwrite => {
            range.within(bounds)?;
            old_len
        }
        EditMode::Insert => {
            if start > old_len {
                return Err(Error::OutOfBounds {
                    requested: range,
                    bounds,
                });
            }
            old_len.checked_add(len).ok_or(Error::Overflow)?
        }
    };
    if new_len > EDIT_LIMIT {
        return Err(Error::ResourceLimit {
            requested: new_len,
            limit: EDIT_LIMIT,
        });
    }
    Ok((range, new_len))
}
#[derive(Clone)]
pub struct EditSnapshot {
    id: u64,
    version: u64,
    data: Arc<Vec<u8>>,
    original: Arc<Originals>,
    hex: Option<Arc<HexState>>,
}
impl Document {
    pub fn edit_snapshot(&self) -> Result<EditSnapshot, Error> {
        if !self.can_edit() {
            return Err(Error::EditUnavailable);
        }
        let (data, hex) = match &self.storage {
            Storage::Contiguous(data) => (data.clone(), None),
            Storage::EditableHex(hex) => (Arc::new(Vec::new()), Some(hex.clone())),
            _ => return Err(Error::EditUnavailable),
        };
        Ok(EditSnapshot {
            id: self.id,
            version: self.version,
            data,
            original: self.original.clone(),
            hex,
        })
    }
    /// Cheap capacity query for UI scheduling; unlike memory_usage this
    /// does not scan baseline slots.
    pub fn append_address(&self) -> u64 {
        match &self.storage {
            Storage::EditableHex(h) if h.geom.bounds.is_empty() => h.geom.anchor,
            _ => self.bounds.end(),
        }
    }
    pub fn edit_work_estimate(&self) -> u64 {
        match &self.storage {
            Storage::EditableHex(h) => h.work(),
            _ => 0,
        }
    }
    pub fn data_capacity(&self) -> u64 {
        match &self.storage {
            Storage::Contiguous(data) => data.capacity() as u64,
            _ => 0,
        }
    }
    pub fn memory_usage(&self) -> MemoryUsage {
        if let Storage::EditableHex(h) = &self.storage {
            return h.memory_usage();
        }
        if let Storage::Sparse(h) = &self.storage {
            return MemoryUsage {
                data_len: h.defined(),
                baseline_len: h.defined(),
                original_bytes: h.defined(),
                original_capacity: h.arena_capacity(),
                original_index_bytes: h.allocation_bytes() - h.arena_capacity(),
                ..MemoryUsage::default()
            };
        }
        let (len, cap) = match &self.storage {
            Storage::Contiguous(data) => (data.len() as u64, data.capacity() as u64),
            _ => (0, 0),
        };
        MemoryUsage {
            data_len: len,
            data_capacity: cap,
            baseline_len: self.original.base,
            original_blocks: self.original.count,
            original_bytes: self
                .original
                .slots
                .iter()
                .flatten()
                .map(|b| b.bytes.len() as u64)
                .sum(),
            original_capacity: self
                .original
                .slots
                .iter()
                .flatten()
                .map(|b| b.bytes.capacity() as u64)
                .sum(),
            original_index_bytes: (self.original.slots.capacity()
                * size_of::<Option<OriginalBlock>>()) as u64,
            sparse_run_count: 0,
            sparse_run_index_bytes: 0,
        }
    }
    pub fn validate_pattern(
        &self,
        id: u64,
        version: u64,
        start: u64,
        pattern_len: usize,
        len: u64,
        mode: EditMode,
    ) -> Result<(ByteRange, u64), Error> {
        self.edit_snapshot()?
            .validate_pattern(id, version, start, pattern_len, len, mode)
    }
    pub fn preview_resize(
        &self,
        id: u64,
        version: u64,
        request: EditRequest,
    ) -> Result<EditPreview, Error> {
        self.edit_snapshot()?
            .preview_resize(id, version, request, &mut NoControl)
    }
    pub fn preview_pattern(
        &self,
        id: u64,
        version: u64,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
    ) -> Result<EditPreview, Error> {
        self.edit_snapshot()?.preview_pattern(
            id,
            version,
            start,
            pattern,
            len,
            mode,
            &mut NoControl,
        )
    }
}
fn append_pattern(
    dst: &mut Vec<u8>,
    pattern: &[u8],
    len: usize,
    control: &mut dyn Control,
) -> Result<(), Error> {
    for base in (0..len).step_by(CHUNK) {
        check_cancel(control)?;
        let end = (base + CHUNK).min(len);
        if pattern.len() == 1 {
            dst.resize(dst.len() + end - base, pattern[0]);
        } else {
            dst.extend((base..end).map(|i| pattern[i % pattern.len()]));
        }
    }
    Ok(())
}
fn copy_bytes(source: &[u8], capacity: usize, control: &mut dyn Control) -> Result<Vec<u8>, Error> {
    let mut v = allocate_bytes(capacity)?;
    for chunk in source.chunks(CHUNK) {
        check_cancel(control)?;
        v.extend_from_slice(chunk);
    }
    Ok(v)
}
impl EditSnapshot {
    fn validate(&self, id: u64, version: u64) -> Result<(), Error> {
        if self.id != id || self.version != version {
            return Err(Error::StaleEdit);
        }
        Ok(())
    }
    pub fn preview_resize(
        &self,
        id: u64,
        version: u64,
        request: EditRequest,
        control: &mut dyn Control,
    ) -> Result<EditPreview, Error> {
        self.validate(id, version)?;
        check_cancel(control)?;
        if let Some(hex) = &self.hex {
            let EditRequest::Delete(range) = request else {
                return Err(Error::EditUnavailable);
            };
            return hex.preview(id, version, range, EditOperation::Delete, &[], control);
        }
        let old_len = self.data.len() as u64;
        let (operation, range, new_len) = request.validate(old_len)?;
        if let EditRequest::Expand { fill, .. } = request
            && !range.is_empty()
        {
            let mut result = self.preview_pattern(
                id,
                version,
                range.start,
                &[fill],
                range.len(),
                EditMode::Insert,
                control,
            )?;
            result.operation = operation;
            return Ok(result);
        }
        let excerpt = |data: &[u8]| -> Result<(Vec<u8>, Vec<u8>, u64), Error> {
            let head = data.len().min(16);
            let tail = (data.len() - head).min(16);
            let mut first = allocate_bytes(head)?;
            first.extend_from_slice(&data[..head]);
            let mut last = allocate_bytes(tail)?;
            last.extend_from_slice(&data[data.len() - tail..]);
            Ok((first, last, (data.len() - head - tail) as u64))
        };
        let (before_first, before_last, before_omitted) =
            excerpt(&self.data[range.start as usize..range.end as usize])?;
        let after = if range.is_empty() {
            &[][..]
        } else {
            &self.data[range.end as usize..]
        };
        let (first, last, omitted) = excerpt(after)?;
        let moved_bytes = after.len() as u64;
        let moved_range = if moved_bytes > 0 {
            Some(ByteRange::from_len(range.end, moved_bytes)?)
        } else {
            None
        };
        check_cancel(control)?;
        Ok(EditPreview {
            id,
            version,
            range,
            mode: operation.mode(),
            operation,
            old_len,
            new_len,
            changed_bytes: range.len(),
            moved_bytes,
            moved_range,
            before_first,
            before_last,
            before_omitted,
            history_payload_bytes: range.len(),
            first,
            last,
            omitted,
            pattern_sha256: [0; 32],
            sparse: None,
        })
    }
    pub fn prepare_resize(
        &self,
        id: u64,
        version: u64,
        request: EditRequest,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.prepare_resize_internal(id, version, request, true, control)
    }
    fn prepare_resize_internal(
        &self,
        id: u64,
        version: u64,
        request: EditRequest,
        replacement: bool,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.validate(id, version)?;
        check_cancel(control)?;
        if let Some(hex) = &self.hex {
            let EditRequest::Delete(range) = request else {
                return Err(Error::EditUnavailable);
            };
            return hex.prepare(id, version, range, EditOperation::Delete, &[], control);
        }
        let old_len = self.data.len() as u64;
        let (operation, range, new_len) = request.validate(old_len)?;
        if range.is_empty() {
            return Ok(PreparedEdit {
                id,
                version,
                mode: operation.mode(),
                operation,
                range,
                old_len,
                new_len,
                changed: false,
                splice: None,
                replacement: None,
                blocks: Vec::new(),
                entry: None,
                move_token: None,
                typing: None,
                mask: None,
                expected_evictions: None,
                replacement_summary: None,
                sparse: None,
            });
        }
        if let EditRequest::Expand { fill, .. } = request {
            let mut result = self.prepare_pattern_internal(
                id,
                version,
                range.start,
                &[fill],
                range.len(),
                EditMode::Insert,
                replacement,
                control,
            )?;
            result.operation = operation;
            return Ok(result);
        }
        let start = range.start as usize;
        let end = range.end as usize;
        let entry = Arc::new(copy_bytes(&self.data[start..end], end - start, control)?);
        let splice = Splice {
            start,
            removed: end - start,
            write: Arc::new(Vec::new()),
            write_len: 0,
        };
        self.prepare_splice(operation, range, splice, entry, replacement, None, control)
    }
    pub fn validate_pattern(
        &self,
        id: u64,
        version: u64,
        start: u64,
        pattern_len: usize,
        len: u64,
        mode: EditMode,
    ) -> Result<(ByteRange, u64), Error> {
        self.validate(id, version)?;
        if pattern_len == 0 {
            return Err(Error::InvalidPattern);
        }
        if let Some(hex) = &self.hex {
            return hex.validate(start, len, mode);
        }
        bounds_for(self.data.len() as u64, start, len, mode)
    }
    /// Revalidate the confirmed sparse preview once on the immutable snapshot
    /// before preparation, preserving the displayed content/hash contract.
    pub fn prepare_confirmed_sparse(
        &self,
        expected: &EditPreview,
        pattern: &[u8],
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.validate(expected.id, expected.version)?;
        let hex = self.hex.as_ref().ok_or(Error::EditUnavailable)?;
        if expected.operation != EditOperation::Delete && pattern.is_empty() {
            return Err(Error::InvalidPattern);
        }
        hex.prepare_confirmed(expected, pattern, control)
    }
    // Explicit identity, version, span and mode are part of the checked edit contract.
    #[allow(clippy::too_many_arguments)]
    pub fn preview_pattern(
        &self,
        id: u64,
        version: u64,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
        control: &mut dyn Control,
    ) -> Result<EditPreview, Error> {
        self.validate(id, version)?;
        if pattern.is_empty() {
            return Err(Error::InvalidPattern);
        }
        check_cancel(control)?;
        if let Some(hex) = &self.hex {
            let (range, _) = hex.validate(start, len, mode)?;
            return hex.preview(id, version, range, mode.into(), pattern, control);
        }
        let old_len = self.data.len() as u64;
        let (range, new_len) = bounds_for(old_len, start, len, mode)?;
        let changed_bytes = if mode == EditMode::Insert {
            len
        } else {
            let mut changed = 0u64;
            progress(control, Stage::PreviewEdit, 0, Some(len));
            for base in (0..len as usize).step_by(CHUNK) {
                check_cancel(control)?;
                let end = (base + CHUNK).min(len as usize);
                changed += (base..end)
                    .filter(|&i| self.data[start as usize + i] != pattern[i % pattern.len()])
                    .count() as u64;
                progress(control, Stage::PreviewEdit, end as u64, Some(len));
            }
            changed
        };
        let head = len.min(16) as usize;
        let tail = (len - head as u64).min(16) as usize;
        let mut first = allocate_bytes(head)?;
        first.extend((0..head).map(|i| pattern[i % pattern.len()]));
        let mut last = allocate_bytes(tail)?;
        last.extend((len as usize - tail..len as usize).map(|i| pattern[i % pattern.len()]));
        let (before_first, before_last, before_omitted) = if mode == EditMode::Overwrite {
            let start = start as usize;
            let end = start + len as usize;
            let mut before_first = allocate_bytes(head)?;
            before_first.extend_from_slice(&self.data[start..start + head]);
            let mut before_last = allocate_bytes(tail)?;
            before_last.extend_from_slice(&self.data[end - tail..end]);
            (before_first, before_last, len - head as u64 - tail as u64)
        } else {
            (Vec::new(), Vec::new(), 0)
        };
        let moved_bytes = if mode == EditMode::Insert {
            old_len - start
        } else {
            0
        };
        let moved_range = if moved_bytes > 0 {
            Some(ByteRange::from_len(start, moved_bytes)?)
        } else {
            None
        };
        let mut hasher = Sha256::new();
        for chunk in pattern.chunks(CHUNK) {
            check_cancel(control)?;
            hasher.update(chunk);
        }
        let pattern_sha256 = hasher.finalize().into();
        check_cancel(control)?;
        Ok(EditPreview {
            id,
            version,
            range,
            mode,
            operation: mode.into(),
            old_len,
            new_len,
            changed_bytes,
            moved_bytes,
            moved_range,
            before_first,
            before_last,
            before_omitted,
            history_payload_bytes: if changed_bytes == 0 { 0 } else { len },
            first,
            last,
            omitted: len - head as u64 - tail as u64,
            pattern_sha256,
            sparse: None,
        })
    }
    /// Long work prepares an independent data buffer and only necessary
    /// baseline updates. No live history or document state is touched.
    // Explicit identity, version, span and mode are part of the checked edit contract.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_pattern(
        &self,
        id: u64,
        version: u64,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.prepare_pattern_internal(id, version, start, pattern, len, mode, true, control)
    }
    // Explicit identity, version, span and mode are part of the checked edit contract.
    #[allow(clippy::too_many_arguments)]
    fn prepare_pattern_internal(
        &self,
        id: u64,
        version: u64,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
        replacement: bool,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.validate(id, version)?;
        if pattern.is_empty() {
            return Err(Error::InvalidPattern);
        }
        if let Some(hex) = &self.hex {
            let (range, _) = hex.validate(start, len, mode)?;
            return hex.prepare(id, version, range, mode.into(), pattern, control);
        }
        let old_len = self.data.len() as u64;
        let (range, new_len) = bounds_for(old_len, start, len, mode)?;
        check_cancel(control)?;
        let n = len as usize;
        let start = start as usize;
        if mode == EditMode::Overwrite {
            let mut changed = false;
            for base in (0..n).step_by(CHUNK) {
                check_cancel(control)?;
                if (base..(base + CHUNK).min(n))
                    .any(|i| self.data[start + i] != pattern[i % pattern.len()])
                {
                    changed = true;
                    break;
                }
            }
            if !changed {
                return Ok(PreparedEdit {
                    id,
                    version,
                    mode,
                    operation: mode.into(),
                    range,
                    old_len,
                    new_len,
                    changed: false,
                    splice: None,
                    replacement: None,
                    blocks: Vec::new(),
                    entry: None,
                    move_token: None,
                    typing: None,
                    mask: None,
                    expected_evictions: None,
                    replacement_summary: None,
                    sparse: None,
                });
            }
        }
        self.version.checked_add(1).ok_or(Error::Overflow)?;
        // An insert retains precisely inserted bytes, not the moved tail.
        // Overwrite retains one old exchange payload. Large pattern fills
        // do not allocate a second expanded pattern.
        let (removed, write, entry) = match mode {
            EditMode::Overwrite => {
                let old = copy_bytes(&self.data[start..start + n], n, control)?;
                let p = copy_bytes(
                    &pattern[..pattern.len().min(n)],
                    pattern.len().min(n),
                    control,
                )?;
                (n, Arc::new(p), Arc::new(old))
            }
            EditMode::Insert => {
                let mut inserted = allocate_bytes(n)?;
                append_pattern(&mut inserted, pattern, n, control)?;
                let inserted = Arc::new(inserted);
                (0, inserted.clone(), inserted)
            }
        };
        let splice = Splice {
            start,
            removed,
            write,
            write_len: n,
        };
        self.prepare_splice(
            mode.into(),
            range,
            splice,
            entry,
            replacement,
            None,
            control,
        )
    }
    fn plan_block(
        &self,
        index: usize,
        different: usize,
        blocks: &mut Vec<BlockChange>,
        control: &mut dyn Control,
    ) -> Result<(), Error> {
        let base = index * BLOCK;
        let existing = self.original.slots[index].as_ref();
        match (existing, different) {
            (Some(_), 0) => blocks.push(BlockChange::Remove(index)),
            (Some(b), n) if b.different != n => blocks.push(BlockChange::Count(index, n)),
            (None, n) if n > 0 => {
                let end = (base + BLOCK).min(self.original.base as usize);
                let bytes = copy_bytes(&self.data[base..end], end - base, control)?;
                blocks.push(BlockChange::Add(
                    index,
                    OriginalBlock {
                        bytes,
                        different: n,
                    },
                ));
            }
            _ => {}
        }
        Ok(())
    }
    // Explicit identity, version, span and mode are part of the checked edit contract.
    #[allow(clippy::too_many_arguments)]
    fn prepare_splice(
        &self,
        operation: EditOperation,
        range: ByteRange,
        splice: Splice,
        entry: Arc<Vec<u8>>,
        replacement: bool,
        move_token: Option<(u64, bool)>,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let old_len = self.data.len() as u64;
        let new_len = old_len
            .checked_sub(splice.removed as u64)
            .and_then(|n| n.checked_add(splice.write_len as u64))
            .ok_or(Error::Overflow)?;
        if new_len > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: new_len,
                limit: EDIT_LIMIT,
            });
        }
        self.version.checked_add(1).ok_or(Error::Overflow)?;
        // A pure tail removal needs no survivor copy when its existing
        // allocation remains within the established background spare limit.
        // Full clear and larger trims still release excess capacity via
        // replacement; commit verifies the old Vec is uniquely owned.
        let replacement = replacement
            && !(new_len > 0
                && splice.write_len == 0
                && splice.start + splice.removed == old_len as usize
                && self.data.capacity() <= (new_len as usize).saturating_add(1024 * 1024));
        let affected_end = if splice.removed == splice.write_len {
            splice.start + splice.write_len
        } else {
            old_len.max(new_len) as usize
        };
        let affected_end = affected_end.min(self.original.base as usize);
        let affected_start = splice.start.min(affected_end);
        let first = affected_start / BLOCK;
        let end = affected_end.div_ceil(BLOCK);
        let mut blocks = allocate(end - first)?;
        let baseline_work = (affected_end - affected_start) as u64;
        let total = baseline_work + if replacement { new_len } else { 0 };
        progress(control, Stage::PrepareEdit, 0, Some(total));
        for index in first..end {
            check_cancel(control)?;
            let base = index * BLOCK;
            let lo = base.max(affected_start);
            let hi = (base + BLOCK).min(affected_end);
            if hi <= lo {
                continue;
            }
            let existing = self.original.slots[index].as_ref();
            let mut different = existing.map_or(0, |b| b.different);
            for a in lo..hi {
                let old = self.data.get(a).copied();
                let baseline = existing.map_or_else(
                    || old.expect("missing baseline must be retained"),
                    |b| b.bytes[a - base],
                );
                let after = (a < new_len as usize).then(|| splice.byte_after(&self.data, a));
                match (old != Some(baseline), after != Some(baseline)) {
                    (true, false) => different -= 1,
                    (false, true) => different += 1,
                    _ => {}
                }
            }
            self.plan_block(index, different, &mut blocks, control)?;
            progress(
                control,
                Stage::PrepareEdit,
                (hi - affected_start) as u64,
                Some(total),
            );
        }
        let replacement = if replacement {
            // Small future appends should not require another full-length
            // background replacement. Retain at most 1 MiB of spare space,
            // including across long replay/overwrite, never beyond EDIT_LIMIT.
            let len = new_len as usize;
            let ceiling = len.saturating_add(1024 * 1024).min(EDIT_LIMIT as usize);
            let capacity = if len > self.data.capacity() {
                ceiling
            } else {
                self.data.capacity().min(ceiling)
            };
            let mut data = allocate_bytes(capacity)?;
            for chunk in self.data[..splice.start].chunks(CHUNK) {
                check_cancel(control)?;
                data.extend_from_slice(chunk);
                progress(
                    control,
                    Stage::PrepareEdit,
                    baseline_work + data.len() as u64,
                    Some(total),
                );
            }
            for base in (0..splice.write_len).step_by(CHUNK) {
                check_cancel(control)?;
                let end = (base + CHUNK).min(splice.write_len);
                if splice.write.len() == 1 {
                    data.resize(data.len() + end - base, splice.write[0]);
                } else {
                    data.extend((base..end).map(|i| splice.write[i % splice.write.len()]));
                }
                progress(
                    control,
                    Stage::PrepareEdit,
                    baseline_work + data.len() as u64,
                    Some(total),
                );
            }
            for chunk in self.data[splice.start + splice.removed..].chunks(CHUNK) {
                check_cancel(control)?;
                data.extend_from_slice(chunk);
                progress(
                    control,
                    Stage::PrepareEdit,
                    baseline_work + data.len() as u64,
                    Some(total),
                );
            }
            Some(Arc::new(data))
        } else {
            None
        };
        check_cancel(control)?;
        Ok(PreparedEdit {
            id: self.id,
            version: self.version,
            mode: operation.mode(),
            operation,
            range,
            old_len,
            new_len,
            changed: true,
            splice: Some(splice),
            replacement,
            blocks,
            entry: Some(entry),
            move_token,
            typing: None,
            mask: None,
            expected_evictions: None,
            replacement_summary: None,
            sparse: None,
        })
    }
}
struct Splice {
    start: usize,
    removed: usize,
    write: Arc<Vec<u8>>,
    write_len: usize,
}
impl Splice {
    fn byte_after(&self, old: &[u8], address: usize) -> u8 {
        if address < self.start {
            old[address]
        } else if address < self.start + self.write_len {
            self.write[(address - self.start) % self.write.len()]
        } else {
            old[address - self.write_len + self.removed]
        }
    }
    fn apply(self, data: &mut Vec<u8>, new_len: usize, mask: Option<&WriteMask>) {
        if let Some(mask) = mask {
            let mut at = 0;
            for r in mask.iter() {
                let end = at + r.len() as usize;
                data[r.start as usize..r.end as usize].copy_from_slice(&self.write[at..end]);
                at = end;
            }
            return;
        }
        let old_len = data.len();
        if new_len > old_len {
            data.resize(new_len, 0);
        }
        if self.removed != self.write_len {
            data.copy_within(
                self.start + self.removed..old_len,
                self.start + self.write_len,
            );
        }
        if self.write_len > 0 {
            if self.write.len() == 1 {
                data[self.start..self.start + self.write_len].fill(self.write[0]);
            } else {
                for (i, b) in data[self.start..self.start + self.write_len]
                    .iter_mut()
                    .enumerate()
                {
                    *b = self.write[i % self.write.len()];
                }
            }
        }
        data.truncate(new_len);
    }
}
pub struct PreparedEdit {
    id: u64,
    version: u64,
    mode: EditMode,
    operation: EditOperation,
    range: ByteRange,
    old_len: u64,
    new_len: u64,
    changed: bool,
    splice: Option<Splice>,
    replacement: Option<Arc<Vec<u8>>>,
    blocks: Vec<BlockChange>,
    entry: Option<Arc<Vec<u8>>>,
    move_token: Option<(u64, bool)>,
    typing: Option<u64>,
    sparse: Option<(Arc<HexState>, Arc<Exchange>)>,
    mask: Option<WriteMask>,
    expected_evictions: Option<usize>,
    replacement_summary: Option<ReplacementSummary>,
}
impl PreparedEdit {
    pub fn with_typing_time(mut self, ms: u64) -> Self {
        if self.expected_evictions.is_none()
            && self.replacement_summary.is_none()
            && self.range.len() == 1
            && self.move_token.is_none()
            && matches!(
                self.operation,
                EditOperation::Overwrite | EditOperation::Insert
            )
        {
            self.typing = Some(ms);
        }
        self
    }
}
pub struct HistoryMove {
    replacement_summary: Option<ReplacementSummary>,
    id: u64,
    sequence: u64,
    redo: bool,
    mode: EditMode,
    operation: EditOperation,
    range: ByteRange,
    payload: Arc<Vec<u8>>,
    sparse: Option<Arc<Exchange>>,
    mask: Option<WriteMask>,
}
impl HistoryMove {
    pub fn redo(&self) -> bool {
        self.redo
    }
    pub fn mode(&self) -> EditMode {
        self.mode
    }
    pub fn operation(&self) -> EditOperation {
        self.operation
    }
    pub fn range(&self) -> ByteRange {
        self.range
    }
    fn inserts(&self) -> bool {
        self.redo != self.operation.is_removal()
    }
    /// Estimated actual sparse bytes and exchange metadata, not address span.
    pub fn replacement_summary(&self) -> Option<ReplacementSummary> {
        self.replacement_summary
    }
    pub fn sparse_work_estimate(&self) -> Option<u64> {
        self.sparse.as_ref().map(|e| e.work(self.operation))
    }
    /// Checked resulting document length for this replay direction.
    pub fn resulting_len(&self, old_len: u64) -> Result<u64, Error> {
        if let Some(e) = &self.sparse {
            let (from, to) = if self.redo {
                (e.before, e.after)
            } else {
                (e.after, e.before)
            };
            if old_len != from.bounds.len() {
                return Err(Error::StaleEdit);
            }
            return Ok(to.bounds.len());
        }
        match (self.mode, self.inserts()) {
            (EditMode::Overwrite, _) => {
                bounds_for(
                    old_len,
                    self.range.start,
                    self.range.len(),
                    EditMode::Overwrite,
                )?;
                Ok(old_len)
            }
            (EditMode::Insert, true) => bounds_for(
                old_len,
                self.range.start,
                self.range.len(),
                EditMode::Insert,
            )
            .map(|(_, len)| len),
            (EditMode::Insert, false) => {
                self.range.within(ByteRange::from_len(0, old_len)?)?;
                old_len
                    .checked_sub(self.range.len())
                    .ok_or(Error::StaleEdit)
            }
        }
    }
    pub fn prepare(
        &self,
        snapshot: &EditSnapshot,
        version: u64,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.prepare_internal(snapshot, version, true, control)
    }
    fn prepare_internal(
        &self,
        snapshot: &EditSnapshot,
        version: u64,
        replacement: bool,
        control: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        snapshot.validate(self.id, version)?;
        check_cancel(control)?;
        if let Some(mask) = &self.mask {
            let mut p = if let Some(e) = &self.sparse {
                let hex = snapshot.hex.as_ref().ok_or(Error::StaleEdit)?;
                hex.replay_overlay(snapshot, mask, e, self.redo, control)?
            } else {
                snapshot.binary_overlay(mask, self.payload.clone(), replacement, control)?
            };
            p.move_token = Some((self.sequence, self.redo));
            p.replacement_summary = self.replacement_summary;
            return Ok(p);
        }
        if let Some(e) = &self.sparse {
            let hex = snapshot.hex.as_ref().ok_or(Error::StaleEdit)?;
            return hex.replay(
                self.id,
                version,
                self.operation,
                e,
                self.sequence,
                self.redo,
                control,
            );
        }
        let n = self.payload.len();
        let start = self.range.start as usize;
        let old_len = snapshot.data.len() as u64;
        self.resulting_len(old_len)?;
        let (splice, entry) = match (self.mode, self.inserts()) {
            (EditMode::Overwrite, _) => {
                let before = copy_bytes(
                    &snapshot.data[start..start + n],
                    self.payload.capacity(),
                    control,
                )?;
                (
                    Splice {
                        start,
                        removed: n,
                        write: self.payload.clone(),
                        write_len: n,
                    },
                    Arc::new(before),
                )
            }
            (EditMode::Insert, true) => (
                Splice {
                    start,
                    removed: 0,
                    write: self.payload.clone(),
                    write_len: n,
                },
                self.payload.clone(),
            ),
            (EditMode::Insert, false) => {
                // Check actual bytes in cancellable chunks before removing.
                for (actual, expected) in snapshot.data[start..start + n]
                    .chunks(CHUNK)
                    .zip(self.payload.chunks(CHUNK))
                {
                    check_cancel(control)?;
                    if actual != expected {
                        return Err(Error::StaleEdit);
                    }
                }
                (
                    Splice {
                        start,
                        removed: n,
                        write: Arc::new(Vec::new()),
                        write_len: 0,
                    },
                    self.payload.clone(),
                )
            }
        };
        snapshot.prepare_splice(
            self.operation,
            self.range,
            splice,
            entry,
            replacement,
            Some((self.sequence, self.redo)),
            control,
        )
    }
}

struct Entry {
    replacement_summary: Option<ReplacementSummary>,
    id: u64,
    start: u64,
    mode: EditMode,
    operation: EditOperation,
    exchange: Arc<Vec<u8>>,
    sparse: Option<Arc<Exchange>>,
    mask: Option<WriteMask>,
    redo: bool,
    sequence: u64,
    #[cfg(test)]
    cost_override: Option<u64>,
}
const ENTRY_OVERHEAD: u64 =
    (size_of::<Option<Entry>>() + size_of::<Vec<u8>>() + 2 * size_of::<usize>()) as u64;
impl Entry {
    fn range(&self) -> ByteRange {
        if let Some(e) = &self.sparse {
            return e.range;
        }
        if let Some(mask) = &self.mask {
            return ByteRange {
                start: self.start,
                end: mask.last().unwrap().end,
            };
        }
        ByteRange::from_len(self.start, self.exchange.len() as u64).expect("validated history")
    }
    fn cost(&self) -> u64 {
        #[cfg(test)]
        if let Some(cost) = self.cost_override {
            return cost;
        }
        ENTRY_OVERHEAD
            + mask_cost(&self.mask)
            + self
                .sparse
                .as_ref()
                .map_or(self.exchange.capacity() as u64, |e| e.cost())
    }
}
pub struct History {
    slots: [Option<Entry>; HISTORY_STEPS],
    sequence: u64,
    group: Option<(u64, u64, u64)>,
    #[cfg(test)]
    next_cost: Option<u64>,
    #[cfg(test)]
    fail_prepare: bool,
}
impl Default for History {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            sequence: 0,
            group: None,
            #[cfg(test)]
            next_cost: None,
            #[cfg(test)]
            fail_prepare: false,
        }
    }
}
impl History {
    pub fn break_group(&mut self) {
        self.group = None;
    }
    fn latest(&self, id: u64, redo: bool) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let e = e.as_ref()?;
                (e.id == id && e.redo == redo).then_some((i, e.sequence))
            })
            .max_by_key(|(_, seq)| *seq)
            .map(|(i, _)| i)
    }
    pub fn summary(&self, id: u64) -> HistorySummary {
        let mut s = HistorySummary::default();
        for e in self.slots.iter().flatten() {
            s.steps += 1;
            s.bytes += e.cost();
            if e.id == id {
                if e.redo { s.redo += 1 } else { s.undo += 1 }
            }
        }
        if let Some(e) = self.latest(id, false).and_then(|i| self.slots[i].as_ref()) {
            s.next_undo = Some(e.range());
            s.next_undo_replacement = e.replacement_summary;
            s.next_undo_mode = Some(e.mode);
            s.next_undo_operation = Some(e.operation);
            s.next_undo_defined = e
                .sparse
                .as_ref()
                .map(|x| (x.after.defined, x.before.defined));
        }
        if let Some(e) = self.latest(id, true).and_then(|i| self.slots[i].as_ref()) {
            s.next_redo = Some(e.range());
            s.next_redo_replacement = e.replacement_summary;
            s.next_redo_mode = Some(e.mode);
            s.next_redo_operation = Some(e.operation);
            s.next_redo_defined = e
                .sparse
                .as_ref()
                .map(|x| (x.before.defined, x.after.defined));
        }
        s
    }
    pub fn forget(&mut self, id: u64) {
        for slot in &mut self.slots {
            if slot.as_ref().is_some_and(|e| e.id == id) {
                *slot = None;
            }
        }
        if self.group.is_some_and(|g| g.0 == id) {
            self.break_group();
        }
    }
    fn validate(doc: &Document, id: u64, version: u64) -> Result<(), Error> {
        if doc.id != id || doc.version != version {
            return Err(Error::StaleEdit);
        }
        if !doc.can_edit() {
            return Err(Error::EditUnavailable);
        }
        Ok(())
    }
    pub fn apply_resize(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        request: EditRequest,
    ) -> Result<EditResult, Error> {
        let prepared = doc.edit_snapshot()?.prepare_resize_internal(
            id,
            version,
            request,
            false,
            &mut NoControl,
        )?;
        self.commit_prepared(doc, prepared)
    }
    pub fn overwrite(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        address: u64,
        byte: u8,
        completed_ms: u64,
    ) -> Result<EditResult, Error> {
        self.type_byte(
            doc,
            id,
            version,
            address,
            byte,
            EditMode::Overwrite,
            completed_ms,
        )
    }
    // Explicit identity, version, span and mode are part of the checked edit contract.
    #[allow(clippy::too_many_arguments)]
    pub fn type_byte(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        address: u64,
        byte: u8,
        mode: EditMode,
        completed_ms: u64,
    ) -> Result<EditResult, Error> {
        let prepared = doc
            .edit_snapshot()?
            .prepare_pattern_internal(
                id,
                version,
                address,
                &[byte],
                1,
                mode,
                false,
                &mut NoControl,
            )?
            .with_typing_time(completed_ms);
        self.commit_prepared(doc, prepared)
    }
    // Explicit identity, version, span and mode are part of the checked edit contract.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_pattern(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
    ) -> Result<EditResult, Error> {
        let prepared = doc.edit_snapshot()?.prepare_pattern_internal(
            id,
            version,
            start,
            pattern,
            len,
            mode,
            false,
            &mut NoControl,
        )?;
        self.commit_prepared(doc, prepared)
    }
    pub fn prepare_move(&self, id: u64, redo: bool) -> Result<HistoryMove, Error> {
        let item = self
            .latest(id, redo)
            .and_then(|i| self.slots[i].as_ref())
            .ok_or(Error::NoHistory)?;
        Ok(HistoryMove {
            replacement_summary: item.replacement_summary,
            id,
            sequence: item.sequence,
            redo,
            mode: item.mode,
            operation: item.operation,
            range: item.range(),
            payload: item.exchange.clone(),
            sparse: item.sparse.clone(),
            mask: item.mask.clone(),
        })
    }
    pub fn undo(&mut self, doc: &mut Document, id: u64, version: u64) -> Result<EditResult, Error> {
        self.move_sync(doc, id, version, false)
    }
    pub fn redo(&mut self, doc: &mut Document, id: u64, version: u64) -> Result<EditResult, Error> {
        self.move_sync(doc, id, version, true)
    }
    fn move_sync(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        redo: bool,
    ) -> Result<EditResult, Error> {
        Self::validate(doc, id, version)?;
        let prepared = self.prepare_move(id, redo)?.prepare_internal(
            &doc.edit_snapshot()?,
            version,
            false,
            &mut NoControl,
        )?;
        self.commit_prepared(doc, prepared)
    }
    fn plan_budget(
        &self,
        id: u64,
        replace: Option<usize>,
        moving: bool,
        cost: u64,
    ) -> Result<([bool; HISTORY_STEPS], usize), Error> {
        if cost > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested: cost,
                limit: HISTORY_BYTES,
            });
        }
        let mut remove = [false; HISTORY_STEPS];
        let mut steps = 1;
        let mut bytes = cost;
        for (i, e) in self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|e| (i, e)))
        {
            if replace == Some(i) || (!moving && e.id == id && e.redo) {
                remove[i] = true;
            } else {
                steps += 1;
                bytes = bytes.checked_add(e.cost()).ok_or(Error::Overflow)?;
            }
        }
        let mut evicted = 0;
        while steps > HISTORY_STEPS || bytes > HISTORY_BYTES {
            // Oldest current-stack sequence is necessarily a legal far end.
            let (i, e) = self
                .slots
                .iter()
                .enumerate()
                .filter_map(|(i, e)| (!remove[i]).then_some(e.as_ref()).flatten().map(|e| (i, e)))
                .min_by_key(|(_, e)| e.sequence)
                .ok_or(Error::Overflow)?;
            remove[i] = true;
            steps -= 1;
            bytes -= e.cost();
            evicted += 1;
        }
        Ok((remove, evicted))
    }
    /// Infallible common publication after format-specific preparation.
    fn publish_entry(
        &mut self,
        entry: Entry,
        remove: [bool; HISTORY_STEPS],
        sequence: u64,
        group: Option<(u64, u64, u64)>,
    ) {
        for (i, r) in remove.into_iter().enumerate() {
            if r {
                self.slots[i] = None;
            }
        }
        *self
            .slots
            .iter_mut()
            .find(|e| e.is_none())
            .expect("reserved history slot") = Some(entry);
        self.sequence = sequence;
        self.group = group;
    }

    /// Revalidate the document and current history at the commit boundary.
    /// The worker's departed snapshot must not retain mutable live storage.
    pub fn commit_prepared(
        &mut self,
        doc: &mut Document,
        mut p: PreparedEdit,
    ) -> Result<EditResult, Error> {
        Self::validate(doc, p.id, p.version)?;
        if doc.bounds.len() != p.old_len {
            return Err(Error::StaleEdit);
        }
        if !p.changed {
            self.break_group();
            return Ok(EditResult {
                replacement_summary: p.replacement_summary,
                range: p.range,
                version: p.version,
                changed: false,
                evicted: 0,
                mode: p.mode,
                operation: p.operation,
                old_len: p.old_len,
                new_len: p.new_len,
            });
        }
        let version = p.version.checked_add(1).ok_or(Error::Overflow)?;
        let sequence = self.sequence.checked_add(1).ok_or(Error::Overflow)?;
        let moving = p.move_token.is_some();
        let mut replace = None;
        if let Some((token, redo)) = p.move_token {
            let i = self.latest(p.id, redo).ok_or(Error::StaleEdit)?;
            if self.slots[i].as_ref().is_none_or(|e| {
                e.sequence != token || e.operation != p.operation || e.range() != p.range
            }) {
                return Err(Error::StaleEdit);
            }
            replace = Some(i);
        } else if let Some(time) = p.typing {
            replace = self.latest(p.id, false).filter(|&i| {
                let e = self.slots[i].as_ref().unwrap();
                e.operation == p.operation
                    && e.range().end() == p.range.start
                    && self.group.is_some_and(|(id, seq, t)| {
                        id == p.id
                            && seq == e.sequence
                            && time.checked_sub(t).is_some_and(|dt| dt <= 1000)
                    })
            });
        }
        let old = replace.and_then(|i| self.slots[i].as_ref());
        if let Some((state, exchange)) = p.sparse.take() {
            let mut exchange = exchange;
            if !moving && let Some(e) = old {
                exchange = Arc::new(
                    e.sparse
                        .as_ref()
                        .ok_or(Error::StaleEdit)?
                        .merge(&exchange)?,
                );
            }
            let cost = ENTRY_OVERHEAD + exchange.cost() + mask_cost(&p.mask);
            #[cfg(test)]
            let cost = if moving {
                old.and_then(|e| e.cost_override).unwrap_or(cost)
            } else {
                self.next_cost.unwrap_or(cost)
            };
            if moving && cost != old.expect("history move").cost() {
                return Err(Error::Allocation { requested: cost });
            }
            let (remove, evicted) = self.plan_budget(p.id, replace, moving, cost)?;
            if p.expected_evictions.is_some_and(|n| n != evicted) {
                return Err(Error::StaleEdit);
            }
            #[cfg(test)]
            if self.fail_prepare {
                return Err(Error::Allocation { requested: cost });
            }
            let entry_sequence = if moving {
                sequence
            } else {
                old.map_or(sequence, |e| e.sequence)
            };
            let entry = Entry {
                replacement_summary: p.replacement_summary,
                id: p.id,
                start: exchange.range.start(),
                mode: p.mode,
                operation: p.operation,
                exchange: Arc::new(Vec::new()),
                sparse: Some(exchange),
                mask: p.mask,
                redo: p.move_token.is_some_and(|(_, redo)| !redo),
                sequence: entry_sequence,
                #[cfg(test)]
                cost_override: if moving {
                    old.and_then(|e| e.cost_override)
                } else {
                    self.next_cost
                },
            };
            if !matches!(doc.storage, Storage::EditableHex(_)) {
                return Err(Error::StaleEdit);
            }
            doc.bounds = state.geom.bounds;
            doc.defined = state.geom.defined;
            doc.version = version;
            doc.storage = Storage::EditableHex(state);
            let group = p
                .typing
                .filter(|_| !moving)
                .map(|ms| (p.id, entry_sequence, ms));
            self.publish_entry(entry, remove, sequence, group);
            return Ok(EditResult {
                replacement_summary: p.replacement_summary,
                range: p.range,
                version,
                changed: true,
                evicted,
                mode: p.mode,
                operation: p.operation,
                old_len: p.old_len,
                new_len: p.new_len,
            });
        }
        let mut payload = p.entry.take().expect("prepared payload");
        let mut reused = false;
        let start = if moving {
            p.range.start
        } else {
            old.map_or(p.range.start, |e| e.start)
        };
        let entry_sequence = if moving {
            sequence
        } else {
            old.map_or(sequence, |e| e.sequence)
        };
        // Reserve merge growth before discarding the original entry. For
        // small typing batches with reusable unique capacity, extend only
        // during the infallible final publication.
        let capacity = if !moving && let Some(e) = old {
            let needed = e
                .exchange
                .len()
                .checked_add(payload.len())
                .ok_or(Error::Overflow)?;
            if needed as u64 > HISTORY_BYTES - ENTRY_OVERHEAD {
                return Err(Error::ResourceLimit {
                    requested: needed as u64 + ENTRY_OVERHEAD,
                    limit: HISTORY_BYTES,
                });
            }
            if e.exchange.capacity() >= needed && Arc::strong_count(&e.exchange) == 1 {
                reused = true;
                e.exchange.capacity()
            } else {
                let target = needed
                    .next_power_of_two()
                    .min((HISTORY_BYTES - ENTRY_OVERHEAD) as usize);
                let mut data = allocate_bytes(target)?;
                data.extend_from_slice(&e.exchange);
                data.extend_from_slice(&payload);
                payload = Arc::new(data);
                payload.capacity()
            }
        } else {
            payload.capacity()
        };
        let cost = ENTRY_OVERHEAD + capacity as u64 + mask_cost(&p.mask);
        #[cfg(test)]
        let cost = if moving {
            old.and_then(|e| e.cost_override).unwrap_or(cost)
        } else {
            self.next_cost.unwrap_or(cost)
        };
        // A replay never needs to evict more history merely because it moves
        // direction. The exchange is prepared with the same capacity.
        if moving && cost != old.unwrap().cost() {
            return Err(Error::Allocation { requested: cost });
        }
        let (remove, evicted) = self.plan_budget(p.id, replace, moving, cost)?;
        if p.expected_evictions.is_some_and(|n| n != evicted) {
            return Err(Error::StaleEdit);
        }
        #[cfg(test)]
        let cost_override = if moving {
            old.and_then(|e| e.cost_override)
        } else {
            self.next_cost
        };
        #[cfg(test)]
        if self.fail_prepare {
            return Err(Error::Allocation { requested: cost });
        }
        let Storage::Contiguous(data) = &mut doc.storage else {
            return Err(Error::EditUnavailable);
        };
        let original = Arc::get_mut(&mut doc.original).ok_or(Error::StaleEdit)?;
        // All remaining fallible allocations occur before publishing data.
        // Synchronous small growth reserves only the document's actual Vec.
        if p.replacement.is_none() {
            let bytes = Arc::get_mut(data).ok_or(Error::StaleEdit)?;
            let new_len = p.new_len as usize;
            if new_len > bytes.capacity() {
                let target = new_len
                    .max(bytes.capacity().saturating_mul(2))
                    .min(EDIT_LIMIT as usize);
                allocation(target as u64)?;
                bytes
                    .try_reserve_exact(target - bytes.len())
                    .map_err(|_| Error::Allocation {
                        requested: target as u64,
                    })?;
            }
        }
        // Final commit: no new allocations, no I/O and no callbacks.
        if let Some(replacement) = p.replacement.take() {
            *data = replacement;
        } else {
            p.splice.take().expect("prepared splice").apply(
                Arc::get_mut(data).expect("checked exclusive data"),
                p.new_len as usize,
                p.mask.as_ref(),
            );
        }
        original.apply(p.blocks);
        if reused {
            let mut exchange = self.slots[replace.expect("merged index")]
                .take()
                .unwrap()
                .exchange;
            Arc::get_mut(&mut exchange)
                .expect("unique reusable history")
                .extend_from_slice(&payload);
            payload = exchange;
        }
        let redo = p.move_token.is_some_and(|(_, redo)| !redo);
        let entry = Entry {
            replacement_summary: p.replacement_summary,
            id: p.id,
            start,
            mode: p.mode,
            operation: p.operation,
            exchange: payload,
            sparse: None,
            mask: p.mask,
            redo,
            sequence: entry_sequence,
            #[cfg(test)]
            cost_override,
        };
        let group = p
            .typing
            .filter(|_| !moving)
            .map(|ms| (p.id, entry_sequence, ms));
        self.publish_entry(entry, remove, sequence, group);
        doc.version = version;
        doc.defined = p.new_len;
        doc.bounds = ByteRange {
            start: 0,
            end: p.new_len,
        };
        Ok(EditResult {
            replacement_summary: p.replacement_summary,
            range: p.range,
            version,
            changed: true,
            evicted,
            mode: p.mode,
            operation: p.operation,
            old_len: p.old_len,
            new_len: p.new_len,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    const M: u64 = 1024 * 1024;
    fn open(temp: &Temp, name: &str, bytes: &[u8]) -> Document {
        Document::open(temp.write(name, bytes), OpenOptions::default()).unwrap()
    }
    fn put(h: &mut History, d: &mut Document, a: u64, v: u8, t: u64) -> Result<EditResult, Error> {
        {
            let id = d.id();
            let ver = d.version();
            h.overwrite(d, id, ver, a, v, t)
        }
    }
    fn undo(h: &mut History, d: &mut Document) -> EditResult {
        {
            let id = d.id();
            let ver = d.version();
            h.undo(d, id, ver).unwrap()
        }
    }
    fn redo(h: &mut History, d: &mut Document) -> EditResult {
        {
            let id = d.id();
            let ver = d.version();
            h.redo(d, id, ver).unwrap()
        }
    }
    fn byte(d: &Document, a: u64) -> u8 {
        d.editable_byte(a).unwrap()
    }
    fn separate(h: &mut History, d: &mut Document, a: u64, v: u8, cost: u64) {
        h.break_group();
        h.next_cost = Some(cost);
        put(h, d, a, v, 0).unwrap();
    }
    #[test]
    fn original_block_reuses_storage_and_prepare_failures_are_atomic() {
        let temp = Temp::new();
        let mut d = open(&temp, "full-map.bin", &[0; 32]);
        let mut h = History::default();
        put(&mut h, &mut d, 0, 1, 0).unwrap();
        for byte in 1..32 {
            h.break_group();
            put(&mut h, &mut d, byte, 1, byte).unwrap();
        }
        let capacity = d.memory_usage().original_capacity;
        assert_eq!(capacity, 32);
        assert_eq!(d.memory_usage().original_blocks, 1);
        h.break_group();
        let before = h.summary(d.id());
        let version = d.version();
        h.fail_prepare = true;
        assert!(put(&mut h, &mut d, 0, 2, 100).is_err());
        h.fail_prepare = false;
        assert_eq!(d.memory_usage().original_capacity, capacity);
        assert_eq!(h.summary(d.id()), before);
        assert_eq!(d.version(), version);
        assert_eq!(byte(&d, 0), 1);
        put(&mut h, &mut d, 0, 2, 100).unwrap();
        assert_eq!(d.memory_usage().original_capacity, capacity);
        assert_eq!(d.original.baseline(0), Some(0));
        for redoing in [false, true] {
            let state = h.summary(d.id());
            let version = d.version();
            let id = d.id();
            let value = byte(&d, 0);
            h.fail_prepare = true;
            assert!(
                if redoing {
                    h.redo(&mut d, id, version)
                } else {
                    h.undo(&mut d, id, version)
                }
                .is_err()
            );
            h.fail_prepare = false;
            assert_eq!(h.summary(d.id()), state);
            assert_eq!(d.version(), version);
            assert_eq!(byte(&d, 0), value);
            assert_eq!(d.memory_usage().original_capacity, capacity);
            assert_eq!(d.original.baseline(0), Some(0));
            if !redoing {
                undo(&mut h, &mut d);
                assert_eq!(byte(&d, 0), 1);
            }
        }
        redo(&mut h, &mut d);
        assert_eq!(byte(&d, 0), 2);
        assert_eq!(d.memory_usage().original_capacity, capacity);
        put(&mut h, &mut d, 0, 0, 101).unwrap();
        assert!(!d.modified_at(0));
        assert_eq!(d.memory_usage().original_blocks, 1);
        undo(&mut h, &mut d);
        assert_eq!(d.original.baseline(0), Some(0));
        assert_eq!(byte(&d, 0), 2);
        redo(&mut h, &mut d);
        assert!(!d.modified_at(0));
        assert_eq!(
            std::fs::read(d.source_opt().unwrap().path()).unwrap(),
            [0; 32]
        );
    }

    #[test]
    fn single_byte_bounds_version_permissions_and_original() {
        let temp = Temp::new();
        let path = temp.write("ten.bin", (0..10u8).collect::<Vec<_>>());
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let source = d.source_opt().unwrap().clone();
        let mut h = History::default();
        for a in [10, u64::MAX] {
            assert!(put(&mut h, &mut d, a, 0xaa, 0).is_err());
        }
        let id = d.id();
        let version = d.version();
        assert!(matches!(
            h.overwrite(&mut d, id ^ u64::MAX, version, 9, 0xaa, 0),
            Err(Error::StaleEdit)
        ));
        assert!(matches!(
            h.overwrite(&mut d, id, version + 1, 9, 0xaa, 0),
            Err(Error::StaleEdit)
        ));
        assert_eq!(d.version(), 0);
        assert!(!d.modified());
        assert_eq!(
            d.bounds()
                .displayed_groups(crate::AddressUnit::FourBytes, 1, 2)
                .unwrap(),
            ByteRange::new(4, 10).unwrap()
        );
        let r = put(&mut h, &mut d, 9, 0xaa, 0).unwrap();
        assert_eq!(r.version, 1);
        assert_eq!(r.range, ByteRange::new(9, 10).unwrap());
        assert!(d.modified_at(9));
        assert_eq!(byte(&d, 9), 0xaa);
        let current = d.version();
        let history = h.summary(id);
        assert!(matches!(
            h.overwrite(&mut d, id, version, 9, 0xbb, 0),
            Err(Error::StaleEdit)
        ));
        assert!(matches!(
            h.undo(&mut d, id ^ u64::MAX, current),
            Err(Error::StaleEdit)
        ));
        assert_eq!(d.version(), current);
        assert_eq!(h.summary(id), history);
        assert_eq!(byte(&d, 9), 0xaa);
        undo(&mut h, &mut d);
        assert_eq!(d.version(), 2);
        assert!(!d.modified());
        redo(&mut h, &mut d);
        assert_eq!(d.version(), 3);
        assert!(d.modified());
        assert_eq!(
            (0..10).map(|a| byte(&d, a)).collect::<Vec<_>>(),
            vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 0xaa]
        );
        assert!(d.source_opt().unwrap().same_snapshot(&source));
        assert_eq!(std::fs::read(path).unwrap(), (0..10u8).collect::<Vec<_>>());
        for (name, content, format, read_only) in [
            ("a.otp", vec![0; 4], Format::Binary, false),
            ("b.fpga", vec![0; 4], Format::Binary, false),
            ("readonly.bin", vec![0; 4], Format::Binary, true),
            (
                "a.hex",
                b":01000000FF00\n:00000001FF\n".to_vec(),
                Format::IntelHex,
                false,
            ),
            (
                "readonly.hex",
                b":01000000FF00\n:00000001FF\n".to_vec(),
                Format::IntelHex,
                true,
            ),
        ] {
            let p = temp.write(name, &content);
            let mut x = Document::open(
                &p,
                OpenOptions {
                    format: FormatChoice::Explicit(format),
                    read_only,
                },
            )
            .unwrap();
            let expected = !read_only;
            assert_eq!(put(&mut h, &mut x, 0, 0xa5, 0).is_ok(), expected);
            assert_eq!(x.modified(), expected);
            assert_eq!(std::fs::read(p).unwrap(), content);
            if !expected {
                assert!(matches!(
                    {
                        let id = x.id();
                        let v = x.version();
                        h.undo(&mut x, id, v)
                    },
                    Err(Error::EditUnavailable)
                ));
            }
        }
        let mut empty = open(&temp, "empty.bin", &[]);
        assert!(put(&mut h, &mut empty, 0, 1, 0).is_err());
        let mut one = open(&temp, "one.bin", &[0]);
        put(&mut h, &mut one, 0, 1, 0).unwrap();
        assert_eq!(byte(&one, 0), 1);
        let version = one.version;
        one.version = u64::MAX;
        assert!(matches!(
            put(&mut h, &mut one, 0, 2, 0),
            Err(Error::Overflow)
        ));
        assert_eq!(byte(&one, 0), 1);
        one.version = version;
    }
    #[test]
    fn count_ceiling_and_cross_document_stack_edges() {
        let temp = Temp::new();
        let mut a = open(&temp, "a.bin", &[0; 201]);
        let mut h = History::default();
        for i in 0..201 {
            h.break_group();
            let r = put(&mut h, &mut a, i, 1, i).unwrap();
            assert_eq!(r.evicted, usize::from(i == 200));
        }
        assert_eq!(h.summary(a.id()).steps, 200);
        for _ in 0..200 {
            undo(&mut h, &mut a);
        }
        assert_eq!(byte(&a, 0), 1);
        assert!((1..201).all(|i| byte(&a, i) == 0));
        assert!(a.modified());
        h.forget(a.id());
        assert_eq!(h.summary(a.id()).steps, 0);
        let mut a = open(&temp, "aa.bin", &[0; 101]);
        let mut b = open(&temp, "bb.bin", &[0; 101]);
        for d in [&mut a, &mut b] {
            for i in 0..100 {
                h.break_group();
                put(&mut h, d, i, 1, i).unwrap();
            }
        }
        for _ in 0..10 {
            undo(&mut h, &mut b);
        }
        assert_eq!(h.summary(b.id()).redo, 10);
        assert_eq!(h.summary(a.id()).steps, 200);
        let r = put(&mut h, &mut a, 100, 1, 0).unwrap();
        assert_eq!(r.evicted, 1);
        assert_eq!(h.summary(a.id()).undo, 100);
        assert_eq!((h.summary(b.id()).undo, h.summary(b.id()).redo), (90, 10));
        for _ in 0..10 {
            redo(&mut h, &mut b);
        }
        assert!((0..100).all(|i| byte(&b, i) == 1));
        for _ in 0..100 {
            undo(&mut h, &mut a);
        }
        assert_eq!(byte(&a, 0), 1);
        assert!((1..101).all(|i| byte(&a, i) == 0));
    }
    #[test]
    fn simulated_cost_eviction_undo_redo_and_reentry_order() {
        let temp = Temp::new();
        for reversed in [false, true] {
            let mut h = History::default();
            let mut a = open(&temp, "a.bin", &[0]);
            let mut b = open(&temp, "b.bin", &[0]);
            separate(&mut h, &mut a, 0, 0x11, 100 * M);
            separate(&mut h, &mut a, 0, 0x22, 180 * M);
            if reversed {
                undo(&mut h, &mut a);
                undo(&mut h, &mut a);
            }
            separate(&mut h, &mut b, 0, 0x33, 240 * M);
            assert_eq!(
                h.summary(a.id()).bytes,
                if reversed { 340 * M } else { 420 * M }
            );
            if reversed {
                assert_eq!(h.summary(a.id()).redo, 1);
                redo(&mut h, &mut a);
                assert_eq!(byte(&a, 0), 0x11);
            } else {
                assert_eq!(h.summary(a.id()).undo, 1);
                undo(&mut h, &mut a);
                assert_eq!(byte(&a, 0), 0x11);
                redo(&mut h, &mut a);
                assert_eq!(byte(&a, 0), 0x22);
            }
        }
        let mut h = History::default();
        let mut a = open(&temp, "a.bin", &[0]);
        let mut b = open(&temp, "b.bin", &[0]);
        let mut c = open(&temp, "c.bin", &[0]);
        separate(&mut h, &mut a, 0, 1, 100 * M);
        separate(&mut h, &mut b, 0, 2, 180 * M);
        undo(&mut h, &mut a);
        separate(&mut h, &mut c, 0, 3, 240 * M);
        assert_eq!(h.summary(a.id()).bytes, 340 * M);
        assert_eq!(h.summary(b.id()).undo, 0);
        assert_eq!(h.summary(a.id()).redo, 1);
        redo(&mut h, &mut a);
        assert_eq!(byte(&a, 0), 1);
    }
    #[test]
    fn failed_prepare_and_budget_leave_all_history_and_data_reachable() {
        let temp = Temp::new();
        let mut a = open(&temp, "a.bin", &[0; 2]);
        let mut b = open(&temp, "b.bin", &[0; 2]);
        let mut h = History::default();
        separate(&mut h, &mut a, 0, 1, 100 * M);
        separate(&mut h, &mut b, 0, 2, 100 * M);
        undo(&mut h, &mut a);
        undo(&mut h, &mut b);
        let sa = h.summary(a.id());
        let sb = h.summary(b.id());
        let ver = a.version();
        assert!(!put(&mut h, &mut a, 0, 0, 0).unwrap().changed);
        h.fail_prepare = true;
        assert!(put(&mut h, &mut a, 0, 3, 0).is_err());
        h.fail_prepare = false;
        h.next_cost = Some(HISTORY_BYTES + 1);
        assert!(put(&mut h, &mut a, 0, 3, 0).is_err());
        assert_eq!(h.summary(a.id()), sa);
        assert_eq!(h.summary(b.id()), sb);
        assert_eq!(byte(&a, 0), 0);
        assert_eq!(a.version(), ver);
        h.next_cost = Some(100 * M);
        put(&mut h, &mut a, 0, 3, 0).unwrap();
        assert_eq!(h.summary(a.id()).redo, 0);
        assert_eq!(h.summary(b.id()).redo, 1);
        redo(&mut h, &mut b);
        assert_eq!(byte(&b, 0), 2);
        let mut h = History::default();
        let mut a = open(&temp, "c.bin", &[0; 2]);
        let mut b = open(&temp, "d.bin", &[0; 2]);
        separate(&mut h, &mut a, 0, 0x11, 100 * M);
        separate(&mut h, &mut a, 0, 0x22, 180 * M);
        let before = h.summary(a.id());
        h.next_cost = Some(240 * M);
        h.fail_prepare = true;
        assert!(put(&mut h, &mut b, 0, 0x33, 0).is_err());
        assert_eq!(h.summary(a.id()), before);
        assert_eq!(byte(&b, 0), 0);
        h.fail_prepare = false;
        let mut h = History::default();
        separate(&mut h, &mut a, 0, 0x55, HISTORY_BYTES);
        assert_eq!(h.summary(a.id()).bytes, HISTORY_BYTES);
        let before = h.summary(a.id());
        h.fail_prepare = true;
        assert!(put(&mut h, &mut a, 1, 0x33, 1).is_err());
        assert_eq!(h.summary(a.id()), before);
        assert_eq!(byte(&a, 1), 0);
        h.fail_prepare = false;
        h.next_cost = Some(HISTORY_BYTES + 1);
        assert!(put(&mut h, &mut a, 1, 0x33, 1).is_err());
        assert_eq!(h.summary(a.id()).steps, 1);
        assert_eq!(byte(&a, 1), 0);
        h.fail_prepare = true;
        assert!(
            {
                let id = a.id;
                let v = a.version;
                h.undo(&mut a, id, v)
            }
            .is_err()
        );
        assert_eq!(byte(&a, 0), 0x55);
        h.fail_prepare = false;
        undo(&mut h, &mut a);
        assert_eq!(byte(&a, 0), 0x22);
    }
    #[test]
    fn typing_time_boundaries_actual_cost_and_dirty_baseline() {
        let temp = Temp::new();
        for (time, steps) in [(999, 1), (1000, 1), (1001, 2)] {
            let mut d = open(&temp, "timing.bin", &[0; 4]);
            let mut h = History::default();
            put(&mut h, &mut d, 0, 1, 0).unwrap();
            put(&mut h, &mut d, 1, 2, time).unwrap();
            assert_eq!(h.summary(d.id()).steps, steps);
            assert_eq!(d.version(), 2);
        }
        let mut d = open(&temp, "c.bin", &[0; 4]);
        let mut h = History::default();
        for (i, t) in [0, 900, 1800].into_iter().enumerate() {
            put(&mut h, &mut d, i as u64, (i + 1) as u8, t).unwrap();
        }
        assert_eq!(h.summary(d.id()).steps, 1);
        let actual = h
            .slots
            .iter()
            .flatten()
            .map(|e| ENTRY_OVERHEAD + e.exchange.capacity() as u64)
            .sum::<u64>();
        assert_eq!(h.summary(d.id()).bytes, actual);
        undo(&mut h, &mut d);
        assert!(!d.modified());
        assert_eq!(h.summary(d.id()).bytes, actual);
        redo(&mut h, &mut d);
        assert!(d.modified());
        h.break_group();
        put(&mut h, &mut d, 3, 4, 1801).unwrap();
        assert_eq!(h.summary(d.id()).steps, 2);
        h.break_group();
        put(&mut h, &mut d, 3, 0, 1802).unwrap();
        assert!(!d.modified_at(3));
        assert!(d.modified());
        undo(&mut h, &mut d);
        assert!(d.modified_at(3));
        undo(&mut h, &mut d);
        undo(&mut h, &mut d);
        assert!(!d.modified());
        h.forget(d.id());
        assert_eq!(h.summary(d.id()).bytes, 0);
    }
}

#[cfg(test)]
mod stage3b_tests {
    use super::*;
    use crate::test_support::{Temp, rss};
    fn file(temp: &Temp, name: &str, bytes: &[u8]) -> Document {
        Document::open(temp.write(name, bytes), OpenOptions::default()).unwrap()
    }
    fn bytes(doc: &Document) -> Vec<u8> {
        (0..doc.bounds.len())
            .map(|a| doc.editable_byte(a).unwrap())
            .collect()
    }
    fn batch(
        h: &mut History,
        d: &mut Document,
        start: u64,
        p: &[u8],
        len: u64,
        mode: EditMode,
    ) -> Result<EditResult, Error> {
        h.apply_pattern(d, d.id(), d.version(), start, p, len, mode)
    }
    fn undo(h: &mut History, d: &mut Document) -> Result<EditResult, Error> {
        h.undo(d, d.id(), d.version())
    }
    fn redo(h: &mut History, d: &mut Document) -> Result<EditResult, Error> {
        h.redo(d, d.id(), d.version())
    }
    fn verify(doc: &Document, expected: &[u8], base: &[u8]) {
        assert_eq!(bytes(doc), expected);
        let marks = (0..expected.len())
            .map(|i| base.get(i) != Some(&expected[i]))
            .collect::<Vec<_>>();
        for (a, &mark) in marks.iter().enumerate() {
            assert_eq!(doc.modified_at(a as u64), mark, "byte {a:#x}");
        }
        assert!(!doc.modified_at(expected.len() as u64));
        assert_eq!(
            doc.modified(),
            doc.source_opt().is_none() || expected != base
        );
        assert_eq!(doc.memory_usage().baseline_len, base.len() as u64);
        let expected_blocks = marks[..marks.len().min(base.len())]
            .chunks(BLOCK)
            .filter(|c| c.iter().any(|&m| m))
            .count();
        assert_eq!(doc.memory_usage().original_blocks, expected_blocks);
    }
    fn resize(
        h: &mut History,
        d: &mut Document,
        request: EditRequest,
    ) -> Result<EditResult, Error> {
        h.apply_resize(d, d.id(), d.version(), request)
    }
    fn assert_shortened(d: &Document, expected: &[u8], base: &[u8]) {
        assert_eq!(bytes(d), expected);
        assert_eq!(d.bounds.len(), expected.len() as u64);
        for (i, &b) in expected.iter().enumerate() {
            assert_eq!(d.modified_at(i as u64), base.get(i) != Some(&b));
        }
        assert!(!d.modified_at(expected.len() as u64));
        let blocks = base
            .chunks(BLOCK)
            .enumerate()
            .filter(|(index, chunk)| {
                chunk
                    .iter()
                    .enumerate()
                    .any(|(offset, b)| expected.get(index * BLOCK + offset) != Some(b))
            })
            .count();
        assert_eq!(d.memory_usage().original_blocks, blocks);
        assert_eq!(d.modified(), d.source_opt().is_none() || expected != base);
    }
    #[test]
    fn resize_exact_delete_crop_expand_and_source_baseline() {
        let temp = Temp::new();
        let base = [0, 1, 2, 3, 4];
        let mut d = file(&temp, "resize.bin", &base);
        let mut h = History::default();
        let delete = EditRequest::Delete(ByteRange::from_len(1, 3).unwrap());
        let preview = d.preview_resize(d.id(), d.version(), delete).unwrap();
        assert_eq!(
            (
                preview.operation,
                preview.changed_bytes,
                preview.moved_bytes,
                preview.history_payload_bytes
            ),
            (EditOperation::Delete, 3, 1, 3)
        );
        assert_eq!(preview.before_first, [1, 2, 3]);
        assert_eq!(preview.first, [4]);
        assert_eq!(
            resize(&mut h, &mut d, delete).unwrap().operation,
            EditOperation::Delete
        );
        assert_shortened(&d, &[0, 4], &base);
        undo(&mut h, &mut d).unwrap();
        assert_shortened(&d, &base, &base);
        redo(&mut h, &mut d).unwrap();
        assert_shortened(&d, &[0, 4], &base);
        undo(&mut h, &mut d).unwrap();
        resize(
            &mut h,
            &mut d,
            EditRequest::Expand {
                target: 7,
                fill: 0xff,
            },
        )
        .unwrap();
        assert_shortened(&d, &[0, 1, 2, 3, 4, 255, 255], &base);
        resize(&mut h, &mut d, EditRequest::Crop { target: 3 }).unwrap();
        assert_shortened(&d, &[0, 1, 2], &base);
        resize(&mut h, &mut d, EditRequest::Crop { target: 0 }).unwrap();
        assert_shortened(&d, &[], &base);
        batch(&mut h, &mut d, 0, &[0xaa, 0xbb], 2, EditMode::Insert).unwrap();
        assert_shortened(&d, &[0xaa, 0xbb], &base);
        undo(&mut h, &mut d).unwrap();
        assert_shortened(&d, &[], &base);
        resize(
            &mut h,
            &mut d,
            EditRequest::Expand {
                target: 2,
                fill: 0xff,
            },
        )
        .unwrap();
        assert_shortened(&d, &[255, 255], &base);
        let before = h.summary(d.id());
        let version = d.version();
        for request in [
            EditRequest::Crop { target: 3 },
            EditRequest::Expand { target: 1, fill: 0 },
            EditRequest::Delete(ByteRange::from_len(2, 1).unwrap()),
            EditRequest::Delete(ByteRange::from_len(0, 0).unwrap()),
            EditRequest::Expand {
                target: u64::MAX,
                fill: 0,
            },
        ] {
            assert!(resize(&mut h, &mut d, request).is_err());
        }
        for request in [
            EditRequest::Crop { target: 2 },
            EditRequest::Expand { target: 2, fill: 0 },
        ] {
            let p = d.preview_resize(d.id(), version, request).unwrap();
            assert!(p.range.is_empty());
            assert_eq!(p.history_payload_bytes, 0);
            assert!(!resize(&mut h, &mut d, request).unwrap().changed);
        }
        assert_eq!(h.summary(d.id()), before);
        assert_eq!(d.version(), version);
        assert_eq!(std::fs::read(d.source_opt().unwrap().path()).unwrap(), base);
    }
    #[test]
    fn missing_baseline_blocks_restore_exact_current_and_release() {
        let temp = Temp::new();
        let base = vec![255; 8193];
        let mut d = file(&temp, "blocks-resize.bin", &base);
        let mut h = History::default();
        resize(&mut h, &mut d, EditRequest::Crop { target: 4095 }).unwrap();
        assert_eq!(d.memory_usage().original_blocks, 3);
        for (target, count) in [(4096, 2), (8192, 1), (8193, 0)] {
            resize(&mut h, &mut d, EditRequest::Expand { target, fill: 255 }).unwrap();
            assert_eq!(d.memory_usage().original_blocks, count);
            assert_shortened(&d, &base[..target as usize], &base);
        }
        assert!(!d.modified());
        batch(&mut h, &mut d, 8192, &[0xaa], 1, EditMode::Overwrite).unwrap();
        resize(&mut h, &mut d, EditRequest::Crop { target: 8192 }).unwrap();
        undo(&mut h, &mut d).unwrap();
        assert_eq!(d.editable_byte(8192), Some(0xaa));
        assert!(d.modified_at(8192));
        redo(&mut h, &mut d).unwrap();
        h.forget(d.id());
        resize(
            &mut h,
            &mut d,
            EditRequest::Expand {
                target: 8193,
                fill: 255,
            },
        )
        .unwrap();
        assert_shortened(&d, &base, &base);
    }
    #[test]
    fn resize_eviction_and_failed_replay() {
        const M: u64 = 1024 * 1024;
        let t = Temp::new();
        for moved_to_redo in [false, true] {
            let mut a = file(&t, "evict-a.bin", &[0, 1, 2, 3]);
            let mut b = file(&t, "evict-b.bin", &[4, 5, 6]);
            let mut h = History {
                next_cost: Some(100 * M),
                ..History::default()
            };
            resize(&mut h, &mut a, EditRequest::Crop { target: 3 }).unwrap();
            h.next_cost = Some(180 * M);
            resize(
                &mut h,
                &mut a,
                EditRequest::Expand {
                    target: 5,
                    fill: 255,
                },
            )
            .unwrap();
            if moved_to_redo {
                undo(&mut h, &mut a).unwrap();
                undo(&mut h, &mut a).unwrap();
            }
            h.next_cost = Some(240 * M);
            resize(
                &mut h,
                &mut b,
                EditRequest::Delete(ByteRange::from_len(0, 1).unwrap()),
            )
            .unwrap();
            assert_eq!(
                h.summary(a.id()).bytes,
                if moved_to_redo { 340 * M } else { 420 * M }
            );
            if moved_to_redo {
                redo(&mut h, &mut a).unwrap();
            } else {
                undo(&mut h, &mut a).unwrap();
            }
            assert_eq!(bytes(&a), [0, 1, 2]);
            assert_eq!(bytes(&b), [5, 6]);
            undo(&mut h, &mut b).unwrap();
            assert_eq!(bytes(&b), [4, 5, 6]);
        }
        let base: Vec<u8> = (0..8195).map(|i| (i % 251) as u8).collect();
        let mut a = file(&t, "replay.bin", &base);
        let mut h = History::default();
        let request = EditRequest::Delete(ByteRange::from_len(4095, 3).unwrap());
        resize(&mut h, &mut a, request).unwrap();
        let changed = bytes(&a);
        let version = a.version();
        let summary = h.summary(a.id());
        let pending = h.prepare_move(a.id(), false).unwrap();
        let mut hit = 0;
        for ordinal in 0..8 {
            FAIL_ALLOC.with(|f| f.set(Some(ordinal)));
            let p = pending.prepare(&a.edit_snapshot().unwrap(), version, &mut NoControl);
            FAIL_ALLOC.with(|f| f.set(None));
            if matches!(p, Err(Error::Allocation { .. })) {
                hit += 1;
            }
            assert_shortened(&a, &changed, &base);
            assert_eq!(a.version(), version);
            assert_eq!(h.summary(a.id()), summary);
        }
        assert!(hit >= 2);
        let p = pending
            .prepare(&a.edit_snapshot().unwrap(), version, &mut NoControl)
            .unwrap();
        drop(pending);
        h.fail_prepare = true;
        assert!(h.commit_prepared(&mut a, p).is_err());
        h.fail_prepare = false;
        assert_eq!(h.summary(a.id()), summary);
        assert_shortened(&a, &changed, &base);
        undo(&mut h, &mut a).unwrap();
        assert_shortened(&a, &base, &base);
        let old = h.summary(a.id());
        let version = a.version();
        h.next_cost = Some(HISTORY_BYTES + 1);
        assert!(resize(&mut h, &mut a, EditRequest::Crop { target: 0 }).is_err());
        assert_eq!(h.summary(a.id()), old);
        assert_eq!(a.version(), version);
        assert_shortened(&a, &base, &base);
        redo(&mut h, &mut a).unwrap();
        assert_shortened(&a, &changed, &base);
    }
    #[test]
    fn resize_precise_ranges_and_cancellable_preparation_replay() {
        let t = Temp::new();
        for (start, len, expected, moved) in [
            (0, 1, vec![1, 2, 3, 4, 5], 5),
            (2, 2, vec![0, 1, 4, 5], 2),
            (4, 2, vec![0, 1, 2, 3], 0),
            (5, 1, vec![0, 1, 2, 3, 4], 0),
        ] {
            let mut d = file(&t, "six.bin", &[0, 1, 2, 3, 4, 5]);
            let mut h = History::default();
            let request = EditRequest::Delete(ByteRange::from_len(start, len).unwrap());
            assert_eq!(
                d.preview_resize(d.id(), d.version(), request)
                    .unwrap()
                    .moved_bytes,
                moved
            );
            resize(&mut h, &mut d, request).unwrap();
            assert_shortened(&d, &expected, &[0, 1, 2, 3, 4, 5]);
            undo(&mut h, &mut d).unwrap();
            assert_eq!(bytes(&d), [0, 1, 2, 3, 4, 5]);
        }
        for (n, start, len) in [(20, 15, 3), (10, 8, 1), (10, 4, 6)] {
            let base: Vec<u8> = (0..n).collect();
            let mut expected = base.clone();
            expected.drain(start..start + len);
            let mut d = file(&t, "groups.bin", &base);
            let mut h = History::default();
            resize(
                &mut h,
                &mut d,
                EditRequest::Delete(ByteRange::from_len(start as u64, len as u64).unwrap()),
            )
            .unwrap();
            assert_shortened(&d, &expected, &base);
            undo(&mut h, &mut d).unwrap();
            assert_shortened(&d, &base, &base);
        }
        struct CancelAfter(usize);
        impl Control for CancelAfter {
            fn cancelled(&mut self) -> bool {
                if self.0 == 0 {
                    true
                } else {
                    self.0 -= 1;
                    false
                }
            }
        }
        let base: Vec<u8> = (0..140000).map(|i| (i % 251) as u8).collect();
        let mut d = file(&t, "cancel-resize.bin", &base);
        let mut h = History::default();
        let crop = EditRequest::Crop { target: 1 };
        let expand = EditRequest::Expand {
            target: 280000,
            fill: 0x33,
        };
        for request in [crop, expand] {
            for n in [0, 1, 2, 10] {
                let r = d.edit_snapshot().unwrap().prepare_resize(
                    d.id(),
                    d.version(),
                    request,
                    &mut CancelAfter(n),
                );
                assert!(matches!(r, Err(Error::Cancelled)));
                assert_shortened(&d, &base, &base);
                assert_eq!(d.version(), 0);
                assert_eq!(h.summary(d.id()).steps, 0);
            }
        }
        resize(&mut h, &mut d, crop).unwrap();
        let cropped = bytes(&d);
        for direction in [false, true] {
            let version = d.version();
            let summary = h.summary(d.id());
            let before = bytes(&d);
            for n in [0, 1, 2, 10] {
                let p = h.prepare_move(d.id(), direction).unwrap();
                let r = p.prepare(&d.edit_snapshot().unwrap(), version, &mut CancelAfter(n));
                assert!(matches!(r, Err(Error::Cancelled)));
                assert_shortened(&d, &before, &base);
                assert_eq!(d.version(), version);
                assert_eq!(h.summary(d.id()), summary);
            }
            if direction {
                redo(&mut h, &mut d).unwrap();
            } else {
                undo(&mut h, &mut d).unwrap();
            }
        }
        assert_shortened(&d, &cropped, &base);
        // Growing and shrinking established data must also leave valid empty
        // state and correct dirty semantics for an originally empty file.
        let mut d = file(&t, "empty-resize.bin", &[]);
        let mut h = History::default();
        resize(&mut h, &mut d, EditRequest::Expand { target: 3, fill: 0 }).unwrap();
        resize(&mut h, &mut d, EditRequest::Crop { target: 0 }).unwrap();
        assert_shortened(&d, &[], &[]);
    }
    #[test]
    fn resize_batch_does_not_merge_typed_groups_and_count_eviction() {
        let t = Temp::new();
        for (ms, expected_steps) in [(999, 1), (1000, 1), (1001, 2)] {
            let mut d = file(&t, "typed-gap.bin", &[0, 1, 2, 3, 4]);
            let mut h = History::default();
            {
                let id = d.id();
                let version = d.version();
                h.type_byte(&mut d, id, version, 0, 0xaa, EditMode::Overwrite, 0)
                    .unwrap();
            }
            {
                let id = d.id();
                let version = d.version();
                h.type_byte(&mut d, id, version, 1, 0xbb, EditMode::Overwrite, ms)
                    .unwrap();
            }
            assert_eq!(h.summary(d.id()).undo, expected_steps);
        }
        for request in [
            EditRequest::Delete(ByteRange::from_len(3, 1).unwrap()),
            EditRequest::Crop { target: 4 },
            EditRequest::Expand {
                target: 6,
                fill: 0xff,
            },
        ] {
            for ms in [999, 1000, 1001] {
                let base = [0, 1, 2, 3, 4];
                let mut d = file(&t, "typed-batch.bin", &base);
                let mut h = History::default();
                {
                    let id = d.id();
                    let version = d.version();
                    h.type_byte(&mut d, id, version, 0, 0xaa, EditMode::Overwrite, 0)
                        .unwrap();
                }
                let r = resize(&mut h, &mut d, request).unwrap();
                let middle = bytes(&d);
                assert_ne!(r.operation, EditOperation::Overwrite);
                assert_eq!(h.summary(d.id()).next_undo_operation, Some(r.operation));
                {
                    let id = d.id();
                    let version = d.version();
                    h.type_byte(&mut d, id, version, 1, 0xbb, EditMode::Overwrite, ms)
                        .unwrap();
                }
                let final_bytes = bytes(&d);
                assert_eq!(h.summary(d.id()).undo, 3);
                undo(&mut h, &mut d).unwrap();
                assert_shortened(&d, &middle, &base);
                undo(&mut h, &mut d).unwrap();
                assert_shortened(&d, &[0xaa, 1, 2, 3, 4], &base);
                undo(&mut h, &mut d).unwrap();
                assert_shortened(&d, &base, &base);
                for _ in 0..3 {
                    redo(&mut h, &mut d).unwrap();
                }
                assert_shortened(&d, &final_bytes, &base);
            }
        }
        // The global ceiling evicts only A1, preserving B's 10 reachable redo entries.
        let mut docs = [file(&t, "count-a.bin", &[0]), file(&t, "count-b.bin", &[1])];
        let mut oracle = [vec![vec![0]], vec![vec![1]]];
        let mut h = History::default();
        for j in 0..2 {
            for i in 0..100u8 {
                let request = if i % 2 == 0 {
                    EditRequest::Expand { target: 2, fill: i }
                } else {
                    EditRequest::Delete(ByteRange::from_len(1, 1).unwrap())
                };
                let mut after = oracle[j].last().unwrap().clone();
                if i % 2 == 0 {
                    after.push(i);
                } else {
                    after.pop();
                }
                resize(&mut h, &mut docs[j], request).unwrap();
                assert_eq!(bytes(&docs[j]), after);
                oracle[j].push(after);
            }
        }
        assert_eq!(h.summary(docs[0].id()).steps, 200);
        for i in (90..100).rev() {
            undo(&mut h, &mut docs[1]).unwrap();
            assert_eq!(bytes(&docs[1]), oracle[1][i]);
        }
        assert_eq!(h.summary(docs[1].id()).redo, 10);
        let r = resize(
            &mut h,
            &mut docs[0],
            EditRequest::Expand {
                target: 2,
                fill: 0xee,
            },
        )
        .unwrap();
        assert_eq!(r.evicted, 1);
        oracle[0].push(vec![0, 0xee]);
        assert_eq!(h.summary(docs[0].id()).steps, 200);
        assert_eq!(h.summary(docs[0].id()).undo, 100);
        assert_eq!(h.summary(docs[1].id()).redo, 10);
        for expected in &oracle[1][91..=100] {
            redo(&mut h, &mut docs[1]).unwrap();
            assert_eq!(&bytes(&docs[1]), expected);
        }
        for i in (1..101).rev() {
            undo(&mut h, &mut docs[0]).unwrap();
            assert_eq!(bytes(&docs[0]), oracle[0][i]);
        }
        assert_eq!(h.summary(docs[0].id()).undo, 0);
        assert_eq!(bytes(&docs[0]), oracle[0][1]);
        for expected in &oracle[0][2..=101] {
            redo(&mut h, &mut docs[0]).unwrap();
            assert_eq!(&bytes(&docs[0]), expected);
        }
        assert_eq!(bytes(&docs[1]), oracle[1][100]);
    }
    #[test]
    fn resize_fixed_address_and_mixed_history_vectors() {
        let t = Temp::new();
        let mut h = History::default();
        let base = [0x11, 0x22, 0x22, 0x33];
        let mut d = file(&t, "same.bin", &base);
        resize(
            &mut h,
            &mut d,
            EditRequest::Delete(ByteRange::from_len(1, 1).unwrap()),
        )
        .unwrap();
        assert_shortened(&d, &[0x11, 0x22, 0x33], &base);
        batch(&mut h, &mut d, 1, &[0x22], 1, EditMode::Insert).unwrap();
        assert_shortened(&d, &base, &base);
        h.forget(d.id());
        for fill in [0x40, 0xaa] {
            let base = [0x10, 0x20, 0x30, 0x40];
            let mut d = file(&t, "tail.bin", &base);
            batch(&mut h, &mut d, 3, &[0xaa], 1, EditMode::Overwrite).unwrap();
            resize(&mut h, &mut d, EditRequest::Crop { target: 3 }).unwrap();
            assert_shortened(&d, &base[..3], &base);
            undo(&mut h, &mut d).unwrap();
            assert_shortened(&d, &[0x10, 0x20, 0x30, 0xaa], &base);
            redo(&mut h, &mut d).unwrap();
            resize(&mut h, &mut d, EditRequest::Expand { target: 4, fill }).unwrap();
            assert_shortened(&d, &[0x10, 0x20, 0x30, fill], &base);
            h.forget(d.id());
        }
        let base: Vec<u8> = (0..8195).map(|i| (i % 251) as u8).collect();
        let mut d = file(&t, "cross-resize.bin", &base);
        let mut expected = base.clone();
        for i in [4094, 4096, 8194] {
            expected[i] ^= 0xff;
            batch(
                &mut h,
                &mut d,
                i as u64,
                &[expected[i]],
                1,
                EditMode::Overwrite,
            )
            .unwrap();
        }
        let modified = expected.clone();
        expected.drain(4095..4098);
        resize(
            &mut h,
            &mut d,
            EditRequest::Delete(ByteRange::from_len(4095, 3).unwrap()),
        )
        .unwrap();
        assert_shortened(&d, &expected, &base);
        undo(&mut h, &mut d).unwrap();
        assert_shortened(&d, &modified, &base);
        for _ in 0..3 {
            undo(&mut h, &mut d).unwrap();
        }
        assert_shortened(&d, &base, &base);
        for _ in 0..4 {
            redo(&mut h, &mut d).unwrap();
        }
        assert_shortened(&d, &expected, &base);
        h.forget(d.id());
        let base = [0, 0x11, 0x22, 0x33];
        let mut d = file(&t, "sequence.bin", &base);
        batch(&mut h, &mut d, 2, &[0xaa], 1, EditMode::Overwrite).unwrap();
        resize(&mut h, &mut d, EditRequest::Crop { target: 2 }).unwrap();
        batch(&mut h, &mut d, 2, &[0xff], 1, EditMode::Insert).unwrap();
        for expected in [&[0, 0x11][..], &[0, 0x11, 0xaa, 0x33], &base] {
            undo(&mut h, &mut d).unwrap();
            assert_shortened(&d, expected, &base);
        }
        for expected in [&[0, 0x11, 0xaa, 0x33][..], &[0, 0x11], &[0, 0x11, 0xff]] {
            redo(&mut h, &mut d).unwrap();
            assert_shortened(&d, expected, &base);
        }
        h.forget(d.id());
        // Clear both existing and unnamed, restore original, no-op after empty.
        for mut d in [
            file(&t, "one.bin", &[0x20]),
            Document::new_bin(3, &[0x20]).unwrap(),
        ] {
            let base = bytes(&d);
            resize(
                &mut h,
                &mut d,
                EditRequest::Delete(ByteRange::from_len(0, base.len() as u64).unwrap()),
            )
            .unwrap();
            assert_shortened(&d, &[], &base);
            undo(&mut h, &mut d).unwrap();
            assert_shortened(&d, &base, &base);
            redo(&mut h, &mut d).unwrap();
            resize(
                &mut h,
                &mut d,
                EditRequest::Expand {
                    target: base.len() as u64,
                    fill: 0x20,
                },
            )
            .unwrap();
            assert_shortened(&d, &base, &base);
            h.forget(d.id());
        }
    }
    #[test]
    fn resize_independent_mixed_model_and_transactional_failures() {
        let temp = Temp::new();
        let bases = [
            (0..4097).map(|x| (x % 251) as u8).collect::<Vec<_>>(),
            vec![0; 12],
        ];
        let mut docs = [
            file(&temp, "resize-model-a.bin", &bases[0]),
            file(&temp, "resize-model-b.bin", &bases[1]),
        ];
        let mut values = bases.clone();
        let mut undo_stack: [Vec<Vec<u8>>; 2] = [Vec::new(), Vec::new()];
        let mut redo_stack: [Vec<Vec<u8>>; 2] = [Vec::new(), Vec::new()];
        let mut h = History::default();
        let mut rng = 0x3c12_4567u64;
        for step in 0..180 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let j = ((rng >> 32) & 1) as usize;
            let old = values[j].clone();
            let len = old.len();
            let n = ((rng >> 24) % 9 + 1) as usize;
            let op = (rng >> 16) % 7;
            let mut next = old.clone();
            let mut changed = false;
            if op == 0 && !undo_stack[j].is_empty() {
                next = undo_stack[j].pop().unwrap();
                redo_stack[j].push(old.clone());
                undo(&mut h, &mut docs[j]).unwrap();
            } else if op == 1 && !redo_stack[j].is_empty() {
                next = redo_stack[j].pop().unwrap();
                undo_stack[j].push(old.clone());
                redo(&mut h, &mut docs[j]).unwrap();
            } else if op == 2 && len > 0 {
                let start = ((rng >> 40) as usize) % len;
                let end = (start + n).min(len);
                next.drain(start..end);
                resize(
                    &mut h,
                    &mut docs[j],
                    EditRequest::Delete(
                        ByteRange::from_len(start as u64, (end - start) as u64).unwrap(),
                    ),
                )
                .unwrap();
                changed = true;
            } else if op == 3 {
                let target = len.saturating_sub(n);
                next.truncate(target);
                resize(
                    &mut h,
                    &mut docs[j],
                    EditRequest::Crop {
                        target: target as u64,
                    },
                )
                .unwrap();
                changed = next != old;
            } else if op == 4 {
                next.resize(len + n, 0xff);
                resize(
                    &mut h,
                    &mut docs[j],
                    EditRequest::Expand {
                        target: (len + n) as u64,
                        fill: 255,
                    },
                )
                .unwrap();
                changed = true;
            } else if op == 5 && len > 0 {
                let i = ((rng >> 40) as usize) % len;
                next[i] ^= 1;
                batch(
                    &mut h,
                    &mut docs[j],
                    i as u64,
                    &[next[i]],
                    1,
                    EditMode::Overwrite,
                )
                .unwrap();
                changed = true;
            } else {
                let i = ((rng >> 40) as usize) % (len + 1);
                next.insert(i, 0xaa);
                batch(&mut h, &mut docs[j], i as u64, &[0xaa], 1, EditMode::Insert).unwrap();
                changed = true;
            }
            if changed {
                undo_stack[j].push(old);
                redo_stack[j].clear();
            }
            values[j] = next;
            for k in 0..2 {
                assert_shortened(&docs[k], &values[k], &bases[k]);
                assert_eq!(
                    h.summary(docs[k].id()).undo,
                    undo_stack[k].len(),
                    "step {step}"
                );
                assert_eq!(h.summary(docs[k].id()).redo, redo_stack[k].len());
            }
        }
        let d = &mut docs[0];
        let before = bytes(d);
        let version = d.version();
        let history = h.summary(d.id());
        let request = EditRequest::Crop { target: 0 };
        let mut failures = 0;
        for ordinal in 0..10 {
            FAIL_ALLOC.with(|f| f.set(Some(ordinal)));
            let r = d.edit_snapshot().unwrap().prepare_resize(
                d.id(),
                d.version(),
                request,
                &mut NoControl,
            );
            FAIL_ALLOC.with(|f| f.set(None));
            if matches!(r, Err(Error::Allocation { .. })) {
                failures += 1;
            }
            assert_eq!(bytes(d), before);
            assert_eq!(d.version(), version);
            assert_eq!(h.summary(d.id()), history);
        }
        assert!(failures >= 3);
        resize(&mut h, d, request).unwrap();
        assert_shortened(d, &[], &bases[0]);
        undo(&mut h, d).unwrap();
        assert_shortened(d, &before, &bases[0]);
    }
    #[test]
    fn prepared_growth_retains_bounded_spare_without_charging_history() {
        let mut d = Document::new_bin(8, &[0x11]).unwrap();
        let mut h = History::default();
        let prepare = |d: &Document, start, byte, mode| {
            d.edit_snapshot()
                .unwrap()
                .prepare_pattern(d.id(), d.version(), start, &[byte], 1, mode, &mut NoControl)
                .unwrap()
        };
        let p = prepare(&d, 8, 0xaa, EditMode::Insert);
        assert_eq!(p.replacement.as_ref().unwrap().capacity(), 9 + 1024 * 1024);
        h.commit_prepared(&mut d, p).unwrap();
        let capacity = d.data_capacity();
        assert_eq!(h.summary(d.id()).bytes, ENTRY_OVERHEAD + 1);
        // Replay must not remove the spare capacity required for future
        // small appends; all allocations stay outside the commit boundary.
        for redo in [false, true] {
            let replay = h.prepare_move(d.id(), redo).unwrap();
            let p = replay
                .prepare(&d.edit_snapshot().unwrap(), d.version(), &mut NoControl)
                .unwrap();
            drop(replay);
            h.commit_prepared(&mut d, p).unwrap();
            assert_eq!(d.bounds().len(), if redo { 9 } else { 8 });
            assert!(d.data_capacity() >= d.bounds().len());
            assert!(d.data_capacity() <= d.bounds().len() + 1024 * 1024);
            assert_eq!(h.summary(d.id()).bytes, ENTRY_OVERHEAD + 1);
        }
        assert_eq!(d.data_capacity(), capacity - 1);
        assert_eq!(d.editable_byte(8), Some(0xaa));
        let version = d.version();
        let history = h.summary(d.id());
        let p = prepare(&d, 8, 0xbb, EditMode::Overwrite);
        assert_eq!(
            p.replacement.as_ref().unwrap().capacity() as u64,
            d.data_capacity()
        );
        drop(p); // Cancel after preparation, before commit.
        assert_eq!(d.version(), version);
        assert_eq!(h.summary(d.id()), history);
        assert_eq!(d.editable_byte(8), Some(0xaa));
        // Small subsequent inserts keep the same data capacity.
        for _ in 0..4 {
            let start = d.bounds().len();
            batch(&mut h, &mut d, start, &[0xcc], 1, EditMode::Insert).unwrap();
            assert_eq!(d.data_capacity(), capacity - 1);
        }
    }
    #[test]
    fn preview_before_after_and_history_cost_are_exact_and_read_only() {
        let temp = Temp::new();
        let mut d = file(&temp, "preview.bin", &[0, 0x11, 0x22, 0x33]);
        let mut h = History::default();
        let preview = |d: &Document, start, pattern: &[u8], len, mode| {
            d.preview_pattern(d.id(), d.version(), start, pattern, len, mode)
                .unwrap()
        };
        let p = preview(&d, 1, &[0x11, 0xff], 2, EditMode::Overwrite);
        assert_eq!(p.before_first, [0x11, 0x22]);
        assert_eq!(p.first, [0x11, 0xff]);
        assert_eq!(
            (
                p.before_omitted,
                p.omitted,
                p.changed_bytes,
                p.history_payload_bytes
            ),
            (0, 0, 1, 2)
        );
        assert!(p.before_last.is_empty() && p.last.is_empty());
        batch(&mut h, &mut d, 1, &[0x11, 0xff], 2, EditMode::Overwrite).unwrap();
        batch(&mut h, &mut d, 0, &[0xee], 1, EditMode::Overwrite).unwrap();
        undo(&mut h, &mut d).unwrap();
        let version = d.version();
        let history = h.summary(d.id());
        let p = preview(&d, 1, &[0x11, 0xff], 2, EditMode::Overwrite);
        assert_eq!(p.before_first, [0x11, 0xff]); // Current, not opening baseline.
        assert_eq!(p.first, p.before_first);
        assert_eq!((p.changed_bytes, p.history_payload_bytes), (0, 0));
        assert!(
            !batch(&mut h, &mut d, 1, &[0x11, 0xff], 2, EditMode::Overwrite)
                .unwrap()
                .changed
        );
        assert_eq!(d.version(), version);
        assert_eq!(h.summary(d.id()), history);
        assert_eq!(h.summary(d.id()).redo, 1);

        let base: Vec<u8> = (0..100).collect();
        let d = file(&temp, "long-preview.bin", &base);
        let p = preview(&d, 2, &[0xaa, 0xbb, 0xcc], 80, EditMode::Overwrite);
        assert_eq!(p.before_first, base[2..18]);
        assert_eq!(p.before_last, base[66..82]);
        assert_eq!(
            (p.before_omitted, p.omitted, p.history_payload_bytes),
            (48, 48, 80)
        );
        let after: Vec<u8> = [0xaa, 0xbb, 0xcc].into_iter().cycle().take(80).collect();
        assert_eq!(p.first, after[..16]);
        assert_eq!(p.last, after[64..]);
        for (d, start) in [
            (&d, 100),
            (&d, 8),
            (&file(&temp, "empty-preview.bin", &[]), 0),
        ] {
            let p = preview(d, start, &[0xaa], 80, EditMode::Insert);
            assert!(p.before_first.is_empty() && p.before_last.is_empty());
            assert_eq!(
                (p.before_omitted, p.omitted, p.history_payload_bytes),
                (0, 48, 80)
            );
            assert_eq!(p.moved_bytes, d.bounds().len() - start);
        }
        let p = preview(&d, 0, &[0x11], 17, EditMode::Overwrite);
        assert_eq!(
            (p.before_first.len(), p.before_last.len(), p.before_omitted),
            (16, 1, 0)
        );
        FAIL_ALLOC.with(|f| f.set(Some(2))); // after excerpts succeed, before allocation fails
        let r = d.preview_pattern(d.id(), d.version(), 0, &[0x11], 80, EditMode::Overwrite);
        FAIL_ALLOC.with(|f| f.set(None));
        assert!(matches!(r, Err(Error::Allocation { .. })));
        assert_eq!(bytes(&d), base);
        assert_eq!(d.version(), 0);
        assert!(!d.modified());
    }

    #[test]
    fn creation_parse_and_checked_preview_vectors() {
        let mut a = Document::new_bin(5, &[0x20]).unwrap();
        let b = Document::new_bin(5, &[0xff, 3]).unwrap();
        assert_ne!(a.id(), b.id());
        assert!(a.source_opt().is_none());
        verify(&a, &[0x20; 5], &[0x20; 5]);
        verify(&b, &[0xff, 3, 0xff, 3, 0xff], &[0xff, 3, 0xff, 3, 0xff]);
        assert!(Document::new_bin(0, &[0]).is_err());
        assert!(Document::new_bin(EDIT_LIMIT + 1, &[0]).is_err());
        for text in ["3546f7", "35 46 F7", "35\n46 F7"] {
            assert_eq!(parse_hex_pattern(text).unwrap(), [0x35, 0x46, 0xf7]);
        }
        for text in ["", "  ", "A", "A B", "AA G0", "-1", "0x12"] {
            assert!(parse_hex_pattern(text).is_err(), "{text}");
        }
        let p = a
            .preview_pattern(
                a.id(),
                a.version(),
                1,
                &[0xaa, 0xbb, 0xcc],
                3,
                EditMode::Insert,
            )
            .unwrap();
        assert_eq!(p.range, ByteRange::inclusive(1, 3).unwrap());
        assert_eq!(
            (p.old_len, p.new_len, p.moved_bytes, p.changed_bytes),
            (5, 8, 4, 3)
        );
        assert_eq!(p.first, [0xaa, 0xbb, 0xcc]);
        assert!(p.last.is_empty());
        let mut h = History::default();
        batch(&mut h, &mut a, 1, &[0xaa, 0xbb, 0xcc], 3, EditMode::Insert).unwrap();
        verify(
            &a,
            &[0x20, 0xaa, 0xbb, 0xcc, 0x20, 0x20, 0x20, 0x20],
            &[0x20; 5],
        );
        undo(&mut h, &mut a).unwrap();
        verify(&a, &[0x20; 5], &[0x20; 5]);
        redo(&mut h, &mut a).unwrap();
        verify(
            &a,
            &[0x20, 0xaa, 0xbb, 0xcc, 0x20, 0x20, 0x20, 0x20],
            &[0x20; 5],
        );
        assert!(matches!(
            batch(&mut h, &mut a, 7, &[0xaa], 2, EditMode::Overwrite),
            Err(Error::OutOfBounds { .. })
        ));
        assert!(
            batch(
                &mut h,
                &mut a,
                0,
                &[0x35, 0x46, 0xf7],
                300_000_000,
                EditMode::Insert
            )
            .is_err()
        );
        assert!(batch(&mut h, &mut a, u64::MAX, &[1], 2, EditMode::Insert).is_err());
    }
    #[test]
    fn exact_patterns_cross_blocks_and_equal_overwrite() {
        let temp = Temp::new();
        let base = vec![0; 8193];
        let mut d = file(&temp, "pattern.bin", &base);
        let mut h = History::default();
        let pattern = [0x35, 0x46, 0xf7];
        let mut expected = base.clone();
        for i in 0..4098 {
            expected[4095 + i] = pattern[i % 3];
        }
        let p = d
            .preview_pattern(
                d.id(),
                d.version(),
                4095,
                &pattern,
                4098,
                EditMode::Overwrite,
            )
            .unwrap();
        assert_eq!(p.first.len() + p.last.len() + p.omitted as usize, 4098);
        assert_eq!(p.changed_bytes, 4098);
        batch(&mut h, &mut d, 4095, &pattern, 4098, EditMode::Overwrite).unwrap();
        verify(&d, &expected, &base);
        assert_eq!(d.memory_usage().original_bytes, 8193);
        assert_eq!(d.memory_usage().original_blocks, 3);
        let version = d.version();
        let before = h.summary(d.id());
        let r = batch(&mut h, &mut d, 4095, &pattern, 4098, EditMode::Overwrite).unwrap();
        assert!(!r.changed);
        assert_eq!(d.version(), version);
        assert_eq!(h.summary(d.id()), before);
        undo(&mut h, &mut d).unwrap();
        verify(&d, &base, &base);
        assert_eq!(d.memory_usage().original_capacity, 0);
        redo(&mut h, &mut d).unwrap();
        verify(&d, &expected, &base);
        // 302 Bytes fill uses exactly one or two terminal pattern bytes.
        let mut d = file(&temp, "302.bin", &[0; 302]);
        let mut h = History::default();
        batch(&mut h, &mut d, 0, &pattern, 302, EditMode::Overwrite).unwrap();
        let expect = (0..302).map(|i| pattern[i % 3]).collect::<Vec<_>>();
        assert_eq!(&expect[299..], &[0xf7, 0x35, 0x46]);
        verify(&d, &expect, &[0; 302]);
        undo(&mut h, &mut d).unwrap();
        verify(&d, &[0; 302], &[0; 302]);
        redo(&mut h, &mut d).unwrap();
        verify(&d, &expect, &[0; 302]);
    }
    #[test]
    fn exact_3b_batch_acceptance_vectors() {
        let temp = Temp::new();
        let sequence = [0x35, 0x46, 0xf7];
        let mut tail = vec![0; 302];
        tail.push(0xf7);
        let cases = [
            (vec![0, 1, 2, 3, 4], 1, vec![0xaa, 0xbb, 0xcc], 3),
            (vec![0; 1024], 0, sequence.to_vec(), 600),
            (vec![0; 8192], 0x1000, sequence.to_vec(), 600),
            (tail, 0, sequence.to_vec(), 302),
        ];
        for (base, start, pattern, count) in cases {
            for mode in [EditMode::Overwrite, EditMode::Insert] {
                let mut d = file(&temp, "vectors.bin", &base);
                let mut h = History::default();
                let insert: Vec<_> = (0..count).map(|i| pattern[i % pattern.len()]).collect();
                let mut expected = base.clone();
                let end = if mode == EditMode::Overwrite {
                    start + count
                } else {
                    start
                };
                expected.splice(start..end, insert.iter().copied());
                let preview = d
                    .preview_pattern(
                        d.id(),
                        d.version(),
                        start as u64,
                        &pattern,
                        count as u64,
                        mode,
                    )
                    .unwrap();
                assert_eq!(preview.range.end(), (start + count) as u64);
                assert_eq!(preview.new_len, expected.len() as u64);
                assert_eq!(
                    preview.moved_bytes,
                    if mode == EditMode::Insert {
                        (base.len() - start) as u64
                    } else {
                        0
                    }
                );
                batch(&mut h, &mut d, start as u64, &pattern, count as u64, mode).unwrap();
                verify(&d, &expected, &base);
                undo(&mut h, &mut d).unwrap();
                verify(&d, &base, &base);
                redo(&mut h, &mut d).unwrap();
                verify(&d, &expected, &base);
                assert_eq!(std::fs::read(d.source_opt().unwrap().path()).unwrap(), base);
            }
        }
        for length in [4, 5] {
            let base = vec![0; length];
            let mut d = file(&temp, "prefix.bin", &base);
            let mut h = History::default();
            let result = batch(&mut h, &mut d, 3, &[0xaa, 0xbb], 2, EditMode::Overwrite);
            if length == 4 {
                assert!(result.is_err());
                verify(&d, &base, &base);
                assert_eq!(d.version(), 0);
                assert_eq!(h.summary(d.id()).bytes, 0);
            } else {
                result.unwrap();
                verify(&d, &[0, 0, 0, 0xaa, 0xbb], &base);
            }
            assert_eq!(std::fs::read(d.source_opt().unwrap().path()).unwrap(), base);
        }
        let base = [0, 0x11, 0x22, 0x33];
        let mut d = file(&temp, "same.bin", &base);
        let mut h = History::default();
        let p = d
            .preview_pattern(
                d.id(),
                d.version(),
                1,
                &[0x11, 0xff],
                2,
                EditMode::Overwrite,
            )
            .unwrap();
        assert_eq!(p.changed_bytes, 1);
        batch(&mut h, &mut d, 1, &[0x11, 0xff], 2, EditMode::Overwrite).unwrap();
        let version = d.version();
        let summary = h.summary(d.id());
        assert!(
            !batch(&mut h, &mut d, 1, &[0x11, 0xff], 2, EditMode::Overwrite)
                .unwrap()
                .changed
        );
        assert_eq!(h.summary(d.id()), summary);
        assert_eq!(d.version(), version);
        verify(&d, &[0, 0x11, 0xff, 0x33], &base);
        assert_eq!(std::fs::read(d.source_opt().unwrap().path()).unwrap(), base);
    }
    #[test]
    fn fixed_address_insert_marking_and_empty_source_replay() {
        let temp = Temp::new();
        for (base, start, p, expected, marks) in [
            (
                vec![0xaa, 0xaa],
                0,
                vec![0xaa],
                vec![0xaa, 0xaa, 0xaa],
                vec![2],
            ),
            (
                vec![0, 0x11, 0x22],
                1,
                vec![0x11],
                vec![0, 0x11, 0x11, 0x22],
                vec![2, 3],
            ),
            (
                vec![1, 2],
                2,
                vec![0, 0xff],
                vec![1, 2, 0, 0xff],
                vec![2, 3],
            ),
            (vec![], 0, vec![0xff], vec![0xff], vec![0]),
        ] {
            let mut d = file(&temp, "insert.bin", &base);
            let mut h = History::default();
            batch(&mut h, &mut d, start, &p, p.len() as u64, EditMode::Insert).unwrap();
            verify(&d, &expected, &base);
            assert_eq!(
                (0..d.bounds.len())
                    .filter(|&a| d.modified_at(a))
                    .collect::<Vec<_>>(),
                marks
            );
            let cost = h.summary(d.id()).bytes;
            undo(&mut h, &mut d).unwrap();
            verify(&d, &base, &base);
            assert_eq!(h.summary(d.id()).bytes, cost);
            redo(&mut h, &mut d).unwrap();
            verify(&d, &expected, &base);
            assert_eq!(h.summary(d.id()).bytes, cost);
            assert_eq!(std::fs::read(d.source_opt().unwrap().path()).unwrap(), base);
        }
        let mut base = vec![0; 4095];
        base.extend_from_slice(&[0x10, 0x20, 0x30]);
        let mut d = file(&temp, "cross.bin", &base);
        let mut h = History::default();
        batch(&mut h, &mut d, 4095, &[0xaa, 0xbb], 2, EditMode::Overwrite).unwrap();
        let mut overwritten = base.clone();
        overwritten[4095..4097].copy_from_slice(&[0xaa, 0xbb]);
        verify(&d, &overwritten, &base);
        assert_eq!(d.memory_usage().original_blocks, 2);
        batch(&mut h, &mut d, 4095, &[0x10], 1, EditMode::Insert).unwrap();
        let mut inserted = overwritten.clone();
        inserted.insert(4095, 0x10);
        verify(&d, &inserted, &base);
        assert_eq!(d.memory_usage().original_blocks, 1);
        let before = h.summary(d.id());
        let version = d.version();
        let pending = h.prepare_move(d.id(), false).unwrap();
        FAIL_ALLOC.with(|f| f.set(Some(1))); // plan index allocated, first rebuilt block fails
        let r = pending.prepare(&d.edit_snapshot().unwrap(), version, &mut NoControl);
        FAIL_ALLOC.with(|f| f.set(None));
        assert!(matches!(r, Err(Error::Allocation { .. })));
        drop(pending);
        verify(&d, &inserted, &base);
        assert_eq!(h.summary(d.id()), before);
        assert_eq!(d.version(), version);
        undo(&mut h, &mut d).unwrap();
        verify(&d, &overwritten, &base);
        assert_eq!(d.memory_usage().original_blocks, 2);
        undo(&mut h, &mut d).unwrap();
        verify(&d, &base, &base);
        redo(&mut h, &mut d).unwrap();
        verify(&d, &overwritten, &base);
        redo(&mut h, &mut d).unwrap();
        verify(&d, &inserted, &base);
    }
    #[test]
    fn fixed_original_blocks_release_each_last_difference_and_insert_typing() {
        let temp = Temp::new();
        let base = vec![0; 8193];
        let mut d = file(&temp, "blocks.bin", &base);
        let mut h = History::default();
        for (a, count) in [(0, 1), (1, 1), (4095, 1), (4096, 2), (8192, 3)] {
            batch(&mut h, &mut d, a, &[1], 1, EditMode::Overwrite).unwrap();
            assert_eq!(d.memory_usage().original_blocks, count);
        }
        for (a, count) in [(8192, 2), (4096, 1), (4095, 1), (1, 1), (0, 0)] {
            batch(&mut h, &mut d, a, &[0], 1, EditMode::Overwrite).unwrap();
            assert_eq!(d.memory_usage().original_blocks, count);
        }
        verify(&d, &base, &base);
        for (ms, steps) in [(999, 1), (1000, 1), (1001, 2)] {
            let mut d = file(&temp, "typing.bin", &[0, 1, 2, 3]);
            let mut h = History::default();
            let id = d.id();
            h.type_byte(&mut d, id, 0, 1, 0xaa, EditMode::Insert, 0)
                .unwrap();
            h.type_byte(&mut d, id, 1, 2, 0xbb, EditMode::Insert, ms)
                .unwrap();
            assert_eq!(bytes(&d), [0, 0xaa, 0xbb, 1, 2, 3]);
            assert_eq!(h.summary(id).undo, steps);
            undo(&mut h, &mut d).unwrap();
            if steps == 2 {
                undo(&mut h, &mut d).unwrap();
            }
            verify(&d, &[0, 1, 2, 3], &[0, 1, 2, 3]);
        }
    }
    #[test]
    fn preview_digest_stale_versions_and_mixed_typing_use_exact_contract() {
        let temp = Temp::new();
        let mut d = file(&temp, "version.bin", &[0; 64]);
        let mut h = History::default();
        let pattern = [1; 64];
        let mut changed_pattern = pattern;
        changed_pattern[30] = 2;
        let a = d
            .preview_pattern(d.id(), d.version(), 0, &pattern, 64, EditMode::Overwrite)
            .unwrap();
        let b = d
            .preview_pattern(
                d.id(),
                d.version(),
                0,
                &changed_pattern,
                64,
                EditMode::Overwrite,
            )
            .unwrap();
        assert_eq!(
            (a.first, a.last, a.changed_bytes),
            (b.first, b.last, b.changed_bytes)
        );
        assert_ne!(a.pattern_sha256, b.pattern_sha256);
        let old = d
            .edit_snapshot()
            .unwrap()
            .prepare_pattern(
                d.id(),
                d.version(),
                0,
                &[1],
                2,
                EditMode::Insert,
                &mut NoControl,
            )
            .unwrap();
        batch(&mut h, &mut d, 0, &[1], 1, EditMode::Overwrite).unwrap();
        undo(&mut h, &mut d).unwrap();
        assert_eq!(bytes(&d), [0; 64]);
        assert!(matches!(
            h.commit_prepared(&mut d, old),
            Err(Error::StaleEdit)
        ));
        h.forget(d.id());
        // Even adjacent addresses within one second cannot merge across
        // write modes or a separately submitted one-Byte batch.
        let id = d.id();
        let v = d.version();
        h.type_byte(&mut d, id, v, 0, 1, EditMode::Overwrite, 0)
            .unwrap();
        let v = d.version();
        h.type_byte(&mut d, id, v, 1, 2, EditMode::Insert, 100)
            .unwrap();
        assert_eq!(h.summary(id).undo, 2);
        let p = d
            .edit_snapshot()
            .unwrap()
            .prepare_pattern(
                id,
                d.version(),
                2,
                &[3],
                1,
                EditMode::Insert,
                &mut NoControl,
            )
            .unwrap()
            .with_typing_time(200);
        h.commit_prepared(&mut d, p).unwrap();
        assert_eq!(h.summary(id).undo, 2);
        batch(&mut h, &mut d, 3, &[4], 1, EditMode::Insert).unwrap();
        assert_eq!(h.summary(id).undo, 3);
        assert_eq!(&bytes(&d)[..4], &[1, 2, 3, 4]);
        undo(&mut h, &mut d).unwrap();
        undo(&mut h, &mut d).unwrap();
        undo(&mut h, &mut d).unwrap();
        verify(&d, &[0; 64], &[0; 64]);
    }

    #[test]
    fn history_cost_eviction_with_insert_dependencies_and_stale_moves() {
        const M: u64 = 1024 * 1024;
        let temp = Temp::new();
        for reversed in [false, true] {
            let mut a = file(&temp, "A.bin", &[0]);
            let mut b = file(&temp, "B.bin", &[0]);
            let mut h = History {
                next_cost: Some(100 * M),
                ..Default::default()
            };
            batch(&mut h, &mut a, 0, &[0x11], 1, EditMode::Insert).unwrap();
            h.next_cost = Some(180 * M);
            batch(&mut h, &mut a, 0, &[0x22], 1, EditMode::Overwrite).unwrap();
            let preview = b
                .preview_pattern(b.id(), b.version(), 0, &[0x33], 1, EditMode::Overwrite)
                .unwrap();
            let pending = b
                .edit_snapshot()
                .unwrap()
                .prepare_pattern(
                    b.id(),
                    b.version(),
                    0,
                    &[0x33],
                    1,
                    EditMode::Overwrite,
                    &mut NoControl,
                )
                .unwrap();
            if reversed {
                undo(&mut h, &mut a).unwrap();
                undo(&mut h, &mut a).unwrap();
            }
            h.next_cost = Some(240 * M);
            h.commit_prepared(&mut b, pending).unwrap();
            assert_eq!(bytes(&b), [0x33]);
            assert_eq!(preview.changed_bytes, 1);
            assert_eq!(
                h.summary(a.id()).bytes,
                if reversed { 340 * M } else { 420 * M }
            );
            if reversed {
                redo(&mut h, &mut a).unwrap();
                assert_eq!(bytes(&a), [0x11, 0]);
                assert!(redo(&mut h, &mut a).is_err());
            } else {
                undo(&mut h, &mut a).unwrap();
                assert_eq!(bytes(&a), [0x11, 0]);
                redo(&mut h, &mut a).unwrap();
                assert_eq!(bytes(&a), [0x22, 0]);
            }
        }
        let mut a = file(&temp, "A1.bin", &[0]);
        let mut b = file(&temp, "B1.bin", &[0]);
        let mut h = History {
            next_cost: Some(HISTORY_BYTES),
            ..Default::default()
        };
        batch(&mut h, &mut a, 0, &[1], 1, EditMode::Insert).unwrap();
        let pending = h
            .prepare_move(a.id(), false)
            .unwrap()
            .prepare(&a.edit_snapshot().unwrap(), a.version(), &mut NoControl)
            .unwrap();
        h.next_cost = Some(HISTORY_BYTES);
        batch(&mut h, &mut b, 0, &[2], 1, EditMode::Overwrite).unwrap();
        assert!(matches!(
            h.commit_prepared(&mut a, pending),
            Err(Error::StaleEdit)
        ));
        assert_eq!(bytes(&a), [1, 0]);

        // One incoming edit can require several legal far-end evictions.
        let mut a = file(&temp, "multiple-a.bin", &[0, 0]);
        let mut b = file(&temp, "multiple-b.bin", &[0]);
        let mut h = History {
            next_cost: Some(100 * M),
            ..Default::default()
        };
        batch(&mut h, &mut a, 0, &[1], 1, EditMode::Overwrite).unwrap();
        h.next_cost = Some(180 * M);
        batch(&mut h, &mut a, 1, &[2], 1, EditMode::Insert).unwrap();
        h.next_cost = Some(120 * M);
        batch(&mut h, &mut a, 2, &[3], 1, EditMode::Overwrite).unwrap();
        h.next_cost = Some(240 * M);
        let r = batch(&mut h, &mut b, 0, &[4], 1, EditMode::Overwrite).unwrap();
        assert_eq!(r.evicted, 2);
        assert_eq!(h.summary(a.id()).bytes, 360 * M);
        undo(&mut h, &mut a).unwrap();
        verify(&a, &[1, 2, 0], &[0, 0]);
        assert!(undo(&mut h, &mut a).is_err());
        redo(&mut h, &mut a).unwrap();
        verify(&a, &[1, 2, 3], &[0, 0]);
    }
    #[test]
    fn preparation_allocation_cancellation_and_replay_failures_keep_state() {
        let temp = Temp::new();
        let base = vec![0; 8193];
        let mut d = file(&temp, "fail.bin", &base);
        let mut other = file(&temp, "other.bin", &[0]);
        let mut h = History::default();
        batch(&mut h, &mut d, 4095, &[1], 2, EditMode::Overwrite).unwrap();
        undo(&mut h, &mut d).unwrap();
        batch(&mut h, &mut other, 0, &[2], 1, EditMode::Overwrite).unwrap();
        undo(&mut h, &mut other).unwrap();
        let d_hist = h.summary(d.id());
        let other_hist = h.summary(other.id());
        let version = d.version();
        for n in [0, 1] {
            FAIL_ALLOC.with(|f| f.set(Some(n)));
            let r = Document::new_bin(8, &[0x20]);
            FAIL_ALLOC.with(|f| f.set(None));
            assert!(matches!(r, Err(Error::Allocation { .. })));
        }
        // Prepare a growth operation without a replacement buffer; force the
        // last fallible reservation immediately before commit. Existing
        // histories remain intact even though the edit would clear A's redo.
        let prepared = d
            .edit_snapshot()
            .unwrap()
            .prepare_pattern_internal(
                d.id(),
                d.version(),
                8193,
                &[0xff],
                1,
                EditMode::Insert,
                false,
                &mut NoControl,
            )
            .unwrap();
        assert_eq!(d.memory_usage().data_capacity, d.bounds.len());
        FAIL_ALLOC.with(|f| f.set(Some(0)));
        let r = h.commit_prepared(&mut d, prepared);
        FAIL_ALLOC.with(|f| f.set(None));
        assert!(matches!(r, Err(Error::Allocation { .. })));
        verify(&d, &base, &base);
        assert_eq!(h.summary(d.id()), d_hist);
        assert_eq!(h.summary(other.id()), other_hist);
        assert_eq!(d.version(), version);
        let mut failures = 0;
        for n in 0..30 {
            FAIL_ALLOC.with(|f| f.set(Some(n)));
            let r = d.edit_snapshot().unwrap().prepare_pattern(
                d.id(),
                d.version(),
                4095,
                &[0x35, 0x46, 0xf7],
                4098,
                EditMode::Insert,
                &mut NoControl,
            );
            FAIL_ALLOC.with(|f| f.set(None));
            if r.is_ok() {
                break;
            }
            assert!(matches!(r, Err(Error::Allocation { .. })));
            failures += 1;
            verify(&d, &base, &base);
            assert_eq!(d.version(), version);
            assert_eq!(h.summary(d.id()), d_hist);
            assert_eq!(h.summary(other.id()), other_hist);
        }
        assert!(failures >= 5, "failures={failures}");
        struct CancelAt {
            threshold: u64,
            stop: bool,
        }
        impl Control for CancelAt {
            fn cancelled(&mut self) -> bool {
                self.stop
            }
            fn progress(&mut self, p: Progress) {
                if p.processed >= self.threshold {
                    self.stop = true
                }
            }
        }
        for threshold in [0, 1, 4098, 8193] {
            let r = d.edit_snapshot().unwrap().prepare_pattern(
                d.id(),
                d.version(),
                4095,
                &[1],
                4098,
                EditMode::Insert,
                &mut CancelAt {
                    threshold,
                    stop: false,
                },
            );
            assert!(matches!(r, Err(Error::Cancelled)));
            verify(&d, &base, &base);
            assert_eq!(h.summary(d.id()), d_hist);
            assert_eq!(h.summary(other.id()), other_hist);
        }
        let r = Document::new_bin_with_control(
            10000,
            &[1],
            &mut CancelAt {
                threshold: 0,
                stop: false,
            },
        );
        assert!(matches!(r, Err(Error::Cancelled)));
        // Replaying a restored original block requires a fresh fallible allocation.
        let before = h.summary(d.id());
        let pending = h.prepare_move(d.id(), true).unwrap();
        let result = pending.prepare(
            &d.edit_snapshot().unwrap(),
            d.version(),
            &mut CancelAt {
                threshold: 0,
                stop: false,
            },
        );
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(h.summary(d.id()), before);
        verify(&d, &base, &base);
        drop(pending);
        FAIL_ALLOC.with(|f| f.set(Some(0)));
        let r = redo(&mut h, &mut d);
        FAIL_ALLOC.with(|f| f.set(None));
        assert!(matches!(r, Err(Error::Allocation { .. })));
        assert_eq!(h.summary(d.id()), before);
        verify(&d, &base, &base);
        let pending = h.prepare_move(d.id(), true).unwrap();
        FAIL_ALLOC.with(|f| f.set(Some(3))); // exchange, plan, first block, then second fails
        let r = pending.prepare(&d.edit_snapshot().unwrap(), d.version(), &mut NoControl);
        FAIL_ALLOC.with(|f| f.set(None));
        assert!(matches!(r, Err(Error::Allocation { .. })));
        drop(pending);
        assert_eq!(h.summary(d.id()), before);
        verify(&d, &base, &base);
        redo(&mut h, &mut d).unwrap();
        assert_eq!(d.memory_usage().original_blocks, 2);
        undo(&mut h, &mut d).unwrap();
        verify(&d, &base, &base);

        let mut d = file(&temp, "merge-grow.bin", &[0, 0]);
        let mut h = History::default();
        let id = d.id();
        h.type_byte(&mut d, id, 0, 0, 1, EditMode::Overwrite, 0)
            .unwrap();
        let state = h.summary(id);
        let current_usage = d.memory_usage();
        let p = d
            .edit_snapshot()
            .unwrap()
            .prepare_pattern(id, 1, 1, &[2], 1, EditMode::Overwrite, &mut NoControl)
            .unwrap()
            .with_typing_time(100);
        FAIL_ALLOC.with(|f| f.set(Some(0))); // merge payload must grow before old entry is removed
        let r = h.commit_prepared(&mut d, p);
        FAIL_ALLOC.with(|f| f.set(None));
        assert!(matches!(r, Err(Error::Allocation { .. })));
        verify(&d, &[1, 0], &[0, 0]);
        assert_eq!(d.version(), 1);
        assert_eq!(h.summary(id), state);
        assert_eq!(d.memory_usage(), current_usage);
        h.type_byte(&mut d, id, 1, 1, 2, EditMode::Overwrite, 100)
            .unwrap();
        assert_eq!(h.summary(id).undo, 1);
        undo(&mut h, &mut d).unwrap();
        verify(&d, &[0, 0], &[0, 0]);
    }

    // Independent small complete-array reference. Across two documents,
    // update history as separate stacks with current entry sequence.
    #[test]
    fn independent_array_model_across_4095_4096_4097_and_eviction() {
        struct RefEntry {
            before: Vec<u8>,
            after: Vec<u8>,
            seq: u64,
            redo: bool,
            doc: usize,
        }
        let temp = Temp::new();
        let bases = [
            (0..8193).map(|i| (i % 251) as u8).collect::<Vec<_>>(),
            vec![0; 4100],
        ];
        let mut current = bases.clone();
        let mut docs = [
            file(&temp, "model-a.bin", &bases[0]),
            file(&temp, "model-b.bin", &bases[1]),
        ];
        let mut entries: Vec<RefEntry> = Vec::new();
        let mut sequence = 0u64;
        let mut h = History::default();
        let mut seed = 0x67a3_4c39_819f_2241u64;
        let mut versions = [0u64; 2];
        for step in 0..650 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let i = (seed >> 32) as usize % 2;
            let kind = (seed >> 39) % 10;
            let doc = &mut docs[i];
            if kind < 7 {
                let mode = if kind == 0 || kind == 1 {
                    EditMode::Insert
                } else {
                    EditMode::Overwrite
                };
                let limit = current[i].len();
                let start = if step % 4 == 0 {
                    [4095, 4096, 4097, limit - 1][(step / 4) % 4].min(limit - 1)
                } else {
                    (seed as usize) % limit
                };
                let n = ((seed >> 43) % 10 + 1) as usize;
                let n = if mode == EditMode::Overwrite {
                    n.min(limit - start)
                } else {
                    n
                };
                let pat = if kind == 6 {
                    vec![current[i][start]]
                } else {
                    vec![(seed >> 18) as u8, 0x35, 0x46]
                };
                let before = current[i].clone();
                let newbytes = (0..n).map(|a| pat[a % pat.len()]).collect::<Vec<_>>();
                if mode == EditMode::Insert {
                    current[i].splice(start..start, newbytes);
                } else {
                    current[i][start..start + n].copy_from_slice(&newbytes);
                }
                let r = batch(&mut h, doc, start as u64, &pat, n as u64, mode).unwrap();
                assert_eq!(r.changed, before != current[i], "step {step}");
                if before != current[i] {
                    versions[i] += 1;
                    sequence += 1;
                    entries.retain(|e| e.doc != i || !e.redo);
                    entries.push(RefEntry {
                        before,
                        after: current[i].clone(),
                        seq: sequence,
                        redo: false,
                        doc: i,
                    });
                    if entries.len() > HISTORY_STEPS {
                        let idx = entries
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, e)| e.seq)
                            .unwrap()
                            .0;
                        entries.remove(idx);
                    }
                }
            } else {
                let redoing = kind == 9;
                let idx = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.doc == i && e.redo == redoing)
                    .max_by_key(|(_, e)| e.seq)
                    .map(|(j, _)| j);
                let r = if redoing {
                    redo(&mut h, doc)
                } else {
                    undo(&mut h, doc)
                };
                if let Some(j) = idx {
                    r.unwrap();
                    versions[i] += 1;
                    sequence += 1;
                    let e = &mut entries[j];
                    current[i] = if redoing {
                        e.after.clone()
                    } else {
                        e.before.clone()
                    };
                    e.redo = !redoing;
                    e.seq = sequence;
                } else {
                    assert!(matches!(r, Err(Error::NoHistory)));
                }
            }
            for j in 0..2 {
                verify(&docs[j], &current[j], &bases[j]);
                assert_eq!(docs[j].version(), versions[j]);
                let s = h.summary(docs[j].id());
                assert_eq!(s.steps, entries.len());
                assert_eq!(
                    s.undo,
                    entries.iter().filter(|e| e.doc == j && !e.redo).count()
                );
                assert_eq!(
                    s.redo,
                    entries.iter().filter(|e| e.doc == j && e.redo).count()
                );
                assert!(s.bytes <= HISTORY_BYTES);
            }
        }
        assert_eq!(
            std::fs::read(docs[0].source_opt().unwrap().path()).unwrap(),
            bases[0]
        );
        assert_eq!(
            std::fs::read(docs[1].source_opt().unwrap().path()).unwrap(),
            bases[1]
        );
    }
    fn report_large(label: &str, d: &Document, h: &History, elapsed: std::time::Duration) {
        println!(
            "{label} data={:?} history={:?} entry_overhead={ENTRY_OVERHEAD} {} duration_ms={}",
            d.memory_usage(),
            h.summary(d.id()),
            rss(),
            elapsed.as_millis()
        );
    }
    fn report_prepared(label: &str, p: &PreparedEdit, elapsed: std::time::Duration) {
        let replacement = p.replacement.as_ref().map_or(0, |v| v.capacity());
        let history = p.entry.as_ref().map_or(0, |v| v.capacity());
        let blocks = p
            .blocks
            .iter()
            .filter_map(|c| match c {
                BlockChange::Add(_, b) => Some(b.bytes.capacity()),
                _ => None,
            })
            .sum::<usize>();
        let entries = p.blocks.capacity() * size_of::<BlockChange>();
        let write = p.splice.as_ref().map_or(0, |s| s.write.capacity());
        // Insert history and write may share the same allocation.
        let shared_write = p
            .splice
            .as_ref()
            .zip(p.entry.as_ref())
            .is_some_and(|(s, e)| Arc::ptr_eq(&s.write, e));
        println!(
            "{label} replacement={replacement} history_payload={history} original_blocks={blocks} plan_index={entries} write_payload={write} shared_write={shared_write} {} duration_ms={}",
            rss(),
            elapsed.as_millis()
        );
    }
    fn large_batch(
        h: &mut History,
        d: &mut Document,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
    ) {
        let before = std::time::Instant::now();
        let p = d
            .edit_snapshot()
            .unwrap()
            .prepare_pattern(
                d.id(),
                d.version(),
                start,
                pattern,
                len,
                mode,
                &mut NoControl,
            )
            .unwrap();
        report_prepared("prepare batch", &p, before.elapsed());
        let at = std::time::Instant::now();
        let r = h.commit_prepared(d, p).unwrap();
        assert!(r.changed);
        report_large("commit batch", d, h, at.elapsed());
        println!("batch total_ms={}", before.elapsed().as_millis());
    }
    fn large_move(h: &mut History, d: &mut Document, redo: bool) {
        let before = std::time::Instant::now();
        let p = h
            .prepare_move(d.id(), redo)
            .unwrap()
            .prepare(&d.edit_snapshot().unwrap(), d.version(), &mut NoControl)
            .unwrap();
        report_prepared(
            if redo { "prepare redo" } else { "prepare undo" },
            &p,
            before.elapsed(),
        );
        let at = std::time::Instant::now();
        h.commit_prepared(d, p).unwrap();
        report_large(
            if redo { "commit redo" } else { "commit undo" },
            d,
            h,
            at.elapsed(),
        );
        println!("move total_ms={}", before.elapsed().as_millis());
    }
    fn current(d: &Document) -> &[u8] {
        match &d.storage {
            Storage::Contiguous(v) => v,
            _ => panic!("not contiguous"),
        }
    }
    fn source_sha(path: &std::path::Path) -> [u8; 32] {
        use std::io::Read;
        let mut f = std::fs::File::open(path).unwrap();
        let mut buffer = vec![0; 1024 * 1024];
        let mut hash = Sha256::new();
        loop {
            let n = f.read(&mut buffer).unwrap();
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        hash.finalize().into()
    }
    fn large_resize(h: &mut History, d: &mut Document, request: EditRequest) {
        let at = std::time::Instant::now();
        let p = d
            .edit_snapshot()
            .unwrap()
            .prepare_resize(d.id(), d.version(), request, &mut NoControl)
            .unwrap();
        report_prepared("prepare resize", &p, at.elapsed());
        let at = std::time::Instant::now();
        h.commit_prepared(d, p).unwrap();
        report_large("commit resize", d, h, at.elapsed());
    }
    #[test]
    #[ignore = "manual 3C 256 MiB capacity; run alone"]
    fn actual_3c_38_capacity_resize() {
        use crate::test_support::{extend_sparse, preflight};
        let t = Temp::new();
        let path = t.path("near.bin");
        preflight(path.parent().unwrap(), 2 * EDIT_LIMIT, 8 * EDIT_LIMIT);
        let f = std::fs::File::create(&path).unwrap();
        extend_sparse(&f, &path, EDIT_LIMIT - 1).unwrap();
        drop(f);
        let sha = source_sha(&path);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        large_resize(
            &mut h,
            &mut d,
            EditRequest::Expand {
                target: EDIT_LIMIT,
                fill: 255,
            },
        );
        assert_eq!(current(&d).len(), EDIT_LIMIT as usize);
        assert_eq!(d.data_capacity(), EDIT_LIMIT);
        assert_eq!(d.editable_byte(EDIT_LIMIT - 1), Some(255));
        assert!(
            resize(
                &mut h,
                &mut d,
                EditRequest::Expand {
                    target: EDIT_LIMIT + 1,
                    fill: 255
                }
            )
            .is_err()
        );
        assert!(batch(&mut h, &mut d, EDIT_LIMIT, &[1], 1, EditMode::Insert).is_err());
        batch(
            &mut h,
            &mut d,
            EDIT_LIMIT - 1,
            &[0xaa],
            1,
            EditMode::Overwrite,
        )
        .unwrap();
        resize(
            &mut h,
            &mut d,
            EditRequest::Crop {
                target: EDIT_LIMIT - 1,
            },
        )
        .unwrap();
        resize(
            &mut h,
            &mut d,
            EditRequest::Expand {
                target: EDIT_LIMIT,
                fill: 255,
            },
        )
        .unwrap();
        assert_eq!(d.editable_byte(EDIT_LIMIT - 1), Some(255));
        assert!(
            current(&d)[..EDIT_LIMIT as usize - 1]
                .iter()
                .all(|&b| b == 0)
        );
        assert_eq!(source_sha(&path), sha);
        h.forget(d.id());
        drop(d);
        let big = t.path("big.bin");
        let f = std::fs::File::create(&big).unwrap();
        extend_sparse(&f, &big, EDIT_LIMIT + 1).unwrap();
        drop(f);
        let mut d = Document::open(big, OpenOptions::default()).unwrap();
        assert_eq!(d.permission(), Permission::CapacityReadOnly);
        assert!(resize(&mut h, &mut d, EditRequest::Crop { target: 1 }).is_err());
    }
    #[test]
    #[ignore = "manual 3C 240 MiB delete; run alone"]
    fn actual_3c_39_delete_first_and_tail() {
        use crate::test_support::preflight;
        use std::io::Write;
        const N: u64 = 240 * 1024 * 1024;
        let t = Temp::new();
        let path = t.path("alternating.bin");
        preflight(path.parent().unwrap(), 2 * N, 8 * EDIT_LIMIT);
        let mut f = std::fs::File::create(&path).unwrap();
        let chunk = (0..1024 * 1024)
            .map(|i| if i % 2 == 0 { 0 } else { 255 })
            .collect::<Vec<_>>();
        for _ in 0..240 {
            f.write_all(&chunk).unwrap();
        }
        drop(f);
        let sha = source_sha(&path);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        large_resize(
            &mut h,
            &mut d,
            EditRequest::Delete(ByteRange::from_len(0, 1).unwrap()),
        );
        assert_eq!(d.bounds.len(), N - 1);
        assert_eq!(d.memory_usage().original_blocks, 61440);
        assert_eq!(h.summary(d.id()).bytes, ENTRY_OVERHEAD + 1);
        assert!(
            current(&d)
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 255 } else { 0 })
        );
        large_move(&mut h, &mut d, false);
        assert!(!d.modified());
        assert!(
            current(&d)
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 0 } else { 255 })
        );
        large_move(&mut h, &mut d, true);
        assert!(
            current(&d)
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 255 } else { 0 })
        );
        large_move(&mut h, &mut d, false);
        h.forget(d.id());
        resize(
            &mut h,
            &mut d,
            EditRequest::Delete(ByteRange::from_len(N - 1, 1).unwrap()),
        )
        .unwrap();
        assert_eq!(d.memory_usage().original_blocks, 1);
        assert_eq!(h.summary(d.id()).bytes, ENTRY_OVERHEAD + 1);
        assert!(
            current(&d)
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 0 } else { 255 })
        );
        undo(&mut h, &mut d).unwrap();
        assert!(!d.modified());
        assert_eq!(source_sha(&path), sha);
    }
    #[test]
    #[ignore = "manual 3C full clear and history ceiling; run alone"]
    fn actual_3c_40_41_clear_and_history_ceiling() {
        use crate::test_support::{extend_sparse, preflight};
        use std::io::Write;
        const M: u64 = 1024 * 1024;
        let t = Temp::new();
        let path = t.path("ff.bin");
        preflight(path.parent().unwrap(), 3 * EDIT_LIMIT, 8 * EDIT_LIMIT);
        let mut f = std::fs::File::create(&path).unwrap();
        let chunk = vec![255; M as usize];
        for _ in 0..256 {
            f.write_all(&chunk).unwrap();
        }
        drop(f);
        let sha = source_sha(&path);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        large_resize(&mut h, &mut d, EditRequest::Crop { target: 0 });
        assert!(current(&d).is_empty());
        assert_eq!(d.memory_usage().original_blocks, 65536);
        assert!(d.modified());
        assert_eq!(h.summary(d.id()).bytes, EDIT_LIMIT + ENTRY_OVERHEAD);
        large_move(&mut h, &mut d, false);
        assert!(!d.modified());
        assert_eq!(d.memory_usage().original_blocks, 0);
        assert!(current(&d).iter().all(|&b| b == 255));
        large_move(&mut h, &mut d, true);
        assert!(current(&d).is_empty());
        let at = std::time::Instant::now();
        for _ in 0..8 {
            let start = d.bounds.len();
            batch(&mut h, &mut d, start, &[255], 1, EditMode::Insert).unwrap();
            assert_eq!(d.memory_usage().original_blocks, 65536);
        }
        println!(
            "eight tiny post-clear inserts ms={}",
            at.elapsed().as_millis()
        );
        // Undo each tiny insertion to empty without scanning the absent baseline.
        for _ in 0..8 {
            undo(&mut h, &mut d).unwrap();
        }
        assert!(current(&d).is_empty());
        h.forget(d.id());
        drop(d);
        assert_eq!(source_sha(&path), sha);
        let path = t.path("zero.bin");
        let f = std::fs::File::create(&path).unwrap();
        extend_sparse(&f, &path, EDIT_LIMIT).unwrap();
        drop(f);
        let sha = source_sha(&path);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        large_batch(&mut h, &mut d, 0, &[0xaa], 255 * M, EditMode::Overwrite);
        large_resize(&mut h, &mut d, EditRequest::Crop { target: 0 });
        assert_eq!(h.summary(d.id()).bytes, 511 * M + 2 * ENTRY_OVERHEAD);
        large_resize(
            &mut h,
            &mut d,
            EditRequest::Expand {
                target: 2 * M,
                fill: 0xbb,
            },
        );
        assert_eq!(h.summary(d.id()).bytes, 258 * M + 2 * ENTRY_OVERHEAD);
        assert_eq!(h.summary(d.id()).undo, 2);
        large_move(&mut h, &mut d, false);
        assert!(current(&d).is_empty());
        large_move(&mut h, &mut d, false);
        assert!(current(&d)[..(255 * M) as usize].iter().all(|&b| b == 0xaa));
        assert!(current(&d)[(255 * M) as usize..].iter().all(|&b| b == 0));
        assert!(d.modified());
        large_move(&mut h, &mut d, true);
        assert!(current(&d).is_empty());
        large_move(&mut h, &mut d, true);
        assert!(current(&d).iter().all(|&b| b == 0xbb));
        assert_eq!(source_sha(&path), sha);
    }
    #[test]
    #[ignore = "manual real 256 MiB, run alone after memory preflight"]
    fn actual_3b_256m_full_overwrite_and_capacity() {
        use crate::test_support::{extend_sparse, preflight};
        let t = Temp::new();
        let path = t.path("256m.bin");
        preflight(path.parent().unwrap(), 2 * EDIT_LIMIT, 8 * EDIT_LIMIT);
        let f = std::fs::File::create(&path).unwrap();
        extend_sparse(&f, &path, EDIT_LIMIT).unwrap();
        drop(f);
        let sha = source_sha(&path);
        let start = std::time::Instant::now();
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        report_large("opened", &d, &h, start.elapsed());
        assert!(d.can_edit());
        assert!(batch(&mut h, &mut d, EDIT_LIMIT, &[1], 1, EditMode::Insert).is_err());
        batch(&mut h, &mut d, EDIT_LIMIT - 1, &[1], 1, EditMode::Overwrite).unwrap();
        assert_eq!(d.memory_usage().original_blocks, 1);
        report_large("one byte", &d, &h, start.elapsed());
        batch(&mut h, &mut d, EDIT_LIMIT - 2, &[2], 1, EditMode::Overwrite).unwrap();
        assert_eq!(d.memory_usage().original_blocks, 1);
        report_large("same block", &d, &h, start.elapsed());
        undo(&mut h, &mut d).unwrap();
        undo(&mut h, &mut d).unwrap();
        h.forget(d.id());
        large_batch(&mut h, &mut d, 0, &[0xaa], 1024 * 1024, EditMode::Overwrite);
        assert_eq!(d.memory_usage().original_blocks, 256);
        large_move(&mut h, &mut d, false);
        h.forget(d.id());
        large_batch(&mut h, &mut d, 1, &[0xbb], 1024 * 1024, EditMode::Overwrite);
        assert_eq!(d.memory_usage().original_blocks, 257);
        large_move(&mut h, &mut d, false);
        h.forget(d.id());
        large_batch(&mut h, &mut d, 0, &[0xaa], EDIT_LIMIT, EditMode::Overwrite);
        assert_eq!(d.memory_usage().original_blocks, 65536);
        assert_eq!(d.memory_usage().original_bytes, EDIT_LIMIT);
        assert_eq!(h.summary(d.id()).undo, 1);
        assert_eq!(h.summary(d.id()).bytes, EDIT_LIMIT + ENTRY_OVERHEAD);
        assert!(current(&d).iter().all(|&b| b == 0xaa));
        assert!(d.modified_at(0) && d.modified_at(EDIT_LIMIT - 1));
        large_move(&mut h, &mut d, false);
        assert_eq!(d.memory_usage().original_blocks, 0);
        assert!(!d.modified());
        assert!(current(&d).iter().all(|&b| b == 0));
        large_move(&mut h, &mut d, true);
        assert_eq!(d.memory_usage().original_blocks, 65536);
        assert!(d.modified());
        assert!(current(&d).iter().all(|&b| b == 0xaa));
        h.forget(d.id());
        drop(d);
        println!("closed {}", rss());
        assert_eq!(source_sha(&path), sha);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), EDIT_LIMIT);
        let bigger = t.path("bigger.bin");
        let f = std::fs::File::create(&bigger).unwrap();
        extend_sparse(&f, &bigger, EDIT_LIMIT + 1).unwrap();
        drop(f);
        let mut read = Document::open(&bigger, OpenOptions::default()).unwrap();
        assert_eq!(read.permission(), Permission::CapacityReadOnly);
        assert_eq!(read.memory_usage().original_index_bytes, 0);
        assert!(batch(&mut h, &mut read, 0, &[1], 1, EditMode::Overwrite).is_err());
        drop(read);
        let mut near = Document::new_bin(EDIT_LIMIT - 1, &[0]).unwrap();
        let n = near.bounds.len();
        large_batch(&mut h, &mut near, n, &[1], 1, EditMode::Insert);
        assert_eq!(near.bounds.len(), EDIT_LIMIT);
        assert_eq!(near.data_capacity(), EDIT_LIMIT);
        assert_eq!(h.summary(near.id()).bytes, ENTRY_OVERHEAD + 1);
        assert!(batch(&mut h, &mut near, EDIT_LIMIT, &[1], 1, EditMode::Insert).is_err());
        large_move(&mut h, &mut near, false);
        assert_eq!(near.bounds.len(), n);
        assert_eq!(near.data_capacity(), EDIT_LIMIT);
        large_move(&mut h, &mut near, true);
        assert_eq!(near.bounds.len(), EDIT_LIMIT);
        assert_eq!(near.data_capacity(), EDIT_LIMIT);
        assert_eq!(near.editable_byte(n), Some(1));
        h.forget(near.id());
        drop(near);
        assert!(Document::new_bin(EDIT_LIMIT + 1, &[0]).is_err());
    }
    #[test]
    #[ignore = "manual 240 MiB shifted baseline, run alone"]
    fn actual_3b_240m_front_insert_and_append() {
        use crate::test_support::preflight;
        use std::io::Write;
        const SIZE: u64 = 240 * 1024 * 1024;
        let t = Temp::new();
        let path = t.path("alternating.bin");
        preflight(path.parent().unwrap(), 2 * SIZE, 8 * EDIT_LIMIT);
        let mut f = std::fs::File::create(&path).unwrap();
        let chunk = (0..1024 * 1024)
            .map(|i| if i % 2 == 0 { 0 } else { 0xff })
            .collect::<Vec<_>>();
        for _ in 0..240 {
            f.write_all(&chunk).unwrap();
        }
        drop(f);
        let sha = source_sha(&path);
        let at = std::time::Instant::now();
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        report_large("opened", &d, &h, at.elapsed());
        large_batch(&mut h, &mut d, 0, &[0xaa], 1, EditMode::Insert);
        assert_eq!(d.bounds.len(), SIZE + 1);
        assert_eq!(d.memory_usage().original_blocks, 61440);
        assert_eq!(d.memory_usage().original_bytes, SIZE);
        assert_eq!(h.summary(d.id()).bytes, ENTRY_OVERHEAD + 1);
        assert_eq!(current(&d)[0], 0xaa);
        assert!(
            current(&d)[1..]
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 0 } else { 0xff })
        );
        assert!(d.modified_at(0) && d.modified_at(SIZE - 1) && d.modified_at(SIZE));
        let cost = h.summary(d.id()).bytes;
        large_move(&mut h, &mut d, false);
        assert!(!d.modified());
        assert_eq!(d.memory_usage().original_blocks, 0);
        assert!(
            current(&d)
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 0 } else { 0xff })
        );
        large_move(&mut h, &mut d, true);
        assert_eq!(d.memory_usage().original_blocks, 61440);
        assert_eq!(h.summary(d.id()).bytes, cost);
        assert!(
            current(&d)[1..]
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 0 } else { 0xff })
        );
        large_move(&mut h, &mut d, false);
        h.forget(d.id());
        let at = std::time::Instant::now();
        batch(&mut h, &mut d, SIZE, &[0xaa], 1, EditMode::Insert).unwrap();
        report_large("append", &d, &h, at.elapsed());
        assert_eq!(d.bounds.len(), SIZE + 1);
        assert_eq!(d.memory_usage().original_blocks, 0);
        assert_eq!(h.summary(d.id()).bytes, cost);
        assert_eq!(current(&d)[SIZE as usize], 0xaa);
        assert!(
            current(&d)[..SIZE as usize]
                .iter()
                .enumerate()
                .all(|(i, &b)| b == if i % 2 == 0 { 0 } else { 0xff })
        );
        undo(&mut h, &mut d).unwrap();
        assert_eq!(d.bounds.len(), SIZE);
        assert!(!d.modified());
        redo(&mut h, &mut d).unwrap();
        assert_eq!(current(&d)[SIZE as usize], 0xaa);
        h.forget(d.id());
        drop(d);
        println!("closed {}", rss());
        assert_eq!(source_sha(&path), sha);
    }
    #[test]
    #[ignore = "manual real history capacity near 512 MiB, run alone"]
    fn actual_3b_history_byte_ceiling() {
        use crate::test_support::{extend_sparse, preflight};
        const M: u64 = 1024 * 1024;
        let t = Temp::new();
        let path = t.path("history.bin");
        preflight(path.parent().unwrap(), 2 * EDIT_LIMIT, 8 * EDIT_LIMIT);
        let f = std::fs::File::create(&path).unwrap();
        extend_sparse(&f, &path, EDIT_LIMIT).unwrap();
        drop(f);
        let sha = source_sha(&path);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        report_large("opened", &d, &h, std::time::Duration::ZERO);
        large_batch(&mut h, &mut d, 0, &[0xaa], EDIT_LIMIT, EditMode::Overwrite);
        large_batch(&mut h, &mut d, 0, &[0xbb], 255 * M, EditMode::Overwrite);
        assert_eq!(h.summary(d.id()).steps, 2);
        assert_eq!(h.summary(d.id()).bytes, 511 * M + 2 * ENTRY_OVERHEAD);
        large_batch(&mut h, &mut d, 0, &[0xcc], 2 * M, EditMode::Overwrite);
        assert_eq!(h.summary(d.id()).steps, 2);
        assert_eq!(h.summary(d.id()).bytes, 257 * M + 2 * ENTRY_OVERHEAD);
        assert!(current(&d)[..2 * M as usize].iter().all(|&b| b == 0xcc));
        large_move(&mut h, &mut d, false);
        assert!(current(&d)[..255 * M as usize].iter().all(|&b| b == 0xbb));
        assert!(current(&d)[255 * M as usize..].iter().all(|&b| b == 0xaa));
        large_move(&mut h, &mut d, false);
        assert!(current(&d).iter().all(|&b| b == 0xaa));
        assert!(undo(&mut h, &mut d).is_err());
        large_move(&mut h, &mut d, true);
        assert!(current(&d)[..255 * M as usize].iter().all(|&b| b == 0xbb));
        large_move(&mut h, &mut d, true);
        let data = current(&d);
        assert!(data[..2 * M as usize].iter().all(|&b| b == 0xcc));
        assert!(
            data[2 * M as usize..255 * M as usize]
                .iter()
                .all(|&b| b == 0xbb)
        );
        assert!(data[255 * M as usize..].iter().all(|&b| b == 0xaa));
        h.forget(d.id());
        drop(d);
        println!("closed {}", rss());
        assert_eq!(source_sha(&path), sha);
    }
}

#[cfg(test)]
mod review_3c_followup {
    use super::*;

    #[test]
    fn review_3c_replay_real_cost_mismatch_is_atomic() {
        let mut d = Document::new_bin(3, &[0]).unwrap();
        let mut h = History::default();
        let id = d.id();
        h.type_byte(&mut d, id, 0, 0, 0xaa, EditMode::Overwrite, 0)
            .unwrap();
        let old = h.summary(id);
        let replay = h.prepare_move(id, false).unwrap();
        let mut prepared = replay
            .prepare(&d.edit_snapshot().unwrap(), d.version(), &mut NoControl)
            .unwrap();
        let original_payload = prepared.entry.take().unwrap();
        let mut larger = Vec::with_capacity(original_payload.capacity() + 64);
        larger.extend_from_slice(&original_payload);
        let real_cost = ENTRY_OVERHEAD + larger.capacity() as u64;
        assert_ne!(real_cost, old.bytes);
        prepared.entry = Some(Arc::new(larger));
        drop(replay);
        assert!(
            matches!(h.commit_prepared(&mut d, prepared), Err(Error::Allocation { requested }) if requested == real_cost)
        );
        assert_eq!(h.summary(id), old);
        assert_eq!(d.version(), 1);
        assert_eq!(d.editable_byte(0), Some(0xaa));
        h.undo(&mut d, id, 1).unwrap();
        assert_eq!(d.editable_byte(0), Some(0));
        assert_eq!(h.summary(id).bytes, old.bytes);
    }

    #[test]
    fn tail_trim_preparation_is_atomic_and_preserves_replay() {
        let len = 600_000;
        let target = len - 262_144;
        let mut d = Document::new_bin(len, &[0xff]).unwrap();
        let id = d.id();
        let mut h = History::default();
        let req = EditRequest::Crop { target };
        let orig = d.memory_usage();
        let old = h.summary(id);
        let snapshot = d.edit_snapshot().unwrap();
        let p = snapshot.prepare_resize(id, 0, req, &mut NoControl).unwrap();
        assert!(p.replacement.is_none());
        drop(p); // A prepared result can be cancelled without any change.
        let p = snapshot.prepare_resize(id, 0, req, &mut NoControl).unwrap();
        assert!(matches!(
            h.commit_prepared(&mut d, p),
            Err(Error::StaleEdit)
        ));
        assert_eq!(d.memory_usage(), orig);
        assert_eq!(d.version(), 0);
        assert_eq!(h.summary(id), old);
        drop(snapshot);
        let mut failures = 0;
        for ordinal in 0..80 {
            FAIL_ALLOC.with(|f| f.set(Some(ordinal)));
            let p = d
                .edit_snapshot()
                .unwrap()
                .prepare_resize(id, 0, req, &mut NoControl);
            FAIL_ALLOC.with(|f| f.set(None));
            if matches!(p, Err(Error::Allocation { .. })) {
                failures += 1;
            }
            assert_eq!(d.version(), 0);
            assert_eq!(d.memory_usage(), orig);
            assert_eq!(h.summary(id), old);
        }
        assert!(failures >= 3);
        let p = d
            .edit_snapshot()
            .unwrap()
            .prepare_resize(id, 0, req, &mut NoControl)
            .unwrap();
        assert!(p.replacement.is_none());
        h.commit_prepared(&mut d, p).unwrap();
        assert_eq!(d.bounds().len(), target);
        assert_eq!(d.data_capacity(), orig.data_capacity);
        let undo = h.prepare_move(id, false).unwrap();
        assert_eq!(undo.resulting_len(target).unwrap(), len);
        assert!(undo.resulting_len(EDIT_LIMIT).is_err());
        drop(undo);
        h.undo(&mut d, id, 1).unwrap();
        assert_eq!(d.bounds().len(), len);
        assert_eq!(d.editable_byte(len - 1), Some(0xff));
        let redo = h.prepare_move(id, true).unwrap();
        assert_eq!(redo.resulting_len(len).unwrap(), target);
        assert!(redo.resulting_len(0).is_err());
        let p = redo
            .prepare(&d.edit_snapshot().unwrap(), d.version(), &mut NoControl)
            .unwrap();
        assert!(p.replacement.is_none());
        drop(redo);
        h.commit_prepared(&mut d, p).unwrap();
        assert_eq!(d.bounds().len(), target);
        let clear = d
            .edit_snapshot()
            .unwrap()
            .prepare_resize(
                id,
                d.version(),
                EditRequest::Crop { target: 0 },
                &mut NoControl,
            )
            .unwrap();
        assert!(clear.replacement.is_some());
    }
}
