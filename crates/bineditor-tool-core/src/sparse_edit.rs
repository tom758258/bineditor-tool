//! Editable sparse mapping. The immutable parsed baseline is shared; current
//! spans reference original bytes or exact owned write buffers. No storage is
//! allocated according to the absolute address span.
use super::*;
use std::mem::size_of;
const END: u64 = 1 << 32;

/// Sparse work mixes bounded data chunks and segment/index visits. Report
/// actual completed checkpoints, not the potentially 4 GiB address span.
struct WorkProgress<'a> {
    inner: &'a mut dyn Control,
    stage: Stage,
    checkpoints: u64,
}
impl<'a> WorkProgress<'a> {
    fn new(inner: &'a mut dyn Control, stage: Stage) -> Self {
        progress(inner, stage, 0, None);
        Self {
            inner,
            stage,
            checkpoints: 0,
        }
    }
}
impl Control for WorkProgress<'_> {
    fn cancelled(&mut self) -> bool {
        self.checkpoints += 1;
        progress(self.inner, self.stage, self.checkpoints, None);
        // Observe cancellations triggered by this callback as well as
        // previously requested ones, including the final checkpoint.
        self.inner.cancelled()
    }
}

#[derive(Clone)]
enum Data {
    Original(u64),
    Owned(Arc<Vec<u8>>, usize),
}
#[derive(Clone)]
struct Run {
    start: u64,
    end: u64,
    prefix: u64,
    data: Data,
}
impl Run {
    fn slice(&self, start: u64, end: u64, dest: u64) -> Self {
        let skip = start - self.start;
        Self {
            start: dest,
            end: dest + end - start,
            prefix: 0,
            data: match &self.data {
                Data::Original(a) => Data::Original(a + skip),
                Data::Owned(bytes, at) => Data::Owned(bytes.clone(), at + skip as usize),
            },
        }
    }
    fn chunk<'a>(&'a self, base: &'a intel_hex::Sparse, a: u64) -> &'a [u8] {
        let n = a - self.start;
        let b = match &self.data {
            Data::Original(p) => base.chunk_at(p + n).expect("original run"),
            Data::Owned(v, p) => &v[p + n as usize..],
        };
        &b[..b.len().min((self.end - a) as usize)]
    }
}
fn push_run(runs: &mut Vec<Run>, mut run: Run) {
    if let Some(last) = runs.last_mut() {
        let size = last.end - last.start;
        let same = match (&last.data, &run.data) {
            (Data::Original(a), Data::Original(b)) => a + size == *b,
            (Data::Owned(a, i), Data::Owned(b, j)) => Arc::ptr_eq(a, b) && i + size as usize == *j,
            _ => false,
        };
        if last.end == run.start && same {
            last.end = run.end;
            return;
        }
        run.prefix = last.prefix + size;
    }
    runs.push(run);
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Geometry {
    pub bounds: ByteRange,
    pub defined: u64,
    pub anchor: u64,
}
pub(crate) struct HexState {
    base: Arc<intel_hex::Sparse>,
    runs: Vec<Run>,
    pub geom: Geometry,
    pub dirty: bool,
    work_estimate: u64,
}
impl HexState {
    pub(crate) fn skip_gap(&self, range: ByteRange, reverse: bool) -> Option<ByteRange> {
        let runs = &self.runs;
        if reverse {
            let i = runs
                .partition_point(|r| r.start < range.end())
                .checked_sub(1)?;
            ByteRange::new(range.start(), range.end().min(runs[i].end)).ok()
        } else {
            let run = runs.get(runs.partition_point(|r| r.end <= range.start()))?;
            ByteRange::new(range.start().max(run.start), range.end()).ok()
        }
    }

    /// Maximal constant-presence interval inside the current document.
    /// Adjacent original/owned runs can be fragmented even when there is no
    /// hole. Find their union through the existing rank, not by walking them.
    pub(crate) fn coverage_at(&self, at: u64) -> (ByteRange, bool) {
        let i = self.runs.partition_point(|r| r.end <= at);
        let r = &self.runs[i];
        if r.start > at {
            return (
                ByteRange {
                    start: self.runs[i - 1].end,
                    end: r.start,
                },
                false,
            );
        }
        let mut start = r.start;
        if i > 0 && self.runs[i - 1].end == start {
            let mut lo = self.geom.bounds.start;
            let mut hi = start;
            let rank = self.rank(start);
            while lo < hi {
                let m = lo + (hi - lo) / 2;
                if rank - self.rank(m) == start - m {
                    hi = m;
                } else {
                    lo = m + 1;
                }
            }
            start = lo;
        }
        let mut end = r.end;
        if self.runs.get(i + 1).is_some_and(|next| next.start == end) {
            let mut lo = end;
            let mut hi = self.geom.bounds.end;
            let rank = self.rank(end);
            while lo < hi {
                let m = lo + (hi - lo).div_ceil(2);
                if self.rank(m) - rank == m - end {
                    lo = m;
                } else {
                    hi = m - 1;
                }
            }
            end = lo;
        }
        (ByteRange { start, end }, true)
    }

    pub fn new(base: intel_hex::Sparse, control: &mut dyn Control) -> Result<Self, Error> {
        let ranges = base.ranges();
        let n = ranges.len();
        let requested = base
            .allocation_bytes()
            .checked_add((n * size_of::<Run>()) as u64)
            .ok_or(Error::Overflow)?;
        if requested > HEX_WORK_BUDGET as u64 {
            return Err(Error::ResourceLimit {
                requested,
                limit: HEX_WORK_BUDGET as u64,
            });
        }
        let mut runs = allocate(n)?;
        for r in ranges {
            check_cancel(control)?;
            push_run(
                &mut runs,
                Run {
                    start: r.start,
                    end: r.end,
                    prefix: 0,
                    data: Data::Original(r.start),
                },
            );
        }
        let bounds = base.bounds();
        let geom = Geometry {
            bounds,
            defined: base.defined(),
            anchor: bounds.start,
        };
        Ok(Self {
            base: Arc::new(base),
            runs,
            geom,
            dirty: false,
            work_estimate: (n * size_of::<Run>()) as u64,
        })
    }
    pub fn starts(&self) -> &StartAddresses {
        self.base.starts()
    }
    pub fn byte(&self, a: u64) -> Option<u8> {
        let r = self.runs.get(self.runs.partition_point(|r| r.end <= a))?;
        (a >= r.start).then(|| r.chunk(&self.base, a)[0])
    }
    pub fn modified_at(&self, a: u64) -> bool {
        self.byte(a) != self.base.chunk_at(a).map(|b| b[0])
    }
    fn rank(&self, a: u64) -> u64 {
        let i = self.runs.partition_point(|r| r.end <= a);
        self.runs
            .get(i)
            .map_or(self.geom.defined, |r| r.prefix + a.saturating_sub(r.start))
    }
    pub fn count(&self, r: ByteRange) -> u64 {
        self.rank(r.end) - self.rank(r.start)
    }
    pub fn work(&self) -> u64 {
        self.work_estimate
    }
    pub fn memory_usage(&self) -> MemoryUsage {
        let mut seen = std::collections::BTreeSet::new();
        let data_capacity = self
            .runs
            .iter()
            .filter_map(|r| match &r.data {
                Data::Owned(v, _) if seen.insert(Arc::as_ptr(v)) => Some(v.capacity() as u64),
                _ => None,
            })
            .sum();
        MemoryUsage {
            data_len: self.geom.defined,
            data_capacity,
            baseline_len: self.base.defined(),
            original_blocks: 0,
            original_bytes: self.base.defined(),
            original_capacity: self.base.arena_capacity(),
            original_index_bytes: self.base.allocation_bytes() - self.base.arena_capacity(),
            sparse_run_count: self.runs.len(),
            sparse_run_index_bytes: (self.runs.capacity() * size_of::<Run>()) as u64,
        }
    }
    pub fn read(&self, range: ByteRange, c: &mut dyn Control) -> Result<Vec<Fragment>, Error> {
        check_cancel(c)?;
        if range.is_empty() {
            return Ok(Vec::new());
        }
        enforce_read_limit(self.count(range))?;
        let mut budget = Budget::new(RESULT_BUDGET);
        let mut out = Vec::new();
        let mut a = range.start;
        for r in self
            .runs
            .iter()
            .skip(self.runs.partition_point(|r| r.end <= a))
        {
            if r.start >= range.end {
                break;
            }
            check_cancel(c)?;
            let lo = r.start.max(a);
            let hi = r.end.min(range.end);
            if lo > a {
                budget.push(
                    &mut out,
                    Fragment::Gap {
                        start: a,
                        len: lo - a,
                    },
                )?;
            }
            if matches!(out.last(),Some(Fragment::Data{start,bytes}) if *start+bytes.len() as u64==lo)
            {
                let Some(Fragment::Data { bytes, .. }) = out.last_mut() else {
                    unreachable!()
                };
                budget.reserve(bytes, (hi - lo) as usize)?;
                self.copy_run(r, lo, hi, bytes, c)?;
            } else {
                let mut bytes = Vec::new();
                budget.reserve(&mut bytes, (hi - lo) as usize)?;
                self.copy_run(r, lo, hi, &mut bytes, c)?;
                budget.push(&mut out, Fragment::Data { start: lo, bytes })?;
            }
            a = hi;
            progress(c, Stage::ReadRange, a - range.start, Some(range.len()));
        }
        if a < range.end {
            budget.push(
                &mut out,
                Fragment::Gap {
                    start: a,
                    len: range.end - a,
                },
            )?;
        }
        check_cancel(c)?;
        Ok(out)
    }
    fn copy_run(
        &self,
        r: &Run,
        mut a: u64,
        b: u64,
        dst: &mut Vec<u8>,
        c: &mut dyn Control,
    ) -> Result<(), Error> {
        while a < b {
            check_cancel(c)?;
            let chunk = r.chunk(&self.base, a);
            let n = chunk.len().min((b - a) as usize).min(CHUNK);
            dst.extend_from_slice(&chunk[..n]);
            a += n as u64;
        }
        Ok(())
    }
    pub fn validate(
        &self,
        start: u64,
        len: u64,
        mode: EditMode,
    ) -> Result<(ByteRange, u64), Error> {
        if len == 0 {
            return Err(Error::InvalidRange);
        }
        let range = ByteRange::from_len(start, len)?;
        let old = self.geom;
        let new = match mode {
            EditMode::Overwrite => {
                range.within(old.bounds)?;
                old.defined - self.count(range) + len
            }
            EditMode::Insert => {
                let legal = if old.bounds.is_empty() {
                    start == old.anchor
                } else {
                    start >= old.bounds.start && start <= old.bounds.end
                };
                if !legal {
                    return Err(Error::OutOfBounds {
                        requested: range,
                        bounds: old.bounds,
                    });
                }
                if old
                    .bounds
                    .end
                    .max(start)
                    .checked_add(len)
                    .ok_or(Error::Overflow)?
                    > END
                {
                    let last = old.bounds.end.max(start) + len - 1;
                    return Err(if start < old.bounds.end {
                        Error::HexShiftOverflow { last, shift: len }
                    } else {
                        Error::OutOfBounds {
                            requested: range,
                            bounds: ByteRange::new(0, END)?,
                        }
                    });
                }
                old.defined.checked_add(len).ok_or(Error::Overflow)?
            }
        };
        if new > EDIT_LIMIT {
            return Err(Error::ResourceLimit {
                requested: new,
                limit: EDIT_LIMIT,
            });
        }
        // Return resulting span for the common Desktop scheduling interface.
        let span = if mode == EditMode::Overwrite {
            old.bounds.len()
        } else {
            old.bounds.len() + len
        };
        Ok((range, span))
    }
    fn excerpt(&self, r: ByteRange) -> (Vec<Option<u8>>, Vec<Option<u8>>, u64) {
        let n = r.len().min(16);
        let m = (r.len() - n).min(16);
        (
            (r.start..r.start + n).map(|a| self.byte(a)).collect(),
            (r.end - m..r.end).map(|a| self.byte(a)).collect(),
            r.len() - n - m,
        )
    }
    pub(super) fn moved(
        &self,
        at: u64,
        c: &mut dyn Control,
    ) -> Result<(u64, u64, Option<ByteRange>), Error> {
        let mut first = None;
        let mut last = 0;
        let mut count = 0;
        let mut previous = None;
        for r in self
            .runs
            .iter()
            .skip(self.runs.partition_point(|r| r.end <= at))
        {
            check_cancel(c)?;
            let a = r.start.max(at);
            if previous != Some(a) {
                count += 1
            }
            first.get_or_insert(a);
            last = r.end;
            previous = Some(r.end);
        }
        Ok((
            self.geom.defined - self.rank(at),
            count,
            first.map(|a| ByteRange::new(a, last).expect("ordered")),
        ))
    }
    pub(crate) fn chunk_or_gap(&self, a: u64, end: u64) -> (Option<&[u8]>, usize) {
        let Some(run) = self.runs.get(self.runs.partition_point(|r| r.end <= a)) else {
            return (None, (end - a) as usize);
        };
        if run.start > a {
            return (None, (run.start.min(end) - a) as usize);
        }
        let chunk = run.chunk(&self.base, a);
        let n = chunk.len().min((end - a) as usize);
        (Some(&chunk[..n]), n)
    }
    fn changed(&self, r: ByteRange, pattern: &[u8], c: &mut dyn Control) -> Result<u64, Error> {
        let mut changed = r.len() - self.count(r);
        for run in self
            .runs
            .iter()
            .skip(self.runs.partition_point(|s| s.end <= r.start))
        {
            if run.start >= r.end {
                break;
            }
            let mut a = run.start.max(r.start);
            let end = run.end.min(r.end);
            while a < end {
                check_cancel(c)?;
                let chunk = run.chunk(&self.base, a);
                let n = chunk.len().min((end - a) as usize).min(CHUNK);
                let offset = (a - r.start) as usize;
                changed += chunk[..n]
                    .iter()
                    .enumerate()
                    .filter(|(i, b)| **b != pattern[(offset + i) % pattern.len()])
                    .count() as u64;
                a += n as u64;
            }
        }
        check_cancel(c)?;
        Ok(changed)
    }
    fn deleted_geom(&self, r: ByteRange, c: &mut dyn Control) -> Result<Geometry, Error> {
        let old = self.geom;
        let mut lo = None;
        let mut hi = 0;
        for run in &self.runs {
            check_cancel(c)?;
            if run.start < r.start {
                lo.get_or_insert(run.start);
                hi = run.end.min(r.start);
            }
            if run.end > r.end {
                lo.get_or_insert(run.start.max(r.end) - r.len());
                hi = run.end - r.len();
            }
        }
        Ok(Geometry {
            bounds: ByteRange::new(lo.unwrap_or(0), hi).expect("ordered survivors"),
            defined: old.defined - self.count(r),
            anchor: if lo.is_none() {
                old.bounds.start
            } else {
                old.anchor
            },
        })
    }
    pub fn preview(
        &self,
        id: u64,
        version: u64,
        r: ByteRange,
        operation: EditOperation,
        pattern: &[u8],
        c: &mut dyn Control,
    ) -> Result<EditPreview, Error> {
        let c = &mut WorkProgress::new(c, Stage::PreviewEdit);
        let old = self.geom;
        let (new, changed, removed, move_at) = match operation {
            EditOperation::Overwrite => {
                self.validate(r.start, r.len(), EditMode::Overwrite)?;
                let d = self.count(r);
                (
                    Geometry {
                        defined: old.defined - d + r.len(),
                        ..old
                    },
                    self.changed(r, pattern, c)?,
                    d,
                    None,
                )
            }
            EditOperation::Insert => {
                self.validate(r.start, r.len(), EditMode::Insert)?;
                let bounds = if old.bounds.is_empty() {
                    r
                } else {
                    ByteRange::new(old.bounds.start, old.bounds.end + r.len())?
                };
                (
                    Geometry {
                        bounds,
                        defined: old.defined + r.len(),
                        anchor: old.anchor,
                    },
                    r.len(),
                    0,
                    Some(r.start),
                )
            }
            EditOperation::Delete => {
                if r.is_empty() {
                    return Err(Error::InvalidRange);
                }
                r.within(old.bounds)?;
                (
                    self.deleted_geom(r, c)?,
                    r.len(),
                    self.count(r),
                    Some(r.end),
                )
            }
            _ => return Err(Error::EditUnavailable),
        };
        let (before_cells, before_tail, before_omitted) = if operation == EditOperation::Insert {
            (vec![], vec![], 0)
        } else {
            self.excerpt(r)
        };
        let (moved_bytes, moved_segments, moved_range) = if let Some(at) = move_at {
            self.moved(at, c)?
        } else {
            (0, 0, None)
        };
        let (after_cells, after_tail, after_omitted) = if operation == EditOperation::Delete {
            // Surviving suffix has shifted left. Clip it to the *new*
            // actual bounds before mapping back into the original snapshot.
            let start = r.start.max(new.bounds.start);
            let end = new.bounds.end.max(start);
            self.excerpt(ByteRange::new(start + r.len(), end + r.len())?)
        } else {
            (vec![], vec![], 0)
        };
        let n = r.len().min(16);
        let m = (r.len() - n).min(16);
        let (first, last, omitted) = if operation == EditOperation::Delete {
            (vec![], vec![], 0)
        } else {
            (
                (0..n)
                    .map(|i| pattern[i as usize % pattern.len()])
                    .collect(),
                (r.len() - m..r.len())
                    .map(|i| pattern[i as usize % pattern.len()])
                    .collect(),
                r.len() - n - m,
            )
        };
        let mut hash = Sha256::new();
        for chunk in pattern.chunks(CHUNK) {
            check_cancel(c)?;
            hash.update(chunk);
        }
        check_cancel(c)?;
        Ok(EditPreview {
            id,
            version,
            range: r,
            mode: operation.mode(),
            operation,
            old_len: old.bounds.len(),
            new_len: new.bounds.len(),
            changed_bytes: changed,
            moved_bytes,
            moved_range,
            before_first: vec![],
            before_last: vec![],
            before_omitted,
            history_payload_bytes: if changed == 0 {
                0
            } else if operation == EditOperation::Delete {
                removed
            } else {
                r.len()
            },
            first,
            last,
            omitted,
            pattern_sha256: if pattern.is_empty() {
                [0; 32]
            } else {
                hash.finalize().into()
            },
            sparse: Some(SparsePreview {
                old_defined: old.defined,
                new_defined: new.defined,
                removed_defined: removed,
                old_bounds: old.bounds,
                new_bounds: new.bounds,
                before_cells,
                before_tail,
                after_cells,
                after_tail,
                after_omitted,
                moved_segments,
                shift_bytes: if operation == EditOperation::Overwrite {
                    0
                } else {
                    r.len()
                },
            }),
        })
    }
    fn collect(
        &self,
        r: ByteRange,
        width: u64,
        meta: Option<usize>,
        c: &mut dyn Control,
    ) -> Result<Payload, Error> {
        let first = self.runs.partition_point(|s| s.end <= r.start);
        let end = self.runs.partition_point(|s| s.start < r.end);
        let count = self.count(r);
        let mut segments = 0;
        let mut last = None;
        for run in &self.runs[first..end] {
            check_cancel(c)?;
            let a = run.start.max(r.start);
            if last != Some(a) {
                segments += 1;
            }
            last = Some(run.end.min(r.end));
        }
        let cap = meta.unwrap_or(segments.max(1));
        if cap < segments {
            return Err(Error::StaleEdit);
        }
        if count > width {
            return Err(Error::StaleEdit);
        }
        let requested = checked_exchange_cost(width, cap)?;
        if requested > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested,
                limit: HISTORY_BYTES,
            });
        }
        let mut values = allocate_bytes(usize::try_from(width).map_err(|_| Error::Overflow)?)?;
        let mut runs: Vec<Relative> = allocate(cap)?;
        for run in &self.runs[first..end] {
            let a = run.start.max(r.start);
            let b = run.end.min(r.end);
            let offset = a - r.start;
            if let Some(last) = runs.last_mut().filter(|x| x.offset + x.len == offset) {
                last.len += b - a;
            } else {
                runs.push(Relative {
                    offset,
                    len: b - a,
                    at: values.len(),
                });
            }
            self.copy_run(run, a, b, &mut values, c)?;
        }
        Ok(Payload {
            bytes: Arc::new(values),
            runs,
        })
    }
    fn matches_payload(
        &self,
        r: ByteRange,
        p: &Payload,
        c: &mut dyn Control,
    ) -> Result<bool, Error> {
        if self.count(r) != p.bytes.len() as u64 {
            return Ok(false);
        }
        let mut relative = p.runs.iter();
        let mut current = relative.next();
        let mut matched = 0;
        for run in self
            .runs
            .iter()
            .skip(self.runs.partition_point(|s| s.end <= r.start))
        {
            if run.start >= r.end {
                break;
            }
            let mut a = run.start.max(r.start);
            let end = run.end.min(r.end);
            while a < end {
                check_cancel(c)?;
                let Some(expected) = current else {
                    return Ok(false);
                };
                if a - r.start != expected.offset + matched {
                    return Ok(false);
                }
                let chunk = run.chunk(&self.base, a);
                let n = chunk
                    .len()
                    .min((end - a) as usize)
                    .min((expected.len - matched) as usize)
                    .min(CHUNK);
                let at = expected.at + matched as usize;
                if chunk[..n] != p.bytes[at..at + n] {
                    return Ok(false);
                }
                a += n as u64;
                matched += n as u64;
                if matched == expected.len {
                    current = relative.next();
                    matched = 0;
                }
            }
        }
        check_cancel(c)?;
        Ok(current.is_none())
    }
    fn splice(
        &self,
        r: ByteRange,
        removed: u64,
        inserted: u64,
        write: &Payload,
        anchor: u64,
        c: &mut dyn Control,
    ) -> Result<Self, Error> {
        let end = r.start + removed;
        let prefix = self.runs.partition_point(|s| s.start < r.start);
        let suffix = self.runs.partition_point(|s| s.end <= end);
        let cap = prefix
            .checked_add(self.runs.len() - suffix)
            .and_then(|v| v.checked_add(write.runs.len()))
            .ok_or(Error::Overflow)?;
        let requested = (cap as u64)
            .checked_mul(size_of::<Run>() as u64)
            .ok_or(Error::Overflow)?;
        if requested > HEX_WORK_BUDGET as u64 {
            return Err(Error::ResourceLimit {
                requested,
                limit: HEX_WORK_BUDGET as u64,
            });
        }
        let mut runs = allocate(cap)?;
        for old in &self.runs {
            check_cancel(c)?;
            if old.start >= r.start {
                break;
            }
            push_run(
                &mut runs,
                old.slice(old.start, old.end.min(r.start), old.start),
            );
        }
        for relative in &write.runs {
            check_cancel(c)?;
            let start = r.start + relative.offset;
            push_run(
                &mut runs,
                Run {
                    start,
                    end: start + relative.len,
                    prefix: 0,
                    data: Data::Owned(write.bytes.clone(), relative.at),
                },
            );
        }
        for old in self
            .runs
            .iter()
            .skip(self.runs.partition_point(|s| s.end <= end))
        {
            check_cancel(c)?;
            let a = old.start.max(end);
            let dest = a - removed + inserted;
            push_run(&mut runs, old.slice(a, old.end, dest));
        }
        self.finish_runs(runs, anchor, c)
    }
    pub(super) fn prepare_overlay(
        &self,
        snapshot: &EditSnapshot,
        mask: &WriteMask,
        bytes: Arc<Vec<u8>>,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let mut runs = allocate(mask.len())?;
        let mut at = 0;
        for r in mask.iter() {
            check_cancel(c)?;
            runs.push(Relative {
                offset: r.start - mask[0].start,
                len: r.len(),
                at,
            });
            at += r.len() as usize;
        }
        self.overlay(snapshot, mask, &Payload { bytes, runs }, None, c)
    }
    pub(super) fn replacement_work_bound(&self, segments: usize) -> Result<u64, Error> {
        // Intermediate output runs + inverse relative payload + forward
        // relative payload; no allocation proportional to the sparse span.
        let runs = self
            .runs
            .len()
            .checked_add(segments.checked_mul(2).ok_or(Error::Overflow)?)
            .and_then(|n| n.checked_mul(size_of::<Run>()))
            .ok_or(Error::Overflow)?;
        let relative = self
            .runs
            .len()
            .checked_add(segments.checked_mul(2).ok_or(Error::Overflow)?)
            .and_then(|n| n.checked_mul(size_of::<Relative>()))
            .ok_or(Error::Overflow)?;
        Ok(runs.checked_add(relative).ok_or(Error::Overflow)? as u64)
    }
    pub(super) fn validate_replace_replay(
        &self,
        edit: &PreparedEdit,
        mask: &WriteMask,
        limit: usize,
    ) -> Result<(), Error> {
        let (after, exchange) = edit.sparse.as_ref().ok_or(Error::StaleEdit)?;
        // Equal-length replacement never changes geometry. Bound both replay directions.
        for count in [self.runs.len(), after.runs.len()] {
            let requested = count
                .checked_add(mask.len())
                .and_then(|n| n.checked_add(exchange.payload.runs.capacity()))
                .and_then(|n| n.checked_mul(size_of::<Run>()))
                .ok_or(Error::Overflow)?;
            if requested > limit {
                return Err(Error::ResourceLimit {
                    requested: requested as u64,
                    limit: limit as u64,
                });
            }
        }
        Ok(())
    }

    pub(super) fn replay_overlay(
        &self,
        snapshot: &EditSnapshot,
        mask: &WriteMask,
        e: &Exchange,
        redo: bool,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        self.overlay(snapshot, mask, &e.payload, Some((e, redo)), c)
    }

    // Sweep the live runs and the disjoint write ranges once. The mask also
    // identifies holes to restore when the inverse payload has fewer bytes.
    fn overlay(
        &self,
        snapshot: &EditSnapshot,
        mask: &WriteMask,
        write: &Payload,
        replay: Option<(&Exchange, bool)>,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let range = ByteRange::new(mask[0].start, mask.last().unwrap().end)?;
        range.within(self.geom.bounds)?;
        let c = &mut WorkProgress::new(c, Stage::PrepareEdit);
        let width = write.bytes.capacity() as u64;
        let mut count = 0usize;
        let mut last = None;
        for r in mask.iter() {
            check_cancel(c)?;
            for old in &self.runs[self.runs.partition_point(|s| s.end <= r.start)..] {
                if old.start >= r.end {
                    break;
                }
                check_cancel(c)?;
                if last != Some(old.start.max(r.start)) {
                    count += 1;
                }
                last = Some(old.end.min(r.end));
            }
        }
        let slots = replay.map_or(count.max(mask.len()), |_| write.runs.capacity());
        if slots < count {
            return Err(Error::StaleEdit);
        }
        let requested = checked_exchange_cost(width, slots)? + mask_cost(&Some(mask.clone()));
        if requested > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested,
                limit: HISTORY_BYTES,
            });
        }
        let cap = self
            .runs
            .len()
            .checked_add(mask.len())
            .and_then(|n| n.checked_add(write.runs.len()))
            .ok_or(Error::Overflow)?;
        let requested = cap.checked_mul(size_of::<Run>()).ok_or(Error::Overflow)?;
        if requested > HEX_WORK_BUDGET {
            return Err(Error::ResourceLimit {
                requested: requested as u64,
                limit: HEX_WORK_BUDGET as u64,
            });
        }
        let mut runs = allocate(cap)?;
        let mut prior: Vec<Relative> = allocate(slots)?;
        let mut values = allocate_bytes(width as usize)?;
        let mut i = 0;
        let mut pos = 0;
        let mut writes = write.runs.iter().peekable();
        for r in mask.iter() {
            check_cancel(c)?;
            while let Some(old) = self.runs.get(i).filter(|old| old.start < r.end) {
                check_cancel(c)?;
                let a = old.start.max(pos);
                if a < r.start {
                    push_run(&mut runs, old.slice(a, old.end.min(r.start), a));
                }
                let lo = a.max(r.start);
                let hi = old.end.min(r.end);
                if lo < hi {
                    let offset = lo - range.start;
                    if let Some(prev) = prior.last_mut().filter(|p| p.offset + p.len == offset) {
                        prev.len += hi - lo;
                    } else {
                        prior.push(Relative {
                            offset,
                            len: hi - lo,
                            at: values.len(),
                        });
                    }
                    if values.len() as u64 + hi - lo > width {
                        return Err(Error::StaleEdit);
                    }
                    self.copy_run(old, lo, hi, &mut values, c)?;
                }
                if old.end > r.end {
                    break;
                }
                i += 1;
            }
            while let Some(w) = writes.next_if(|w| range.start + w.offset < r.end) {
                check_cancel(c)?;
                let start = range.start + w.offset;
                push_run(
                    &mut runs,
                    Run {
                        start,
                        end: start + w.len,
                        prefix: 0,
                        data: Data::Owned(write.bytes.clone(), w.at),
                    },
                );
            }
            pos = r.end;
        }
        for old in &self.runs[i..] {
            check_cancel(c)?;
            let a = old.start.max(pos);
            push_run(&mut runs, old.slice(a, old.end, a));
        }
        let state = self.finish_runs(runs, self.geom.anchor, c)?;
        let now = state.geom;
        let (before, after) = if let Some((e, redo)) = replay {
            if (self.geom, now)
                != if redo {
                    (e.before, e.after)
                } else {
                    (e.after, e.before)
                }
            {
                return Err(Error::StaleEdit);
            }
            (e.before, e.after)
        } else {
            (self.geom, now)
        };
        let exchange = Arc::new(Exchange {
            range,
            before,
            after,
            payload: Payload {
                bytes: Arc::new(values),
                runs: prior,
            },
        });
        let mut p = prepared(
            snapshot.id,
            snapshot.version,
            range,
            EditOperation::Overwrite,
            self.geom,
            now,
            Some(state),
            Some(exchange),
            None,
        );
        p.mask = Some(mask.clone());
        Ok(p)
    }
    fn finish_runs(&self, runs: Vec<Run>, anchor: u64, c: &mut dyn Control) -> Result<Self, Error> {
        let geom = Geometry {
            bounds: ByteRange::new(
                runs.first().map_or(0, |r| r.start),
                runs.last().map_or(0, |r| r.end),
            )?,
            defined: runs.last().map_or(0, |r| r.prefix + r.end - r.start),
            anchor,
        };
        if geom.defined > EDIT_LIMIT || geom.bounds.end > END {
            return Err(Error::StaleEdit);
        }
        let mut state = Self {
            base: self.base.clone(),
            runs,
            geom,
            dirty: true,
            work_estimate: 0,
        };
        state.dirty = !state.is_baseline(c)?;
        if !state.dirty {
            let mut originals = allocate(state.base.ranges().len())?;
            for r in state.base.ranges() {
                check_cancel(c)?;
                push_run(
                    &mut originals,
                    Run {
                        start: r.start,
                        end: r.end,
                        prefix: 0,
                        data: Data::Original(r.start),
                    },
                );
            }
            state.runs = originals;
        }
        if state.dirty {
            state.compact_owned(c)?;
        }
        state.work_estimate = (state.runs.len() * size_of::<Run>()) as u64;
        for run in &state.runs {
            check_cancel(c)?;
            if !matches!(run.data,Data::Original(a) if a==run.start) {
                state.work_estimate = state.work_estimate.saturating_add(run.end - run.start);
            }
        }
        check_cancel(c)?;
        Ok(state)
    }
    fn compact_owned(&mut self, c: &mut dyn Control) -> Result<(), Error> {
        // Group exact allocations so repeated shortening cannot pin a series
        // of formerly large writes. Usual one-byte and mostly-used buffers
        // stay shared; only substantially wasteful buffers are compacted.
        let count = self
            .runs
            .iter()
            .filter(|r| matches!(&r.data, Data::Owned(..)))
            .count();
        if count == 0 {
            return Ok(());
        }
        let mut indices = allocate(count)?;
        for (i, r) in self.runs.iter().enumerate() {
            check_cancel(c)?;
            if let Data::Owned(v, _) = &r.data {
                indices.push((Arc::as_ptr(v) as usize, i));
            }
        }
        indices.sort_unstable();
        check_cancel(c)?;
        let mut total = 0u64;
        let mut first = 0;
        while first < indices.len() {
            check_cancel(c)?;
            let last = first + indices[first..].partition_point(|x| x.0 == indices[first].0);
            let Data::Owned(v, _) = &self.runs[indices[first].1].data else {
                unreachable!()
            };
            total = total
                .checked_add(v.capacity() as u64)
                .ok_or(Error::Overflow)?;
            first = last;
        }
        let limit = 2 * EDIT_LIMIT;
        let force = total > limit;
        first = 0;
        while first < indices.len() {
            check_cancel(c)?;
            let last = first + indices[first..].partition_point(|x| x.0 == indices[first].0);
            let group = &indices[first..last];
            let used = group
                .iter()
                .map(|&(_, i)| self.runs[i].end - self.runs[i].start)
                .sum::<u64>() as usize;
            let Data::Owned(v, _) = &self.runs[group[0].1].data else {
                unreachable!()
            };
            let capacity = v.capacity();
            if capacity > used.saturating_mul(2) && (force || capacity - used > 4096) {
                let mut compact = allocate_bytes(used)?;
                for &(_, i) in group {
                    let r = &self.runs[i];
                    self.copy_run(r, r.start, r.end, &mut compact, c)?;
                }
                total = total - capacity as u64 + compact.capacity() as u64;
                let compact = Arc::new(compact);
                let mut offset = 0;
                for &(_, i) in group {
                    check_cancel(c)?;
                    let r = &mut self.runs[i];
                    r.data = Data::Owned(compact.clone(), offset);
                    offset += (r.end - r.start) as usize;
                }
            }
            first = last;
        }
        if total > limit {
            return Err(Error::ResourceLimit {
                requested: total,
                limit,
            });
        }
        Ok(())
    }
    fn is_baseline(&self, c: &mut dyn Control) -> Result<bool, Error> {
        if self.geom.defined != self.base.defined() || self.geom.bounds != self.base.bounds() {
            return Ok(false);
        }
        for run in &self.runs {
            check_cancel(c)?;
            if matches!(run.data,Data::Original(a) if a==run.start) {
                continue;
            }
            let mut a = run.start;
            while a < run.end {
                check_cancel(c)?;
                let Some(base) = self.base.chunk_at(a) else {
                    return Ok(false);
                };
                let v = run.chunk(&self.base, a);
                let n = base.len().min(v.len()).min(CHUNK);
                if base[..n] != v[..n] {
                    return Ok(false);
                }
                a += n as u64;
            }
        }
        Ok(true)
    }
    pub fn prepare(
        &self,
        id: u64,
        version: u64,
        range: ByteRange,
        operation: EditOperation,
        pattern: &[u8],
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let p = self.preview(id, version, range, operation, pattern, c)?;
        self.prepare_preview(p, pattern, c)
    }
    pub(super) fn prepare_confirmed(
        &self,
        expected: &EditPreview,
        pattern: &[u8],
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let p = self.preview(
            expected.id,
            expected.version,
            expected.range,
            expected.operation,
            pattern,
            c,
        )?;
        if p != *expected {
            return Err(Error::StaleEdit);
        }
        self.prepare_preview(p, pattern, c)
    }
    fn prepare_preview(
        &self,
        p: EditPreview,
        pattern: &[u8],
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let EditPreview {
            id,
            version,
            range,
            operation,
            ..
        } = p;
        let old = self.geom;
        if p.changed_bytes == 0 {
            return Ok(prepared(
                id, version, range, operation, old, old, None, None, None,
            ));
        }
        let c = &mut WorkProgress::new(c, Stage::PrepareEdit);
        let (removed, inserted, entry, write, anchor) = match operation {
            EditOperation::Overwrite => {
                let before = self.collect(range, range.len(), None, c)?;
                let write = Payload::pattern(pattern, range.len(), c)?;
                (range.len(), range.len(), before, write, old.anchor)
            }
            EditOperation::Insert => {
                let write = Payload::pattern(pattern, range.len(), c)?;
                (0, range.len(), write.clone_exact()?, write, old.anchor)
            }
            EditOperation::Delete => {
                let before = self.collect(range, self.count(range), None, c)?;
                let anchor = if p.sparse.as_ref().expect("sparse preview").new_defined == 0 {
                    old.bounds.start
                } else {
                    old.anchor
                };
                (range.len(), 0, before, Payload::empty(), anchor)
            }
            _ => return Err(Error::EditUnavailable),
        };
        let state = self.splice(range, removed, inserted, &write, anchor, c)?;
        let now = state.geom;
        let exchange = Arc::new(Exchange {
            range,
            before: old,
            after: now,
            payload: entry,
        });
        Ok(prepared(
            id,
            version,
            range,
            operation,
            old,
            now,
            Some(state),
            Some(exchange),
            None,
        ))
    }
    // Identity, version, operation and replay token are independently checked.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn replay(
        &self,
        id: u64,
        version: u64,
        operation: EditOperation,
        e: &Exchange,
        sequence: u64,
        redo: bool,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        let c = &mut WorkProgress::new(c, Stage::PrepareEdit);
        let (from, to) = if redo {
            (e.before, e.after)
        } else {
            (e.after, e.before)
        };
        if self.geom != from {
            return Err(Error::StaleEdit);
        }
        let r = e.range;
        let insert = redo != (operation == EditOperation::Delete);
        let empty = Payload::empty();
        let (removed, inserted, write, next) = if operation == EditOperation::Overwrite {
            let next = self.collect(
                r,
                e.payload.bytes.capacity() as u64,
                Some(e.payload.runs.capacity()),
                c,
            )?;
            (r.len(), r.len(), &e.payload, next)
        } else if insert {
            (0, r.len(), &e.payload, e.payload.clone_exact()?)
        } else {
            // Validate the actual removed values AND their holes, not their span.
            if !self.matches_payload(r, &e.payload, c)? {
                return Err(Error::StaleEdit);
            }
            (r.len(), 0, &empty, e.payload.clone_exact()?)
        };
        let state = self.splice(r, removed, inserted, write, to.anchor, c)?;
        if state.geom != to {
            return Err(Error::StaleEdit);
        }
        let exchange = Arc::new(Exchange {
            range: r,
            before: e.before,
            after: e.after,
            payload: next,
        });
        check_cancel(c)?;
        Ok(prepared(
            id,
            version,
            r,
            operation,
            from,
            to,
            Some(state),
            Some(exchange),
            Some((sequence, redo)),
        ))
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SparsePreview {
    pub old_defined: u64,
    pub new_defined: u64,
    pub removed_defined: u64,
    pub old_bounds: ByteRange,
    pub new_bounds: ByteRange,
    pub before_cells: Vec<Option<u8>>,
    pub before_tail: Vec<Option<u8>>,
    pub after_cells: Vec<Option<u8>>,
    pub after_tail: Vec<Option<u8>>,
    pub after_omitted: u64,
    pub moved_segments: u64,
    pub shift_bytes: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Relative {
    offset: u64,
    len: u64,
    at: usize,
}
fn checked_exchange_cost(bytes: u64, runs: usize) -> Result<u64, Error> {
    bytes
        .checked_add(
            (runs as u64)
                .checked_mul(size_of::<Relative>() as u64)
                .ok_or(Error::Overflow)?,
        )
        .and_then(|v| {
            v.checked_add(
                ENTRY_OVERHEAD
                    + size_of::<Exchange>() as u64
                    + (size_of::<Vec<u8>>() + 4 * size_of::<usize>()) as u64,
            )
        })
        .ok_or(Error::Overflow)
}
struct Payload {
    bytes: Arc<Vec<u8>>,
    runs: Vec<Relative>,
}
impl Payload {
    fn empty() -> Self {
        Self {
            bytes: Arc::new(vec![]),
            runs: vec![],
        }
    }
    fn pattern(p: &[u8], n: u64, c: &mut dyn Control) -> Result<Self, Error> {
        let mut bytes = allocate_bytes(n as usize)?;
        append_pattern(&mut bytes, p, n as usize, c)?;
        let mut runs = allocate(1)?;
        runs.push(Relative {
            offset: 0,
            len: n,
            at: 0,
        });
        Ok(Self {
            bytes: Arc::new(bytes),
            runs,
        })
    }
    fn clone_exact(&self) -> Result<Self, Error> {
        let mut runs = allocate(self.runs.capacity())?;
        runs.extend_from_slice(&self.runs);
        Ok(Self {
            bytes: self.bytes.clone(),
            runs,
        })
    }
}
pub(super) struct Exchange {
    pub range: ByteRange,
    pub before: Geometry,
    pub after: Geometry,
    payload: Payload,
}
impl Exchange {
    pub fn work(&self, operation: EditOperation) -> u64 {
        let data = if operation == EditOperation::Overwrite {
            self.range.len()
        } else {
            self.before.defined.max(self.after.defined)
        };
        data.saturating_add(self.payload.bytes.len() as u64)
            .saturating_add((self.payload.runs.len() * size_of::<Relative>()) as u64)
    }
    pub fn cost(&self) -> u64 {
        checked_exchange_cost(
            self.payload.bytes.capacity() as u64,
            self.payload.runs.capacity(),
        )
        .expect("validated history capacity")
            - ENTRY_OVERHEAD
    }
    pub fn merge(&self, next: &Self) -> Result<Self, Error> {
        if self.range.end != next.range.start || self.after != next.before {
            return Err(Error::StaleEdit);
        }
        let range = ByteRange::new(self.range.start, next.range.end)?;
        let cap = self
            .payload
            .bytes
            .capacity()
            .checked_add(next.payload.bytes.capacity())
            .ok_or(Error::Overflow)?;
        let joins = self
            .payload
            .runs
            .last()
            .zip(next.payload.runs.first())
            .is_some_and(|(a, b)| a.offset + a.len == self.range.len() + b.offset);
        let run_cap =
            (self.payload.runs.len() + next.payload.runs.len() - usize::from(joins)).max(1);
        let requested = checked_exchange_cost(cap as u64, run_cap)?;
        if requested > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested,
                limit: HISTORY_BYTES,
            });
        }
        let mut bytes = allocate_bytes(cap)?;
        bytes.extend_from_slice(&self.payload.bytes);
        bytes.extend_from_slice(&next.payload.bytes);
        let mut runs: Vec<Relative> = allocate(run_cap)?;
        runs.extend_from_slice(&self.payload.runs);
        for r in &next.payload.runs {
            let r = Relative {
                offset: r.offset + self.range.len(),
                len: r.len,
                at: r.at + self.payload.bytes.len(),
            };
            if let Some(last) = runs.last_mut().filter(|x| x.offset + x.len == r.offset) {
                last.len += r.len
            } else {
                runs.push(r)
            }
        }
        Ok(Self {
            range,
            before: self.before,
            after: next.after,
            payload: Payload {
                bytes: Arc::new(bytes),
                runs,
            },
        })
    }
}
#[allow(clippy::too_many_arguments)]
fn prepared(
    id: u64,
    version: u64,
    range: ByteRange,
    operation: EditOperation,
    old: Geometry,
    new: Geometry,
    state: Option<HexState>,
    exchange: Option<Arc<Exchange>>,
    move_token: Option<(u64, bool)>,
) -> PreparedEdit {
    PreparedEdit {
        id,
        version,
        mode: operation.mode(),
        operation,
        range,
        old_len: old.bounds.len(),
        new_len: new.bounds.len(),
        changed: state.is_some(),
        splice: None,
        replacement: None,
        blocks: vec![],
        entry: None,
        move_token,
        typing: None,
        mask: None,
        expected_evictions: None,
        replacement_summary: None,
        sparse: state
            .zip(exchange)
            .map(|(state, exchange)| (Arc::new(state), exchange)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;
    use std::collections::BTreeMap;
    type Map = BTreeMap<u64, u8>;
    const A: &[u8] = b":01100000AA45\n:01100300BB31\n:00000001FF\n";
    const C: &[u8] = b":0100000011EE\n:02000004FFFFFC\n:01FFFF00FF02\n:00000001FF\n";
    fn open(temp: &Temp, name: &str, bytes: &[u8]) -> Document {
        Document::open(temp.write(name, bytes), OpenOptions::default()).unwrap()
    }
    fn write(
        h: &mut History,
        d: &mut Document,
        start: u64,
        pattern: &[u8],
        len: u64,
        mode: EditMode,
    ) -> Result<EditResult, Error> {
        h.apply_pattern(d, d.id(), d.version(), start, pattern, len, mode)
    }
    fn delete(
        h: &mut History,
        d: &mut Document,
        start: u64,
        end: u64,
    ) -> Result<EditResult, Error> {
        h.apply_resize(
            d,
            d.id(),
            d.version(),
            EditRequest::Delete(ByteRange::new(start, end)?),
        )
    }
    fn undo(h: &mut History, d: &mut Document) -> EditResult {
        h.undo(d, d.id(), d.version()).unwrap()
    }
    fn redo(h: &mut History, d: &mut Document) -> EditResult {
        h.redo(d, d.id(), d.version()).unwrap()
    }
    fn range(a: u64, b: u64) -> ByteRange {
        ByteRange::new(a, b).unwrap()
    }
    #[test]
    fn replace_replay_checks_fragmented_reverse_work_limit() {
        let temp = Temp::new();
        let text = format!(
            "{}{}",
            crate::test_support::hex_record(0x10, 0, &[0xaa, 0x11, 0xbb, 0x22, 0xaa]),
            crate::test_support::hex_record(0, 1, &[])
        );
        let d = open(&temp, "fragmented.hex", text.as_bytes());
        let snapshot = d.edit_snapshot().unwrap();
        let hex = snapshot.hex.as_ref().unwrap();
        let mask = Arc::new(vec![range(0x11, 0x12), range(0x13, 0x14)]);
        let prepared = hex
            .prepare_overlay(&snapshot, &mask, Arc::new(vec![0x99, 0x99]), &mut NoControl)
            .unwrap();
        let (after, exchange) = prepared.sparse.as_ref().unwrap();
        let forward =
            (hex.runs.len() + mask.len() + exchange.payload.runs.capacity()) * size_of::<Run>();
        let inverse =
            (after.runs.len() + mask.len() + exchange.payload.runs.capacity()) * size_of::<Run>();
        assert!(inverse > forward, "{forward} {inverse}");
        assert!(
            matches!(hex.validate_replace_replay(&prepared,&mask,forward),Err(Error::ResourceLimit{requested,limit}) if requested==inverse as u64 && limit==forward as u64)
        );
        assert!(
            hex.validate_replace_replay(&prepared, &mask, inverse)
                .is_ok()
        );
        assert_eq!(d.version(), 0);
        assert_eq!(d.defined_bytes(), 5);
        eprintln!(
            "forward={forward} inverse={inverse}; exact limit accepted, smaller forward-only limit rejected"
        );
    }
    #[test]
    fn deletion_preview_excludes_outside_bounds() {
        let temp = Temp::new();
        for (source, name, start, end, expected) in [
            (A, "a.hex", 0x1000, 0x1001, Some(0xbb)),
            (C, "c.hex", 0, 1, Some(0xff)),
        ] {
            let d = open(&temp, name, source);
            let p = d
                .preview_resize(d.id(), d.version(), EditRequest::Delete(range(start, end)))
                .unwrap();
            let sparse = p.sparse.unwrap();
            assert_eq!(sparse.after_cells, [expected]);
            assert_eq!(sparse.after_omitted, 0);
        }
    }
    #[test]
    fn sparse_review_progress_cancellation_and_replay_match() {
        #[derive(Default)]
        struct Events {
            values: Vec<Progress>,
            cancel_at: Option<usize>,
        }
        impl Control for Events {
            fn cancelled(&mut self) -> bool {
                self.cancel_at.is_some_and(|n| self.values.len() >= n)
            }
            fn progress(&mut self, p: Progress) {
                self.values.push(p);
            }
        }
        let t = Temp::new();
        let mut d = open(&t, "empty.hex", b":00000001FF\n");
        let id = d.id();
        let mut h = History::default();
        let n = 270_017;
        let snapshot = d.edit_snapshot().unwrap();
        let mut events = Events::default();
        let p = snapshot
            .prepare_pattern(id, 0, 0, &[0xaa], n, EditMode::Insert, &mut events)
            .unwrap();
        for stage in [Stage::PreviewEdit, Stage::PrepareEdit] {
            let values: Vec<_> = events.values.iter().filter(|p| p.stage == stage).collect();
            assert_eq!(values.first().unwrap().processed, 0);
            assert!(values.len() > 2);
            assert!(values.windows(2).all(|w| w[1].processed > w[0].processed));
            assert!(values.iter().all(|p| p.total.is_none()));
        }
        drop(snapshot);
        h.commit_prepared(&mut d, p).unwrap();
        let summary = h.summary(id);
        let v = d.version();
        let replay = h.prepare_move(id, false).unwrap();
        let snapshot = d.edit_snapshot().unwrap();
        let mut events = Events {
            cancel_at: Some(4),
            ..Default::default()
        };
        assert!(matches!(
            replay.prepare(&snapshot, v, &mut events),
            Err(Error::Cancelled)
        ));
        assert_eq!(events.values[0].stage, Stage::PrepareEdit);
        assert_eq!(events.values[0].processed, 0);
        assert_eq!(d.version(), v);
        assert_eq!(h.summary(id), summary);
        assert_eq!(d.defined_bytes(), n);
        let mut events = Events::default();
        let p = replay.prepare(&snapshot, v, &mut events).unwrap();
        assert!(events.values.len() > 5);
        drop(snapshot);
        drop(replay);
        h.commit_prepared(&mut d, p).unwrap();
        assert_eq!(d.defined_bytes(), 0);
        redo(&mut h, &mut d);
        assert_eq!(d.defined_bytes(), n);
        assert_eq!(h.summary(id).bytes, summary.bytes);
        let Storage::EditableHex(state) = &d.storage else {
            unreachable!()
        };
        let r = range(0, n);
        let payload = state.collect(r, n, None, &mut NoControl).unwrap();
        assert!(state.matches_payload(r, &payload, &mut NoControl).unwrap());
        let mut wrong = payload.clone_exact().unwrap();
        wrong.runs[0].offset += 1;
        assert!(!state.matches_payload(r, &wrong, &mut NoControl).unwrap());
        wrong = payload.clone_exact().unwrap();
        let mut incorrect = vec![0xaa; n as usize];
        incorrect[100_000] = 0xbb;
        wrong.bytes = Arc::new(incorrect);
        assert!(!state.matches_payload(r, &wrong, &mut NoControl).unwrap());
        let mut events = Events::default();
        let p = d
            .preview_pattern(id, d.version(), 0, &[0x11], n, EditMode::Overwrite)
            .unwrap();
        let snap = d.edit_snapshot().unwrap();
        let mut bad = p.clone();
        bad.changed_bytes += 1;
        assert!(matches!(
            snap.prepare_confirmed_sparse(&bad, &[0x11], &mut events),
            Err(Error::StaleEdit)
        ));
        assert!(events.values.iter().all(|p| p.stage == Stage::PreviewEdit));
    }

    #[test]
    fn sparse_review_mixed_typing_groups_and_segment_cost() {
        let t = Temp::new();
        let mut a = open(&t, "a.hex", A);
        let mut b = open(&t, "b.bin", &[0, 1, 2]);
        let mut h = History::default();
        let ai = a.id();
        let bi = b.id();
        let typ = |h: &mut History, d: &mut Document, at, byte, mode, ms| {
            h.type_byte(d, d.id(), d.version(), at, byte, mode, ms)
                .unwrap()
        };
        typ(&mut h, &mut a, 0x1001, 0xff, EditMode::Overwrite, 0);
        typ(&mut h, &mut a, 0x1002, 0x55, EditMode::Overwrite, 1000);
        assert_eq!(h.summary(ai).undo, 1);
        let first = h.summary(ai).bytes;
        h.break_group();
        typ(&mut h, &mut b, 0, 0xcc, EditMode::Overwrite, 1001);
        h.break_group();
        typ(&mut h, &mut a, 0x1003, 0x77, EditMode::Overwrite, 1002);
        assert_eq!(h.summary(ai).undo, 2);
        assert_eq!(h.summary(bi).undo, 1);
        typ(&mut h, &mut a, 0x1003, 0x88, EditMode::Insert, 1003);
        typ(&mut h, &mut a, 0x1004, 0x99, EditMode::Insert, 1004);
        assert_eq!(h.summary(ai).undo, 3);
        assert_eq!(a.editable_byte(0x1005), Some(0x77));
        undo(&mut h, &mut a);
        assert_eq!(a.editable_byte(0x1003), Some(0x77));
        undo(&mut h, &mut a);
        assert_eq!(a.editable_byte(0x1003), Some(0xbb));
        undo(&mut h, &mut a);
        assert_eq!(a.editable_byte(0x1001), None);
        assert_eq!(a.editable_byte(0x1002), None);
        assert_eq!(b.editable_byte(0), Some(0xcc));
        redo(&mut h, &mut a);
        assert_eq!(a.editable_byte(0x1001), Some(0xff));
        typ(&mut h, &mut a, 0x1003, 0x12, EditMode::Overwrite, 2000);
        assert_eq!(h.summary(ai).redo, 0);
        assert_eq!(h.summary(bi).undo, 1);
        for i in 0..200 {
            h.break_group();
            typ(
                &mut h,
                &mut b,
                1,
                (i + 20) as u8,
                EditMode::Overwrite,
                3000 + i,
            );
        }
        assert_eq!(h.summary(ai).steps, HISTORY_STEPS);
        assert_eq!(h.summary(ai).undo, 0);
        assert_eq!(a.editable_byte(0x1001), Some(0xff));
        assert!(h.summary(ai).bytes > first);
        // Consecutive defined writes retain one relative run after grouping.
        let mut d = open(&t, "dense.hex", b":00000001FF\n");
        let mut history = History::default();
        write(&mut history, &mut d, 0, &[0], 512, EditMode::Insert).unwrap();
        history.break_group();
        let id = d.id();
        for i in 0..512 {
            typ(&mut history, &mut d, i, 0x55, EditMode::Overwrite, i);
        }
        let replay = history.prepare_move(id, false).unwrap();
        let exchange = replay.sparse.as_ref().unwrap();
        assert_eq!(exchange.payload.runs.len(), 1);
        assert_eq!(exchange.payload.runs.capacity(), 1);
        let bytes = history.summary(id).bytes;
        undo(&mut history, &mut d);
        assert_eq!(d.editable_byte(256), Some(0));
        redo(&mut history, &mut d);
        assert_eq!(d.editable_byte(256), Some(0x55));
        assert_eq!(history.summary(id).bytes, bytes);
    }
    #[test]
    fn sparse_review_shift_overflow_preserves_redo() {
        let t = Temp::new();
        let mut d = open(
            &t,
            "high.hex",
            b":02000004FFFFFC\n:01FFFC0012F2\n:01FFFF00FF02\n:00000001FF\n",
        );
        let id = d.id();
        let mut h = History::default();
        write(&mut h, &mut d, 0xffff_fffc, &[0x33], 1, EditMode::Overwrite).unwrap();
        undo(&mut h, &mut d);
        let v = d.version();
        let summary = h.summary(id);
        assert!(matches!(
            write(&mut h, &mut d, 0xffff_fffc, &[0xaa], 1, EditMode::Insert),
            Err(Error::HexShiftOverflow {
                last: 0x1_0000_0000,
                shift: 1
            })
        ));
        assert!(matches!(
            write(&mut h, &mut d, 0x1_0000_0000, &[0xaa], 1, EditMode::Insert),
            Err(Error::OutOfBounds { .. })
        ));
        assert_eq!(d.version(), v);
        assert_eq!(h.summary(id), summary);
        assert_eq!(d.editable_byte(0xffff_fffc), Some(0x12));
        redo(&mut h, &mut d);
        assert_eq!(d.editable_byte(0xffff_fffc), Some(0x33));
    }
    fn assert_small(d: &mut Document, m: &Map, base: &Map) {
        let bounds = range(
            m.first_key_value().map_or(0, |(a, _)| *a),
            m.last_key_value().map_or(0, |(a, _)| *a + 1),
        );
        assert_eq!(d.bounds(), bounds);
        assert_eq!(d.defined_bytes(), m.len() as u64);
        assert_eq!(d.modified(), m != base);
        for (&a, &v) in m {
            assert_eq!(d.editable_byte(a), Some(v));
            assert_eq!(d.modified_at(a), base.get(&a) != Some(&v));
        }
        for &a in base.keys() {
            if d.format() == Format::IntelHex || m.contains_key(&a) {
                assert_eq!(d.modified_at(a), m.get(&a) != base.get(&a));
            }
        }
        let got = d.read_range(bounds).unwrap();
        let mut actual = Map::new();
        let mut current = bounds.start();
        for f in got {
            match f {
                Fragment::Data { start, bytes } => {
                    assert_eq!(current, start);
                    for (i, b) in bytes.into_iter().enumerate() {
                        actual.insert(start + i as u64, b);
                        current += 1
                    }
                }
                Fragment::Gap { start, len } => {
                    assert_eq!(current, start);
                    assert!(m.range(start..start + len).next().is_none());
                    current += len
                }
            }
        }
        assert_eq!(actual, *m);
        assert_eq!(current, bounds.end());
        assert_eq!(
            d.defined_in(bounds, &mut NoControl).unwrap(),
            m.len() as u64
        );
    }
    #[test]
    fn sparse_hole_ff_shifting_and_anchor_vectors() {
        let t = Temp::new();
        let mut h = History::default();
        let mut d = open(&t, "a.hex", A);
        let base = Map::from([(0x1000, 0xaa), (0x1003, 0xbb)]);
        assert_small(&mut d, &base, &base);
        let p = d
            .preview_pattern(d.id(), 0, 0x1001, &[0xff], 1, EditMode::Overwrite)
            .unwrap();
        assert_eq!(p.sparse.as_ref().unwrap().before_cells, [None]);
        assert_eq!(p.changed_bytes, 1);
        write(&mut h, &mut d, 0x1001, &[0xff], 1, EditMode::Overwrite).unwrap();
        let filled = Map::from([(0x1000, 0xaa), (0x1001, 0xff), (0x1003, 0xbb)]);
        assert_small(&mut d, &filled, &base);
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        redo(&mut h, &mut d);
        assert_small(&mut d, &filled, &base);
        let hist = h.summary(d.id());
        let version = d.version();
        assert!(
            !write(&mut h, &mut d, 0x1001, &[0xff], 1, EditMode::Overwrite)
                .unwrap()
                .changed
        );
        assert_eq!(hist, h.summary(d.id()));
        assert_eq!(d.version(), version);
        undo(&mut h, &mut d);
        write(&mut h, &mut d, 0x1001, &[0x11, 0x22], 2, EditMode::Insert).unwrap();
        assert_small(
            &mut d,
            &Map::from([
                (0x1000, 0xaa),
                (0x1001, 0x11),
                (0x1002, 0x22),
                (0x1005, 0xbb),
            ]),
            &base,
        );
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        let p = d
            .preview_resize(
                d.id(),
                d.version(),
                EditRequest::Delete(range(0x1001, 0x1003)),
            )
            .unwrap();
        assert_eq!(p.sparse.as_ref().unwrap().removed_defined, 0);
        assert_eq!(p.moved_bytes, 1);
        delete(&mut h, &mut d, 0x1001, 0x1003).unwrap();
        assert_small(&mut d, &Map::from([(0x1000, 0xaa), (0x1001, 0xbb)]), &base);
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        delete(&mut h, &mut d, 0x1000, 0x1001).unwrap();
        assert_small(&mut d, &Map::from([(0x1002, 0xbb)]), &base);
        undo(&mut h, &mut d);
        delete(&mut h, &mut d, 0x1003, 0x1004).unwrap();
        assert_small(&mut d, &Map::from([(0x1000, 0xaa)]), &base);
        undo(&mut h, &mut d);
        delete(&mut h, &mut d, 0x1000, 0x1004).unwrap();
        assert_small(&mut d, &Map::new(), &base);
        assert_eq!(d.append_address(), 0x1000);
        write(&mut h, &mut d, 0x1000, &[0x33], 1, EditMode::Insert).unwrap();
        assert_small(&mut d, &Map::from([(0x1000, 0x33)]), &base);
        undo(&mut h, &mut d);
        assert_eq!(d.append_address(), 0x1000);
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        let high = b":02000004FFFFFC\n:01FFFF00A55C\n:00000001FF\n";
        let mut d = open(&t, "high.hex", high);
        delete(&mut h, &mut d, END - 1, END).unwrap();
        assert_eq!(d.append_address(), END - 1);
        let before = h.summary(d.id());
        assert!(write(&mut h, &mut d, END - 1, &[0xff], 2, EditMode::Insert).is_err());
        assert_eq!(h.summary(d.id()), before);
        write(&mut h, &mut d, END - 1, &[0xff], 1, EditMode::Insert).unwrap();
        undo(&mut h, &mut d);
        assert_eq!(d.append_address(), END - 1);
        undo(&mut h, &mut d);
        assert_eq!(d.editable_byte(END - 1), Some(0xa5));
        redo(&mut h, &mut d);
        redo(&mut h, &mut d);
        assert_eq!(d.editable_byte(END - 1), Some(0xff));
        let mut e = open(&t, "empty.hex", b":00000001FF\n");
        assert_eq!(e.append_address(), 0);
        write(&mut h, &mut e, 0, &[7], 1, EditMode::Insert).unwrap();
        undo(&mut h, &mut e);
        assert!(!e.modified());
        assert!(matches!(
            {
                let id = e.id();
                let v = e.version();
                h.apply_resize(
                    &mut e,
                    id,
                    v,
                    EditRequest::Expand {
                        target: 1,
                        fill: 0xff,
                    },
                )
            },
            Err(Error::EditUnavailable)
        ));
    }
    #[test]
    fn sparse_full_4gib_span_without_span_allocations() {
        let t = Temp::new();
        let mut d = open(&t, "edge.hex", C);
        let mut h = History::default();
        let base = Map::from([(0, 0x11), (END - 1, 0xff)]);
        assert_small(&mut d, &base, &base);
        assert_eq!(d.bounds().len(), END);
        assert!(write(&mut h, &mut d, 0, &[0xff], END, EditMode::Overwrite).is_err());
        assert!(write(&mut h, &mut d, END - 1, &[0xff], 2, EditMode::Overwrite).is_err());
        write(&mut h, &mut d, END - 2, &[0xff], 1, EditMode::Overwrite).unwrap();
        assert_eq!(d.defined_bytes(), 3);
        undo(&mut h, &mut d);
        delete(&mut h, &mut d, 1, END - 1).unwrap();
        assert_small(&mut d, &Map::from([(0, 0x11), (1, 0xff)]), &base);
        assert!(h.summary(d.id()).bytes < 4096);
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        delete(&mut h, &mut d, 0, END).unwrap();
        assert_small(&mut d, &Map::new(), &base);
        assert!(h.summary(d.id()).bytes < 4096);
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        redo(&mut h, &mut d);
        assert_small(&mut d, &Map::new(), &base);
    }
    #[test]
    fn sparse_typing_groups_and_faults_atomic() {
        let t = Temp::new();
        let mut d = open(&t, "a.hex", A);
        let mut h = History::default();
        let base = Map::from([(0x1000, 0xaa), (0x1003, 0xbb)]);
        let id = d.id();
        h.type_byte(&mut d, id, 0, 0x1001, 0xff, EditMode::Overwrite, 0)
            .unwrap();
        h.type_byte(&mut d, id, 1, 0x1002, 0x33, EditMode::Overwrite, 1000)
            .unwrap();
        assert_eq!(h.summary(id).undo, 1);
        let cost = h.summary(id).bytes;
        undo(&mut h, &mut d);
        assert_small(&mut d, &base, &base);
        assert_eq!(cost, h.summary(id).bytes);
        redo(&mut h, &mut d);
        assert_eq!(cost, h.summary(id).bytes);
        undo(&mut h, &mut d);
        let version = d.version();
        let summary = h.summary(id);
        for op in [
            EditOperation::Overwrite,
            EditOperation::Insert,
            EditOperation::Delete,
        ] {
            let mut failures = 0;
            for n in 0..24 {
                FAIL_ALLOC.with(|f| f.set(Some(n)));
                let p = d.edit_snapshot().and_then(|s| match op {
                    EditOperation::Delete => s.prepare_resize(
                        id,
                        version,
                        EditRequest::Delete(range(0x1001, 0x1003)),
                        &mut NoControl,
                    ),
                    _ => s.prepare_pattern(
                        id,
                        version,
                        0x1001,
                        &[1, 2],
                        2,
                        op.mode(),
                        &mut NoControl,
                    ),
                });
                FAIL_ALLOC.with(|f| f.set(None));
                if p.is_ok() {
                    break;
                }
                failures += 1;
                assert_eq!(d.version(), version);
                assert_eq!(h.summary(id), summary);
                assert_small(&mut d, &base, &base);
            }
            assert!(failures >= 3, "{op:?} {failures}");
            println!("{op:?} fault points: {failures}");
        }
        // Explicit cost override cannot turn an impossible new entry into a
        // partial commit, even with a retained valid Redo.
        h.next_cost = Some(HISTORY_BYTES + 1);
        assert!(write(&mut h, &mut d, 0x1001, &[5], 1, EditMode::Overwrite).is_err());
        h.next_cost = None;
        assert_eq!(h.summary(id), summary);
        assert_small(&mut d, &base, &base);
        let replay = h.prepare_move(id, true).unwrap();
        let p = replay
            .prepare(&d.edit_snapshot().unwrap(), version, &mut NoControl)
            .unwrap();
        h.fail_prepare = true;
        assert!(h.commit_prepared(&mut d, p).is_err());
        h.fail_prepare = false;
        assert_small(&mut d, &base, &base);
        assert_eq!(h.summary(id), summary);
        redo(&mut h, &mut d);
        assert_eq!(d.editable_byte(0x1002), Some(0x33));
    }
    #[derive(Clone, Debug)]
    struct RefEntry {
        doc: usize,
        seq: u64,
        redo: bool,
        before: Map,
        after: Map,
    }
    #[test]
    fn sparse_independent_three_document_model() {
        let t = Temp::new();
        let mut docs = [
            open(&t, "a.hex", A),
            open(&t, "b.hex", A),
            open(&t, "c.bin", &[0, 1, 2, 3]),
        ];
        let bases = [
            Map::from([(0x1000, 0xaa), (0x1003, 0xbb)]),
            Map::from([(0x1000, 0xaa), (0x1003, 0xbb)]),
            Map::from([(0, 0), (1, 1), (2, 2), (3, 3)]),
        ];
        let mut states = bases.clone();
        let mut entries: Vec<RefEntry> = Vec::new();
        let mut seq = 0u64;
        let mut h = History::default();
        let mut seed = 0x5A3C71BFF2D4u64;
        let (mut evicted, mut rejected, mut replayed) = (0, 0, 0);
        for i in 0..1600 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let a = (seed >> 32) as usize % 3;
            let d = &mut docs[a];
            let m = &mut states[a];
            let current = d.version();
            let id = d.id();
            let old = m.clone();
            let op = (seed >> 40) % 10;
            let len = 1 + (seed >> 48) % 3;
            let lo = m.first_key_value().map_or(d.append_address(), |(a, _)| *a);
            let hi = m.last_key_value().map_or(lo, |(a, _)| *a + 1);
            let p = lo + (seed >> 8) % (hi - lo + 1);
            let payload = [(seed >> 20) as u8, (seed >> 12) as u8];
            if op >= 8 {
                let redo = op == 9;
                let selected = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.doc == a && e.redo == redo)
                    .max_by_key(|(_, e)| e.seq)
                    .map(|(i, _)| i);
                let result = if redo {
                    h.redo(d, id, current)
                } else {
                    h.undo(d, id, current)
                };
                if let Some(idx) = selected {
                    let e = &mut entries[idx];
                    *m = if redo {
                        e.after.clone()
                    } else {
                        e.before.clone()
                    };
                    seq += 1;
                    e.seq = seq;
                    e.redo = !redo;
                    assert!(result.unwrap().changed);
                    replayed += 1;
                } else {
                    assert!(result.is_err());
                    rejected += 1;
                }
            } else {
                h.break_group();
                let mut next = m.clone();
                let allowed = match op {
                    0..=3 => {
                        if p + len <= hi && p >= lo && !m.is_empty() {
                            for j in 0..len {
                                next.insert(p + j, payload[j as usize % 2]);
                            }
                            true
                        } else {
                            false
                        }
                    }
                    4..=6 => {
                        if m.is_empty() && p != d.append_address() {
                            false
                        } else {
                            next = m
                                .iter()
                                .map(|(&k, &v)| (if k >= p { k + len } else { k }, v))
                                .collect();
                            for j in 0..len {
                                next.insert(p + j, payload[j as usize % 2]);
                            }
                            true
                        }
                    }
                    _ => {
                        if p + len <= hi && p >= lo && !m.is_empty() {
                            next = m
                                .iter()
                                .filter_map(|(&k, &v)| {
                                    if k < p {
                                        Some((k, v))
                                    } else if k >= p + len {
                                        Some((k - len, v))
                                    } else {
                                        None
                                    }
                                })
                                .collect();
                            true
                        } else {
                            false
                        }
                    }
                };
                let result = match op {
                    0..=3 => write(&mut h, d, p, &payload, len, EditMode::Overwrite),
                    4..=6 => write(&mut h, d, p, &payload, len, EditMode::Insert),
                    _ => delete(&mut h, d, p, p + len),
                };
                if !allowed {
                    assert!(result.is_err(), "step {i}");
                    rejected += 1;
                } else {
                    let changed = next != *m;
                    let r = result.unwrap();
                    assert_eq!(r.changed, changed, "step {i}");
                    if changed {
                        entries.retain(|e| e.doc != a || !e.redo);
                        if entries.len() == HISTORY_STEPS {
                            let idx = entries
                                .iter()
                                .enumerate()
                                .min_by_key(|(_, e)| e.seq)
                                .unwrap()
                                .0;
                            entries.remove(idx);
                            evicted += 1;
                            assert_eq!(r.evicted, 1);
                        }
                        seq += 1;
                        entries.push(RefEntry {
                            doc: a,
                            seq,
                            redo: false,
                            before: old,
                            after: next.clone(),
                        });
                        *m = next;
                    }
                }
            }
            for j in 0..3 {
                assert_small(&mut docs[j], &states[j], &bases[j]);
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
        assert!(evicted > 0 && rejected > 0 && replayed > 0);
        println!(
            "seed 0x5A3C71BFF2D4 1600 ops, evicted={evicted} rejected={rejected} replayed={replayed}"
        );
    }
    #[test]
    fn sparse_budget_current_stack_order_and_shared_snapshot() {
        let t = Temp::new();
        let mut a = open(&t, "a.hex", A);
        let aid = a.id();
        let mut b = open(&t, "b.bin", &[0]);
        let bid = b.id();
        let mut h = History::default();
        write(&mut h, &mut b, 0, &[1], 1, EditMode::Overwrite).unwrap();
        for i in 0..199 {
            write(
                &mut h,
                &mut a,
                0x1001,
                &[if i % 2 == 0 { 0xff } else { 0x22 }],
                1,
                EditMode::Overwrite,
            )
            .unwrap();
        }
        assert_eq!(h.summary(aid).steps, 200);
        let snapshot = a.edit_snapshot().unwrap();
        let p = snapshot
            .prepare_pattern(
                aid,
                a.version(),
                0x1002,
                &[0x77],
                1,
                EditMode::Overwrite,
                &mut NoControl,
            )
            .unwrap();
        undo(&mut h, &mut b);
        let before = h.summary(aid);
        let ver = a.version();
        h.fail_prepare = true;
        assert!(h.commit_prepared(&mut a, p).is_err());
        h.fail_prepare = false;
        assert_eq!(h.summary(aid), before);
        assert_eq!(a.version(), ver);
        assert_eq!(a.editable_byte(0x1002), None);
        let p = snapshot
            .prepare_pattern(
                aid,
                ver,
                0x1002,
                &[0x77],
                1,
                EditMode::Overwrite,
                &mut NoControl,
            )
            .unwrap();
        let r = h.commit_prepared(&mut a, p).unwrap();
        assert_eq!(r.evicted, 1);
        assert_eq!(h.summary(bid).redo, 1);
        redo(&mut h, &mut b);
        assert_eq!(b.editable_byte(0), Some(1));
        // Snapshot ownership is safe: immutable old map remains readable and
        // any prepared result from its old version is rejected.
        let stale = snapshot
            .prepare_pattern(
                aid,
                ver,
                0x1002,
                &[0x33],
                1,
                EditMode::Overwrite,
                &mut NoControl,
            )
            .unwrap();
        assert!(matches!(
            h.commit_prepared(&mut a, stale),
            Err(Error::StaleEdit)
        ));
        assert_eq!(a.editable_byte(0x1002), Some(0x77));
        for _ in 0..199 {
            undo(&mut h, &mut a);
        }
        assert_eq!(a.editable_byte(0x1001), Some(0xff));
        assert_eq!(a.editable_byte(0x1002), None);
        assert!(a.modified());
        assert_eq!(h.summary(aid).undo, 0);
    }
    #[test]
    fn sparse_compaction_does_not_pin_released_large_writes() {
        let t = Temp::new();
        let mut d = open(&t, "wide.hex", C);
        let id = d.id();
        let mut h = History::default();
        let n = 2 * 1024 * 1024;
        write(&mut h, &mut d, 1, &[0xff], n, EditMode::Overwrite).unwrap();
        assert!(d.memory_usage().data_capacity >= n);
        delete(&mut h, &mut d, 2, n + 1).unwrap();
        assert_eq!(d.editable_byte(1), Some(0xff));
        assert!(d.memory_usage().data_capacity < 1024);
        undo(&mut h, &mut d);
        assert_eq!(d.defined_bytes(), n + 2);
        assert_eq!(d.editable_byte(n), Some(0xff));
        redo(&mut h, &mut d);
        assert!(d.memory_usage().data_capacity < 1024);
        h.forget(id);
        assert_eq!(h.summary(id).steps, 0);
        assert!(d.modified());
    }
    #[test]
    fn sparse_exchange_cost_guard_both_replay_directions() {
        let t = Temp::new();
        let mut d = open(&t, "edge.hex", C);
        let id = d.id();
        let mut h = History::default();
        let base = Map::from([(0, 0x11), (END - 1, 0xff)]);
        let n = 1024 * 1024;
        write(&mut h, &mut d, 0, &[0xff], n, EditMode::Overwrite).unwrap();
        let cost = h.summary(id).bytes;
        for redo_direction in [false, true, false, true, false, true] {
            let before = h.summary(id);
            let version = d.version();
            let dirty = d.modified();
            let defined = d.defined_bytes();
            let replay = h.prepare_move(id, redo_direction).unwrap();
            let mut p = replay
                .prepare(&d.edit_snapshot().unwrap(), version, &mut NoControl)
                .unwrap();
            let exchange = &mut Arc::get_mut(&mut p.sparse.as_mut().unwrap().1)
                .unwrap()
                .payload;
            let mut larger = allocate_bytes(exchange.bytes.capacity() + 1).unwrap();
            larger.extend_from_slice(&exchange.bytes);
            exchange.bytes = Arc::new(larger);
            assert!(matches!(
                h.commit_prepared(&mut d, p),
                Err(Error::Allocation { .. })
            ));
            assert_eq!(d.version(), version);
            assert_eq!(h.summary(id), before);
            assert_eq!(d.defined_bytes(), defined);
            assert_eq!(d.modified(), dirty);
            // All injected allocation failures in the actual replay prep
            // preserve both stacks and the state.
            let mut faults = 0;
            for index in 0..24 {
                FAIL_ALLOC.with(|f| f.set(Some(index)));
                let result = replay.prepare(&d.edit_snapshot().unwrap(), version, &mut NoControl);
                FAIL_ALLOC.with(|f| f.set(None));
                if result.is_ok() {
                    break;
                }
                assert_eq!(h.summary(id), before);
                assert_eq!(d.version(), version);
                faults += 1;
            }
            assert!(faults >= 3);
            if redo_direction {
                redo(&mut h, &mut d);
                assert_eq!(d.defined_bytes(), n + 1)
            } else {
                undo(&mut h, &mut d);
                assert_small(&mut d, &base, &base);
            }
            assert_eq!(h.summary(id).bytes, cost);
        }
    }
}
