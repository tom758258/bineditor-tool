//! Read-only evaluation of validated definitions against confirmed binary layouts.
use crate::{lookup, validate::address, *};
use std::{collections::BTreeMap, mem::size_of, sync::Arc};

/// A complete storage unit is needed even when only one byte contributes bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadUnit {
    pub offset: u64,
    pub bytes: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceBit<'a> {
    pub byte: u64,
    pub bit: u8,
    pub feature: &'a str,
    pub space: &'a str,
    pub logical_address: &'a str,
    pub logical_bit: u8,
    pub target_bit: Option<u16>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    Unmapped,
    IncompleteRead,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequiredUnit {
    pub address: lookup::Address,
    pub unit: Option<ReadUnit>,
    pub unavailable: Option<Unavailable>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    pub value: Option<lookup::Match>,
    pub units: Vec<RequiredUnit>,
    pub mapping_ready: bool,
}
impl Evaluation {
    pub fn location_ready(&self) -> bool {
        self.mapping_ready && self.units.iter().all(|u| u.unavailable.is_none())
    }
}

#[derive(Clone, Copy)]
struct Record {
    byte: u64,
    bit: u8,
    feature: usize,
    segment: usize,
    pair: usize,
}

/// Share the immutable definition and the caller's confirmed layouts. The
/// reverse index stores only defined source bits, never the intervening bytes.
pub struct Index {
    table: Arc<Table>,
    layouts: Arc<[Layout]>,
    bits: Vec<Record>,
}

impl Index {
    /// Index budget is the retained source-bit allocation, supplied by the
    /// caller's shared memory allowance. No result is published on failure.
    pub fn new(
        table: Arc<Table>,
        layouts: Arc<[Layout]>,
        budget: usize,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Self> {
        table.validate(cancel)?;
        for (i, layout) in layouts.iter().enumerate() {
            poll(cancel)?;
            check(
                !layouts[..i].iter().any(|l| l.space == layout.space),
                "layouts.space",
            )?;
            let space = table
                .spaces
                .iter()
                .find(|s| s.id == layout.space)
                .ok_or(Error::Invalid("layouts.space"))?;
            layout.validate(space.valid_bits)?;
        }
        let mut count = 0usize;
        for feature in &table.features {
            poll(cancel)?;
            for s in &feature.segments {
                poll(cancel)?;
                if mapped(&layouts, s)?.is_some() {
                    count = count
                        .checked_add(s.source_bits.len())
                        .ok_or(Error::Limit("binary.index"))?;
                    check_budget(count, budget)?;
                }
            }
        }
        let mut bits = Vec::new();
        bits.try_reserve_exact(count)
            .map_err(|_| Error::Limit("binary.index"))?;
        check_budget(bits.capacity(), budget)?;
        for (feature, f) in table.features.iter().enumerate() {
            for (segment, s) in f.segments.iter().enumerate() {
                poll(cancel)?;
                let Some((l, unit, _)) = mapped(&layouts, s)? else {
                    continue;
                };
                for (i, &logical_bit) in s.source_bits.iter().enumerate() {
                    let p = l.lsb + logical_bit;
                    let byte = if l.endian == Some(Endian::Be) {
                        l.bytes - 1 - p / 8
                    } else {
                        p / 8
                    };
                    bits.push(Record {
                        byte: unit.offset + u64::from(byte),
                        bit: p % 8,
                        feature,
                        segment,
                        pair: i,
                    });
                }
            }
        }
        poll(cancel)?;
        bits.sort_unstable_by_key(|r| (r.byte, r.feature, r.bit, r.segment, r.pair));
        poll(cancel)?;
        Ok(Self {
            table,
            layouts,
            bits,
        })
    }

    pub fn allocated_bytes(&self) -> usize {
        self.bits.capacity() * size_of::<Record>()
    }

    /// Sources on a physical byte, retaining distinct logical identities.
    pub fn source_bits(&self, byte: u64) -> impl Iterator<Item = SourceBit<'_>> {
        self.records(byte).iter().map(|r| self.source(r))
    }

    fn records(&self, byte: u64) -> &[Record] {
        let start = self.bits.partition_point(|b| b.byte < byte);
        let end = self.bits.partition_point(|b| b.byte <= byte);
        &self.bits[start..end]
    }

