//! File and clipboard transfers. The preview owns the exact edit to be confirmed.
use super::*;

pub const CLIPBOARD_LIMIT: u64 = 4 * 1024 * 1024;
pub(super) type WriteMask = Arc<Vec<ByteRange>>;

pub(super) fn mask_cost(mask: &Option<WriteMask>) -> u64 {
    mask.as_ref().map_or(0, |m| {
        (m.capacity() * size_of::<ByteRange>()
            + size_of::<Vec<ByteRange>>()
            + 2 * size_of::<usize>()) as u64
    })
}

const HEX: &[u8] = b"0123456789ABCDEF";

impl SourceInfo {
    /// Check a paged BIN selection against the exact HEX text awaiting delivery.
    pub fn verify_hex_copy(
        &self,
        range: ByteRange,
        text: &str,
        c: &mut dyn Control,
    ) -> Result<(), Error> {
        if range.is_empty()
            || range.len() > CLIPBOARD_LIMIT
            || range.end() > self.original_len()
            || text.len() as u64 != range.len() * 3 - 1
        {
            return Err(Error::InvalidRange);
        }
        self.verify_copy(range, c, |done, b| {
            let i = done * 3;
            let pair = [HEX[(b >> 4) as usize], HEX[(b & 15) as usize]];
            text.as_bytes()[i..i + 2] == pair && (i == 0 || text.as_bytes()[i - 1] == b' ')
        })
    }

    pub fn verify_c_copy(
        &self,
        range: ByteRange,
        bytes: &[u8],
        c: &mut dyn Control,
    ) -> Result<(), Error> {
        if range.is_empty()
            || range.len() > C_ARRAY_LIMIT
            || range.end() > self.original_len()
            || range.len() != bytes.len() as u64
        {
            return Err(Error::InvalidRange);
        }
        self.verify_copy(range, c, |i, b| bytes[i] == b)
    }

    fn verify_copy(
        &self,
        range: ByteRange,
        c: &mut dyn Control,
        matches: impl Fn(usize, u8) -> bool,
    ) -> Result<(), Error> {
        use std::io::{Read, Seek, SeekFrom};
        check_cancel(c)?;
        let mut file = self.open_verified()?;
        file.seek(SeekFrom::Start(range.start()))
            .map_err(Error::SourceCheck)?;
        let mut buf = [0; CHUNK];
        let mut done = 0;
        let total = range.len() as usize;
        while done < total {
            progress(c, Stage::VerifySource, done as u64, Some(range.len()));
            check_cancel(c)?;
            let len = (total - done).min(buf.len());
            file.read_exact(&mut buf[..len])
                .map_err(Error::SourceCheck)?;
            for &b in &buf[..len] {
                if !matches(done, b) {
                    return Err(Error::SourceChanged);
                }
                done += 1;
            }
        }
        progress(c, Stage::VerifySource, range.len(), Some(range.len()));
        check_cancel(c)?;
        self.verify(&file)
    }
}

