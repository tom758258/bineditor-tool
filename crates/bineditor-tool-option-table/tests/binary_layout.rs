use bineditor_tool_option_table::{
    binary::{Index, ReadUnit, Unavailable},
    edit::Edit,
    lookup, review, *,
};
use std::cell::Cell;

fn fixture(valid: u8) -> Table {
    let mut t = Table::new("Synthetic");
    t.spaces.push(Space {
        id: "s".into(),
        unit: "word".into(),
        valid_bits: valid,
    });
    t
}
fn segment(space: &str, addr: u64, pairs: &[(u8, u16)]) -> Segment {
    Segment {
        space: space.into(),
        address: Some(format!("0x{addr:X}")),
        source_bits: pairs.iter().map(|p| p.0).collect(),
        target_bits: Some(pairs.iter().map(|p| p.1).collect()),
    }
}
fn feature(id: &str, segs: Vec<Segment>) -> Feature {
    Feature {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        width: Some(segs.iter().map(|s| s.source_bits.len() as u16).sum()),
        segments: segs,
        options: vec![],
        extra: Extra::new(),
        evidence: vec![],
    }
}
fn choice(id: &str, bits: &str) -> Choice {
    Choice {
        id: id.into(),
        name: id.into(),
        description: String::new(),
        rule: Rule {
            raw: bits.into(),
            bits: bits.into(),
            kind: if bits.contains('x') {
                RuleKind::Pattern
            } else {
                RuleKind::Exact
            },
        },
        extra: Extra::new(),
        evidence: vec![],
    }
}
#[allow(clippy::too_many_arguments)]
fn layout(
    space: &str,
    first: u64,
    last: u64,
    start: u64,
    bytes: u8,
    endian: Endian,
    lsb: u8,
) -> Layout {
    Layout {
        space: space.into(),
        first: format!("0x{first:X}"),
        last: format!("0x{last:X}"),
        file_start: format!("0x{start:X}"),
        step: 1,
        stride: u64::from(bytes),
        bytes,
        endian: Some(endian),
        lsb,
    }
}
fn idx(t: &Table, l: &[Layout]) -> Index {
    Index::new(t.clone().into(), l.to_vec().into(), 1 << 20, &|| false).unwrap()
}
fn evaluate(i: &Index, id: &str, data: &[u8]) -> bineditor_tool_option_table::binary::Evaluation {
    i.evaluate(
        id,
        |u| {
            usize::try_from(u.offset)
                .ok()
                .and_then(|start| data.get(start..start.checked_add(u.bytes as usize)?))
        },
        &|| false,
    )
    .unwrap()
}
#[test]
fn width_endian_and_large_offsets() {
    for (bytes, valid, lsb, raw, expected) in [
        (1, 8, 0, vec![0xA5], "10100101"),
        (2, 10, 1, vec![0xFE, 0x07], "1111111111"),
        (2, 14, 2, vec![0x6C, 0xA9], "10101001011011"),
        (2, 16, 0, vec![0x34, 0x12], "0001001000110100"),
        (3, 24, 0, vec![0x56, 0x34, 0x12], "000100100011010001010110"),
        (4, 32, 0, vec![0xFF; 4], "11111111111111111111111111111111"),
        (4, 8, 24, vec![0, 0, 0, 0xA5], "10100101"),
    ] {
        let mut t = fixture(valid);
        let pairs: Vec<_> = (0..valid).map(|b| (b, b as u16)).collect();
        t.features
            .push(feature("f", vec![segment("s", 0x1000, &pairs)]));
        for endian in [Endian::Le, Endian::Be] {
            let mut bytes_in = raw.clone();
            if endian == Endian::Be {
                bytes_in.reverse();
            }
            let l = [layout(
                "s",
                0x1000,
                0x1001,
                0x100000000,
                bytes,
                endian.clone(),
                lsb,
            )];
            let i = idx(&t, &l);
            let e = i
                .evaluate(
                    "f",
                    |r| {
                        assert_eq!(
                            r,
                            ReadUnit {
                                offset: 0x100000000,
                                bytes
                            }
                        );
                        Some(&bytes_in)
                    },
                    &|| false,
                )
                .unwrap();
            assert!(e.location_ready());
            assert_eq!(e.value.unwrap().bits, expected);
            for s in i.feature_sources("f") {
                let p = lsb + s.logical_bit;
                assert_eq!(
                    s.byte,
                    0x100000000
                        + u64::from(if endian == Endian::Be {
                            bytes - 1 - p / 8
                        } else {
                            p / 8
                        })
                );
                assert_eq!(s.bit, p % 8);
            }
        }
    }
}
#[test]
fn stride_unmapped_and_invalid_layouts() {
    let mut t = fixture(16);
    t.features = vec![
        feature("middle", vec![segment("s", 0x1002, &[(0, 0)])]),
        feature("off", vec![segment("s", 0x1001, &[(1, 0)])]),
        feature("tail", vec![segment("s", 0x1004, &[(15, 0)])]),
    ];
    let mut l = layout("s", 0x1000, 0x1004, 0, 2, Endian::Le, 0);
    l.step = 2;
    l.stride = 4;
    let arr = [l.clone()];
    let i = idx(&t, &arr);
    assert_eq!(
        evaluate(&i, "middle", &[0; 10]).units[0].unit,
        Some(ReadUnit {
            offset: 4,
            bytes: 2
        })
    );
    assert_eq!(
        evaluate(&i, "off", &[0; 10]).units[0].unavailable,
        Some(Unavailable::Unmapped)
    );
    assert_eq!(
        evaluate(&i, "tail", &[0; 10]).units[0].unit,
        Some(ReadUnit {
            offset: 8,
            bytes: 2
        })
    );
    assert!(i.source_bits(2).next().is_none() && i.source_bits(3).next().is_none());
    for bad in [
        Layout {
            step: 0,
            ..l.clone()
        },
        Layout {
            last: "0xFFF".into(),
            ..l.clone()
        },
        Layout {
            stride: 1,
            ..l.clone()
        },
        Layout {
            endian: None,
            ..l.clone()
        },
        Layout {
            lsb: 1,
            ..l.clone()
        },
        Layout {
            file_start: "0xFFFFFFFFFFFFFFFF".into(),
            ..l.clone()
        },
        Layout {
            stride: u64::MAX,
            ..l.clone()
        },
        Layout {
            last: "0x1003".into(),
            ..l.clone()
        },
    ] {
        assert!(Index::new(t.clone().into(), vec![bad].into(), usize::MAX, &|| false).is_err());
    }
    assert!(
        Index::new(
            t.clone().into(),
            vec![l.clone(), l].into(),
            usize::MAX,
            &|| false
        )
        .is_err()
    );
    assert!(!evaluate(&idx(&t, &[]), "middle", &[]).location_ready());
}
#[test]
fn venue_layout_and_truncated_units() {
    let mut t = fixture(8);
    let mut venue = feature(
        "venue",
        vec![segment("s", 0x8CE7, &[(5, 2), (4, 1), (3, 0)])],
    );
    venue.options = vec![choice("Coral", "000"), choice("Amber", "001")];
    t.features = vec![
        venue,
        feature("floor", vec![segment("s", 0x8CE8, &[(0, 0)])]),
    ];
    let mut data = [0u8; 34];
    data[0x17] = 0xC9;
    data[0x18] = 4;
    data[0x1E..=0x21].copy_from_slice(&[0xC9, 4, 4, 0xA0]);
    for (bytes, endian, pos, name) in [
        (2, Endian::Be, 0x1F, "Coral"),
        (2, Endian::Le, 0x1E, "Amber"),
        (1, Endian::Le, 0x17, "Amber"),
    ] {
        let layouts = [layout("s", 0x8CE0, 0x8CE8, 0x10, bytes, endian, 0)];
        let i = idx(&t, &layouts);
        assert_eq!(
            evaluate(&i, "venue", &data)
                .value
                .unwrap()
                .active
                .as_deref(),
            Some(name)
        );
        assert_eq!(
            i.reverse(pos, None).collect::<Vec<_>>(),
            vec![("venue", 0x38)]
        );
        if bytes == 2 {
            assert!(evaluate(&i, "venue", &data[..33]).location_ready());
            assert!(!evaluate(&i, "floor", &data[..33]).location_ready());
            let short = evaluate(&i, "venue", &data[..31]);
            assert!(!short.location_ready());
            assert_eq!(short.value.unwrap().bits, "???");
        }
    }
}
#[test]
fn cross_byte_and_composite_partial() {
    let mut t = fixture(14);
    t.features.push(feature(
        "cross",
        vec![segment("s", 0, &[(7, 2), (6, 1), (5, 0)])],
    ));
    let l = [layout("s", 0, 0, 0, 2, Endian::Le, 2)];
    let i = idx(&t, &l);
    assert_eq!(
        evaluate(&i, "cross", &[0x6C, 0xA9]).value.unwrap().bits,
        "010"
    );
    assert_eq!(
        i.reverse(0, None).collect::<Vec<_>>(),
        vec![("cross", 0x80)]
    );
    assert_eq!(i.reverse(1, None).collect::<Vec<_>>(), vec![("cross", 3)]);
    let mut t = fixture(8);
    t.features.push(feature(
        "BANNER",
        vec![
            segment("s", 0x919F, &[(3, 1), (2, 0)]),
            segment("s", 0x91A0, &[(5, 2)]),
        ],
    ));
    let l = [layout("s", 0x919F, 0x91A0, 0, 1, Endian::Le, 0)];
    let i = idx(&t, &l);
    assert_eq!(evaluate(&i, "BANNER", &[8, 32]).value.unwrap().bits, "110");
    let e = evaluate(&i, "BANNER", &[8]);
    assert!(!e.location_ready());
    assert_eq!(e.value.unwrap().bits, "?10");
    assert_eq!(evaluate(&i, "BANNER", &[8, 0]).value.unwrap().bits, "010");
}
#[test]
fn candidate_rules_match_manual_lookup() {
    let Document::Table(t) = Codec::default()
        .read(
            include_bytes!("../samples/routes.bopt.json"),
            Kind::OptionTable,
            &|| false,
        )
        .unwrap()
    else {
        panic!()
    };
    let l = [layout("stage", 0x8C3D, 0x8C3D, 0, 1, Endian::Le, 0)];
    let i = idx(&t, &l);
    let z = evaluate(&i, "arc", &[0]).value.unwrap();
    assert_eq!(z.pending, vec!["covered"]);
    assert!(z.active.is_none());
    assert_eq!(
        evaluate(&i, "arc", &[0x10])
            .value
            .unwrap()
            .active
            .as_deref(),
        Some("north")
    );
    for (outcome, expected) in [
        (review::Outcome::Adopt, Some("south")),
        (review::Outcome::KeepSource, None),
    ] {
        let (copy, _) = Edit::Review(vec![review::Resolution {
            id: "covered".into(),
            outcome,
            sources: vec![],
        }])
        .apply(t.clone(), &|| false)
        .unwrap();
        let i = idx(&copy, &l);
        let m = evaluate(&i, "arc", &[0]).value.unwrap();
        assert_eq!(m.active.as_deref(), expected);
        assert!(m.pending.is_empty());
        assert_eq!(
            m,
            lookup::address_values(
                &copy,
                &copy.features[0],
                &[(
                    lookup::Address {
                        space: "stage".into(),
                        address: "0x8C3D".into()
                    },
                    0
                )]
                .into_iter()
                .collect()
            )
            .unwrap()
        );
    }
    let mut description = t.clone();
    description.reviews.push(Review {
        id: "description-pending".into(),
        batch: "first".into(),
        evidence: vec!["address".into()],
        target: Some("arc".into()),
        column: Column::Description,
        status: Status::Pending,
        reason: "review text".into(),
        candidate: None,
    });
    let i = idx(&description, &l);
    let e = evaluate(&i, "arc", &[0x10]);
    assert!(e.location_ready());
    assert_eq!(e.value.unwrap().active.as_deref(), Some("north"));

    let mut t2 = fixture(8);
    let mut f = feature("f", vec![segment("s", 0, &[(7, 1), (0, 0)])]);
    f.options.push(choice("wild", "1x"));
    t2.features.push(f);
    let l = [layout("s", 0, 0, 0, 1, Endian::Le, 0)];
    let i = idx(&t2, &l);
    assert_eq!(
        evaluate(&i, "f", &[0x80]).value.unwrap().active.as_deref(),
        Some("wild")
    );
}
#[test]
fn sparse_reverse_budget_cancellation_and_saved_layout() {
    let mut t = fixture(8);
    t.spaces.push(Space {
        id: "other".into(),
        unit: "word".into(),
        valid_bits: 8,
    });
    t.features = vec![
        feature("aura", vec![segment("s", 1, &[(7, 0)])]),
        feature("dome", vec![segment("s", 1, &[(3, 1), (2, 0)])]),
        feature("lantern", vec![segment("s", 1, &[(5, 0)])]),
        feature("far", vec![segment("s", 0x100000000, &[(0, 0)])]),
        feature("same", vec![segment("other", 9, &[(7, 0)])]),
    ];
    t.features[1].options.push(choice("Cobalt", "10"));
    let name = t.features[0].name.clone();
    t.features[4].name = name;
    let l = [
        layout("s", 1, 0x100000000, 0, 1, Endian::Le, 0),
        layout("other", 9, 9, 0x200000000, 1, Endian::Le, 0),
    ];
    let i = idx(&t, &l);
    assert_eq!(
        i.reverse(0, None).collect::<Vec<_>>(),
        vec![("aura", 0x80), ("dome", 0x0C), ("lantern", 0x20)]
    );
    assert_eq!(
        i.reverse(0, Some(3)).collect::<Vec<_>>(),
        vec![("dome", 0x0C)]
    );
    assert!(i.reverse(0, Some(0)).next().is_none());
    assert_eq!(
        evaluate(&i, "dome", &[0xA8])
            .value
            .unwrap()
            .active
            .as_deref(),
        Some("Cobalt")
    );
    assert_eq!(
        i.reverse(0xFFFFFFFF, None).collect::<Vec<_>>(),
        vec![("far", 1)]
    );
    assert_eq!(
        i.reverse(0x200000000, None).collect::<Vec<_>>(),
        vec![("same", 0x80)]
    );
    let exact = i.allocated_bytes();
    assert!(Index::new(t.clone().into(), l.to_vec().into(), exact, &|| false).is_ok());
    assert!(matches!(
        Index::new(t.clone().into(), l.to_vec().into(), exact - 1, &|| false),
        Err(Error::Limit(_))
    ));
    let calls = Cell::new(0);
    let count = || {
        calls.set(calls.get() + 1);
        false
    };
    Index::new(t.clone().into(), l.to_vec().into(), exact, &count).unwrap();
    let total = calls.get();
    for stop in 0..total {
        let n = Cell::new(0);
        assert!(matches!(
            Index::new(t.clone().into(), l.to_vec().into(), exact, &|| {
                n.set(n.get() + 1);
                n.get() > stop
            }),
            Err(Error::Cancelled)
        ));
    }
    let n = Cell::new(0);
    assert_eq!(
        i.evaluate("aura", |_| Some(&[0xA8]), &|| {
            n.set(n.get() + 1);
            n.get() > 2
        }),
        Err(Error::Cancelled)
    );
    let (saved, bytes) = Edit::SetLayout {
        space: "s".into(),
        layout: Some(l[0].clone()),
    }
    .apply(Box::new(t.clone()), &|| false)
    .unwrap();
    assert_eq!(
        Codec::default()
            .read(&bytes, Kind::OptionTable, &|| false)
            .unwrap(),
        Document::Table(saved.clone())
    );
    let (removed, _) = Edit::SetLayout {
        space: "s".into(),
        layout: None,
    }
    .apply(saved, &|| false)
    .unwrap();
    assert_eq!(*removed, t);
}

