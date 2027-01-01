use bineditor_tool_option_table::{edit::*, lookup, review, *};
use std::collections::BTreeMap;

fn routes() -> Box<Table> {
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
    t
}
fn resolution(id: &str, outcome: review::Outcome) -> review::Resolution {
    review::Resolution {
        id: id.into(),
        outcome,
        sources: vec![],
    }
}
fn apply(t: &Table, decisions: Vec<review::Resolution>) -> Result<Box<Table>> {
    let (next, bytes) = Edit::Review(decisions).apply(Box::new(t.clone()), &|| false)?;
    let Document::Table(reopened) = Codec::default().read(&bytes, Kind::OptionTable, &|| false)?
    else {
        panic!()
    };
    assert_eq!(next, reopened);
    Ok(reopened)
}
fn addr(address: &str) -> lookup::Address {
    lookup::Address {
        space: "stage".into(),
        address: address.into(),
    }
}
fn trial(t: &Table, values: &[(&str, u32)]) -> lookup::Match {
    lookup::address_values(
        t,
        &t.features[0],
        &values.iter().map(|(a, v)| (addr(a), *v)).collect(),
    )
    .unwrap()
}
fn choice(id: &str, name: &str, bits: &str) -> Choice {
    Choice {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        rule: Rule {
            raw: bits.into(),
            kind: if bits.contains('x') {
                RuleKind::Pattern
            } else {
                RuleKind::Exact
            },
            bits: bits.into(),
        },
        extra: Extra::new(),
        evidence: vec![],
    }
}
fn proposal(id: &str, candidate: Choice) -> Review {
    Review {
        id: id.into(),
        batch: "first".into(),
        evidence: vec!["value".into(), "label".into()],
        target: Some("arc".into()),
        column: Column::NewOption,
        status: Status::Pending,
        reason: "pattern".into(),
        candidate: Some(Candidate::Option(candidate)),
    }
}
fn evidence(id: &str, cell: &str, stored: SourceValue, display: &str, cache: Cache) -> Evidence {
    Evidence {
        id: id.into(),
        batch: "first".into(),
        cell: cell.into(),
        merge: None,
        display: display.into(),
        stored,
        cache,
        fill: None,
        font: None,
        runs: vec![],
    }
}

#[test]
fn routes_offline_three_states_and_invalid_batch() {
    let t = routes();
    assert_eq!(
        review::summary(&t),
        review::Summary {
            pending: 1,
            affected: 1,
            limited: 0
        }
    );
    let zero = trial(&t, &[("0x8C3D", 0)]);
    assert_eq!(zero.bits, "0");
    assert_eq!(zero.active, None);
    assert_eq!(zero.pending, vec!["covered"]);
    assert_eq!(
        trial(&t, &[("0x8C3D", 0x10)]).active.as_deref(),
        Some("north")
    );
    let adopted = apply(&t, vec![resolution("covered", review::Outcome::Adopt)]).unwrap();
    assert_eq!(adopted.features[0].options.len(), 2);
    assert!(adopted.reviews.is_empty());
    assert_eq!(
        trial(&adopted, &[("0x8C3D", 0)]).active.as_deref(),
        Some("south")
    );
    assert!(
        adopted.baselines.is_empty(),
        "legacy sample has no proven original key"
    );
    let kept = apply(&t, vec![resolution("covered", review::Outcome::KeepSource)]).unwrap();
    assert_eq!(kept.features[0].options.len(), 1);
    assert_eq!(kept.reviews[0].status, Status::SourceOnly);
    assert_eq!(review::summary(&kept).pending, 0);
    assert!(trial(&kept, &[("0x8C3D", 0)]).pending.is_empty());
    assert!(
        apply(
            &t,
            vec![
                resolution("covered", review::Outcome::Adopt),
                resolution("covered", review::Outcome::Adopt)
            ]
        )
        .is_err()
    );
    let mut conflict = t.clone();
    conflict
        .reviews
        .push(proposal("competing", choice("other", "Other", "0")));
    let before = conflict.clone();
    assert!(
        apply(
            &conflict,
            vec![
                resolution("covered", review::Outcome::Adopt),
                resolution("competing", review::Outcome::Adopt)
            ]
        )
        .is_err()
    );
    assert_eq!(conflict, before);
    assert_eq!(conflict.reviews.len(), 2);
    let checks = std::cell::Cell::new(0);
    assert_eq!(
        Edit::Review(vec![resolution("covered", review::Outcome::Adopt)])
            .apply(conflict.clone(), &|| {
                let n = checks.get();
                checks.set(n + 1);
                n > 5
            })
            .unwrap_err(),
        Error::Cancelled
    );
}

