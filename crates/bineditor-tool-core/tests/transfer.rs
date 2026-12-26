mod common;
use bineditor_tool_core::*;
use common::Temp;

const A: &[u8] = b":01100000AA45\n:01100300BB31\n:00000001FF\n";

fn cells(doc: &Document, start: u64, n: u64) -> Vec<Option<u8>> {
    (start..start + n).map(|a| doc.editable_byte(a)).collect()
}

#[test]
fn transfer_preserves_calibration_and_bad_checksum_preserves_redo() {
    let tmp = Temp::new();
    let path = tmp.write("A.hex", A);
    let mut original = [0; 40];
    original[32..36].copy_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    let bin = tmp.write("B.bin", original);
    let mut doc = Document::open(&bin, OpenOptions::default()).unwrap();
    let mut h = History::default();
    let id = doc.id();
    let source = TransferSource::open(&path, FormatChoice::Auto, &mut NoControl).unwrap();
    let sel = Some(ByteRange::inclusive(32, 33).unwrap());
    let plan = doc
        .edit_snapshot()
        .unwrap()
        .plan_transfer(&source, 32, EditMode::Overwrite, None, sel, &mut NoControl)
        .unwrap();
    let p = plan.preview();
    assert_eq!((p.written, p.filled, p.changed, p.outside), (2, 0, 2, 1));
    let edit = plan.confirm(0, true, &mut NoControl).unwrap();
    h.commit_prepared(&mut doc, edit).unwrap();
    let expected = [0xaa, 0x22, 0x33, 0xbb].map(Some);
    assert_eq!(cells(&doc, 32, 4), expected);
    assert_eq!(h.summary(id).undo, 1);
    assert_eq!(std::fs::read(&bin).unwrap(), original);
    assert_eq!(std::fs::read(&path).unwrap(), A);
    let v = doc.version();
    h.undo(&mut doc, id, v).unwrap();
    assert!(!doc.modified());
    let before = h.summary(id);
    tmp.write("A.hex", b":01100000AA45\n:01100300BB30\n:00000001FF\n");
    assert!(matches!(
        TransferSource::open(&path, FormatChoice::Auto, &mut NoControl),
        Err(Error::Hex { line: 2, .. })
    ));
    assert_eq!(h.summary(id), before);
    let v = doc.version();
    h.redo(&mut doc, id, v).unwrap();
    assert_eq!(cells(&doc, 32, 4), expected);
}

fn plan(
    d: &Document,
    s: &TransferSource,
    start: u64,
    mode: EditMode,
    fill: Option<u8>,
) -> Result<TransferPlan, Error> {
    let selection = d
        .first_address()
        .map(|a| ByteRange::from_len(a, 1).unwrap());
    d.edit_snapshot()?
        .plan_transfer(s, start, mode, fill, selection, &mut NoControl)
}
fn apply(h: &mut History, d: &mut Document, p: TransferPlan) -> EditResult {
    let charge = p.preview().history_bytes;
    let n = p.evictions(h).unwrap();
    let result = h
        .commit_prepared(d, p.confirm(n, true, &mut NoControl).unwrap())
        .unwrap();
    if h.summary(d.id()).steps == 1 && result.changed {
        assert_eq!(h.summary(d.id()).bytes, charge);
    }
    result
}
fn replay(h: &mut History, d: &mut Document, redo: bool) {
    let (id, v) = (d.id(), d.version());
    if redo {
        h.redo(d, id, v)
    } else {
        h.undo(d, id, v)
    }
    .unwrap();
    assert_eq!(d.version(), v + 1);
}
fn file(tmp: &Temp, name: &str, bytes: &[u8]) -> TransferSource {
    TransferSource::open(tmp.write(name, bytes), FormatChoice::Auto, &mut NoControl).unwrap()
}

