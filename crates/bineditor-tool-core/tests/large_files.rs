//! Actual capacity cases are deliberately excluded from daily CI.
mod common;
use bineditor_tool_core::*;
use common::{Temp, metadata_size, rss, write_record};
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    time::Instant,
};

fn bytes(doc: &mut Document, start: u64, n: u64) -> Vec<Fragment> {
    doc.read_range(ByteRange::from_len(start, n).unwrap())
        .unwrap()
}
fn check_data(doc: &mut Document, start: u64, expected: &[u8]) {
    assert_eq!(
        bytes(doc, start, expected.len() as u64),
        vec![Fragment::Data {
            start,
            bytes: expected.to_vec()
        }]
    );
}
fn report(label: &str, started: Instant, path: &std::path::Path, doc: &Document) {
    println!(
        "{label}: {} defined={} span={} {:?}; elapsed={:?}; {}; stats={:?}",
        metadata_size(path),
        doc.defined_bytes(),
        doc.bounds().len(),
        doc.permission(),
        started.elapsed(),
        rss(),
        doc.read_stats()
    );
}
#[test]
#[ignore = "actual 256 MiB boundaries; execute explicitly, serially"]
fn actual_bin_threshold_31() {
    for n in [EDIT_LIMIT - 1, EDIT_LIMIT, EDIT_LIMIT + 1] {
        let temp = Temp::new();
        let path = temp.path("boundary.bin");
        let mut file = File::create(&path).unwrap();
        file.set_len(n).unwrap();
        file.write_all(&[0x92]).unwrap();
        file.seek(SeekFrom::Start(PAGE_SIZE - 1)).unwrap();
        file.write_all(&[0x34, 0x56]).unwrap();
        file.seek(SeekFrom::Start(n - 1)).unwrap();
        file.write_all(&[0x47]).unwrap();
        drop(file);
        println!("BIN {n} initial {}", rss());
        let started = Instant::now();
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        assert_eq!(doc.defined_bytes(), n);
        assert_eq!(doc.bounds(), ByteRange::from_len(0, n).unwrap());
        assert_eq!(
            doc.permission(),
            if n <= EDIT_LIMIT {
                Permission::Editable
            } else {
                Permission::CapacityReadOnly
            }
        );
        assert_eq!(doc.source().fingerprint().is_some(), n <= EDIT_LIMIT);
        check_data(&mut doc, 0, &[0x92, 0]);
        check_data(&mut doc, PAGE_SIZE - 1, &[0x34, 0x56]);
        check_data(&mut doc, n - 2, &[0, 0x47]);
        if n > EDIT_LIMIT {
            assert_eq!(doc.read_stats().cached_bytes, 3 * PAGE_SIZE + 1);
        }
        report("31", started, &path, &doc);
    }
}
#[test]
#[ignore = "actual sparse file >4 GiB; execute explicitly, serially"]
fn actual_sparse_bin_32() {
    let temp = Temp::new();
    let path = temp.path("four.bin");
    let g = 1u64 << 32;
    let n = g + 17;
    let mut file = File::create(&path).unwrap();
    file.set_len(n).unwrap();
    file.seek(SeekFrom::Start(g - 1)).unwrap();
    file.write_all(&[0xaa, 0x55]).unwrap();
    drop(file);
    println!("32 initial {}", rss());
    let started = Instant::now();
    let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
    assert_eq!(doc.storage_kind(), StorageKind::Paged);
    check_data(&mut doc, g - 2, &[0, 0xaa, 0x55, 0]);
    for _ in 0..3 {
        check_data(&mut doc, g - 2, &[0, 0xaa, 0x55, 0]);
    }
    check_data(&mut doc, n - 2, &[0, 0]);
    assert_eq!(doc.last_address(), Some(0x1_0000_0010));
    assert!(matches!(
        doc.read_range(ByteRange::from_len(n, 1).unwrap()),
        Err(Error::OutOfBounds { .. })
    ));
    assert_eq!(doc.read_stats().page_reads, 2);
    assert_eq!(doc.read_stats().cached_bytes, PAGE_SIZE + 17);
    report("32", started, &path, &doc);
}
fn generate(path: &std::path::Path, ranges: &[(u64, u64)], reverse: bool, duplicate: bool) {
    let mut out = BufWriter::with_capacity(128 * 1024, File::create(path).unwrap());
    let mut upper = None;
    let block = [0xa5; 128];
    for &(start, n) in ranges {
        let count = n.div_ceil(128);
        for idx in 0..count {
            let offset = if reverse { count - 1 - idx } else { idx } * 128;
            let address = start + offset;
            let page = (address >> 16) as u16;
            if upper != Some(page) {
                write_record(&mut out, 0, 4, &page.to_be_bytes());
                upper = Some(page);
            }
            let take = (n - offset).min(128) as usize;
            write_record(&mut out, address as u16, 0, &block[..take]);
        }
    }
    if duplicate {
        write_record(&mut out, 0, 4, &[0, 0]);
        write_record(&mut out, 0, 0, &block);
    }
    write_record(&mut out, 0, 1, &[]);
    out.flush().unwrap();
}
#[test]
#[ignore = "actual wide sparse HEX layout; execute explicitly, serially"]
fn actual_sparse_hex_33() {
    let temp = Temp::new();
    let path = temp.path("span.hex");
    let hi = 0xffff0000;
    generate(&path, &[(0, 65536), (hi, 65536)], false, false);
    println!("33 initial {}", rss());
    let started = Instant::now();
    let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
    assert_eq!(doc.defined_bytes(), 131072);
    assert_eq!(doc.permission(), Permission::Editable);
    assert_eq!(doc.bounds(), ByteRange::new(0, 1u64 << 32).unwrap());
    assert_eq!(
        bytes(&mut doc, 0, 1u64 << 32),
        vec![
            Fragment::Data {
                start: 0,
                bytes: vec![0xa5; 65536]
            },
            Fragment::Gap {
                start: 65536,
                len: hi - 65536
            },
            Fragment::Data {
                start: hi,
                bytes: vec![0xa5; 65536]
            }
        ]
    );
    report("33", started, &path, &doc);
}
#[test]
#[ignore = "actual 256 MiB HEX data, about 540 MB text per case; execute explicitly, serially"]
fn actual_hex_threshold_34() {
    for (n, dup) in [
        (EDIT_LIMIT - 1, false),
        (EDIT_LIMIT, false),
        (EDIT_LIMIT + 1, false),
        (EDIT_LIMIT, true),
    ] {
        let temp = Temp::new();
        let path = temp.path("boundary.hex");
        println!("34 generating {n} duplicate={dup} initial {}", rss());
        let created = Instant::now();
        generate(&path, &[(0, n)], false, dup);
        println!(
            "34 generated {} elapsed={:?}",
            metadata_size(&path),
            created.elapsed()
        );
        let started = Instant::now();
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        assert_eq!(doc.defined_bytes(), n);
        assert_eq!(doc.bounds(), ByteRange::from_len(0, n).unwrap());
        assert_eq!(
            doc.permission(),
            if n <= EDIT_LIMIT {
                Permission::Editable
            } else {
                Permission::CapacityReadOnly
            }
        );
        check_data(&mut doc, 0, &[0xa5, 0xa5]);
        check_data(&mut doc, n - 2, &[0xa5, 0xa5]);
        report("34", started, &path, &doc);
    }
}
struct CancelOrganize(Option<Instant>);
impl Control for CancelOrganize {
    fn progress(&mut self, p: Progress) {
        if p.stage == Stage::OrganizeHex && p.processed > 0 {
            self.0.get_or_insert_with(Instant::now);
        }
    }
    fn cancelled(&mut self) -> bool {
        self.0.is_some()
    }
}
#[test]
#[ignore = "representative real reverse/fragmented stress; execute explicitly, serially"]
fn actual_layout_35() {
    for variant in 0..3 {
        let temp = Temp::new();
        let path = temp.path("layout.hex");
        let n = 1024 * 1024;
        if variant == 2 {
            let mut out = BufWriter::new(File::create(&path).unwrap());
            let mut upper = None;
            for i in 0..n {
                let address = i * 2;
                let page = (address >> 16) as u16;
                if upper != Some(page) {
                    write_record(&mut out, 0, 4, &page.to_be_bytes());
                    upper = Some(page);
                }
                write_record(&mut out, address as u16, 0, &[0xa5]);
            }
            write_record(&mut out, 0, 1, &[]);
            out.flush().unwrap();
        } else {
            generate(&path, &[(0, n)], variant == 1, false);
        }
        println!("35 variant={variant} initial {}", rss());
        let started = Instant::now();
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        assert_eq!(doc.defined_bytes(), n);
        if variant == 2 {
            assert_eq!(
                bytes(&mut doc, 0, 3),
                vec![
                    Fragment::Data {
                        start: 0,
                        bytes: vec![0xa5]
                    },
                    Fragment::Gap { start: 1, len: 1 },
                    Fragment::Data {
                        start: 2,
                        bytes: vec![0xa5]
                    }
                ]
            );
        } else {
            assert_eq!(
                bytes(&mut doc, 0, n),
                vec![Fragment::Data {
                    start: 0,
                    bytes: vec![0xa5; n as usize]
                }]
            );
        }
        report("35", started, &path, &doc);
        if variant == 1 {
            let mut cancel = CancelOrganize(None);
            assert!(matches!(
                Document::open_with_control(&path, OpenOptions::default(), &mut cancel),
                Err(Error::Cancelled)
            ));
            println!(
                "35 cancel-to-return elapsed={:?}",
                cancel.0.unwrap().elapsed()
            );
            assert!(Document::open(&path, OpenOptions::default()).is_ok());
        }
    }
}
