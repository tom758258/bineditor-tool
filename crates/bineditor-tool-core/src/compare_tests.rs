use super::*;
use crate::test_support::{Temp, hex_record};
use search::test_reads::{self, Fault, State};

fn range(start: u64, end: u64) -> ByteRange {
    ByteRange::new(start, end).unwrap()
}
fn bin(t: &Temp, name: &str, bytes: &[u8], paged: bool) -> Document {
    let p = t.write(name, bytes);
    Document::open_limited(
        &p,
        OpenOptions::default(),
        &mut NoControl,
        Limits {
            edit: if paged { 0 } else { EDIT_LIMIT },
            work: HEX_WORK_BUDGET,
        },
    )
    .unwrap()
}
fn hex(t: &Temp, name: &str, bytes: &[(u16, u8)], read_only: bool) -> Document {
    let mut text = String::new();
    for &(at, b) in bytes {
        text.push_str(&hex_record(at, 0, &[b]));
    }
    text.push_str(":00000001FF\n");
    Document::open(
        t.write(name, text),
        OpenOptions {
            read_only,
            ..OpenOptions::default()
        },
    )
    .unwrap()
}
fn src(d: &Document, base: u64) -> CompareSource {
    d.compare_source(base).unwrap()
}
fn cmp(a: &Document, b: &Document) -> Comparison {
    compare(src(a, 0), src(b, 0), &mut NoControl).unwrap()
}
fn ranges(c: &Comparison) -> &[ByteRange] {
    c.first().map_or(&[], ComparePage::ranges)
}
fn pg(
    c: &Comparison,
    a: &Document,
    b: &Document,
    p: &ComparePage,
    dir: CompareDirection,
) -> Option<ComparePage> {
    c.page(src(a, 0), src(b, 0), p, dir, &mut NoControl)
        .unwrap()
}
fn paged_fixture(t: &Temp, n: usize, paged: bool) -> (Document, Document) {
    let a = vec![0; 2 * n];
    let b = (0..2 * n)
        .map(|i| if i % 2 == 0 { 255 } else { 0 })
        .collect::<Vec<_>>();
    (bin(t, "a.bin", &a, paged), bin(t, "b.bin", &b, paged))
}
fn hook(
    d: &Document,
    at: u64,
    fault: Option<Fault>,
    changes: Vec<(u64, u8)>,
    fail_action: Option<Box<dyn FnOnce()>>,
) {
    test_reads::set(State {
        path: d.source_opt().unwrap().path().to_owned(),
        at,
        fault,
        changes,
        reads: Vec::new(),
        fail_action,
    });
}
struct Track {
    log: Vec<Progress>,
    stop: Option<u64>,
    final_cancel: bool,
    change: Option<Box<dyn FnOnce()>>,
}
impl Track {
    fn new() -> Self {
        Self {
            log: vec![],
            stop: None,
            final_cancel: false,
            change: None,
        }
    }
}
impl Control for Track {
    fn progress(&mut self, p: Progress) {
        self.log.push(p);
    }
    fn cancelled(&mut self) -> bool {
        let final_check = self
            .log
            .last()
            .is_some_and(|p| p.stage == Stage::VerifySource && p.processed == 1);
        if final_check && let Some(action) = self.change.take() {
            action();
        }
        (self.final_cancel && final_check)
            || self.stop.is_some_and(|n| {
                self.log
                    .last()
                    .is_some_and(|p| p.stage == Stage::ReadRange && p.processed >= n)
            })
    }
}
fn edit(h: &mut History, d: &mut Document, at: u64, b: u8, mode: EditMode) {
    let (id, v) = (d.id(), d.version());
    h.type_byte(d, id, v, at, b, mode, 1).unwrap();
    h.break_group();
}
fn replay(h: &mut History, d: &mut Document, redo: bool) {
    let (id, v) = (d.id(), d.version());
    if redo {
        h.redo(d, id, v).unwrap();
    } else {
        h.undo(d, id, v).unwrap();
    }
}
#[test]
fn compare_all_storage_pairs_and_snapshots() {
    let t = Temp::new();
    let av = [0x10, 0x20, 0x30, 0x40, 0x50, 0x60];
    let bv = [0x10, 0xaa, 0xbb, 0x40, 0xff, 0x60];
    let mk = |prefix: &str, bytes: &[u8]| {
        let coords = bytes
            .iter()
            .enumerate()
            .map(|(i, b)| (i as u16, *b))
            .collect::<Vec<_>>();
        [
            bin(&t, &format!("{prefix}m.bin"), bytes, false),
            bin(&t, &format!("{prefix}p.bin"), bytes, true),
            hex(&t, &format!("{prefix}s.hex"), &coords, true),
            hex(&t, &format!("{prefix}e.hex"), &coords, false),
        ]
    };
    let aa = mk("a", &av);
    let bb = mk("b", &bv);
    for (i, a) in aa.iter().enumerate() {
        for (j, b) in bb.iter().enumerate() {
            assert_eq!(
                a.storage_kind(),
                [
                    StorageKind::Contiguous,
                    StorageKind::Paged,
                    StorageKind::Sparse,
                    StorageKind::Sparse
                ][i]
            );
            assert_eq!(
                b.storage_kind(),
                [
                    StorageKind::Contiguous,
                    StorageKind::Paged,
                    StorageKind::Sparse,
                    StorageKind::Sparse
                ][j]
            );
            let x = cmp(a, b);
            assert_eq!(x.total(), 2);
            assert_eq!(ranges(&x), [range(1, 3), range(4, 5)]);
            assert_eq!(ranges(&cmp(b, a)), ranges(&x));
            if i != j {
                assert_eq!(cmp(a, &aa[j]).total(), 0);
            } else {
                assert_eq!(
                    compare(src(a, 0), src(a, 0), &mut NoControl)
                        .unwrap_err()
                        .kind,
                    CompareFailureKind::InvalidRequest
                );
            }
        }
    }
}
#[test]
fn compare_alignment_identity_and_current_content() {
    let t = Temp::new();
    let a = bin(&t, "a.bin", &[0xaa, 0xff, 0xbb], false);
    let mut b = hex(&t, "b.hex", &[(0x1000, 0xaa), (0x1002, 0xbb)], false);
    assert_eq!(
        ranges(&cmp(&a, &b)),
        [range(0, 3), range(0x1000, 0x1001), range(0x1002, 0x1003)]
    );
    let check = |b: &Document| compare(src(&a, 0x1000), src(b, 0), &mut NoControl).unwrap();
    assert_eq!(ranges(&check(&b)), [range(0x1001, 0x1002)]);
    assert_eq!(
        ranges(&compare(src(&b, 0), src(&a, 0x1000), &mut NoControl).unwrap()),
        [range(0x1001, 0x1002)]
    );
    let mut h = History::default();
    edit(&mut h, &mut b, 0x1001, 0xff, EditMode::Overwrite);
    assert_eq!(check(&b).total(), 0);
    replay(&mut h, &mut b, false);
    assert_eq!(check(&b).total(), 1);
    replay(&mut h, &mut b, true);
    assert_eq!(check(&b).total(), 0);
    assert!(b.modified());
    assert!(b.compare_source(1).is_err());
    let m = src(&a, u64::MAX - 3).info();
    assert_eq!(m.aligned_bounds(), range(u64::MAX - 3, u64::MAX));
    assert_eq!(m.to_original(u64::MAX - 3), Some(0));
    assert_eq!(m.to_aligned(2), Some(u64::MAX - 1));
    assert_eq!(m.to_original(u64::MAX), None);
    assert_eq!(m.to_original(u64::MAX - 4), None);
    assert!(a.compare_source(u64::MAX - 2).is_err());
    assert_eq!(
        ranges(&compare(src(&a, u64::MAX - 3), src(&b, 0), &mut NoControl).unwrap()),
        [range(0x1000, 0x1003), range(u64::MAX - 3, u64::MAX)]
    );
    let copy = a.copy_reader().unwrap();
    assert_eq!(
        compare(src(&a, 0), src(&copy, 1), &mut NoControl)
            .unwrap_err()
            .kind,
        CompareFailureKind::InvalidRequest
    );
    drop(copy);
    let mut m = Document::open(a.source_opt().unwrap().path(), OpenOptions::default()).unwrap();
    assert_ne!(m.id(), a.id());
    assert_eq!(cmp(&a, &m).total(), 0);
    std::fs::write(a.source_opt().unwrap().path(), [9, 9, 9]).unwrap();
    assert_eq!(cmp(&a, &m).total(), 0);
    edit(&mut h, &mut m, 1, 0, EditMode::Overwrite);
    let summary = h.summary(m.id());
    let result = cmp(&a, &m);
    assert_eq!(ranges(&result), [range(1, 2)]);
    assert_eq!(summary, h.summary(m.id()));
    edit(&mut h, &mut m, 1, 0xff, EditMode::Overwrite);
    assert_eq!(cmp(&a, &m).total(), 0);
    assert_eq!(result.total(), 1);
}
#[test]
fn compare_page_roundtrips_and_boundaries() {
    let t = Temp::new();
    for n in [0, 1, 199, 200, 201, 399, 400, 401] {
        let (a, b) = paged_fixture(&t, n, false);
        let x = cmp(&a, &b);
        assert_eq!(x.total(), n as u64);
        if n == 0 {
            assert!(x.first().is_none());
            continue;
        }
        let want = (0..n)
            .map(|i| range(2 * i as u64, 2 * i as u64 + 1))
            .collect::<Vec<_>>();
        let mut current = x.first().unwrap();
        assert!(pg(&x, &a, &b, current, CompareDirection::Previous).is_none());
        assert_eq!(current.ranges(), &want[..n.min(200)]);
        let mut later = Vec::new();
        while let Some(p) = pg(&x, &a, &b, current, CompareDirection::Next) {
            let i = p.offset() as usize;
            assert_eq!(p.ranges(), &want[i..n.min(i + 200)]);
            later.push(p);
            current = later.last().unwrap();
        }
        if let Some(last) = later.last() {
            let mut back = pg(&x, &a, &b, last, CompareDirection::Previous);
            while let Some(p) = back {
                let i = p.offset() as usize;
                assert_eq!(p.ranges(), &want[i..n.min(i + 200)]);
                back = pg(&x, &a, &b, &p, CompareDirection::Previous);
            }
        }
        let another = cmp(&a, &b);
        assert_eq!(
            another
                .page(
                    src(&a, 0),
                    src(&b, 0),
                    x.first().unwrap(),
                    CompareDirection::Next,
                    &mut NoControl
                )
                .unwrap_err()
                .kind,
            CompareFailureKind::Stale
        );
    }
    for k in [512u64, PAGE_SIZE] {
        TEST_BLOCK.with(|v| v.set(Some(k)));
        let len = (4 * k + 1) as usize;
        let a = bin(&t, "a.bin", &vec![0; len], true);
        let mut bytes = vec![0; len];
        for base in [0, 2 * k] {
            for i in 0..199 {
                bytes[(base + 2 * i) as usize] = 255;
            }
            bytes[(base + k - 1) as usize] = 255;
            bytes[(base + k) as usize] = 255;
        }
        bytes[4 * k as usize] = 255;
        let b = bin(&t, "b.bin", &bytes, true);
        let x = cmp(&a, &b);
        assert_eq!(x.total(), 401);
        let p1 = x.first().unwrap();
        assert_eq!(p1.ranges()[199], range(k - 1, k + 1));
        let p2 = pg(&x, &a, &b, p1, CompareDirection::Next).unwrap();
        assert_eq!(p2.ranges()[199], range(3 * k - 1, 3 * k + 1));
        let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
        assert_eq!(p3.ranges(), [range(4 * k, 4 * k + 1)]);
        let back = pg(&x, &a, &b, &p3, CompareDirection::Previous).unwrap();
        assert_eq!(back.ranges(), p2.ranges());
        assert_eq!(
            pg(&x, &a, &b, &back, CompareDirection::Previous)
                .unwrap()
                .ranges(),
            p1.ranges()
        );
    }
    TEST_BLOCK.with(|v| v.set(None));
}
#[test]
fn compare_sparse_model_all_four_cell_pairs() {
    let t = Temp::new();
    let states = (0..81)
        .map(|n| {
            let mut n = n;
            let mut v = [None; 4];
            for p in &mut v {
                *p = match n % 3 {
                    0 => None,
                    1 => Some(0),
                    _ => Some(255),
                };
                n /= 3;
            }
            v
        })
        .collect::<Vec<_>>();
    let docs = states
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let bytes = s
                .iter()
                .enumerate()
                .filter_map(|(j, b)| b.map(|b| (j as u16, b)))
                .collect::<Vec<_>>();
            (
                hex(&t, &format!("a{i}.hex"), &bytes, i % 2 == 0),
                hex(&t, &format!("b{i}.hex"), &bytes, i % 2 != 0),
            )
        })
        .collect::<Vec<_>>();
    for block in [1, 3, 512] {
        TEST_BLOCK.with(|v| v.set(Some(block)));
        for (i, a) in states.iter().enumerate() {
            for (j, b) in states.iter().enumerate() {
                let mut expected: Vec<ByteRange> = vec![];
                for k in 0..4u64 {
                    if a[k as usize] != b[k as usize] {
                        if let Some(last) = expected.last_mut()
                            && last.end() == k
                        {
                            last.end = k + 1;
                        } else {
                            expected.push(range(k, k + 1));
                        }
                    }
                }
                let x = cmp(&docs[i].0, &docs[j].1);
                assert_eq!(ranges(&x), expected, "pair {i}/{j} block {block}");
                assert_eq!(x.total(), expected.len() as u64);
            }
        }
    }
    TEST_BLOCK.with(|v| v.set(None));
}
#[test]
fn compare_single_side_actual_reads_short_and_faults() {
    let t = Temp::new();
    let len = 2 * PAGE_SIZE + 17;
    let a = bin(&t, "a.bin", &vec![0; len as usize], true);
    let b = bin(&t, "empty.bin", &[], false);
    for fault in [
        None,
        Some(Fault::Short(4097)),
        Some(Fault::InterruptOnce),
        Some(Fault::Eof),
        Some(Fault::Read),
        Some(Fault::Seek),
    ] {
        for swapped in [false, true] {
            hook(&a, PAGE_SIZE, fault.clone(), vec![], None);
            let mut control = Track::new();
            let result = if swapped {
                compare(src(&b, 0), src(&a, 0), &mut control)
            } else {
                compare(src(&a, 0), src(&b, 0), &mut control)
            };
            let log = test_reads::take().reads;
            if matches!(fault, Some(Fault::Eof | Fault::Read | Fault::Seek)) {
                let f = result.unwrap_err();
                assert_eq!(
                    f.primary.unwrap().side,
                    Some(if swapped {
                        CompareSide::B
                    } else {
                        CompareSide::A
                    })
                );
                assert_eq!(f.reopen, [false, false]);
                assert!(!f.discard);
                assert_eq!(
                    log.iter().map(|(_, _, n)| *n as u64).sum::<u64>(),
                    PAGE_SIZE
                );
            } else {
                let x = result.unwrap();
                assert_eq!(ranges(&x), [range(0, len)]);
                let mut next = 0;
                for (_, at, n) in log {
                    assert_eq!(next, at);
                    assert!(n as u64 <= PAGE_SIZE);
                    next += n as u64;
                }
                assert_eq!(next, len);
                assert!(control.log.iter().any(|p| p.stage == Stage::ReadRange
                    && p.processed == len
                    && p.total == Some(len)));
            }
        }
    }
    assert_eq!(ranges(&cmp(&a, &b)), [range(0, len)]);
    assert_eq!(a.read_stats(), ReadStats::default());
}
#[test]
fn compare_source_checks_after_final_callback_and_primary_error() {
    for swapped in [false, true] {
        for both in [false, true] {
            let t = Temp::new();
            let (a, b) = paged_fixture(&t, 401, true);
            let ap = a.source_opt().unwrap().path().to_owned();
            let bp = b.source_opt().unwrap().path().to_owned();
            let mut c = Track::new();
            c.final_cancel = true;
            c.change = Some(Box::new(move || {
                std::fs::write(&bp, [1]).unwrap();
                if both {
                    std::fs::write(&ap, [2]).unwrap();
                }
            }));
            let f = if swapped {
                compare(src(&b, 0), src(&a, 0), &mut c)
            } else {
                compare(src(&a, 0), src(&b, 0), &mut c)
            }
            .unwrap_err();
            assert_eq!(
                f.reopen,
                if both {
                    [true, true]
                } else if swapped {
                    [true, false]
                } else {
                    [false, true]
                }
            );
            assert!(f.discard);
            assert!(f.verification.iter().any(Option::is_some));
        }
    }
    for swapped in [false, true] {
        let t = Temp::new();
        let (a, b) = paged_fixture(&t, 401, true);
        let bp = b.source_opt().unwrap().path().to_owned();
        hook(
            &a,
            0,
            Some(Fault::Read),
            vec![],
            Some(Box::new(move || std::fs::write(bp, [1]).unwrap())),
        );
        let f = if swapped {
            compare(src(&b, 0), src(&a, 0), &mut NoControl)
        } else {
            compare(src(&a, 0), src(&b, 0), &mut NoControl)
        }
        .unwrap_err();
        test_reads::take();
        assert!(matches!(f.primary.unwrap().error, Error::Io { .. }));
        assert_eq!(
            f.reopen,
            if swapped {
                [true, false]
            } else {
                [false, true]
            }
        );
        assert!(f.verification[if swapped { 0 } else { 1 }].is_some());
    }
}
#[test]
fn compare_page_contradictions_and_recovery() {
    // Alter actual scan input without changing the verified file metadata.
    let t = Temp::new();
    for (changes, n) in [
        (vec![(400, 0)], 201usize),
        (vec![(399, 255)], 201),
        (vec![(800, 0)], 401),
        (vec![(802, 255)], 401),
    ] {
        let (a, b) = paged_fixture(&t, n, true);
        let x = cmp(&a, &b);
        hook(&b, 0, None, changes.clone(), None);
        let p = x.page(
            src(&a, 0),
            src(&b, 0),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut NoControl,
        );
        test_reads::take();
        // With 401 segments, the whole remaining tiny window is read in this
        // call. A removed final segment therefore contradicts the count.
        if changes[0].0 == 802 {
            assert!(p.is_ok());
            continue;
        }
        let f = p.unwrap_err();
        assert_eq!(f.kind, CompareFailureKind::Contradiction);
        assert_eq!(f.reopen, [true, true]);
        assert!(x.invalidated());
        assert_eq!(
            x.page(
                src(&a, 0),
                src(&b, 0),
                x.first().unwrap(),
                CompareDirection::Next,
                &mut NoControl
            )
            .unwrap_err()
            .kind,
            CompareFailureKind::Stale
        );
        assert_eq!(cmp(&a, &b).total(), n as u64);
    }
    let (a, b) = paged_fixture(&t, 201, true);
    let x = cmp(&a, &b);
    let p = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
    hook(&b, 0, None, vec![(0, 0), (1, 255)], None);
    let e = x
        .page(
            src(&a, 0),
            src(&b, 0),
            &p,
            CompareDirection::Previous,
            &mut NoControl,
        )
        .unwrap_err();
    test_reads::take();
    assert_eq!(e.kind, CompareFailureKind::Contradiction);
    let x = cmp(&a, &b);
    let mut cancel = Track::new();
    cancel.stop = Some(1);
    assert!(matches!(
        x.page(
            src(&a, 0),
            src(&b, 0),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut cancel
        )
        .unwrap_err()
        .primary
        .unwrap()
        .error,
        Error::Cancelled
    ));
    assert!(!x.invalidated());
    assert!(pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).is_some());
}
#[test]
fn compare_progress_large_span_cache_and_budget() {
    let t = Temp::new();
    let a = bin(&t, "a.bin", &vec![0; (8 * PAGE_SIZE + 17) as usize], true);
    let b = hex(&t, "b.hex", &[(0, 0), (2, 255)], true);
    let mut a = a;
    for n in 0..8 {
        a.read_range(range(n * PAGE_SIZE, n * PAGE_SIZE + 1))
            .unwrap();
    }
    a.read_range(range(0, 1)).unwrap();
    let before = a.read_stats();
    let mut control = Track::new();
    let x = compare(src(&a, 0), src(&b, 0), &mut control).unwrap();
    assert_eq!(x.total(), 1);
    assert_eq!(ranges(&x), [range(1, 8 * PAGE_SIZE + 17)]);
    assert_eq!(a.read_stats(), before);
    let data = control
        .log
        .iter()
        .filter(|p| p.stage == Stage::ReadRange)
        .collect::<Vec<_>>();
    assert!(data.windows(2).all(|w| w[0].processed <= w[1].processed));
    assert_eq!(data.last().unwrap().total, Some(8 * PAGE_SIZE + 19));
    assert_eq!(data.last().unwrap().processed, 8 * PAGE_SIZE + 19);
    a.read_range(range(8 * PAGE_SIZE, 8 * PAGE_SIZE + 17))
        .unwrap();
    assert_eq!(a.read_stats().cached_bytes, 7 * PAGE_SIZE + 17);
    assert_eq!(a.read_stats().page_reads, 9);
    a.read_range(range(0, 1)).unwrap();
    assert_eq!(a.read_stats().page_reads, 9);
    a.read_range(range(PAGE_SIZE, PAGE_SIZE + 1)).unwrap();
    assert_eq!(a.read_stats().page_reads, 10);
    for limit in [1, 4096] {
        Budget::test_limit_after(0, limit);
        let e = compare(src(&a, 0), src(&b, 0), &mut NoControl).unwrap_err();
        assert!(matches!(
            e.primary.unwrap().error,
            Error::ResourceLimit { .. }
        ));
        assert_eq!(e.reopen, [false, false]);
        assert!(!e.discard);
    }
    assert_eq!(cmp(&a, &b).total(), 1);
}
#[test]
fn compare_exact_terminal_tail_extra_and_reverse_boundary() {
    let t = Temp::new();
    let a = bin(&t, "a.bin", &vec![0; 404], true);
    let mut bytes = (0..402)
        .map(|i| if i % 2 == 0 { 255 } else { 0 })
        .collect::<Vec<_>>();
    bytes.extend([0, 0]);
    let b = bin(&t, "b.bin", &bytes, true);
    let x = cmp(&a, &b);
    hook(&b, 0, None, vec![(402, 255)], None);
    let f = x
        .page(
            src(&a, 0),
            src(&b, 0),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut NoControl,
        )
        .unwrap_err();
    test_reads::take();
    assert_eq!(f.kind, CompareFailureKind::Contradiction);
    assert_eq!(f.reopen, [true, true]);
    // Reverse middle page reaches actual beginning with exactly 200 segments
    // despite the original result promising another 200-segment page.
    let (a, b) = paged_fixture(&t, 401, true);
    let x = cmp(&a, &b);
    let second = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
    let third = pg(&x, &a, &b, &second, CompareDirection::Next).unwrap();
    hook(&b, 0, None, (0..200).map(|i| (2 * i, 0)).collect(), None);
    let f = x
        .page(
            src(&a, 0),
            src(&b, 0),
            &third,
            CompareDirection::Previous,
            &mut NoControl,
        )
        .unwrap_err();
    test_reads::take();
    assert_eq!(f.kind, CompareFailureKind::Contradiction);
}
#[test]
fn compare_invalidation_for_unread_side_and_reopen_attribution() {
    let t = Temp::new();
    let (a, b) = paged_fixture(&t, 201, true);
    let mem = bin(&t, "mem.bin", &vec![0; 402], false);
    let x = cmp(&mem, &b);
    hook(&b, 0, None, vec![(400, 0)], None);
    let f = x
        .page(
            src(&mem, 0),
            src(&b, 0),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut NoControl,
        )
        .unwrap_err();
    test_reads::take();
    assert_eq!(f.reopen, [false, true]);
    let x = cmp(&b, &mem);
    hook(&b, 0, None, vec![(400, 0)], None);
    let f = x
        .page(
            src(&b, 0),
            src(&mem, 0),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut NoControl,
        )
        .unwrap_err();
    test_reads::take();
    assert_eq!(f.reopen, [true, false]);
    // A legal intermediate page lies entirely below the paged B's base;
    // final source verification must still detect B changing.
    let low = hex(
        &t,
        "low.hex",
        &(0..601).map(|i| (2 * i, 255)).collect::<Vec<_>>(),
        true,
    );
    let x = compare(src(&low, 0), src(&a, 10 * PAGE_SIZE), &mut NoControl).unwrap();
    let path = a.source_opt().unwrap().path().to_owned();
    hook(&a, 0, None, vec![], None);
    let mut c = Track::new();
    c.change = Some(Box::new(move || std::fs::write(path, [1]).unwrap()));
    let f = x
        .page(
            src(&low, 0),
            src(&a, 10 * PAGE_SIZE),
            x.first().unwrap(),
            CompareDirection::Next,
            &mut c,
        )
        .unwrap_err();
    let reads = test_reads::take().reads;
    assert!(reads.is_empty());
    assert_eq!(f.reopen, [false, true]);
    assert!(x.invalidated());
}
#[test]
fn compare_cancel_and_source_failure_all_directions() {
    let t = Temp::new();
    let (a, b) = paged_fixture(&t, 401, true);
    let x = cmp(&a, &b);
    let p2 = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
    for (current, dir) in [
        (x.first().unwrap(), CompareDirection::Next),
        (&p2, CompareDirection::Previous),
    ] {
        for stop in [0, 1] {
            let mut c = Track::new();
            c.stop = Some(stop);
            let f = x
                .page(src(&a, 0), src(&b, 0), current, dir, &mut c)
                .unwrap_err();
            assert!(matches!(f.primary.unwrap().error, Error::Cancelled));
            assert!(!f.discard);
            assert_eq!(f.reopen, [false, false]);
        }
        assert!(pg(&x, &a, &b, current, dir).is_some());
    }
    let ap = a.source_opt().unwrap().path().to_owned();
    let bp = b.source_opt().unwrap().path().to_owned();
    std::fs::write(ap, [0]).unwrap();
    std::fs::write(bp, [0]).unwrap();
    let f = compare(src(&a, 0), src(&b, 0), &mut NoControl).unwrap_err();
    assert_eq!(f.reopen, [true, true]);
    assert_eq!(f.primary.unwrap().side, Some(CompareSide::A));
    assert!(f.verification[1].is_some());
}
#[test]
fn compare_retained_middle_page_detects_changed_ranges() {
    let t = Temp::new();
    let (a, b) = paged_fixture(&t, 401, true);
    let x = cmp(&a, &b);
    let p2 = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
    let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
    assert_eq!(p2.round(), x.round());
    // Same count, different boundary inside the already retained middle page.
    hook(
        &b,
        0,
        None,
        vec![(402, 0), (403, 255), (404, 0), (405, 255)],
        None,
    );
    let f = x
        .page_checked(
            src(&a, 0),
            src(&b, 0),
            &p3,
            CompareDirection::Previous,
            Some(&p2),
            &mut NoControl,
        )
        .unwrap_err();
    test_reads::take();
    assert_eq!(f.kind, CompareFailureKind::Contradiction);
    assert_eq!(f.reopen, [true, true]);
}
#[test]
fn compare_empty_anchor_and_unnamed_length_replay() {
    let t = Temp::new();
    let a = bin(&t, "empty.bin", &[], false);
    let mut b = hex(&t, "b.hex", &[(0x1000, 0xff), (0x1002, 0x00)], false);
    let mut h = History::default();
    assert_eq!(
        ranges(&cmp(&a, &b)),
        [range(0x1000, 0x1001), range(0x1002, 0x1003)]
    );
    let (id, v) = (b.id(), b.version());
    let bounds = b.bounds();
    h.apply_resize(&mut b, id, v, EditRequest::Delete(bounds))
        .unwrap();
    assert_eq!(b.append_address(), 0x1000);
    assert!(b.bounds().is_empty());
    assert!(b.first_address().is_none() && b.last_address().is_none());
    assert_eq!(cmp(&a, &b).total(), 0);
    replay(&mut h, &mut b, false);
    assert_eq!(cmp(&a, &b).total(), 2);
    replay(&mut h, &mut b, true);
    assert_eq!(cmp(&a, &b).total(), 0);
    let mut d = Document::new_bin(10, &[0]).unwrap();
    let e = bin(&t, "other.bin", &[0; 10], false);
    let other = bin(&t, "third.bin", &[0, 0, 0, 0, 0, 1, 0, 0, 0, 0], false);
    assert_eq!(cmp(&d, &e).total(), 0);
    assert_eq!(ranges(&cmp(&e, &other)), [range(5, 6)]);
    edit(&mut h, &mut d, 5, 0x22, EditMode::Insert);
    assert_eq!(ranges(&cmp(&e, &d)), [range(5, 6), range(10, 11)]);
    let (id, v) = (d.id(), d.version());
    h.apply_resize(&mut d, id, v, EditRequest::Delete(range(5, 6)))
        .unwrap();
    assert_eq!(cmp(&e, &d).total(), 0);
    replay(&mut h, &mut d, false);
    assert_eq!(cmp(&e, &d).total(), 2);
    replay(&mut h, &mut d, true);
    assert_eq!(cmp(&e, &d).total(), 0);
    assert_eq!(ranges(&cmp(&e, &other)), [range(5, 6)]);
}
#[test]
fn compare_resource_rejections_and_synthetic_count_overflow() {
    let t = Temp::new();
    let a = hex(&t, "a.hex", &[(0, 0), (2, 255)], true);
    let b = bin(&t, "b.bin", &[0; 3], false);
    for limit in [1, 16] {
        // After the page reserve, the next real budget is the sparse fragment
        // builder. Limit that constructor rather than faking a final error.
        Budget::test_limit_after(1, limit);
        let f = compare(src(&a, 0), src(&b, 0), &mut NoControl).unwrap_err();
        assert!(matches!(
            f.primary.unwrap().error,
            Error::ResourceLimit { .. }
        ));
        assert_eq!(f.reopen, [false, false]);
    }
    assert_eq!(ranges(&cmp(&a, &b)), [range(1, 3)]);
    let mut impossible = src(&a, 0);
    impossible.info.defined = u64::MAX;
    let f = compare(impossible, src(&b, 0), &mut NoControl).unwrap_err();
    assert!(matches!(f.primary.unwrap().error, Error::Overflow));
    let sources = [src(&a, 0), src(&b, 0)];
    for count in [u32::MAX as u64, u64::MAX] {
        let cursor = Cursor::new(Geometry { sources: &sources }, 0, false, None).unwrap();
        let mut scan = Scan {
            ranges: vec![],
            proofs: vec![],
            cursor,
            pending_enter: None,
            count,
            frontier: 0,
            pending: Some(range(0, 1)),
            processed: 0,
            reverse: false,
            limit: 0,
            expected: None,
            contradiction: false,
        };
        if count == u64::MAX {
            assert!(matches!(scan.finish_run(), Err(Error::Overflow)));
        } else {
            scan.finish_run().unwrap();
            assert_eq!(scan.count, u32::MAX as u64 + 1);
        }
    }
}
#[test]
fn compare_cancel_between_opens_and_known_invalid() {
    let t = Temp::new();
    let (mut a, b) = paged_fixture(&t, 401, true);
    struct Between {
        n: usize,
        path: std::path::PathBuf,
    }
    impl Control for Between {
        fn cancelled(&mut self) -> bool {
            self.n += 1;
            if self.n == 3 {
                std::fs::write(&self.path, [42]).unwrap();
            }
            self.n >= 3
        }
    }
    let mut c = Between {
        n: 0,
        path: b.source_opt().unwrap().path().to_owned(),
    };
    let f = compare(src(&a, 0), src(&b, 0), &mut c).unwrap_err();
    assert_eq!(f.reopen, [false, true]);
    assert!(f.verification[1].is_some());
    let path = a.source_opt().unwrap().path().to_owned();
    std::fs::write(path, [1]).unwrap();
    assert!(a.read_range(range(0, 1)).is_err());
    assert!(a.source_invalid());
    let f = compare(src(&a, 9), src(&b, 0), &mut NoControl).unwrap_err();
    assert_eq!(f.reopen, [true, true]);
    assert_eq!(f.primary.unwrap().side, Some(CompareSide::A));
    assert!(f.verification[1].is_some());
}
#[test]
fn compare_real_read_union_for_overlapping_and_disjoint_sources() {
    let t = Temp::new();
    let n = PAGE_SIZE + 17;
    let a = bin(&t, "a.bin", &vec![0; n as usize], true);
    let b = bin(&t, "b.bin", &vec![0; n as usize], true);
    for base in [0, 17, n, n + 1] {
        for swapped in [false, true] {
            hook(&a, 0, None, vec![], None);
            let x = if swapped {
                compare(src(&b, base), src(&a, 0), &mut NoControl)
            } else {
                compare(src(&a, 0), src(&b, base), &mut NoControl)
            }
            .unwrap();
            let reads = test_reads::take().reads;
            for d in [&a, &b] {
                let mut cursor = 0;
                for (_, at, len) in reads
                    .iter()
                    .filter(|(p, _, _)| p == d.source_opt().unwrap().path())
                {
                    assert_eq!(*at, cursor);
                    assert!(*len as u64 <= PAGE_SIZE);
                    cursor += *len as u64;
                }
                assert_eq!(cursor, n);
            }
            let expected = if base == 0 {
                vec![]
            } else if base < n {
                vec![range(0, base), range(n, n + base)]
            } else if base == n {
                vec![range(0, 2 * n)]
            } else {
                vec![range(0, n), range(base, base + n)]
            };
            assert_eq!(ranges(&x), expected);
        }
    }
    let s = hex(&t, "s.hex", &[(1, 0), (65535, 255)], true);
    hook(&a, 0, None, vec![], None);
    let x = cmp(&s, &a);
    let reads = test_reads::take().reads;
    assert_eq!(ranges(&x), [range(0, 1), range(2, n)]);
    assert_eq!(reads.iter().map(|(_, _, n)| *n as u64).sum::<u64>(), n);
    // Repeated Interrupted reads are cancellable at the same fill checkpoint.
    struct Count(usize);
    impl Control for Count {
        fn cancelled(&mut self) -> bool {
            self.0 += 1;
            self.0 >= 40
        }
    }
    hook(&a, 0, Some(Fault::InterruptAlways), vec![], None);
    let f = compare(src(&a, 0), src(&b, 0), &mut Count(0)).unwrap_err();
    let reads = test_reads::take().reads;
    assert!(reads.is_empty());
    assert!(matches!(f.primary.unwrap().error, Error::Cancelled));
    assert_eq!(f.reopen, [false, false]);
    assert_eq!(cmp(&a, &b).total(), 0);
}
#[test]
fn compare_long_segment_and_sparse_page_boundaries() {
    let t = Temp::new();
    let k = 512;
    TEST_BLOCK.with(|v| v.set(Some(k)));
    let mut bytes = vec![0; (4 * k + 1) as usize];
    for i in 0..199 {
        bytes[2 * i] = 255;
    }
    for byte in &mut bytes[(k - 1) as usize..(3 * k + 1) as usize] {
        *byte = 255;
    }
    bytes[4 * k as usize] = 255;
    let a = bin(&t, "a.bin", &vec![0; bytes.len()], true);
    let b = bin(&t, "b.bin", &bytes, true);
    let x = cmp(&a, &b);
    assert_eq!(x.total(), 201);
    assert_eq!(x.first().unwrap().ranges()[199], range(k - 1, 3 * k + 1));
    let p = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
    assert_eq!(p.ranges(), [range(4 * k, 4 * k + 1)]);
    assert_eq!(
        pg(&x, &a, &b, &p, CompareDirection::Previous)
            .unwrap()
            .ranges(),
        x.first().unwrap().ranges()
    );
    let defs = bytes
        .iter()
        .enumerate()
        .filter_map(|(i, b)| (*b != 0).then_some((i as u16, *b)))
        .collect::<Vec<_>>();
    let za = defs.iter().map(|(i, _)| (*i, 0)).collect::<Vec<_>>();
    let a = hex(&t, "a.hex", &za, true);
    let b = hex(&t, "b.hex", &defs, false);
    let y = cmp(&a, &b);
    assert_eq!(ranges(&y), ranges(&x));
    let p = pg(&y, &a, &b, y.first().unwrap(), CompareDirection::Next).unwrap();
    assert_eq!(p.ranges(), [range(4 * k, 4 * k + 1)]);
    assert_eq!(
        pg(&y, &a, &b, &p, CompareDirection::Previous)
            .unwrap()
            .ranges(),
        y.first().unwrap().ranges()
    );
    TEST_BLOCK.with(|v| v.set(None));
}
#[test]
fn compare_ambiguous_contradiction_respects_resident_sources() {
    let t = Temp::new();
    let (m, p) = paged_fixture(&t, 201, true);
    let mem = bin(&t, "mem.bin", &[0; 402], false);
    let defs = (0..402).map(|i| (i, 0)).collect::<Vec<_>>();
    let s = hex(&t, "s.hex", &defs, true);
    let e = hex(&t, "e.hex", &defs, false);
    for resident in [&mem, &s, &e] {
        for swapped in [false, true] {
            let (a, b) = if swapped {
                (&p, resident)
            } else {
                (resident, &p)
            };
            let x = cmp(a, b);
            assert_eq!(x.total(), 201);
            hook(&p, 0, None, vec![(400, 0)], None);
            let f = x
                .page(
                    src(a, 0),
                    src(b, 0),
                    x.first().unwrap(),
                    CompareDirection::Next,
                    &mut NoControl,
                )
                .unwrap_err();
            test_reads::take();
            assert_eq!(f.kind, CompareFailureKind::Contradiction);
            assert_eq!(
                f.reopen,
                if swapped {
                    [true, false]
                } else {
                    [false, true]
                }
            );
        }
    }
    let altered = bin(&t, "altered.bin", &[0; 402], false);
    let initial = bin(
        &t,
        "initial.bin",
        &(0..402)
            .map(|i| if i % 2 == 0 { 255 } else { 0 })
            .collect::<Vec<_>>(),
        false,
    );
    let x = cmp(&mem, &initial);
    // Test-only reader substitution: retain valid request and identity but
    // simulate contradictory source bytes at the scan boundary.
    let mut changed = src(&initial, 0);
    changed.data = altered.search_source();
    let f = x
        .page(
            src(&mem, 0),
            changed,
            x.first().unwrap(),
            CompareDirection::Next,
            &mut NoControl,
        )
        .unwrap_err();
    assert_eq!(f.kind, CompareFailureKind::Contradiction);
    assert_eq!(f.reopen, [false, false]);
    assert!(x.invalidated());
    assert_eq!(cmp(&mem, &initial).total(), 201);
    assert_eq!(m.defined_bytes(), 402);
}