#[test]
fn transfer_all_pairs_gaps_explicit_ff_tail_and_no_change() {
    let tmp = Temp::new();
    let a = file(&tmp, "A.HeX", A);
    let af = file(
        &tmp,
        "AF.hex",
        b":02100000AAFF45\n:01100300BB31\n:00000001FF\n",
    );
    let bin = file(&tmp, "P.Bin", &[0, 0x35, 0x46, 0xf7]);
    let paste = TransferSource::paste(" 00\t3546\r\nf7 ", &mut NoControl).unwrap();
    for (path, start) in [
        (
            tmp.write(
                "G.hex",
                b":020020001122AB\n:010023004498\n:0400000500002000D7\n:00000001FF\n",
            ),
            32,
        ),
        (tmp.write("B.bin", [0x11, 0x22, 0x33, 0x44]), 0),
    ] {
        for src in [&a, &af, &bin, &paste] {
            for (mode, fill) in [
                (EditMode::Overwrite, None),
                (EditMode::Overwrite, Some(0xff)),
                (EditMode::Overwrite, Some(0)),
                (EditMode::Insert, None),
                (EditMode::Insert, Some(0)),
            ] {
                let mut d = Document::open(&path, OpenOptions::default()).unwrap();
                let mut h = History::default();
                let old = cells(&d, start, 4);
                let starts = d.start_addresses().map(|x| x.records().to_vec());
                let mut result = if src.format() == Format::IntelHex {
                    let gap = if mode == EditMode::Insert {
                        Some(fill.unwrap_or(255))
                    } else {
                        fill
                    };
                    vec![
                        Some(0xaa),
                        if src.defined() == 3 {
                            Some(255)
                        } else {
                            gap.or(old[1])
                        },
                        gap.or(old[2]),
                        Some(0xbb),
                    ]
                } else {
                    [0, 0x35, 0x46, 0xf7].map(Some).to_vec()
                };
                if mode == EditMode::Insert {
                    result.extend(&old);
                }
                let p = plan(&d, src, start, mode, fill).unwrap();
                let k = if mode == EditMode::Overwrite && fill.is_none() {
                    src.defined()
                } else {
                    4
                };
                assert_eq!(
                    (p.preview().written, p.preview().filled),
                    (k, k - src.defined())
                );
                let defined = result.iter().flatten().count() as u64;
                assert_eq!(p.preview().new_defined, defined);
                apply(&mut h, &mut d, p);
                let n = result.len() as u64;
                assert_eq!(cells(&d, start, n), result);
                assert_eq!(d.defined_bytes(), defined);
                assert_eq!(d.start_addresses().map(|x| x.records()), starts.as_deref());
                replay(&mut h, &mut d, false);
                assert_eq!(cells(&d, start, 4), old);
                assert!(!d.modified());
                replay(&mut h, &mut d, true);
                assert_eq!(cells(&d, start, n), result);
                if mode == EditMode::Overwrite {
                    let p = plan(&d, src, start, mode, fill).unwrap();
                    assert_eq!(p.preview().changed, 0);
                    assert!(!apply(&mut h, &mut d, p).changed);
                    assert_eq!(d.version(), 3);
                }
            }
        }
    }
}

#[test]
fn transfer_sparse_full_address_space_and_relocation() {
    let tmp = Temp::new();
    let w = file(
        &tmp,
        "wide.hex",
        b":01000000AA55\n:02000004FFFFFC\n:01FFFF00BB46\n:00000001FF\n",
    );
    let mut d = Document::open(
        tmp.write(
            "dest.hex",
            b":020000001122CB\n:02000004FFFFFC\n:01FFFF0044BD\n:00000001FF\n",
        ),
        OpenOptions::default(),
    )
    .unwrap();
    let mut h = History::default();
    let p = plan(&d, &w, 0, EditMode::Overwrite, None).unwrap();
    assert_eq!((p.preview().range.len(), p.preview().written), (1 << 32, 2));
    assert!(p.preview().history_bytes < 1024);
    apply(&mut h, &mut d, p);
    assert_eq!(cells(&d, 0, 3), [Some(170), Some(34), None]);
    assert_eq!(d.editable_byte(0xffffffff), Some(187));
    assert_eq!(d.defined_bytes(), 3);
    assert!(plan(&d, &w, 0, EditMode::Overwrite, Some(255)).is_err());
    assert!(plan(&d, &w, 0, EditMode::Insert, None).is_err());
    assert!(plan(&d, &w, 1, EditMode::Overwrite, None).is_err());
    replay(&mut h, &mut d, false);
    assert!(!d.modified());
    replay(&mut h, &mut d, true);
    let x=file(&tmp,"X.hex",b":020000021000EC\n:0100010011ED\n:020000040002F8\n:0100020022DB\n:0400000300001234B3\n:00000001FF\n");
    for start in [x.bounds().start(), 0] {
        let p = plan(&d, &x, start, EditMode::Overwrite, None).unwrap();
        apply(&mut h, &mut d, p);
        assert_eq!(d.editable_byte(start), Some(17));
        assert_eq!(d.editable_byte(start + 0x10001), Some(34));
        assert!(d.start_addresses().unwrap().records().is_empty());
        replay(&mut h, &mut d, false);
    }
    println!("4 GiB span: {:?}, {}", d.memory_usage(), common::rss());
}

