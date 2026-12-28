//! Equal-length replacement plans over immutable editable snapshots.
use super::super::search::Matcher;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceRequest {
    All,
    Current(ByteRange),
}
#[derive(Debug)]
pub enum ReplaceFailure {
    Find(Error),
    Replacement(Error),
    UnequalLength,
    Edit(Error),
}
impl From<Error> for ReplaceFailure {
    fn from(e: Error) -> Self {
        Self::Edit(e)
    }
}
#[derive(Debug)]
pub struct ReplacePreview {
    pub scope: ByteRange,
    pub span: ByteRange,
    pub first: ByteRange,
    pub hits: u64,
    pub segments: usize,
    pub written: u64,
    pub changed: u64,
    pub defined: u64,
    pub history_bytes: u64,
    pub samples: Vec<(u64, u8, u8)>,
    pub omitted_segments: usize,
}
#[allow(
    clippy::large_enum_variant,
    reason = "avoid an unnecessary infallible allocation of the prepared edit"
)]
pub enum ReplaceOutcome {
    NoMatches,
    SameValue(u64),
    Ready(ReplacePlan),
}
pub struct ReplacePlan {
    summary: ReplacePreview,
    edit: PreparedEdit,
    request: ReplaceRequest,
}
impl ReplacePlan {
    pub fn preview(&self) -> &ReplacePreview {
        &self.summary
    }
    pub fn matches(&self, doc: &Document) -> bool {
        doc.can_edit() && doc.id == self.edit.id && doc.version == self.edit.version
    }
    pub fn evictions(&self, history: &History) -> Result<usize, Error> {
        Ok(history
            .plan_budget(self.edit.id, None, false, self.summary.history_bytes)?
            .1)
    }
    pub fn confirm(
        mut self,
        expected: Option<usize>,
        c: &mut dyn Control,
    ) -> Result<PreparedEdit, Error> {
        if (self.request == ReplaceRequest::All) != expected.is_some() {
            return Err(Error::EditUnavailable);
        }
        self.edit.expected_evictions = expected;
        check_cancel(c)?;
        Ok(self.edit)
    }
}
impl EditSnapshot {
    fn replace_matches(
        &self,
        range: ByteRange,
        p: &[u8],
        mut emit: impl FnMut(u64) -> Result<(), Error>,
        c: &mut dyn Control,
    ) -> Result<(), Error> {
        let mut matcher = Matcher::new(p, &mut Budget::new(HEX_WORK_BUDGET), c)?;
        let mut scanned = 0;
        let mut next = range.start;
        let mut cursor = range.start;
        while cursor < range.end {
            check_cancel(c)?;
            let remaining = ByteRange::new(cursor, range.end)?;
            if let Some(h) = &self.hex {
                let Some(r) = h.skip_gap(remaining, false) else {
                    break;
                };
                cursor = r.start;
            }
            let end = cursor
                .checked_add(CHUNK as u64)
                .ok_or(Error::Overflow)?
                .min(range.end);
            let (chunk, len) = if let Some(h) = &self.hex {
                h.chunk_or_gap(cursor, end)
            } else {
                let a = usize::try_from(cursor).map_err(|_| Error::Overflow)?;
                let b = usize::try_from(end).map_err(|_| Error::Overflow)?;
                (Some(&self.data[a..b]), b - a)
            };
            if let Some(bytes) = chunk {
                matcher.feed_hits(cursor, bytes, false, &mut scanned, c, |at| {
                    if at >= next {
                        next = at.checked_add(p.len() as u64).ok_or(Error::Overflow)?;
                        emit(at)?;
                    }
                    Ok(false)
                })?;
            }
            cursor += len as u64;
            progress(
                c,
                Stage::Search,
                scanned,
                self.hex.is_none().then_some(range.len()),
            );
        }
        check_cancel(c)
    }