#[test]
fn compare_rejects_invalid_page_parameters_before_reading() {
    struct NoCallbacks;
    impl Control for NoCallbacks {
        fn cancelled(&mut self) -> bool {
            panic!("invalid request reached work")
        }
        fn progress(&mut self, _: Progress) {
            panic!("invalid request reached work")
        }
    }
    let t = Temp::new();
    let (a, b) = paged_fixture(&t, 401, true);
    let x = cmp(&a, &b);
    let p1 = x.first().unwrap();
    let p2 = pg(&x, &a, &b, p1, CompareDirection::Next).unwrap();
    let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
    let other = cmp(&a, &b);
    let reject = |page: &ComparePage, dir, target: Option<&ComparePage>, kind| {
        let result = match target {
            None => x.page(src(&a, 0), src(&b, 0), page, dir, &mut NoCallbacks),
            Some(target) => x.page_checked(
                src(&a, 0),
                src(&b, 0),
                page,
                dir,
                Some(target),
                &mut NoCallbacks,
            ),
        };
        let f = result.unwrap_err();
        assert_eq!(f.kind, kind);
        assert_eq!(f.reopen, [false, false]);
        assert!(!f.discard && !x.invalidated());
    };
    use CompareDirection::{Next, Previous};
    use CompareFailureKind::{InvalidRequest, Stale};
    hook(&a, 0, None, vec![], None);
    for (p, dir) in [(p1, Previous), (&p3, Next)] {
        assert!(
            x.page(src(&a, 0), src(&b, 0), p, dir, &mut NoCallbacks)
                .unwrap()
                .is_none()
        );
        reject(p, dir, Some(other.first().unwrap()), Stale);
        reject(p, dir, Some(p), InvalidRequest);
    }
    // Test-only broken cursor shapes in both current and retained arguments.
    // They must reject before scanning rather than reopen a valid P pair.
    for (page, dir, target, known_dir) in [
        (p1, Next, &p2, Previous),
        (&p2, Previous, &p3, Previous),
        (&p2, Next, p1, Next),
        (&p3, Previous, &p2, Next),
    ] {
        for problem in 0..8 {
            let mut invalid = ComparePage {
                proofs: page.proofs.clone(),
                round: page.round,
                offset: page.offset,
                ranges: page.ranges.clone(),
            };
            match problem {
                0 => invalid.ranges[0].end = invalid.ranges[0].start,
                1 => {
                    invalid.ranges[0].end = invalid.ranges[0].start.saturating_sub(1);
                    if invalid.ranges[0].start == 0 {
                        invalid.ranges[0].start = 1;
                    }
                }
                2 => invalid.ranges[0] = range(10_000, 10_001),
                3 => {
                    if invalid.ranges.len() > 1 {
                        invalid.ranges[1] = invalid.ranges[0];
                    } else {
                        invalid.offset += 1;
                    }
                }
                4 => {
                    if invalid.ranges.len() > 1 {
                        invalid.ranges.swap(0, 1);
                    } else {
                        invalid.ranges.clear();
                    }
                }
                5 => {
                    if invalid.ranges.len() > 1 {
                        invalid.ranges[0].end = invalid.ranges[1].start;
                    } else {
                        invalid.ranges[0] = range(0, 1);
                    }
                }
                6 => invalid.offset = x.total(),
                _ => {
                    invalid.ranges.pop();
                }
            }
            reject(&invalid, dir, None, InvalidRequest);
            reject(target, known_dir, Some(&invalid), InvalidRequest);
        }
    }
    // A valid-looking first page with wrong ranges must not be silently
    // replaced by the original. A later page touching the next known page
    // is also an invalid request, not a source contradiction.
    let mut wrong_first = ComparePage {
        proofs: p1.proofs.clone(),
        round: p1.round,
        offset: 0,
        ranges: p1.ranges.clone(),
    };
    wrong_first.ranges[199] = range(399, 400);
    reject(&wrong_first, Next, None, InvalidRequest);
    reject(&p2, Previous, Some(&wrong_first), InvalidRequest);
    let mut touching = ComparePage {
        proofs: p2.proofs.clone(),
        round: p2.round,
        offset: p2.offset,
        ranges: p2.ranges.clone(),
    };
    touching.ranges[199].end = p3.ranges[0].start;
    reject(&p3, Previous, Some(&touching), InvalidRequest);
    reject(other.first().unwrap(), Next, None, Stale);
    assert!(test_reads::take().reads.is_empty());
    // Recovery and legitimate retained target in both directions.
    for (p, dir, target) in [(p1, Next, &p2), (&p2, Previous, p1), (&p2, Next, &p3)] {
        assert_eq!(
            x.page_checked(src(&a, 0), src(&b, 0), p, dir, Some(target), &mut NoControl)
                .unwrap()
                .unwrap()
                .ranges(),
            target.ranges()
        );
    }
    // A valid request with contradictory data still invalidates the P pair.
    hook(&b, 0, None, vec![(800, 0)], None);
    let f = x
        .page(src(&a, 0), src(&b, 0), &p2, Next, &mut NoControl)
        .unwrap_err();
    test_reads::take();
    assert_eq!(f.kind, CompareFailureKind::Contradiction);
    assert_eq!(f.reopen, [true, true]);
    assert!(x.invalidated());
    assert_eq!(
        x.page(src(&a, 0), src(&b, 0), &p2, Next, &mut NoCallbacks)
            .unwrap_err()
            .kind,
        Stale
    );
    assert_eq!(cmp(&a, &b).total(), 401);
}