#[test]
fn transfer_stale_disk_snapshot_cancel_and_noop_keep_redo() {
    let tmp = Temp::new();
    let path = tmp.write("input.otp", [0xaa, 0xbb]);
    let mut d = Document::open(tmp.write("D.bin", [0, 0, 0]), OpenOptions::default()).unwrap();
    let mut h = History::default();
    let src = TransferSource::open(
        &path,
        FormatChoice::Explicit(Format::Binary),
        &mut NoControl,
    )
    .unwrap();
    let p = plan(&d, &src, 0, EditMode::Overwrite, None).unwrap();
    apply(&mut h, &mut d, p);
    replay(&mut h, &mut d, false);
    let before = h.summary(d.id());
    assert!(plan(&d, &src, 2, EditMode::Overwrite, None).is_err());
    let zero = TransferSource::paste("0000", &mut NoControl).unwrap();
    let p = plan(&d, &zero, 0, EditMode::Overwrite, None).unwrap();
    assert!(!apply(&mut h, &mut d, p).changed);
    struct Stop;
    impl Control for Stop {
        fn cancelled(&mut self) -> bool {
            true
        }
    }
    let preview = || plan(&d, &src, 0, EditMode::Overwrite, None).unwrap();
    assert!(matches!(
        preview().confirm(0, true, &mut Stop),
        Err(Error::Cancelled)
    ));
    let p = preview();
    let time = std::fs::metadata(&path).unwrap().modified().unwrap();
    tmp.write("input.otp", [0xab, 0xbb]);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    assert!(matches!(
        p.confirm(0, true, &mut NoControl),
        Err(Error::SourceChanged)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), [0xab, 0xbb]);
    let p = preview();
    std::fs::rename(&path, tmp.path("old")).unwrap();
    tmp.write("input.otp", [0xaa, 0xbb]);
    assert!(p.confirm(0, true, &mut NoControl).is_err());
    std::fs::remove_file(&path).unwrap();
    assert!(preview().confirm(0, true, &mut NoControl).is_err());
    assert_eq!(h.summary(d.id()), before);
    assert_eq!(cells(&d, 0, 3), [Some(0); 3]);
    replay(&mut h, &mut d, true);
    assert_eq!(cells(&d, 0, 2), [Some(170), Some(187)]);
}

#[cfg(windows)]
#[test]
fn transfer_verification_excludes_writers_and_releases_the_file() {
    use std::fs::File;
    use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

    struct Writer<'a>(&'a std::path::Path, bool);
    impl Control for Writer<'_> {
        fn progress(&mut self, p: Progress) {
            if p.stage == Stage::VerifySource && p.processed == 65536 {
                let err = File::options().write(true).open(self.0).unwrap_err();
                assert_eq!(err.raw_os_error(), Some(ERROR_SHARING_VIOLATION as i32));
                self.1 = true;
            }
        }
    }

    let tmp = Temp::new();
    let bytes = vec![0xaa; 65537];
    let path = tmp.write("source.bin", &bytes);
    let src = TransferSource::open(&path, FormatChoice::Auto, &mut NoControl).unwrap();
    let info = src.file().unwrap();
    let text = "AA ".repeat(65536) + "AA";
    let d = Document::open(
        tmp.write("dst.bin", vec![0; bytes.len()]),
        OpenOptions::default(),
    )
    .unwrap();
    let preview = || plan(&d, &src, 0, EditMode::Overwrite, None).unwrap();
    let writer = File::options().write(true).open(&path).unwrap();
    assert!(matches!(
        preview().confirm(0, false, &mut NoControl),
        Err(Error::SourceCheck(_))
    ));
    assert!(matches!(
        info.verify_hex_copy(d.bounds(), &text, &mut NoControl),
        Err(Error::SourceCheck(_))
    ));
    drop(writer);

    let mut probe = Writer(&path, false);
    preview().confirm(0, false, &mut probe).unwrap();
    assert!(probe.1);
    probe.1 = false;
    info.verify_hex_copy(d.bounds(), &text, &mut probe).unwrap();
    assert!(probe.1);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    File::options().write(true).open(&path).unwrap();
}

