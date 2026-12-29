use super::*;
use io::ErrorKind;

pub(super) struct Encoder<'a> {
    to: &'a mut dyn Write,
    hex: bool,
    bank: u16,
    records: u64,
    extensions: u64,
}
impl<'a> Encoder<'a> {
    pub(super) fn new(to: &'a mut dyn Write, t: Target) -> Self {
        Self {
            to,
            hex: matches!(t, Target::IntelHex(_)),
            bank: 0,
            records: 0,
            extensions: 0,
        }
    }
    fn send(&mut self, mut bytes: &[u8], w: &mut Work<'_>) -> Outcome<()> {
        while !bytes.is_empty() {
            w.poll()?;
            match self.to.write(bytes) {
                Ok(0) => {
                    return Err(Error::io("write candidate", ErrorKind::WriteZero.into()).into());
                }
                Ok(n) if n <= bytes.len() => {
                    w.advance(n)?;
                    bytes = &bytes[n..]
                }
                Ok(_) => return Err(Problem::InvalidEncoding),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::io("write candidate", e).into()),
            }
        }
        Ok(())
    }
    fn record(&mut self, offset: u16, kind: u8, data: &[u8], w: &mut Work<'_>) -> Outcome<()> {
        const DIGITS: &[u8] = b"0123456789ABCDEF";
        let [hi, lo] = offset.to_be_bytes();
        let head = [
            u8::try_from(data.len()).map_err(|_| Error::Overflow)?,
            hi,
            lo,
            kind,
        ];
        let sum = head.iter().chain(data).copied().fold(0u8, u8::wrapping_add);
        let mut line = [b'\n'; 44];
        line[0] = b':';
        let mut pos = 1;
        for b in head
            .into_iter()
            .chain(data.iter().copied())
            .chain([sum.wrapping_neg()])
        {
            line[pos] = DIGITS[usize::from(b >> 4)];
            line[pos + 1] = DIGITS[usize::from(b & 15)];
            pos += 2;
        }
        // Check the encoded fields and checksum before offering any part of the line.
        let mut decoded = [0; 260];
        let len = intel_hex::decode_record(1, &line[..pos], &mut decoded)?;
        if decoded[..4] != head || decoded[4..4 + len] != *data {
            return Err(Problem::InvalidEncoding);
        }
        self.send(&line[..=pos], w)
    }
}
impl Stream for Encoder<'_> {
    fn data(&mut self, mut addr: u64, bytes: &[u8], w: &mut Work<'_>) -> Outcome<()> {
        if !self.hex {
            return self.send(bytes, w);
        }
        let bank = u16::try_from(addr >> 16).map_err(|_| Error::Overflow)?;
        if self.bank != bank {
            self.record(0, 4, &bank.to_be_bytes(), w)?;
            self.bank = bank;
            self.extensions = add(self.extensions, 1)?;
        }
        for part in bytes.chunks(16) {
            self.record((addr & 65535) as u16, 0, part, w)?;
            addr = add(addr, part.len() as u64)?;
            self.records = add(self.records, 1)?;
        }
        Ok(())
    }
    fn finish(&mut self, p: &Preview, starts: &[StartRecord], w: &mut Work<'_>) -> Outcome<()> {
        if self.records != p.data_records
            || self.extensions != p.extensions
            || starts.len() as u64 != p.preserved_starts
        {
            return Err(Problem::InvalidEncoding);
        }
        if self.hex {
            for s in starts {
                match s.address {
                    StartAddress::Segment { cs, ip } => self.record(
                        0,
                        3,
                        &((u32::from(cs) << 16) | u32::from(ip)).to_be_bytes(),
                        w,
                    )?,
                    StartAddress::Linear(a) => self.record(0, 5, &a.to_be_bytes(), w)?,
                }
            }
            self.record(0, 1, &[], w)?;
        }
        Ok(())
    }
}

