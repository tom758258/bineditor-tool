//! One binding per open document, one shared Core session per workspace.
//! Callers assign unique revisions and keep edits separate from saved state.
use crate::{Codec, Document, Error, Kind};
use bineditor_tool_core::safe_output::{
    ByteRequest, Cancellation, FileVersion, Observer, OutputProof, Problem, Recovery, Report,
    Reservations, Role, Session, State,
};
use std::path::Path;

#[derive(Debug)]
pub enum Failure {
    Data(Error),
    Disk(Problem),
    Mismatch,
    Unconfirmed,
    Pending,
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Data(e)
    }
}
impl From<Problem> for Failure {
    fn from(e: Problem) -> Self {
        Self::Disk(e)
    }
}
type Result<T> = std::result::Result<T, Failure>;

pub enum Destination<'a> {
    New(&'a Path),
    Current,
    Replace(&'a Path),
}

/// A confirmed comparison is used only for this immutable pair and disk version.
pub struct Comparison<'a> {
    pub target: &'a FileVersion,
    pub previous: &'a Document,
    pub proposed: &'a Document,
}

pub struct Binding {
    kind: Kind,
    saved: Option<(FileVersion, u64)>,
    pending: Option<Pending>,
}
struct Pending {
    proof: OutputProof,
    revision: u64,
    bytes: Vec<u8>,
}

pub struct Outcome {
    pub revision: u64,
    pub disk: Report,
    pub status: Status,
}
#[derive(Debug)]
pub enum Status {
    NotSaved,
    Unknown,
    WrittenPending(Failure),
    Saved,
    SavedWithCleanupWarning,
}

fn read(path: &Path, kind: Kind, cancel: &dyn Fn() -> bool) -> Result<(Document, FileVersion)> {
    let codec = Codec::default();
    let (bytes, v) = FileVersion::read(path, codec.bytes, cancel)?;
    let doc = codec.read(&bytes, kind, cancel)?;
    v.check()?;
    Ok((doc, v))
}

impl Binding {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            saved: None,
            pending: None,
        }
    }
    pub fn open(
        path: &Path,
        kind: Kind,
        revision: u64,
        cancel: &dyn Fn() -> bool,
    ) -> Result<(Document, Self)> {
        let (doc, v) = read(path, kind.clone(), cancel)?;
        v.check_destination(&Reservations::default())?;
        Ok((
            doc,
            Self {
                kind,
                saved: Some((v, revision)),
                pending: None,
            },
        ))
    }
    pub fn saved(&self) -> Option<(&FileVersion, u64)> {
        self.saved.as_ref().map(|(v, r)| (v, *r))
    }
    pub fn pending(&self) -> Option<(&Path, u64)> {
        self.pending
            .as_ref()
            .map(|p| (p.proof.expected().path(), p.revision))
    }
    pub fn modified(&self, current: u64) -> bool {
        self.pending.is_some() || self.saved().is_none_or(|(_, r)| r != current)
    }

    /// Reserve all other workspace paths first. Drop the request to decline.
    pub fn prepare<'a>(
        &'a mut self,
        doc: &'a Document,
        revision: u64,
        to: Destination,
        reserved: &Reservations,
        confirm: impl FnOnce(Comparison) -> bool,
    ) -> Result<Save<'a>> {
        if !matches!(
            (&self.kind, doc),
            (Kind::OptionTable, Document::Table(_)) | (Kind::ParseTemplate, Document::Template(_))
        ) {
            return Err(Error::WrongKind.into());
        }
        let mut reserved = reserved.clone();
        if let Some(p) = &self.pending {
            if !matches!(to, Destination::New(_)) {
                return Err(Failure::Pending);
            }
            p.proof.expected().reserve(&mut reserved);
        }
        if !matches!(to, Destination::Current)
            && let Some((v, _)) = self.saved()
        {
            v.reserve(&mut reserved);
        }
        let request = match to {
            Destination::New(path) => ByteRequest::create(path)?,
            Destination::Current | Destination::Replace(_) => {
                let (path, expected) = match to {
                    Destination::Replace(path) => (path, None),
                    _ => {
                        let (v, _) = self.saved().ok_or(Problem::ChooseDestination)?;
                        (v.path(), Some(v))
                    }
                };
                let (previous, target) = read(path, self.kind.clone(), &|| false)?;
                target.check_destination(&reserved)?;
                if expected.is_some_and(|v| v != &target) {
                    return Err(Problem::Changed.into());
                }
                if (expected.is_none() || self.kind == Kind::ParseTemplate)
                    && !confirm(Comparison {
                        target: &target,
                        previous: &previous,
                        proposed: doc,
                    })
                {
                    return Err(Failure::Unconfirmed);
                }
                ByteRequest::replace(&target)
            }
        };
        Ok(Save {
            binding: self,
            doc,
            revision,
            request,
            reserved,
            source: None,
            recovery: None,
        })
    }

    /// Save a converted preview only under a fresh name. The preview must be
    /// derived from the same bounded read as the supplied source version.
    pub fn copy_preview<'a>(
        &'a mut self,
        doc: &'a Document,
        revision: u64,
        source: &'a FileVersion,
        to: &Path,
        reserved: &Reservations,
    ) -> Result<Save<'a>> {
        let mut save = self.prepare(doc, revision, Destination::New(to), reserved, |_| false)?;
        source.reserve(&mut save.reserved);
        save.source = Some(source);
        Ok(save)
    }

    /// Only read. Keep both the previous binding and pending work on any mismatch.
    pub fn recheck(&mut self, session: &mut Session) -> Result<u64> {
        let p = self.pending.as_ref().ok_or(Problem::InvalidIntent)?;
        let path = p.proof.expected().path();
        if session.frozen_target(path) {
            let e = session.recheck_bounded(path, &mut (), Codec::default().bytes as u64)?;
            if !e.errors.is_empty() {
                return Err(Failure::Pending);
            }
        }
        let (bytes, actual) = FileVersion::read(path, p.bytes.len(), &|| false)?;
        if !p.proof.matches_output(&actual) || bytes != p.bytes {
            return Err(Failure::Mismatch);
        }
        Codec::default().read(&bytes, self.kind.clone(), &|| false)?;
        actual.check()?;
        let revision = p.revision;
        self.saved = Some((actual, revision));
        self.pending = None;
        Ok(revision)
    }
}

