//! Content only. Preview and acceptance each capture a temporary immutable source.
//! Consume the job before editing. Plans and receipts retain no document storage.
//! Discard the entire candidate on any error, including late cancellation.
//! The caller owns flush, synchronization, reopening at byte zero and file identity.
use super::*;
use crate::{StartAddress, StartRecord};
use std::{
    fs::File,
    io::{Read, Write},
};
#[path = "output/codec.rs"]
mod codec;

const BLOCK: usize = 65536;
const HEX_END: u64 = 1 << 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// None selects FF.
    Binary(Option<u8>),
    /// None preserves absolute source byte addresses.
    IntelHex(Option<u64>),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Whole,
    Selection(ByteRange),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Export,
    Compatible,
    Rebuild { read_only: bool },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Origin {
    pub id: u64,
    pub version: u64,
    pub permission: Permission,
    pub format: Format,
}
#[derive(Debug, Clone, Copy)]
pub struct Preview {
    pub origin: Origin,
    pub scope: Scope,
    pub target: Target,
    pub effective: Option<ByteRange>,
    pub mapped: Option<ByteRange>,
    pub defined: u64,
    pub holes: u64,
    pub filled: u64,
    pub length: u64,
    pub data_records: u64,
    pub extensions: u64,
    pub preserved_starts: u64,
    pub omitted_starts: u64,
    pub confirm_unchanged_starts: bool,
    pub effect: Effect,
}
#[derive(Debug, Clone, Copy)]
pub struct Plan(Preview);
impl Plan {
    pub fn preview(&self) -> &Preview {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Preview,
    Generate,
    Verify,
}
/// Source span bytes for preview, physical candidate bytes otherwise.
#[derive(Debug, Clone, Copy)]
pub struct Status {
    pub operation: Operation,
    pub done: u64,
    pub total: u64,
}
/// Return true to cancel. Repeated values are possible during partial I/O.
pub type Cancel<'a> = dyn FnMut(Status) -> bool + 'a;
#[derive(Debug)]
pub enum Problem {
    Core(Error),
    Stale,
    Mismatch { position: u64 },
    Length { expected: u64, actual: u64 },
    InvalidEncoding,
}
impl From<Error> for Problem {
    fn from(e: Error) -> Self {
        Self::Core(e)
    }
}
#[derive(Debug)]
pub struct Failure {
    pub origin: Origin,
    pub status: Status,
    pub problem: Problem,
    /// Check even on cancellation. A failed final check makes the source untrusted.
    pub final_check: Option<Box<Error>>,
}
type Outcome<T> = Result<T, Problem>;
struct Work<'a> {
    state: Status,
    cancel: &'a mut Cancel<'a>,
}
impl Control for Work<'_> {
    fn cancelled(&mut self) -> bool {
        (self.cancel)(self.state)
    }
}
impl Work<'_> {
    fn poll(&mut self) -> Outcome<()> {
        Ok(check_cancel(self)?)
    }
    fn advance(&mut self, n: usize) -> Outcome<()> {
        let next = add(self.state.done, n as u64)?;
        if next > self.state.total {
            return Err(Problem::Length {
                expected: self.state.total,
                actual: next,
            });
        }
        self.state.done = next;
        Ok(())
    }
}
fn add(a: u64, b: u64) -> Outcome<u64> {
    a.checked_add(b).ok_or(Error::Overflow.into())
}
fn hex_size(counts: [u64; 4]) -> Outcome<u64> {
    counts
        .into_iter()
        .zip([2, 12, 16, 20])
        .try_fold(12, |sum, (n, size)| {
            add(sum, n.checked_mul(size).ok_or(Error::Overflow)?)
        })
}