#[test]
fn provenance_only_for_proven_role_key_and_explicit_cells() {
    let mut t = routes();
    t.fields.push(Field {
        id: "notes".into(),
        title: "Notes".into(),
        level: Level::Option,
    });
    t.batches[0].selected_fields.push("notes".into());
    t.evidence.extend([
        evidence(
            "north-value",
            "F6",
            SourceValue::Text("1".into()),
            "1",
            Cache::Literal,
        ),
        evidence(
            "north-name",
            "G6",
            SourceValue::Text("North arc".into()),
            "North arc",
            Cache::Literal,
        ),
        evidence(
            "north-note",
            "H6",
            SourceValue::Text("".into()),
            "",
            Cache::Literal,
        ),
        evidence(
            "south-note",
            "H7",
            SourceValue::Text("".into()),
            "",
            Cache::Literal,
        ),
        evidence("no-value", "I7", SourceValue::Missing, "", Cache::Literal),
        evidence("formula", "H8", SourceValue::Missing, "", Cache::Missing),
    ]);
    let f = &mut t.features[0];
    let key = Key {
        segments: f.segments.clone(),
        rule: None,
    };
    t.baselines.push(Baseline {
        batch: "first".into(),
        target: "arc".into(),
        column: Column::Mapping,
        value: SourceValue::Text("8C3D".into()),
        key: key.clone(),
    });
    let c = &mut f.options[0];
    c.evidence.extend([
        "north-value".into(),
        "north-name".into(),
        "north-note".into(),
    ]);
    c.extra.insert("notes".into(), "hand-filled".into());
    let key = Key {
        segments: key.segments,
        rule: Some(c.rule.clone()),
    };
    for (column, value) in [
        (Column::Rule, "1"),
        (Column::Name, "North arc"),
        (Column::Extra("notes".into()), ""),
    ] {
        t.baselines.push(Baseline {
            batch: "first".into(),
            target: "north".into(),
            column,
            value: SourceValue::Text(value.into()),
            key: key.clone(),
        });
    }
    c.name = "北側弧線".into();
    let r = &mut t.reviews[0];
    r.evidence
        .extend(["south-note".into(), "no-value".into(), "formula".into()]);
    let Some(Candidate::Option(south)) = &mut r.candidate else {
        panic!()
    };
    south.extra.insert("notes".into(), "".into());
    t.validate(&|| false).unwrap();
    let inferred = review::source_fields(&t, &t.reviews[0]);
    assert!(
        inferred
            .iter()
            .any(|f| f.column == Column::Name && f.inferred.as_deref() == Some("label"))
    );
    assert!(
        inferred
            .iter()
            .any(|f| f.column == Column::Rule && f.inferred.as_deref() == Some("value"))
    );
    assert!(
        !inferred
            .iter()
            .any(|f| f.evidence.contains(&"no-value".into()))
    );
    // Formula without cache is explicitly confirmed rather than replacing it with a number.
    let next = apply(
        &t,
        vec![review::Resolution {
            id: "covered".into(),
            outcome: review::Outcome::Adopt,
            sources: vec![review::SourceLink {
                target: "south".into(),
                column: Column::Extra("notes".into()),
                evidence: Some("formula".into()),
            }],
        }],
    )
    .unwrap();
    assert_eq!(
        next.baselines
            .iter()
            .find(|b| b.target == "south" && b.column == Column::Extra("notes".into()))
            .unwrap()
            .value,
        SourceValue::Missing
    );
    assert_eq!(
        next.baselines
            .iter()
            .find(|b| b.target == "north" && b.column == Column::Name)
            .unwrap()
            .value,
        SourceValue::Text("North arc".into())
    );
    assert_eq!(next.features[0].options[0].name, "北側弧線");
    let explicit_empty = apply(
        &t,
        vec![review::Resolution {
            id: "covered".into(),
            outcome: review::Outcome::Adopt,
            sources: vec![review::SourceLink {
                target: "south".into(),
                column: Column::Extra("notes".into()),
                evidence: Some("south-note".into()),
            }],
        }],
    )
    .unwrap();
    assert_eq!(
        explicit_empty
            .baselines
            .iter()
            .find(|b| b.target == "south" && b.column == Column::Extra("notes".into()))
            .unwrap()
            .value,
        SourceValue::Text("".into())
    );
    assert!(
        apply(
            &t,
            vec![review::Resolution {
                id: "covered".into(),
                outcome: review::Outcome::Adopt,
                sources: vec![review::SourceLink {
                    target: "south".into(),
                    column: Column::Extra("notes".into()),
                    evidence: Some("no-value".into())
                }]
            }]
        )
        .is_err()
    );
    let none = apply(
        &t,
        vec![review::Resolution {
            id: "covered".into(),
            outcome: review::Outcome::Adopt,
            sources: vec![review::SourceLink {
                target: "south".into(),
                column: Column::Extra("notes".into()),
                evidence: None,
            }],
        }],
    )
    .unwrap();
    assert!(
        !none
            .baselines
            .iter()
            .any(|b| b.target == "south" && b.column == Column::Extra("notes".into()))
    );
    let mut changed = t.clone();
    changed.features[0].segments[0].address = Some("0x8C3E".into());
    assert!(review::source_fields(&changed, &changed.reviews[0]).is_empty());
    let next = apply(
        &changed,
        vec![resolution("covered", review::Outcome::Adopt)],
    )
    .unwrap();
    assert!(!next.baselines.iter().any(|b| b.target == "south"));
}

