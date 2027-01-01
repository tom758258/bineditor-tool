use bineditor_tool_option_table::{edit::*, *};

fn apply(t: &mut Box<Table>, edit: Edit) {
    let (updated, bytes) = edit.apply(t.clone(), &|| false).unwrap();
    let reopened = Codec::default()
        .read(&bytes, Kind::OptionTable, &|| false)
        .unwrap();
    let Document::Table(reopened) = reopened else {
        panic!()
    };
    assert_eq!(updated, reopened);
    *t = reopened;
}

fn part(address: &str, source: &str, target: &str) -> Part {
    Part {
        space: "stage".into(),
        address: address.into(),
        source: source.into(),
        target: target.into(),
    }
}

fn feature(parts: Vec<Part>, width: u16) -> Edit {
    Edit::AddFeature {
        name: "Beacon".into(),
        mapping: Mapping {
            new_space: Some(Space {
                id: "stage".into(),
                unit: "byte".into(),
                valid_bits: 8,
            }),
            width,
            parts,
        },
    }
}

fn choice(feature: &str, name: &str, raw: &str, radix: Radix, confirmed: bool) -> Edit {
    Edit::AddChoice {
        feature: feature.into(),
        name: name.into(),
        rule: RuleInput {
            raw: raw.into(),
            radix,
            confirmed,
        },
    }
}

fn text(id: &str, column: Column, value: Option<&str>) -> Edit {
    Edit::Text {
        target: id.into(),
        column,
        value: value.map(str::to_owned),
    }
}

#[test]
fn manual_fields_preserve_identity_level_and_absence() {
    let mut t = Box::new(Table::new("Signals"));
    apply(&mut t, feature(vec![part("31", "[0]", "")], 0));
    let id = t.features[0].id.clone();
    assert_eq!(t.features[0].width, Some(1));
    assert_eq!(t.features[0].segments[0].address.as_deref(), Some("0x31"));
    for (bits, label) in [("0", "Off"), ("1", "On")] {
        apply(&mut t, choice(&id, label, bits, Radix::Binary, false));
    }
    let on = t.features[0].options[1].id.clone();
    apply(&mut t, text(&id, Column::Name, Some("Light")));
    for (title, level) in [("Code", Level::Feature), ("Notes", Level::Option)] {
        apply(
            &mut t,
            Edit::AddField {
                title: title.into(),
                level,
            },
        );
    }
    let code = t.fields[0].id.clone();
    let notes = t.fields[1].id.clone();
    let set = |id: &str, v| text(id, Column::Extra(notes.clone()), v);
    assert_eq!(
        set(&id, Some("wrong"))
            .apply(t.clone(), &|| false)
            .unwrap_err(),
        Error::Invalid("extra")
    );
    apply(&mut t, text(&id, Column::Extra(code.clone()), Some("0019")));
    apply(&mut t, set(&on, Some("")));
    assert_eq!(t.features[0].options[1].extra[&notes], "");
    assert!(t.features[0].options[0].extra.is_empty());
    apply(&mut t, set(&on, None));
    assert!(t.features[0].options[1].extra.is_empty());
    apply(&mut t, set(&on, Some("第一行\n第二行")));
    apply(
        &mut t,
        Edit::RenameField {
            field: notes.clone(),
            title: "Label".into(),
        },
    );
    assert_eq!(t.features[0].id, id);
    assert_eq!(t.features[0].extra[&code], "0019");
    assert_eq!(t.features[0].options[1].extra[&notes], "第一行\n第二行");
    apply(&mut t, Edit::RemoveField(notes));
    assert!(t.features[0].options[1].extra.is_empty());
    apply(&mut t, Edit::RemoveFeature(id));
    assert!(
        t.features.is_empty()
            && t.removals.is_empty()
            && t.regions.is_empty()
            && t.baselines.is_empty()
    );
}