#[test]
fn transfer_empty_anchor_and_copy_gaps() {
    let tmp = Temp::new();
    let src = file(
        &tmp,
        "A2.hex",
        b":01200000AA35\n:01200300BB21\n:00000001FF\n",
    );
    for (name, data) in [
        ("D.bin", &b""[..]),
        ("D.hex", &b":00000001FF\n"[..]),
        ("A.hex", A),
    ] {
        let path = tmp.write(name, data);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let id = d.id();
        let mut h = History::default();
        if d.defined_bytes() > 0 {
            let r = d.bounds();
            assert!(matches!(
                d.copy_hex(r, &mut NoControl),
                Err(Error::UndefinedBytes)
            ));
            h.apply_resize(&mut d, id, 0, EditRequest::Delete(r))
                .unwrap();
        } else {
            assert!(matches!(
                TransferSource::open(&path, FormatChoice::Auto, &mut NoControl),
                Err(Error::EmptySource)
            ));
        }
        let at = d.append_address();
        assert_eq!(at, if data == A { 0x1000 } else { 0 });
        assert!(plan(&d, &src, at, EditMode::Overwrite, None).is_err());
        assert!(plan(&d, &src, 0x2000, EditMode::Insert, None).is_err());
        let p = plan(&d, &src, at, EditMode::Insert, None).unwrap();
        apply(&mut h, &mut d, p);
        assert_eq!(
            d.copy_hex(d.bounds(), &mut NoControl).unwrap(),
            "AA FF FF BB"
        );
        replay(&mut h, &mut d, false);
        assert_eq!(d.append_address(), at);
        if data == A {
            replay(&mut h, &mut d, false);
            assert!(!d.modified());
        }
    }
}
#[test]
fn transfer_copy_verification_reads_only_the_selected_bytes_and_can_cancel() {
    #[derive(Default)]
    struct StopAfterRead(u64);
    impl Control for StopAfterRead {
        fn progress(&mut self, p: Progress) {
            self.0 = p.processed;
        }
        fn cancelled(&mut self) -> bool {
            self.0 != 0
        }
    }

    let tmp = Temp::new();
    let n = CLIPBOARD_LIMIT as usize;
    let mut bytes = vec![0xaa; n + 2];
    bytes[0] = 0;
    bytes[n + 1] = 0xff;
    let path = tmp.write("selection.bin", &bytes);
    let source = SourceInfo::probe(&path).unwrap();
    let range = ByteRange::new(1, n as u64 + 1).unwrap();
    let mut text = "AA ".repeat(n);
    text.pop();
    let mut stop = StopAfterRead::default();
    assert!(matches!(
        source.verify_hex_copy(range, &text, &mut stop),
        Err(Error::Cancelled)
    ));
    assert!(stop.0 > 0 && stop.0 < range.len());
    source
        .verify_hex_copy(range, &text, &mut NoControl)
        .unwrap();
    text.pop();
    text.push('B');
    assert!(matches!(
        source.verify_hex_copy(range, &text, &mut NoControl),
        Err(Error::SourceChanged)
    ));
}

