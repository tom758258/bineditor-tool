//! Actual capacity cases are deliberately excluded from daily CI.
mod common;
use bineditor_tool_core::*;
use common::{Temp, allocated_size, extend_sparse, metadata_size, preflight, rss, write_record};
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
        preflight(&temp.path(""), n + 128 * 1024 * 1024, n + 256 * 1024 * 1024);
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
        assert_eq!(
            doc.source_opt().unwrap().fingerprint().is_some(),
            n <= EDIT_LIMIT
        );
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
    let path = temp.path("four 測試.bin");
    let g = 1u64 << 32;
    let n = g + 17;
    preflight(&temp.path(""), 64 * 1024 * 1024, 64 * 1024 * 1024);
    let mut file = File::create(&path).unwrap();
    extend_sparse(&file, &path, n).expect("cannot create confirmed sparse file");
    println!("32 sparse confirmed before writing markers");
    file.seek(SeekFrom::Start(g - 1)).unwrap();
    file.write_all(&[0xaa, 0x55]).unwrap();
    drop(file);
    assert!(allocated_size(&path).unwrap() < n / 100);
    println!("32 initial {}", rss());
    let started = Instant::now();
    let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
    assert_eq!(doc.storage_kind(), StorageKind::Paged);
    assert_eq!(doc.permission(), Permission::CapacityReadOnly);
    assert!(doc.source_opt().unwrap().fingerprint().is_none());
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
    assert_eq!(doc.read_stats().cached_pages, 2);
    assert_eq!(doc.read_stats().cached_bytes, PAGE_SIZE + 17);
    assert_eq!(
        doc.copy_hex(ByteRange::from_len(g - 2, 4).unwrap(), &mut NoControl)
            .unwrap(),
        "00 AA 55 00"
    );
    assert_eq!(doc.read_stats().cached_pages, 2);
    assert_eq!(doc.read_stats().sequential_bytes, 4);
    let before = doc.read_stats();
    let source = doc.search_source();
    for (range, q, expected) in [
        (doc.bounds(), SearchRequest::All, vec![g - 1]),
        (doc.bounds(), SearchRequest::Previous(n - 1), vec![g - 1]),
        (
            ByteRange::from_len(g - 1, 1).unwrap(),
            SearchRequest::All,
            vec![],
        ),
    ] {
        let now = Instant::now();
        let r = source.search(range, "AA 55", q, &mut NoControl).unwrap();
        println!("{q:?}: {r:?} elapsed={:?} {}", now.elapsed(), rss());
        assert_eq!(r.starts, expected);
        if q == SearchRequest::All {
            assert_eq!(r.total, Some(expected.len() as u64))
        }
        assert_eq!(doc.read_stats(), before);
    }
    report("32", started, &path, &doc);
}
fn generate(
    path: &std::path::Path,
    ranges: &[(u64, u64)],
    reverse: bool,
    duplicate: bool,
    width: usize,
) {
    let mut out = BufWriter::with_capacity(128 * 1024, File::create(path).unwrap());
    let mut upper = None;
    let block = vec![0xa5; width];
    for &(start, n) in ranges {
        let count = n.div_ceil(width as u64);
        for idx in 0..count {
            let offset = if reverse { count - 1 - idx } else { idx } * width as u64;
            let address = start + offset;
            let page = (address >> 16) as u16;
            if upper != Some(page) {
                write_record(&mut out, 0, 4, &page.to_be_bytes());
                upper = Some(page);
            }
            let take = (n - offset).min(width as u64) as usize;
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
    preflight(&temp.path(""), 64 * 1024 * 1024, 128 * 1024 * 1024);
    let hi = 0xffff0000;
    generate(&path, &[(0, 65536), (hi, 65536)], false, false, 128);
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
        preflight(&temp.path(""), 850 * 1024 * 1024, 1536 * 1024 * 1024);
        println!("34 generating {n} duplicate={dup} initial {}", rss());
        let created = Instant::now();
        generate(&path, &[(0, n)], false, dup, 128);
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
        preflight(&temp.path(""), 128 * 1024 * 1024, 256 * 1024 * 1024);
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
            generate(&path, &[(0, n)], variant == 1, false, 128);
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

#[test]
#[ignore = "real HEX short-record capacities; execute explicitly, serially"]
fn actual_short_record_capacity_34() {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    for (width, mib, expected_text) in [
        (16, 128, 369131532),
        (16, 192, 553697292),
        (128, 192, 421576716),
        (16, 256, 738263052),
        (128, 256, 562102284),
    ] {
        let temp = Temp::new();
        let path = temp.path("short.hex");
        let n = mib * 1024 * 1024;
        preflight(
            &temp.path(""),
            expected_text + 128 * 1024 * 1024,
            1536 * 1024 * 1024,
        );
        let created = Instant::now();
        generate(&path, &[(0, n)], false, false, width);
        println!(
            "34 width={width} mib={mib} generated {} elapsed={:?}",
            metadata_size(&path),
            created.elapsed()
        );
        assert_eq!(std::fs::metadata(&path).unwrap().len(), expected_text);
        let mut hash = Sha256::new();
        let mut f = File::open(&path).unwrap();
        let mut buf = vec![0; 65536];
        loop {
            let got = f.read(&mut buf).unwrap();
            if got == 0 {
                break;
            }
            hash.update(&buf[..got]);
        }
        drop(f);
        println!("34 initial {}", rss());
        let started = Instant::now();
        let mut doc = Document::open(&path, OpenOptions::default()).unwrap();
        assert_eq!(
            doc.source_opt().unwrap().fingerprint(),
            Some(hash.finalize().into())
        );
        assert_eq!(doc.storage_kind(), StorageKind::Sparse);
        assert_eq!(doc.permission(), Permission::Editable);
        assert_eq!(doc.defined_bytes(), n);
        assert_eq!(doc.bounds(), ByteRange::new(0, n).unwrap());
        for start in [0, 65535, 65536, n / 2, n - width as u64, n - 1] {
            check_data(&mut doc, start, &vec![0xa5; ((n - start).min(2)) as usize]);
        }
        report("34 short records", started, &path, &doc);
    }
}

#[test]
fn sparse_test_guard_refuses_unconfirmed_extension_and_measures_errors() {
    use common::{prepare_sparse, require_capacity};
    let temp = Temp::new();
    let path = temp.path("guard 測試.bin");
    let file = File::create(&path).unwrap();
    for problem in 0..3 {
        let result = prepare_sparse(
            &file,
            17,
            |_| {
                if problem == 0 {
                    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
                } else {
                    Ok(())
                }
            },
            |_| match problem {
                1 => Err(std::io::Error::other("attribute query failed")),
                2 => Ok(false),
                _ => panic!("must not query after failed marking"),
            },
        );
        assert!(result.is_err());
        assert_eq!(file.metadata().unwrap().len(), 0);
    }
    assert!(require_capacity(99, 100, 100, 100).is_err());
    assert!(require_capacity(100, 99, 100, 100).is_err());
    assert!(require_capacity(100, 100, 100, 100).is_ok());
    prepare_sparse(&file, 17, |_| Ok(()), |_| Ok(true)).unwrap();
    assert_eq!(file.metadata().unwrap().len(), 17);
    drop(file);
    assert!(allocated_size(&path).is_ok());
    std::fs::remove_file(&path).unwrap();
    assert!(allocated_size(&path).is_err());
    assert_eq!(common::join_size(u32::MAX, 1, None).unwrap(), 0x1_ffff_ffff);
    assert!(
        common::join_size(
            u32::MAX,
            0,
            Some(std::io::Error::other("measurement failed"))
        )
        .is_err()
    );
    assert_eq!(common::join_size(3, 4, None).unwrap(), 0x4_0000_0003);
}

#[test]
#[ignore = "actual 256 MiB edit boundary; execute explicitly, serially"]
fn actual_bin_overwrite_threshold_3a() {
    for n in [EDIT_LIMIT - 1, EDIT_LIMIT, EDIT_LIMIT + 1] {
        let temp = Temp::new();
        let p = temp.path("synthetic.bin");
        preflight(&temp.path(""), n + 128 * 1024 * 1024, n + 256 * 1024 * 1024);
        let mut f = File::create(&p).unwrap();
        f.set_len(n).unwrap();
        f.seek(SeekFrom::Start(n - 1)).unwrap();
        f.write_all(&[0x47]).unwrap();
        drop(f);
        let mut d = Document::open(&p, OpenOptions::default()).unwrap();
        let orig = d.source_opt().unwrap().clone();
        let id = d.id();
        let mut h = History::default();
        let result = h.overwrite(&mut d, id, 0, n - 1, 0xaa, 0);
        if n <= EDIT_LIMIT {
            assert!(result.unwrap().changed);
            check_data(&mut d, n - 1, &[0xaa]);
            assert!(d.modified());
            h.undo(&mut d, id, 1).unwrap();
            check_data(&mut d, n - 1, &[0x47]);
            assert!(!d.modified());
        } else {
            assert!(matches!(result, Err(Error::EditUnavailable)));
            assert_eq!(d.version(), 0);
            assert_eq!(h.summary(id).steps, 0);
        }
        assert!(d.source_opt().unwrap().same_snapshot(&orig));
        assert_eq!(d.source_opt().unwrap().fingerprint(), orig.fingerprint());
        let mut file = File::open(&p).unwrap();
        file.seek(SeekFrom::Start(n - 1)).unwrap();
        let mut b = [0];
        std::io::Read::read_exact(&mut file, &mut b).unwrap();
        assert_eq!(b, [0x47]);
        assert_eq!(file.metadata().unwrap().len(), n);
        println!(
            "3A physical size {n}, eligible {}, version {}, {}",
            d.can_edit(),
            d.version(),
            rss()
        );
    }
}

fn verify_text_hash(path: &std::path::Path, doc: &Document) {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = File::open(path).unwrap();
    let mut hash = Sha256::new();
    let mut b = vec![0; 128 * 1024];
    loop {
        let n = f.read(&mut b).unwrap();
        if n == 0 {
            break;
        }
        hash.update(&b[..n]);
    }
    let digest: [u8; 32] = hash.finalize().into();
    assert_eq!(doc.source_opt().unwrap().fingerprint(), Some(digest));
}
#[test]
#[ignore = "actual sparse 4 GiB span; manual, serial"]
fn actual_sparse_edit_wide() {
    let t = Temp::new();
    let path = t.path("wide.hex");
    preflight(&t.path(""), 64 * 1024 * 1024, 128 * 1024 * 1024);
    generate(&path, &[(0, 65536), (0xffff0000, 65536)], false, false, 128);
    let mut d = Document::open(&path, OpenOptions::default()).unwrap();
    let mut h = History::default();
    let id = d.id();
    assert_eq!(d.defined_bytes(), 131072);
    assert_eq!(d.bounds().len(), 1 << 32);
    for (a, v) in [(0x10000, 0x11), (0xfffeffff, 0xff)] {
        {
            let ver = d.version();
            h.overwrite(&mut d, id, ver, a, v, 0)
        }
        .unwrap();
        assert_eq!(d.editable_byte(a), Some(v));
        h.break_group();
    }
    assert_eq!(d.defined_bytes(), 131074);
    h.undo(&mut d, id, 2).unwrap();
    h.undo(&mut d, id, 3).unwrap();
    assert_eq!(d.defined_bytes(), 131072);
    assert!(!d.modified());
    h.redo(&mut d, id, 4).unwrap();
    h.redo(&mut d, id, 5).unwrap();
    assert_eq!(d.defined_bytes(), 131074);
    assert_eq!(d.bounds().len(), 1 << 32);
    verify_text_hash(&path, &d);
    println!(
        "wide actual {:?} {:?} {}",
        d.memory_usage(),
        h.summary(id),
        rss()
    );
}
#[test]
#[ignore = "actual 256 MiB HEX with inner holes, 4 serial physical files"]
fn actual_sparse_edit_threshold() {
    let q = EDIT_LIMIT;
    for (n, dup) in [(q - 1, false), (q, false), (q + 1, false), (q, true)] {
        let t = Temp::new();
        let path = t.path("capacity.hex");
        preflight(&t.path(""), 850 * 1024 * 1024, 1536 * 1024 * 1024);
        // Same fixed known A5 bytes, with 0/1/2 interior holes. Power-of
        // two page boundaries are split so each base record remains exact.
        let ranges = if n == q - 1 {
            vec![(0, 0x1000), (0x1002, q + 1 - 0x1002)]
        } else if n == q {
            vec![(0, 0x1000), (0x1001, q + 1 - 0x1001)]
        } else {
            vec![(0, q + 1)]
        };
        let mut split = Vec::new();
        for (mut start, mut len) in ranges {
            while len > 0 {
                let take = len.min(65536 - (start & 65535));
                split.push((start, take));
                start += take;
                len -= take;
            }
        }
        let begin = Instant::now();
        generate(&path, &split, false, dup, 128);
        let mut d = Document::open(&path, OpenOptions::default()).unwrap();
        let id = d.id();
        let mut h = History::default();
        assert_eq!(d.defined_bytes(), n);
        if n <= q {
            assert!(d.can_edit());
            if n == q - 1 {
                h.overwrite(&mut d, id, 0, 0x1000, 0xff, 0).unwrap();
                assert_eq!(d.defined_bytes(), q);
                assert!(h.overwrite(&mut d, id, 1, 0x1001, 0xff, 0).is_err());
                h.undo(&mut d, id, 1).unwrap();
                assert_eq!(d.defined_bytes(), q - 1);
            } else {
                let summary = h.summary(id);
                assert!(
                    h.apply_pattern(&mut d, id, 0, 0xfff, &[0x22, 0xff], 2, EditMode::Overwrite)
                        .is_err()
                );
                assert_eq!(d.editable_byte(0xfff), Some(0xa5));
                assert_eq!(d.editable_byte(0x1000), None);
                assert_eq!(h.summary(id), summary);
                h.overwrite(&mut d, id, 0, 0xfff, 0x22, 0).unwrap();
                assert_eq!(d.defined_bytes(), q);
                h.undo(&mut d, id, 1).unwrap();
            }
            assert!(!d.modified());
        } else {
            assert!(!d.can_edit());
            assert!(matches!(
                h.overwrite(&mut d, id, 0, 0xfff, 0x22, 0),
                Err(Error::EditUnavailable)
            ));
        }
        let source = TransferSource::open(
            t.write("one.bin", [0xab]),
            FormatChoice::Auto,
            &mut NoControl,
        )
        .unwrap();
        if d.can_edit() {
            let snapshot = d.edit_snapshot().unwrap();
            let check = |at, mode| {
                snapshot.plan_transfer(
                    &source,
                    at,
                    mode,
                    None,
                    Some(ByteRange::from_len(at, 1).unwrap()),
                    &mut NoControl,
                )
            };
            assert_eq!(
                check(0xfff, EditMode::Overwrite)
                    .unwrap()
                    .preview()
                    .new_defined,
                n
            );
            assert_eq!(check(0x1000, EditMode::Overwrite).is_ok(), n < q);
            assert_eq!(check(0, EditMode::Insert).is_ok(), n < q);
        } else {
            assert!(matches!(
                TransferSource::open(&path, FormatChoice::Auto, &mut NoControl),
                Err(Error::ResourceLimit {
                    limit: EDIT_LIMIT,
                    ..
                })
            ));
        }
        verify_text_hash(&path, &d);
        println!(
            "threshold {n} duplicate={dup} {:?} elapsed={:?} {}",
            d.memory_usage(),
            begin.elapsed(),
            rss()
        );
    }
}
#[test]
#[ignore = "actual sparse exchange and physical cross-document history budget"]
fn actual_sparse_history_capacity() {
    let t = Temp::new();
    let path = t.path("holes.hex");
    preflight(&t.path(""), 64 * 1024 * 1024, 1700 * 1024 * 1024);
    let n = 16 * 1024 * 1024;
    generate(&path, &[(0, 1), (n - 1, 1)], false, false, 1);
    let mut d = Document::open(&path, OpenOptions::default()).unwrap();
    let id = d.id();
    let mut h = History::default();
    h.apply_pattern(&mut d, id, 0, 0, &[0xff], n, EditMode::Overwrite)
        .unwrap();
    let cost = h.summary(id).bytes;
    for _ in 0..3 {
        {
            let v = d.version();
            h.undo(&mut d, id, v)
        }
        .unwrap();
        assert_eq!(h.summary(id).bytes, cost);
        assert_eq!(d.defined_bytes(), 2);
        assert_eq!(d.editable_byte(1), None);
        {
            let v = d.version();
            h.redo(&mut d, id, v)
        }
        .unwrap();
        assert_eq!(h.summary(id).bytes, cost);
        assert_eq!(d.defined_bytes(), n);
        assert_eq!(d.editable_byte(n - 2), Some(0xff));
    }
    let mut b = Document::new_bin(EDIT_LIMIT, &[0]).unwrap();
    let bid = b.id();
    h.apply_pattern(&mut b, bid, 0, 0, &[1], EDIT_LIMIT, EditMode::Overwrite)
        .unwrap();
    h.apply_pattern(
        &mut b,
        bid,
        1,
        0,
        &[2],
        EDIT_LIMIT - n - 1024 * 1024,
        EditMode::Overwrite,
    )
    .unwrap();
    let prior = h.summary(id);
    assert!(prior.bytes < HISTORY_BYTES && prior.bytes > HISTORY_BYTES - 2 * 1024 * 1024);
    let r = h
        .apply_pattern(
            &mut b,
            bid,
            2,
            0,
            &[3],
            2 * 1024 * 1024,
            EditMode::Overwrite,
        )
        .unwrap();
    assert_eq!(r.evicted, 1);
    assert_eq!(h.summary(id).undo, 0);
    assert!(d.modified());
    let cost = h.summary(bid).bytes;
    h.undo(&mut b, bid, 3).unwrap();
    h.redo(&mut b, bid, 4).unwrap();
    assert_eq!(h.summary(bid).bytes, cost);
    h.forget(id);
    verify_text_hash(&path, &d);
    println!(
        "history prior {:?}, after {:?}; HEX {:?}; {}",
        prior,
        h.summary(bid),
        d.memory_usage(),
        rss()
    );
}
