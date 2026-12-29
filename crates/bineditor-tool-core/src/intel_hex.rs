//! Strict, bounded line parser and sparse byte/provenance index. The raw
//! decoded byte arena is not duplicated to sort records or merge spans.
use crate::{
    ByteRange, Control, Error, Fragment, HexErrorKind, Stage,
    document::{Budget, check_cancel, enforce_read_limit, progress},
};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    io::{self, Read},
};

const MAX_RECORD: usize = 521;
const SORT_BATCH: usize = 4096;
const RESULT_BUDGET: usize = 32 * 1024 * 1024;
const END_ADDRESS: u64 = 1 << 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartAddress {
    Segment { cs: u16, ip: u16 },
    Linear(u32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StartRecord {
    pub line: u64,
    pub address: StartAddress,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub struct StartAddresses(Vec<StartRecord>);
impl StartAddresses {
    pub fn records(&self) -> &[StartRecord] {
        &self.0
    }
}

// Pieces refer to bytes in the single arena and retain their originating line.
// Logical segments merge adjacent pieces without moving their data.
#[derive(Clone, Copy)]
struct Piece {
    start: u32,
    len: u16,
    offset: usize,
    line: u64,
}

impl Piece {
    fn start(self) -> u64 {
        self.start.into()
    }
    fn end(self) -> u64 {
        self.start() + u64::from(self.len)
    }
    fn bytes(self, arena: &[u8], start: u64, end: u64) -> &[u8] {
        let offset = self.offset + (start - self.start()) as usize;
        &arena[offset..offset + (end - start) as usize]
    }
}

struct Segment {
    start: u64,
    end: u64,
    piece_start: usize,
    piece_end: usize,
}

pub(crate) struct Sparse {
    arena: Vec<u8>,
    pieces: Vec<Piece>,
    segments: Vec<Segment>,
    defined: u64,
    starts: StartAddresses,
}

impl Sparse {
    pub(crate) fn skip_gap(&self, range: ByteRange, reverse: bool) -> Option<ByteRange> {
        let runs = &self.segments;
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

    /// Constant-presence interval containing address, within bounds.
    pub(crate) fn coverage_at(&self, at: u64) -> (ByteRange, bool) {
        let i = self.segments.partition_point(|r| r.end <= at);
        let right = &self.segments[i];
        if right.start <= at {
            (
                ByteRange::new(right.start, right.end).expect("validated segment"),
                true,
            )
        } else {
            (
                ByteRange::new(self.segments[i - 1].end, right.start).expect("ordered segments"),
                false,
            )
        }
    }

    pub(crate) fn bounds(&self) -> ByteRange {
        ByteRange::new(
            self.segments.first().map_or(0, |s| s.start),
            self.segments.last().map_or(0, |s| s.end),
        )
        .expect("ordered segments")
    }
    pub(crate) fn defined(&self) -> u64 {
        self.defined
    }
    pub(crate) fn starts(&self) -> &StartAddresses {
        &self.starts
    }

    pub(crate) fn ranges(&self) -> impl ExactSizeIterator<Item = ByteRange> + '_ {
        self.segments
            .iter()
            .map(|s| ByteRange::new(s.start, s.end).expect("validated segment"))
    }
    pub(crate) fn chunk_at(&self, address: u64) -> Option<&[u8]> {
        let p = self
            .pieces
            .get(self.pieces.partition_point(|p| p.end() <= address))?;
        (address >= p.start()).then(|| p.bytes(&self.arena, address, p.end()))
    }
    pub(crate) fn arena_capacity(&self) -> u64 {
        self.arena.capacity() as u64
    }
    pub(crate) fn allocation_bytes(&self) -> u64 {
        (self.arena.capacity()
            + self.pieces.capacity() * std::mem::size_of::<Piece>()
            + self.segments.capacity() * std::mem::size_of::<Segment>()
            + self.starts.0.capacity() * std::mem::size_of::<StartRecord>()) as u64
    }

    pub(crate) fn count_defined(
        &self,
        range: ByteRange,
        control: &mut dyn Control,
    ) -> Result<u64, Error> {
        let first = self.segments.partition_point(|s| s.end <= range.start());
        let mut count = 0u64;
        for (i, s) in self.segments[first..].iter().enumerate() {
            if s.start >= range.end() {
                break;
            }
            if i % 256 == 0 {
                check_cancel(control)?;
            }
            count = count
                .checked_add(s.end.min(range.end()) - s.start.max(range.start()))
                .ok_or(Error::Overflow)?;
        }
        check_cancel(control)?;
        Ok(count)
    }

    pub(crate) fn read(
        &self,
        range: ByteRange,
        control: &mut dyn Control,
    ) -> Result<Vec<Fragment>, Error> {
        let mut result = Vec::new();
        if range.is_empty() {
            check_cancel(control)?;
            return Ok(result);
        }
        let mut budget = Budget::new(RESULT_BUDGET);
        let mut cursor = range.start();
        let mut defined = 0u64;
        let first = self.segments.partition_point(|s| s.end <= cursor);
        for s in &self.segments[first..] {
            if s.start >= range.end() {
                break;
            }
            check_cancel(control)?;
            let start = s.start.max(cursor);
            let end = s.end.min(range.end());
            if start > cursor {
                budget.push(
                    &mut result,
                    Fragment::Gap {
                        start: cursor,
                        len: start - cursor,
                    },
                )?;
                progress(
                    control,
                    Stage::ReadRange,
                    start - range.start(),
                    Some(range.len()),
                );
            }
            defined = defined.checked_add(end - start).ok_or(Error::Overflow)?;
            enforce_read_limit(defined)?;
            let mut bytes = Vec::new();
            budget.reserve(&mut bytes, (end - start) as usize)?;
            let pieces = &self.pieces[s.piece_start..s.piece_end];
            let first = pieces.partition_point(|p| p.end() <= start);
            for (i, p) in pieces[first..].iter().enumerate() {
                if p.start() >= end {
                    break;
                }
                if i % 256 == 0 {
                    check_cancel(control)?;
                }
                bytes.extend_from_slice(p.bytes(
                    &self.arena,
                    p.start().max(start),
                    p.end().min(end),
                ));
            }
            budget.push(&mut result, Fragment::Data { start, bytes })?;
            cursor = end;
            progress(
                control,
                Stage::ReadRange,
                cursor - range.start(),
                Some(range.len()),
            );
        }
        if cursor < range.end() {
            budget.push(
                &mut result,
                Fragment::Gap {
                    start: cursor,
                    len: range.end() - cursor,
                },
            )?;
            progress(control, Stage::ReadRange, range.len(), Some(range.len()));
        }
        check_cancel(control)?;
        Ok(result)
    }
}

struct Parser {
    arena: Vec<u8>,
    records: Vec<Piece>,
    starts: StartAddresses,
    base: u64,
    segment_mode: bool,
    eof: bool,
    budget: Budget,
}

fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn malformed(line: u64, reason: HexErrorKind) -> Error {
    Error::Hex { line, reason }
}

pub(crate) fn decode_record(line: u64, raw: &[u8], bytes: &mut [u8; 260]) -> Result<usize, Error> {
    if raw.len() > MAX_RECORD {
        return Err(malformed(line, HexErrorKind::RecordTooLong));
    }
    if raw.first() != Some(&b':') {
        return Err(malformed(line, HexErrorKind::MissingColon));
    }
    let hex = &raw[1..];
    if hex.len() < 10 || hex.len() % 2 != 0 {
        return Err(malformed(line, HexErrorKind::InvalidRecordLength));
    }

    for (out, pair) in bytes.iter_mut().zip(hex.as_chunks::<2>().0) {
        *out = digit(pair[0])
            .zip(digit(pair[1]))
            .map(|(hi, lo)| hi * 16 + lo)
            .ok_or_else(|| malformed(line, HexErrorKind::NonHexDigit))?;
    }
    let len = usize::from(bytes[0]);
    if hex.len() != 2 * (len + 5) {
        return Err(malformed(line, HexErrorKind::LengthMismatch));
    }
    if bytes[..len + 5].iter().copied().fold(0u8, u8::wrapping_add) != 0 {
        return Err(malformed(line, HexErrorKind::ChecksumMismatch));
    }
    Ok(len)
}

impl Parser {
    fn line(&mut self, line: u64, raw: &[u8]) -> Result<(), Error> {
        if raw.is_empty() {
            return Ok(());
        }
        if self.eof {
            return Err(malformed(line, HexErrorKind::RecordAfterEof));
        }
        let mut bytes = [0; 260];
        let len = decode_record(line, raw, &mut bytes)?;
        let offset = u16::from_be_bytes([bytes[1], bytes[2]]);
        let data = &bytes[4..4 + len];
        match bytes[3] {
            0 => {
                if len == 0 {
                    return Err(malformed(line, HexErrorKind::EmptyDataRecord));
                }
                let start = self.base + u64::from(offset);
                let first_len = if self.segment_mode {
                    len.min(65536 - usize::from(offset))
                } else {
                    if start + len as u64 > END_ADDRESS {
                        return Err(malformed(line, HexErrorKind::AddressOutOfRange));
                    }
                    len
                };
                let arena_offset = self.arena.len();
                self.budget.reserve(&mut self.arena, len)?;
                self.budget.push(
                    &mut self.records,
                    Piece {
                        start: start as u32,
                        len: first_len as u16,
                        offset: arena_offset,
                        line,
                    },
                )?;
                if first_len < len {
                    self.budget.push(
                        &mut self.records,
                        Piece {
                            start: self.base as u32,
                            len: (len - first_len) as u16,
                            offset: arena_offset + first_len,
                            line,
                        },
                    )?;
                }
                self.arena.extend_from_slice(data);
            }
            1 if len == 0 && offset == 0 => self.eof = true,
            2 | 4 if len == 2 && offset == 0 => {
                let value = u64::from(u16::from_be_bytes([data[0], data[1]]));
                self.segment_mode = bytes[3] == 2;
                self.base = value << if self.segment_mode { 4 } else { 16 };
            }
            3 | 5 if len == 4 && offset == 0 => {
                let address = if bytes[3] == 3 {
                    StartAddress::Segment {
                        cs: u16::from_be_bytes([data[0], data[1]]),
                        ip: u16::from_be_bytes([data[2], data[3]]),
                    }
                } else {
                    StartAddress::Linear(u32::from_be_bytes([data[0], data[1], data[2], data[3]]))
                };
                self.budget
                    .push(&mut self.starts.0, StartRecord { line, address })?;
            }
            1..=5 => return Err(malformed(line, HexErrorKind::InvalidRecordFields)),
            _ => return Err(malformed(line, HexErrorKind::UnknownRecordType)),
        }
        Ok(())
    }

    fn organize(mut self, control: &mut dyn Control) -> Result<Sparse, Error> {
        // Normal ascending data needs no sort. Disordered records are sorted in
        // bounded batches, with cancellable k-way merge rather than one long sort.
        let records_total = self.records.len() as u64;
        progress(control, Stage::OrganizeHex, 0, Some(records_total));
        check_cancel(control)?;
        let mut ordered = true;
        let mut disjoint = true;
        for chunk in self.records.windows(2).enumerate() {
            if chunk.0 % SORT_BATCH == 0 {
                check_cancel(control)?;
            }
            disjoint &= chunk.1[0].end() <= chunk.1[1].start();
            if chunk.1[0].start > chunk.1[1].start {
                ordered = false;
                break;
            }
        }
        // Ascending, non-overlapping pieces already are the final index.
        // Transfer ownership rather than charging a second full-sized index.
        if ordered && disjoint {
            let pieces = std::mem::take(&mut self.records);
            let mut segments: Vec<Segment> = Vec::new();
            let mut defined = 0;
            for (i, piece) in pieces.iter().enumerate() {
                if i % SORT_BATCH == 0 {
                    check_cancel(control)?;
                    progress(control, Stage::OrganizeHex, i as u64, Some(records_total));
                    check_cancel(control)?;
                }
                if let Some(last) = segments.last_mut().filter(|s| s.end == piece.start()) {
                    last.end = piece.end();
                    last.piece_end = i + 1;
                } else {
                    self.budget.push(
                        &mut segments,
                        Segment {
                            start: piece.start(),
                            end: piece.end(),
                            piece_start: i,
                            piece_end: i + 1,
                        },
                    )?;
                }
                defined += u64::from(piece.len);
            }
            progress(
                control,
                Stage::OrganizeHex,
                records_total,
                Some(records_total),
            );
            check_cancel(control)?;
            return Ok(Sparse {
                arena: self.arena,
                pieces,
                segments,
                defined,
                starts: self.starts,
            });
        }
        let mut heap = BinaryHeap::new();
        if !ordered {
            let mut heads = Vec::new();
            self.budget
                .reserve(&mut heads, self.records.len().div_ceil(SORT_BATCH))?;
            for (i, chunk) in self.records.chunks_mut(SORT_BATCH).enumerate() {
                check_cancel(control)?;
                chunk.sort_unstable_by_key(|p| (p.start, p.line));
                heads.push(Reverse((chunk[0].start, chunk[0].line, i * SORT_BATCH)));
            }
            heap = BinaryHeap::from(heads);
        }
        let mut next_index = 0usize;
        let mut active: Vec<Piece> = Vec::new();
        let mut pieces: Vec<Piece> = Vec::new();
        let mut segments: Vec<Segment> = Vec::new();
        let mut cursor = 0u64;
        let mut defined = 0u64;
        let mut processed = 0u64;
        let peek = |heap: &BinaryHeap<Reverse<(u32, u64, usize)>>, index: usize| -> Option<Piece> {
            if ordered {
                self.records.get(index).copied()
            } else {
                heap.peek().map(|x| self.records[(x.0).2])
            }
        };
        loop {
            check_cancel(control)?;
            active.retain(|p| p.end() > cursor);
            if active.is_empty() {
                match peek(&heap, next_index) {
                    Some(next) => cursor = next.start(),
                    None => break,
                }
            }
            while let Some(next) = peek(&heap, next_index).filter(|p| p.start() <= cursor) {
                self.budget.push(&mut active, next)?;
                if ordered {
                    next_index += 1;
                } else {
                    let i = heap.pop().expect("peeked").0.2;
                    let j = i + 1;
                    if j < self.records.len() && j % SORT_BATCH != 0 {
                        let p = self.records[j];
                        heap.push(Reverse((p.start, p.line, j)));
                    }
                }
                processed += 1;
                if processed.is_multiple_of(SORT_BATCH as u64) {
                    progress(control, Stage::OrganizeHex, processed, Some(records_total));
                    check_cancel(control)?;
                }
            }
            // All active pieces cover cursor. The next start/end is a boundary
            // where the set can change. Compare against the earliest source
            // line across the entire overlap; retain that provenance.
            let mut first = active[0];
            let mut end = first.end();
            for (i, p) in active.iter().enumerate() {
                if i % SORT_BATCH == 0 {
                    check_cancel(control)?;
                }
                if p.line < first.line {
                    first = *p;
                }
                end = end.min(p.end());
            }
            if let Some(next) = peek(&heap, next_index) {
                end = end.min(next.start());
            }
            let expected = first.bytes(&self.arena, cursor, end);
            let mut conflict = None;
            for (i, p) in active.iter().enumerate() {
                if i % SORT_BATCH == 0 {
                    check_cancel(control)?;
                }
                if p.line == first.line {
                    continue;
                }
                if let Some(n) = expected
                    .iter()
                    .zip(p.bytes(&self.arena, cursor, end))
                    .position(|(a, b)| a != b)
                {
                    let candidate = (cursor + n as u64, p.line);
                    if conflict.is_none_or(|prior| candidate < prior) {
                        conflict = Some(candidate);
                    }
                }
            }
            if let Some((address, second_line)) = conflict {
                return Err(Error::Conflict {
                    address,
                    first_line: first.line,
                    second_line,
                });
            }
            let piece = Piece {
                start: cursor as u32,
                len: (end - cursor) as u16,
                offset: first.offset + (cursor - first.start()) as usize,
                line: first.line,
            };
            self.budget.push(&mut pieces, piece)?;
            if let Some(last) = segments.last_mut().filter(|s| s.end == cursor) {
                last.end = end;
                last.piece_end = pieces.len();
            } else {
                self.budget.push(
                    &mut segments,
                    Segment {
                        start: cursor,
                        end,
                        piece_start: pieces.len() - 1,
                        piece_end: pieces.len(),
                    },
                )?;
            }
            defined += end - cursor;
            cursor = end;
        }
        progress(
            control,
            Stage::OrganizeHex,
            records_total,
            Some(records_total),
        );
        check_cancel(control)?;
        Ok(Sparse {
            arena: self.arena,
            pieces,
            segments,
            defined,
            starts: self.starts,
        })
    }
}

pub(crate) fn parse(
    reader: &mut impl Read,
    length: u64,
    limit: usize,
    control: &mut dyn Control,
) -> Result<(Sparse, [u8; 32]), Error> {
    let mut parser = Parser {
        arena: Vec::new(),
        records: Vec::new(),
        starts: StartAddresses::default(),
        base: 0,
        segment_mode: false,
        eof: false,
        budget: Budget::new(limit),
    };
    let mut input = [0u8; 64 * 1024];
    let mut record = [0u8; MAX_RECORD + 1];
    let mut used = 0;
    let mut line = 1u64;
    let mut done = 0u64;
    let mut hash = Sha256::new();
    progress(control, Stage::ReadSource, 0, Some(length));
    loop {
        check_cancel(control)?;
        let n = match reader.read(&mut input) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::io("read Intel HEX", e)),
        };
        done = done.checked_add(n as u64).ok_or(Error::Overflow)?;
        if done > length {
            return Err(Error::SourceChanged);
        }
        hash.update(&input[..n]);
        for &b in &input[..n] {
            if b == b'\n' {
                let end = used - usize::from(used > 0 && record[used - 1] == b'\r');
                parser.line(line, &record[..end])?;
                used = 0;
                line = line.checked_add(1).ok_or(Error::Overflow)?;
                if line % 256 == 0 {
                    check_cancel(control)?;
                }
            } else {
                if used == record.len() {
                    return Err(malformed(line, HexErrorKind::RecordTooLong));
                }
                record[used] = b;
                used += 1;
            }
        }
        progress(control, Stage::ReadSource, done, Some(length));
    }
    if done != length {
        return Err(Error::IncompleteRead {
            expected: length,
            actual: done,
        });
    }
    if used != 0 {
        parser.line(line, &record[..used])?;
    }
    if !parser.eof {
        return Err(malformed(line, HexErrorKind::MissingEof));
    }
    let sparse = parser.organize(control)?;
    Ok((sparse, hash.finalize().into()))
}

// Repack the current defined runs without materializing gaps or re-reading output.
// Saved pieces have no input-line provenance.
impl Sparse {
    pub(crate) fn saved<'a>(
        bounds: ByteRange,
        defined: u64,
        starts: &StartAddresses,
        chunk: impl Fn(u64) -> (Option<&'a [u8]>, usize),
        control: &mut dyn Control,
    ) -> Result<Self, Error> {
        let mut budget = Budget::new(crate::document::HEX_WORK_BUDGET);
        let mut out = Self {
            arena: vec![],
            pieces: vec![],
            segments: vec![],
            defined,
            starts: StartAddresses::default(),
        };
        budget.reserve(&mut out.starts.0, starts.records().len())?;
        out.starts.0.extend_from_slice(starts.records());
        budget.reserve(&mut out.arena, defined as usize)?;
        let mut a = bounds.start();
        while a < bounds.end() {
            check_cancel(control)?;
            let (data, n) = chunk(a);
            if let Some(bytes) = data {
                let n = n.min(u16::MAX as usize);
                let end = a + n as u64;
                let i = out.pieces.len();
                budget.reserve(&mut out.pieces, 1)?;
                out.pieces.push(Piece {
                    start: a as u32,
                    len: n as u16,
                    offset: out.arena.len(),
                    line: 0,
                });
                out.arena.extend_from_slice(&bytes[..n]);
                if let Some(last) = out.segments.last_mut().filter(|s| s.end == a) {
                    last.end = end;
                    last.piece_end = i + 1;
                } else {
                    budget.reserve(&mut out.segments, 1)?;
                    out.segments.push(Segment {
                        start: a,
                        end,
                        piece_start: i,
                        piece_end: i + 1,
                    });
                }
                a = end;
            } else {
                a += n as u64;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoControl;
    #[test] // 20, 25, 28, 29
    fn bounded_hex_short_reads_budget_and_cancel() {
        struct R<'a> {
            left: &'a [u8],
            calls: u64,
            fail: bool,
        }
        impl Read for R<'_> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                self.calls += 1;
                if self.fail && self.calls > 5 {
                    return Err(io::Error::other("injected HEX failure"));
                }
                if self.calls % 3 == 0 {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let n = self.left.len().min(out.len()).min(2);
                out[..n].copy_from_slice(&self.left[..n]);
                self.left = &self.left[n..];
                Ok(n)
            }
        }
        let bytes = b":01100000AA45\r\n:01100300BB31\n:00000001FF";
        let r = || R {
            left: bytes,
            calls: 0,
            fail: false,
        };
        let (s, digest) = parse(&mut r(), bytes.len() as u64, 4096, &mut NoControl).unwrap();
        assert_eq!(s.defined(), 2);
        assert_eq!(digest, <[u8; 32]>::from(Sha256::digest(bytes)));
        assert!(matches!(
            parse(&mut r(), bytes.len() as u64 + 1, 4096, &mut NoControl),
            Err(Error::IncompleteRead { .. })
        ));
        let mut failing = r();
        failing.fail = true;
        assert!(matches!(
            parse(&mut failing, bytes.len() as u64, 4096, &mut NoControl),
            Err(Error::Io { .. })
        ));
        assert!(matches!(
            parse(&mut r(), bytes.len() as u64, 16, &mut NoControl),
            Err(Error::ResourceLimit { .. })
        ));
        // Budget small enough to hold raw data+records but not segment index.
        let mut fragmented = String::new();
        for i in 0u16..64 {
            let offset = i * 2;
            let sum = 1u8
                .wrapping_add((offset >> 8) as u8)
                .wrapping_add(offset as u8)
                .wrapping_add(0xaa);
            use std::fmt::Write;
            writeln!(fragmented, ":01{offset:04X}00AA{:02X}", sum.wrapping_neg()).unwrap();
        }
        fragmented.push_str(":00000001FF");
        assert!(matches!(
            parse(
                &mut fragmented.as_bytes(),
                fragmented.len() as u64,
                3000,
                &mut NoControl
            ),
            Err(Error::ResourceLimit { .. })
        ));
        assert_eq!(
            parse(
                &mut fragmented.as_bytes(),
                fragmented.len() as u64,
                32768,
                &mut NoControl
            )
            .unwrap()
            .0
            .defined(),
            64
        );
    }
    #[test]
    fn split_records_preserve_errors_and_cancel_both_organize_paths() {
        use crate::Progress;
        use crate::test_support::hex_record;
        let text = ":020000021000EC\n:02FFFF001122CD\n:00000001FF\n";
        let limit = 2 + std::mem::size_of::<Piece>();
        assert!(matches!(
            parse(
                &mut text.as_bytes(),
                text.len() as u64,
                limit,
                &mut NoControl
            ),
            Err(Error::ResourceLimit { .. })
        ));
        let wrong = text.replace("1122CD", "1122CE");
        assert!(matches!(
            parse(&mut wrong.as_bytes(), wrong.len() as u64, 1, &mut NoControl),
            Err(Error::Hex {
                line: 2,
                reason: HexErrorKind::ChecksumMismatch
            })
        ));
        assert_eq!(
            parse(
                &mut text.as_bytes(),
                text.len() as u64,
                4096,
                &mut NoControl
            )
            .unwrap()
            .0
            .defined(),
            2
        );
        struct CancelAt {
            stage: Stage,
            threshold: u64,
            seen: u64,
            cancelled: bool,
        }
        impl Control for CancelAt {
            fn progress(&mut self, p: Progress) {
                if p.stage == self.stage {
                    assert!(self.seen <= p.processed);
                    if let Some(total) = p.total {
                        assert!(p.processed <= total);
                    }
                    self.seen = p.processed;
                    self.cancelled = p.processed >= self.threshold;
                }
            }
            fn cancelled(&mut self) -> bool {
                self.cancelled
            }
        }
        for reverse in [false, true] {
            let mut text = String::new();
            for i in 0..(SORT_BATCH * 2 + 1) {
                let offset = if reverse { SORT_BATCH * 2 - i } else { i };
                text.push_str(&hex_record(offset as u16, 0, &[offset as u8]));
            }
            text.push_str(&hex_record(0, 1, &[]));
            for (stage, threshold) in [
                (Stage::ReadSource, 1),
                (Stage::OrganizeHex, SORT_BATCH as u64),
                (Stage::OrganizeHex, (SORT_BATCH * 2 + 1) as u64),
            ] {
                let mut ctl = CancelAt {
                    stage,
                    threshold,
                    seen: 0,
                    cancelled: false,
                };
                assert!(matches!(
                    parse(
                        &mut text.as_bytes(),
                        text.len() as u64,
                        4 * 1024 * 1024,
                        &mut ctl
                    ),
                    Err(Error::Cancelled)
                ));
                assert!(ctl.seen >= threshold);
            }
            let sparse = parse(
                &mut text.as_bytes(),
                text.len() as u64,
                4 * 1024 * 1024,
                &mut NoControl,
            )
            .unwrap()
            .0;
            assert_eq!(sparse.defined(), (SORT_BATCH * 2 + 1) as u64);
        }
    }
}