#[test]
fn unconfirmed_mapping_and_width_do_not_guess() {
    let Document::Table(mut t) = Codec::default()
        .read(
            include_bytes!("../samples/routes.bopt.json"),
            Kind::OptionTable,
            &|| false,
        )
        .unwrap()
    else {
        panic!()
    };
    t.reviews.clear();
    t.reviews.push(Review {
        id: "uncertain".into(),
        batch: "first".into(),
        evidence: vec!["address".into()],
        target: Some("arc".into()),
        column: Column::Mapping,
        status: Status::Pending,
        reason: "ambiguous".into(),
        candidate: None,
    });
    let l = [layout("stage", 0x58, 0x88, 0, 1, Endian::Le, 0)];
    t.features[0].segments[0].address = None;
    let i = idx(&t, &l);
    let e = i
        .evaluate(
            "arc",
            |_| panic!("unconfirmed address must not be read"),
            &|| false,
        )
        .unwrap();
    assert!(!e.location_ready());
    assert_eq!(e.value.unwrap().bits, "?");
    t.features[0].segments[0].address = Some("0x58".into());
    let i = idx(&t, &l);
    let e = i.evaluate("arc", |_| Some(&[0x10]), &|| false).unwrap();
    assert!(!e.location_ready());
    assert_eq!(e.value.unwrap().bits, "?");
    t.features[0].width = None;
    t.features[0].options.clear();
    t.features[0].segments[0].target_bits = None;
    let i = idx(&t, &l);
    let e = i.evaluate("arc", |_| Some(&[0x10]), &|| false).unwrap();
    assert!(!e.location_ready());
    assert!(e.value.is_none());
}