#[test]
fn compare_later_page_cannot_reenter_retained_first_page() {
    let t = Temp::new();
    // First page's valid segments have widely spaced gaps. If a changed
    // byte stream subsequently removes the middle page and adds differences
    // inside that retained first page, reverse scanning can still collect
    // 200 complete ranges before the actual low boundary.
    TEST_BLOCK.with(|v| v.set(Some(512)));
    let a = bin(&t, "a.bin", &vec![0; 6002], true);
    let mut data = vec![0; 6002];
    for i in 0..200 {
        data[16 * i] = 255;
        data[4000 + 2 * i] = 255;
    }
    data[6000] = 255;
    let b = bin(&t, "b.bin", &data, true);
    let x = cmp(&a, &b);
    assert_eq!(x.total(), 401);
    let p1 = x.first().unwrap();
    let p2 = pg(&x, &a, &b, p1, CompareDirection::Next).unwrap();
    let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
    assert_eq!(p1.ranges().last().unwrap(), &range(3184, 3185));
    assert_eq!(
        pg(&x, &a, &b, &p3, CompareDirection::Previous)
            .unwrap()
            .ranges(),
        p2.ranges()
    );
    let changes = (0..200)
        .flat_map(|i| [(4000 + 2 * i, 0), (16 * i + 2, 255)])
        .collect();
    hook(&b, 0, None, changes, None);
    let f = x
        .page(
            src(&a, 0),
            src(&b, 0),
            &p3,
            CompareDirection::Previous,
            &mut NoControl,
        )
        .unwrap_err();
    let reads = test_reads::take().reads;
    assert!(
        reads.iter().all(|(_, at, _)| *at > 0),
        "contradiction known before lower endpoint"
    );
    assert_eq!(f.kind, CompareFailureKind::Contradiction);
    assert_eq!(f.reopen, [true, true]);
    assert!(x.invalidated());
    assert_eq!(cmp(&a, &b).total(), 401);
    TEST_BLOCK.with(|v| v.set(None));
}