#[test]
fn transfer_clipboard_exact_limit_and_rejection() {
    for text in [
        "", " ", "A", "FF A", "A A", "0xAA", "00 GG", "00,AA", "ＡＡ",
    ] {
        assert!(matches!(
            TransferSource::paste(text, &mut NoControl),
            Err(Error::InvalidPattern)
        ));
    }
    let n = CLIPBOARD_LIMIT;
    let mut d = Document::new_bin(n + 1, &(0..=255).collect::<Vec<u8>>()).unwrap();
    let text = d
        .copy_hex(ByteRange::from_len(0, n).unwrap(), &mut NoControl)
        .unwrap();
    assert_eq!(text.len() as u64, n * 3 - 1);
    assert!(text.starts_with("00 01 02") && text.ends_with("FD FE FF"));
    assert!(matches!(
        d.copy_hex(d.bounds(), &mut NoControl),
        Err(Error::ResourceLimit {
            limit: CLIPBOARD_LIMIT,
            ..
        })
    ));
    for mut input in [
        text.clone(),
        text.replace(' ', ""),
        text.replace(' ', "\t "),
    ] {
        let src = TransferSource::paste(&input, &mut NoControl).unwrap();
        assert_eq!(src.defined(), n);
        let p = plan(&d, &src, 0, EditMode::Overwrite, None).unwrap();
        assert_eq!(p.preview().changed, 0);
        input.push_str("00");
        assert!(matches!(
            TransferSource::paste(&input, &mut NoControl),
            Err(Error::ResourceLimit {
                limit: CLIPBOARD_LIMIT,
                ..
            })
        ));
    }
    assert_eq!(
        parse_hex_pattern(&(text + " 00")).unwrap().len() as u64,
        n + 1
    );
}

#[test]
#[ignore = "physical transfer limits and movement costs, run serially"]
fn transfer_large_binary() {
    use std::time::Instant;
    let tmp = Temp::new();
    common::preflight(&tmp.path(""), 512 << 20, 2 << 30);
    let one = file(&tmp, "one.bin", &[0xaa]);
    let big = tmp.path("large.bin");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(EDIT_LIMIT + 1)
        .unwrap();
    assert!(matches!(
        TransferSource::open(&big, FormatChoice::Auto, &mut NoControl),
        Err(Error::ResourceLimit {
            limit: EDIT_LIMIT,
            ..
        })
    ));
    assert!(
        !Document::open(&big, OpenOptions::default())
            .unwrap()
            .can_edit()
    );
    for (len, start) in [
        (EDIT_LIMIT - 1, EDIT_LIMIT - 1),
        (240 << 20, 0),
        (240 << 20, 240 << 20),
    ] {
        std::fs::File::create(&big).unwrap().set_len(len).unwrap();
        let mut d = Document::open(&big, OpenOptions::default()).unwrap();
        let mut h = History::default();
        let now = Instant::now();
        let p = plan(&d, &one, start, EditMode::Insert, None).unwrap();
        assert_eq!(p.preview().moved, len - start);
        println!(
            "len={len} start={start} plan+prepare={:?} {}",
            now.elapsed(),
            common::rss()
        );
        let now = Instant::now();
        apply(&mut h, &mut d, p);
        assert_eq!(d.editable_byte(start), Some(170));
        assert_eq!(d.defined_bytes(), len + 1);
        println!(
            "verify+commit={:?} history={} {}",
            now.elapsed(),
            h.summary(d.id()).bytes,
            common::rss()
        );
        if len + 1 == EDIT_LIMIT {
            assert!(plan(&d, &one, 0, EditMode::Insert, None).is_err());
            let p = plan(&d, &one, 0, EditMode::Overwrite, None).unwrap();
            apply(&mut h, &mut d, p);
            assert_eq!(d.editable_byte(0), Some(170));
            replay(&mut h, &mut d, false);
        }
        let now = Instant::now();
        replay(&mut h, &mut d, false);
        assert!(!d.modified());
        replay(&mut h, &mut d, true);
        assert_eq!(d.editable_byte(start), Some(170));
        println!("undo+redo={:?} {}", now.elapsed(), common::rss());
    }
    let src = file(&tmp, "5m.bin", &vec![23; 5 << 20]);
    let mut d = Document::new_bin(5 << 20, &[0]).unwrap();
    let p = plan(&d, &src, 0, EditMode::Overwrite, None).unwrap();
    apply(&mut History::default(), &mut d, p);
    assert_eq!(d.editable_byte((5 << 20) - 1), Some(23));
}