#[test]
fn inclusive_maximum_address_and_aliases() {
    let mut t = fixture(8);
    t.spaces.push(Space {
        id: "other".into(),
        unit: "byte".into(),
        valid_bits: 8,
    });
    t.features.push(feature(
        "aliases",
        vec![
            segment("s", u64::MAX, &[(7, 0)]),
            segment("other", 0, &[(2, 1)]),
        ],
    ));
    let l = [
        layout("s", u64::MAX, u64::MAX, u64::MAX, 1, Endian::Le, 0),
        layout("other", 0, 0, u64::MAX, 1, Endian::Le, 0),
    ];
    let i = idx(&t, &l);
    assert_eq!(
        i.reverse(u64::MAX, None).collect::<Vec<_>>(),
        vec![("aliases", 0x84)]
    );
    let bits = i.source_bits(u64::MAX).collect::<Vec<_>>();
    assert_eq!(bits.len(), 2);
    assert_eq!(bits[0].space, "other");
    assert_eq!(bits[1].space, "s");
    let e = i
        .evaluate(
            "aliases",
            |u| {
                assert_eq!(u.offset, u64::MAX);
                Some(&[0x84])
            },
            &|| false,
        )
        .unwrap();
    assert!(e.location_ready());
    assert_eq!(e.value.unwrap().bits, "11");
    let e = i
        .evaluate("aliases", |_| Some(&[0x84, 0]), &|| false)
        .unwrap();
    assert!(!e.location_ready());
    assert_eq!(e.value.unwrap().bits, "??");
    let (first, _) = Edit::SetLayout {
        space: "s".into(),
        layout: Some(l[0].clone()),
    }
    .apply(Box::new(t.clone()), &|| false)
    .unwrap();
    let (both, _) = Edit::SetLayout {
        space: "other".into(),
        layout: Some(l[1].clone()),
    }
    .apply(first, &|| false)
    .unwrap();
    let (same, _) = Edit::SetLayout {
        space: "s".into(),
        layout: Some(l[0].clone()),
    }
    .apply(both.clone(), &|| false)
    .unwrap();
    assert_eq!(both, same);
    let bad = Layout {
        bytes: 2,
        ..l[0].clone()
    };
    assert!(
        Edit::SetLayout {
            space: "s".into(),
            layout: Some(bad)
        }
        .apply(both.clone(), &|| false)
        .is_err()
    );
    assert_eq!(both.layouts, l);
}
