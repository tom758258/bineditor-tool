use bineditor_tool_option_table::*;
use serde_json::{Value, json};
use std::cell::Cell;
const ROUTES: &str = include_str!("../samples/routes.bopt.json");
const STAGE: &str = include_str!("../samples/stage.bopt-template.json");
fn load(s: &str, k: Kind) -> Result<Document> {
    Codec::default().read(s.as_bytes(), k, &|| false)
}
fn check_round(d: &Document, k: Kind) {
    let bytes = Codec::default().write(d, &|| false).unwrap();
    assert_eq!(&Codec::default().read(&bytes, k, &|| false).unwrap(), d);
}
#[test]
fn relative_columns() {
    let original = load(STAGE, Kind::ParseTemplate).unwrap();
    check_round(&original, Kind::ParseTemplate);
    let Document::Template(mut t) = original.clone() else {
        panic!()
    };
    assert_eq!(
        t.columns.iter().map(|a| a.offset).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4, 5, 6]
    );
    assert_eq!(t.columns[4].role, Role::Value);
    assert_eq!(t.columns[0].blank, Blank::CarryWithinBlock);
    t.columns[4].offset = 3;
    assert!(t.validate(&|| false).is_err());
    t.columns.remove(3);
    check_round(&Document::Template(t.clone()), Kind::ParseTemplate);
    assert_eq!(load(STAGE, Kind::ParseTemplate).unwrap(), original);
    t.columns[1].role = Role::Address;
    assert!(t.validate(&|| false).is_err());
    for key in ["file_start", "features", "sheet"] {
        let mut v: Value = serde_json::from_str(STAGE).unwrap();
        v[key] = json!("bad");
        assert!(matches!(
            load(&v.to_string(), Kind::ParseTemplate),
            Err(Error::Structure(..))
        ));
    }
}
#[test]
fn kinds_and_versions() {
    for (s, k, other) in [
        (ROUTES, Kind::OptionTable, Kind::ParseTemplate),
        (STAGE, Kind::ParseTemplate, Kind::OptionTable),
    ] {
        assert_eq!(load(s, other), Err(Error::WrongKind));
        let mut v: Value = serde_json::from_str(s).unwrap();
        assert_eq!(load(&v.to_string(), k.clone()), load(s, k.clone()));
        v.as_object_mut().unwrap().remove("format_version");
        assert_eq!(load(&v.to_string(), k.clone()), Err(Error::InvalidVersion));
        for version in [json!(0), json!(-1), json!("1"), json!(1.0)] {
            v["format_version"] = version;
            assert_eq!(load(&v.to_string(), k.clone()), Err(Error::InvalidVersion));
        }
        v["format_version"] = json!(2);
        assert_eq!(
            load(&v.to_string(), k.clone()),
            Err(Error::Unsupported(k, 2))
        );
    }
}
#[test]
fn malformed_input() {
    let k = Kind::OptionTable;
    let mut current = load(ROUTES, k.clone()).unwrap();
    let Document::Table(t) = &mut current else {
        panic!()
    };
    t.name = "unsaved".into();
    let snapshot = current.clone();
    for input in [
        &[0xff][..],
        &ROUTES.as_bytes()[..45],
        format!("{ROUTES}{{}}").as_bytes(),
    ] {
        assert!(matches!(
            Codec::default().read(input, k.clone(), &|| false),
            Err(Error::Syntax(..))
        ));
    }
    for s in [
        r#"{"name":"x","na\u006de":"y"}"#,
        r#"{"features":[{"id":"a","id":"b"}]}"#,
        r#"{"extra":{"code":"","code":"1"}}"#,
    ] {
        assert_eq!(load(s, k.clone()), Err(Error::DuplicateKey));
    }
    for s in [
        include_str!("../samples/invalid-table.json").to_string(),
        ROUTES.replace("pending", "accepted"),
        ROUTES.replace("target_bits", "unknown"),
        ROUTES.replace("\"width\"", "\"size\""),
    ] {
        assert!(matches!(load(&s, k.clone()), Err(Error::Structure(..))));
    }
    assert!(matches!(
        load(
            include_str!("../samples/invalid-template.json"),
            Kind::ParseTemplate
        ),
        Err(Error::Structure(..))
    ));
    let mut v: Value = serde_json::from_str(ROUTES).unwrap();
    v["features"][0].as_object_mut().unwrap().remove("width");
    assert!(matches!(
        load(&v.to_string(), k.clone()),
        Err(Error::Structure(..))
    ));
    for s in [
        ROUTES.replace("\"south\"", "\"north\""),
        ROUTES.replace("\"target\": \"arc\"", "\"target\": \"north\""),
        ROUTES.replace("\"0x8C3D\"", "\"0x8c3d\""),
    ] {
        assert!(matches!(load(&s, k.clone()), Err(Error::Invalid(_))));
    }
    assert_eq!(current, snapshot);
}
#[test]
fn budget_and_cancel() {
    let doc = Document::Table(Box::new(Table::new("A")));
    let input = Codec::default().write(&doc, &|| false).unwrap();
    // Root, three scalars and nine empty arrays. Longest key is format_version.
    let exact = Codec {
        bytes: input.len(),
        nodes: 13,
        depth: 2,
        string_bytes: 14,
    };
    for codec in [
        exact,
        Codec {
            bytes: input.len() + 1,
            nodes: 14,
            depth: 3,
            string_bytes: 15,
        },
    ] {
        assert_eq!(
            codec.read(&input, Kind::OptionTable, &|| false).unwrap(),
            doc
        );
        assert_eq!(codec.write(&doc, &|| false).unwrap(), input);
    }
    for codec in [
        Codec {
            bytes: input.len() - 1,
            ..exact
        },
        Codec { depth: 1, ..exact },
        Codec { nodes: 12, ..exact },
        Codec {
            string_bytes: 13,
            ..exact
        },
    ] {
        assert!(matches!(
            codec.read(&input, Kind::OptionTable, &|| false),
            Err(Error::Limit(_))
        ));
        assert!(matches!(codec.write(&doc, &|| false), Err(Error::Limit(_))));
    }
    let ticks = Cell::new(0);
    let cancel = || {
        ticks.set(ticks.get() + 1);
        ticks.get() > 5
    };
    assert_eq!(
        exact.read(&input, Kind::OptionTable, &cancel),
        Err(Error::Cancelled)
    );
    ticks.set(0);
    assert_eq!(exact.write(&doc, &cancel), Err(Error::Cancelled));
    assert_eq!(exact.write(&doc, &|| false).unwrap(), input);
}

