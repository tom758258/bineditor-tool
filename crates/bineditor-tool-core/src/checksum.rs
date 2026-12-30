use super::*;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Checksum {
    Modbus,
    #[default]
    IsoHdlc,
    Sum8,
    Sum16,
    Sum32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChecksumResult {
    pub range: ByteRange,
    pub counted: u64,
    pub skipped: u64,
    pub value: Option<u32>,
}

// Both models reflect input and output. Generate least-significant-bit-first
// tables from their normal polynomials, with no final byte swap.
const fn table(poly: u32) -> [u32; 256] {
    let mut entries = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut v = i as u32;
        let mut n = 0;
        while n < 8 {
            v = (v >> 1) ^ if v & 1 == 1 { poly } else { 0 };
            n += 1;
        }
        entries[i] = v;
        i += 1;
    }
    entries
}
const MODBUS: [u32; 256] = table(0x8005u16.reverse_bits() as u32);
const ISO: [u32; 256] = table(0x04C11DB7u32.reverse_bits());

impl Checksum {
    fn initial(self) -> u32 {
        match self {
            Self::Modbus => 0xffff,
            Self::IsoHdlc => u32::MAX,
            _ => 0,
        }
    }

    fn update(self, state: u32, bytes: &[u8]) -> u32 {
        let lookup = match self {
            Self::Modbus => &MODBUS,
            Self::IsoHdlc => &ISO,
            _ => {
                return bytes
                    .iter()
                    .fold(state, |s, &b| s.wrapping_add(u32::from(b)));
            }
        };
        bytes
            .iter()
            .fold(state, |s, &b| (s >> 8) ^ lookup[(s as u8 ^ b) as usize])
    }

    fn finish(self, state: u32) -> u32 {
        match self {
            Self::IsoHdlc => !state,
            Self::Sum8 => state & 255,
            Self::Sum16 => state & 65535,
            _ => state,
        }
    }
}

impl SearchSource {
    /// Scan a checked byte interval without touching the visible page cache.
    pub fn checksum(
        &self,
        range: ByteRange,
        method: Checksum,
        c: &mut dyn Control,
    ) -> Result<ChecksumResult, SearchFailure> {
        self.verified_scan(c, |mut file, c| {
            range.within(self.bounds)?;
            let mut state = method.initial();
            let mut counted = 0;
            let mut buffer = Vec::new();
            if file.is_some() {
                let size = range.len().min(PAGE_SIZE) as usize;
                Budget::new(RESULT_BUDGET).reserve(&mut buffer, size)?;
                buffer.resize(size, 0);
            }
            let mut at = range.start();
            while at < range.end() {
                check_cancel(c)?;
                let (span, defined) = self.coverage_at(at);
                let end = span.end().min(range.end());
                if defined {
                    let chunk = ByteRange::from_len(at, (end - at).min(PAGE_SIZE))?;
                    let read = self.read_chunk(chunk, file.as_deref_mut(), &mut buffer, c)?;
                    let bytes = match &read {
                        search::ReadChunk::Bytes { bytes, .. } => *bytes,
                        search::ReadChunk::Fragments(parts) => match parts.as_slice() {
                            [Fragment::Data { start, bytes }] if *start == at => bytes.as_slice(),
                            _ => return Err(Error::InvalidRange),
                        },
                    };
                    if bytes.len() as u64 != chunk.len() {
                        return Err(Error::InvalidRange);
                    }
                    state = method.update(state, bytes);
                    counted += chunk.len();
                    at = chunk.end();
                } else {
                    at = end;
                }
                progress(c, Stage::Checksum, at - range.start(), Some(range.len()));
            }
            Ok(ChecksumResult {
                range,
                counted,
                skipped: range.len() - counted,
                value: (counted != 0).then(|| method.finish(state)),
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Checksum::*;
    #[test]
    fn checksum_vectors_and_wrapping() {
        let digits = b"123456789";
        for (method, expected) in [
            (Modbus, 0x4b37),
            (IsoHdlc, 0xcbf43926),
            (Sum8, 0xdd),
            (Sum16, 0x1dd),
            (Sum32, 0x1dd),
        ] {
            for sizes in [&[9][..], &[1, 3, 5], &[1; 9]] {
                let mut data = digits.as_slice();
                let mut state = method.initial();
                for &n in sizes {
                    state = method.update(state, &data[..n]);
                    data = &data[n..];
                }
                assert_eq!(method.finish(state), expected);
            }
        }
        for (method, n, max) in [(Sum16, 257, 65535), (Sum32, 16843009, u32::MAX)] {
            let mut state = 0;
            for _ in 0..n / 256 {
                state = method.update(state, &[255; 256]);
            }
            state = method.update(state, &[255]);
            assert_eq!(method.finish(state), max);
            assert_eq!(method.finish(method.update(state, &[255])), 254);
        }
    }
}