// Pull records only as expected source bytes arrive. The two streams may
// partition consecutive data differently, including across source blocks.
pub(super) struct Verifier<'a> {
    input: &'a mut dyn Read,
    buffer: [u8; 8192],
    unread: std::ops::Range<usize>,
    hex: bool,
    line: u64,
    base: u64,
    decoded: [u8; 260],
    index: usize,
    end: usize,
    next: u64,
}
impl<'a> Verifier<'a> {
    pub(super) fn new(from: &'a mut dyn Read, t: Target) -> Self {
        Self {
            input: from,
            buffer: [0; 8192],
            unread: 0..0,
            hex: matches!(t, Target::IntelHex(_)),
            line: 0,
            base: 0,
            decoded: [0; 260],
            index: 0,
            end: 0,
            next: 0,
        }
    }
    fn available(&mut self, w: &mut Work<'_>) -> Outcome<usize> {
        loop {
            w.poll()?;
            if !self.unread.is_empty() {
                return Ok(self.unread.len());
            }
            match self.input.read(&mut self.buffer) {
                Ok(n) if n <= self.buffer.len() => {
                    self.unread = 0..n;
                    return Ok(n);
                }
                Ok(_) => return Err(Problem::InvalidEncoding),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(Error::io("read candidate", e).into()),
            }
        }
    }
    fn malformed(&self, reason: HexErrorKind) -> Problem {
        Error::Hex {
            line: self.line,
            reason,
        }
        .into()
    }
    fn record(&mut self, w: &mut Work<'_>) -> Outcome<u8> {
        self.line = add(self.line, 1)?;
        let mut raw = [0; 521];
        let mut used = 0;
        loop {
            if self.available(w)? == 0 {
                return Err(self.malformed(HexErrorKind::MissingEof));
            }
            let buf = &self.buffer[self.unread.clone()];
            let n = buf.len().min(raw.len() + 1 - used);
            let lf = buf[..n].iter().position(|b| *b == b'\n');
            let take = lf.unwrap_or(n);
            if take > raw.len() - used {
                return Err(self.malformed(HexErrorKind::RecordTooLong));
            }
            raw[used..used + take].copy_from_slice(&buf[..take]);
            used += take;
            let consumed = take + usize::from(lf.is_some());
            self.unread.start += consumed;
            // Decode before checking physical length, even on the final record.

            if lf.is_some() {
                break;
            }
        }
        let len = intel_hex::decode_record(self.line, &raw[..used], &mut self.decoded)?;
        let [_, hi, lo, kind, ..] = self.decoded;
        let offset = u16::from_be_bytes([hi, lo]);
        match (kind, len, offset) {
            (0, 0, _) => return Err(self.malformed(HexErrorKind::EmptyDataRecord)),
            (0, _, _) => {
                self.next = add(self.base, u64::from(offset))?;
                if add(self.next, len as u64)? > HEX_END {
                    return Err(self.malformed(HexErrorKind::AddressOutOfRange));
                }
                self.index = 4;
                self.end = 4 + len;
            }
            (4, 2, 0) => {
                self.base = u64::from(u16::from_be_bytes([self.decoded[4], self.decoded[5]])) << 16
            }
            (1, 0, 0) | (3 | 5, 4, 0) => (),
            (1..=5, _, _) => return Err(self.malformed(HexErrorKind::InvalidRecordFields)),
            _ => return Err(self.malformed(HexErrorKind::UnknownRecordType)),
        }
        w.advance(used + 1)?;
        Ok(kind)
    }
}
impl Stream for Verifier<'_> {
    fn data(&mut self, mut addr: u64, mut bytes: &[u8], w: &mut Work<'_>) -> Outcome<()> {
        while !bytes.is_empty() {
            let candidate = if self.hex {
                while self.index == self.end {
                    match self.record(w)? {
                        4 => continue,
                        0 => break,
                        _ => return Err(Problem::Mismatch { position: addr }),
                    }
                }
                if self.next != addr {
                    return Err(Problem::Mismatch { position: addr });
                }
                &self.decoded[self.index..self.end]
            } else {
                if self.available(w)? == 0 {
                    return Err(Problem::Length {
                        expected: w.state.total,
                        actual: w.state.done,
                    });
                }
                &self.buffer[self.unread.clone()]
            };
            if let Some(i) = bytes.iter().zip(candidate).position(|(a, b)| a != b) {
                return Err(Problem::Mismatch {
                    position: add(addr, i as u64)?,
                });
            }
            let n = bytes.len().min(candidate.len());
            addr = add(addr, n as u64)?;
            bytes = &bytes[n..];
            if self.hex {
                self.index += n;
                self.next = addr
            } else {
                self.unread.start += n;
                w.advance(n)?
            }
        }
        Ok(())
    }
    fn finish(&mut self, _: &Preview, starts: &[StartRecord], w: &mut Work<'_>) -> Outcome<()> {
        if self.hex {
            if self.index != self.end {
                return Err(Problem::Mismatch {
                    position: self.next,
                });
            }
            for s in starts {
                let kind = self.record(w)?;
                let [a, b, c, d] = self.decoded[4..8] else {
                    unreachable!()
                };
                let actual = match kind {
                    3 => StartAddress::Segment {
                        cs: u16::from_be_bytes([a, b]),
                        ip: u16::from_be_bytes([c, d]),
                    },
                    5 => StartAddress::Linear(u32::from_be_bytes([a, b, c, d])),
                    _ => {
                        return Err(Problem::Mismatch {
                            position: self.line,
                        });
                    }
                };
                if actual != s.address {
                    return Err(Problem::Mismatch {
                        position: self.line,
                    });
                }
            }
            if self.record(w)? != 1 {
                return Err(self.malformed(HexErrorKind::MissingEof));
            }
        }
        if self.available(w)? != 0 {
            if self.hex {
                return Err(self.malformed(HexErrorKind::RecordAfterEof));
            }
            return Err(Problem::Length {
                expected: w.state.total,
                actual: add(w.state.done, 1)?,
            });
        }
        Ok(())
    }
}
