//! Bounded discovery and read-only column previews. No assignment is applied here.
use super::*;

#[derive(Debug)]
pub struct Suggestion {
    pub area: Area,
    pub hidden: bool,
    /// Header search extent on this sheet.
    pub sample: Rect,
    /// Data reached the last sampled row or the header reached the right edge.
    pub truncated: bool,
    /// Physical column numbers and recognized roles, including duplicate matches.
    pub headings: Vec<(u32, Role)>,
}

pub(super) fn header_role(text: &str) -> Option<Role> {
    let text = text.trim();
    if text.len() > 32 {
        return None;
    }
    Some(match text.to_ascii_lowercase().as_str() {
        "address" | "addr" | "位址" | "地址" => Role::Address,
        "bit" | "bits" | "位元" => Role::Bit,
        "name" | "feature" | "function" | "feature name" | "function name" | "名稱" | "功能" => {
            Role::Name
        }
        "value" | "值" | "數值" => Role::Value,
        "option" | "選項" => Role::Option,
        "description" | "desc" | "說明" | "描述" => Role::Description,
        _ => return None,
    })
}

fn row_text(data: &Selection, row: u32, col: u32) -> &str {
    data.cell(Position { row, col }).map_or("", display).trim()
}

// A repeated header or a blank row ends a block. Never infer continuation over a gap.
fn data_end(data: &Selection, first: u32, left: u32, right: u32, cancel: Cancel) -> Result<u32> {
    for row in first..=data.area.last.row {
        poll(Step::Sample, cancel)?;
        let mut content = false;
        let mut roles = Vec::new();
        for col in left..=right {
            let text = row_text(data, row, col);
            content |=
                !text.is_empty() || data.cell(Position { row, col }).is_some_and(|c| c.formula);
            if let Some(role) = header_role(text)
                && !roles.contains(&role)
            {
                roles.push(role);
            }
        }
        if !content || roles.len() >= 3 {
            return Ok(row - 1);
        }
    }
    Ok(data.area.last.row)
}

/// Sample each sheet without presupposing the range. Inspect a candidate before
/// choosing it. An empty result still allows manual selection.
pub fn suggest(book: &Workbook, cancel: Cancel) -> Result<Vec<Suggestion>> {
    let sample = Rect::new(1, 1, 64, 192)?;
    let stop = |_| cancel(Step::Sample);
    let mut found = Vec::new();
    for (sheet, info) in book.sheets().iter().enumerate() {
        let scan = book.select(sheet, sample, &stop)?;
        for row in 1..=sample.last.row {
            poll(Step::Sample, cancel)?;
            let mut col = 1;
            while col <= sample.last.col {
                if row_text(&scan, row, col).is_empty() {
                    col += 1;
                    continue;
                }
                let left = col;
                let mut headings = Vec::new();
                while col <= sample.last.col && !row_text(&scan, row, col).is_empty() {
                    if let Some(role) = header_role(row_text(&scan, row, col)) {
                        headings.push((col, role));
                    }
                    col += 1;
                }
                let right = col - 1;
                col += 1;
                let distinct = [
                    Role::Address,
                    Role::Bit,
                    Role::Name,
                    Role::Value,
                    Role::Option,
                ]
                .iter()
                .filter(|role| headings.iter().any(|(_, r)| r == *role))
                .count();
                if distinct < 3 {
                    continue;
                }
                let mut end = data_end(&scan, row + 1, left, right, cancel)?;
                let mut limit = sample.last.row;
                if end == limit {
                    // Follow a live block in narrow columns, bounded independently of sheet size.
                    limit = (row + 512).min(end + 32768 / (right - left + 1));
                    let tail =
                        book.select(sheet, Rect::new(end + 1, left, limit, right)?, &stop)?;
                    end = data_end(&tail, end + 1, left, right, cancel)?;
                }
                if end > row {
                    if found.len() == 256 {
                        return Err(Failure::Limit("suggestions"));
                    }
                    found.push(Suggestion {
                        area: Area {
                            sheet,
                            header: Some(row),
                            range: Rect::new(row + 1, left, end, right)?,
                        },
                        hidden: info.hidden,
                        sample,
                        headings,
                        truncated: end == limit || right == sample.last.col,
                    });
                }
            }
        }
    }
    book.verify(&stop)?;
    Ok(found)
}