    fn source(&self, r: &Record) -> SourceBit<'_> {
        let f = &self.table.features[r.feature];
        let s = &f.segments[r.segment];
        SourceBit {
            byte: r.byte,
            bit: r.bit,
            feature: &f.id,
            space: &s.space,
            logical_address: s.address.as_deref().expect("indexed address"),
            logical_bit: s.source_bits[r.pair],
            target_bit: s.target_bits.as_ref().map(|t| t[r.pair]),
        }
    }

    /// Each feature appears once with its physical mask; optional bit filter
    /// selects matching features but keeps their full mask on that byte.
    pub fn reverse(&self, byte: u64, bit: Option<u8>) -> impl Iterator<Item = (&str, u8)> + '_ {
        self.records(byte)
            .chunk_by(|a, b| a.feature == b.feature)
            .filter_map(move |group| {
                let mask = group.iter().fold(0u8, |m, b| m | 1 << b.bit);
                if bit.is_none_or(|b| b < 8 && mask & (1 << b) != 0) {
                    Some((self.table.features[group[0].feature].id.as_str(), mask))
                } else {
                    None
                }
            })
    }

    /// Exact contributing positions, independent of the full units required
    /// for reading. Check `Evaluation::location_ready` before using them.
    pub fn feature_sources(&self, id: &str) -> impl Iterator<Item = SourceBit<'_>> {
        let feature = self.table.features.iter().position(|f| f.id == id);
        self.bits
            .iter()
            .filter(move |b| Some(b.feature) == feature)
            .map(|r| self.source(r))
    }

    /// Plan and optionally evaluate a single feature. Pass None for every read
    /// to obtain the required ranges without accessing data. Supply only exact,
    /// complete units from the current snapshot; short units remain unknown.
    pub fn evaluate<'data>(
        &self,
        id: &str,
        mut read: impl FnMut(ReadUnit) -> Option<&'data [u8]>,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Evaluation> {
        poll(cancel)?;
        let feature = self
            .table
            .features
            .iter()
            .find(|f| f.id == id)
            .ok_or(Error::Invalid("target"))?;
        let mapping_ready = lookup::address_ready(&self.table, feature);
        let mut units = Vec::new();
        let mut values = BTreeMap::new();
        for group in lookup::addresses(&self.table, feature) {
            poll(cancel)?;
            let layout = self.layouts.iter().find(|l| l.space == group.address.space);
            let unit = layout
                .map(|l| unit(l, &group.address.address))
                .transpose()?
                .flatten();
            let unavailable = match (layout, unit) {
                (Some(l), Some(u)) => {
                    if let Some(data) = read(u).filter(|d| d.len() == usize::from(u.bytes)) {
                        let value = decode(l, group.width, data);
                        values.insert(group.address.clone(), value);
                        None
                    } else {
                        Some(Unavailable::IncompleteRead)
                    }
                }
                _ => Some(Unavailable::Unmapped),
            };
            units.push(RequiredUnit {
                address: group.address,
                unit,
                unavailable,
            });
        }
        let value = if feature.width.is_some() {
            Some(lookup::address_values(&self.table, feature, &values)?)
        } else {
            None
        };
        poll(cancel)?;
        Ok(Evaluation {
            value,
            units,
            mapping_ready,
        })
    }
}

fn check_budget(count: usize, budget: usize) -> Result<()> {
    if count
        .checked_mul(size_of::<Record>())
        .is_none_or(|n| n > budget)
    {
        return Err(Error::Limit("binary.index"));
    }
    Ok(())
}

fn mapped<'a>(
    layouts: &'a [Layout],
    segment: &'a Segment,
) -> Result<Option<(&'a Layout, ReadUnit, &'a str)>> {
    let Some(a) = segment.address.as_deref() else {
        return Ok(None);
    };
    let Some(l) = layouts.iter().find(|l| l.space == segment.space) else {
        return Ok(None);
    };
    Ok(unit(l, a)?.map(|unit| (l, unit, a)))
}

// Layout validation ensures step/stride/storage and the inclusive tail are valid.
fn unit(l: &Layout, logical: &str) -> Result<Option<ReadUnit>> {
    let (a, first, last) = (address(logical)?, address(&l.first)?, address(&l.last)?);
    if a < first || a > last || !(a - first).is_multiple_of(l.step) {
        return Ok(None);
    }
    let offset = ((a - first) / l.step)
        .checked_mul(l.stride)
        .and_then(|i| address(&l.file_start).ok()?.checked_add(i))
        .ok_or(Error::Invalid("layouts.end"))?;
    Ok(Some(ReadUnit {
        offset,
        bytes: l.bytes,
    }))
}

fn decode(layout: &Layout, valid_bits: u8, data: &[u8]) -> u32 {
    let mut word = 0u32;
    for (i, &byte) in data.iter().enumerate() {
        let position = if layout.endian == Some(Endian::Be) {
            data.len() - 1 - i
        } else {
            i
        };
        word |= u32::from(byte) << (position * 8);
    }
    (word >> layout.lsb) & (u32::MAX >> (32 - valid_bits))
}
