mod common;
use Scope::*;
use Target::*;
use bineditor_tool_core::{output::*, *};
use common::{Temp, hex_record as row};

const END: &str = ":00000001FF\n";
fn plan(doc: &Document, scope: Scope, target: Target) -> Plan {
    doc.output_request(scope, target)
        .unwrap()
        .plan(&mut |_| false)
        .unwrap()
}
fn check(doc: &Document, p: Plan, expected: &[u8]) {
    let mut out = Vec::new();
    let receipt = doc
        .accept_output(p)
        .unwrap()
        .generate(&mut out, &mut |_| false)
        .unwrap();
    assert_eq!(receipt.origin, p.preview().origin);
    assert_eq!(receipt.status.done, expected.len() as u64);
    assert_eq!(out, expected);
    doc.accept_output(p)
        .unwrap()
        .verify(&mut &expected[..], &mut |_| false)
        .unwrap();
}
#[test]
fn output_selection_trims_only_outer_holes_and_distinguishes_explicit_ff() {
    let temp = Temp::new();
    let data = row(0x1000, 0, &[16])
        + &row(0x1002, 0, &[255])
        + &row(0x1004, 0, &[187])
        + &row(0x1006, 0, &[96])
        + END;
    let doc = Document::open(temp.write("a.hex", data), OpenOptions::default()).unwrap();
    let selection = Selection(ByteRange::new(0x1001, 0x1006).unwrap());
    let p = plan(&doc, selection, Binary(Some(0)));
    assert_eq!(
        p.preview().effective,
        Some(ByteRange::new(0x1002, 0x1005).unwrap())
    );
    assert_eq!(p.preview().filled, 1);
    check(&doc, p, &[255, 0, 187]);
    let p = plan(&doc, selection, IntelHex(Some(0)));
    assert_eq!(p.preview().effect, Effect::Export);
    check(
        &doc,
        p,
        (row(0, 0, &[255]) + &row(2, 0, &[187]) + END).as_bytes(),
    );
    let wrong = row(0, 0, &[255]) + &row(1, 0, &[187]) + END;
    assert!(matches!(
        doc.accept_output(p)
            .unwrap()
            .verify(&mut wrong.as_bytes(), &mut |_| false)
            .unwrap_err()
            .problem,
        Problem::Mismatch { position: 2 }
    ));
}
#[test]
fn output_relocation_splits_at_target_bank_and_keeps_ordered_execution_records() {
    let temp = Temp::new();
    let a = ":0400000312345678E5\n";
    let b = ":0400000589ABCDEF07\n";
    let data = format!("{a}:040000001122334452\n{b}{a}{END}");
    let d = Document::open(temp.write("a.hex", data), OpenOptions::default()).unwrap();
    let p = plan(&d, Whole, IntelHex(Some(65534)));
    assert!(p.preview().confirm_unchanged_starts);
    let rows = ":02FFFE001122CE\n:020000040001F9\n:02000000334487\n";
    check(&d, p, format!("{rows}{a}{b}{a}{END}").as_bytes());
    let wrong = format!("{rows}{b}{a}{a}{END}");
    assert!(
        d.accept_output(p)
            .unwrap()
            .verify(&mut wrong.as_bytes(), &mut |_| false)
            .is_err()
    );
    check(
        &d,
        plan(&d, Selection(d.bounds()), IntelHex(Some(65534))),
        format!("{rows}{END}").as_bytes(),
    );
    assert!(
        d.output_request(Whole, IntelHex(Some(0xffff_fffd)))
            .unwrap()
            .plan(&mut |_| false)
            .is_err()
    );
}
#[test]
fn output_validates_semantics_and_exhaustion_independently_of_line_breaks() {
    for n in [16, 17] {
        let data: Vec<u8> = (0..n).collect();
        let d = Document::new_bin(n.into(), &data).unwrap();
        let p = plan(&d, Whole, IntelHex(None));
        let other = if n == 16 {
            row(0, 0, &data[..5]) + &row(5, 0, &data[5..10]) + END
        } else {
            row(0, 0, &data[..8]) + &row(8, 0, &data[8..]) + END
        };
        assert_eq!(p.preview().length, other.len() as u64);
        let result = d
            .accept_output(p)
            .unwrap()
            .verify(&mut other.as_bytes(), &mut |_| false);
        if n == 16 {
            assert!(matches!(
                result.unwrap_err().problem,
                Problem::Mismatch { position: 10 }
            ))
        } else {
            result.unwrap();
        }
    }
}
#[test]
fn output_preview_and_receipt_release_storage_and_do_not_authorize_other_revisions() {
    let mut d = Document::new_bin(2, &[1]).unwrap();
    let mut h = History::default();
    let p = plan(&d, Whole, Binary(None));
    assert!(d.copy_reader().unwrap().accept_output(p).is_err());
    assert!(
        Document::new_bin(2, &[1])
            .unwrap()
            .accept_output(p)
            .is_err()
    );
    let mut out = Vec::new();
    let err = d
        .accept_output(p)
        .unwrap()
        .generate(&mut out, &mut |s| s.done == s.total)
        .unwrap_err();
    assert_eq!(out, [1, 1]);
    h.overwrite(&mut d, p.preview().origin.id, 0, 0, 2, 1)
        .unwrap();
    check(&d, plan(&d, Whole, Binary(None)), &[2, 1]);
    h.undo(&mut d, err.origin.id, 1).unwrap();
    assert!(d.accept_output(p).is_err());
    check(&d, plan(&d, Whole, Binary(None)), &[1, 1]);
}

#[test]
fn output_write_zero_after_short_write_and_tail_corruption() {
    let d = Document::new_bin(3, &[1, 2, 3]).unwrap();
    let p = plan(&d, Whole, Binary(None));
    let mut prefix = [0; 2];
    let failure = d
        .accept_output(p)
        .unwrap()
        .generate(&mut &mut prefix[..], &mut |_| false)
        .unwrap_err();
    assert_eq!(prefix, [1, 2]);
    assert_eq!(failure.status.done, 2);
    assert!(
        matches!(failure.problem,Problem::Core(Error::Io{source,..}) if source.kind()==std::io::ErrorKind::WriteZero)
    );
    for bad in [&[1, 2][..], &[1, 2, 0], &[1, 2, 3, 4]] {
        assert!(
            d.accept_output(p)
                .unwrap()
                .verify(&mut &bad[..], &mut |_| false)
                .is_err()
        );
    }
    check(&d, p, &[1, 2, 3]);
}