#[test]
fn explicit_pairings_and_radix_require_valid_disjoint_rules() {
    let mut t = Box::new(Table::new("Signals"));
    for (parts, width) in [
        (vec![part("", "[0]", "")], 1),
        (vec![part("31", "8", "")], 1),
        (vec![part("31", "[7,1]", "")], 2),
        (vec![part("31", "7", "1"), part("31", "7", "0")], 2),
        (vec![part("31", "7", "1"), part("32", "0", "")], 2),
        (vec![part("31", "[3:2]", "[0,0]")], 2),
        (vec![part("31", "1", "0")], 2),
    ] {
        assert!(feature(parts, width).apply(t.clone(), &|| false).is_err());
    }
    apply(
        &mut t,
        feature(
            vec![part("0x31", "[7,1]", "[1:0]"), part("32", "0", "2")],
            3,
        ),
    );
    let id = t.features[0].id.clone();
    assert_eq!(
        t.features[0].segments[0].target_bits.as_deref(),
        Some(&[1, 0][..])
    );
    apply(&mut t, choice(&id, "Blue", " 5 ", Radix::Decimal, false));
    assert_eq!(t.features[0].options[0].rule.raw, " 5 ");
    assert_eq!(t.features[0].options[0].rule.bits, "101");
    for (raw, radix, confirmed, path) in [
        ("01", Radix::Binary, true, "options.rule"),
        ("8", Radix::Hex, true, "options.rule"),
        ("01x", Radix::Binary, false, "options.confirm"),
        ("1xx", Radix::Binary, true, "options.overlap"),
    ] {
        assert_eq!(
            choice(&id, "Red", raw, radix, confirmed)
                .apply(t.clone(), &|| false)
                .unwrap_err(),
            Error::Invalid(path)
        );
    }
    apply(&mut t, choice(&id, "Red", "01X", Radix::Binary, true));
    assert_eq!(t.features[0].options[1].rule.bits, "01x");
    let overlap = choice(&id, "Green", "2", Radix::Hex, false);
    assert_eq!(
        overlap.apply(t, &|| false).unwrap_err(),
        Error::Invalid("options.overlap")
    );
}

#[test]
fn only_confirmed_original_keys_survive_removal() {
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
    let key = Key {
        segments: t.features[0].segments.clone(),
        rule: Some(t.features[0].options[0].rule.clone()),
    };
    let baseline = Baseline {
        batch: "first".into(),
        target: "north".into(),
        column: Column::Name,
        value: SourceValue::Text("North arc".into()),
        key: key.clone(),
    };
    t.baselines.push(baseline.clone());
    t.features[0].options[0].evidence = vec!["address".into()];
    let reviews = t.reviews.clone();
    apply(&mut t, text("north", Column::Name, Some("北側弧線")));
    apply(
        &mut t,
        Edit::SetMapping {
            feature: "arc".into(),
            mapping: Mapping {
                width: 1,
                new_space: None,
                parts: vec![part("33", "0", "")],
            },
        },
    );
    apply(
        &mut t,
        Edit::SetRule {
            choice: "north".into(),
            rule: RuleInput {
                raw: "0".into(),
                radix: Radix::Binary,
                confirmed: false,
            },
        },
    );
    assert_eq!(t.baselines, [baseline]);
    let remove = Edit::RemoveChoice("north".into());
    let keep = t.clone();
    assert_eq!(
        remove.clone().apply(t.clone(), &|| true).unwrap_err(),
        Error::Cancelled
    );
    assert_eq!(t, keep);
    apply(&mut t, remove);
    assert_eq!(t.reviews, reviews);
    assert!(t.baselines.is_empty() && t.features[0].options.is_empty());
    assert_eq!(t.evidence, keep.evidence);
    assert_eq!(
        t.removals,
        [Removal {
            region: "routes".into(),
            parent: Some("arc".into()),
            key: key.clone()
        }]
    );
    apply(&mut t, Edit::RemoveFeature("arc".into()));
    assert!(t.reviews.is_empty() && t.evidence.is_empty());
    assert_eq!(
        t.removals,
        [Removal {
            region: "routes".into(),
            parent: None,
            key: Key { rule: None, ..key }
        }]
    );
}

#[test]
fn automatic_defaults_do_not_resolve_unknown_source_data() {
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
    t.features[0].options.clear();
    t.features[0].width = None;
    t.features[0].segments[0].target_bits = None;
    t.features[0].segments[0].address = None;
    t.reviews[0].column = Column::Mapping;
    t.reviews[0].candidate = None;
    t.fields.push(Field {
        id: "code".into(),
        title: "Code".into(),
        level: Level::Feature,
    });
    t.batches[0].selected_fields.push("code".into());
    let pending = t.reviews.clone();
    apply(&mut t, text("arc", Column::Name, Some("Beacon")));
    assert!(!t.features[0].mapping_complete());
    assert_eq!(t.reviews, pending);
    for (width, target) in [(0, "0"), (1, "")] {
        let edit = Edit::SetMapping {
            feature: "arc".into(),
            mapping: Mapping {
                width,
                new_space: None,
                parts: vec![part("31", "4", target)],
            },
        };
        assert!(edit.apply(t.clone(), &|| false).is_err());
    }
    assert_eq!(
        Edit::RemoveField("code".into())
            .apply(t, &|| false)
            .unwrap_err(),
        Error::Invalid("fields.source")
    );
}
