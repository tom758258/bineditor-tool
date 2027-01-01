//! Explicit, single-workbook import. Suggestions and templates never authorize
//! extraction. A preview owns its decisions and can only deliver a fresh draft.
mod columns;
mod parse;
mod rows;
pub use columns::*;

use crate::{
    Codec, Decision, Document,
    model::*,
    workbook::{self, Cell, Color, Display, Position, Rect, Selection, Stored, Workbook},
};
use bineditor_tool_core::safe_output::FileVersion;
use std::collections::{BTreeMap, BTreeSet};

// Shared by manual entry. Workbook parsing stays local to this module.
pub(crate) fn parse_address(raw: &str, radix: &Radix) -> Option<String> {
    parse::address(raw, radix)
}
pub(crate) fn parse_bits(raw: &str, valid: u8) -> Option<(Vec<u8>, bool)> {
    parse::bits(raw, valid)
}
pub(crate) fn parse_rule(raw: &str, radix: &Radix, width: u16) -> Option<Rule> {
    parse::rule(raw, radix, width, false)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Book(workbook::Failure),
    Definition(crate::Error),
    Invalid(&'static str),
    At {
        area: Area,
        cell: Position,
        reason: &'static str,
    },
    Limit(&'static str),
    Cancelled,
    Stale,
}
impl From<workbook::Failure> for Failure {
    fn from(e: workbook::Failure) -> Self {
        match e {
            workbook::Failure::Cancelled => Self::Cancelled,
            workbook::Failure::Stale => Self::Stale,
            other => Self::Book(other),
        }
    }
}
impl From<crate::Error> for Failure {
    fn from(e: crate::Error) -> Self {
        match e {
            crate::Error::Cancelled => Self::Cancelled,
            other => Self::Definition(other),
        }
    }
}
pub type Result<T> = std::result::Result<T, Failure>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Sample,
    Columns,
    Group,
    Rules,
    Validate,
    Deliver,
}
type Cancel<'a> = &'a dyn Fn(Step) -> bool;
fn poll(step: Step, cancel: Cancel) -> Result<()> {
    if cancel(step) {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}
fn raw(c: &Cell) -> &str {
    match &c.value {
        Stored::Blank => "",
        Stored::Text(t) | Stored::Date(t) | Stored::Error(t) | Stored::Number(t) => t,
        Stored::Bool(true) => "true",
        Stored::Bool(false) => "false",
    }
}
fn display(c: &Cell) -> &str {
    match &c.display {
        Display::Original(t) | Display::Formatted(t) => t,
        _ => raw(c),
    }
}

// Only vertical merges supply missing fields. Value and Option always
// describe the physical row, even when the other half of the pair is blank.
fn source_position(p: Position, start: Position, own: &Cell, role: Option<&Role>) -> Position {
    if p.col == start.col
        && !own.formula
        && own.value == Stored::Blank
        && !matches!(role, Some(Role::Value | Role::Option))
    {
        start
    } else {
        p
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub sheet: usize,
    pub header: Option<u32>,
    pub range: Rect,
}
/// Explicitly combine only these segment starts in the current input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pairing {
    pub group: String,
    pub targets: Vec<u16>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Input {
    pub area: Area,
    pub columns: Vec<Assignment>,
    pub space: Space,
    /// Combined text in place of separate Value and Option assignments.
    pub data_offset: Option<u32>,
    pub data_radix: Radix,
    /// Confirmed interpretations keyed by the actual cell, including merge starts.
    pub address_choices: BTreeMap<Position, (Source, Radix)>,
    pub corrections: BTreeMap<Position, String>,
    pub excluded_rows: BTreeSet<u32>,
    /// A continuation row and the explicitly confirmed start row of its group.
    pub continuations: BTreeMap<u32, u32>,
    pub pairings: BTreeMap<u32, Pairing>,
}
impl Input {
    pub fn new(area: Area, columns: Vec<Assignment>, space: Space) -> Self {
        Self {
            area,
            columns,
            space,
            data_offset: None,
            data_radix: Radix::Auto,
            address_choices: BTreeMap::new(),
            corrections: BTreeMap::new(),
            excluded_rows: BTreeSet::new(),
            continuations: BTreeMap::new(),
            pairings: BTreeMap::new(),
        }
    }
    pub fn template(&self, name: &str) -> Result<Template> {
        if self.data_offset.is_some() {
            return Err(Failure::Invalid("combined data"));
        }
        let t = Template {
            kind: Kind::ParseTemplate,
            format_version: 1,
            name: name.into(),
            columns: self.columns.clone(),
        };
        t.validate(&|| false)?;
        Ok(t)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub name: String,
    pub inputs: Vec<Input>,
    /// Caller-owned draft revision. Use a new request for each preview job.
    pub revision: u64,
    pub budget: usize,
    pub max_reviews: usize,
    generation: u64,
}
impl Request {
    // Bound the owned request before retaining it alongside source facts.
    fn size(&self, cancel: Cancel) -> Result<usize> {
        let max = self.budget.min(64 << 20);
        let mut left = max;
        let mut charge = |bytes: usize| -> Result<()> {
            poll(Step::Columns, cancel)?;
            left = left.checked_sub(bytes).ok_or(Failure::Limit("budget"))?;
            Ok(())
        };
        charge(2 * self.name.len())?;
        for input in &self.inputs {
            if input.space.id.len() > 128 || !(1..=32).contains(&input.space.valid_bits) {
                return Err(Failure::Invalid("space"));
            }
            if input.columns.len() > 512
                || input.excluded_rows.len() > 65536
                || input.address_choices.len() > 65536
                || input.continuations.len() > 65536
            {
                return Err(Failure::Limit("input"));
            }
            charge(
                512 + 2 * input.space.unit.len()
                    + 64 * (input.excluded_rows.len()
                        + input.address_choices.len()
                        + input.continuations.len()),
            )?;
            for a in &input.columns {
                charge(256 + a.header.len())?;
                if let Role::Custom(x) = &a.role {
                    charge(2 * x.title.len())?
                }
            }
            for v in input.corrections.values() {
                charge(128 + v.len())?;
            }
            for v in input.pairings.values() {
                if v.targets.len() > 32 || v.group.len() > 128 {
                    return Err(Failure::Invalid("pairing"));
                }
                charge(512)?;
            }
        }
        Ok(max - left)
    }
    pub fn new(name: &str, inputs: Vec<Input>) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            name: name.into(),
            inputs,
            revision: 0,
            budget: 64 << 20,
            max_reviews: 8192,
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

#[derive(Debug)]
pub struct Formula {
    pub area: Area,
    pub cell: Position,
    pub critical: bool,
    pub cache: Cache,
}
#[derive(Debug, PartialEq, Eq)]
pub struct Summary {
    pub affected_features: usize,
    pub pending: usize,
    pub incomplete_mappings: usize,
}

/// Inspect reviews, evidence and cached formula usage before accepting the batch.
#[derive(Debug)]
pub struct Preview {
    request: Request,
    version: FileVersion,
    table: Box<Table>,
    // Baselines for proposed choices are not part of the draft until adoption.
    deferred: BTreeMap<String, Vec<Baseline>>,
    formulas: Vec<Formula>,
    charged: usize,
}
impl Preview {
    /// Removing struck runs is a proposal, never an automatic correction.
    pub fn revision(&self, evidence_id: &str) -> Option<String> {
        let cell = self.table.evidence.iter().find(|e| e.id == evidence_id)?;
        if !cell.runs.iter().any(|r| r.strike) {
            return None;
        }
        Some(
            cell.runs
                .iter()
                .filter(|r| !r.strike)
                .map(|r| r.text.as_str())
                .collect(),
        )
    }
    pub fn table(&self) -> &Table {
        &self.table
    }
    pub fn formulas(&self) -> &[Formula] {
        &self.formulas
    }
    pub fn charged(&self) -> usize {
        self.charged
    }
    pub fn summary(&self) -> Summary {
        let targets: BTreeSet<_> = self
            .table
            .reviews
            .iter()
            .filter(|r| r.status == Status::Pending)
            .filter_map(|r| r.target.as_deref())
            .collect();
        Summary {
            affected_features: self
                .table
                .features
                .iter()
                .filter(|f| {
                    targets.contains(f.id.as_str())
                        || f.options.iter().any(|o| targets.contains(o.id.as_str()))
                })
                .count(),
            pending: self
                .table
                .reviews
                .iter()
                .filter(|r| r.status == Status::Pending)
                .count(),
            incomplete_mappings: self
                .table
                .features
                .iter()
                .filter(|f| !f.mapping_complete())
                .count(),
        }
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        self.charged = self
            .charged
            .checked_add(n)
            .ok_or(Failure::Limit("budget"))?;
        if self.charged > self.request.budget.min(64 << 20) {
            return Err(Failure::Limit("budget"));
        }
        Ok(())
    }
    /// Compare a proposal against active choices and other proposals for
    /// the same feature. The caller can inspect their IDs before deciding.
    pub fn conflicts(&self, id: &str, cancel: Cancel) -> Result<Vec<&str>> {
        let reviews = &self.table.reviews;
        let review = reviews
            .iter()
            .find(|r| r.id == id)
            .ok_or(Failure::Invalid("review"))?;
        let Some(Candidate::Option(candidate)) = &review.candidate else {
            return Err(Failure::Invalid("candidate"));
        };
        let target = self
            .table
            .features
            .iter()
            .find(|f| Some(&f.id) == review.target.as_ref())
            .ok_or(Failure::Invalid("target"))?;
        let mut hits = vec![];
        let mut left = 32usize << 20;
        for other in target.options.iter().chain(reviews.iter().filter_map(|r| {
            if r.id != id
                && r.target == review.target
                && let Some(Candidate::Option(c)) = &r.candidate
            {
                Some(c)
            } else {
                None
            }
        })) {
            poll(Step::Rules, cancel)?;
            left = left
                .checked_sub(other.rule.bits.len())
                .ok_or(Failure::Limit("rule comparisons"))?;
            if other.rule.intersects(&candidate.rule) {
                hits.push(other.id.as_str())
            }
        }
        poll(Step::Rules, cancel)?;
        Ok(hits)
    }
    /// Adopt only validated proposals. Mapping edits require a new preview.
    pub fn resolve(&mut self, id: &str, decision: Decision, cancel: Cancel) -> Result<()> {
        let stop = || cancel(Step::Rules);
        let mut next = self.table.resolve(id, decision, &stop)?;
        if decision == Decision::Adopt
            && let Some(rows) = self.deferred.get(id)
        {
            next.baselines.extend_from_slice(rows);
            next.validate(&stop)?;
        }
        poll(Step::Rules, cancel)?;
        self.deferred.remove(id);
        *self.table = next;
        Ok(())
    }
    /// The callback approves this exact batch, including the listed formula
    /// caches. Include supersession in cancel while a job is in flight.
    pub fn finish(
        self,
        book: &Workbook,
        current: &Request,
        confirm: impl FnOnce(&Self) -> bool,
        cancel: Cancel,
    ) -> Result<Table> {
        if current != &self.request || book.version() != &self.version {
            return Err(Failure::Stale);
        }
        poll(Step::Validate, cancel)?;
        if !confirm(&self) {
            return Err(Failure::Cancelled);
        }
        let doc = Document::Table(self.table);
        let stop = || cancel(Step::Validate);
        let codec = Codec::default();
        let bytes = codec.write(&doc, &stop)?;
        if codec.read(&bytes, Kind::OptionTable, &stop)? != doc {
            return Err(Failure::Invalid("roundtrip"));
        }
        book.verify(&|_| cancel(Step::Deliver))?;
        let Document::Table(t) = doc else {
            unreachable!()
        };
        Ok(*t)
    }
}

pub fn preview(book: &Workbook, request: &Request, cancel: Cancel) -> Result<Preview> {
    poll(Step::Columns, cancel)?;
    if request.inputs.is_empty() || request.inputs.len() > 64 {
        return Err(Failure::Invalid("areas"));
    }
    let charged = request.size(cancel)?;
    let mut out = Preview {
        request: request.clone(),
        version: book.version().clone(),
        table: Box::new(Table::new(&request.name)),
        deferred: BTreeMap::new(),
        formulas: vec![],
        charged,
    };
    let mut used = BTreeSet::new();
    for (index, input) in request.inputs.iter().enumerate() {
        poll(Step::Columns, cancel)?;
        let Area {
            sheet, range: r, ..
        } = input.area;
        if !used.insert((sheet, r.first, r.last)) {
            return Err(Failure::Invalid("duplicate area"));
        }
        match out.table.spaces.iter().find(|s| s.id == input.space.id) {
            Some(s) if s != &input.space => return Err(Failure::Invalid("space")),
            Some(_) => (),
            None => out.table.spaces.push(input.space.clone()),
        }
        rows::append(&mut out, book, input, index, cancel)?;
    }
    out.table.validate(&|| cancel(Step::Validate))?;
    book.verify(&|_| cancel(Step::Validate))?;
    Ok(out)
}
