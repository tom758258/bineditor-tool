//! Per-tab address, selection and viewport state. No byte storage is duplicated here.
use crate::i18n::Message;
use bineditor_tool_core::{AddressUnit, ByteRange, Error};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Selection {
    pub anchor: u64,
    pub cursor: u64,
}
impl Selection {
    pub fn single(byte: u64) -> Self {
        Self {
            anchor: byte,
            cursor: byte,
        }
    }
    pub fn range(self) -> ByteRange {
        ByteRange::inclusive(self.anchor.min(self.cursor), self.anchor.max(self.cursor))
            .expect("in-document selection")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Move {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    First,
    Last,
    PageUp,
    PageDown,
}

#[derive(Debug, Clone)]
pub(crate) struct Position {
    pub bounds: ByteRange,
    pub unit: AddressUnit,
    pub selection: Option<Selection>,
    selection_revision: u64,
    pub top: u64,
    pub row_bytes: u64,
    pub horizontal: f32,
    pub reveal_column: bool,
}
impl Position {
    pub fn new(bounds: ByteRange) -> Self {
        Self {
            bounds,
            unit: AddressUnit::Byte,
            selection: (!bounds.is_empty()).then(|| Selection::single(bounds.start())),
            selection_revision: 0,
            top: bounds.start() / 16,
            row_bytes: 16,
            horizontal: 0.0,
            reveal_column: false,
        }
    }
    /// Record every actual selection transition, including multiple input
    /// events in one frame. Scrolling and layout changes are not selections.
    pub fn set_selection(&mut self, selection: Option<Selection>) {
        if self.selection != selection {
            self.selection = selection;
            self.selection_revision = self.selection_revision.wrapping_add(1);
        }
    }
    pub fn selection_revision(&self) -> u64 {
        self.selection_revision
    }
    /// Adopt committed bounds before displaying any new selection or cursor.
    /// Clamp both endpoints independently to retain a reverse selection.
    pub fn set_bounds(&mut self, bounds: ByteRange, visible: u64) {
        let previous = self.bounds;
        self.bounds = bounds;
        self.top = self.top.clamp(self.first_row(), self.max_top(visible));
        if bounds.is_empty() {
            self.set_selection(None);
            self.horizontal = 0.0;
            self.reveal_column = false;
            return;
        }
        let clamp = |byte: u64| byte.clamp(bounds.start(), bounds.end() - 1);
        self.set_selection(Some(match self.selection {
            Some(selection) => Selection {
                anchor: clamp(selection.anchor),
                cursor: clamp(selection.cursor),
            },
            None => Selection::single(bounds.start()),
        }));
        // A newly nonempty document starts at its first real Byte.
        if previous.is_empty() {
            self.reveal(bounds.start(), visible);
            self.reveal_column = true;
        }
    }
    pub fn contains(&self, byte: u64) -> bool {
        byte >= self.bounds.start() && byte < self.bounds.end()
    }
    pub fn change_row_bytes(&mut self, row_bytes: u64, visible: u64) {
        if self.row_bytes == row_bytes || !matches!(row_bytes, 16 | 32) {
            return;
        }
        let old_top = self.top.saturating_mul(self.row_bytes);
        let was_visible = self.selection.is_some_and(|s| {
            s.cursor / self.row_bytes >= self.top
                && s.cursor / self.row_bytes < self.top.saturating_add(visible)
        });
        self.row_bytes = row_bytes;
        self.top = (old_top / row_bytes).clamp(self.first_row(), self.max_top(visible));
        self.horizontal = 0.;
        if was_visible && let Some(s) = self.selection {
            self.reveal(s.cursor, visible);
            self.reveal_column = true;
        }
    }
    pub fn first_row(&self) -> u64 {
        self.bounds.start() / self.row_bytes
    }
    pub fn last_row(&self) -> u64 {
        if self.bounds.is_empty() {
            self.first_row()
        } else {
            (self.bounds.end() - 1) / self.row_bytes
        }
    }
    pub fn row_count(&self) -> u64 {
        if self.bounds.is_empty() {
            0
        } else {
            self.last_row() - self.first_row() + 1
        }
    }
    pub fn max_top(&self, visible: u64) -> u64 {
        self.last_row()
            .saturating_sub(visible.saturating_sub(1))
            .max(self.first_row())
    }
    pub fn scroll(&mut self, rows: i64, visible: u64) {
        self.top = self
            .top
            .saturating_add_signed(rows)
            .clamp(self.first_row(), self.max_top(visible));
    }
    pub fn reveal(&mut self, byte: u64, visible: u64) {
        let row = byte / self.row_bytes;
        if row < self.top {
            self.top = row;
        } else if row >= self.top.saturating_add(visible) {
            self.top = row.saturating_sub(visible.saturating_sub(1));
        }
        self.top = self.top.clamp(self.first_row(), self.max_top(visible));
    }
    pub fn choose(&mut self, byte: u64, extend: bool, visible: u64) {
        if !self.contains(byte) {
            return;
        }
        self.set_selection(Some(Selection {
            anchor: if extend {
                self.selection.map_or(byte, |s| s.anchor)
            } else {
                byte
            },
            cursor: byte,
        }));
        self.reveal(byte, visible);
    }
    pub fn choose_selection(&mut self, selection: Selection, visible: u64) {
        if !self.contains(selection.anchor) || !self.contains(selection.cursor) {
            return;
        }
        self.set_selection(Some(selection));
        self.reveal(selection.cursor, visible);
    }
    pub fn choose_range(&mut self, range: ByteRange, visible: u64) {
        if range.is_empty() {
            return;
        }
        self.choose_selection(
            Selection {
                anchor: range.start(),
                cursor: range.end() - 1,
            },
            visible,
        );
    }
    pub fn choose_group(&mut self, byte: u64, visible: u64) {
        if !self.contains(byte) {
            return;
        }
        let g = self.unit.display_address(byte).address;
        if let Ok(r) = self.bounds.displayed_groups(self.unit, g, g) {
            self.choose_range(r, visible)
        }
    }
    pub fn all(&mut self, visible: u64) {
        self.choose_range(self.bounds, visible);
    }
    pub fn collapse(&mut self) {
        if let Some(s) = self.selection {
            self.set_selection(Some(Selection::single(s.cursor)))
        }
    }
    pub fn key(&mut self, m: Move, extend: bool, visible: u64) {
        let Some(s) = self.selection.filter(|_| !self.bounds.is_empty()) else {
            return;
        };
        let p = s.cursor;
        let col = p % self.row_bytes;
        let row = p / self.row_bytes;
        let next = match m {
            Move::Left => p.saturating_sub(1),
            Move::Right => p.saturating_add(1),
            Move::Up => p.saturating_sub(self.row_bytes),
            Move::Down => p.saturating_add(self.row_bytes),
            Move::Home => p / self.row_bytes * self.row_bytes,
            Move::End => p / self.row_bytes * self.row_bytes + (self.row_bytes - 1),
            Move::First => self.bounds.start(),
            Move::Last => self.bounds.end() - 1,
            Move::PageUp => row
                .saturating_sub(visible)
                .max(self.first_row())
                .saturating_mul(self.row_bytes)
                .saturating_add(col),
            Move::PageDown => row
                .saturating_add(visible)
                .min(self.last_row())
                .saturating_mul(self.row_bytes)
                .saturating_add(col),
        }
        .clamp(self.bounds.start(), self.bounds.end() - 1);
        self.choose(next, extend, visible);
        self.reveal_column = true;
    }
    pub fn visible_range(&self, rows: u64) -> ByteRange {
        if self.bounds.is_empty() {
            return self.bounds;
        }
        let start = (self.top * self.row_bytes).max(self.bounds.start());
        let end = self
            .top
            .saturating_add(rows)
            .saturating_mul(self.row_bytes)
            .min(self.bounds.end());
        ByteRange::new(start, end.max(start)).expect("bounded rows")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Radix {
    Hex,
    Dec,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AddressMode {
    Display,
    Byte,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpanMode {
    End,
    Length,
}

pub(crate) fn parse(input: &str, radix: Radix) -> Result<u64, Message> {
    let s = input.trim();
    let (s, base) = match radix {
        Radix::Hex => (
            s.strip_prefix("0x")
                .or_else(|| s.strip_prefix("0X"))
                .unwrap_or(s),
            16,
        ),
        Radix::Dec => (s, 10),
    };
    if s.is_empty()
        || !s
            .chars()
            .all(|c| c.is_ascii_hexdigit() && (base == 16 || c.is_ascii_digit()))
    {
        return Err(msg!("無效數字", "Invalid number"));
    }
    u64::from_str_radix(s, base).map_err(|_| msg!("數值溢位", "Number overflow"))
}
pub(crate) fn jump(
    bounds: ByteRange,
    unit: AddressUnit,
    mode: AddressMode,
    address: u64,
) -> Result<u64, Error> {
    let byte = if mode == AddressMode::Byte {
        address
    } else {
        unit.group_start(address).map_err(|_| Error::Overflow)?
    };
    if byte < bounds.start() || byte >= bounds.end() {
        return Err(Error::InvalidRange);
    }
    Ok(byte)
}
pub(crate) fn select(
    bounds: ByteRange,
    unit: AddressUnit,
    mode: AddressMode,
    span: SpanMode,
    start: u64,
    end_or_len: u64,
) -> Result<ByteRange, Error> {
    let last = match span {
        SpanMode::End => end_or_len,
        SpanMode::Length => start
            .checked_add(end_or_len.checked_sub(1).ok_or(Error::InvalidRange)?)
            .ok_or(Error::Overflow)?,
    };
    if mode == AddressMode::Display {
        return bounds.displayed_groups(unit, start, last);
    }
    let r = ByteRange::inclusive(start, last)?;
    if r.start() < bounds.start() || r.end() > bounds.end() {
        return Err(Error::OutOfBounds {
            requested: r,
            bounds,
        });
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn range(a: u64, b: u64) -> ByteRange {
        ByteRange::new(a, b).unwrap()
    }
    #[test]
    fn tail_groups_and_precise_selection() {
        let mut p = Position::new(range(0, 10));
        p.unit = AddressUnit::FourBytes;
        assert_eq!(jump(p.bounds, p.unit, AddressMode::Display, 2).unwrap(), 8);
        assert_eq!(
            select(p.bounds, p.unit, AddressMode::Display, SpanMode::End, 1, 2).unwrap(),
            range(4, 10)
        );
        p.choose_group(9, 2);
        assert_eq!(p.selection.unwrap().range(), range(8, 10));
        assert!(select(p.bounds, p.unit, AddressMode::Display, SpanMode::End, 0, 3).is_err());
        let e = range(0x1003, 0x1007);
        assert!(jump(e, p.unit, AddressMode::Display, 0x400).is_err());
        assert_eq!(
            select(e, p.unit, AddressMode::Display, SpanMode::End, 0x400, 0x401).unwrap(),
            e
        );
    }
    #[test]
    fn empty_rows_and_large_integer_positions() {
        for (n, rows) in [(0, 0), (1, 1), (15, 1), (16, 1), (17, 2), (18, 2), (33, 3)] {
            let p = Position::new(range(0, n));
            assert_eq!(p.row_count(), rows);
            assert_eq!(p.selection.is_none(), n == 0)
        }
        let mut p = Position::new(range(0, 0x1_0000_0011));
        p.choose(0xffff_ffff, false, 1);
        p.key(Move::Right, true, 1);
        assert_eq!(
            p.selection.unwrap().range(),
            range(0xffff_ffff, 0x1_0000_0001)
        );
        assert_eq!(p.top, 0x1000_0000);
        p.key(Move::Last, false, 1);
        assert_eq!(p.selection.unwrap().cursor, 0x1_0000_0010);
        assert_eq!(p.visible_range(1), range(0x1_0000_0010, 0x1_0000_0011));
        p.key(Move::Right, false, 1);
        assert_eq!(p.selection.unwrap().cursor, 0x1_0000_0010);
    }
    #[test]
    fn committed_length_changes_keep_real_cursor_and_reverse_selection() {
        let mut p = Position::new(range(0, 18));
        p.unit = AddressUnit::FourBytes;
        p.choose_selection(
            Selection {
                anchor: 17,
                cursor: 15,
            },
            1,
        );
        assert_eq!(p.selection.unwrap().range(), range(15, 18));

        p.set_bounds(range(0, 20), 1);
        p.choose_selection(
            Selection {
                anchor: 19,
                cursor: 17,
            },
            1,
        );
        assert_eq!(
            p.selection,
            Some(Selection {
                anchor: 19,
                cursor: 17
            })
        );
        assert_eq!(p.selection.unwrap().range(), range(17, 20));
        assert_eq!(p.top, 1);

        // Undo a tail operation while its removed bytes were selected.
        p.set_bounds(range(0, 16), 1);
        assert_eq!(p.selection, Some(Selection::single(15)));
        assert_eq!(p.top, 0);
        assert_eq!(p.visible_range(1), range(0, 16));

        p.horizontal = 120.0;
        p.set_bounds(range(0, 0), 1);
        assert_eq!(p.selection, None);
        assert_eq!(p.visible_range(1), range(0, 0));
        assert_eq!(p.horizontal, 0.0);
        p.key(Move::Last, false, 1);
        p.choose_range(range(0, 0), 1);
        assert_eq!(p.selection, None);

        p.set_bounds(range(0, 1), 1);
        assert_eq!(p.selection, Some(Selection::single(0)));
        assert_eq!(p.unit, AddressUnit::FourBytes);
        assert_eq!(p.visible_range(1), range(0, 1));
        p.choose_selection(
            Selection {
                anchor: 1,
                cursor: 0,
            },
            1,
        );
        assert_eq!(p.selection, Some(Selection::single(0)));
    }
    #[test]
    fn range_lengths_and_invalid_numbers() {
        let b = range(0, 16384);
        let u = AddressUnit::TwoBytes;
        assert_eq!(
            select(b, u, AddressMode::Display, SpanMode::Length, 0x1000, 256).unwrap(),
            range(0x2000, 0x2200)
        );
        assert_eq!(
            select(b, u, AddressMode::Byte, SpanMode::Length, 3, 4).unwrap(),
            range(3, 7)
        );
        for s in ["", "-1", "+1", "NaN", "0x", "1_0", "10000000000000000"] {
            assert!(parse(s, Radix::Hex).is_err(), "{s}")
        }
        assert_eq!(parse("0xA5", Radix::Hex), Ok(165));
        assert_eq!(parse("256", Radix::Dec), Ok(256));
        for (a, z) in [(3, 0), (u64::MAX, 2)] {
            assert!(select(b, u, AddressMode::Byte, SpanMode::Length, a, z).is_err());
        }
        assert!(select(b, u, AddressMode::Byte, SpanMode::End, 6, 3).is_err());
    }
    #[test]
    fn reverse_anchor_crosses_and_shrinks() {
        let mut p = Position::new(range(0, 18));
        p.choose(15, false, 1);
        p.key(Move::Right, true, 1);
        p.key(Move::Right, true, 1);
        assert_eq!(p.selection.unwrap().range(), range(15, 18));
        p.choose(17, false, 1);
        p.choose(15, true, 1);
        assert_eq!(
            p.selection.unwrap(),
            Selection {
                anchor: 17,
                cursor: 15
            }
        );
        p.choose(17, true, 1);
        assert_eq!(p.selection.unwrap().range(), range(17, 18));
    }
}
