use crate::{Radix, Rule, RuleKind};

// Unmarked input requires a chosen radix. A display such as "$ 88" can
// also be a currency format, so only accept its space in explicit hex mode.
fn digits<'a>(s: &'a str, radix: &Radix) -> Option<(&'a str, u32)> {
    let explicit = match radix {
        Radix::Binary => 2,
        Radix::Decimal => 10,
        Radix::Hex => 16,
        Radix::Auto => 0,
    };
    if explicit == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some((s, 16));
    }
    let (value, base) = if let Some(v) = s.strip_suffix(['h', 'H']) {
        (v, 16)
    } else if let Some(v) = s.strip_prefix('$') {
        (if explicit == 16 { v.trim_start() } else { v }, 16)
    } else if let Some(v) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        (v, 16)
    } else if let Some(v) = s.strip_prefix("0b").or_else(|| s.strip_prefix("0B")) {
        (v, 2)
    } else if let Some(v) = s.strip_prefix("0d").or_else(|| s.strip_prefix("0D")) {
        (v, 10)
    } else {
        (s, explicit)
    };
    (base != 0 && (explicit == 0 || explicit == base)).then_some((value, base))
}

fn integer(s: &str, base: u32) -> Option<u64> {
    let mut digits = s;
    if base == 10
        && let Some((whole, fraction)) = s.split_once('.')
    {
        if fraction.is_empty() || !fraction.bytes().all(|b| b == b'0') {
            return None;
        }
        digits = whole;
    }
    if digits.starts_with('+') {
        return None;
    }
    u64::from_str_radix(digits, base).ok()
}

pub(super) fn address(raw: &str, radix: &Radix) -> Option<String> {
    let (s, base) = digits(raw.trim(), radix)?;
    Some(format!("0x{:X}", integer(s, base)?))
}

// Only an ordinary descending range or a single bit supplies a known order.
// Preserve a list as written until the caller confirms destination bits.
pub(super) fn bits(raw: &str, valid: u8) -> Option<(Vec<u8>, bool)> {
    let mut s = raw.trim();
    if s.get(..3).is_some_and(|p| p.eq_ignore_ascii_case("bit")) {
        s = s[3..].trim_start();
    }
    if let Some(inner) = s.strip_prefix('[') {
        s = inner.strip_suffix(']')?;
    }
    let bit = |part: &str| {
        let n = u8::try_from(integer(part.trim(), 10)?).ok()?;
        (n < valid && valid <= 32).then_some(n)
    };
    if let Some((a, b)) = s.split_once(':') {
        let (a, b) = (bit(a)?, bit(b)?);
        return if a >= b {
            Some(((b..=a).rev().collect(), true))
        } else {
            Some(((a..=b).collect(), false))
        };
    }
    let mut src = Vec::new();
    for part in s.split(',') {
        let n = bit(part)?;
        if src.contains(&n) {
            return None;
        }
        src.push(n);
    }
    let ordered = src.len() == 1;
    Some((src, ordered))
}

pub(super) fn rule(raw: &str, radix: &Radix, width: u16, numeric: bool) -> Option<Rule> {
    let s = raw.trim();
    let w = usize::from(width);
    if w == 0 {
        return None;
    }

    // In binary mode "0x0" is a three-bit wildcard, not a hex prefix.
    let bit = |b| matches!(b, b'0' | b'1' | b'x' | b'X');
    let binary = match radix {
        Radix::Binary => s.bytes().all(bit),
        Radix::Auto => {
            // A full-width "0x0" could denote a pattern or a hex literal.
            if s.len() == w && s.bytes().all(bit) && s.to_ascii_lowercase().starts_with("0x") {
                return None;
            }
            matches!(s, "0" | "1")
                || (s.contains(['x', 'X']) && !s.starts_with("0x") && !s.starts_with("0X"))
        }
        _ => false,
    };
    let (value, base) = if binary { (s, 2) } else { digits(s, radix)? };
    let bits = if base == 2 && !numeric {
        if value.len() != w || !value.bytes().all(bit) {
            return None;
        }
        value.to_ascii_lowercase()
    } else {
        let n = integer(value, base)?;
        if w > 64 || (w < 64 && n >= 1_u64 << w) {
            return None;
        }
        format!("{n:0w$b}")
    };
    let kind = if bits.contains('x') {
        RuleKind::Pattern
    } else {
        RuleKind::Exact
    };
    Some(Rule {
        raw: raw.into(),
        kind,
        bits,
    })
}

