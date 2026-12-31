//! Self-contained, in-memory option definitions. Use [Codec] at the JSON boundary.
mod codec;
mod model;
mod validate;
pub use codec::*;
pub use model::*;
pub use validate::Decision;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Limit(&'static str),
    Cancelled,
    DuplicateKey,
    Syntax(usize, usize),
    WrongKind,
    InvalidVersion,
    Unsupported(Kind, u64),
    Structure(usize, usize),
    Invalid(&'static str),
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Document {
    Table(Box<Table>),
    Template(Template),
}

impl Document {
    pub fn validate(&self, cancel: &dyn Fn() -> bool) -> Result<()> {
        match self {
            Self::Table(t) => t.validate(cancel),
            Self::Template(t) => t.validate(cancel),
        }
    }
}

fn check(ok: bool, path: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Invalid(path))
    }
}
fn poll(cancel: &dyn Fn() -> bool) -> Result<()> {
    if cancel() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}
