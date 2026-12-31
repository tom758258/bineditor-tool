//! Read-only workbook facts. Sheet indices are zero-based, coordinates one-based.
mod ods;
mod package;
mod xlsx;

use Failure::*;
use bineditor_tool_core::safe_output::{FileVersion, Problem, Reservations};
use package::{Node, Package};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Unsupported,
    Encrypted,
    Container,
    MissingPart,
    Relationship,
    Xml,
    Range,
    Merge(Position),
    Value(Position),
    InvalidSheet,
    InvalidStyle,
    Stale,
    Io,
    Limit(&'static str),
    Cancelled,
}
pub type Result<T> = std::result::Result<T, Failure>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Source,
    Directory,
    Inflate,
    Xml,
    Sheets,
    Cells,
    Verify,
    Deliver,
}
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub source: usize,
    pub entries: usize,
    pub inflated: usize,
    pub event: usize,
    pub depth: usize,
    pub text: usize,
    pub strings: usize,
    pub styles: usize,
    pub merges: usize,
    pub cells: usize,
    pub budget: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            source: 16 << 20,
            entries: 2048,
            inflated: 32 << 20,
            event: 256 << 10,
            depth: 64,
            text: 128 << 10,
            strings: 65536,
            styles: 8192,
            merges: 4096,
            cells: 65536,
            budget: 144 << 20,
        }
    }
}
#[derive(Default, Debug)]
/// Per call. Source length excludes the final independent verification read.
/// Skipped counts explicit XLSX cells or logical ODS repetitions outside the request.
pub struct Usage {
    pub inflated: usize,
    pub charged: usize,
    pub skipped: u64,
    pub source: usize,
    pub entries: usize,
    pub depth: usize,
    pub event: usize,
    pub text: usize,
    pub styles: usize,
    pub strings: usize,
    pub merges: usize,
    pub cells: usize,
}
struct Work<'a> {
    limits: Limits,
    usage: Usage,
    cancel: &'a dyn Fn(Stage) -> bool,
}
fn bound(n: usize, max: usize, key: &'static str) -> Result<()> {
    if n > max { Err(Limit(key)) } else { Ok(()) }
}
impl Work<'_> {
    fn check(&self, stage: Stage) -> Result<()> {
        if (self.cancel)(stage) {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }
    fn charge(&mut self, n: usize) -> Result<()> {
        self.usage.charged = self.usage.charged.checked_add(n).ok_or(Limit("budget"))?;
        bound(self.usage.charged, self.limits.budget, "budget")
    }
    fn text(&mut self, n: usize) -> Result<()> {
        self.usage.text = self.usage.text.max(n);
        bound(n, self.limits.text, "text")?;
        self.charge(n)
    }
    fn style(&mut self) -> Result<()> {
        self.usage.styles += 1;
        bound(self.usage.styles, self.limits.styles, "styles")
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    pub row: u32,
    pub col: u32,
}
const ROWS: u32 = 1048576;
const COLS: u32 = 16384;
impl Position {
    pub fn a1(self) -> String {
        let mut c = self.col;
        let mut out = String::new();
        while c > 0 {
            c -= 1;
            out.insert(0, (b'A' + (c % 26) as u8) as char);
            c /= 26;
        }
        out + &self.row.to_string()
    }
    fn valid(self) -> bool {
        (1..=ROWS).contains(&self.row) && (1..=COLS).contains(&self.col)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub first: Position,
    pub last: Position,
}
impl Rect {
    pub fn new(row: u32, col: u32, end_row: u32, end_col: u32) -> Result<Self> {
        let r = Self {
            first: Position { row, col },
            last: Position {
                row: end_row,
                col: end_col,
            },
        };
        if !r.first.valid() || !r.last.valid() || row > end_row || col > end_col {
            return Err(Range);
        }
        Ok(r)
    }
    fn contains(self, p: Position) -> bool {
        self.first.row <= p.row
            && p.row <= self.last.row
            && self.first.col <= p.col
            && p.col <= self.last.col
    }
    fn intersects(self, r: Self) -> bool {
        self.first.row <= r.last.row
            && r.first.row <= self.last.row
            && self.first.col <= r.last.col
            && r.first.col <= self.last.col
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Stored {
    #[default]
    Blank,
    Number(String),
    Text(String),
    Bool(bool),
    Error(String),
    Date(String),
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Display {
    #[default]
    Stored,
    Original(String),
    Formatted(String),
    Unknown,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Color {
    #[default]
    None,
    Rgb(u32),
    Unknown,
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Style {
    pub background: Color,
    pub foreground: Color,
    pub strike: Option<bool>,
}
impl Style {
    fn unknown() -> Self {
        Self {
            background: Color::Unknown,
            foreground: Color::Unknown,
            strike: None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub text: String,
    pub style: Style,
}
#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub value: Stored,
    pub display: Display,
    /// A formula with Blank has no cached result. All other caches can be stale.
    pub formula: bool,
    pub style: Style,
    pub fragments: Vec<Fragment>,
}
#[derive(Debug)]
pub struct Selection {
    pub sheet: usize,
    pub area: Rect,
    pub usage: Usage,
    pub hidden_rows: BTreeSet<u32>,
    pub hidden_columns: BTreeSet<u32>,
    cells: BTreeMap<Position, Arc<Cell>>,
    merges: Vec<Rect>,
    version: Arc<FileVersion>,
}
impl Selection {
    /// Includes only the requested rectangle and required out-of-range anchors.
    pub fn cell(&self, p: Position) -> Option<&Cell> {
        self.cells.get(&p).map(AsRef::as_ref)
    }
    pub fn merged(&self, p: Position) -> Option<Rect> {
        self.merges.iter().copied().find(|r| r.contains(p))
    }
    pub fn anchor(&self, p: Position) -> Option<&Cell> {
        self.cell(self.merged(p).map_or(p, |r| r.first))
    }
    pub fn version(&self) -> &FileVersion {
        &self.version
    }
    fn merge(&mut self, r: Rect, w: &mut Work) -> Result<()> {
        w.check(Stage::Cells)?;
        w.charge(64)?;
        w.usage.merges += 1;
        bound(w.usage.merges, w.limits.merges, "merges")?;
        if self.merges.iter().any(|old| old.intersects(r)) {
            return Err(Merge(r.first));
        }
        if self.area.intersects(r) && !self.cells.contains_key(&r.first) {
            w.usage.cells += 1;
            bound(w.usage.cells, w.limits.cells, "cells")?;
            w.charge(384)?;
            self.cells.insert(r.first, Arc::default());
        }
        self.merges.push(r);
        Ok(())
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct Sheet {
    pub name: String,
    pub hidden: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Xlsx,
    Ods,
}
pub struct Workbook {
    version: Arc<FileVersion>,
    sheets: Vec<Sheet>,
    format: Format,
    limits: Limits,
    usage: Usage,
}
fn read(
    path: &Path,
    l: Limits,
    cancel: &dyn Fn(Stage) -> bool,
    stage: Stage,
) -> Result<(Vec<u8>, FileVersion)> {
    FileVersion::read(path, l.source.min(l.budget / 2), &|| cancel(stage)).map_err(|e| match e {
        Problem::Space => Limit(if l.source <= l.budget / 2 {
            "source"
        } else {
            "budget"
        }),
        Problem::Cancelled => Cancelled,
        Problem::Changed => Stale,
        _ => Io,
    })
}
impl Workbook {
    /// Adds the verified file to the caller's shared output reservations on success.
    pub fn open(
        path: &Path,
        limits: Limits,
        reserved: &mut Reservations,
        cancel: &dyn Fn(Stage) -> bool,
    ) -> Result<Self> {
        let limits = Limits {
            budget: limits.budget.min(144 << 20),
            ..limits
        };
        let (bytes, v) = read(path, limits, cancel, Stage::Source)?;
        let mut w = Work {
            limits,
            usage: Usage::default(),
            cancel,
        };
        let mut zip = Package::new(&bytes, &mut w)?;
        if zip.has("mimetype") && zip.has("[Content_Types].xml") {
            return Err(Container);
        }
        let (format, sheets) = if zip.has("mimetype") {
            (Format::Ods, ods::load(&mut zip, &mut w, None)?)
        } else if zip.has("[Content_Types].xml") {
            (Format::Xlsx, xlsx::load(&mut zip, &mut w, None)?)
        } else {
            return Err(Unsupported);
        };
        let mut seen = BTreeSet::new();
        if sheets.is_empty()
            || sheets
                .iter()
                .any(|s| s.name.is_empty() || !seen.insert(&s.name))
        {
            return Err(InvalidSheet);
        }
        let book = Self {
            version: Arc::new(v),
            sheets,
            format,
            limits,
            usage: w.usage,
        };
        book.verify(cancel)?;
        book.version.reserve(reserved);
        Ok(book)
    }
    pub fn sheets(&self) -> &[Sheet] {
        &self.sheets
    }
    pub fn format(&self) -> Format {
        self.format
    }
    pub fn usage(&self) -> &Usage {
        &self.usage
    }
    pub fn version(&self) -> &FileVersion {
        &self.version
    }
    fn snapshot(&self, cancel: &dyn Fn(Stage) -> bool, stage: Stage) -> Result<Vec<u8>> {
        let (bytes, v) = read(self.version.path(), self.limits, cancel, stage)?;
        if v != *self.version {
            return Err(Stale);
        }
        Ok(bytes)
    }
    /// Revalidate before using a retained result. Pass a stale-request predicate
    /// as part of cancellation, including at the final delivery checkpoint.
    pub fn verify(&self, cancel: &dyn Fn(Stage) -> bool) -> Result<()> {
        self.snapshot(cancel, Stage::Verify)?;
        if cancel(Stage::Deliver) {
            return Err(Cancelled);
        }
        Ok(())
    }
    /// Sampling uses the same bounded operation with a smaller rectangle.
    pub fn select(
        &self,
        sheet: usize,
        area: Rect,
        cancel: &dyn Fn(Stage) -> bool,
    ) -> Result<Selection> {
        if sheet >= self.sheets.len() {
            return Err(InvalidSheet);
        }
        let (a, b) = (area.first, area.last);
        Rect::new(a.row, a.col, b.row, b.col)?;
        let count = (u64::from(b.row - a.row + 1) * u64::from(b.col - a.col + 1))
            .try_into()
            .map_err(|_| Range)?;
        bound(count, self.limits.cells, "cells")?;
        let bytes = self.snapshot(cancel, Stage::Source)?;
        let mut w = Work {
            limits: self.limits,
            usage: Usage {
                cells: count,
                ..Usage::default()
            },
            cancel,
        };
        let mut zip = Package::new(&bytes, &mut w)?;
        w.charge(count.checked_mul(384).ok_or(Limit("budget"))?)?;
        let mut out = Selection {
            sheet,
            area,
            usage: Usage::default(),
            cells: BTreeMap::new(),
            hidden_rows: BTreeSet::new(),
            hidden_columns: BTreeSet::new(),
            merges: vec![],
            version: self.version.clone(),
        };
        let empty = Arc::new(Cell::default());
        for row in a.row..=b.row {
            w.check(Stage::Cells)?;
            for col in a.col..=b.col {
                out.cells.insert(Position { row, col }, empty.clone());
            }
        }
        match self.format {
            Format::Ods => ods::load(&mut zip, &mut w, Some(&mut out))?,
            Format::Xlsx => xlsx::load(&mut zip, &mut w, Some(&mut out))?,
        };
        out.merges.retain(|r| area.intersects(*r));
        out.usage = w.usage;
        self.verify(cancel)?;
        Ok(out)
    }
}
fn number(s: &str) -> Result<Stored> {
    // Validate the decimal spelling without narrowing long integers or exponents.
    fn unsigned(v: &str) -> &str {
        v.strip_prefix(['+', '-']).unwrap_or(v)
    }
    let digits = |v: &str| v.bytes().all(|c| c.is_ascii_digit());
    let mantissa = if let Some((m, e)) = s.split_once(['e', 'E']) {
        let e = unsigned(e);
        if e.is_empty() || !digits(e) {
            return Err(Xml);
        }
        m
    } else {
        s
    };
    let mantissa = unsigned(mantissa);
    let (a, b) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if a.is_empty() && b.is_empty() || !digits(a) || !digits(b) {
        return Err(Xml);
    }
    Ok(Stored::Number(s.to_owned()))
}
fn rgb(s: &str) -> Color {
    let s = s.trim_start_matches('#');
    if matches!(s.len(), 6 | 8) && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        Color::Rgb(u32::from_str_radix(&s[s.len() - 6..], 16).unwrap())
    } else {
        Color::Unknown
    }
}