#[derive(Debug)]
pub struct ColumnPreview {
    pub col: u32,
    pub offset: u32,
    pub header: String,
    pub hidden: bool,
    pub sample: Option<Position>,
    pub role: Option<Role>,
    /// The example conflicts with the proposed role or its default interpretation.
    pub sample_mismatch: bool,
}

#[derive(Debug)]
pub struct Inspection {
    pub area: Area,
    pub data: Selection,
    pub columns: Vec<ColumnPreview>,
    /// Only unambiguous assignments. May be incomplete and require manual mapping.
    pub suggested: Vec<Assignment>,
    /// A single combined Data column cannot fill both template roles.
    pub data_offset: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStatus {
    Matched,
    Moved,
    Missing,
    Ambiguous,
    SampleMismatch,
}

#[derive(Debug)]
pub struct ColumnMatch {
    /// Original template offset, followed by possible offsets in the current range.
    pub offset: u32,
    pub candidates: Vec<u32>,
    pub status: MatchStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gray {
    Background,
    Foreground,
    Both,
    Unknown,
}

fn sample_position(
    data: &Selection,
    col: u32,
    role: Option<&Role>,
    cancel: Cancel,
) -> Result<Option<Position>> {
    for row in data.area.first.row..=data.area.last.row {
        if row.is_multiple_of(128) {
            poll(Step::Columns, cancel)?;
        }
        let p = Position { row, col };
        // A merge that starts inside the range is visited in row order.
        // Only the first row can need an earlier, out-of-range sample.
        let actual = if row == data.area.first.row {
            let start = data.merged(p).map_or(p, |m| m.first);
            source_position(
                p,
                start,
                data.cell(p).ok_or(Failure::Invalid("cell"))?,
                role,
            )
        } else {
            p
        };
        if data
            .cell(actual)
            .is_some_and(|c| c.formula || c.value != Stored::Blank)
        {
            return Ok(Some(actual));
        }
    }
    Ok(None)
}

pub fn inspect(book: &Workbook, area: Area, cancel: Cancel) -> Result<Inspection> {
    let (a, b) = (area.range.first, area.range.last);
    Rect::new(a.row, a.col, b.row, b.col)?;
    if b.col - a.col >= 512 {
        return Err(Failure::Limit("columns"));
    }
    let stop = |_| cancel(Step::Columns);
    let mut headers = vec![String::new(); (b.col - a.col + 1) as usize];
    if let Some(row) = area.header {
        if row >= a.row {
            return Err(Failure::Invalid("header"));
        }
        let scan = book.select(area.sheet, Rect::new(row, a.col, row, b.col)?, &stop)?;
        let mut remaining = 1usize << 20;
        for col in a.col..=b.col {
            poll(Step::Columns, cancel)?;
            let name = row_text(&scan, row, col);
            remaining = remaining
                .checked_sub(name.len())
                .ok_or(Failure::Limit("headers"))?;
            headers[(col - a.col) as usize] = name.to_owned();
        }
    }
    let data = book.select(area.sheet, area.range, &stop)?;
    let mut columns = Vec::new();
    for (col, header) in (a.col..=b.col).zip(headers) {
        poll(Step::Columns, cancel)?;
        let role = header_role(&header);
        let sample = sample_position(&data, col, role.as_ref(), cancel)?;
        columns.push(ColumnPreview {
            col,
            offset: col - a.col,
            hidden: data.hidden_columns.contains(&col),
            role,
            sample_mismatch: false,
            header,
            sample,
        });
    }
    let mut suggested = Vec::new();
    let mut combined = columns
        .iter()
        .filter(|c| c.header.eq_ignore_ascii_case("data"));
    let data_offset = combined
        .next()
        .map(|c| c.offset)
        .filter(|_| combined.next().is_none());
    for (i, c) in columns.iter().enumerate() {
        poll(Step::Columns, cancel)?;
        if c.header.is_empty()
            || c.header.eq_ignore_ascii_case("data")
            || columns[..i].iter().chain(&columns[i + 1..]).any(|d| {
                d.header.eq_ignore_ascii_case(&c.header) || (c.role.is_some() && d.role == c.role)
            })
        {
            continue;
        }
        let role = c.role.clone().unwrap_or_else(|| {
            Role::Custom(Custom {
                title: c.header.clone(),
                level: Level::Option,
                selected: false,
            })
        });
        suggested.push(Assignment {
            radix: if role == Role::Value {
                Radix::Binary
            } else {
                Radix::Auto
            },
            role,
            header: c.header.clone(),
            offset: c.offset,
            source: Source::Display,
            blank: Blank::Empty,
        });
    }
    for a in &suggested {
        let c = &mut columns[a.offset as usize];
        if let Some(value) = c.sample.and_then(|p| data.cell(p)) {
            c.sample_mismatch = !compatible(a, value);
        }
    }
    book.verify(&stop)?;
    Ok(Inspection {
        area,
        data,
        columns,
        suggested,
        data_offset,
    })
}

// Check the shape of a representative value. Full interpretation, including
// width and ambiguity of unmarked numbers, belongs to the confirmed mapping.
fn compatible(a: &Assignment, c: &Cell) -> bool {
    if matches!(a.role, Role::Custom(_) | Role::Description) {
        return true;
    }
    if matches!(c.value, Stored::Blank | Stored::Error(_))
        || (a.source == Source::Display && c.display == Display::Unknown)
    {
        return false;
    }
    let text = match a.source {
        Source::Display => display(c),
        Source::Stored => raw(c),
    }
    .trim();
    match &a.role {
        Role::Bit => parse::bits(text, 32).is_some(),
        Role::Name | Role::Option => matches!(c.value, Stored::Text(_)) && !text.is_empty(),
        Role::Address => {
            parse::address(text, &a.radix).is_some()
                || (a.radix == Radix::Auto
                    && !text.is_empty()
                    && text.bytes().all(|b| b.is_ascii_hexdigit()))
        }
        Role::Value => text.split('/').all(|part| {
            let part = part.trim();
            !part.is_empty()
                && (parse::address(part, &a.radix).is_some()
                    || (matches!(a.radix, Radix::Binary | Radix::Auto)
                        && part.bytes().all(|b| matches!(b, b'0' | b'1' | b'x' | b'X')))
                    || (a.radix == Radix::Auto && part.bytes().all(|b| b.is_ascii_digit())))
        }),
        _ => true,
    }
}

impl Inspection {
    /// Compare only when requested. Do not silently take the first duplicate or
    /// bind a different header at a formerly matching position.
    pub fn compare(&self, template: &Template, cancel: Cancel) -> Result<Vec<ColumnMatch>> {
        if template.columns.len() > 512 {
            return Err(Failure::Limit("columns"));
        }
        template.validate(&|| cancel(Step::Columns))?;
        let mut changes = Vec::new();
        for a in &template.columns {
            poll(Step::Columns, cancel)?;
            let name = a.header.trim();
            let matches: Vec<_> = self
                .columns
                .iter()
                .filter(|c| {
                    if name.is_empty() {
                        c.role.as_ref() == Some(&a.role)
                    } else {
                        c.header.eq_ignore_ascii_case(name)
                    }
                })
                .collect();
            let status = match matches.as_slice() {
                [] => MatchStatus::Missing,
                [c] => {
                    // An explicitly mapped header (e.g. Data as Value) can
                    // have a different merge policy from the suggested role.
                    let position = if c.role.as_ref() == Some(&a.role) {
                        c.sample
                    } else {
                        sample_position(&self.data, c.col, Some(&a.role), cancel)?
                    };
                    let sample = position.and_then(|p| self.data.cell(p));
                    if sample.is_some_and(|value| !compatible(a, value)) {
                        MatchStatus::SampleMismatch
                    } else if c.offset == a.offset {
                        MatchStatus::Matched
                    } else {
                        MatchStatus::Moved
                    }
                }
                _ => MatchStatus::Ambiguous,
            };
            let candidates = matches.iter().map(|c| c.offset).collect();
            changes.push(ColumnMatch {
                offset: a.offset,
                candidates,
                status,
            });
        }
        poll(Step::Columns, cancel)?;
        Ok(changes)
    }