impl Document {
    /// Share resident data for a bounded sequential read without moving an
    /// editable document or exposing a second editable handle.
    pub fn copy_reader(&self) -> Option<Self> {
        if !self.can_edit() {
            return None;
        }
        let storage = match &self.storage {
            Storage::Contiguous(v) => Storage::Contiguous(v.clone()),
            Storage::EditableHex(h) => Storage::EditableHex(h.clone()),
            _ => return None,
        };
        Some(Self {
            id: self.id,
            output_invalid: false.into(),
            version: self.version,
            format: self.format,
            source: self.source.clone(),
            original: self.original.clone(),
            permission: Permission::RequestedReadOnly,
            bounds: self.bounds,
            defined: self.defined,
            storage,
        })
    }
    fn copy_parts(
        &mut self,
        range: ByteRange,
        limit: u64,
        c: &mut dyn Control,
    ) -> Result<Vec<Fragment>, Error> {
        if range.is_empty() {
            return Err(Error::InvalidRange);
        }
        if range.len() > limit {
            return Err(Error::ResourceLimit {
                requested: range.len(),
                limit,
            });
        }
        if self.defined_in(range, c)? != range.len() {
            return Err(Error::UndefinedBytes);
        }
        self.read_with_control(range, ReadMode::Sequential, c)
    }
    pub fn c_array_snapshot(
        &mut self,
        range: ByteRange,
        c: &mut dyn Control,
    ) -> Result<Vec<u8>, Error> {
        let parts = self.copy_parts(range, C_ARRAY_LIMIT, c)?;
        let mut out = allocate_bytes(range.len() as usize)?;
        for part in parts {
            check_cancel(c)?;
            let Fragment::Data { bytes, .. } = part else {
                return Err(Error::UndefinedBytes);
            };
            out.extend_from_slice(&bytes);
        }
        if out.len() as u64 != range.len() {
            return Err(Error::UndefinedBytes);
        }
        if matches!(self.storage, Storage::Paged(_)) {
            self.source_opt().unwrap().verify_snapshot()?;
        }
        check_cancel(c)?;
        Ok(out)
    }
    pub fn copy_hex(&mut self, range: ByteRange, c: &mut dyn Control) -> Result<String, Error> {
        let parts = self.copy_parts(range, CLIPBOARD_LIMIT, c)?;
        let mut out = allocate_bytes((range.len() * 3 - 1) as usize)?;
        for part in parts {
            let Fragment::Data { bytes, .. } = part else {
                return Err(Error::UndefinedBytes);
            };
            for chunk in bytes.chunks(CHUNK) {
                check_cancel(c)?;
                for &b in chunk {
                    if !out.is_empty() {
                        out.push(b' ');
                    }
                    out.push(HEX[(b >> 4) as usize]);
                    out.push(HEX[(b & 15) as usize]);
                }
            }
        }
        check_cancel(c)?;
        if matches!(self.storage, Storage::Paged(_)) {
            self.source_opt().unwrap().verify_snapshot()?;
        }
        Ok(String::from_utf8(out).expect("ASCII HEX"))
    }
}

pub struct TransferSource {
    file: Option<SourceInfo>,
    format: Format,
    bounds: ByteRange,
    // Sorted, gap-free runs. Bytes are packed in the same order.
    runs: Vec<ByteRange>,
    bytes: Arc<Vec<u8>>,
}
impl TransferSource {
    pub fn open(
        path: impl AsRef<Path>,
        format: FormatChoice,
        c: &mut dyn Control,
    ) -> Result<Self, Error> {
        let doc = Document::open_with_control(
            path,
            OpenOptions {
                format,
                read_only: true,
            },
            c,
        )?;
        if doc.defined == 0 {
            return Err(Error::EmptySource);
        }
        if doc.defined > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: doc.defined,
                limit: EDIT_LIMIT,
            });
        }
        let (runs, bytes) = match doc.storage {
            Storage::Contiguous(bytes) => (vec![doc.bounds], bytes),
            Storage::Sparse(hex) => {
                let requested = hex.allocation_bytes()
                    + doc.defined
                    + (hex.ranges().len() * size_of::<ByteRange>()) as u64;
                if requested > HEX_WORK_BUDGET as u64 {
                    return Err(Error::ResourceLimit {
                        requested,
                        limit: HEX_WORK_BUDGET as u64,
                    });
                }
                let mut runs = allocate(hex.ranges().len())?;
                let mut bytes = allocate_bytes(doc.defined as usize)?;
                for r in hex.ranges() {
                    runs.push(r);
                    let mut a = r.start;
                    while a < r.end {
                        check_cancel(c)?;
                        let chunk = hex.chunk_at(a).ok_or(Error::InvalidRange)?;
                        let n = chunk.len().min(CHUNK).min((r.end - a) as usize);
                        bytes.extend_from_slice(&chunk[..n]);
                        a += n as u64;
                    }
                }
                (runs, Arc::new(bytes))
            }
            _ => return Err(Error::EditUnavailable),
        };
        Ok(Self {
            file: doc.source,
            format: doc.format,
            bounds: doc.bounds,
            runs,
            bytes,
        })
    }
    pub fn paste(text: &str, c: &mut dyn Control) -> Result<Self, Error> {
        let bytes = parse_bytes(text, CLIPBOARD_LIMIT, c)?;
        let bounds = ByteRange::from_len(0, bytes.len() as u64)?;
        Ok(Self {
            file: None,
            format: Format::Binary,
            bounds,
            runs: vec![bounds],
            bytes: Arc::new(bytes),
        })
    }
    pub fn file(&self) -> Option<&SourceInfo> {
        self.file.as_ref()
    }
    pub fn format(&self) -> Format {
        self.format
    }
    pub fn bounds(&self) -> ByteRange {
        self.bounds
    }
    pub fn defined(&self) -> u64 {
        self.bytes.len() as u64
    }
    fn filled(&self, value: u8, c: &mut dyn Control) -> Result<Arc<Vec<u8>>, Error> {
        let mut out = allocate_bytes(self.bounds.len() as usize)?;
        let mut at = 0;
        for r in &self.runs {
            let offset = (r.start - self.bounds.start) as usize;
            while out.len() < offset {
                check_cancel(c)?;
                out.resize(offset.min(out.len() + CHUNK), value);
            }
            for chunk in self.bytes[at..at + r.len() as usize].chunks(CHUNK) {
                check_cancel(c)?;
                out.extend_from_slice(chunk);
            }
            at += r.len() as usize;
        }
        Ok(Arc::new(out))
    }
}