pub struct Save<'a> {
    binding: &'a mut Binding,
    doc: &'a Document,
    revision: u64,
    request: ByteRequest,
    reserved: Reservations,
    source: Option<&'a FileVersion>,
    recovery: Option<&'a Recovery>,
}
impl Save<'_> {
    pub fn cancellation(&self) -> Cancellation {
        self.request.cancellation()
    }
    /// Err is preparation failure. Once file work starts the report also
    /// describes cleanup, uncertainty and any retained paths.
    pub fn run(self, session: &mut Session, observer: &mut dyn Observer) -> Result<Outcome> {
        let Self {
            binding,
            doc,
            revision,
            request,
            mut reserved,
            source,
            recovery,
        } = self;
        let token = request.cancellation();
        let cancel = || !token.can_cancel();
        let codec = Codec::default();
        let bytes = codec.write(doc, &cancel)?;
        let guard = recovery
            .map(|r| r.guard_copy(&mut reserved, codec.bytes as u64))
            .transpose()?;
        let (disk, staged) = session.write_bytes(
            request,
            &bytes,
            &reserved,
            observer,
            |raw| codec.read(raw, binding.kind.clone(), &cancel).as_ref() == Ok(doc),
            || {
                if let Some(check) = &guard {
                    check()?;
                }
                if let Some(v) = source
                    && FileVersion::read(v.path(), codec.bytes, &cancel)?.1 != *v
                {
                    return Err(Problem::Changed);
                }
                Ok(())
            },
        );
        let status = match disk.state {
            State::NotPublished | State::Unchanged => Status::NotSaved,
            state => {
                // The transaction cannot reach publication before the verified callback.
                let expected = staged.expect("verified candidate before publication");
                binding.pending = Some(Pending {
                    proof: expected,
                    revision,
                    bytes,
                });
                match state {
                    State::Success | State::SuccessWithWarning => match binding.recheck(session) {
                        Ok(_) if state == State::Success => Status::Saved,
                        Ok(_) => Status::SavedWithCleanupWarning,
                        Err(e) => Status::WrittenPending(e),
                    },
                    State::PublishedWithIssue => Status::WrittenPending(Failure::Pending),
                    _ => Status::Unknown,
                }
            }
        };
        Ok(Outcome {
            revision,
            disk,
            status,
        })
    }
}

/// A validated output candidate remains detached until a new copy is verified.
pub struct Candidate {
    observation: Recovery,
    source: FileVersion,
    doc: Document,
}
impl Candidate {
    pub fn inspect(session: &Session, target: &Path, kind: Kind) -> Result<Option<Self>> {
        let Some(observation) = session.inspect_bounded(target, Codec::default().bytes as u64)?
        else {
            return Ok(None);
        };
        if !observation.conflicts().is_empty() {
            return Err(Problem::Changed.into());
        }
        let Some(item) = observation
            .remnants()
            .iter()
            .find(|x| x.role == Role::Output && x.complete)
        else {
            return Ok(None);
        };
        let (doc, source) = read(&item.path, kind, &|| false)?;
        if source.version() != &item.version {
            return Err(Problem::Changed.into());
        }
        Ok(Some(Self {
            observation,
            source,
            doc,
        }))
    }
    pub fn preview(&self) -> &Document {
        &self.doc
    }
    pub fn copy<'a>(
        &'a self,
        binding: &'a mut Binding,
        revision: u64,
        to: &Path,
        reserved: &Reservations,
    ) -> Result<Save<'a>> {
        let mut save = binding.copy_preview(&self.doc, revision, &self.source, to, reserved)?;
        save.recovery = Some(&self.observation);
        Ok(save)
    }
}