// The mock format differs only at the two indicated leaves. All other
// members use the same strict model. No legacy entry point ships in the crate.
fn preview(old: &Value, k: Kind, cancel: &dyn Fn() -> bool) -> Result<(Document, String)> {
    if old["format_version"] != 0 {
        return Err(Error::InvalidVersion);
    }
    let mut v = old.clone();
    let diff = match k {
        Kind::OptionTable => {
            let o = v
                .pointer_mut("/features/0/options/0")
                .and_then(Value::as_object_mut)
                .ok_or(Error::Invalid("option"))?;
            if o.contains_key("rule") {
                return Err(Error::Invalid("rule"));
            }
            let b = o.remove("exact_bits").ok_or(Error::Invalid("exact_bits"))?;
            if !b
                .as_str()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|x| matches!(x, b'0' | b'1')))
            {
                return Err(Error::Invalid("exact_bits"));
            }
            o.insert("rule".into(), json!({"kind":"exact","raw":b,"bits":b}));
            "exact_bits → rule"
        }
        Kind::ParseTemplate => {
            let cols = v["columns"]
                .as_array_mut()
                .ok_or(Error::Invalid("columns"))?;
            for c in cols {
                let c = c.as_object_mut().ok_or(Error::Invalid("column"))?;
                if c.contains_key("offset") {
                    return Err(Error::Invalid("offset"));
                }
                let n = c
                    .remove("position")
                    .and_then(|x| x.as_u64())
                    .and_then(|x| x.checked_sub(1))
                    .ok_or(Error::Invalid("position"))?;
                c.insert("offset".into(), json!(n));
            }
            "position → offset"
        }
    };
    v["format_version"] = json!(1);
    let d = Codec::default().read(v.to_string().as_bytes(), k, cancel)?;
    let counts = match &d {
        Document::Table(t) => format!(
            "{}/{}/{}",
            t.features.len(),
            t.features.iter().map(|f| f.options.len()).sum::<usize>(),
            t.reviews
                .iter()
                .filter(|r| r.status == Status::Pending)
                .count()
        ),
        Document::Template(t) => format!("{} columns", t.columns.len()),
    };
    Ok((d, format!("0 → 1, {diff}, {counts}")))
}
fn old_examples() -> [Value; 2] {
    let mut old: Value = serde_json::from_str(ROUTES).unwrap();
    old["format_version"] = json!(0);
    let o = &mut old["features"][0]["options"][0];
    o.as_object_mut().unwrap().remove("rule");
    o["exact_bits"] = json!("1");
    let mut p: Value = serde_json::from_str(STAGE).unwrap();
    p["format_version"] = json!(0);
    for (i, c) in p["columns"].as_array_mut().unwrap().iter_mut().enumerate() {
        c.as_object_mut().unwrap().remove("offset");
        c["position"] = json!(i + 1);
    }
    [old, p]
}
#[test]
fn conversion_preview() {
    let [mut old, mut p] = old_examples();
    for (v, k) in [(&old, Kind::OptionTable), (&p, Kind::ParseTemplate)] {
        let before = v.to_string();
        assert_eq!(load(&before, k.clone()), Err(Error::InvalidVersion));
        assert_eq!(preview(v, k.clone(), &|| true), Err(Error::Cancelled));
        let (d, summary) = preview(v, k.clone(), &|| false).unwrap();
        assert_eq!(before, v.to_string());
        check_round(&d, k);
        match &d {
            Document::Table(_) => {
                assert_eq!(summary, "0 → 1, exact_bits → rule, 1/1/1");
                assert_eq!(d, load(ROUTES, Kind::OptionTable).unwrap())
            }
            Document::Template(t) => {
                assert_eq!(t.columns[4].offset, 4);
                assert_eq!(d, load(STAGE, Kind::ParseTemplate).unwrap())
            }
        }
    }
    old["features"][0]["options"][0]["exact_bits"] = json!(1);
    assert!(preview(&old, Kind::OptionTable, &|| false).is_err());
    p["columns"][4].as_object_mut().unwrap().remove("position");
    assert!(preview(&p, Kind::ParseTemplate, &|| false).is_err());
}