    pub fn plan_replace(
        &self,
        range: ByteRange,
        find: &str,
        replacement: &str,
        request: ReplaceRequest,
        c: &mut dyn Control,
    ) -> Result<ReplaceOutcome, ReplaceFailure> {
        let bounds = self
            .hex
            .as_ref()
            .map_or(ByteRange::from_len(0, self.data.len() as u64)?, |h| {
                h.geom.bounds
            });
        if range.start > range.end {
            return Err(Error::InvalidRange.into());
        }
        range.within(bounds)?;
        let p = parse_bytes(find, EDIT_LIMIT, c).map_err(ReplaceFailure::Find)?;
        let q = parse_bytes(replacement, EDIT_LIMIT, c).map_err(ReplaceFailure::Replacement)?;
        if p.len() != q.len() {
            return Err(ReplaceFailure::UnequalLength);
        }
        let n = p.len() as u64;
        let scan = match request {
            ReplaceRequest::All => range,
            ReplaceRequest::Current(hit) => {
                if hit.start > hit.end {
                    return Err(Error::InvalidRange.into());
                }
                hit.within(range)?;
                if hit.len() != n {
                    return Err(Error::StaleEdit.into());
                }
                hit
            }
        };
        let work = n.checked_mul(6).ok_or(Error::Overflow)?;
        if work > HEX_WORK_BUDGET as u64 {
            return Err(Error::ResourceLimit {
                requested: work,
                limit: HEX_WORK_BUDGET as u64,
            }
            .into());
        }
        let mut hits = 0u64;
        let mut segments = 0usize;
        let mut first = None;
        let mut last = 0;
        let mut samples = allocate(16)?;
        let mut tail = [(0u64, 0u8, 0u8, 0usize); 8];
        let mut sampled_segments = 0usize;
        let mut previous_segment = 0usize;
        let mut tail_len = 0usize;
        if scan.len() >= n {
            self.replace_matches(
                scan,
                &p,
                |at| {
                    if hits == 0 || at != last {
                        segments = segments.checked_add(1).ok_or(Error::Overflow)?;
                    }
                    first.get_or_insert(at);
                    last = at.checked_add(n).ok_or(Error::Overflow)?;
                    hits = hits.checked_add(1).ok_or(Error::Overflow)?;
                    if samples.len() < 8 {
                        if previous_segment != segments {
                            sampled_segments += 1;
                            previous_segment = segments;
                        }
                        for i in 0..p.len().min(8 - samples.len()) {
                            samples.push((at + i as u64, p[i], q[i]));
                        }
                    }
                    let sample_start = p.len().saturating_sub(8);
                    for i in sample_start..p.len() {
                        if tail_len == 8 {
                            tail.rotate_left(1);
                            tail_len -= 1;
                        }
                        tail[tail_len] = (at + i as u64, p[i], q[i], segments);
                        tail_len += 1;
                    }
                    Ok(())
                },
                c,
            )?;
        }
        for entry in &tail[..tail_len] {
            if samples.last().is_none_or(|old| old.0 < entry.0) {
                samples.push((entry.0, entry.1, entry.2));
                if previous_segment != entry.3 {
                    sampled_segments += 1;
                    previous_segment = entry.3;
                }
            }
        }
        if hits == 0 {
            return if request == ReplaceRequest::All {
                Ok(ReplaceOutcome::NoMatches)
            } else {
                Err(Error::StaleEdit.into())
            };
        }
        if p == q {
            return Ok(ReplaceOutcome::SameValue(hits));
        }
        let written = hits.checked_mul(n).ok_or(Error::Overflow)?;
        let changed = hits
            .checked_mul(p.iter().zip(&q).filter(|(a, b)| a != b).count() as u64)
            .ok_or(Error::Overflow)?;
        let minimum = written
            .checked_add(
                (segments as u64)
                    .checked_mul(size_of::<ByteRange>() as u64)
                    .ok_or(Error::Overflow)?,
            )
            .and_then(|v| v.checked_add(ENTRY_OVERHEAD))
            .ok_or(Error::Overflow)?;
        if minimum > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested: minimum,
                limit: HISTORY_BYTES,
            }
            .into());
        }
        let preparation = if let Some(hex) = &self.hex {
            hex.replacement_work_bound(segments)?
        } else {
            // The worker owns a new dense image and original blocks for
            // affected fixed-address pages. Their conservative bound is the
            // whole resident image, never the address span of sparse HEX.
            (self.data.len() as u64)
                .checked_mul(2)
                .ok_or(Error::Overflow)?
        };
        let required = work
            .checked_add(minimum)
            .and_then(|v| v.checked_add(written))
            .and_then(|v| v.checked_add(preparation))
            .ok_or(Error::Overflow)?;
        if required > HEX_WORK_BUDGET as u64 {
            return Err(Error::ResourceLimit {
                requested: required,
                limit: HEX_WORK_BUDGET as u64,
            }
            .into());
        }
        let mut mask: Vec<ByteRange> = allocate(segments)?;
        let mut packed = allocate_bytes(usize::try_from(written).map_err(|_| Error::Overflow)?)?;
        self.replace_matches(
            scan,
            &p,
            |at| {
                let r = ByteRange::from_len(at, n)?;
                if let Some(prior) = mask.last_mut().filter(|r| r.end == at) {
                    prior.end = r.end;
                } else {
                    mask.push(r);
                }
                packed.extend_from_slice(&q);
                Ok(())
            },
            c,
        )?;
        if packed.len() as u64 != written || mask.len() != segments {
            return Err(Error::StaleEdit.into());
        }
        let first = first.ok_or(Error::StaleEdit)?;
        let span = ByteRange::new(first, last)?;
        let mask = Arc::new(mask);
        let bytes = Arc::new(packed);
        let mut edit = if let Some(hex) = &self.hex {
            let prepared = hex.prepare_overlay(self, &mask, bytes, c)?;
            hex.validate_replace_replay(&prepared, &mask, HEX_WORK_BUDGET)?;
            prepared
        } else {
            self.binary_overlay(&mask, bytes, true, c)?
        };
        edit.replacement_summary = Some(ReplacementSummary {
            first: ByteRange::from_len(first, n)?,
            hits,
            written,
        });
        let history_bytes = ENTRY_OVERHEAD
            + mask_cost(&edit.mask)
            + edit.sparse.as_ref().map_or_else(
                || edit.entry.as_ref().unwrap().capacity() as u64,
                |(_, e)| e.cost(),
            );
        if history_bytes > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested: history_bytes,
                limit: HISTORY_BYTES,
            }
            .into());
        }
        check_cancel(c)?;
        Ok(ReplaceOutcome::Ready(ReplacePlan {
            summary: ReplacePreview {
                scope: range,
                span,
                first: ByteRange::from_len(first, n)?,
                hits,
                segments,
                written,
                changed,
                defined: self
                    .hex
                    .as_ref()
                    .map_or(self.data.len() as u64, |h| h.geom.defined),
                history_bytes,
                samples,
                omitted_segments: segments.saturating_sub(sampled_segments),
            },
            edit,
            request,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(d: &mut Document) -> Vec<u8> {
        d.read_range(d.bounds())
            .unwrap()
            .into_iter()
            .flat_map(|f| match f {
                Fragment::Data { bytes, .. } => bytes,
                _ => panic!("unexpected gap"),
            })
            .collect()
    }
    fn plan(
        d: &Document,
        p: &str,
        q: &str,
        request: ReplaceRequest,
        range: ByteRange,
    ) -> ReplacePlan {
        let ReplaceOutcome::Ready(plan) = d
            .edit_snapshot()
            .unwrap()
            .plan_replace(range, p, q, request, &mut NoControl)
            .unwrap()
        else {
            panic!("expected edit")
        };
        plan
    }
    #[test]
    fn replace_overlap_scope_and_one_history_exchange() {
        for (request, expected) in [
            (ReplaceRequest::All, vec![0x11, 0x22, 0xaa]),
            (
                ReplaceRequest::Current(ByteRange::new(1, 3).unwrap()),
                vec![0xaa, 0x11, 0x22],
            ),
        ] {
            let mut doc = Document::new_bin(3, &[0xaa]).unwrap();
            let mut h = History::default();
            let p = plan(&doc, "AA AA", "11 22", request, doc.bounds());
            assert_eq!(p.preview().hits, 1);
            let expected_evictions =
                (request == ReplaceRequest::All).then(|| p.evictions(&h).unwrap());
            let e = p.confirm(expected_evictions, &mut NoControl).unwrap();
            let r = h.commit_prepared(&mut doc, e).unwrap();
            assert_eq!(bytes(&mut doc), expected);
            assert_eq!(h.summary(doc.id()).steps, 1);
            let id = doc.id();
            let v = doc.version();
            let u = h.undo(&mut doc, id, v).unwrap();
            assert_eq!(u.replacement_summary, r.replacement_summary);
            assert_eq!(bytes(&mut doc), vec![0xaa; 3]);
            let v = doc.version();
            h.redo(&mut doc, id, v).unwrap();
            assert_eq!(bytes(&mut doc), expected);
        }
        let mut doc = Document::new_bin(6, &[0xaa]).unwrap();
        let mut h = History::default();
        let p = plan(
            &doc,
            "AA AA",
            "11 22",
            ReplaceRequest::All,
            ByteRange::new(1, 5).unwrap(),
        );
        assert_eq!(
            (p.preview().hits, p.preview().segments, p.preview().written),
            (2, 1, 4)
        );
        h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        assert_eq!(bytes(&mut doc), [0xaa, 0x11, 0x22, 0x11, 0x22, 0xaa]);
    }
    #[test]
    fn replace_more_than_page_and_disjoint_masks() {
        let mut doc = Document::new_bin(259, &[0xaa]).unwrap();
        let p = plan(&doc, "AA AA", "AA BB", ReplaceRequest::All, doc.bounds());
        assert_eq!(
            (p.preview().hits, p.preview().written, p.preview().changed),
            (129, 258, 129)
        );
        let mut h = History::default();
        h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        let expected = (0..259)
            .map(|i| if i % 2 == 0 { 0xaa } else { 0xbb })
            .collect::<Vec<_>>();
        assert_eq!(bytes(&mut doc), expected);
        let mut doc = Document::new_bin(4, &[0xaa, 0]).unwrap();
        let p = plan(&doc, "AA", "BB", ReplaceRequest::All, doc.bounds());
        assert_eq!(p.preview().segments, 2);
        let mut h = History::default();
        h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        assert_eq!(bytes(&mut doc), [0xbb, 0, 0xbb, 0]);
    }
    #[test]
    fn replace_invalid_same_and_stale_are_nonmutating() {
        let mut doc = Document::new_bin(3, &[0xaa]).unwrap();
        let mut h = History::default();
        let range = doc.bounds();
        for bad in ["A", "A A", "0xAA", "GG", "??", "AA,BB", "", "ＡＡ", "ＡA"] {
            assert!(matches!(
                doc.edit_snapshot().unwrap().plan_replace(
                    range,
                    bad,
                    "BB",
                    ReplaceRequest::All,
                    &mut NoControl
                ),
                Err(ReplaceFailure::Find(_))
            ));
            assert!(matches!(
                doc.edit_snapshot().unwrap().plan_replace(
                    range,
                    "AA",
                    bad,
                    ReplaceRequest::All,
                    &mut NoControl
                ),
                Err(ReplaceFailure::Replacement(_))
            ));
        }
        assert!(matches!(
            doc.edit_snapshot().unwrap().plan_replace(
                range,
                "AA",
                "BB CC",
                ReplaceRequest::All,
                &mut NoControl
            ),
            Err(ReplaceFailure::UnequalLength)
        ));
        assert!(matches!(
            doc.edit_snapshot().unwrap().plan_replace(
                range,
                "AA AA",
                "AA AA",
                ReplaceRequest::All,
                &mut NoControl
            ),
            Ok(ReplaceOutcome::SameValue(1))
        ));
        assert!(matches!(
            doc.edit_snapshot().unwrap().plan_replace(
                range,
                "BB",
                "CC",
                ReplaceRequest::All,
                &mut NoControl
            ),
            Ok(ReplaceOutcome::NoMatches)
        ));
        assert_eq!(h.summary(doc.id()).steps, 0);
        let p = plan(&doc, "AA", "BB", ReplaceRequest::All, range);
        let id = doc.id();
        let version = doc.version();
        h.overwrite(&mut doc, id, version, 0, 0xCC, 0).unwrap();
        assert!(matches!(
            h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap()),
            Err(Error::StaleEdit)
        ));
        assert_eq!(bytes(&mut doc), [0xcc, 0xaa, 0xaa]);
    }
    #[test]
    fn replace_sparse_high_end_and_gap_undo() {
        use crate::test_support::{Temp, hex_record};
        let tmp = Temp::new();
        let mut text = hex_record(0, 0, &[0xff]);
        text += &hex_record(0, 4, &[0xff, 0xff]);
        text += &hex_record(0xffff, 0, &[0xff]);
        text += &hex_record(0, 1, &[]);
        let path = tmp.write("high.hex", text.clone());
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        let bounds = doc.bounds();
        assert_eq!(bounds.len(), 0x1_0000_0000);
        assert!(matches!(
            doc.edit_snapshot().unwrap().plan_replace(
                bounds,
                "FF FF",
                "00 00",
                ReplaceRequest::All,
                &mut NoControl
            ),
            Ok(ReplaceOutcome::NoMatches)
        ));
        let p = plan(&doc, "FF", "00", ReplaceRequest::All, bounds);
        assert_eq!(
            (p.preview().hits, p.preview().segments, p.preview().written),
            (2, 2, 2)
        );
        let mut h = History::default();
        h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        let id = doc.id();
        for (redo, expected) in [(true, 0), (false, 0xff), (true, 0)] {
            if !redo {
                let v = doc.version();
                h.undo(&mut doc, id, v).unwrap();
            } else if doc.version() > 1 {
                let v = doc.version();
                h.redo(&mut doc, id, v).unwrap();
            }
            assert_eq!(doc.bounds(), bounds);
            assert_eq!(doc.defined_bytes(), 2);
            for addr in [0, 0xffffffff] {
                let r = ByteRange::from_len(addr, 1).unwrap();
                let fragments = doc.read_range(r).unwrap();
                assert!(matches!(&fragments[0],Fragment::Data{bytes,..} if bytes==&vec![expected]));
            }
            assert_eq!(
                doc.defined_in(ByteRange::new(1, 0xffffffff).unwrap(), &mut NoControl)
                    .unwrap(),
                0
            );
        }
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }
    #[test]
    fn replace_allocation_and_cancel_leave_redo() {
        let tmp = crate::test_support::Temp::new();
        let path = tmp.write("reject.bin", [0xaa; 4]);
        let mut doc = Document::open(path.clone(), OpenOptions::default()).unwrap();
        let mut h = History::default();
        let id = doc.id();
        let version = doc.version();
        h.overwrite(&mut doc, id, version, 0, 0x55, 0).unwrap();
        let version = doc.version();
        h.undo(&mut doc, id, version).unwrap();
        let old = h.summary(id);
        let version = doc.version();
        let mut failures = 0;
        for n in 0..64 {
            FAIL_ALLOC.with(|f| f.set(Some(n)));
            let result = doc.edit_snapshot().unwrap().plan_replace(
                doc.bounds(),
                "AA",
                "BB",
                ReplaceRequest::All,
                &mut NoControl,
            );
            FAIL_ALLOC.with(|f| f.set(None));
            match result {
                Err(
                    ReplaceFailure::Find(Error::Allocation { .. })
                    | ReplaceFailure::Replacement(Error::Allocation { .. })
                    | ReplaceFailure::Edit(Error::Allocation { .. }),
                ) => failures += 1,
                Ok(ReplaceOutcome::Ready(_)) => break,
                _ => panic!("unexpected result at allocation ordinal {n}"),
            }
            assert_eq!(h.summary(id), old);
            assert_eq!(bytes(&mut doc), [0xaa; 4]);
            assert_eq!(doc.version(), version);
            assert!(!doc.modified());
            assert_eq!(std::fs::read(&path).unwrap(), [0xaa; 4]);
        }
        assert!((8..64).contains(&failures), "{failures}");
        eprintln!("{failures} allocation points rejected before first success");
        struct Cancel;
        impl Control for Cancel {
            fn cancelled(&mut self) -> bool {
                true
            }
        }
        assert!(matches!(
            doc.edit_snapshot().unwrap().plan_replace(
                doc.bounds(),
                "AA",
                "BB",
                ReplaceRequest::All,
                &mut Cancel
            ),
            Err(ReplaceFailure::Find(Error::Cancelled))
        ));
        assert_eq!(h.summary(id), old);
        let v = doc.version();
        h.redo(&mut doc, id, v).unwrap();
        assert_eq!(bytes(&mut doc), [0x55, 0xaa, 0xaa, 0xaa]);
    }
    #[test]
    fn replace_commit_and_replay_faults_are_atomic() {
        let tmp = crate::test_support::Temp::new();
        let path = tmp.write("atomic.bin", [0xaa, 0, 0xaa]);
        let mut d = Document::open(path.clone(), OpenOptions::default()).unwrap();
        let mut h = History::default();
        let id = d.id();
        let before = d.version();
        let history = h.summary(id);
        let pending = plan(&d, "AA", "BB", ReplaceRequest::All, d.bounds())
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        // A surviving snapshot owns the original state. The commit must
        // reject it, not fall back to an untracked write.
        let snapshot = d.edit_snapshot().unwrap();
        assert!(matches!(
            h.commit_prepared(&mut d, pending),
            Err(Error::StaleEdit)
        ));
        drop(snapshot);
        assert_eq!(bytes(&mut d), [0xaa, 0, 0xaa]);
        assert_eq!(d.version(), before);
        assert!(!d.modified());
        assert_eq!(h.summary(id), history);
        let pending = plan(&d, "AA", "BB", ReplaceRequest::All, d.bounds())
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        h.fail_prepare = true;
        assert!(matches!(
            h.commit_prepared(&mut d, pending),
            Err(Error::Allocation { .. })
        ));
        h.fail_prepare = false;
        assert_eq!(h.summary(id), history);
        assert_eq!(d.version(), before);
        assert!(!d.modified());
        assert_eq!(bytes(&mut d), [0xaa, 0, 0xaa]);
        let pending = plan(&d, "AA", "BB", ReplaceRequest::All, d.bounds())
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        h.commit_prepared(&mut d, pending).unwrap();
        for redo in [false, true] {
            let history = h.summary(id);
            let version = d.version();
            let dirty = d.modified();
            let expected = bytes(&mut d);
            let mut failed = 0;
            for ordinal in 0..64 {
                FAIL_ALLOC.set(Some(ordinal));
                let result = h.prepare_move(id, redo).unwrap().prepare(
                    &d.edit_snapshot().unwrap(),
                    version,
                    &mut NoControl,
                );
                FAIL_ALLOC.set(None);
                match result {
                    Err(Error::Allocation { .. }) => failed += 1,
                    Ok(_) => break,
                    Err(e) => panic!("{e:?}"),
                }
                assert_eq!(h.summary(id), history);
                assert_eq!(bytes(&mut d), expected);
                assert_eq!(d.version(), version);
                assert_eq!(d.modified(), dirty);
            }
            assert!((1..64).contains(&failed));
            eprintln!("redo={redo} allocation points rejected: {failed}");
            let prepared = h
                .prepare_move(id, redo)
                .unwrap()
                .prepare(&d.edit_snapshot().unwrap(), version, &mut NoControl)
                .unwrap();
            h.fail_prepare = true;
            assert!(matches!(
                h.commit_prepared(&mut d, prepared),
                Err(Error::Allocation { .. })
            ));
            h.fail_prepare = false;
            assert_eq!(h.summary(id), history);
            assert_eq!(bytes(&mut d), expected);
            assert_eq!(d.version(), version);
            assert_eq!(d.modified(), dirty);
            if redo {
                h.redo(&mut d, id, version).unwrap();
            } else {
                h.undo(&mut d, id, version).unwrap();
            }
            assert_eq!(
                bytes(&mut d),
                if redo {
                    [0xbb, 0, 0xbb]
                } else {
                    [0xaa, 0, 0xaa]
                }
            );
            assert_eq!(d.modified(), redo);
            assert_eq!(std::fs::read(&path).unwrap(), [0xaa, 0, 0xaa]);
        }
    }
    #[test]
    fn replace_history_limit_and_adjacent_typing() {
        let mut d = Document::new_bin(4, &[0xaa]).unwrap();
        let mut h = History::default();
        let id = d.id();
        let before = d.version();
        let pending = plan(&d, "AA", "BB", ReplaceRequest::All, d.bounds())
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        h.next_cost = Some(HISTORY_BYTES + 1);
        assert!(matches!(
            h.commit_prepared(&mut d, pending),
            Err(Error::ResourceLimit { .. })
        ));
        assert_eq!(d.version(), before);
        assert_eq!(bytes(&mut d), [0xaa; 4]);
        assert_eq!(h.summary(id).steps, 0);
        h.next_cost = Some(HISTORY_BYTES);
        let pending = plan(&d, "AA", "BB", ReplaceRequest::All, d.bounds())
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        h.commit_prepared(&mut d, pending).unwrap();
        assert_eq!(h.summary(id).bytes, HISTORY_BYTES);
        h.undo(&mut d, id, before + 1).unwrap();
        assert_eq!(bytes(&mut d), [0xaa; 4]);
        h.redo(&mut d, id, before + 2).unwrap();
        assert_eq!(bytes(&mut d), [0xbb; 4]);
        h.next_cost = None;
        h.overwrite(&mut d, id, before + 3, 0, 0x11, 1).unwrap();
        let pending = plan(
            &d,
            "BB",
            "AA",
            ReplaceRequest::Current(ByteRange::new(1, 2).unwrap()),
            d.bounds(),
        )
        .confirm(None, &mut NoControl)
        .unwrap()
        .with_typing_time(2);
        h.commit_prepared(&mut d, pending).unwrap();
        h.overwrite(&mut d, id, before + 5, 2, 0x22, 3).unwrap();
        assert_eq!(h.summary(id).steps, 3);
        for _ in 0..3 {
            let v = d.version();
            h.undo(&mut d, id, v).unwrap();
        }
        assert_eq!(bytes(&mut d), [0xbb; 4]);
    }
    #[test]
    fn replace_sparse_allocations_and_both_replay_directions() {
        use crate::test_support::{Temp, hex_record};
        let tmp = Temp::new();
        let text = format!(
            "{}{}{}",
            hex_record(0x10, 0, &[0xaa, 0xaa]),
            hex_record(0x15, 0, &[0xaa]),
            hex_record(0, 1, &[])
        );
        let path = tmp.write("fault.hex", text.clone());
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        let id = d.id();
        let bounds = d.bounds();
        let sparse_bytes = |d: &Document| [0x10, 0x11, 0x15].map(|a| d.editable_byte(a).unwrap());
        let mut failures = 0;
        for n in 0..75 {
            FAIL_ALLOC.set(Some(n));
            let r = d.edit_snapshot().unwrap().plan_replace(
                bounds,
                "AA",
                "BB",
                ReplaceRequest::All,
                &mut NoControl,
            );
            FAIL_ALLOC.set(None);
            match r {
                Err(
                    ReplaceFailure::Find(Error::Allocation { .. })
                    | ReplaceFailure::Replacement(Error::Allocation { .. })
                    | ReplaceFailure::Edit(Error::Allocation { .. }),
                ) => failures += 1,
                Ok(ReplaceOutcome::Ready(_)) => break,
                _ => panic!("unexpected sparse fault ordinal {n}"),
            }
            assert_eq!(sparse_bytes(&d), [0xaa; 3]);
            assert_eq!(d.bounds(), bounds);
            assert_eq!(d.defined_bytes(), 3);
            assert_eq!(d.version(), 0);
            assert!(!d.modified());
            assert_eq!(h.summary(id).steps, 0);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
        assert!((1..75).contains(&failures));
        eprintln!("sparse preparation allocation failures={failures}");
        let prepared = plan(&d, "AA", "BB", ReplaceRequest::All, bounds)
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        h.fail_prepare = true;
        assert!(matches!(
            h.commit_prepared(&mut d, prepared),
            Err(Error::Allocation { .. })
        ));
        h.fail_prepare = false;
        assert_eq!(d.version(), 0);
        assert_eq!(h.summary(id).steps, 0);
        let prepared = plan(&d, "AA", "BB", ReplaceRequest::All, bounds)
            .confirm(Some(0), &mut NoControl)
            .unwrap();
        h.commit_prepared(&mut d, prepared).unwrap();
        for redo in [false, true] {
            let v = d.version();
            let old = h.summary(id);
            let prior = sparse_bytes(&d);
            let mut failures = 0;
            for n in 0..75 {
                FAIL_ALLOC.set(Some(n));
                let r = h.prepare_move(id, redo).unwrap().prepare(
                    &d.edit_snapshot().unwrap(),
                    v,
                    &mut NoControl,
                );
                FAIL_ALLOC.set(None);
                match r {
                    Err(Error::Allocation { .. }) => failures += 1,
                    Ok(_) => break,
                    Err(e) => panic!("{e:?}"),
                }
                assert_eq!(sparse_bytes(&d), prior);
                assert_eq!(d.version(), v);
                assert_eq!(h.summary(id), old);
                assert_eq!(d.modified(), !redo);
                assert_eq!(d.bounds(), bounds);
                assert_eq!(d.defined_bytes(), 3);
                assert!(d.editable_byte(0x13).is_none());
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            }
            assert!((1..75).contains(&failures));
            eprintln!("sparse replay redo={redo} failures={failures}");
            let r = h
                .prepare_move(id, redo)
                .unwrap()
                .prepare(&d.edit_snapshot().unwrap(), v, &mut NoControl)
                .unwrap();
            h.fail_prepare = true;
            assert!(matches!(
                h.commit_prepared(&mut d, r),
                Err(Error::Allocation { .. })
            ));
            h.fail_prepare = false;
            assert_eq!(h.summary(id), old);
            assert_eq!(sparse_bytes(&d), prior);
            assert_eq!(d.version(), v);
            if redo {
                h.redo(&mut d, id, v).unwrap();
            } else {
                h.undo(&mut d, id, v).unwrap();
            }
            assert_eq!(sparse_bytes(&d), [if redo { 0xbb } else { 0xaa }; 3]);
            assert_eq!(d.modified(), redo);
            assert!(d.editable_byte(0x13).is_none());
            assert_eq!(d.defined_bytes(), 3);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[test]
    fn replace_whitespace_and_inclusive_scope_boundaries() {
        let mut d = Document::new_bin(303, &[0xaa]).unwrap();
        let mut h = History::default();
        for invalid in [
            ByteRange { start: 4, end: 3 },
            ByteRange::new(0, 304).unwrap(),
        ] {
            assert!(matches!(
                d.edit_snapshot().unwrap().plan_replace(
                    invalid,
                    "AA",
                    "BB",
                    ReplaceRequest::All,
                    &mut NoControl
                ),
                Err(ReplaceFailure::Edit(_))
            ));
        }
        // Exercise the same decoder limit predicate on a small synthetic limit,
        // rather than allocate a 512 MiB string simply to cross the limit.
        assert!(matches!(
            parse_bytes("AA BB CC", 2, &mut NoControl),
            Err(Error::ResourceLimit {
                requested: 3,
                limit: 2
            })
        ));
        let p = plan(
            &d,
            "AA	AA
AA",
            "11
22	33",
            ReplaceRequest::All,
            ByteRange::new(1, 303).unwrap(),
        );
        assert_eq!(
            (p.preview().hits, p.preview().scope, p.preview().span),
            (
                100,
                ByteRange::new(1, 303).unwrap(),
                ByteRange::new(1, 301).unwrap()
            )
        );
        h.commit_prepared(&mut d, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        let expected = (0..303)
            .map(|i| {
                if (1..301).contains(&i) {
                    [0x11, 0x22, 0x33][(i - 1) % 3]
                } else {
                    0xaa
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(bytes(&mut d), expected);
    }
    #[test]
    fn replace_cross_chunk_and_original_snapshot_only() {
        use crate::test_support::Temp;
        let tmp = Temp::new();
        for start in [CHUNK - 2, CHUNK - 1] {
            let mut src = vec![0; CHUNK + 3];
            src[start..start + 3].copy_from_slice(&[0xaa, 0x55, 0xaa]);
            let path = tmp.write("cross.bin", &src);
            let mut doc = Document::open(path, OpenOptions::default()).unwrap();
            let p = plan(
                &doc,
                "AA 55 AA",
                "10 20 30",
                ReplaceRequest::All,
                doc.bounds(),
            );
            assert_eq!(p.preview().hits, 1);
            assert_eq!(p.preview().first.start(), start as u64);
            let mut h = History::default();
            h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
                .unwrap();
            src[start..start + 3].copy_from_slice(&[0x10, 0x20, 0x30]);
            assert_eq!(bytes(&mut doc), src);
        }
        let path = tmp.write("newly-generated.bin", [0xaa, 0xbb, 0xbb]);
        let mut doc = Document::open(path, OpenOptions::default()).unwrap();
        let p = plan(&doc, "AA BB", "11 AA", ReplaceRequest::All, doc.bounds());
        assert_eq!(p.preview().hits, 1);
        let mut h = History::default();
        h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        assert_eq!(bytes(&mut doc), [0x11, 0xaa, 0xbb]);
    }
    #[test]
    fn replace_dirty_returns_to_disk_baseline_and_permissions() {
        use crate::test_support::Temp;
        let tmp = Temp::new();
        let path = tmp.write("dirty.bin", [0x10, 0x20]);
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        let mut h = History::default();
        let id = doc.id();
        let v = doc.version();
        h.overwrite(&mut doc, id, v, 0, 0xaa, 0).unwrap();
        assert!(doc.modified());
        let p = plan(&doc, "AA", "10", ReplaceRequest::All, doc.bounds());
        h.commit_prepared(&mut doc, p.confirm(Some(0), &mut NoControl).unwrap())
            .unwrap();
        assert!(!doc.modified());
        let v = doc.version();
        h.undo(&mut doc, id, v).unwrap();
        assert!(doc.modified());
        let v = doc.version();
        h.redo(&mut doc, id, v).unwrap();
        assert!(!doc.modified());
        assert_eq!(std::fs::read(&path).unwrap(), [0x10, 0x20]);
        let ro = Document::open(
            path,
            OpenOptions {
                read_only: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(matches!(ro.edit_snapshot(), Err(Error::EditUnavailable)));
        let mut empty = Document::open(tmp.write("empty.bin", []), OpenOptions::default()).unwrap();
        assert!(matches!(
            empty.edit_snapshot().unwrap().plan_replace(
                empty.bounds(),
                "00",
                "11",
                ReplaceRequest::All,
                &mut NoControl
            ),
            Ok(ReplaceOutcome::NoMatches)
        ));
        assert!(bytes(&mut empty).is_empty());
    }
}