pub struct TransferPreview {
    pub range: ByteRange,
    pub mode: EditMode,
    pub written: u64,
    pub filled: u64,
    pub outside: u64,
    pub changed: u64,
    pub segments: usize,
    pub moved: u64,
    pub moved_segments: u64,
    pub moved_range: Option<ByteRange>,
    pub old_defined: u64,
    pub new_defined: u64,
    pub history_bytes: u64,
    /// Absolute address, prior value, result, and whether the position is written.
    pub samples: Vec<(u64, Option<u8>, Option<u8>, bool)>,
}
pub struct TransferPlan {
    preview: TransferPreview,
    edit: PreparedEdit,
    source: Option<SourceInfo>,
    selection: Option<ByteRange>,
}
impl TransferPlan {
    pub fn preview(&self) -> &TransferPreview {
        &self.preview
    }
    pub fn matches(&self, doc: &Document, selection: Option<ByteRange>) -> bool {
        doc.can_edit()
            && doc.id == self.edit.id
            && doc.version == self.edit.version
            && selection == self.selection
    }
    pub fn file(&self) -> Option<&SourceInfo> {
        self.source.as_ref()
    }
    pub fn evictions(&self, h: &History) -> Result<usize, Error> {
        if !self.edit.changed {
            return Ok(0);
        }
        Ok(
            h.plan_budget(self.edit.id, None, false, self.preview.history_bytes)?
                .1,
        )
    }
    pub fn confirm(
        mut self,
        evictions: usize,
        allow_outside: bool,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        if self.preview.outside > 0 && !allow_outside {
            return Err(Error::EditUnavailable);
        }
        self.edit.expected_evictions = Some(evictions);
        check_cancel(c)?;
        if let Some(file) = self.source {
            file.verify_content(c)?;
        }
        Ok(self.edit)
    }
}