fn map_issue(id: &str) -> Review {
    Review {
        id: id.into(),
        batch: "first".into(),
        evidence: vec!["address".into()],
        target: Some("arc".into()),
        column: Column::Mapping,
        status: Status::Pending,
        reason: "address".into(),
        candidate: None,
    }
}
#[test]
fn unresolved_mapping_and_unknown_width_are_not_enabled_by_hiding_review() {
    let mut t = routes();
    t.reviews.clear();
    t.features[0].width = Some(2);
    t.features[0].segments[0].address = None;
    t.features[0].segments[0].source_bits = vec![3, 2];
    t.features[0].segments[0].target_bits = Some(vec![1, 0]);
    t.features[0].options = vec![choice("cobalt", "Cobalt", "10")];
    t.evidence[0].display = "$ 88".into();
    t.evidence[0].stored = SourceValue::Number("88".into());
    assert_eq!(address_preview("$ 88", Radix::Hex).as_deref(), Some("0x88"));
    assert_eq!(
        address_preview("88", Radix::Decimal).as_deref(),
        Some("0x58")
    );
    assert!(address_preview("$ 88", Radix::Decimal).is_none());
    t.reviews.push(map_issue("base"));
    t.validate(&|| false).unwrap();
    assert!(!lookup::address_ready(&t, &t.features[0]));
    assert_eq!(
        lookup::feature_value(&t, &t.features[0], "10", Radix::Binary)
            .unwrap()
            .active
            .as_deref(),
        Some("cobalt")
    );
    assert!(apply(&t, vec![resolution("base", review::Outcome::KeepSource)]).is_err());
    for address in ["0x88", "0x58"] {
        let (corrected, _) = Edit::SetMapping {
            feature: "arc".into(),
            mapping: Mapping {
                new_space: None,
                width: 2,
                parts: vec![Part {
                    space: "stage".into(),
                    address: address.into(),
                    source: "[3:2]".into(),
                    target: "[1,0]".into(),
                }],
            },
        }
        .apply(t.clone(), &|| false)
        .unwrap();
        assert!(!lookup::address_ready(&corrected, &corrected.features[0]));
        let checked = apply(
            &corrected,
            vec![resolution("base", review::Outcome::ConfirmCurrent)],
        )
        .unwrap();
        assert_eq!(
            trial(&checked, &[(address, 8)]).active.as_deref(),
            Some("cobalt")
        );
    }
    // ECHO_CUE: width/order unknown, and two separate related reviews.
    t.features[0].width = None;
    t.features[0].options.clear();
    t.features[0].segments[0].source_bits = vec![2];
    t.features[0].segments[0].target_bits = None;
    for id in ["option-1", "option-2"] {
        let mut r = proposal(id, choice("unused", "Unused", "0"));
        r.candidate = None;
        t.reviews.push(r);
    }
    t.validate(&|| false).unwrap();
    assert_eq!(review::summary(&t).pending, 3);
    assert!(lookup::feature_value(&t, &t.features[0], "0", Radix::Binary).is_err());
    let (fixed, _) = Edit::SetMapping {
        feature: "arc".into(),
        mapping: Mapping {
            new_space: None,
            width: 1,
            parts: vec![Part {
                space: "stage".into(),
                address: "0x58".into(),
                source: "[2]".into(),
                target: "0".into(),
            }],
        },
    }
    .apply(t.clone(), &|| false)
    .unwrap();
    let checked = apply(
        &fixed,
        vec![resolution("base", review::Outcome::ConfirmCurrent)],
    )
    .unwrap();
    assert_eq!(review::summary(&checked).pending, 2);
    assert!(trial(&checked, &[("0x58", 0)]).active.is_none());
}
#[test]
fn option_metadata_does_not_disable_valid_rules() {
    let mut t = routes();
    t.reviews.clear();
    t.features[0].width = Some(2);
    t.features[0].segments[0].source_bits = vec![1, 0];
    t.features[0].segments[0].target_bits = Some(vec![1, 0]);
    t.features[0].options = vec![
        choice("quartz", "Quartz", "11"),
        choice("moonbow", "Moonbow", "01"),
    ];
    t.fields.push(Field {
        id: "code".into(),
        title: "Code".into(),
        level: Level::Option,
    });
    t.batches[0].selected_fields.push("code".into());
    for (id, cell, value, cache) in [
        ("missing", "E9", SourceValue::Missing, Cache::Missing),
        (
            "error",
            "E10",
            SourceValue::Error("#VALUE!".into()),
            Cache::Error,
        ),
        (
            "number-zero",
            "E6",
            SourceValue::Number("0".into()),
            Cache::Literal,
        ),
        (
            "text-zero",
            "E7",
            SourceValue::Text("0".into()),
            Cache::Literal,
        ),
        ("empty", "E8", SourceValue::Text("".into()), Cache::Literal),
    ] {
        t.evidence.push(evidence(id, cell, value, "", cache));
    }
    for (id, target) in [("missing", "quartz"), ("error", "moonbow")] {
        t.reviews.push(Review {
            id: format!("r-{id}"),
            batch: "first".into(),
            evidence: vec![id.into()],
            target: Some(target.into()),
            column: Column::Extra("code".into()),
            status: Status::Pending,
            reason: id.into(),
            candidate: None,
        });
    }
    t.validate(&|| false).unwrap();
    assert_eq!(review::summary(&t).pending, 2);
    assert_eq!(
        trial(&t, &[("0x8C3D", 3)]).active.as_deref(),
        Some("quartz")
    );
    assert_eq!(
        trial(&t, &[("0x8C3D", 1)]).active.as_deref(),
        Some("moonbow")
    );
    let (edited, _) = Edit::Text {
        target: "quartz".into(),
        column: Column::Extra("code".into()),
        value: Some("0".into()),
    }
    .apply(t, &|| false)
    .unwrap();
    let checked = apply(
        &edited,
        vec![resolution("r-missing", review::Outcome::ConfirmCurrent)],
    )
    .unwrap();
    assert_eq!(checked.reviews.len(), 1);
    assert_eq!(checked.reviews[0].id, "r-error");
    assert!(checked.baselines.is_empty());
}

