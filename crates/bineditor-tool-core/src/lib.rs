//! Byte-address conversion, independent of the desktop or a loaded document.

/// Number of bytes represented by a displayed address (not a sequence length).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AddressUnit {
    #[default]
    Byte,
    TwoBytes,
    FourBytes,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddressError {
    InvalidUnit(u64),
    Overflow,
}

impl std::fmt::Display for AddressError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUnit(n) => write!(f, "unsupported address unit: {n} (expected 1, 2 or 4)"),
            Self::Overflow => write!(f, "byte address is outside the u64 range"),
        }
    }
}

impl std::error::Error for AddressError {}

impl TryFrom<u64> for AddressUnit {
    type Error = AddressError;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Byte),
            2 => Ok(Self::TwoBytes),
            4 => Ok(Self::FourBytes),
            n => Err(AddressError::InvalidUnit(n)),
        }
    }
}

/// A displayed address and its byte offset within the group.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DisplayAddress {
    pub address: u64,
    pub offset: u64,
}

impl AddressUnit {
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Byte => 1,
            Self::TwoBytes => 2,
            Self::FourBytes => 4,
        }
    }

    pub const fn display_address(self, byte_address: u64) -> DisplayAddress {
        DisplayAddress {
            address: byte_address / self.bytes(),
            offset: byte_address % self.bytes(),
        }
    }

    /// Length of a new document ending at the inclusive displayed address.
    pub fn inclusive_end_length(self, address: u64) -> Result<u64, AddressError> {
        address
            .checked_add(1)
            .ok_or(AddressError::Overflow)
            .and_then(|groups| self.group_start(groups))
    }

    /// Byte address of the first byte in a displayed group.
    ///
    /// Does not imply that the byte is defined or within a document.
    pub fn group_start(self, address: u64) -> Result<u64, AddressError> {
        address
            .checked_mul(self.bytes())
            .ok_or(AddressError::Overflow)
    }
}

