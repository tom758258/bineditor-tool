mod common;
use bineditor_tool_core::{Checksum::*, *};
use common::{Temp, hex_record as record};

#[test]
fn checksum_sparse_ranges_and_page_boundaries() {
    let tmp = Temp::new();
    let hex = |rows: &[String]| {
        Document::open(
            tmp.write("data.hex", rows.concat() + ":00000001FF\n"),
            OpenOptions::default(),
        )
        .unwrap()
    };
    let run = |doc: &Document, r, m| {
        let out = doc.search_source().checksum(r, m, &mut NoControl).unwrap();
        assert_eq!(out.range, r);
        assert_eq!(out.counted + out.skipped, r.len());
        (out.counted, out.value)
    };
    for kind in [3, 5] {
        let doc = hex(&[
            record(20, 0, b"56789"),
            record(10, 0, b"1"),
            record(10, 0, b"1"),
            record(12, 0, b"234"),
            record(0, kind, &[0; 4]),
        ]);
        assert_eq!(doc.bounds(), ByteRange::new(10, 25).unwrap());
        for (m, v) in [
            (Modbus, 0x4b37),
            (IsoHdlc, 0xcbf43926),
            (Sum8, 0xdd),
            (Sum16, 477),
            (Sum32, 477),
        ] {
            assert_eq!(run(&doc, doc.bounds(), m), (9, Some(v)));
        }
    }
    let fixed = ByteRange::new(0x1000, 0x1005).unwrap();
    for (middle, sum, crc) in [
        (None, 0x46, Some(0x18999699)),
        (Some(255), 0x45, None),
        (Some(0), 0x46, Some(0xc1575ab9)),
    ] {
        let mut rows = vec![
            record(4095, 0, &[170]),
            record(4097, 0, &[18]),
            record(4099, 0, &[52]),
            record(4101, 0, &[187]),
        ];
        if let Some(b) = middle {
            rows.push(record(4098, 0, &[b]));
        }
        let doc = hex(&rows);
        let n = 2 + u64::from(middle.is_some());
        assert_eq!(run(&doc, fixed, Sum8), (n, Some(sum)));
        if crc.is_some() {
            assert_eq!(run(&doc, fixed, IsoHdlc), (n, crc));
        }
        if middle.is_none() {
            assert_eq!(run(&doc, doc.bounds(), Sum8), (4, Some(0xab)));
        }
    }
    let doc = hex(&[record(4095, 0, &[170]), record(4101, 0, &[187])]);
    assert_eq!(run(&doc, fixed, Sum8), (0, None));
    assert_eq!(
        run(&doc, ByteRange::from_len(4096, 1).unwrap(), Sum8),
        (0, None)
    );
    assert!(matches!(
        doc.search_source()
            .checksum(ByteRange::new(0, 4102).unwrap(), Sum8, &mut NoControl)
            .unwrap_err()
            .error,
        Error::OutOfBounds { .. }
    ));
    for empty in [
        hex(&[]),
        Document::open(tmp.write("empty.bin", []), OpenOptions::default()).unwrap(),
    ] {
        assert_eq!(run(&empty, empty.bounds(), IsoHdlc), (0, None));
    }
    let doc = hex(&[
        record(0, 0, &[170]),
        record(0, 4, &[255, 255]),
        record(65535, 0, &[85]),
    ]);
    assert_eq!(doc.bounds().len(), 1 << 32);
    assert_eq!(run(&doc, doc.bounds(), IsoHdlc), (2, Some(0x0e30e3e7)));
    assert_eq!(run(&doc, doc.bounds(), Sum8), (2, Some(255)));
    let mut data = (0..=255)
        .cycle()
        .take(PAGE_SIZE as usize)
        .collect::<Vec<u8>>();
    data.extend(b"abc");
    let doc = Document::open(tmp.write("cross.bin", data), OpenOptions::default()).unwrap();
    for (m, v) in [(Modbus, 0x12f9), (IsoHdlc, 0xab458281), (Sum32, 0x7f80126)] {
        assert_eq!(run(&doc, doc.bounds(), m), (PAGE_SIZE + 3, Some(v)));
    }
}

#[test]
#[ignore = "creates disposable paged files including a sparse file over 4 GiB"]
fn checksum_paged_scan_and_final_check() {
    use std::io::{Seek, SeekFrom, Write};
    let tmp = Temp::new();
    for high in [false, true] {
        let path = tmp.path("paged.bin");
        let mut f = std::fs::File::create(&path).unwrap();
        let (size, start, n, bytes) = if high {
            ((1u64 << 32) + 17, u32::MAX as u64, 2, &[170, 85][..])
        } else {
            (EDIT_LIMIT + 1, 0, EDIT_LIMIT + 1, &[1][..])
        };
        f.set_len(size).unwrap();
        f.seek(SeekFrom::Start(start)).unwrap();
        f.write_all(bytes).unwrap();
        if !high {
            for (pos, b) in [(EDIT_LIMIT / 2, 2), (EDIT_LIMIT, 4)] {
                f.seek(SeekFrom::Start(pos)).unwrap();
                f.write_all(&[b]).unwrap();
            }
        }
        drop(f);
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        let r = ByteRange::from_len(start, n).unwrap();
        doc.read_range(ByteRange::from_len(start, 1).unwrap())
            .unwrap();
        let before = doc.read_stats();
        let source = doc.search_source();
        eprintln!("before {:?} {}", before, common::rss());
        let result = source.checksum(r, Sum8, &mut NoControl).unwrap();
        assert_eq!(
            (result.counted, result.skipped, result.value),
            (n, 0, Some(if high { 255 } else { 7 }))
        );
        assert_eq!(before, doc.read_stats());
        eprintln!("{result:?} after {:?} {}", doc.read_stats(), common::rss());
        if high {
            assert_eq!(
                source.checksum(r, IsoHdlc, &mut NoControl).unwrap().value,
                Some(0x0e30e3e7)
            );
        }
        struct Truncate(std::path::PathBuf, bool);
        impl Control for Truncate {
            fn progress(&mut self, p: Progress) {
                if p.stage == Stage::Checksum && p.total == Some(p.processed) {
                    std::fs::File::create(&self.0).unwrap();
                    self.1 = true;
                }
            }
            fn cancelled(&mut self) -> bool {
                self.1
            }
        }
        let err = source
            .checksum(
                ByteRange::from_len(start, 2).unwrap(),
                Sum8,
                &mut Truncate(path, false),
            )
            .unwrap_err();
        eprintln!("{err:?}");
        assert!(matches!(
            err.error,
            Error::SourceChanged | Error::SourceCheck(_)
        ));
    }
}