#[test]
fn fixed_width_patterns_bits_and_cross_segment_trials() {
    let mut t = routes();
    t.reviews.clear();
    t.features[0].width = Some(3);
    t.features[0].segments[0].address = Some("0x8CE7".into());
    t.features[0].segments[0].source_bits = vec![5, 4, 3];
    t.features[0].segments[0].target_bits = Some(vec![2, 1, 0]);
    t.features[0].options = vec![
        choice("coral", "Coral", "000"),
        choice("amber", "Amber", "001"),
    ];
    t.reviews
        .push(proposal("lilac", choice("lilac-choice", "Lilac", "01x")));
    t.reviews
        .push(proposal("remaining", choice("other", "Other", "1xx")));
    t.validate(&|| false).unwrap();
    assert_eq!(
        trial(&t, &[("0x8CE7", 0xc9)]).active.as_deref(),
        Some("amber")
    );
    assert_eq!(
        trial(&t, &[("0x8CE7", 0xc8)]).active.as_deref(),
        Some("amber")
    );
    assert_eq!(
        trial(&t, &[("0x8CE7", 0xc1)]).active.as_deref(),
        Some("coral")
    );
    assert_eq!(
        lookup::feature_value(&t, &t.features[0], "010", Radix::Binary)
            .unwrap()
            .pending,
        vec!["lilac"]
    );
    let t = apply(&t, vec![resolution("lilac", review::Outcome::Adopt)]).unwrap();
    for bits in ["010", "011"] {
        assert_eq!(
            lookup::feature_value(&t, &t.features[0], bits, Radix::Binary)
                .unwrap()
                .active
                .as_deref(),
            Some("lilac-choice")
        );
    }
    assert_eq!(
        lookup::feature_value(&t, &t.features[0], "100", Radix::Binary)
            .unwrap()
            .pending,
        vec!["remaining"]
    );
    for raw in ["0x0", "1", "00", "0100", "00?", ""] {
        assert!(lookup::feature_value(&t, &t.features[0], raw, Radix::Binary).is_err());
    }
    assert_eq!(lookup::value("001", Radix::Binary, 3).unwrap(), "001");
    assert_eq!(lookup::value("1", Radix::Decimal, 3).unwrap(), "001");
    assert!(lookup::address_value("400", Radix::Hex, 10).is_err());
    assert_eq!(lookup::address_value("3ff", Radix::Hex, 10).unwrap(), 1023);
    assert_eq!(
        lookup::address_value("FFFFFFFF", Radix::Hex, 32).unwrap(),
        u32::MAX
    );
    assert!(lookup::address_value("100000000", Radix::Hex, 32).is_err());
    assert_eq!(
        lookup::value("10000000000000000", Radix::Hex, 65).unwrap(),
        format!("1{}", "0".repeat(64))
    );
    assert_eq!(
        lookup::value("18446744073709551616", Radix::Decimal, 65).unwrap(),
        format!("1{}", "0".repeat(64))
    );
    let mut crossed = t;
    crossed.reviews.clear();
    crossed.features[0].options.clear();
    crossed.features[0].segments = vec![
        Segment {
            space: "stage".into(),
            address: Some("0x919F".into()),
            source_bits: vec![3, 2],
            target_bits: Some(vec![1, 0]),
        },
        Segment {
            space: "stage".into(),
            address: Some("0x91A0".into()),
            source_bits: vec![5],
            target_bits: Some(vec![2]),
        },
    ];
    crossed.validate(&|| false).unwrap();
    assert_eq!(
        trial(&crossed, &[("0x919F", 8), ("0x91A0", 0x20)]).bits,
        "110"
    );
    assert_eq!(trial(&crossed, &[("0x919F", 8)]).bits, "?10");
    assert_eq!(trial(&crossed, &[("0x919F", 8), ("0x91A0", 0)]).bits, "010");
    crossed.features[0].segments.reverse();
    assert_eq!(
        trial(&crossed, &[("0x919F", 8), ("0x91A0", 0x20)]).bits,
        "110"
    );
    crossed.features[0].segments[0].target_bits = None;
    crossed.reviews.push(map_issue("order"));
    crossed.validate(&|| false).unwrap();
    let result = trial(&crossed, &[("0x919F", 8), ("0x91A0", 0x20)]);
    assert_eq!(result.bits, "?10");
    assert!(result.active.is_none() && result.pending.is_empty());
    assert!(
        lookup::address_values(
            &crossed,
            &crossed.features[0],
            &BTreeMap::from([(addr("0x919F"), 256)])
        )
        .is_err()
    );
}