    /// Explicitly accept the comparison or cancel. Only optional assignments can
    /// be skipped. The returned mapping is independent of the original template.
    pub fn review(
        &self,
        template: &Template,
        skip: &[u32],
        confirm: impl FnOnce(&[ColumnMatch]) -> bool,
        cancel: Cancel,
    ) -> Result<Vec<Assignment>> {
        let changes = self.compare(template, cancel)?;
        if !confirm(&changes) {
            return Err(Failure::Cancelled);
        }
        let mut proposed = Template {
            kind: Kind::ParseTemplate,
            format_version: 1,
            name: template.name.clone(),
            columns: Vec::new(),
        };
        if skip.len() > changes.len() {
            return Err(Failure::Invalid("skip"));
        }
        for (a, diff) in template.columns.iter().zip(changes) {
            poll(Step::Columns, cancel)?;
            if skip.contains(&a.offset) && matches!(a.role, Role::Custom(_) | Role::Description) {
                continue;
            }
            if !matches!(diff.status, MatchStatus::Matched | MatchStatus::Moved) {
                return Err(Failure::Invalid("columns.review"));
            }
            let mut assignment = a.clone();
            assignment.offset = diff.candidates[0];
            if assignment.header.trim().is_empty() {
                let actual = self
                    .columns
                    .get(assignment.offset as usize)
                    .ok_or(Failure::Invalid("column offset"))?;
                assignment.header.clone_from(&actual.header);
            }
            proposed.columns.push(assignment);
        }
        if proposed.columns.len() + skip.len() != template.columns.len() {
            return Err(Failure::Invalid("skip"));
        }
        proposed.validate(&|| cancel(Step::Columns))?;
        Ok(proposed.columns)
    }

