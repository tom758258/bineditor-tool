//! Core history for equal-length memory BIN changes. No source I/O.
use super::*;
use std::mem::size_of;

pub const HISTORY_STEPS: usize = 200;
pub const HISTORY_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditResult {
    pub range: ByteRange,
    pub version: u64,
    pub changed: bool,
    pub evicted: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HistorySummary {
    pub undo: usize,
    pub redo: usize,
    pub steps: usize,
    pub bytes: u64,
    pub next_undo: Option<ByteRange>,
    pub next_redo: Option<ByteRange>,
}

struct Entry {
    id: u64,
    start: u64,
    exchange: Vec<u8>,
    redo: bool,
    sequence: u64,
    #[cfg(test)]
    cost_override: Option<u64>,
}
impl Entry {
    fn range(&self) -> ByteRange {
        ByteRange::from_len(self.start, self.exchange.len() as u64).expect("validated history")
    }
    fn cost(&self) -> u64 {
        #[cfg(test)]
        if let Some(cost) = self.cost_override {
            return cost;
        }
        // Each occupied fixed slot owns one record, including range, index
        // and stack order, plus the actual capacity of its exchange buffer.
        size_of::<Option<Entry>>() as u64 + self.exchange.capacity() as u64
    }
}

pub struct History {
    slots: [Option<Entry>; HISTORY_STEPS],
    sequence: u64,
    group: Option<(u64, u64, u64)>, // document, sequence, last completion ms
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
        s.next_undo = self
            .latest(id, false)
            .and_then(|i| self.slots[i].as_ref().map(Entry::range));
        s.next_redo = self
            .latest(id, true)
            .and_then(|i| self.slots[i].as_ref().map(Entry::range));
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

    // Allocate all potentially new dirty entries before manipulating document
    // data. The retained value is the open-time byte, not an undo snapshot.
    fn reserve_dirty(doc: &mut Document, range: ByteRange) -> Result<(), Error> {
        let additional = (range.start()..range.end())
            .filter(|address| !doc.original.contains_key(address))
            .count();
        if additional > 0 {
            doc.original
                .try_reserve(additional)
                .map_err(|_| Error::Allocation {
                    requested: range.len(),
                })?;
        }
        Ok(())
    }

    fn update_dirty(original: &mut HashMap<u64, u8>, address: u64, before: u8, after: u8) {
        if before == after {
            return;
        }
        if let Some(&baseline) = original.get(&address) {
            // A retained baseline never changes. Even inserting an existing
            // HashMap key may grow a full table, so do not insert it again.
            if after == baseline {
                original.remove(&address);
            }
        } else {
            // reserve_dirty has already prepared this genuinely new key.
            original.insert(address, before);
        }
    }

    /// Single-byte overwrite. The only caller-supplied time is an increasing
    /// completion clock in milliseconds; commands must break the typing group.
    pub fn overwrite(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        address: u64,
        byte: u8,
        completed_ms: u64,
    ) -> Result<EditResult, Error> {
        Self::validate(doc, id, version)?;
        let range = ByteRange::from_len(address, 1)?;
        range.within(doc.bounds)?;
        let before = doc.editable_byte(address).ok_or(Error::EditUnavailable)?;
        if before == byte {
            self.break_group();
            return Ok(EditResult {
                range,
                version,
                changed: false,
                evicted: 0,
            });
        }
        let version = version.checked_add(1).ok_or(Error::Overflow)?;
        let sequence = self.sequence.checked_add(1).ok_or(Error::Overflow)?;
        let merge = self.latest(id, false).filter(|&i| {
            let e = self.slots[i].as_ref().unwrap();
            self.group.is_some_and(|(d, s, t)| {
                d == id
                    && s == e.sequence
                    && completed_ms.checked_sub(t).is_some_and(|dt| dt <= 1000)
            }) && e.range().end() == address
        });
        let old = merge.and_then(|i| self.slots[i].as_ref());
        let len = old.map_or(1, |e| e.exchange.len() + 1);
        let overhead = size_of::<Option<Entry>>() as u64;
        if len as u64 > HISTORY_BYTES - overhead {
            return Err(Error::ResourceLimit {
                requested: len as u64 + overhead,
                limit: HISTORY_BYTES,
            });
        }
        // Preserve any reusable allocation unchanged on failure. Growth is
        // prepared separately and amortized, never copying the whole file.
        let mut prepared = None;
        let capacity = if let Some(e) = old.filter(|e| e.exchange.capacity() >= len) {
            e.exchange.capacity()
        } else {
            let desired = len
                .next_power_of_two()
                .min((HISTORY_BYTES - overhead) as usize);
            let mut exchange = Vec::new();
            exchange
                .try_reserve_exact(desired)
                .map_err(|_| Error::Allocation {
                    requested: desired as u64,
                })?;
            if let Some(e) = old {
                exchange.extend_from_slice(&e.exchange);
            }
            let capacity = exchange.capacity();
            prepared = Some(exchange);
            capacity
        };
        let cost = overhead + capacity as u64;
        #[cfg(test)]
        let cost = self.next_cost.unwrap_or(cost);
        let start = old.map_or(address, |e| e.start);
        let entry_sequence = old.map_or(sequence, |e| e.sequence);
        if cost > HISTORY_BYTES {
            return Err(Error::ResourceLimit {
                requested: cost,
                limit: HISTORY_BYTES,
            });
        }
        let mut remove = [false; HISTORY_STEPS];
        let mut steps = 1;
        let mut total = cost;
        for (i, e) in self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|e| (i, e)))
        {
            if merge == Some(i) || (e.id == id && e.redo) {
                remove[i] = true;
            } else {
                steps += 1;
                total = total.checked_add(e.cost()).ok_or(Error::Overflow)?;
            }
        }
        let mut evicted = 0;
        while steps > HISTORY_STEPS || total > HISTORY_BYTES {
            // The oldest currently stacked entry globally is necessarily the
            // farthest in its own stack. Recompute after each planned removal.
            let (i, e) = self
                .slots
                .iter()
                .enumerate()
                .filter_map(|(i, e)| (!remove[i]).then_some(e.as_ref()).flatten().map(|e| (i, e)))
                .min_by_key(|(_, e)| e.sequence)
                .ok_or(Error::Overflow)?;
            remove[i] = true;
            steps -= 1;
            total -= e.cost();
            evicted += 1;
        }
        Self::reserve_dirty(doc, range)?;
        #[cfg(test)]
        if self.fail_prepare {
            return Err(Error::Allocation { requested: cost });
        }
        // All fallible preparation finished. Fixed slots need no allocation.
        let Storage::Contiguous(data) = &mut doc.storage else {
            unreachable!()
        };
        Self::update_dirty(&mut doc.original, address, before, byte);
        data[address as usize] = byte;
        let mut exchange = if let Some(data) = prepared {
            data
        } else {
            self.slots[merge.expect("existing exchange")]
                .take()
                .unwrap()
                .exchange
        };
        exchange.push(before);
        let entry = Entry {
            id,
            start,
            exchange,
            redo: false,
            sequence: entry_sequence,
            #[cfg(test)]
            cost_override: self.next_cost,
        };
        for (i, r) in remove.into_iter().enumerate() {
            if r {
                self.slots[i] = None;
            }
        }
        *self
            .slots
            .iter_mut()
            .find(|e| e.is_none())
            .expect("planned capacity") = Some(entry);
        self.sequence = sequence;
        self.group = Some((id, entry_sequence, completed_ms));
        doc.version = version;
        Ok(EditResult {
            range,
            version,
            changed: true,
            evicted,
        })
    }

    pub fn undo(&mut self, doc: &mut Document, id: u64, version: u64) -> Result<EditResult, Error> {
        self.exchange(doc, id, version, false)
    }
    pub fn redo(&mut self, doc: &mut Document, id: u64, version: u64) -> Result<EditResult, Error> {
        self.exchange(doc, id, version, true)
    }
    fn exchange(
        &mut self,
        doc: &mut Document,
        id: u64,
        version: u64,
        redo: bool,
    ) -> Result<EditResult, Error> {
        Self::validate(doc, id, version)?;
        let i = self.latest(id, redo).ok_or(Error::NoHistory)?;
        let range = self.slots[i].as_ref().unwrap().range();
        range.within(doc.bounds)?;
        let version = version.checked_add(1).ok_or(Error::Overflow)?;
        let sequence = self.sequence.checked_add(1).ok_or(Error::Overflow)?;
        Self::reserve_dirty(doc, range)?;
        #[cfg(test)]
        if self.fail_prepare {
            return Err(Error::Allocation {
                requested: range.len(),
            });
        }
        let e = self.slots[i].as_mut().unwrap();
        let Storage::Contiguous(bytes) = &mut doc.storage else {
            unreachable!()
        };
        for (offset, value) in e.exchange.iter_mut().enumerate() {
            let address = range.start() + offset as u64;
            let cell = &mut bytes[address as usize];
            Self::update_dirty(&mut doc.original, address, *cell, *value);
            std::mem::swap(cell, value);
        }
        e.redo = !redo;
        e.sequence = sequence;
        doc.version = version;
        self.sequence = sequence;
        self.break_group();
        Ok(EditResult {
            range,
            version,
            changed: true,
            evicted: 0,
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
    fn dirty_map_full_existing_byte_never_grows_on_edit_or_history() {
        let temp = Temp::new();
        let mut d = open(&temp, "full-map.bin", &[0; 32]);
        let mut h = History::default();
        put(&mut h, &mut d, 0, 1, 0).unwrap();
        let capacity = d.original.capacity();
        assert!(capacity > 0 && capacity < 32);
        for byte in 1..capacity as u64 {
            h.break_group();
            put(&mut h, &mut d, byte, 1, byte).unwrap();
        }
        assert_eq!(d.original.len(), capacity);
        h.break_group();
        let before = h.summary(d.id());
        let version = d.version();
        h.fail_prepare = true;
        assert!(put(&mut h, &mut d, 0, 2, 100).is_err());
        h.fail_prepare = false;
        assert_eq!(d.original.capacity(), capacity);
        assert_eq!(h.summary(d.id()), before);
        assert_eq!(d.version(), version);
        assert_eq!(byte(&d, 0), 1);
        put(&mut h, &mut d, 0, 2, 100).unwrap();
        assert_eq!(d.original.capacity(), capacity);
        assert_eq!(d.original.get(&0), Some(&0));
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
            assert_eq!(d.original.capacity(), capacity);
            assert_eq!(d.original.get(&0), Some(&0));
            if !redoing {
                undo(&mut h, &mut d);
                assert_eq!(byte(&d, 0), 1);
            }
        }
        redo(&mut h, &mut d);
        assert_eq!(byte(&d, 0), 2);
        assert_eq!(d.original.capacity(), capacity);
        h.break_group();
        put(&mut h, &mut d, 0, 0, 101).unwrap();
        assert!(!d.modified_at(0));
        assert_eq!(d.original.len(), capacity - 1);
        undo(&mut h, &mut d);
        assert_eq!(d.original.get(&0), Some(&0));
        assert_eq!(byte(&d, 0), 2);
        redo(&mut h, &mut d);
        assert_eq!(byte(&d, 0), 0);
        assert!(!d.modified_at(0));
        assert_eq!(std::fs::read(d.source().path()).unwrap(), [0; 32]);
    }

    #[test]
    fn single_byte_bounds_version_permissions_and_original() {
        let temp = Temp::new();
        let path = temp.write("ten.bin", (0..10u8).collect::<Vec<_>>());
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let source = d.source().clone();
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
        assert!(d.source().same_snapshot(&source));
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
            let expected = format == Format::Binary && !read_only;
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
            .map(|e| size_of::<Option<Entry>>() as u64 + e.exchange.capacity() as u64)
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