#[test]
fn same_address_groups_and_wide_values_are_not_truncated() {
    let mut t = routes();
    t.reviews.clear();
    let f = &mut t.features[0];
    f.width = Some(2);
    f.segments = vec![
        Segment {
            space: "stage".into(),
            address: Some("0x8CE7".into()),
            source_bits: vec![5],
            target_bits: Some(vec![1]),
        },
        Segment {
            space: "stage".into(),
            address: Some("0x8CE7".into()),
            source_bits: vec![3],
            target_bits: Some(vec![0]),
        },
    ];
    f.options = vec![choice("a", "A", "01")];
    t.features.push(Feature {
        id: "other-feature".into(),
        name: "Other".into(),
        description: String::new(),
        width: Some(1),
        segments: vec![Segment {
            space: "stage".into(),
            address: Some("0x8CE7".into()),
            source_bits: vec![0],
            target_bits: Some(vec![0]),
        }],
        options: vec![choice("b", "B", "1")],
        extra: Extra::new(),
        evidence: vec![],
    });
    t.validate(&|| false).unwrap();
    let groups = lookup::addresses(&t, &t.features[0]);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].pairs, vec![(5, Some(1)), (3, Some(0))]);
    let vals = BTreeMap::from([(addr("0x8CE7"), 0xC9)]);
    assert_eq!(
        lookup::address_values(&t, &t.features[0], &vals)
            .unwrap()
            .active
            .as_deref(),
        Some("a")
    );
    assert_eq!(
        lookup::address_values(&t, &t.features[1], &vals)
            .unwrap()
            .active
            .as_deref(),
        Some("b")
    );
    t.features.truncate(1);
    t.spaces[0].valid_bits = 32;
    let f = &mut t.features[0];
    f.width = Some(65);
    f.segments = vec![
        Segment {
            space: "stage".into(),
            address: Some("0x1".into()),
            source_bits: (0..32).collect(),
            target_bits: Some((0..32).collect()),
        },
        Segment {
            space: "stage".into(),
            address: Some("0x2".into()),
            source_bits: (0..32).collect(),
            target_bits: Some((32..64).collect()),
        },
        Segment {
            space: "stage".into(),
            address: Some("0x3".into()),
            source_bits: vec![0],
            target_bits: Some(vec![64]),
        },
    ];
    let bits = format!("1{}1", "0".repeat(63));
    f.options = vec![choice("wide", "Wide", &bits)];
    t.validate(&|| false).unwrap();
    let vals = BTreeMap::from([(addr("0x1"), 1), (addr("0x2"), 0), (addr("0x3"), 1)]);
    let wide = lookup::address_values(&t, &t.features[0], &vals).unwrap();
    assert_eq!(wide.bits, bits);
    assert_eq!(wide.active.as_deref(), Some("wide"));
}