/// Checked byte length of repeated groups; the operation validates its own
/// zero-length and document-size limits.
pub fn checked_group_length(groups: u64, bytes_per_group: u64) -> Result<u64, Error> {
    groups.checked_mul(bytes_per_group).ok_or(Error::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_length_helpers_hold_inclusive_and_overflow_contracts() {
        for unit in [
            AddressUnit::Byte,
            AddressUnit::TwoBytes,
            AddressUnit::FourBytes,
        ] {
            assert_eq!(unit.inclusive_end_length(0), Ok(unit.bytes()));
            assert_eq!(unit.inclusive_end_length(2), Ok(3 * unit.bytes()));
            assert_eq!(
                unit.inclusive_end_length(u64::MAX),
                Err(AddressError::Overflow)
            );
            assert_eq!(
                unit.inclusive_end_length(u64::MAX / unit.bytes()),
                Err(AddressError::Overflow)
            );
        }
        assert_eq!(checked_group_length(100, 3).unwrap(), 300);
        assert!(matches!(
            checked_group_length(u64::MAX, 3),
            Err(Error::Overflow)
        ));
    }

    #[test]
    fn display_units_have_exact_quotients_and_remainders() {
        for (byte, expected) in [
            (0, [(0, 0), (0, 0), (0, 0)]),
            (1, [(1, 0), (0, 1), (0, 1)]),
            (5, [(5, 0), (2, 1), (1, 1)]),
            (9, [(9, 0), (4, 1), (2, 1)]),
            (15, [(15, 0), (7, 1), (3, 3)]),
            (16, [(16, 0), (8, 0), (4, 0)]),
            (
                0xffff_ffff,
                [(0xffff_ffff, 0), (0x7fff_ffff, 1), (0x3fff_ffff, 3)],
            ),
            (
                0x1_0000_0000,
                [(0x1_0000_0000, 0), (0x8000_0000, 0), (0x4000_0000, 0)],
            ),
            (
                u64::MAX,
                [
                    (u64::MAX, 0),
                    (0x7fff_ffff_ffff_ffff, 1),
                    (0x3fff_ffff_ffff_ffff, 3),
                ],
            ),
        ] {
            for (unit, (address, offset)) in [
                AddressUnit::Byte,
                AddressUnit::TwoBytes,
                AddressUnit::FourBytes,
            ]
            .into_iter()
            .zip(expected)
            {
                let display = unit.display_address(byte);
                assert_eq!(display, DisplayAddress { address, offset });
                assert_eq!(
                    unit.group_start(display.address).unwrap() + display.offset,
                    byte
                );
            }
        }
    }

    #[test]
    fn rejects_invalid_units_and_reverse_overflow() {
        for n in [0, 3, 5, u64::MAX] {
            assert_eq!(AddressUnit::try_from(n), Err(AddressError::InvalidUnit(n)));
        }
        for n in [1, 2, 4] {
            assert_eq!(AddressUnit::try_from(n).unwrap().bytes(), n);
        }
        assert_eq!(AddressUnit::Byte.group_start(u64::MAX), Ok(u64::MAX));
        assert_eq!(
            AddressUnit::TwoBytes.group_start(u64::MAX / 2),
            Ok(u64::MAX - 1)
        );
        assert_eq!(
            AddressUnit::TwoBytes.group_start(u64::MAX / 2 + 1),
            Err(AddressError::Overflow)
        );
        assert_eq!(
            AddressUnit::FourBytes.group_start(u64::MAX / 4),
            Ok(u64::MAX - 3)
        );
        assert_eq!(
            AddressUnit::FourBytes.group_start(u64::MAX / 4 + 1),
            Err(AddressError::Overflow)
        );
    }
}

mod binary;
mod document;
mod intel_hex;
pub mod safe_output;
mod source;

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_support;

pub use document::output;
pub use document::{
    ByteRange, C_ARRAY_LIMIT, CLIPBOARD_LIMIT, COMPARISON_PAGE, Checksum, ChecksumResult,
    CompareDirection, CompareFailure, CompareFailureKind, CompareIssue, ComparePage, CompareSide,
    CompareSource, CompareSourceInfo, Comparison, Control, Document, EDIT_LIMIT, EditMode,
    EditOperation, EditPreview, EditRequest, EditResult, EditSnapshot, Error, Format, FormatChoice,
    Fragment, HEX_WORK_BUDGET, HISTORY_BYTES, HISTORY_STEPS, HexErrorKind, History, HistoryMove,
    HistorySummary, MAX_CACHED_PAGES, MAX_READ_BYTES, MemoryUsage, NoControl, OpenOptions,
    PAGE_SIZE, Permission, PreparedEdit, Progress, ReadMode, ReadStats, ReplaceFailure,
    ReplaceOutcome, ReplacePlan, ReplacePreview, ReplaceRequest, ReplacementSummary, SEARCH_PAGE,
    SearchFailure, SearchRequest, SearchResult, SearchSource, SparsePreview, Stage, StorageKind,
    TransferPlan, TransferPreview, TransferSource, cells_differ, compare, encode_c_array,
    hex_pattern_length, parse_hex_pattern, unsigned_value,
};
pub use intel_hex::{StartAddress, StartAddresses, StartRecord};
pub use source::{FileIdentity, SourceInfo};

/// An explicit choice stays attached to a physical byte, regardless of display order.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct BitChanges {
    mask: u8,
    value: u8,
}
impl BitChanges {
    pub fn get(self, bit: u8) -> Option<bool> {
        let flag = 1u8.checked_shl(bit.into())?;
        (self.mask & flag != 0).then_some(self.value & flag != 0)
    }
    pub fn set(&mut self, bit: u8, choice: Option<bool>) {
        let Some(flag) = 1u8.checked_shl(bit.into()) else {
            return;
        };
        self.mask &= !flag;
        self.value &= !flag;
        if let Some(one) = choice {
            self.mask |= flag;
            if one {
                self.value |= flag;
            }
        }
    }
    pub fn apply(self, original: u8) -> u8 {
        (original & !self.mask) | self.value
    }
}
impl Document {
    /// Unlike a selection, the displayed unit must exist in its entirety.
    pub fn editable_group(&self, byte: u64, unit: AddressUnit) -> Option<(u64, Vec<u8>)> {
        let start = unit.group_start(unit.display_address(byte).address).ok()?;
        let end = start.checked_add(unit.bytes())?;
        let bytes = (start..end)
            .map(|at| self.editable_byte(at))
            .collect::<Option<Vec<_>>>()?;
        Some((start, bytes))
    }
}
#[test]
fn absolute_bit_groups_require_all_bytes() {
    let d = Document::new_bin(7, &[0xff]).unwrap();
    assert_eq!(
        d.editable_group(5, AddressUnit::TwoBytes),
        Some((4, vec![255; 2]))
    );
    for byte in [4, 6, u64::MAX] {
        assert!(d.editable_group(byte, AddressUnit::FourBytes).is_none());
    }
    let mut c = BitChanges::default();
    c.set(7, Some(false));
    c.set(0, Some(true));
    assert_eq!(c.apply(128), 1);
    c.set(7, None);
    assert_eq!(c.apply(128), 129);
}
