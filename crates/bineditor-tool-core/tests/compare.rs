mod common;
use bineditor_tool_core::*;
use common::{Temp, hex_record};

fn r(start: u64, end: u64) -> ByteRange {
    ByteRange::new(start, end).unwrap()
}
fn compare_docs(a: &Document, ab: u64, b: &Document, bb: u64) -> Comparison {
    compare(
        a.compare_source(ab).unwrap(),
        b.compare_source(bb).unwrap(),
        &mut NoControl,
    )
    .unwrap()
}
fn diffs(x: &Comparison) -> &[ByteRange] {
    x.first().map_or(&[], ComparePage::ranges)
}
#[test]
fn compare_public_values_and_boundaries() {
    let t = Temp::new();
    let a = Document::open(t.write("a.bin", [0xaa, 0xbb]), OpenOptions::default()).unwrap();
    for (bytes, base, expected) in [
        ([0xcc, 0xdd], 0x21, vec![r(0x20, 0x23)]),
        ([0xbb, 0xdd], 0x21, vec![r(0x20, 0x21), r(0x22, 0x23)]),
        ([0xcc, 0xdd], 0x22, vec![r(0x20, 0x24)]),
        ([0xcc, 0xdd], 0x23, vec![r(0x20, 0x22), r(0x23, 0x25)]),
        ([0xaa, 0xbb], 0x20, vec![]),
    ] {
        let b = Document::open(t.write("b.bin", bytes), OpenOptions::default()).unwrap();
        let x = compare_docs(&a, 0x20, &b, base);
        assert_eq!(diffs(&x), expected);
        assert_eq!(diffs(&compare_docs(&b, base, &a, 0x20)), expected);
    }
    let a = Document::open(t.write("a2.bin", [0x10, 0x20]), OpenOptions::default()).unwrap();
    for (name, b, expected) in [
        ("equal.bin", vec![0x10, 0x20], vec![]),
        ("first.bin", vec![0x11, 0x20], vec![r(0, 1)]),
        ("last.bin", vec![0x10, 0x21], vec![r(1, 2)]),
        ("all.bin", vec![0x11, 0x21], vec![r(0, 2)]),
        ("long.bin", vec![0x10, 0x20, 0xff], vec![r(2, 3)]),
        ("longdiff.bin", vec![0x10, 0x21, 0xff], vec![r(1, 3)]),
    ] {
        let b = Document::open(t.write(name, b), OpenOptions::default()).unwrap();
        assert_eq!(diffs(&compare_docs(&a, 0, &b, 0)), expected);
    }
    for a in [None, Some(0), Some(255)] {
        for b in [None, Some(0), Some(255)] {
            assert_eq!(cells_differ(a, b), a != b);
        }
    }
}
#[test]
fn compare_hex_record_layout_and_start_metadata() {
    let t = Temp::new();
    let a = hex_record(0x1000, 0, &[0xaa, 0xbb, 0xcc, 0xdd]) + ":00000001FF\n";
    let b = hex_record(0x1002, 0, &[0xcc, 0xdd]).replace('\n', "\r\n")
        + &hex_record(0x1000, 0, &[0xaa, 0xbb])
        + &hex_record(0x1001, 0, &[0xbb])
        + &hex_record(0, 5, &[0, 0, 0x10, 0])
        + ":00000001FF\n";
    let a = Document::open(t.write("a.hex", a), OpenOptions::default()).unwrap();
    let mut b = Document::open(
        t.write("b.hex", b),
        OpenOptions {
            read_only: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_ne!(a.start_addresses(), b.start_addresses());
    assert_eq!(compare_docs(&a, 0, &b, 0).total(), 0);
    std::fs::write(b.source_opt().unwrap().path(), ":00000001FF\n").unwrap();
    assert_eq!(compare_docs(&a, 0, &b, 0).total(), 0);
    assert_eq!(
        b.read_range(r(0x1000, 0x1004)).unwrap(),
        vec![Fragment::Data {
            start: 0x1000,
            bytes: vec![0xaa, 0xbb, 0xcc, 0xdd]
        }]
    );
    let bad = t.write("bad.hex", ":01100200BB31\n:00000001FF\n");
    assert!(matches!(
        Document::open(bad, OpenOptions::default()),
        Err(Error::Hex { .. })
    ));
    assert!(b.compare_source(1).is_err());
}
#[test]
fn compare_read_only_result_does_not_hold_editable_snapshot() {
    let t = Temp::new();
    let mut a = Document::new_bin(402, &[0]).unwrap();
    let mut b = Document::new_bin(402, &[0xff, 0]).unwrap();
    let mut history = History::default();
    let (ai, av) = (a.id(), a.version());
    history
        .apply_pattern(&mut a, ai, av, 0, &[0x80], 1, EditMode::Overwrite)
        .unwrap();
    let (bi, bv) = (b.id(), b.version());
    history
        .apply_pattern(&mut b, bi, bv, 0, &[0x81], 1, EditMode::Overwrite)
        .unwrap();
    let av = a.version();
    let bv = b.version();
    let snap = |doc: &mut Document| {
        let info = (
            doc.id(),
            doc.version(),
            doc.format(),
            doc.permission(),
            doc.bounds(),
            doc.defined_bytes(),
            doc.modified(),
            doc.modified_at(0),
            history.summary(doc.id()),
        );
        (info, doc.read_range(doc.bounds()).unwrap())
    };
    let before_a = snap(&mut a);
    let before_b = snap(&mut b);
    let x = compare_docs(&a, 0, &b, 0);
    assert_eq!(x.total(), 201);
    let p = x
        .page(
            a.compare_source(0).unwrap(),
            b.compare_source(0).unwrap(),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut NoControl,
        )
        .unwrap()
        .unwrap();
    assert_eq!(p.ranges(), [r(400, 401)]);
    assert_eq!(before_a, snap(&mut a));
    assert_eq!(before_b, snap(&mut b));
    assert!(a.source_opt().is_none() && b.source_opt().is_none());
    history.undo(&mut a, ai, av).unwrap();
    history.undo(&mut b, bi, bv).unwrap();
    let v = a.version();
    history.redo(&mut a, ai, v).unwrap();
    let v = b.version();
    history.redo(&mut b, bi, v).unwrap();
    let f = x
        .page(
            a.compare_source(0).unwrap(),
            b.compare_source(0).unwrap(),
            &p,
            CompareDirection::Previous,
            &mut NoControl,
        )
        .unwrap_err();
    assert_eq!(f.kind, CompareFailureKind::Stale);
    assert_eq!(compare_docs(&a, 0, &b, 0).total(), 201);
    // Keep both result objects live while editing again.
    let v = a.version();
    history
        .apply_pattern(&mut a, ai, v, 1, &[0x77], 1, EditMode::Insert)
        .unwrap();
    assert_eq!(a.bounds().len(), 403);
    assert_eq!(x.total(), 201);
    assert_eq!(p.offset(), 200);
    assert!(!x.invalidated());
    // Different IDs for the same physical file are valid in Core.
    let file = t.write("same.bin", [1, 2, 3]);
    let c = Document::open(&file, OpenOptions::default()).unwrap();
    let d = Document::open(&file, OpenOptions::default()).unwrap();
    assert_eq!(compare_docs(&c, 0, &d, 0).total(), 0);
    assert_eq!(std::fs::read(file).unwrap(), [1, 2, 3]);
}

#[test]
fn compare_display_groups_at_u64_limit() {
    let t = Temp::new();
    let mut doc = Document::open(
        t.write("high.bin", [0x11, 0x22, 0x33]),
        OpenOptions::default(),
    )
    .unwrap();
    let m = u64::MAX;
    let mapping = doc.compare_source(m - 3).unwrap().info();
    let bounds = mapping.aligned_bounds();
    assert_eq!(bounds, r(m - 3, m));
    assert_eq!(mapping.to_original(m - 3), Some(0));
    assert_eq!(mapping.to_original(m - 1), Some(2));
    assert_eq!(mapping.to_original(m), None);
    assert_eq!(mapping.to_original(m - 4), None);
    assert_eq!(mapping.to_aligned(0), Some(m - 3));
    assert_eq!(mapping.to_aligned(2), Some(m - 1));
    assert_eq!(mapping.to_aligned(3), None);
    assert!(matches!(doc.compare_source(m - 2), Err(Error::Overflow)));
    for (unit, expected_start) in [
        (AddressUnit::FourBytes, m - 3),
        (AddressUnit::TwoBytes, m - 1),
        (AddressUnit::Byte, m - 1),
    ] {
        let last = (m - 1) / unit.bytes();
        let got = bounds.displayed_groups(unit, last, last).unwrap();
        assert_eq!(got, r(expected_start, m), "{unit:?}");
        let original_first = mapping.to_original(got.start()).unwrap();
        let original_last = mapping.to_original(got.end() - 1).unwrap();
        let original = ByteRange::inclusive(original_first, original_last).unwrap();
        assert_eq!(
            doc.read_range(original).unwrap(),
            [Fragment::Data {
                start: original_first,
                bytes: [0x11, 0x22, 0x33][original_first as usize..=original_last as usize]
                    .to_vec()
            }]
        );
        let first = (m - 3) / unit.bytes();
        assert_eq!(bounds.displayed_groups(unit, first, last).unwrap(), bounds);
        assert!(bounds.displayed_groups(unit, first - 1, last).is_err());
        assert!(bounds.displayed_groups(unit, first, last + 1).is_err());
        assert!(bounds.displayed_groups(unit, last, first - 1).is_err());
        assert!(r(m, m).displayed_groups(unit, first, last).is_err());

        // Independent u128 reference across all partial first/last groups near
        // the address-space edge, including unrepresentable group requests.
        let n = unit.bytes();
        for a in m - 9..=m {
            for b in a..=m {
                for lo in (m - 12) / n..=(m / n).saturating_add(1) {
                    for hi in (m - 12) / n..=(m / n).saturating_add(1) {
                        let expected = if a < b && lo <= hi && lo >= a / n && hi <= (b - 1) / n {
                            Some(r(
                                a.max(lo * n),
                                (u128::from(b).min((u128::from(hi) + 1) * u128::from(n))) as u64,
                            ))
                        } else {
                            None
                        };
                        assert_eq!(
                            r(a, b).displayed_groups(unit, lo, hi).ok(),
                            expected,
                            "{unit:?} [{a}, {b}) groups {lo}..={hi}"
                        );
                    }
                }
            }
        }
    }
    assert!(matches!(
        ByteRange::inclusive(m - 1, m),
        Err(Error::Overflow)
    ));
    assert!(matches!(ByteRange::from_len(m, 1), Err(Error::Overflow)));
}