#[test]
fn empty_description_requires_a_real_cell_and_same_level_role() {
    // A candidate Feature can be preserved before review; its nested option
    // has a different description role. Blank unrelated evidence cannot own either.
    let mut t = routes();
    t.reviews.clear();
    let parent = &mut t.features[0];
    let key = Key {
        segments: parent.segments.clone(),
        rule: None,
    };
    parent.description = "Manual modification".into();
    parent.evidence.push("feature-desc".into());
    parent.options[0].evidence.push("option-desc".into());
    t.baselines.extend([
        Baseline {
            batch: "first".into(),
            target: parent.id.clone(),
            column: Column::Description,
            value: SourceValue::Text("Original feature".into()),
            key: key.clone(),
        },
        Baseline {
            batch: "first".into(),
            target: parent.options[0].id.clone(),
            column: Column::Description,
            value: SourceValue::Text("Original option".into()),
            key: Key {
                rule: Some(parent.options[0].rule.clone()),
                ..key
            },
        },
    ]);
    t.evidence.extend([
        evidence(
            "feature-desc",
            "J6",
            SourceValue::Text("Original feature".into()),
            "Original feature",
            Cache::Literal,
        ),
        evidence(
            "option-desc",
            "K6",
            SourceValue::Text("Original option".into()),
            "Original option",
            Cache::Literal,
        ),
        evidence(
            "feature-blank",
            "J7",
            SourceValue::Text("".into()),
            "",
            Cache::Literal,
        ),
        evidence(
            "option-blank",
            "K7",
            SourceValue::Text("".into()),
            "",
            Cache::Literal,
        ),
        evidence(
            "unselected",
            "L7",
            SourceValue::Text("".into()),
            "",
            Cache::Literal,
        ),
        evidence("absent", "J8", SourceValue::Missing, "", Cache::Literal),
        evidence(
            "formula-missing",
            "J9",
            SourceValue::Missing,
            "",
            Cache::Missing,
        ),
    ]);
    let mut f = parent.clone();
    f.id = "new-feature".into();
    f.name = "Second".into();
    f.description.clear();
    f.segments[0].address = Some("0x8C3E".into());
    f.evidence = vec!["feature-blank".into(), "unselected".into()];
    f.options = vec![choice("nested", "Second option", "0")];
    f.options[0].evidence = vec!["option-blank".into(), "unselected".into()];
    let review = Review {
        id: "proposal".into(),
        batch: "first".into(),
        evidence: f.evidence.clone(),
        target: None,
        column: Column::NewFeature,
        status: Status::Pending,
        reason: "covered".into(),
        candidate: Some(Candidate::Feature(f.clone())),
    };
    t.reviews.push(review);
    t.validate(&|| false).unwrap();
    let fields = review::source_fields(&t, &t.reviews[0]);
    for (id, cell) in [("new-feature", "feature-blank"), ("nested", "option-blank")] {
        let field = fields
            .iter()
            .find(|f| f.target == id && f.column == Column::Description)
            .unwrap();
        assert_eq!(field.evidence, vec![cell]);
        assert_eq!(field.inferred.as_deref(), Some(cell));
    }
    let adopted = apply(&t, vec![resolution("proposal", review::Outcome::Adopt)]).unwrap();
    for id in ["new-feature", "nested"] {
        assert!(adopted.baselines.iter().any(|b| b.target == id
            && b.column == Column::Description
            && b.value == SourceValue::Text("".into())));
    }
    assert_eq!(adopted.features[0].description, "Manual modification");
    assert!(adopted.baselines.iter().any(|b| b.target == "arc"
        && b.column == Column::Description
        && b.value == SourceValue::Text("Original feature".into())));
    // Same level must be proven. An absent literal or unselected blank
    // never owns Description; a linked formula without cache is explicit
    // evidence only, not an automatically inferred empty value.
    for link in ["unselected", "absent", "formula-missing"] {
        let mut no_cell = t.clone();
        let Some(Candidate::Feature(candidate)) = &mut no_cell.reviews[0].candidate else {
            panic!()
        };
        candidate.evidence = vec![link.into()];
        no_cell.reviews[0].evidence = vec![link.into()];
        let fields = review::source_fields(&no_cell, &no_cell.reviews[0]);
        let description = fields
            .iter()
            .find(|f| f.target == "new-feature" && f.column == Column::Description);
        if link == "formula-missing" {
            let field = description.unwrap();
            assert_eq!(field.evidence, vec![link]);
            assert!(field.inferred.is_none());
            let explicit = apply(
                &no_cell,
                vec![review::Resolution {
                    id: "proposal".into(),
                    outcome: review::Outcome::Adopt,
                    sources: vec![review::SourceLink {
                        target: "new-feature".into(),
                        column: Column::Description,
                        evidence: Some(link.into()),
                    }],
                }],
            )
            .unwrap();
            assert!(explicit.baselines.iter().any(|b| b.target == "new-feature"
                && b.column == Column::Description
                && b.value == SourceValue::Missing));
        } else {
            assert!(description.is_none());
            assert!(
                apply(
                    &no_cell,
                    vec![review::Resolution {
                        id: "proposal".into(),
                        outcome: review::Outcome::Adopt,
                        sources: vec![review::SourceLink {
                            target: "new-feature".into(),
                            column: Column::Description,
                            evidence: Some(link.into())
                        }],
                    }]
                )
                .is_err()
            );
        }
        let adopted = apply(
            &no_cell,
            vec![resolution("proposal", review::Outcome::Adopt)],
        )
        .unwrap();
        assert!(
            !adopted
                .baselines
                .iter()
                .any(|b| b.target == "new-feature" && b.column == Column::Description)
        );
    }
    // A previously explicitly confirmed Error is a role witness, not a
    // usable value. The next actual empty literal can still be corroborated.
    let original_error = SourceValue::Error("#VALUE!".into());
    t.evidence
        .iter_mut()
        .find(|e| e.id == "feature-desc")
        .unwrap()
        .stored = original_error.clone();
    t.baselines
        .iter_mut()
        .find(|b| b.target == "arc" && b.column == Column::Description)
        .unwrap()
        .value = original_error;
    t.validate(&|| false).unwrap();
    assert!(
        review::source_fields(&t, &t.reviews[0])
            .iter()
            .any(|f| f.target == "new-feature"
                && f.column == Column::Description
                && f.inferred.as_deref() == Some("feature-blank"))
    );
    t.baselines.retain(|b| b.target != "arc");
    assert!(
        !review::source_fields(&t, &t.reviews[0])
            .iter()
            .any(|f| f.target == "new-feature" && f.column == Column::Description)
    );
}