impl EditSnapshot {
    pub fn plan_transfer(
        &self,
        src: &TransferSource,
        start: u64,
        mode: EditMode,
        fill: Option<u8>,
        selection: Option<ByteRange>,
        c: &mut dyn Control,
    ) -> Result<TransferPlan, Error> {
        check_cancel(c)?;
        let span = src.bounds.len();
        let range = ByteRange::from_len(start, span)?;
        let insert = mode == EditMode::Insert;
        let gaps = span - src.defined();
        let preserve = gaps > 0 && !insert && fill.is_none();
        let old_defined = self
            .hex
            .as_ref()
            .map_or(self.data.len() as u64, |h| h.geom.defined);
        let append = self.hex.as_ref().map_or(old_defined, |h| {
            if h.geom.bounds.is_empty() {
                h.geom.anchor
            } else {
                h.geom.bounds.end
            }
        });
        if let Some(s) = selection {
            s.within(self.hex.as_ref().map_or(
                ByteRange {
                    start: 0,
                    end: old_defined,
                },
                |h| h.geom.bounds,
            ))?;
            if s.is_empty() {
                return Err(Error::InvalidRange);
            }
        } else if !insert || start != append {
            return Err(Error::InvalidRange);
        }
        if let Some(hex) = &self.hex {
            if preserve {
                range.within(hex.geom.bounds)?;
            } else {
                hex.validate(start, span, mode)?;
            }
        } else {
            bounds_for(old_defined, start, span, mode)?;
        }
        let mut mask = None;
        if preserve {
            let mut writes = allocate(src.runs.len())?;
            for r in &src.runs {
                check_cancel(c)?;
                writes.push(ByteRange::from_len(
                    start + (r.start - src.bounds.start),
                    r.len(),
                )?);
            }
            mask = Some(Arc::new(writes));
        }
        let runs = mask
            .as_deref()
            .map_or(std::slice::from_ref(&range), Vec::as_slice);
        let written = if preserve { src.defined() } else { span };
        let mut new_defined = old_defined;
        let mut outside = 0;
        for &r in runs {
            check_cancel(c)?;
            if insert {
                new_defined += r.len();
            } else if let Some(hex) = &self.hex {
                new_defined += r.len() - hex.count(r);
            }
            if let Some(s) = selection.filter(|s| s.len() > 1) {
                outside += r.len() - r.end.min(s.end).saturating_sub(r.start.max(s.start));
            }
        }
        if new_defined > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: new_defined,
                limit: EDIT_LIMIT,
            });
        }
        let minimum = written + mask_cost(&mask) + ENTRY_OVERHEAD;
        if minimum > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested: minimum,
                limit: HISTORY_BYTES,
            });
        }
        let bytes = if !preserve && gaps > 0 {
            src.filled(fill.unwrap_or(0xff), c)?
        } else {
            src.bytes.clone()
        };
        let mut changed = 0;
        let mut first_change = None;
        let mut last_change = None;
        let mut at = 0;
        progress(c, Stage::PreviewEdit, 0, Some(written));
        for &r in runs {
            check_cancel(c)?;
            let data = &bytes[at..at + r.len() as usize];
            if insert {
                changed += r.len();
            } else {
                let mut a = r.start;
                while a < r.end {
                    check_cancel(c)?;
                    let end = r.end.min(a + CHUNK as u64);
                    let (old, n) = if let Some(hex) = &self.hex {
                        hex.chunk_or_gap(a, end)
                    } else {
                        (
                            Some(&self.data[a as usize..end as usize]),
                            (end - a) as usize,
                        )
                    };
                    let offset = (a - r.start) as usize;
                    let chunk = &data[offset..offset + n];
                    if old != Some(chunk) {
                        for (i, &v) in chunk.iter().enumerate() {
                            if old.is_none_or(|b| b[i] != v) {
                                let mark = (a + i as u64, v);
                                first_change.get_or_insert(mark);
                                last_change = Some(mark);
                                changed += 1;
                            }
                        }
                    }
                    a += n as u64;
                }
            }
            at += data.len();
            progress(c, Stage::PreviewEdit, at as u64, Some(written));
        }
        let (moved, moved_segments, moved_range) = if !insert || start == append {
            (0, 0, None)
        } else if let Some(hex) = &self.hex {
            hex.moved(start, c)?
        } else {
            (
                old_defined - start,
                1,
                Some(ByteRange::new(start, old_defined)?),
            )
        };
        // Always include the first and last differences and retained gaps,
        // even when all four are outside the bounded head/tail excerpts.
        let mut samples = allocate(20)?;
        let mut sample = |a, after: Option<u8>| {
            let before = if insert {
                None
            } else if let Some(hex) = &self.hex {
                hex.byte(a)
            } else {
                self.data.get(a as usize).copied()
            };
            samples.push((a, before, after.or(before), after.is_some()));
        };
        for (a, v) in [first_change, last_change].into_iter().flatten() {
            sample(a, Some(v));
        }
        if preserve {
            sample(runs[0].end, None);
            sample(runs.last().unwrap().start - 1, None);
        }
        let mut at = 0;
        let mut pos = start;
        for r in runs {
            check_cancel(c)?;
            for a in pos..r.start.min(start + 8) {
                sample(a, None);
            }
            for a in pos.max(range.end.saturating_sub(8))..r.start {
                sample(a, None);
            }
            for a in (r.start..r.end.min(start + 8))
                .chain(r.start.max(range.end.saturating_sub(8))..r.end)
            {
                sample(a, Some(bytes[at + (a - r.start) as usize]));
            }
            at += r.len() as usize;
            pos = r.end;
        }
        samples.sort_unstable_by_key(|x| x.0);
        samples.dedup_by_key(|x| x.0);
        let segments = runs.len();
        let edit = if changed == 0 {
            let len = self
                .hex
                .as_ref()
                .map_or(old_defined, |h| h.geom.bounds.len());
            PreparedEdit {
                id: self.id,
                version: self.version,
                range,
                mode,
                operation: mode.into(),
                old_len: len,
                new_len: len,
                changed: false,
                splice: None,
                replacement: None,
                blocks: vec![],
                entry: None,
                move_token: None,
                typing: None,
                sparse: None,
                mask: None,
                expected_evictions: None,
                replacement_summary: None,
            }
        } else if let Some(mask) = &mask {
            if let Some(hex) = &self.hex {
                hex.prepare_overlay(self, mask, bytes, c)?
            } else {
                self.binary_overlay(mask, bytes, true, c)?
            }
        } else {
            self.prepare_pattern(self.id, self.version, start, &bytes, span, mode, c)?
        };
        let history_bytes = if !edit.changed {
            0
        } else {
            ENTRY_OVERHEAD
                + mask_cost(&edit.mask)
                + edit.sparse.as_ref().map_or_else(
                    || edit.entry.as_ref().unwrap().capacity() as u64,
                    |(_, e)| e.cost(),
                )
        };
        if history_bytes > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested: history_bytes,
                limit: HISTORY_BYTES,
            });
        }
        check_cancel(c)?;
        Ok(TransferPlan {
            preview: TransferPreview {
                range,
                mode,
                written,
                filled: written - src.defined(),
                outside,
                changed,
                segments,
                moved,
                moved_segments,
                moved_range,
                old_defined,
                new_defined,
                history_bytes,
                samples,
            },
            edit,
            source: src.file.clone(),
            selection,
        })
    }

    pub(super) fn binary_overlay(
        &self,
        mask: &WriteMask,
        bytes: Arc<Vec<u8>>,
        background: bool,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let range = ByteRange::new(mask[0].start, mask.last().unwrap().end)?;
        let len = self.data.len() as u64;
        range.within(ByteRange::from_len(0, len)?)?;
        let mut prior = allocate_bytes(bytes.len())?;
        // Small scattered edits commit in place. Bound larger commits by
        // preparing a replacement on the worker, as for a contiguous batch.
        let mut replacement = if background && bytes.len() > CHUNK {
            Some(copy_bytes(&self.data, self.data.len(), c)?)
        } else {
            None
        };
        let mut blocks = allocate(self.original.slots.len().min(bytes.len()))?;
        let mut current = None;
        let mut different = 0;
        for r in mask.iter() {
            let mut a = r.start as usize;
            while a < r.end as usize {
                check_cancel(c)?;
                let index = a / BLOCK;
                let end = (r.end as usize).min((index + 1) * BLOCK);
                let old = &self.data[a..end];
                let new = &bytes[prior.len()..prior.len() + old.len()];
                if let Some(dst) = &mut replacement {
                    dst[a..end].copy_from_slice(new);
                }
                if a < self.original.base as usize {
                    let existing = self.original.slots[index].as_ref();
                    if current != Some(index) {
                        if let Some(previous) = current {
                            self.plan_block(previous, different, &mut blocks, c)?;
                        }
                        current = Some(index);
                        different = existing.map_or(0, |b| b.different);
                    }
                    let n = end.min(self.original.base as usize) - a;
                    for i in 0..n {
                        let base = existing.map_or(old[i], |b| b.bytes[a % BLOCK + i]);
                        different -= usize::from(base != old[i]);
                        different += usize::from(base != new[i]);
                    }
                }
                prior.extend_from_slice(old);
                a = end;
            }
        }
        if let Some(index) = current {
            self.plan_block(index, different, &mut blocks, c)?;
        }
        let splice = replacement.is_none().then_some(Splice {
            start: range.start as usize,
            removed: bytes.len(),
            write_len: bytes.len(),
            write: bytes,
        });
        Ok(PreparedEdit {
            id: self.id,
            version: self.version,
            mode: EditMode::Overwrite,
            operation: EditOperation::Overwrite,
            range,
            old_len: len,
            new_len: len,
            changed: true,
            splice,
            replacement: replacement.map(Arc::new),
            blocks,
            entry: Some(Arc::new(prior)),
            move_token: None,
            typing: None,
            sparse: None,
            mask: Some(mask.clone()),
            expected_evictions: None,
            replacement_summary: None,
        })
    }
}

