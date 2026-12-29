mod common;
use bineditor_tool_core::{
    output::{Scope, Target},
    safe_output::{self as safe, Adoption, Intent, State},
    *,
};
use common::{Temp, hex_record};
use sha2::{Digest, Sha256};
use std::fs;
struct Yes;
impl safe::Observer for Yes {
    fn confirm(&mut self, _: safe::Question) -> bool {
        true
    }
}
const BIN: Target = Target::Binary(None);
const HEX: Target = Target::IntelHex(None);
fn save(d: &mut Document, h: &mut History, intent: Intent, target: Target) -> safe::SaveResult {
    let scope = if matches!(intent, Intent::Export(_)) {
        Scope::Selection(d.bounds())
    } else {
        Scope::Whole
    };
    let plan = d
        .output_request(scope, target)
        .unwrap()
        .plan(&mut |_| false)
        .unwrap();
    let result = safe::Session::default().save(
        d,
        h,
        safe::Request::new(
            plan,
            intent,
            safe::Options {
                verify: true,
                backup: false,
            },
        ),
        &Default::default(),
        &mut Yes,
    );
    eprintln!(
        "disk={:?} id={} version={} dirty={} bytes={} steps={}",
        result.disk.state,
        d.id(),
        d.version(),
        d.modified(),
        h.summary(d.id()).bytes,
        h.summary(d.id()).steps
    );
    if matches!(
        result.disk.state,
        State::Success | State::SuccessWithWarning
    ) && scope == Scope::Whole
    {
        assert!(matches!(result.document, Adoption::Installed));
        let s = d.source_opt().unwrap();
        assert!(!d.modified());
        assert_eq!(s.path(), result.disk.destination);
        assert_eq!(
            s.fingerprint(),
            Some(Sha256::digest(fs::read(s.path()).unwrap()).into())
        );
    }
    result
}
fn edit(h: &mut History, d: &mut Document, a: u64, v: u8) {
    h.apply_pattern(d, d.id(), d.version(), a, &[v], 1, EditMode::Overwrite)
        .unwrap();
}
fn step(h: &mut History, d: &mut Document, redo: bool, dirty: bool) {
    if redo {
        h.redo(d, d.id(), d.version())
    } else {
        h.undo(d, d.id(), d.version())
    }
    .unwrap();
    assert_eq!(d.modified(), dirty);
}
#[test]
fn baseline_moves_between_two_live_stacks() {
    let t = Temp::new();
    let p = t.write("baseline.bin", [0x10, 0x20]);
    let mut d = Document::open(&p, Default::default()).unwrap();
    let mut other = Document::new_bin(1, &[7]).unwrap();
    let mut h = History::default();
    edit(&mut h, &mut other, 0, 8);
    step(&mut h, &mut other, false, true);
    edit(&mut h, &mut d, 0, 0x11);
    edit(&mut h, &mut d, 1, 0x21);
    step(&mut h, &mut d, false, true);
    let id = d.id();
    let old = d
        .edit_snapshot()
        .unwrap()
        .prepare_pattern(
            id,
            d.version(),
            0,
            &[9],
            1,
            EditMode::Overwrite,
            &mut NoControl,
        )
        .unwrap();
    let plan = d
        .output_request(Scope::Whole, BIN)
        .unwrap()
        .plan(&mut |_| false)
        .unwrap();
    let before = h.summary(id);
    assert_eq!((before.undo, before.redo), (1, 1));
    assert_eq!(
        save(&mut d, &mut h, Intent::Save, BIN).disk.state,
        State::Success
    );
    assert_eq!(fs::read(p).unwrap(), [0x11, 0x20]);
    assert_eq!(d.id(), id);
    assert_eq!(h.summary(id), before);
    assert!(d.accept_output(plan).is_err());
    assert!(matches!(
        h.commit_prepared(&mut d, old),
        Err(Error::StaleEdit)
    ));
    for (i, (bytes, marks)) in [
        ([17, 32], [false, false]),
        ([16, 32], [true, false]),
        ([17, 32], [false, false]),
        ([17, 33], [false, true]),
    ]
    .into_iter()
    .enumerate()
    {
        if i > 0 {
            step(&mut h, &mut d, i != 1, i != 2)
        }
        assert_eq!([0, 1].map(|a| d.editable_byte(a).unwrap()), bytes);
        assert_eq!([0, 1].map(|a| d.modified_at(a)), marks);
        eprintln!("{bytes:x?} {marks:?}");
    }
    step(&mut h, &mut other, true, true);
    assert_eq!(other.editable_byte(0), Some(8));
    for i in 0..201 {
        edit(&mut h, &mut d, 1, (i % 2) as u8)
    }
    assert_eq!(h.summary(id).steps, 200);
    edit(&mut h, &mut d, 1, 32);
    assert!(!d.modified());
    let v = d.version();
    h.apply_resize(
        &mut d,
        id,
        v,
        EditRequest::Expand {
            target: 4,
            fill: 42,
        },
    )
    .unwrap();
    let q = t.path("grown.bin");
    assert!(matches!(
        save(&mut d, &mut h, Intent::SaveAs(q.clone()), BIN).document,
        Adoption::Installed
    ));
    assert_eq!(fs::read(q).unwrap(), [17, 32, 42, 42]);
    step(&mut h, &mut d, false, true);
    step(&mut h, &mut d, true, false);
}
#[test]
fn baseline_empty_export_and_conversion() {
    let t = Temp::new();
    let mut h = History::default();
    assert!(Document::new_bin(0, &[1]).is_err());
    let mut d = Document::new_bin(1, &[1]).unwrap();
    let id = d.id();
    h.apply_resize(&mut d, id, 0, EditRequest::Crop { target: 0 })
        .unwrap();
    let p = t.path("empty.bin");
    assert_eq!(
        save(&mut d, &mut h, Intent::SaveAs(p.clone()), BIN)
            .disk
            .state,
        State::Success
    );
    assert!(fs::read(p).unwrap().is_empty());
    step(&mut h, &mut d, false, true);
    step(&mut h, &mut d, true, false);
    let mut d = Document::new_bin(2, &[4]).unwrap();
    let id = d.id();
    edit(&mut h, &mut d, 0, 5);
    let before = h.summary(id);
    let p = t.path("export.bin");
    assert!(matches!(
        save(&mut d, &mut h, Intent::Export(p.clone()), BIN).document,
        Adoption::Unchanged
    ));
    assert_eq!(fs::read(p).unwrap(), [5, 4]);
    assert!(d.modified() && d.source_opt().is_none());
    assert_eq!(h.summary(id), before);
    let p = t.path("converted.bin");
    assert_eq!(
        save(
            &mut d,
            &mut h,
            Intent::SaveAs(p.clone()),
            Target::IntelHex(Some(10))
        )
        .disk
        .state,
        State::Success
    );
    assert_ne!(d.id(), id);
    assert_eq!(d.format(), Format::IntelHex);
    assert_eq!(d.editable_byte(10), Some(5));
    assert_eq!(h.summary(id).undo, 0);
    let id = d.id();
    edit(&mut h, &mut d, 10, 9);
    assert_eq!(
        save(
            &mut d,
            &mut h,
            Intent::SaveAs(t.path("moved.hex")),
            Target::IntelHex(Some(20))
        )
        .disk
        .state,
        State::Success
    );
    assert_ne!(d.id(), id);
    assert_eq!(d.editable_byte(20), Some(9));
}
#[test]
fn baseline_sparse_holes_anchor_and_raw_records() {
    let t = Temp::new();
    for i in 0..4 {
        let raw = hex_record(0x1000, 0, &[0xaa])
            + &hex_record(0x1003, 0, &[0xbb])
            + &hex_record(0, 3, &[1, 2, 3, 4])
            + &hex_record(0, 5, &[5, 6, 7, 8])
            + ":00000001FF\n";
        let p = t.write("in.hex", raw.replace('\n', "\r\n"));
        let mut d = Document::open(&p, Default::default()).unwrap();
        let mut h = History::default();
        let id = d.id();
        if i == 3 {
            let q = t.path("filled.bin");
            assert_eq!(
                save(&mut d, &mut h, Intent::SaveAs(q.clone()), BIN)
                    .disk
                    .state,
                State::Success
            );
            assert_ne!(id, d.id());
            assert_eq!(fs::read(q).unwrap(), [0xaa, 255, 255, 0xbb]);
            continue;
        }
        if i < 2 {
            h.apply_resize(
                &mut d,
                id,
                0,
                EditRequest::Delete(
                    ByteRange::new(0x1000, if i == 0 { 0x1001 } else { 0x1004 }).unwrap(),
                ),
            )
            .unwrap();
        } else {
            edit(&mut h, &mut d, 0x1001, 255)
        }
        let q = t.path(&format!("saved{i}.bin"));
        let target = if i == 2 {
            Target::IntelHex(Some(0x1000))
        } else {
            HEX
        };
        assert_eq!(
            save(&mut d, &mut h, Intent::SaveAs(q.clone()), target)
                .disk
                .state,
            State::Success
        );
        assert_eq!(id, d.id());
        assert_eq!(d.start_addresses().unwrap().records().len(), 2);
        assert_eq!(
            save(&mut d, &mut h, Intent::Save, HEX).disk.state,
            State::Unchanged
        );
        let opened = Document::open(
            &q,
            OpenOptions {
                format: FormatChoice::Explicit(Format::IntelHex),
                read_only: false,
            },
        )
        .unwrap();
        assert_eq!(
            opened
                .start_addresses()
                .unwrap()
                .records()
                .iter()
                .map(|r| r.address)
                .collect::<Vec<_>>(),
            [
                StartAddress::Segment {
                    cs: 0x102,
                    ip: 0x304
                },
                StartAddress::Linear(0x05060708)
            ]
        );
        step(&mut h, &mut d, false, true);
        assert_eq!(
            [0, 1, 2, 3].map(|n| d.editable_byte(0x1000 + n)),
            [Some(170), None, None, Some(187)]
        );
        if i == 2 {
            assert!(d.modified_at(0x1001))
        }
        step(&mut h, &mut d, true, false);
        match i {
            0 => {
                assert_eq!(d.bounds(), ByteRange::new(0x1002, 0x1003).unwrap());
                assert_eq!(d.editable_byte(0x1002), Some(187))
            }
            1 => {
                assert_eq!(d.append_address(), 0x1000);
                assert_eq!(opened.append_address(), 0);
                let v = d.version();
                h.apply_pattern(&mut d, id, v, 0x1000, &[9], 1, EditMode::Insert)
                    .unwrap();
                assert_eq!(d.editable_byte(0x1000), Some(9))
            }
            _ => {
                assert_eq!(d.editable_byte(0x1001), Some(255));
                assert!(!d.modified_at(0x1001))
            }
        }
    }
}
#[test]
fn baseline_external_raw_bytes_and_interrupted_typing() {
    let t = Temp::new();
    for delay in [999, 1000, 1001] {
        for action in ["none", "cancel", "refused", "save"] {
            let p = t.write("typing.bin", [0, 0, 0]);
            let mut d = Document::open(&p, Default::default()).unwrap();
            let mut h = History::default();
            let id = d.id();
            h.overwrite(&mut d, id, 0, 0, 1, 0).unwrap();
            if action != "none" {
                let plan = d
                    .output_request(Scope::Whole, BIN)
                    .unwrap()
                    .plan(&mut |_| false)
                    .unwrap();
                let req = safe::Request::new(
                    plan,
                    if action == "refused" {
                        Intent::SaveAs(p.clone())
                    } else {
                        Intent::Save
                    },
                    Default::default(),
                );
                if action == "cancel" {
                    assert!(req.cancellation().cancel())
                }
                let r = safe::Session::default().save(
                    &mut d,
                    &mut h,
                    req,
                    &Default::default(),
                    &mut (),
                );
                match action {
                    "cancel" => assert!(r.disk.cancelled),
                    "refused" => assert!(matches!(r.disk.problem, Some(safe::Problem::UseSave))),
                    _ => assert!(matches!(r.document, Adoption::Installed)),
                }
                assert_eq!(fs::read(p).unwrap()[0], u8::from(action == "save"));
            }
            let v = d.version();
            h.overwrite(&mut d, id, v, 1, 2, delay).unwrap();
            assert_eq!(
                h.summary(id).undo,
                if action == "none" && delay <= 1000 {
                    1
                } else {
                    2
                }
            );
            eprintln!("typing {delay} {action} steps={}", h.summary(id).steps);
        }
    }
    for (name, target, initial, changed) in [
        ("raw.bin", BIN, &b"abc"[..], &b"aba"[..]),
        (
            "raw.hex",
            HEX,
            &b":00000001FF\r\n"[..],
            &b":00000001FF\n"[..],
        ),
    ] {
        let p = t.write(name, initial);
        let mut d = Document::open(&p, Default::default()).unwrap();
        let info = d.source_opt().unwrap();
        fs::write(&p, changed).unwrap();
        fs::File::options()
            .write(true)
            .open(&p)
            .unwrap()
            .set_modified(info.modified())
            .unwrap();
        let quick = SourceInfo::probe(&p).unwrap().same_snapshot(info);
        let plan = d
            .output_request(Scope::Whole, target)
            .unwrap()
            .plan(&mut |_| false)
            .unwrap();
        let r = safe::Session::default().save(
            &mut d,
            &mut History::default(),
            safe::Request::new(plan, Intent::Save, Default::default()),
            &Default::default(),
            &mut (),
        );
        eprintln!("{name} quick same={quick} formal={:?}", r.disk.problem);
        assert!(matches!(
            r.disk.problem,
            Some(safe::Problem::Declined(safe::Reason::External))
        ));
        assert_eq!(fs::read(p).unwrap(), changed);
    }
}
#[test]
fn baseline_capacity_boundary() {
    let t = Temp::new();
    for (lo, len) in [(0xfff, EDIT_LIMIT), (0x1000, EDIT_LIMIT + 1)] {
        let p = t.write(
            "gap.hex",
            hex_record(0x1000, 0, &[41])
                + &hex_record(0, 4, &[0x10, 0])
                + &hex_record(lo, 0, &[42])
                + ":00000001FF\n",
        );
        let d = Document::open(p, Default::default()).unwrap();
        let plan = d
            .output_request(Scope::Whole, BIN)
            .unwrap()
            .plan(&mut |_| false)
            .unwrap();
        assert_eq!(plan.preview().length, len);
        assert_eq!(
            plan.preview().effect,
            output::Effect::Rebuild {
                read_only: len > EDIT_LIMIT
            }
        );
        eprintln!("span={len} {:?}", plan.preview().effect);
    }
}