pub struct Request {
    origin: Origin,
    source: SearchSource,
    range: ByteRange,
    scope: Scope,
    target: Target,
}
pub struct Job {
    request: Request,
    plan: Plan,
}
impl Document {
    pub fn output_request(&self, scope: Scope, target: Target) -> Result<Request, Error> {
        if self.source_invalid() {
            return Err(Error::SourceChanged);
        }
        let range = match scope {
            Scope::Whole if !self.can_edit() => return Err(Error::EditUnavailable),
            Scope::Whole => self.bounds,
            Scope::Selection(r) => {
                r.within(self.bounds)?;
                if r.is_empty() {
                    return Err(Error::InvalidRange);
                }
                r
            }
        };
        Ok(Request {
            origin: Origin {
                id: self.id,
                version: self.version,
                permission: self.permission,
                format: self.format,
            },
            source: self.search_source(),
            range,
            scope,
            target,
        })
    }
    /// Parameters are sealed in the plan. Changed intentions require a new preview.
    pub fn accept_output(&self, plan: Plan) -> Result<Job, Problem> {
        let p = plan.0;
        let request = self.output_request(p.scope, p.target)?;
        if request.origin != p.origin {
            return Err(Problem::Stale);
        }
        Ok(Job { request, plan })
    }
}

impl Target {
    /// Whether the effective data span fits the requested byte mapping.
    pub fn fits(self, span: u64) -> bool {
        match self {
            Self::IntelHex(Some(start)) => span != 0 && start < HEX_END && span <= HEX_END - start,
            _ => true,
        }
    }
}
impl Request {
    fn run<T>(
        &self,
        operation: Operation,
        total: u64,
        cancel: &mut Cancel<'_>,
        body: impl FnOnce(Option<&mut File>, &mut Work<'_>) -> Outcome<T>,
    ) -> Result<T, Failure> {
        let mut w = Work {
            state: Status {
                operation,
                done: 0,
                total,
            },
            cancel,
        };
        let failure = |state, problem, final_check| Failure {
            origin: self.origin,
            status: state,
            problem,
            final_check,
        };
        let info = self.source.file_info();
        let mut file = info
            .map(SourceInfo::open_verified)
            .transpose()
            .map_err(|e| failure(w.state, e.into(), None))?;
        let result = w
            .poll()
            .and_then(|_| body(file.as_mut(), &mut w))
            .and_then(|value| {
                w.poll()?;
                if w.state.done != total {
                    return Err(Problem::Length {
                        expected: total,
                        actual: w.state.done,
                    });
                }
                Ok(value)
            });
        if let Err(Problem::Core(Error::SourceChanged | Error::SourceCheck(_))) = &result {
            return result.map_err(|e| failure(w.state, e, None));
        }
        let check = info.zip(file.as_ref()).and_then(|(i, f)| i.verify(f).err());
        match (result, check) {
            (Ok(v), None) => Ok(v),
            (Ok(_), Some(e)) => Err(failure(w.state, e.into(), None)),
            (Err(e), other) => Err(failure(w.state, e, other.map(Box::new))),
        }
    }
    pub fn plan(self, cancel: &mut Cancel<'_>) -> Result<Plan, Failure> {
        self.run(Operation::Preview, self.range.len(), cancel, |_, w| {
            self.measure(w)
        })
    }
    fn measure(&self, w: &mut Work<'_>) -> Outcome<Plan> {
        let hex = matches!(self.target, Target::IntelHex(_));
        let whole = self.scope == Scope::Whole;
        let starts = self.source.starts().len() as u64;
        let kept = if whole && hex { starts } else { 0 };
        let mut first = None;
        let (mut end, mut base, mut defined, mut records, mut extensions, mut bank) =
            (0, 0, 0, 0, 0, 0);
        let mut at = self.range.start;
        while at < self.range.end {
            w.poll()?;
            let (span, data) = self.source.coverage_at(at);
            let next = span.end.min(self.range.end);
            if data {
                let low = *first.get_or_insert(at);
                end = next;
                defined = add(defined, next - at)?;
                if let Target::IntelHex(start) = self.target {
                    base = start.unwrap_or(low);
                    let mut pos = add(base, at - low)?;
                    let stop = add(base, end - low)?;
                    if !Target::IntelHex(Some(base)).fits(end - low) {
                        return Err(Error::Overflow.into());
                    }
                    while pos < stop {
                        w.poll()?;
                        if bank != pos >> 16 {
                            bank = pos >> 16;
                            extensions = add(extensions, 1)?
                        }
                        let boundary = stop.min((bank + 1) << 16);
                        records = add(records, (boundary - pos).div_ceil(16))?;
                        pos = boundary;
                    }
                }
            }
            at = next;
            w.state.done = at - self.range.start;
        }
        if first.is_none() && (!whole || matches!(self.target, Target::IntelHex(Some(_)))) {
            return Err(Error::EmptySource.into());
        }
        let effective = first.map(|start| ByteRange { start, end });
        let span = effective.map_or(0, |r| r.len());
        let mapped = first.map(|_| ByteRange::from_len(base, span)).transpose()?;
        let holes = span - defined;
        let moved = mapped != effective;
        let effect = if !whole {
            Effect::Export
        } else if !moved && hex == (self.origin.format == Format::IntelHex) {
            Effect::Compatible
        } else {
            Effect::Rebuild {
                read_only: (if hex { defined } else { span }) > EDIT_LIMIT,
            }
        };
        let length = if hex {
            hex_size([defined, records, extensions, kept])?
        } else {
            span
        };
        Ok(Plan(Preview {
            origin: self.origin,
            scope: self.scope,
            target: self.target,
            effective,
            mapped,
            defined,
            holes,
            filled: if hex { 0 } else { holes },
            length,
            data_records: records,
            extensions,
            preserved_starts: kept,
            omitted_starts: starts - kept,
            confirm_unchanged_starts: moved && kept > 0,
            effect,
        }))
    }
}

trait Stream {
    fn data(&mut self, addr: u64, bytes: &[u8], w: &mut Work<'_>) -> Outcome<()>;
    fn finish(&mut self, p: &Preview, starts: &[StartRecord], w: &mut Work<'_>) -> Outcome<()>;
}
impl Job {
    /// Generate with mandatory checks only. No readback or flush is implied.
    pub fn generate(self, to: &mut dyn Write, cancel: &mut Cancel<'_>) -> Result<Receipt, Failure> {
        self.process(
            Operation::Generate,
            codec::Encoder::new(to, self.plan.0.target),
            cancel,
        )
    }
    /// Compare a separately opened candidate from byte zero through physical EOF.
    pub fn verify(self, from: &mut dyn Read, cancel: &mut Cancel<'_>) -> Result<Receipt, Failure> {
        self.process(
            Operation::Verify,
            codec::Verifier::new(from, self.plan.0.target),
            cancel,
        )
    }
    fn process(
        &self,
        op: Operation,
        mut stream: impl Stream,
        cancel: &mut Cancel<'_>,
    ) -> Result<Receipt, Failure> {
        let p = &self.plan.0;
        let source = &self.request.source;
        self.request.run(op, p.length, cancel, |mut file, w| {
            let mut buf = allocate_bytes(BLOCK)?;
            buf.resize(BLOCK, 0);
            if let (Some(range), Some(mapped)) = (p.effective, p.mapped) {
                let mut at = range.start;
                while at < range.end {
                    w.poll()?;
                    let (span, data) = source.coverage_at(at);
                    let stop = span.end.min(range.end);
                    if !data && matches!(p.target, Target::IntelHex(_)) {
                        at = stop;
                        continue;
                    }
                    while at < stop {
                        w.poll()?;
                        let addr = add(mapped.start, at - range.start)?;
                        // BLOCK is a multiple of 16. Bank changes also begin new records.
                        let mut count = (stop - at).min(BLOCK as u64);
                        if matches!(p.target, Target::IntelHex(_)) {
                            count = count.min(65536 - (addr & 65535))
                        }
                        let n = usize::try_from(count).map_err(|_| Error::Overflow)?;
                        let chunk = ByteRange::from_len(at, count)?;
                        if data {
                            let read =
                                source.read_chunk(chunk, file.as_deref_mut(), &mut buf, w)?;
                            let bytes = match &read {
                                search::ReadChunk::Bytes { bytes, .. } => *bytes,
                                search::ReadChunk::Fragments(parts) => match parts.as_slice() {
                                    [Fragment::Data { start, bytes }] if *start == at => bytes,
                                    _ => return Err(Problem::InvalidEncoding),
                                },
                            };
                            if bytes.len() != n {
                                return Err(Problem::InvalidEncoding);
                            }
                            stream.data(addr, bytes, w)?;
                        } else if let Target::Binary(fill) = p.target {
                            buf[..n].fill(fill.unwrap_or(255));
                            stream.data(addr, &buf[..n], w)?;
                        }
                        at = chunk.end;
                    }
                }
            }
            let starts = if p.preserved_starts > 0 {
                source.starts()
            } else {
                &[]
            };
            stream.finish(p, starts, w)?;
            Ok(Receipt {
                origin: p.origin,
                status: w.state,
            })
        })
    }
}
#[derive(Debug)]
pub struct Receipt {
    pub origin: Origin,
    pub status: Status,
}

/// A sealed, one-use selection. The workspace must keep the source reserved
/// until the transaction returns. No editing or baseline adoption is exposed.
pub struct SelectionExport {
    doc: Document,
    request: crate::safe_output::Request,
}
impl Document {
    pub fn selection_export(
        &self,
        plan: Plan,
        path: std::path::PathBuf,
        verify: bool,
    ) -> Result<SelectionExport, Problem> {
        use crate::safe_output::{Intent, Options, Request};
        if plan.preview().effect != Effect::Export {
            return Err(Problem::Stale);
        }
        self.accept_output(plan)?;
        Ok(SelectionExport {
            doc: self.output_snapshot()?,
            request: Request::new(
                plan,
                Intent::Export(path),
                Options {
                    verify,
                    backup: false,
                },
            ),
        })
    }
    pub(crate) fn output_snapshot(&self) -> Result<Document, Problem> {
        let storage = match &self.storage {
            Storage::Contiguous(v) => Storage::Contiguous(v.clone()),
            Storage::EditableHex(v) => Storage::EditableHex(v.clone()),
            Storage::Sparse(v) => Storage::Sparse(v.clone()),
            Storage::Paged(v) => Storage::Paged(
                v.output_handle()
                    .map_err(|e| Error::io("duplicate view handle", e))?,
            ),
        };
        Ok(Document {
            id: self.id,
            version: self.version,
            output_invalid: false.into(),
            original: self.original.clone(),
            format: self.format,
            source: self.source.clone(),
            permission: self.permission,
            bounds: self.bounds,
            defined: self.defined,
            storage,
        })
    }
}
impl SelectionExport {
    pub fn cancellation(&self) -> crate::safe_output::Cancellation {
        self.request.cancellation()
    }
    pub fn write(
        self,
        session: &mut crate::safe_output::Session,
        reserved: &crate::safe_output::Reservations,
        observer: &mut dyn crate::safe_output::Observer,
    ) -> (crate::safe_output::Report, bool) {
        let report = session.write(&self.doc, self.request, reserved, observer);
        (report, self.doc.source_invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Temp;

    #[test]
    fn paged_output_keeps_candidate_error_and_last_source_check() {
        let tmp = Temp::new();
        let path = tmp.write("paged.bin", [1, 2, 3]);
        let doc = Document::open_limited(
            &path,
            OpenOptions::default(),
            &mut NoControl,
            Limits {
                edit: 1,
                ..Limits::default()
            },
        )
        .unwrap();
        let p = doc
            .output_request(Scope::Selection(doc.bounds()), Target::Binary(None))
            .unwrap()
            .plan(&mut |_| false)
            .unwrap();
        struct Broken<'a>(&'a Path);
        impl Read for Broken<'_> {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                let result = std::fs::write(self.0, [0]);
                #[cfg(unix)]
                result.unwrap();
                #[cfg(windows)]
                result.unwrap_err();
                Err(io::Error::other("candidate"))
            }
        }
        let err = doc
            .accept_output(p)
            .unwrap()
            .verify(&mut Broken(&path), &mut |_| false)
            .unwrap_err();
        assert!(matches!(err.problem, Problem::Core(Error::Io { .. })));
        #[cfg(unix)]
        assert!(matches!(
            err.final_check.as_deref(),
            Some(Error::SourceChanged)
        ));
        #[cfg(windows)]
        assert!(err.final_check.is_none());
        std::fs::write(path, [1, 2, 3]).unwrap();
    }
}