#[test]
fn transfer_fragmented_model_and_block_boundaries() {
    let tmp = Temp::new();
    let defs = [
        (0, 0x11),
        (2, 0x33),
        (3, 0x44),
        (8, 0xff),
        (24, 0x22),
        (25, 0xaa),
    ];
    // Reverse records with one identical overlap. Compare each step to an
    // independent sequence of defined and undefined bytes.
    let mut records = Vec::new();
    for &(a, v) in defs.iter().rev().chain(&defs[..1]) {
        common::write_record(&mut records, 0x1000 + a, 0, &[v]);
    }
    common::write_record(&mut records, 0, 1, &[]);
    let src = file(&tmp, "segments.hex", &records);
    for (name, input) in [
        ("blocks.bin", vec![0; 4140]),
        (
            "gaps.hex",
            b":0100000000FF\n:01102B0000C4\n:00000001FF\n".to_vec(),
        ),
    ] {
        let mut d = Document::open(tmp.write(name, input), OpenOptions::default()).unwrap();
        let mut h = History::default();
        let mut model = vec![
            if d.format() == Format::Binary {
                Some(0)
            } else {
                None
            };
            4140
        ];
        model[0] = Some(0);
        model[4139] = Some(0);
        let mut seed = 0x5eedu32;
        for i in 0..48 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let start = if i < 3 {
                4095 + i
            } else {
                4080 + seed as usize % 32
            };
            let old = model.clone();
            let mode = if i % 7 == 6 {
                EditMode::Insert
            } else {
                EditMode::Overwrite
            };
            if mode == EditMode::Insert {
                model.splice(start..start, [Some(255); 26]);
            }
            for &(a, v) in &defs {
                model[start + a as usize] = Some(v);
            }
            let p = plan(&d, &src, start as u64, mode, None).unwrap();
            let result = apply(&mut h, &mut d, p);
            let compare = |d: &Document, m: &[Option<u8>]| {
                assert_eq!(d.defined_bytes(), m.iter().flatten().count() as u64);
                for (a, v) in m.iter().enumerate() {
                    assert_eq!(
                        d.editable_byte(a as u64),
                        *v,
                        "seed=5eed step={i} start={start} address={a}"
                    );
                }
            };
            compare(&d, &model);
            if result.changed {
                replay(&mut h, &mut d, false);
                compare(&d, &old);
                replay(&mut h, &mut d, true);
                compare(&d, &model);
            }
        }
    }
}

#[test]
fn transfer_reports_text_bytes_and_cancels_in_either_pass() {
    #[derive(Default)]
    struct Observe {
        reports: Vec<Progress>,
        stop: Option<Stage>,
    }
    impl Control for Observe {
        fn progress(&mut self, p: Progress) {
            self.reports.push(p);
        }
        fn cancelled(&mut self) -> bool {
            self.reports
                .last()
                .is_some_and(|p| Some(p.stage) == self.stop && p.processed > 0)
        }
    }
    let text = " ".repeat(256 * 1024) + "AA";
    let mut observer = Observe::default();
    assert_eq!(
        TransferSource::paste(&text, &mut observer)
            .unwrap()
            .defined(),
        1
    );
    let len = text.len() as u64;
    for stage in [Stage::ValidateHexText, Stage::DecodeHexText] {
        let counts: Vec<_> = observer
            .reports
            .iter()
            .filter(|p| p.stage == stage)
            .map(|p| {
                assert_eq!(p.total, Some(len));
                p.processed
            })
            .collect();
        assert_eq!(counts.first(), Some(&0));
        assert_eq!(counts.last(), Some(&len));
        assert!(counts.len() > 2 && counts.windows(2).all(|w| w[0] < w[1]));
        let mut stop = Observe {
            stop: Some(stage),
            ..Default::default()
        };
        assert!(matches!(
            TransferSource::paste(&text, &mut stop),
            Err(Error::Cancelled)
        ));
        assert!(stop.reports.last().unwrap().processed < len);
    }
}