pub(super) fn pairs<'a>(
    value: &'a str,
    label: &'a str,
) -> super::Result<Option<Vec<(&'a str, &'a str)>>> {
    if !value.contains('/')
        || value.contains(['\r', '\n'])
        || label.contains(['\r', '\n'])
        || value.matches('/').count() != label.matches('/').count()
    {
        return Ok(None);
    }
    let mut out = Vec::new();
    for (token, name) in value.split('/').zip(label.split('/')) {
        let pair = (token.trim(), name.trim());
        if pair.0.is_empty() || pair.1.is_empty() {
            return Ok(None);
        }
        if out.len() == 64 {
            return Err(super::Failure::Limit("slash pairs"));
        }
        out.push(pair);
    }
    Ok(Some(out))
}

pub(super) fn data(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start();
    let (value, name) = ["->", "=>", ":", "：", "=", "＝", "→", "\t"]
        .into_iter()
        .filter_map(|sep| line.split_once(sep))
        .min_by_key(|(value, _)| value.len())?;
    let name = name.trim_start();
    (!value.trim().is_empty() && !name.is_empty()).then_some((value.trim(), name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Radix::*;

    #[test]
    fn address_base_and_bit_order_require_evidence() {
        assert_eq!(address("008c3Dh", &Auto).as_deref(), Some("0x8C3D"));
        assert_eq!(address("$ 88", &Hex).as_deref(), Some("0x88"));
        assert_eq!(address("0BFF", &Hex).as_deref(), Some("0xBFF"));
        assert_eq!(address("0D04", &Hex).as_deref(), Some("0xD04"));
        assert_eq!(address("88.0", &Decimal).as_deref(), Some("0x58"));
        for raw in ["$ 88", "10", "0x10000000000000000"] {
            assert_eq!(address(raw, &Auto), None);
        }
        assert_eq!(bits("Bit 4", 8), Some((vec![4], true)));
        assert_eq!(bits("[3:2]", 8), Some((vec![3, 2], true)));
        assert_eq!(bits("[6,1]", 8), Some((vec![6, 1], false)));
        for raw in ["[8]", "[1,1]", "[-1]", "[4:]", ""] {
            assert_eq!(bits(raw, 8), None);
        }
    }

    #[test]
    fn retain_spelling_and_reject_ambiguous_pairs() {
        let r = rule(" 0X0 ", &Binary, 3, false).unwrap();
        assert_eq!(r.raw, " 0X0 ");
        assert_eq!(r.bits, "0x0");
        assert_eq!(r.kind, RuleKind::Pattern);
        assert!(rule("0x0", &Auto, 3, false).is_none());
        assert_eq!(rule("0x0", &Hex, 3, false).unwrap().bits, "000");
        assert_eq!(rule("0x2", &Auto, 3, false).unwrap().bits, "010");
        assert_eq!(rule("1", &Binary, 3, true).unwrap().bits, "001");
        assert!(rule("1", &Binary, 3, false).is_none());
        assert!(rule("10", &Auto, 2, false).is_none());
        for raw in ["1.5", "0..7", "8", "+1"] {
            assert!(rule(raw, &Decimal, 3, true).is_none());
        }
        assert_eq!(data("  01 -> 雲  層: A"), Some(("01", "雲  層: A")));
        assert_eq!(
            pairs("0/1", "Fog/Sun").unwrap(),
            Some(vec![("0", "Fog"), ("1", "Sun")])
        );
        assert!(pairs("0/1", "Fog").unwrap().is_none());
        assert!(pairs("0/", "Fog/Sun").unwrap().is_none());
        let max = ["1"; 64].join("/");
        let over = format!("{max}/1");
        assert_eq!(pairs(&max, &max).unwrap().unwrap().len(), 64);
        assert!(pairs(&over, &max).unwrap().is_none());
        assert_eq!(
            pairs(&over, &over),
            Err(crate::extract::Failure::Limit("slash pairs"))
        );
    }
}