mod support;
#[test]
fn conversion_copy() {
    use bineditor_tool_core::safe_output::{FileVersion, Progress, Reservations, Session, Stage};
    use bineditor_tool_option_table::storage::{Binding, Status};
    use std::fs;
    let mut s = Session::default();
    let r = Reservations::default();
    for (kind, old) in [Kind::OptionTable, Kind::ParseTemplate]
        .into_iter()
        .zip(old_examples())
    {
        let tmp = support::Temp::new();
        let src = tmp.path("old");
        let to = tmp.path("new");
        fs::write(&src, old.to_string()).unwrap();
        let (bytes, v) = FileVersion::read(&src, Codec::default().bytes, &|| false).unwrap();
        let (doc, _) = preview(
            &serde_json::from_slice(&bytes).unwrap(),
            kind.clone(),
            &|| false,
        )
        .unwrap();
        let mut b = Binding::new(kind.clone());
        assert!(b.copy_preview(&doc, 1, &v, &src, &r).is_err());
        let out = b
            .copy_preview(&doc, 1, &v, &to, &r)
            .unwrap()
            .run(
                &mut s,
                &mut support::Watch(|p: Progress| {
                    if p.stage == Stage::Ready {
                        fs::write(&to, b"other").unwrap()
                    }
                }),
            )
            .unwrap();
        assert!(matches!(out.status, Status::NotSaved));
        assert_eq!(fs::read(&to).unwrap(), b"other");
        assert!(b.copy_preview(&doc, 1, &v, &to, &r).is_err());
        fs::remove_file(&to).unwrap();
        let out = b
            .copy_preview(&doc, 1, &v, &to, &r)
            .unwrap()
            .run(&mut s, &mut ())
            .unwrap();
        assert!(matches!(out.status, Status::Saved));
        assert_eq!(Binding::open(&to, kind, 1, &|| false).unwrap().0, doc);
        assert_eq!(fs::read(&src).unwrap(), bytes);
        let stale = tmp.path("stale");
        let out = b
            .copy_preview(&doc, 2, &v, &stale, &r)
            .unwrap()
            .run(
                &mut s,
                &mut support::Watch(|p: Progress| {
                    if p.stage == Stage::Ready {
                        fs::write(&src, b"changed").unwrap()
                    }
                }),
            )
            .unwrap();
        assert!(matches!(out.status, Status::NotSaved) && !stale.exists());
        assert_eq!(b.saved().unwrap().0.path(), to);
    }
}
