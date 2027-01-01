use super::{Temp, ods, p, xlsx};
use bineditor_tool_core::safe_output::{Reservations, Session};
use bineditor_tool_option_table::{
    extract::*,
    storage::{Binding, Destination, Status as Saved},
    workbook::{Limits, Workbook},
    *,
};
use std::fs;

fn space() -> Space {
    Space {
        id: "stage".into(),
        unit: "byte".into(),
        valid_bits: 8,
    }
}
fn row(values: &str) -> String {
    let mut out = String::from("<row>");
    for s in values.split('|') {
        out.push_str(&format!(r#"<c t="str"><v>{s}</v></c>"#));
    }
    out + "</row>"
}
fn x(rows: &str, merges: &str) -> Vec<u8> {
    let mut body = format!("<sheetData>{rows}</sheetData><mergeCells>");
    for range in merges.split_whitespace() {
        body.push_str(&format!(r#"<mergeCell ref="{range}"/>"#))
    }
    xlsx(&(body + "</mergeCells>"))
}
fn output(b: &Workbook, req: &Request) -> Table {
    preview(b, req, &|_| false)
        .unwrap()
        .finish(b, req, |_| true, &|_| false)
        .unwrap()
}
fn input(b: &Workbook) -> Input {
    let found = suggest(b, &|_| false).unwrap();
    let [s] = &found[..] else { panic!("{found:?}") };
    let inspect = inspect(b, s.area, &|_| false).unwrap();
    Input::new(s.area, inspect.suggested, space())
}

#[test]
fn covered_pair_is_one_decision_and_survives_independent_reopen() {
    let tmp = Temp::new();
    let src = tmp.path("測 試.xlsx");
    let header = row("Address|Bit|Name|Value|Option|Code");
    let arc = row("0x8C3D|4|ARC_ROUTE|1|North arc|private-marker");
    let other = r#"<row><c r="D3"><v>0</v></c><c t="str"><v>South arc</v></c></row>"#;
    let data = x(&(header + &arc + other), "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3");
    fs::write(&src, &data).unwrap();
    let mut protected = Reservations::default();
    let book = Workbook::open(&src, Limits::default(), &mut protected, &|_| false).unwrap();
    let req = Request::new("Lights", vec![input(&book)]);
    let mut session = Session::default();
    for (n, decision) in [None, Some(Decision::Adopt), Some(Decision::SourceOnly)]
        .into_iter()
        .enumerate()
    {
        let mut draft = preview(&book, &req, &|_| false).unwrap();
        assert_eq!(draft.summary().pending, 1);
        let review = &draft.table().reviews[0];
        assert_eq!(review.evidence.len(), 2);
        let id = review.id.clone();
        if let Some(d) = decision {
            draft.resolve(&id, d, &|_| false).unwrap()
        }
        let mut t = draft.finish(&book, &req, |_| true, &|_| false).unwrap();
        t.features[0].options[0].name = "北側弧線".into();
        let doc = Document::Table(Box::new(t));
        let path = tmp.path(&format!("copy{n}"));
        let mut binding = Binding::new(Kind::OptionTable);
        let result = binding
            .prepare(&doc, 1, Destination::New(&path), &protected, |_| false)
            .unwrap()
            .run(&mut session, &mut ())
            .unwrap();
        assert!(matches!(result.status, Saved::Saved));
        assert!(!binding.modified(1));
        assert!(!fs::read_to_string(path).unwrap().contains("private-marker"));
    }
    assert_eq!(fs::read(&src).unwrap(), data);
    drop(book);
    fs::rename(&src, tmp.path("moved")).unwrap();
    for (n, (options, pending)) in [(1, 1), (2, 0), (1, 0)].into_iter().enumerate() {
        let (Document::Table(t), _) = Binding::open(
            &tmp.path(&format!("copy{n}")),
            Kind::OptionTable,
            1,
            &|| false,
        )
        .unwrap() else {
            unreachable!()
        };
        let f = &t.features[0];
        assert_eq!(f.options.len(), options);
        assert_eq!(
            t.reviews
                .iter()
                .filter(|r| r.status == Status::Pending)
                .count(),
            pending
        );
        assert_eq!(f.options[0].name, "北側弧線");
        assert!(t.baselines.iter().any(
            |x| x.target == f.options[0].id && x.value == SourceValue::Text("North arc".into())
        ));
        assert!(
            t.evidence
                .iter()
                .any(|x| x.cell == "E3" && x.display == "South arc")
        );
        if n == 1 {
            assert_eq!(f.options[1].name, "South arc");
            assert!(
                t.baselines
                    .iter()
                    .any(|x| x.target == f.options[1].id && x.column == Column::Rule)
            );
        }
        if n == 2 {
            assert!(t.reviews[0].candidate.is_none())
        }
    }
    // The deferred preview is no longer present. Recover only provable
    // source ownership from the saved same-batch evidence, and compare to
    // the already verified preview-adopted copy, without reopening XLSX.
    let (Document::Table(pending), _) =
        Binding::open(&tmp.path("copy0"), Kind::OptionTable, 1, &|| false).unwrap()
    else {
        panic!()
    };
    let (Document::Table(expected), _) =
        Binding::open(&tmp.path("copy1"), Kind::OptionTable, 1, &|| false).unwrap()
    else {
        panic!()
    };
    let action = edit::Edit::Review(vec![review::Resolution {
        id: pending.reviews[0].id.clone(),
        outcome: review::Outcome::Adopt,
        sources: vec![],
    }]);
    let (actual, _) = action.apply(pending, &|| false).unwrap();
    assert_eq!(actual.features, expected.features);
    let by_field = |t: &Table| {
        t.baselines
            .iter()
            .map(|b| {
                (
                    (b.target.clone(), b.column.clone()),
                    (b.value.clone(), b.key.clone()),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(by_field(&actual), by_field(&expected));
}
#[test]
fn moved_columns_require_review_and_patterns_require_adoption() {
    let tmp = Temp::new();
    let mut res = Reservations::default();
    let mut books = vec![];
    for (i, code) in ["Code|", ""].into_iter().enumerate() {
        let head = row(&format!(
            "Address|Bit|Name|{code}Value|Option|Description|Notes"
        ));
        let coral = row(&format!(
            "0x8CE7|[5:3]|VENUE|{}000|Coral|West|Deck A",
            if i == 0 { "0019|" } else { "" }
        ));
        let mut xml = head + &coral;
        let col = if i == 0 { "E" } else { "D" };
        for (n, values) in [
            "001|Amber|East|Deck B",
            "01x|Lilac|Sky|Deck C",
            "1xx|Jade|Sea|Deck D",
        ]
        .iter()
        .enumerate()
        {
            xml.push_str(&row(values).replacen("<c ", &format!(r#"<c r="{col}{}" "#, n + 3), 1));
        }
        let path = tmp.path(&i.to_string());
        fs::write(&path, x(&xml, "A2:A5 B2:B5 C2:C5")).unwrap();
        books.push(Workbook::open(&path, Limits::default(), &mut res, &|_| false).unwrap());
    }
    let mut old = input(&books[0]);
    for c in &mut old.columns {
        if let Role::Custom(k) = &mut c.role {
            k.selected = true;
            if k.title == "Code" {
                k.level = Level::Feature
            }
        }
    }
    let template = old.template("Original").unwrap();
    let first = output(&books[0], &Request::new("Arc", vec![old]));
    assert_eq!(first.features[0].extra.values().next().unwrap(), "0019");
    let b = &books[1];
    let mut new = input(b);
    let info = inspect(b, new.area, &|_| false).unwrap();
    assert!(info.review(&template, &[3], |_| false, &|_| false).is_err());
    new.columns = info.review(&template, &[3], |_| true, &|_| false).unwrap();
    assert_eq!(template.columns[4].offset, 4);
    assert_eq!(new.columns[3].offset, 3);
    // Missing hints use the role to locate both stationary and moved columns.
    let mut hints = template.clone();
    hints.columns[2].header.clear();
    hints.columns[4].header.clear();
    assert_eq!(
        info.review(&hints, &[3], |_| true, &|_| false).unwrap(),
        new.columns
    );
    assert!(hints.columns[4].header.is_empty());
    let req = Request::new("Arc", vec![new]);
    let mut view = preview(b, &req, &|_| false).unwrap();
    let f = &view.table().features[0];
    assert_eq!(f.options.len(), 2);
    assert_eq!(f.options[1].extra.values().next().unwrap(), "Deck B");
    assert_eq!(view.summary().pending, 2);
    let id = view.table().reviews[0].id.clone();
    assert!(view.conflicts(&id, &|_| false).unwrap().is_empty());
    view.resolve(&id, Decision::Adopt, &|_| false).unwrap();
    let adopted = view.finish(b, &req, |_| true, &|_| false).unwrap();
    assert_eq!(adopted.features[0].options[2].rule.bits, "01x");
    assert_eq!(adopted.reviews.len(), 1);
}
#[test]
fn struck_bits_hold_dependent_rules_and_cached_address_needs_a_base() {
    let dir = Temp::new();
    let path = dir.path("修訂.ods");
    let header = ["Address", "Bit", "Name", "Value", "Option"]
        .map(|s| format!(r#"<t:table-cell o:value-type="string"><v:p>{s}</v:p></t:table-cell>"#))
        .join("");
    let bytes = ods(&format!(
        r#"<t:table-row>{header}</t:table-row>
    <t:table-row><t:table-cell t:number-rows-spanned="2" t:formula="of:=88" o:value-type="float" o:value="88"><v:p>$ 88</v:p></t:table-cell>
    <t:table-cell t:number-rows-spanned="2" o:value-type="string"><v:p>[<v:span v:style-name="cut">4:</v:span>2]</v:p></t:table-cell>
    <t:table-cell t:number-rows-spanned="2" o:value-type="string"><v:p>Echo</v:p></t:table-cell>
    <t:table-cell o:value-type="string"><v:p>0</v:p></t:table-cell><t:table-cell o:value-type="string"><v:p>Low</v:p></t:table-cell></t:table-row>
    <t:table-row><t:covered-table-cell t:number-columns-repeated="3"/><t:table-cell o:value-type="string"><v:p>1</v:p></t:table-cell><t:table-cell o:value-type="string"><v:p>High</v:p></t:table-cell></t:table-row>"#
    ));
    fs::write(&path, &bytes).unwrap();
    let b = super::open(&path, Limits::default()).unwrap();
    let mut req = Request::new("Sky", vec![input(&b)]);
    let view = preview(&b, &req, &|_| false).unwrap();
    assert_eq!(view.formulas().len(), 1);
    assert_eq!(
        view.summary(),
        Summary {
            pending: 3,
            affected_features: 1,
            incomplete_mappings: 1
        }
    );
    let t = view.finish(&b, &req, |_| true, &|_| false).unwrap();
    assert_eq!(t.features[0].width, None);
    assert!(t.features[0].options.is_empty());
    assert!(
        t.evidence
            .iter()
            .any(|e| e.runs.iter().any(|r| r.strike && r.text == "4:"))
    );
    req.inputs[0].corrections.insert(p(2, 2), "[2]".into());
    for (radix, source, want) in [
        (Radix::Auto, Source::Display, None),
        (Radix::Hex, Source::Display, Some("0x88")),
        (Radix::Decimal, Source::Stored, Some("0x58")),
    ] {
        req.inputs[0].columns[0].radix = radix;
        req.inputs[0].columns[0].source = source;
        let t = output(&b, &req);
        assert_eq!(t.features[0].segments[0].address.as_deref(), want);
        assert_eq!(t.features[0].options.len(), 2);
        assert_eq!(t.baselines.is_empty(), want.is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn manual_values_only_claim_baselines_for_original_sources() {
    let tmp = Temp::new();
    let src = tmp.path("beacon.xlsx");
    let xml = row("Address|Bit|Name|Value|Option|Notes")
        + "<row/><row/>"
        + &row("0x31|[0]|Beacon|1|Original")
        + &row("0x31|[0]|Beacon|1|Original|")
        + r#"<row><c r="F6" t="str"><v>Shared</v></c></row>"#
        + &row("0x31|[0]|Beacon|1|Original");
    fs::write(&src, x(&xml, "F6:F7")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    for (n, expected, note) in [
        (2, 0, None),
        (3, 0, None),
        (4, 4, None),
        (5, 5, Some("")),
        (7, 5, Some("Shared")),
    ] {
        let area = Area {
            sheet: 0,
            header: Some(1),
            range: workbook::Rect::new(n, 1, n, 6).unwrap(),
        };
        let mut columns = inspect(&book, area, &|_| false).unwrap().suggested;
        let Role::Custom(notes) = &mut columns[5].role else {
            unreachable!()
        };
        notes.selected = true;
        let mut selected = Input::new(area, columns, space());
        if n <= 3 {
            let (bit, rule) = if n == 3 {
                ("[2:0]", "01x")
            } else {
                ("[0]", "1")
            };
            for (col, text) in [(1, "0x31"), (2, bit), (3, "Beacon"), (4, rule)] {
                selected.corrections.insert(p(n, col), text.into());
            }
        }
        selected.corrections.insert(p(n, 5), "On".into());
        selected.corrections.insert(p(n, 6), "Manual note".into());
        let req = Request::new("Pier", vec![selected]);
        let mut draft = preview(&book, &req, &|_| false).unwrap();
        if n == 3 {
            let id = draft.table().reviews[0].id.clone();
            draft.resolve(&id, Decision::Adopt, &|_| false).unwrap();
        }
        let t = draft.finish(&book, &req, |_| true, &|_| false).unwrap();
        let option = &t.features[0].options[0];
        assert_eq!(option.name, "On");
        assert_eq!(option.extra[&t.fields[0].id], "Manual note");
        assert_eq!(t.baselines.len(), expected);
        let original = t
            .baselines
            .iter()
            .find(|b| matches!(b.column, Column::Extra(_)));
        assert_eq!(
            original.map(|b| &b.value),
            note.map(|s| SourceValue::Text(s.into())).as_ref()
        );
        if n >= 4 {
            assert!(t.baselines.iter().any(|b| b.target == option.id
                && b.column == Column::Name
                && b.value == SourceValue::Text("Original".into())));
        }
    }
}

#[test]
fn unselected_text_cannot_cross_a_merge_or_a_batch() {
    let tmp = Temp::new();
    let src = tmp.path("extra.xlsx");
    let head = row("Address|Bit|Name|Value|Option|Code|Description");
    let data = x(
        &(head + &row("0x51|0|Wind|1|Blue|never-export") + &row("0x52|0|Sky|1|Grey|0019")),
        "F2:G2",
    );
    fs::write(&src, data).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let mut a = input(&book);
    let mut b = a.clone();
    a.area.range.last.row = 2;
    b.area.range.first.row = 3;
    let Role::Custom(code) = &mut b.columns[5].role else {
        unreachable!()
    };
    code.selected = true;
    let t = output(&book, &Request::new("Views", vec![a, b]));
    assert!(t.batches[0].selected_fields.is_empty());
    assert_eq!(t.batches[1].selected_fields.len(), 1);
    assert!(t.features[0].options[0].description.is_empty());
    assert_eq!(
        t.features[1].options[0].extra.values().next().unwrap(),
        "0019"
    );
    assert!(!serde_json::to_string(&t).unwrap().contains("never-export"));
}

#[test]
fn template_samples_follow_the_selected_rows_source_cells() {
    let tmp = Temp::new();
    let src = tmp.path("clipped.xlsx");
    let xml = row("Address|Bit|Name|Value|Option")
        + r#"<row><c t="str"><v>?</v></c><c t="str"><v>[?]</v></c><c><v>77</v></c>
             <c><v>0</v></c><c t="str"><v>Sea</v></c></row>
             <row><c r="E3" t="str"><v>Sky</v></c></row>"#;
    fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let mut selected = input(&book);
    let template = selected.template("Lights").unwrap();
    selected.area.range.first.row = 3;
    let scan = inspect(&book, selected.area, &|_| false).unwrap();
    let changes = scan.compare(&template, &|_| false).unwrap();
    for (i, change) in changes.iter().take(3).enumerate() {
        assert_eq!(scan.columns[i].sample, Some(p(2, 1 + i as u32)));
        assert_eq!(change.status, MatchStatus::SampleMismatch);
    }
    assert_eq!(scan.columns[3].sample, None);
    assert_eq!(scan.columns[4].sample, Some(p(3, 5)));
    assert!(scan.review(&template, &[], |_| true, &|_| false).is_err());
}

#[test]
fn conflicting_address_cannot_authorize_later_options() {
    let tmp = Temp::new();
    let src = tmp.path("addresses.xlsx");
    let different = r#"<c t="str"><v>0x32</v></c>"#;
    for (first, next, merge) in [
        ("0x31", different, "A3:A4"),
        ("0x31", different, ""),
        ("88", r#"<c t="str"><v>89</v></c>"#, "A3:A4"),
        ("0x31", "<c><f>1+1</f></c>", "A3:A4"),
        ("0x31", r#"<c t="e"><f>NA()</f><v>#N/A</v></c>"#, "A3:A4"),
        ("88", "", "A2:A4"),
    ] {
        let xml = row("Address|Bit|Name|Value|Option")
            + &row(&format!("{first}|[2:1]|Wind|00|Red"))
            + &format!(
                r#"<row>{next}<c r="D3" t="str"><v>01</v></c><c t="str"><v>Blue</v></c></row>
               <row><c r="D4" t="str"><v>10</v></c><c t="str"><v>Green</v></c></row>"#
            );
        fs::write(&src, x(&xml, &format!("B2:B4 C2:C4 {merge}"))).unwrap();
        let book = super::open(&src, Limits::default()).unwrap();
        let mut area = input(&book);
        area.columns[0].blank = Blank::CarryWithinBlock;
        let t = output(&book, &Request::new("Sky", vec![area.clone()]));
        if next.is_empty() {
            // All three options share the same unresolved address.
            assert!(!t.features[0].mapping_complete());
            assert_eq!(t.features[0].options.len(), 3);
            continue;
        }
        assert_eq!(t.features[0].options.len(), 1);
        assert_eq!(t.features[0].options[0].name, "Red");
        assert_eq!(
            t.reviews
                .iter()
                .filter(|r| r.column == Column::NewOption && r.candidate.is_none())
                .count(),
            2
        );
        assert!(t.baselines.is_empty());
        area.continuations.insert(4, 2);
        assert!(preview(&book, &Request::new("Sky", vec![area]), &|_| false).is_err());
    }
}

#[test]
fn delivery_checks_the_request_and_source_after_confirmation() {
    let tmp = Temp::new();
    let src = tmp.path("review.xlsx");
    let make = |label: &str| {
        x(
            &(row("Address|Bit|Name|Value|Option") + &row(&format!("0x10|3|Sky|1|{label}"))),
            "",
        )
    };
    fs::write(&src, make("North")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let mut req = Request::new("Sky", vec![input(&book)]);
    let get = |r: &Request| preview(&book, r, &|_| false).unwrap();
    let old = get(&req);
    req.revision += 1;
    assert!(matches!(
        old.finish(&book, &req, |_| panic!(), &|_| false),
        Err(extract::Failure::Stale)
    ));
    for step in [Step::Columns, Step::Group, Step::Rules, Step::Validate] {
        assert!(matches!(
            preview(&book, &req, &|s| s == step),
            Err(extract::Failure::Cancelled)
        ));
    }
    assert!(matches!(
        get(&req).finish(&book, &req, |_| true, &|s| s == Step::Deliver),
        Err(extract::Failure::Cancelled)
    ));
    let changed = make("South");
    let result = get(&req).finish(
        &book,
        &req,
        |_| {
            fs::write(&src, &changed).unwrap();
            true
        },
        &|_| false,
    );
    assert!(matches!(result, Err(extract::Failure::Stale)));
    assert_eq!(fs::read(&src).unwrap(), changed);
}

#[test]
fn extraction_offline_adoption_preserves_explicit_empty_description() {
    let tmp = Temp::new();
    let src = tmp.path("independent-description.xlsx");
    let xml = row("Address|Bit|Name|Value|Option|Description")
        + &row("0x31|0|Beacon|1|On|First explanation")
        + r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c><c t="str"><v></v></c></row>"#;
    fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let req = Request::new("Beacon", vec![input(&book)]);
    let pending = preview(&book, &req, &|_| false)
        .unwrap()
        .finish(&book, &req, |_| true, &|_| false)
        .unwrap();
    assert_eq!(pending.reviews.len(), 1);
    let id = pending.reviews[0].id.clone();
    let mut direct = preview(&book, &req, &|_| false).unwrap();
    direct.resolve(&id, Decision::Adopt, &|_| false).unwrap();
    let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
    let expected_id = expected.features[0].options[1].id.clone();
    assert!(
        expected.baselines.iter().any(|b| b.target == expected_id
            && b.column == Column::Description
            && b.value == SourceValue::Text("".into())),
        "fixture must have explicit empty sourced description"
    );
    drop(book);
    fs::remove_file(&src).unwrap();
    let encoded = Codec::default()
        .write(&Document::Table(Box::new(pending)), &|| false)
        .unwrap();
    let saved = tmp.path("pending-table.bopt.json");
    fs::write(&saved, &encoded).unwrap();
    let (Document::Table(reopened), _) =
        Binding::open(&saved, Kind::OptionTable, 1, &|| false).unwrap()
    else {
        panic!()
    };
    let fields = review::source_fields(&reopened, &reopened.reviews[0]);
    let (actual, actual_bytes) = edit::Edit::Review(vec![review::Resolution {
        id,
        outcome: review::Outcome::Adopt,
        sources: vec![],
    }])
    .apply(reopened, &|| false)
    .unwrap();
    fs::write(tmp.path("adopted-table.bopt.json"), actual_bytes).unwrap();
    assert_eq!(expected.features, actual.features);
    let has_field = fields
        .iter()
        .any(|f| f.target == expected_id && f.column == Column::Description);
    let has_baseline = actual.baselines.iter().any(|b| {
        b.target == expected_id
            && b.column == Column::Description
            && b.value == SourceValue::Text("".into())
    });
    println!(
        "original preview baseline=true, reopened source field={}, reopened adopted baseline={}, saved pending unchanged={}",
        has_field,
        has_baseline,
        fs::read(&saved).unwrap() == encoded
    );
    assert!(
        has_field && has_baseline,
        "Saved candidate cannot confirm the explicitly empty Description source; reopened adoption lost explicit empty baseline. fields={fields:?}"
    );
}

#[test]
fn extraction_offline_absent_description_does_not_claim_source() {
    let tmp = Temp::new();
    let src = tmp.path("independent-absent-description.xlsx");
    let xml = row("Address|Bit|Name|Value|Option|Description")
        + &row("0x31|0|Beacon|1|On|First explanation")
        + r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c></row>"#;
    fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let req = Request::new("Beacon", vec![input(&book)]);
    let pending = preview(&book, &req, &|_| false)
        .unwrap()
        .finish(&book, &req, |_| true, &|_| false)
        .unwrap();
    let id = pending.reviews[0].id.clone();
    let mut direct = preview(&book, &req, &|_| false).unwrap();
    direct.resolve(&id, Decision::Adopt, &|_| false).unwrap();
    let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
    let candidate_id = expected.features[0].options[1].id.clone();
    assert!(
        !expected
            .baselines
            .iter()
            .any(|b| b.target == candidate_id && b.column == Column::Description)
    );
    drop(book);
    fs::remove_file(src).unwrap();
    let encoded = Codec::default()
        .write(&Document::Table(Box::new(pending)), &|| false)
        .unwrap();
    let Document::Table(reopened) = Codec::default()
        .read(&encoded, Kind::OptionTable, &|| false)
        .unwrap()
    else {
        panic!()
    };
    let (actual, _) = edit::Edit::Review(vec![review::Resolution {
        id,
        outcome: review::Outcome::Adopt,
        sources: vec![],
    }])
    .apply(reopened, &|| false)
    .unwrap();
    assert_eq!(actual.features, expected.features);
    assert!(
        !actual
            .baselines
            .iter()
            .any(|b| b.target == candidate_id && b.column == Column::Description)
    );
}

#[test]
fn extraction_offline_missing_formula_corrected_to_empty_description() {
    let tmp = Temp::new();
    let src = tmp.path("confirmed-empty-formula.xlsx");
    let xml = row("Address|Bit|Name|Value|Option|Description")
        + &row("0x31|0|Beacon|1|On|First explanation")
        + r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c><c r="F3"><f>1+2</f></c></row>"#;
    fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let mut chosen = input(&book);
    // The user explicitly reviews the missing formula and supplies the empty string.
    chosen.corrections.insert(p(3, 6), String::new());
    let req = Request::new("Beacon", vec![chosen]);
    let pending = preview(&book, &req, &|_| false)
        .unwrap()
        .finish(&book, &req, |_| true, &|_| false)
        .unwrap();
    assert_eq!(pending.reviews.len(), 1);
    let review_id = pending.reviews[0].id.clone();
    let formula = pending.evidence.iter().find(|e| e.cell == "F3").unwrap();
    assert_eq!(formula.stored, SourceValue::Missing);
    assert_eq!(formula.cache, Cache::Missing);
    let formula_id = formula.id.clone();
    let mut direct = preview(&book, &req, &|_| false).unwrap();
    direct
        .resolve(&review_id, Decision::Adopt, &|_| false)
        .unwrap();
    let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
    let candidate_id = expected.features[0].options[1].id.clone();
    assert!(
        expected.baselines.iter().any(|b| b.target == candidate_id
            && b.column == Column::Description
            && b.value == SourceValue::Missing),
        "direct preview must retain the original missing-cache formula, not a literal empty cell"
    );
    drop(book);
    fs::remove_file(src).unwrap();
    let bytes = Codec::default()
        .write(&Document::Table(Box::new(pending)), &|| false)
        .unwrap();
    let Document::Table(reopened) = Codec::default()
        .read(&bytes, Kind::OptionTable, &|| false)
        .unwrap()
    else {
        panic!()
    };
    let fields = review::source_fields(&reopened, &reopened.reviews[0]);
    assert!(
        fields.iter().any(|f| f.target == candidate_id
            && f.column == Column::Description
            && f.evidence.contains(&formula_id)),
        "The actual confirmed formula source must at least be explicitly selectable, not discarded. fields={fields:?}"
    );
    let link = review::SourceLink {
        target: candidate_id.clone(),
        column: Column::Description,
        evidence: Some(formula_id),
    };
    let (actual, _) = edit::Edit::Review(vec![review::Resolution {
        id: review_id,
        outcome: review::Outcome::Adopt,
        sources: vec![link],
    }])
    .apply(reopened, &|| false)
    .unwrap();
    assert!(
        actual.baselines.iter().any(|b| b.target == candidate_id
            && b.column == Column::Description
            && b.value == SourceValue::Missing),
        "missing formula cannot become a literal empty value"
    );
}

#[test]
fn extraction_offline_error_cell_explicit_correction_preserves_original_kind() {
    let tmp = Temp::new();
    let src = tmp.path("confirmed-error.xlsx");
    let xml = row("Address|Bit|Name|Value|Option|Description")
        + &row("0x31|0|Beacon|1|On|First explanation")
        + r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c><c r="F3" t="e"><v>#VALUE!</v></c></row>"#;
    fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let mut chosen = input(&book);
    chosen.corrections.insert(p(3, 6), "Reviewed note".into());
    let req = Request::new("Beacon", vec![chosen]);
    let pending = preview(&book, &req, &|_| false)
        .unwrap()
        .finish(&book, &req, |_| true, &|_| false)
        .unwrap();
    assert_eq!(pending.reviews.len(), 1);
    let id = pending.reviews[0].id.clone();
    let source = pending.evidence.iter().find(|e| e.cell == "F3").unwrap();
    assert_eq!(source.stored, SourceValue::Error("#VALUE!".into()));
    let source_id = source.id.clone();
    let mut direct = preview(&book, &req, &|_| false).unwrap();
    direct.resolve(&id, Decision::Adopt, &|_| false).unwrap();
    let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
    let candidate_id = expected.features[0].options[1].id.clone();
    assert_eq!(expected.features[0].options[1].description, "Reviewed note");
    assert!(expected.baselines.iter().any(|b| b.target == candidate_id
        && b.column == Column::Description
        && b.value == SourceValue::Error("#VALUE!".into())));
    drop(book);
    fs::remove_file(src).unwrap();
    let bytes = Codec::default()
        .write(&Document::Table(Box::new(pending)), &|| false)
        .unwrap();
    let Document::Table(reopened) = Codec::default()
        .read(&bytes, Kind::OptionTable, &|| false)
        .unwrap()
    else {
        panic!()
    };
    let fields = review::source_fields(&reopened, &reopened.reviews[0]);
    assert!(
        fields.iter().any(|f| f.target == candidate_id
            && f.column == Column::Description
            && f.evidence.contains(&source_id)),
        "existing confirmed original error cell cannot be explicitly associated with manually corrected text: {fields:?}"
    );
    let link = review::SourceLink {
        target: candidate_id.clone(),
        column: Column::Description,
        evidence: Some(source_id),
    };
    let (actual, _) = edit::Edit::Review(vec![review::Resolution {
        id,
        outcome: review::Outcome::Adopt,
        sources: vec![link],
    }])
    .apply(reopened, &|| false)
    .unwrap();
    assert_eq!(actual.features[0].options[1].description, "Reviewed note");
    assert!(actual.baselines.iter().any(|b| b.target == candidate_id
        && b.column == Column::Description
        && b.value == SourceValue::Error("#VALUE!".into())));
}

#[test]
fn extraction_offline_pure_manual_description_no_original_cell() {
    let tmp = Temp::new();
    let src = tmp.path("manual-description.xlsx");
    let xml = row("Address|Bit|Name|Value|Option|Description")
        + &row("0x31|0|Beacon|1|On|First explanation")
        + r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c></row>"#;
    fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
    let book = super::open(&src, Limits::default()).unwrap();
    let mut chosen = input(&book);
    chosen.corrections.insert(p(3, 6), "Reviewed note".into());
    let req = Request::new("Beacon", vec![chosen]);
    let pending = preview(&book, &req, &|_| false)
        .unwrap()
        .finish(&book, &req, |_| true, &|_| false)
        .unwrap();
    assert_eq!(pending.reviews.len(), 1);
    let id = pending.reviews[0].id.clone();
    let source = pending.evidence.iter().find(|e| e.cell == "F3").unwrap();
    assert_eq!(source.stored, SourceValue::Missing);
    assert_eq!(source.cache, Cache::Literal);
    let source_id = source.id.clone();
    let mut direct = preview(&book, &req, &|_| false).unwrap();
    direct.resolve(&id, Decision::Adopt, &|_| false).unwrap();
    let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
    let candidate_id = expected.features[0].options[1].id.clone();
    assert_eq!(expected.features[0].options[1].description, "Reviewed note");
    assert!(
        !expected
            .baselines
            .iter()
            .any(|b| b.target == candidate_id && b.column == Column::Description)
    );
    drop(book);
    fs::remove_file(src).unwrap();
    let bytes = Codec::default()
        .write(&Document::Table(Box::new(pending)), &|| false)
        .unwrap();
    let Document::Table(reopened) = Codec::default()
        .read(&bytes, Kind::OptionTable, &|| false)
        .unwrap()
    else {
        panic!()
    };
    let fields = review::source_fields(&reopened, &reopened.reviews[0]);
    assert!(!fields.iter().any(|f| f.target == candidate_id
        && f.column == Column::Description
        && f.evidence.contains(&source_id)));
    let (actual, _) = edit::Edit::Review(vec![review::Resolution {
        id,
        outcome: review::Outcome::Adopt,
        sources: vec![],
    }])
    .apply(reopened, &|| false)
    .unwrap();
    assert_eq!(actual.features, expected.features);
    assert!(
        !actual
            .baselines
            .iter()
            .any(|b| b.target == candidate_id && b.column == Column::Description)
    );
}

#[test]
fn extraction_offline_uncorrected_formula_or_error_never_automatically_claims_baseline() {
    for (label, cell) in [
        ("formula", r#"<c r="F3"><f>1+2</f></c>"#),
        ("error", r#"<c r="F3" t="e"><v>#VALUE!</v></c>"#),
    ] {
        let tmp = Temp::new();
        let src = tmp.path(label);
        let xml = row("Address|Bit|Name|Value|Option|Description")
            + &row("0x31|0|Beacon|1|On|First explanation")
            + &format!(r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c>{cell}</row>"#);
        fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
        let book = super::open(&src, Limits::default()).unwrap();
        let req = Request::new("Beacon", vec![input(&book)]);
        let pending = preview(&book, &req, &|_| false)
            .unwrap()
            .finish(&book, &req, |_| true, &|_| false)
            .unwrap();
        assert_eq!(
            pending.reviews.len(),
            2,
            "{label} has separate unresolved source issue"
        );
        let proposal = pending
            .reviews
            .iter()
            .find(|r| matches!(r.candidate, Some(Candidate::Option(_))))
            .unwrap();
        let id = proposal.id.clone();
        let mut direct = preview(&book, &req, &|_| false).unwrap();
        direct.resolve(&id, Decision::Adopt, &|_| false).unwrap();
        let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
        let candidate_id = expected.features[0].options[1].id.clone();
        assert_eq!(expected.reviews.len(), 1);
        assert!(
            !expected
                .baselines
                .iter()
                .any(|b| b.target == candidate_id && b.column == Column::Description)
        );
        let fields = review::source_fields(&pending, proposal);
        assert!(
            !fields.iter().any(|f| f.target == candidate_id
                && f.column == Column::Description
                && f.inferred.is_some()),
            "{label} not confirmed"
        );
        let (actual, _) = edit::Edit::Review(vec![review::Resolution {
            id,
            outcome: review::Outcome::Adopt,
            sources: vec![],
        }])
        .apply(Box::new(pending), &|| false)
        .unwrap();
        assert_eq!(actual.reviews.len(), 1);
        assert!(
            !actual
                .baselines
                .iter()
                .any(|b| b.target == candidate_id && b.column == Column::Description),
            "{label} never automatically claimed"
        );
    }
}

#[test]
fn extraction_offline_source_values_keep_their_types_without_guessing_a_role() {
    // Direct Preview owns role assignments, but a reopened v1 file must
    // corroborate a role from its own source evidence rather than guessing.
    for (cell, stored, witness) in [
        (
            r#"<c r="F3"><v>42</v></c>"#,
            SourceValue::Number("42".into()),
            true,
        ),
        (
            r#"<c r="F3" t="b"><v>1</v></c>"#,
            SourceValue::Boolean(true),
            true,
        ),
        (
            r#"<c r="F3"><f>1+2</f><v>3</v></c>"#,
            SourceValue::Number("3".into()),
            true,
        ),
        (
            r#"<c r="F3" t="str"><v></v></c>"#,
            SourceValue::Text("".into()),
            false,
        ),
    ] {
        let tmp = Temp::new();
        let src = tmp.path("typed-source.xlsx");
        let first = if witness {
            "0x31|0|Beacon|1|On|First explanation"
        } else {
            "0x31|0|Beacon|1|On"
        };
        let xml = row("Address|Bit|Name|Value|Option|Description")
            + &row(first)
            + &format!(r#"<row><c r="D3"><v>0</v></c><c t="str"><v>Off</v></c>{cell}</row>"#);
        fs::write(&src, x(&xml, "A2:A3 B2:B3 C2:C3 D2:D3 E2:E3")).unwrap();
        let book = super::open(&src, Limits::default()).unwrap();
        let req = Request::new("Beacon", vec![input(&book)]);
        let pending = preview(&book, &req, &|_| false)
            .unwrap()
            .finish(&book, &req, |_| true, &|_| false)
            .unwrap();
        let id = pending.reviews[0].id.clone();
        let mut direct = preview(&book, &req, &|_| false).unwrap();
        direct.resolve(&id, Decision::Adopt, &|_| false).unwrap();
        let expected = direct.finish(&book, &req, |_| true, &|_| false).unwrap();
        let candidate_id = expected.features[0].options[1].id.clone();
        assert!(expected.baselines.iter().any(|b| b.target == candidate_id
            && b.column == Column::Description
            && b.value == stored));
        drop(book);
        fs::remove_file(src).unwrap();
        let bytes = Codec::default()
            .write(&Document::Table(Box::new(pending)), &|| false)
            .unwrap();
        let Document::Table(reopened) = Codec::default()
            .read(&bytes, Kind::OptionTable, &|| false)
            .unwrap()
        else {
            panic!()
        };
        let fields = review::source_fields(&reopened, &reopened.reviews[0]);
        assert_eq!(
            fields.iter().any(|f| f.target == candidate_id
                && f.column == Column::Description
                && f.inferred.is_some()),
            witness
        );
        let (actual, _) = edit::Edit::Review(vec![review::Resolution {
            id,
            outcome: review::Outcome::Adopt,
            sources: vec![],
        }])
        .apply(reopened, &|| false)
        .unwrap();
        assert_eq!(expected.features, actual.features);
        assert_eq!(
            actual.baselines.iter().any(|b| b.target == candidate_id
                && b.column == Column::Description
                && b.value == stored),
            witness
        );
    }
}