// An independent greedy Byte oracle over very small address unions. This
// checks the shared geometry without using the production span merger or
// its capacity formula. Endpoints remain half-open.
#[test]
fn compare_domain_capacity_matches_byte_oracle_and_u64_edges() {
    for a0 in 0..=6 {
        for a1 in a0..=6 {
            for b0 in 0..=6 {
                for b1 in b0..=6 {
                    let d = Domain::new(range(a0, a1), range(b0, b1));
                    let available = |at: u64| (a0 <= at && at < a1) || (b0 <= at && at < b1);
                    for low in 0..=6 {
                        for high in low..=6 {
                            let mut n = 0u128;
                            let mut previous: Option<u64> = None;
                            for at in low..high {
                                if available(at) && previous.is_none_or(|last| last + 1 < at) {
                                    n += 1;
                                    previous = Some(at);
                                }
                            }
                            assert_eq!(d.capacity(range(low, high)), n);
                            assert_eq!(
                                d.contains(range(low, high)),
                                low < high && (low..high).all(available)
                            );
                        }
                    }
                    let anchors: Vec<Option<ByteRange>> = std::iter::once(None)
                        .chain(
                            (0..6)
                                .filter(|&at| available(at))
                                .map(|at| Some(range(at, at + 1))),
                        )
                        .collect();
                    for &left in &anchors {
                        for &right in &anchors {
                            let ordered = match (left, right) {
                                (Some(l), Some(r)) => l.end() < r.start(),
                                _ => true,
                            };
                            let mut n = 0;
                            let mut previous: Option<u64> = None;
                            if ordered {
                                for at in 0..6 {
                                    if available(at)
                                        && left.is_none_or(|l| at > l.end())
                                        && right.is_none_or(|r| at + 1 < r.start())
                                        && previous.is_none_or(|last| last + 1 < at)
                                    {
                                        n += 1;
                                        previous = Some(at);
                                    }
                                }
                            }
                            for missing in 0..=4 {
                                assert_eq!(
                                    d.missing_fit(left, right, missing),
                                    ordered && missing <= n
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    let max = u64::MAX;
    let d = Domain::new(range(0, max - 1), range(max - 1, max));
    assert!(d.contains(range(0, max)));
    assert_eq!(d.capacity(range(0, max)), u128::from(max.div_ceil(2)));
    assert!(d.missing_fit(None, None, max.div_ceil(2)));
    assert!(!d.missing_fit(None, None, max.div_ceil(2) + 1));
    assert!(!d.missing_fit(Some(range(max - 1, max)), None, 1));
    assert!(!d.missing_fit(None, Some(range(0, 1)), 1));
    // Synthetic high ordinal, actual feasible range. No fake tiny source
    // or attempt to allocate several GiB just to test checked page arithmetic.
    let offset = (u32::MAX as u64 / 200 + 1) * 200;
    let total = offset + 201;
    let d = Domain::new(range(0, 2 * total), range(0, 0));
    let first = ComparePage {
        proofs: vec![],
        round: 1,
        offset: 0,
        ranges: (0..200).map(|i| range(2 * i, 2 * i + 1)).collect(),
    };
    let middle = ComparePage {
        proofs: vec![],
        round: 1,
        offset,
        ranges: (offset..offset + 200)
            .map(|i| range(2 * i, 2 * i + 1))
            .collect(),
    };
    let last = ComparePage {
        proofs: vec![],
        round: 1,
        offset: offset + 200,
        ranges: vec![range(2 * (offset + 200), 2 * (offset + 200) + 1)],
    };
    assert!(
        d.page_fits(total, first.offset, &first.ranges)
            && d.page_fits(total, middle.offset, &middle.ranges)
            && d.page_fits(total, last.offset, &last.ranges)
    );
    assert!(d.pages_fit(&first, &middle) && d.pages_fit(&middle, &last));
    let p = PageExpected {
        size: 1,
        remaining: 1,
        terminal: true,
        offset: last.offset,
        total,
        domain: d,
        first: &first,
        current: &middle,
        known_target: Some(&last),
    };
    assert!(p.observed(0, last.ranges[0], true, false));
    assert!(!p.observed(1, last.ranges[0], true, false));
    let p = PageExpected {
        size: 200,
        remaining: last.offset,
        terminal: false,
        offset,
        total,
        domain: d,
        first: &first,
        current: &last,
        known_target: Some(&middle),
    };
    assert!(
        p.observed(0, middle.ranges[199], true, true)
            && p.observed(199, middle.ranges[0], true, true)
    );
    assert!(!p.observed(199, middle.ranges[1], true, true));
}

#[test]
fn compare_contradiction_precedes_late_cancel_but_not_unprocessed_prefetch() {
    for reverse in [false, true] {
        for change in [false, true] {
            for final_callback in [false, true] {
                for swapped in [false, true] {
                    let t = Temp::new();
                    let (a, b) = paged_fixture(&t, 201, true);
                    let (l, r) = if swapped { (&b, &a) } else { (&a, &b) };
                    let x = cmp(l, r);
                    let p2 = pg(&x, l, r, x.first().unwrap(), CompareDirection::Next).unwrap();
                    let (cur, dir, bytes) = if reverse {
                        (&p2, CompareDirection::Previous, 800)
                    } else {
                        (x.first().unwrap(), CompareDirection::Next, 6)
                    };
                    hook(
                        &b,
                        0,
                        None,
                        if change {
                            vec![(if reverse { 0 } else { 400 }, 0)]
                        } else {
                            vec![]
                        },
                        None,
                    );
                    let mut c = Track::new();
                    if final_callback {
                        c.final_cancel = true;
                    } else {
                        c.stop = Some(bytes);
                    }
                    let f = x.page(src(l, 0), src(r, 0), cur, dir, &mut c).unwrap_err();
                    test_reads::take();
                    assert_eq!(
                        f.kind,
                        if change {
                            CompareFailureKind::Contradiction
                        } else {
                            CompareFailureKind::Operation
                        }
                    );
                    assert_eq!(f.reopen, [change, change]);
                    assert_eq!(f.discard, change);
                    assert_eq!(x.invalidated(), change);
                    if !change {
                        assert!(matches!(f.primary.unwrap().error, Error::Cancelled));
                        assert!(pg(&x, l, r, cur, dir).is_some());
                    } else {
                        assert_eq!(cmp(l, r).total(), 201);
                    }
                }
            }
        }
    }
    // Both sides actually read a full window, but a cancellation during the
    // read must not infer a mismatch from its untouched prefetched bytes.
    // After the fixed-start observed segment is processed, that same
    // cancellation-at-a-later-checkpoint cannot erase the known contradiction.
    use std::{cell::Cell, rc::Rc};
    struct Armed {
        flag: Rc<Cell<bool>>,
        ticks: u32,
        stop: u32,
    }
    impl Control for Armed {
        fn cancelled(&mut self) -> bool {
            if self.flag.get() {
                self.ticks += 1;
                self.ticks >= self.stop
            } else {
                false
            }
        }
    }
    for missing in [false, true] {
        for stop in [1, 5] {
            let t = Temp::new();
            let n = PAGE_SIZE + 440;
            let a = bin(&t, "a.bin", &vec![0; n as usize], true);
            let mut data = vec![0; n as usize];
            for i in 0..400 {
                data[2 * i] = 255;
            }
            data[n as usize - 1] = 255;
            let b = bin(&t, "b.bin", &data, true);
            let x = cmp(&a, &b);
            let first = x.first().unwrap();
            let known = pg(&x, &a, &b, first, CompareDirection::Next).unwrap();
            let flag = Rc::new(Cell::new(false));
            let f = flag.clone();
            let changes = if missing {
                // Erase the entire expected target inside the processed equal
                // prefix; a distant marker forces actual per-byte iteration.
                (200..400)
                    .map(|i| (2 * i, 0))
                    .chain([(200000, 255)])
                    .collect()
            } else {
                vec![(400, 0), (401, 255)]
            };
            hook(&b, 399, None, changes, Some(Box::new(move || f.set(true))));
            let mut c = Armed {
                flag,
                ticks: 0,
                stop,
            };
            let e = x
                .page_checked(
                    src(&a, 0),
                    src(&b, 0),
                    first,
                    CompareDirection::Next,
                    Some(&known),
                    &mut c,
                )
                .unwrap_err();
            let reads = test_reads::take().reads;
            assert_eq!(
                reads.iter().map(|(_, _, n)| *n as u64).sum::<u64>(),
                2 * PAGE_SIZE
            );
            assert_eq!(e.discard, stop == 5);
            assert_eq!(e.reopen, [stop == 5, stop == 5]);
            assert_eq!(x.invalidated(), stop == 5);
            if stop == 1 {
                assert!(matches!(e.primary.unwrap().error, Error::Cancelled));
            } else {
                assert_eq!(e.kind, CompareFailureKind::Contradiction);
            }
            assert_eq!(cmp(&a, &b).total(), 401);
        }
    }
}

#[test]
fn compare_pending_extra_and_retained_ordinals_beyond_output() {
    // With small bounded windows a final unsealed run is already an observed
    // extra segment. Exercise both directions at the same chunk boundary.
    for reverse in [false, true] {
        let t = Temp::new();
        let k = 2048;
        let edge = if reverse { 100 } else { 399 + k - 1 };
        let mut data = vec![0; k + 440];
        if reverse {
            for i in 0..400 {
                data[100 + 4 * i] = 255;
            }
            data[edge + k] = 255;
        } else {
            for i in 0..200 {
                data[2 * i] = 255;
                data[400 + 4 * i] = 255;
            }
            data[edge] = 255;
        }
        let a = bin(&t, "a.bin", &vec![0; data.len()], true);
        let b = bin(&t, "b.bin", &data, true);
        TEST_BLOCK.with(|v| v.set(Some(k as u64)));
        let x = cmp(&a, &b);
        let p2 = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
        let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
        let (current, dir, mark) = if reverse {
            (&p3, CompareDirection::Previous, 902)
        } else {
            (x.first().unwrap(), CompareDirection::Next, 402)
        };
        hook(&b, 0, None, vec![(mark, 255)], None);
        let mut c = Track::new();
        let f = x
            .page(src(&a, 0), src(&b, 0), current, dir, &mut c)
            .unwrap_err();
        let tr = test_reads::take();
        assert_eq!(
            tr.reads.iter().map(|(_, _, n)| *n as u64).sum::<u64>(),
            2 * k as u64
        );
        assert_eq!(f.kind, CompareFailureKind::Contradiction);
        assert!(x.invalidated());
        assert_eq!(f.reopen, [true, true]);
        assert_eq!(cmp(&a, &b).total(), 401);
        TEST_BLOCK.with(|v| v.set(None));
    }
    // The middle page itself can look identical while already scanned
    // first-page ordinals differ; retaining only 200 output ranges must
    // not hide that fact.
    for known in [false, true] {
        let t = Temp::new();
        let bytes = (0..1604)
            .map(|i| if i % 4 == 0 { 255 } else { 0 })
            .collect::<Vec<_>>();
        let a = bin(&t, "a.bin", &vec![0; bytes.len()], true);
        let b = bin(&t, "b.bin", &bytes, true);
        let x = cmp(&a, &b);
        let p2 = pg(&x, &a, &b, x.first().unwrap(), CompareDirection::Next).unwrap();
        let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
        hook(&b, 0, None, vec![(0, 0), (1, 255)], None);
        let f = x
            .page_checked(
                src(&a, 0),
                src(&b, 0),
                &p3,
                CompareDirection::Previous,
                known.then_some(&p2),
                &mut NoControl,
            )
            .unwrap_err();
        let tr = test_reads::take();
        assert_eq!(
            tr.reads.iter().map(|(_, _, n)| *n as u64).sum::<u64>(),
            3200
        );
        assert_eq!(f.kind, CompareFailureKind::Contradiction);
        assert!(x.invalidated());
    }
}

#[test]
fn compare_remaining_capacity_cannot_hide_impossible_pages() {
    // A window can return a fully sealed page yet leave too little physical
    // room for the advertised remaining runs, both forward at the tail and
    // reverse before the retained first-page anchor.
    let k = 2048;
    TEST_BLOCK.with(|v| v.set(Some(k)));
    for reverse in [false, true] {
        let t = Temp::new();
        let n = if reverse { k + 689 } else { k + 400 };
        let a = bin(&t, "a.bin", &vec![0; n as usize], true);
        let mut bytes = vec![0; n as usize];
        for i in 0..if reverse { 600 } else { 402 } {
            bytes[2 * i] = 255;
        }
        if reverse {
            bytes[(n - 1) as usize] = 255;
        }
        let b = bin(&t, "b.bin", &bytes, true);
        let x = cmp(&a, &b);
        let first = x.first().unwrap();
        let p2 = pg(&x, &a, &b, first, CompareDirection::Next).unwrap();
        let p3 = pg(&x, &a, &b, &p2, CompareDirection::Next).unwrap();
        let p4 = pg(&x, &a, &b, &p3, CompareDirection::Next);
        let (current, dir, changes) = if reverse {
            (
                p4.as_ref().unwrap(),
                CompareDirection::Previous,
                vec![(800, 0)],
            )
        } else {
            (
                first,
                CompareDirection::Next,
                vec![(798, 0), (800, 0), (802, 0), (k + 397, 255)],
            )
        };
        let expected = if reverse { p3.ranges() } else { p2.ranges() };
        assert_eq!(pg(&x, &a, &b, current, dir).unwrap().ranges(), expected);
        hook(&b, 0, None, changes, None);
        let f = x
            .page(src(&a, 0), src(&b, 0), current, dir, &mut NoControl)
            .unwrap_err();
        let trace = test_reads::take();
        assert_eq!(
            trace.reads.iter().map(|(_, _, n)| *n as u64).sum::<u64>(),
            2 * k
        );
        assert_eq!(f.kind, CompareFailureKind::Contradiction);
        assert_eq!(f.reopen, [true, true]);
        assert!(x.invalidated());
    }
    TEST_BLOCK.with(|v| v.set(None));
    // A privately malformed first page can bridge the certain common gap.
    // Even the no-target request must reject without reading either source.
    let t = Temp::new();
    let a = hex(
        &t,
        "a.hex",
        &(0..200).map(|i| (2 * i, 255)).collect::<Vec<_>>(),
        true,
    );
    let b = bin(&t, "b.bin", &[255; 4], true);
    let x = compare(src(&a, 0), src(&b, 5000), &mut NoControl).unwrap();
    let mut x = x;
    x.first.as_mut().unwrap().ranges[199] = range(398, 5001);
    hook(&b, 0, None, vec![], None);
    let f = x
        .page(
            src(&a, 0),
            src(&b, 5000),
            x.first().unwrap(),
            CompareDirection::Previous,
            &mut NoControl,
        )
        .unwrap_err();
    assert!(test_reads::take().reads.is_empty());
    assert_eq!(f.kind, CompareFailureKind::InvalidRequest);
    assert_eq!(f.reopen, [false, false]);
    assert!(!x.invalidated());
}

#[test]
fn compare_source_presence_run_bounds_and_anchors_match_byte_model() {
    // Enumerate concrete presence/value pairs independently of the interval
    // formula. HEX interior may independently be missing or contain 0/1;
    // its endpoints must be present. Every attainable difference pattern
    // must fit the bounds (exact in this freely varying metadata model).
    const WIDTH: u64 = 4;
    let mut documents = Vec::new();
    for format in [Format::Binary, Format::IntelHex] {
        for start in 0..=WIDTH {
            for end in start..=WIDTH {
                let mut cells = Vec::new();
                for encoded in 0..3u32.pow(WIDTH as u32) {
                    let mut v = encoded;
                    let mut data = [None; WIDTH as usize];
                    for cell in &mut data {
                        *cell = match v % 3 {
                            0 => None,
                            1 => Some(0),
                            _ => Some(1),
                        };
                        v /= 3;
                    }
                    if data.iter().enumerate().all(|(i, cell)| {
                        let i = i as u64;
                        if i < start || i >= end {
                            cell.is_none()
                        } else if format == Format::Binary || i == start || i + 1 == end {
                            cell.is_some()
                        } else {
                            true
                        }
                    }) {
                        cells.push(data);
                    }
                }
                documents.push((range(start, end), format, cells));
            }
        }
    }
    let mut checks = 0u64;
    let mut anchors_checked = 0u64;
    for (a, af, av) in &documents {
        for (b, bf, bv) in &documents {
            let domain = Domain::from_bounds([(*a, *af), (*b, *bf)]);
            let mut patterns = [false; 1 << WIDTH];
            for x in av {
                for y in bv {
                    let mut mask = 0;
                    for i in 0..WIDTH as usize {
                        if x[i] != y[i] {
                            mask |= 1 << i;
                        }
                    }
                    patterns[mask] = true;
                }
            }
            // Check exact closed boundaries and one unfinished endpoint.
            // The anchors themselves are one-byte observed differences;
            // evaluate each concrete intervening pattern with separators.
            let anchors: Vec<_> = std::iter::once(None)
                .chain(
                    (0..WIDTH)
                        .filter(|&at| {
                            patterns
                                .iter()
                                .enumerate()
                                .any(|(m, e)| *e && (m & (1 << at)) != 0)
                        })
                        .map(|at| Some(range(at, at + 1))),
                )
                .collect();
            for &left in &anchors {
                for &right in &anchors {
                    for (left_open, right_open) in [(false, false), (true, false), (false, true)] {
                        if (left_open && left.is_none()) || (right_open && right.is_none()) {
                            continue;
                        }
                        let low = left.map_or(0, |r| r.end);
                        let high = right.map_or(WIDTH, |r| r.start);
                        let mut valid = [false; WIDTH as usize + 1];
                        if low <= high && !(left.is_some() && right.is_some() && low == high) {
                            for (m, e) in patterns.iter().enumerate() {
                                if !e {
                                    continue;
                                }
                                let bit = |at: u64| at < WIDTH && (m & (1 << at)) != 0;
                                if left.is_some_and(|r| !bit(r.start))
                                    || right.is_some_and(|r| !bit(r.start))
                                {
                                    continue;
                                }
                                if left.is_some() && !left_open && bit(low) {
                                    continue;
                                }
                                if right.is_some() && !right_open && high > 0 && bit(high - 1) {
                                    continue;
                                }
                                let mut previous = left_open || right_open;
                                let mut count = 0;
                                for i in 0..high - low {
                                    let value =
                                        bit(if right_open { high - 1 - i } else { low + i });
                                    count += usize::from(value && !previous);
                                    previous = value;
                                }
                                valid[count] = true;
                            }
                        }
                        for count in 0..=WIDTH {
                            assert_eq!(
                                domain.between_fit(left, right, count, left_open, right_open),
                                valid[count as usize],
                                "anchor {a:?}/{af:?} {b:?}/{bf:?} {left:?} {right:?} open={left_open}/{right_open} count={count}"
                            );
                            anchors_checked += 1;
                        }
                    }
                }
            }
            for low in 0..=WIDTH {
                for high in low..=WIDTH {
                    for reverse in [false, true] {
                        for prior in [false, true] {
                            let w = range(low, high);
                            let mut feasible = [false; WIDTH as usize + 1];
                            let mut separated = [false; WIDTH as usize + 1];
                            for (mask, exists) in patterns.iter().enumerate() {
                                if !exists {
                                    continue;
                                }
                                let mut previous = prior;
                                let mut starts = 0usize;
                                for i in 0..(high - low) {
                                    let at = if reverse { high - 1 - i } else { low + i };
                                    let differs = (mask & (1 << at)) != 0;
                                    starts += usize::from(differs && !previous);
                                    previous = differs;
                                }
                                feasible[starts] = true;
                                if !previous {
                                    separated[starts] = true;
                                }
                            }
                            let expected = (
                                feasible.iter().position(|v| *v).unwrap() as u128,
                                feasible.iter().rposition(|v| *v).unwrap() as u128,
                            );
                            assert_eq!(
                                domain.run_bounds(w, reverse, prior),
                                expected,
                                "{a:?}/{af:?} {b:?}/{bf:?} {w:?} rev={reverse} prior={prior}"
                            );
                            for count in 0..=WIDTH {
                                assert_eq!(
                                    domain.gap_fit(w, reverse, prior, false, count),
                                    feasible[count as usize]
                                );
                                assert_eq!(
                                    domain.gap_fit(w, reverse, prior, true, count),
                                    separated[count as usize]
                                );
                            }
                            checks += 1;
                        }
                    }
                }
            }
        }
    }
    // 3 mandatory tail bytes always contribute exactly one run, or extend
    // a pending run with zero starts. Two mandatory segments separated by
    // a free byte can merge or split; a forced separator cannot split one.
    let d = Domain::from_bounds([(range(0, 1), Format::Binary), (range(0, 4), Format::Binary)]);
    assert_eq!(d.run_bounds(range(1, 4), false, false), (1, 1));
    assert_eq!(d.run_bounds(range(1, 4), false, true), (0, 0));
    assert!(!d.missing_fit(Some(range(1, 2)), Some(range(3, 4)), 0));
    let max = u64::MAX;
    let d = Domain::from_bounds([
        (range(0, max), Format::Binary),
        (range(max - 3, max - 2), Format::Binary),
    ]);
    assert_eq!(d.run_bounds(range(0, max), false, false), (1, 2));
    assert_eq!(d.run_bounds(range(0, max), true, false), (1, 2));
    println!(
        "independent concrete BIN/HEX clipped states={checks}, anchor/count cases={anchors_checked}"
    );
}

#[test]
fn compare_contiguous_single_source_tail_bounds_after_rescan() {
    // The first forward rescan window contains 200 sealed runs, but the
    // unvisited single-source tail has only one possible run, not two.
    // Retain the actual read coverage and cancellation ordering assertions.
    let block = 512;
    let edge = 399 + block;
    TEST_BLOCK.with(|v| v.set(Some(block as u64)));
    for (extra, swap, cancel) in [
        (false, false, false),
        (false, true, true),
        (true, false, false),
    ] {
        let t = Temp::new();
        let a = bin(&t, "a.bin", &vec![0; edge], true);
        let mut data = vec![0; edge + 3];
        for i in 0..if extra { 400 } else { 401 } {
            data[2 * i] = 255;
        }
        let b = bin(&t, "b.bin", &data, true);
        let (left, right) = if swap { (&b, &a) } else { (&a, &b) };
        let result = cmp(left, right);
        let first = result.first().unwrap();
        let next = pg(&result, left, right, first, CompareDirection::Next).unwrap();
        assert_eq!(next.ranges().len(), 200);
        let tail = pg(&result, left, right, &next, CompareDirection::Next).unwrap();
        assert_eq!(
            tail.ranges().last(),
            Some(&range(edge as u64, edge as u64 + 3))
        );
        assert_eq!(
            pg(&result, left, right, &tail, CompareDirection::Previous)
                .unwrap()
                .ranges(),
            next.ranges()
        );
        hook(
            &b,
            0,
            None,
            if extra {
                vec![(800, 255)]
            } else {
                vec![(400, 0)]
            },
            None,
        );
        let mut c = Track::new();
        c.final_cancel = cancel;
        let failure = result
            .page(
                src(left, 0),
                src(right, 0),
                first,
                CompareDirection::Next,
                &mut c,
            )
            .unwrap_err();
        let tr = test_reads::take();
        assert_eq!(
            tr.reads.iter().map(|(_, _, n)| *n).sum::<usize>(),
            2 * block
        );
        assert_eq!(failure.kind, CompareFailureKind::Contradiction);
        assert_eq!(failure.reopen, [true, true]);
        assert!(result.invalidated());
        assert_eq!(
            result
                .page(
                    src(left, 0),
                    src(right, 0),
                    first,
                    CompareDirection::Next,
                    &mut NoControl
                )
                .unwrap_err()
                .kind,
            CompareFailureKind::Stale
        );
        assert_eq!(cmp(left, right).total(), result.total());
    }
    TEST_BLOCK.with(|v| v.set(None));
}

#[test]
fn compare_exact_current_coverage_and_large_ordinal_proof() {
    let t = Temp::new();
    // A current E document may split one continuous coverage region across
    // Original/Owned runs; locating it must merge the structural presence.
    let mut e = hex(&t, "edited.hex", &[(0, 0), (1, 0), (3, 0), (4, 0)], false);
    let mut h = History::default();
    edit(&mut h, &mut e, 2, 255, EditMode::Overwrite);
    edit(&mut h, &mut e, 1, 255, EditMode::Overwrite);
    let check = |d: &Document, filled: bool| {
        let source = src(d, 0);
        for at in 0..5u64 {
            let (r, has) = source.data.coverage_at(at);
            let expected = if filled {
                (range(0, 5), true)
            } else if at < 2 {
                (range(0, 2), true)
            } else if at == 2 {
                (range(2, 3), false)
            } else {
                (range(3, 5), true)
            };
            assert_eq!((r, has), expected);
        }
    };
    check(&e, true);
    replay(&mut h, &mut e, false);
    replay(&mut h, &mut e, false);
    check(&e, false);
    replay(&mut h, &mut e, true);
    check(&e, true);
    let offset = (u32::MAX as u64 / 200 + 1) * 200;
    let total = offset + 201;
    let end = 2 * total;
    let make = |offset: u64, len: u64| {
        let ranges = (offset..offset + len)
            .map(|i| range(2 * i, 2 * i + 1))
            .collect::<Vec<_>>();
        let (_, proofs) = geometry::synthetic_overlapping_free(end, &ranges);
        ComparePage {
            round: 1,
            offset,
            ranges,
            proofs,
        }
    };
    let (geometry, _) = geometry::synthetic_overlapping_free(end, &[]);
    let first = make(0, 200);
    let middle = make(offset, 200);
    let last = make(offset + 200, 1);
    for page in [&first, &middle, &last] {
        assert!(page_fits(
            geometry,
            total,
            page.offset,
            &page.ranges,
            &page.proofs
        ));
    }
    assert!(pages_fit(geometry, &first, &middle) && pages_fit(geometry, &middle, &last));
    let plan = PagePlan {
        size: 1,
        remaining: 1,
        terminal: true,
        offset: last.offset,
        total,
        geometry,
        first: &first,
        current: &middle,
        known_target: Some(&last),
    };
    assert!(plan.observed(0, last.ranges[0], last.proofs[0], true, false));
    assert!(!plan.observed(1, last.ranges[0], last.proofs[0], true, false));
    let plan = PagePlan {
        size: 200,
        remaining: last.offset,
        terminal: false,
        offset,
        total,
        geometry,
        first: &first,
        current: &last,
        known_target: Some(&middle),
    };
    assert!(plan.observed(0, middle.ranges[199], middle.proofs[199], true, true));
    assert!(plan.observed(199, middle.ranges[0], middle.proofs[0], true, true));
    assert!(!plan.observed(199, middle.ranges[1], middle.proofs[1], true, true));
}