pub const C_ARRAY_LIMIT: u64 = 1024 * 1024;

/// Decode one complete unsigned byte, word or double word.
pub fn unsigned_value(bytes: &[u8], little: bool) -> Option<u32> {
    Some(match bytes {
        [a] => u32::from(*a),
        [a, b] => u32::from(if little {
            u16::from_le_bytes([*a, *b])
        } else {
            u16::from_be_bytes([*a, *b])
        }),
        [a, b, c, d] => {
            if little {
                u32::from_le_bytes([*a, *b, *c, *d])
            } else {
                u32::from_be_bytes([*a, *b, *c, *d])
            }
        }
        _ => return None,
    })
}

pub fn encode_c_array(bytes: &[u8], c: &mut dyn Control) -> Result<String, Error> {
    let n = bytes.len();
    if n == 0 {
        return Err(Error::InvalidRange);
    }
    if n as u64 > C_ARRAY_LIMIT {
        return Err(Error::ResourceLimit {
            requested: n as u64,
            limit: C_ARRAY_LIMIT,
        });
    }
    check_cancel(c)?;
    let header = b"const unsigned char data[] = {";
    let multiline = n > 16;
    let extra = if multiline { 4 * n.div_ceil(16) + 2 } else { 0 };
    let mut out = allocate_bytes(header.len() + 6 * n + extra)?;
    out.extend_from_slice(header);
    for (i, &b) in bytes.iter().enumerate() {
        if i % CHUNK == 0 {
            check_cancel(c)?;
        }
        if i > 0 {
            out.push(b',');
        }
        if multiline && i % 16 == 0 {
            out.extend_from_slice(b"\n    ");
        } else if i > 0 {
            out.push(b' ');
        }
        out.extend_from_slice(&[b'0', b'x', HEX[(b >> 4) as usize], HEX[(b & 15) as usize]]);
    }
    if multiline {
        out.push(b'\n');
    }
    out.extend_from_slice(b"};");
    check_cancel(c)?;
    Ok(String::from_utf8(out).expect("ASCII C array"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    #[test]
    fn transfer_allocation_failures_preserve_original_and_history() {
        let tmp = Temp::new();
        let src = TransferSource::open(
            tmp.write("in.hex", b":01100000AA45\n:01100300BB31\n:00000001FF\n"),
            FormatChoice::Auto,
            &mut NoControl,
        )
        .unwrap();
        for (name, initial) in [
            ("B.bin", &[17, 34, 51, 68][..]),
            (
                "G.hex",
                &b":020020001122AB\n:010023004498\n:00000001FF\n"[..],
            ),
        ] {
            let mut d = Document::open(tmp.write(name, initial), OpenOptions::default()).unwrap();
            let id = d.id();
            let r = d.bounds();
            let mut h = History::default();
            h.overwrite(&mut d, id, 0, r.start, 0, 0).unwrap();
            h.undo(&mut d, id, 1).unwrap();
            for step in 0..3 {
                let before = (
                    d.version(),
                    d.read_range(r).unwrap(),
                    d.modified(),
                    h.summary(id),
                    d.memory_usage(),
                );
                let mut point = 0;
                loop {
                    FAIL_ALLOC.set(Some(point));
                    let result = (|| {
                        let snapshot = d.edit_snapshot()?;
                        if step == 0 {
                            snapshot
                                .plan_transfer(
                                    &src,
                                    r.start,
                                    EditMode::Overwrite,
                                    None,
                                    Some(r),
                                    &mut NoControl,
                                )?
                                .confirm(0, false, &mut NoControl)
                        } else {
                            h.prepare_move(id, step == 2)?.prepare(
                                &snapshot,
                                d.version(),
                                &mut NoControl,
                            )
                        }
                    })();
                    FAIL_ALLOC.set(None);
                    match result {
                        Err(Error::Allocation { .. }) => {
                            assert_eq!(
                                (
                                    d.version(),
                                    d.read_range(r).unwrap(),
                                    d.modified(),
                                    h.summary(id),
                                    d.memory_usage()
                                ),
                                before
                            );
                        }
                        Ok(p) => {
                            assert!(point > 0);
                            println!(
                                "{name} prepare/undo/redo step {step}: {point} injected failures"
                            );
                            h.commit_prepared(&mut d, p).unwrap();
                            break;
                        }
                        Err(e) => panic!("{e}"),
                    }
                    point += 1;
                }
                assert_eq!(d.modified(), step != 1);
            }
        }
        let mut d = Document::new_bin(4, &[0]).unwrap();
        FAIL_ALLOC.set(Some(0));
        let result = d.copy_hex(d.bounds(), &mut NoControl);
        FAIL_ALLOC.set(None);
        assert!(matches!(result, Err(Error::Allocation { requested: 11 })));
        assert_eq!(
            d.copy_hex(d.bounds(), &mut NoControl).unwrap(),
            "00 00 00 00"
        );
    }
}
