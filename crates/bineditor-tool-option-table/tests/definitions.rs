use bineditor_tool_option_table::*;
const ROUTES: &str = include_str!("../samples/routes.bopt.json");
fn read(s: &str) -> Result<Document> {
    Codec::default().read(s.as_bytes(), Kind::OptionTable, &|| false)
}
fn table(doc: Document) -> Table {
    let Document::Table(t) = doc else { panic!() };
    *t
}
fn routes() -> Table {
    table(read(ROUTES).unwrap())
}
fn doc(t: Table) -> Document {
    Document::Table(Box::new(t))
}
fn round(d: Document) -> Document {
    let codec = Codec::default();
    let kind = match &d {
        Document::Table(_) => Kind::OptionTable,
        Document::Template(_) => Kind::ParseTemplate,
    };
    let bytes = codec.write(&d, &|| false).unwrap();
    let expected = d.clone();
    drop(d);
    let actual = codec.read(&bytes, kind, &|| false).unwrap();
    assert_eq!(actual, expected);
    actual
}
fn reopen(t: Table) -> Table {
    table(round(doc(t)))
}
fn rejects(t: Table) {
    let raw = serde_json::to_string(&t).unwrap();
    assert!(matches!(read(&raw), Err(Error::Invalid(_))));
    assert!(Codec::default().write(&doc(t), &|| false).is_err());
}
fn pending(t: &Table) -> usize {
    t.reviews
        .iter()
        .filter(|r| r.status == Status::Pending)
        .count()
}
fn matches<'a>(f: &'a Feature, bits: &str) -> Vec<&'a str> {
    f.options
        .iter()
        .filter(|o| {
            o.rule.bits.len() == bits.len()
                && o.rule
                    .bits
                    .bytes()
                    .zip(bits.bytes())
                    .all(|(x, y)| x == b'x' || x == y)
        })
        .map(|o| o.name.as_str())
        .collect()
}
fn option(id: &str, bits: &str) -> Choice {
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

#[test]
fn covered_cells() {
    let t = reopen(routes());
    let f = &t.features[0];
    assert_eq!(f.name, "ARC_ROUTE");
    assert_eq!(f.segments[0].address.as_deref(), Some("0x8C3D"));
    assert_eq!(f.segments[0].source_bits, [4]);
    assert_eq!((f.options.len(), pending(&t)), (1, 1));
    assert!(matches(f, "0").is_empty());
    assert_eq!(matches(f, "1"), ["North arc"]);
    let yes = reopen(t.resolve("covered", Decision::Adopt, &|| false).unwrap());
    let f = &yes.features[0];
    assert_eq!((f.options.len(), pending(&yes)), (2, 0));
    assert_eq!(matches(f, "0"), ["South arc"]);
    assert_eq!(matches(f, "1"), ["North arc"]);
    assert_eq!(f.options[1].evidence, ["value", "label"]);
    let no = reopen(
        t.resolve("covered", Decision::SourceOnly, &|| false)
            .unwrap(),
    );
    assert_eq!((no.features[0].options.len(), pending(&no)), (1, 0));
    assert_eq!(no.evidence[2].display, "South arc");
    assert!(no.reviews[0].candidate.is_none());
    assert!(matches(&no.features[0], "0").is_empty());
    assert_eq!(matches(&no.features[0], "1"), ["North arc"]);
    let mut proposal = t.clone();
    let mut feature = proposal.features[0].clone();
    feature.id = "version".into();
    feature.options.clear();
    let review = &mut proposal.reviews[0];
    review.column = Column::NewFeature;
    review.target = None;
    review.candidate = Some(Candidate::Feature(feature));
    let proposal = reopen(proposal);
    assert!(
        proposal
            .resolve("covered", Decision::Adopt, &|| false)
            .is_err()
    );
    let mut conflict = t;
    conflict.features[0].options.push(option("manual", "0"));
    conflict.features[0].options.reverse();
    let conflict = reopen(conflict);
    let before = conflict.clone();
    assert!(
        conflict
            .resolve("covered", Decision::Adopt, &|| false)
            .is_err()
    );
    assert_eq!(conflict, before);
}

#[test]
fn additions_use_their_own_batch_fields() {
    for (new_feature, level) in [
        (false, Level::Option),
        (true, Level::Feature),
        (true, Level::Option),
    ] {
        let mut t = routes();
        let mut feature = t.features[0].clone();
        feature.id = "another".into();
        feature.segments[0].source_bits = vec![5];
        let review = &mut t.reviews[0];
        let Some(Candidate::Option(mut choice)) = review.candidate.take() else {
            panic!()
        };
        let extra = if level == Level::Feature {
            &mut feature.extra
        } else {
            &mut choice.extra
        };
        extra.insert("notes".into(), "selected text".into());
        review.candidate = Some(if new_feature {
            review.target = None;
            review.column = Column::NewFeature;
            feature.options = vec![choice];
            Candidate::Feature(feature)
        } else {
            Candidate::Option(choice)
        });
        t.fields.push(Field {
            id: "notes".into(),
            title: "Notes".into(),
            level: level.clone(),
        });
        let mut other = t.batches[0].clone();
        other.id = "other".into();
        other.selected_fields.push("notes".into());
        let reject_unselected = |draft: &Table| {
            rejects(draft.clone());
            assert_eq!(
                draft.resolve("covered", Decision::Adopt, &|| false),
                Err(Error::Invalid("extra"))
            );
        };
        reject_unselected(&t);
        t.batches.push(other);
        reject_unselected(&t);
        t.batches.pop();
        t.batches[0].selected_fields.push("notes".into());
        let t = reopen(t);
        let adopted = reopen(t.resolve("covered", Decision::Adopt, &|| false).unwrap());
        let f = adopted.features.last().unwrap();
        let extra = if level == Level::Feature {
            &f.extra
        } else {
            &f.options.last().unwrap().extra
        };
        assert_eq!(extra["notes"], "selected text");
    }
}

fn revised() -> Table {
    let mut t = routes();
    let f = &mut t.features[0];
    let o = &mut f.options[0];
    o.name = "北側弧線".into();
    o.description = "手動備註".into();
    let mut b = t.batches[0].clone();
    b.id = "second".into();
    t.batches.push(b);
    for (batch, id, name) in [
        ("first", "old", "North arc"),
        ("second", "new", "Polar arc"),
    ] {
        let mut e = t.evidence[2].clone();
        e.id = id.into();
        e.cell = "G6".into();
        e.batch = batch.into();
        e.display = name.into();
        e.stored = SourceValue::Text(name.into());
        t.evidence.push(e);
    }
    t.baselines.push(Baseline {
        batch: "first".into(),
        target: "north".into(),
        column: Column::Name,
        value: SourceValue::Text("North arc".into()),
        key: Key {
            segments: f.segments.clone(),
            rule: Some(o.rule.clone()),
        },
    });
    let mut desc = t.baselines[0].clone();
    desc.column = Column::Description;
    desc.value = SourceValue::Text(String::new());
    t.baselines.push(desc);
    t.reviews.push(Review {
        id: "rename".into(),
        target: Some("north".into()),
        column: Column::Name,
        reason: "changed".into(),
        evidence: vec!["new".into()],
        batch: "second".into(),
        status: Status::Pending,
        candidate: Some(Candidate::Value(SourceValue::Text("Polar arc".into()))),
    });
    t
}
#[test]
fn independent_baselines() {
    let mut t = reopen(revised());
    assert_eq!(t.features[0].options[0].name, "北側弧線");
    assert_eq!(t.features[0].options[0].description, "手動備註");
    let mut wrong = t.clone();
    wrong.reviews[1].evidence = vec!["old".into()];
    rejects(wrong);
    assert_eq!(pending(&t), 2);
    assert_eq!(t.baselines[0].value, SourceValue::Text("North arc".into()));
    assert_eq!(t.baselines[1].value, SourceValue::Text(String::new()));
    let new = SourceValue::Text("Polar arc".into());
    assert_eq!(t.reviews[1].candidate, Some(Candidate::Value(new.clone())));
    t.baselines[0].value = new;
    t.baselines[0].batch = "second".into();
    t.reviews.pop();
    let kept = reopen(t);
    assert_eq!(pending(&kept), 1);
    let o = &kept.features[0].options[0];
    assert_eq!(
        (&*o.id, &*o.name, &*o.description),
        ("north", "北側弧線", "手動備註")
    );
    assert_eq!(
        kept.baselines[0].value,
        SourceValue::Text("Polar arc".into())
    );
    assert_eq!(kept.reviews[0].id, "covered");
}

fn segment(addr: &str, src: &[u8], dst: &[u16]) -> Segment {
    Segment {
        space: "stage".into(),
        address: Some(addr.into()),
        source_bits: src.to_vec(),
        target_bits: Some(dst.to_vec()),
    }
}
fn venue() -> Table {
    let mut t = reopen(Table::new("Stage"));
    t.spaces.push(Space {
        id: "stage".into(),
        unit: "byte".into(),
        valid_bits: 8,
    });
    t.features.push(Feature {
        id: "venue".into(),
        name: "VENUE".into(),
        description: "".into(),
        width: Some(3),
        segments: vec![segment("0x8CE7", &[2, 1, 0], &[2, 1, 0])],
        options: vec![option("Coral", "000"), option("Amber", "001")],
        extra: Extra::new(),
        evidence: vec![],
    });
    t
}
#[test]
fn manual_identity_and_text() {
    let mut t = reopen(venue());
    assert!(t.batches.is_empty() && t.baselines.is_empty());
    t.fields = vec![
        Field {
            id: "code".into(),
            title: "Code".into(),
            level: Level::Feature,
        },
        Field {
            id: "notes".into(),
            title: "Notes".into(),
            level: Level::Option,
        },
    ];
    let f = &mut t.features[0];
    f.extra.insert("code".into(), "0019".into());
    f.options[0]
        .extra
        .insert("notes".into(), "繁中\nDeck A".into());
    f.options.reverse();
    f.name = "Hall".into();
    t.fields[0].title = "Ref".into();
    let mut t = reopen(t);
    let f = &mut t.features[0];
    assert_eq!(f.extra["code"], "0019");
    assert_eq!(f.options[1].id, "Coral");
    assert_eq!(f.options[1].extra["notes"], "繁中\nDeck A");
    assert!(f.options[0].extra.is_empty());
    f.options[0].extra.insert("notes".into(), "".into());
    let mut second = f.clone();
    second.id = "new".into();
    second.options.clear();
    second.segments[0].address = Some("0x0".into());
    t.features.push(second);
    let t = reopen(t);
    assert_eq!(t.features[0].options[0].extra["notes"], "");
    for id in ["notes", "unknown"] {
        let mut bad = t.clone();
        bad.features[0].extra.insert(id.into(), "".into());
        rejects(bad)
    }
}
#[test]
fn wildcard_conflicts() {
    let mut t = venue();
    let src = routes();
    t.regions = src.regions;
    t.batches = src.batches;
    t.batches[0].sheet = "Stage".into();
    for (id, bits, cell) in [("Lilac", "01x", "G6"), ("Jade", "1xx", "G7")] {
        let mut e = src.evidence[1].clone();
        e.id = cell.into();
        e.cell = cell.into();
        e.merge = None;
        e.display = bits.into();
        e.stored = SourceValue::Text(bits.into());
        t.evidence.push(e);
        let mut r = src.reviews[0].clone();
        r.id = format!("add-{id}");
        r.reason = "wildcard".into();
        r.evidence = vec![cell.into()];
        r.target = Some("venue".into());
        r.candidate = Some(Candidate::Option(option(id, bits)));
        t.reviews.push(r)
    }
    let t = reopen(t);
    assert!(matches(&t.features[0], "010").is_empty());
    let t = reopen(t.resolve("add-Lilac", Decision::Adopt, &|| false).unwrap());
    for bits in ["010", "011"] {
        assert_eq!(matches(&t.features[0], bits), ["Lilac"])
    }
    assert!(matches(&t.features[0], "100").is_empty());
    for bits in ["010", "0x0", "x11", "00", "yy0"] {
        let mut bad = t.clone();
        bad.features[0].options.push(option("bad", bits));
        rejects(bad)
    }
    let mut bad = t;
    bad.features[0].options[2].rule.kind = RuleKind::Exact;
    rejects(bad)
}
#[test]
fn explicit_pairs() {
    fn value(t: &Table) -> u8 {
        let mut n = 0;
        for s in &t.features[0].segments {
            let byte = match s.address.as_deref() {
                Some("0x919F") => 8,
                Some("0x91A0") => 32,
                _ => panic!(),
            };
            for (a, b) in s.source_bits.iter().zip(s.target_bits.as_ref().unwrap()) {
                n |= ((byte >> a) & 1) << b;
            }
        }
        n
    }
    let mut t = venue();
    t.features[0].segments = vec![
        segment("0x919F", &[3, 2], &[1, 0]),
        segment("0x91A0", &[5], &[2]),
    ];
    let mut t = reopen(t);
    assert_eq!(value(&t), 6);
    t.features[0].segments.reverse();
    let mut t = reopen(t);
    assert_eq!(value(&t), 6);
    t.features[0].segments[1].target_bits = Some(vec![0, 1]);
    assert_eq!(value(&reopen(t)), 5);
}
#[test]
fn bit_boundaries() {
    let mut t = venue();
    t.features[0].segments = vec![segment("0x0", &[7, 6], &[1, 0]), segment("0x0", &[2], &[2])];
    let mut f = t.features[0].clone();
    f.id = "other".into();
    f.options.clear();
    t.features.push(f);
    rejects(t.clone());
    t.spaces.push(Space {
        id: "other-space".into(),
        unit: "word".into(),
        valid_bits: 10,
    });
    for s in &mut t.features[1].segments {
        s.space = "other-space".into()
    }
    let t = reopen(t);
    for (src, dst) in [
        ([8, 6], vec![1, 0]),
        ([7, 7], vec![1, 0]),
        ([7, 2], vec![1, 0]),
        ([7, 6], vec![1, 1]),
        ([7, 6], vec![0]),
        ([7, 6], vec![3, 1]),
    ] {
        let mut bad = t.clone();
        bad.features[0].segments[0] = segment("0x0", &src, &dst);
        rejects(bad)
    }
}
#[test]
fn unresolved_mapping() {
    let mut t = routes();
    let mut f = venue().features.remove(0);
    f.segments[0].address = None;
    let mut a = t.evidence[0].clone();
    a.id = "ambiguous".into();
    a.cell = "C6".into();
    a.merge = None;
    a.display = "$ 88".into();
    a.stored = SourceValue::Number("88".into());
    t.evidence.push(a);
    let mut r = t.reviews[0].clone();
    r.id = "address-review".into();
    r.column = Column::Mapping;
    r.target = Some(f.id.clone());
    r.candidate = None;
    r.evidence = vec!["ambiguous".into()];
    r.reason = "radix".into();
    t.features.push(f.clone());
    t.reviews.push(r.clone());
    f.id = "revision".into();
    f.options.clear();
    f.width = None;
    f.segments[0] = segment("0x1", &[4, 3, 2], &[2, 1, 0]);
    let mut e = t.evidence[1].clone();
    e.id = "strike".into();
    e.cell = "D6".into();
    e.merge = None;
    e.display = "[4:2]".into();
    e.stored = SourceValue::Text(e.display.clone());
    e.runs = [("[", false), ("4:", true), ("2]", false)]
        .map(|(s, strike)| Run {
            text: s.into(),
            strike,
        })
        .to_vec();
    t.evidence.push(e);
    r.id = "width".into();
    r.target = Some(f.id.clone());
    r.evidence = vec!["strike".into()];
    r.reason = "revision".into();
    t.features.push(f.clone());
    t.reviews.push(r.clone());
    f.id = "SKYLIGHT".into();
    f.width = Some(2);
    f.segments[0].source_bits = vec![6, 1];
    f.segments[0].target_bits = None;
    let mut e = t.evidence[1].clone();
    e.id = "bits".into();
    e.cell = "D7".into();
    e.merge = None;
    e.display = "[6,1]".into();
    e.stored = SourceValue::Text(e.display.clone());
    t.evidence.push(e);
    r.evidence = vec!["bits".into()];
    r.id = "order".into();
    r.target = Some(f.id.clone());
    r.reason = "order".into();
    t.features.push(f);
    t.reviews.push(r);
    let mut t = reopen(t);
    assert_eq!(matches(&t.features[1], "001"), ["Amber"]);
    assert_eq!(matches(&t.features[0], "1"), ["North arc"]);
    assert!(t.features[3].segments[0].target_bits.is_none());
    assert!(t.features[0].mapping_complete());
    assert!(t.features[1..].iter().all(|f| !f.mapping_complete()));
    t.reviews.pop();
    rejects(t);
}
#[test]
fn evidence_types() {
    let mut t = routes();
    for (i, (stored, cache)) in [
        (SourceValue::Number("0".into()), Cache::Literal),
        (SourceValue::Text("0".into()), Cache::Literal),
        (SourceValue::Text("".into()), Cache::Literal),
        (SourceValue::Missing, Cache::Missing),
        (SourceValue::Error("#N/A".into()), Cache::Error),
        (SourceValue::Number("42".into()), Cache::Cached),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = t.evidence[0].clone();
        e.cell = format!("I{}", i + 1);
        e.id = e.cell.clone();
        e.merge = None;
        e.stored = stored;
        e.cache = cache;
        e.display = ["0", "0", "", "", "#N/A", "42"][i].into();
        e.fill = Some("#888888".into());
        e.font = Some("#999999".into());
        t.evidence.push(e)
    }
    t.batches[0].range = "B1:I7".into();
    t.fields.push(Field {
        id: "code".into(),
        title: "Code".into(),
        level: Level::Feature,
    });
    t.batches[0].selected_fields.push("code".into());
    let mut r = t.reviews[0].clone();
    r.id = "optional".into();
    r.column = Column::Extra("code".into());
    r.candidate = None;
    r.evidence = vec!["I4".into(), "I5".into()];
    r.reason = "missing_result".into();
    t.reviews.push(r);
    let mut t = reopen(t);
    assert_eq!(matches(&t.features[0], "1"), ["North arc"]);
    let mut unselected = t.clone();
    unselected.batches[0].selected_fields.clear();
    rejects(unselected);
    t.evidence[3].runs.push(Run {
        text: "1".into(),
        strike: false,
    });
    rejects(t)
}

#[test]
fn field_ownership_and_removal() {
    let mut t = revised();
    t.regions.push(Region {
        id: "more".into(),
        label: "Other".into(),
    });
    t.batches[1].region = "more".into();
    t.baselines[1].batch = "second".into();
    let mut other = t.reviews[1].clone();
    other.id = "alternate".into();
    other.batch = "first".into();
    other.evidence = vec!["old".into()];
    other.candidate = Some(Candidate::Value(SourceValue::Text("North arc".into())));
    t.reviews.push(other);
    let mut t = reopen(t);
    let mut bad = t.clone();
    bad.baselines[1].column = Column::Name;
    rejects(bad);
    let mut f = venue().features.remove(0);
    let removed = f.options.remove(1);
    t.removals.push(Removal {
        region: "routes".into(),
        parent: Some(f.id.clone()),
        key: Key {
            segments: f.segments.clone(),
            rule: Some(removed.rule),
        },
    });
    t.features.push(f);
    let mut t = reopen(t);
    assert_eq!(t.removals[0].key.rule.as_ref().unwrap().bits, "001");
    assert!(matches(&t.features[1], "001").is_empty());
    t.features.pop();
    rejects(t)
}

fn layout() -> Layout {
    Layout {
        space: "stage".into(),
        first: "0x8CE0".into(),
        last: "0x8CE8".into(),
        file_start: "0x10".into(),
        step: 1,
        stride: 2,
        bytes: 2,
        endian: Some(Endian::Le),
        lsb: 0,
    }
}
#[test]
fn suggested_layouts() {
    let mut t = venue();
    t.layouts.push(layout());
    let mut t = reopen(t);
    let l = &t.layouts[0];
    assert_eq!(0x10 + (0x8ce7 - 0x8ce0) / l.step * l.stride, 0x1e);
    for n in [2, 3, 4] {
        t.layouts[0] = Layout {
            last: "0x8CE4".into(),
            endian: Some(Endian::Be),
            bytes: n,
            stride: n.into(),
            lsb: 2,
            ..layout()
        };
        t = reopen(t);
    }
    t.layouts[0] = Layout {
        first: "0x100000000".into(),
        last: "0x100000008".into(),
        ..layout()
    };
    let mut t = reopen(t);
    t.layouts.push(layout());
    rejects(t);
    for l in [
        Layout {
            space: "bad".into(),
            ..layout()
        },
        Layout {
            step: 0,
            ..layout()
        },
        Layout {
            step: 3,
            ..layout()
        },
        Layout {
            last: "0x1".into(),
            ..layout()
        },
        Layout {
            stride: 1,
            ..layout()
        },
        Layout { lsb: 9, ..layout() },
        Layout {
            endian: None,
            ..layout()
        },
        Layout {
            stride: u64::MAX,
            ..layout()
        },
        Layout {
            file_start: "0xFFFFFFFFFFFFFFEF".into(),
            ..layout()
        },
        Layout {
            first: "0x01".into(),
            ..layout()
        },
    ] {
        let mut bad = venue();
        bad.layouts.push(l);
        rejects(bad)
    }
}
