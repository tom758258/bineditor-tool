//! Manual trial values, independent of any binary file or physical layout.
use crate::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Address {
    pub space: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressInput {
    pub address: Address,
    pub width: u8,
    pub pairs: Vec<(u8, Option<u16>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Most significant bit first. Unknown (or unpaired) bits use '?'.
    pub bits: String,
    pub active: Option<String>,
    pub pending: Vec<String>,
}

/// Binary input must be the exact width, not a wildcard rule.
/// Hex and decimal accept explicit unsigned integers with leading zeroes.
pub fn value(raw: &str, radix: Radix, width: u16) -> Result<String> {
    let width = usize::from(width);
    let raw = raw.trim();
    check(width > 0 && !raw.is_empty(), "lookup.value")?;
    if radix == Radix::Binary {
        let raw = raw
            .strip_prefix("0b")
            .or_else(|| raw.strip_prefix("0B"))
            .unwrap_or(raw);
        check(
            raw.len() == width && raw.bytes().all(|b| matches!(b, b'0' | b'1')),
            "lookup.value",
        )?;
        return Ok(raw.to_owned());
    }
    let (raw, base) = match radix {
        Radix::Hex => (
            raw.strip_prefix("0x")
                .or_else(|| raw.strip_prefix("0X"))
                .unwrap_or(raw),
            16,
        ),
        Radix::Decimal => (
            raw.strip_prefix("0d")
                .or_else(|| raw.strip_prefix("0D"))
                .unwrap_or(raw),
            10,
        ),
        _ => return Err(Error::Invalid("lookup.radix")),
    };
    check(
        !raw.is_empty() && raw.len() <= Codec::default().string_bytes,
        "lookup.value",
    )?;
    let mut words = vec![0u32; width.div_ceil(32)];
    // Hex can be converted linearly; decimal bounds work on unusual giant widths.
    if base == 16 {
        for (n, b) in raw.bytes().rev().enumerate() {
            let digit = (b as char)
                .to_digit(16)
                .ok_or(Error::Invalid("lookup.value"))?;
            if n / 8 >= words.len() {
                check(digit == 0, "lookup.width")?;
            } else {
                words[n / 8] |= digit << (n % 8 * 4);
            }
        }
    } else {
        let raw = raw.trim_start_matches('0');
        check(
            raw.len().saturating_mul(words.len()) <= 1 << 20,
            "lookup.width",
        )?;
        for b in raw.bytes() {
            let mut carry = (b as char)
                .to_digit(10)
                .ok_or(Error::Invalid("lookup.value"))? as u64;
            for word in &mut words {
                carry += u64::from(*word) * 10;
                *word = carry as u32;
                carry >>= 32;
            }
            check(carry == 0, "lookup.width")?;
        }
    }
    if !width.is_multiple_of(32) {
        check(
            words.last().copied().unwrap_or_default() >> (width % 32) == 0,
            "lookup.width",
        )?;
    }
    Ok((0..width)
        .rev()
        .map(|bit| {
            if words[bit / 32] & (1 << (bit % 32)) == 0 {
                '0'
            } else {
                '1'
            }
        })
        .collect())
}

pub fn address_value(raw: &str, radix: Radix, width: u8) -> Result<u32> {
    check((1..=32).contains(&width), "lookup.width")?;
    let bits = value(raw, radix, u16::from(width))?;
    u32::from_str_radix(&bits, 2).map_err(|_| Error::Invalid("lookup.value"))
}

/// On a validated snapshot, describe each logical address once.
pub fn addresses(table: &Table, feature: &Feature) -> Vec<AddressInput> {
    let mut groups = BTreeMap::<Address, AddressInput>::new();
    for segment in &feature.segments {
        let Some(address) = &segment.address else {
            continue;
        };
        let Some(space) = table.spaces.iter().find(|s| s.id == segment.space) else {
            continue;
        };
        let key = Address {
            space: space.id.clone(),
            address: address.clone(),
        };
        let group = groups.entry(key.clone()).or_insert(AddressInput {
            address: key,
            width: space.valid_bits,
            pairs: vec![],
        });
        for (i, &source) in segment.source_bits.iter().enumerate() {
            group.pairs.push((
                source,
                segment
                    .target_bits
                    .as_ref()
                    .and_then(|bits| bits.get(i))
                    .copied(),
            ));
        }
    }
    groups.into_values().collect()
}

pub fn address_ready(table: &Table, feature: &Feature) -> bool {
    !table.reviews.iter().any(|r| {
        r.status == Status::Pending
            && r.column == Column::Mapping
            && r.target.as_ref() == Some(&feature.id)
    }) && feature.mapping_complete()
}

pub fn feature_value(table: &Table, feature: &Feature, raw: &str, radix: Radix) -> Result<Match> {
    let width = feature.width.ok_or(Error::Invalid("lookup.width"))?;
    Ok(resolve(table, feature, value(raw, radix, width)?))
}

pub fn address_values(
    table: &Table,
    feature: &Feature,
    input: &BTreeMap<Address, u32>,
) -> Result<Match> {
    let width = usize::from(feature.width.ok_or(Error::Invalid("lookup.width"))?);
    check(width != 0, "lookup.width")?;
    let mut bits = vec![b'?'; width];
    for group in addresses(table, feature) {
        let Some(&n) = input.get(&group.address) else {
            continue;
        };
        check(
            group.width == 32 || n < (1u32 << group.width),
            "lookup.width",
        )?;
        for (source, target) in group.pairs {
            if let Some(target) = target {
                let i = width
                    .checked_sub(usize::from(target) + 1)
                    .ok_or(Error::Invalid("lookup.width"))?;
                check(source < group.width, "lookup.width")?;
                bits[i] = if n & (1u32 << source) != 0 {
                    b'1'
                } else {
                    b'0'
                };
            }
        }
    }
    // Even if a repaired/intermediate mapping has every bit, a still-pending
    // mapping is not an accepted complete address interpretation.
    let bits = String::from_utf8(bits).unwrap();
    if address_ready(table, feature) {
        Ok(resolve(table, feature, bits))
    } else {
        // A complete but unresolved mapping cannot display a complete value.
        let bits = if bits.contains('?') {
            bits
        } else {
            "?".repeat(width)
        };
        Ok(Match {
            bits,
            active: None,
            pending: vec![],
        })
    }
}

fn resolve(table: &Table, feature: &Feature, bits: String) -> Match {
    let mut result = Match {
        bits,
        active: None,
        pending: vec![],
    };
    if result.bits.contains('?') {
        return result;
    }
    let matches = |rule: &Rule| {
        rule.bits.len() == result.bits.len()
            && rule
                .bits
                .bytes()
                .zip(result.bits.bytes())
                .all(|(rule, bit)| rule == bit || rule == b'x')
    };
    let inactive: HashSet<_> = table
        .reviews
        .iter()
        .filter(|r| r.status == Status::Pending && r.column == Column::Rule)
        .filter_map(|r| r.target.as_deref())
        .collect();
    result.active = feature
        .options
        .iter()
        .find(|c| matches(&c.rule) && !inactive.contains(c.id.as_str()))
        .map(|c| c.id.clone());
    if result.active.is_none() {
        for review in table.reviews.iter().filter(|r| r.status == Status::Pending) {
            let rule = match &review.candidate {
                Some(Candidate::Option(c)) if review.target.as_ref() == Some(&feature.id) => {
                    Some(&c.rule)
                }
                Some(Candidate::Rule(r))
                    if feature
                        .options
                        .iter()
                        .any(|c| review.target.as_ref() == Some(&c.id)) =>
                {
                    Some(r)
                }
                _ => None,
            };
            // A current rule explicitly marked unresolved is also a candidate, never active.
            let unresolved = review.column == Column::Rule
                && rule.is_none()
                && feature
                    .options
                    .iter()
                    .any(|c| review.target.as_ref() == Some(&c.id) && matches(&c.rule));
            if unresolved || rule.is_some_and(matches) {
                result.pending.push(review.id.clone());
            }
        }
    }
    result
}