    /// Report neutral non-black, non-white colors on selected cells. This view
    /// never edits rows, assignments or the set of data supplied for extraction.
    pub fn gray(&self, filter: Gray, cancel: Cancel) -> Result<Vec<Position>> {
        fn gray(c: Color) -> bool {
            matches!(c, Color::Rgb(n) if n != 0 && n != 0xffffff && n.is_multiple_of(0x010101))
        }
        let mut positions = Vec::new();
        let rect = self.data.area;
        for row in rect.first.row..=rect.last.row {
            poll(Step::Columns, cancel)?;
            for col in rect.first.col..=rect.last.col {
                let p = Position { row, col };
                let c = self.data.cell(p).ok_or(Failure::Invalid("cell"))?;
                let (bg, fg) = (c.style.background, c.style.foreground);
                let text = gray(fg) || c.fragments.iter().any(|part| gray(part.style.foreground));
                if match filter {
                    Gray::Background => gray(bg),
                    Gray::Foreground => text,
                    Gray::Both => gray(bg) && text,
                    Gray::Unknown => {
                        bg == Color::Unknown
                            || fg == Color::Unknown
                            || c.fragments
                                .iter()
                                .any(|part| part.style.foreground == Color::Unknown)
                    }
                } {
                    positions.push(p);
                }
            }
        }
        poll(Step::Columns, cancel)?;
        Ok(positions)
    }
}
