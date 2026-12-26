mod common;
use bineditor_tool_core::*;
use common::{Temp, hex_record};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
    path::Path,
    time::{Duration, SystemTime},
};

const A: &str = ":01100000AA45\n:01100300BB31\n:00000001FF\n";
const B: &str = ":02100000AA1133\n:0210010011FFDD\n:00000001FF\n";
const C: &str = ":01000000AA55\n:02000004FFFFFC\n:01FFFF00FF02\n:00000001FF\n";
const D: &str = ":020000021234B6\n:01001000559A\n:020000040001F9\n:010010006689\n:00000001FF\n";

fn range(start: u64, end: u64) -> ByteRange {
    ByteRange::new(start, end).unwrap()
}
fn data(start: u64, bytes: &[u8]) -> Fragment {
    Fragment::Data {
        start,
        bytes: bytes.to_vec(),
    }
}
fn gap(start: u64, len: u64) -> Fragment {
    Fragment::Gap { start, len }
}
fn open(p: &Path) -> Document {
    Document::open(p, OpenOptions::default()).unwrap()
}
fn explicit(format: Format) -> OpenOptions {
    OpenOptions {
        format: FormatChoice::Explicit(format),
        read_only: false,
    }
}
fn error(p: &Path) -> Error {
    Document::open(p, OpenOptions::default())
        .err()
        .expect("must reject")
}

#[test] // 01–03, 06
fn byte_ranges_and_permissions_preserve_actual_bytes() {
    let t = Temp::new();
    let p = t.write("十 Bytes.bin", (0..10).collect::<Vec<_>>());
    let orig = fs::metadata(&p).unwrap().modified().unwrap();
    let mut doc = open(&p);
    assert_eq!(doc.permission(), Permission::Editable);
    assert_eq!(doc.storage_kind(), StorageKind::Contiguous);
    for (unit, expected) in [
        (AddressUnit::Byte, 9),
        (AddressUnit::TwoBytes, 4),
        (AddressUnit::FourBytes, 2),
        (AddressUnit::Byte, 9),
    ] {
        assert_eq!(unit.display_address(9).address, expected);
        assert_eq!(
            doc.read_range(doc.bounds()).unwrap(),
            vec![data(0, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9])]
        );
    }
    assert_eq!(
        doc.bounds()
            .displayed_groups(AddressUnit::FourBytes, 2, 2)
            .unwrap(),
        range(8, 10)
    );
    let groups = doc
        .bounds()
        .displayed_groups(AddressUnit::FourBytes, 1, 2)
        .unwrap();
    assert_eq!(groups, range(4, 10));
    assert_eq!(
        doc.read_range(groups).unwrap(),
        vec![data(4, &[4, 5, 6, 7, 8, 9])]
    );
    assert!(matches!(
        doc.bounds().displayed_groups(AddressUnit::FourBytes, 3, 3),
        Err(Error::OutOfBounds { .. })
    ));
    assert!(matches!(
        doc.bounds().displayed_groups(AddressUnit::FourBytes, 0, 3),
        Err(Error::OutOfBounds { .. })
    ));
    assert!(matches!(ByteRange::new(2, 1), Err(Error::InvalidRange)));
    assert!(matches!(
        ByteRange::inclusive(3, 2),
        Err(Error::InvalidRange)
    ));
    assert!(matches!(
        ByteRange::inclusive(0, u64::MAX),
        Err(Error::Overflow)
    ));
    assert!(matches!(
        ByteRange::from_len(u64::MAX, 1),
        Err(Error::Overflow)
    ));
    assert!(AddressUnit::TwoBytes.group_start(u64::MAX).is_err());
    for n in [0, 3, 5] {
        assert!(AddressUnit::try_from(n).is_err());
    }
    assert_eq!(doc.read_range(range(9, 10)).unwrap(), vec![data(9, &[9])]);
    assert!(doc.read_range(range(10, 10)).unwrap().is_empty());
    assert!(matches!(
        doc.read_range(range(10, 11)),
        Err(Error::OutOfBounds { .. })
    ));
    assert_eq!(fs::metadata(&p).unwrap().modified().unwrap(), orig);
    assert_eq!(fs::read(&p).unwrap(), (0..10).collect::<Vec<_>>());
    for (name, bytes) in [
        ("empty.bin", vec![]),
        ("one.bin", vec![255]),
        ("raw.bin", vec![0, 10, 13, 128, 255]),
        ("three.bin", vec![0x35, 0x46, 0xf7]),
        ("three2.bin", vec![255, 3, 32]),
    ] {
        let p = t.write(name, &bytes);
        for ro in [false, true] {
            let mut d = Document::open(
                &p,
                OpenOptions {
                    read_only: ro,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                d.permission(),
                if ro {
                    Permission::RequestedReadOnly
                } else {
                    Permission::Editable
                }
            );
            assert_eq!(d.first_address(), (!bytes.is_empty()).then_some(0));
            assert_eq!(d.last_address(), (bytes.len() as u64).checked_sub(1));
            assert_eq!(
                d.read_range(d.bounds()).unwrap(),
                if bytes.is_empty() {
                    vec![]
                } else {
                    vec![data(0, &bytes)]
                }
            );
            assert_eq!(
                d.source_opt().unwrap().fingerprint(),
                Some(Sha256::digest(&bytes).into())
            );
        }
        assert_eq!(fs::read(p).unwrap(), bytes);
    }
}

#[test] // 04–05, 19
fn explicit_format_and_open_failure_are_distinct() {
    let t = Temp::new();
    for name in [
        "a.bin",
        "a.BIN",
        "a.hex",
        "a.HeX",
        "a.otp",
        "a.fpga",
        "a.rom",
        "a.ihx",
        "a.unknown",
        "noext",
    ] {
        let p = t.write(name, A);
        let result = Document::open(&p, OpenOptions::default());
        if name.to_ascii_lowercase().ends_with(".bin") {
            assert_eq!(result.unwrap().format(), Format::Binary);
        } else if name.to_ascii_lowercase().ends_with(".hex") {
            assert_eq!(result.unwrap().format(), Format::IntelHex);
        } else {
            assert!(matches!(result, Err(Error::FormatRequired)));
        }
    }
    let mut h = Document::open(t.path("a.bin"), explicit(Format::IntelHex)).unwrap();
    assert_eq!(
        h.read_range(h.bounds()).unwrap(),
        vec![data(0x1000, &[0xaa]), gap(0x1001, 2), data(0x1003, &[0xbb])]
    );
    let mut b = Document::open(t.path("a.hex"), explicit(Format::Binary)).unwrap();
    assert_eq!(
        b.read_range(b.bounds()).unwrap(),
        vec![data(0, A.as_bytes())]
    );
    assert!(Document::open(t.path("a.otp"), explicit(Format::Binary)).is_ok());
    assert!(matches!(
        Document::open(t.path("a.fpga"), OpenOptions::default()),
        Err(Error::FormatRequired)
    ));
    let bad = t.write("bad.bin", b"not a hex record");
    assert!(matches!(
        Document::open(bad, explicit(Format::IntelHex)),
        Err(Error::Hex { .. })
    ));
    assert!(
        matches!(error(&t.path("absent.bin")),Error::Io{source,..} if source.kind()==std::io::ErrorKind::NotFound)
    );
    fs::create_dir(t.path("folder.bin")).unwrap();
    assert!(matches!(error(&t.path("folder.bin")), Error::Io { .. }));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = t.write("readonly.bin", [0xaa]);
        fs::set_permissions(&p, fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(open(&p).defined_bytes(), 1);
        fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
        // Root may legitimately access this disposable file; otherwise must
        // report PermissionDenied, independently of edit eligibility.
        let outcome = Document::open(&p, OpenOptions::default());
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        if unsafe { libc::geteuid() } != 0 {
            assert!(
                matches!(outcome,Err(Error::Io{source,..}) if source.kind()==std::io::ErrorKind::PermissionDenied)
            );
        }
    }
}

#[test] // 09–14, 25–27
fn sparse_layout_and_provenance() {
    let t = Temp::new();
    let mut doc = open(&t.write("a.hex", A));
    assert_eq!(doc.defined_bytes(), 2);
    assert_eq!(doc.bounds(), range(0x1000, 0x1004));
    assert_eq!(
        doc.read_range(doc.bounds()).unwrap(),
        vec![data(0x1000, &[0xaa]), gap(0x1001, 2), data(0x1003, &[0xbb])]
    );
    assert_eq!(
        doc.read_range(range(0x1001, 0x1003)).unwrap(),
        vec![gap(0x1001, 2)]
    );
    assert!(doc.read_range(range(0x1000, 0x1000)).unwrap().is_empty());
    assert!(doc.read_range(range(0x1004, 0x1004)).unwrap().is_empty());
    assert!(matches!(
        doc.read_range(range(0xfff, 0x1000)),
        Err(Error::OutOfBounds { .. })
    ));
    let reordered = format!(
        "{}{}{}{}{}",
        ":01100300BB31\n",
        ":01100000AA45\n",
        ":01100000AA45\n",
        hex_record(0x1004, 0, &[0xcc]),
        ":00000001FF\n"
    );
    let mut doc = open(&t.write("reordered.hex", reordered));
    assert_eq!(doc.defined_bytes(), 3);
    assert_eq!(
        doc.read_range(doc.bounds()).unwrap(),
        vec![
            data(0x1000, &[0xaa]),
            gap(0x1001, 2),
            data(0x1003, &[0xbb, 0xcc])
        ]
    );
    let mut doc = open(&t.write("b.hex", B));
    assert_eq!(
        doc.read_range(doc.bounds()).unwrap(),
        vec![data(0x1000, &[0xaa, 0x11, 0xff])]
    );
    assert_eq!(doc.defined_bytes(), 3);
    for (text, addr, first, second) in [
        (
            A.replace(":00000001FF", ":01100000AB44\n:00000001FF"),
            0x1000,
            1,
            3,
        ),
        (
            B.replace(":0210010011FFDD", ":0210010012FFDC"),
            0x1001,
            1,
            2,
        ),
        (
            format!(
                "{}{}{}{}",
                hex_record(0x1000, 0, &[1]),
                hex_record(0x1001, 0, &[2]),
                hex_record(0x1001, 0, &[3]),
                ":00000001FF\n"
            ),
            0x1001,
            2,
            3,
        ),
        (
            format!(
                "{}{}{}",
                hex_record(0x1001, 0, &[2]),
                hex_record(0x1000, 0, &[1, 3]),
                ":00000001FF\n"
            ),
            0x1001,
            1,
            2,
        ),
    ] {
        assert!(
            matches!(error(&t.write("conflict.hex",text)),Error::Conflict{address,first_line,second_line} if (address,first_line,second_line)==(addr,first,second))
        );
    }
    let mut doc = open(&t.write("c.hex", C));
    assert_eq!(doc.bounds(), range(0, 1 << 32));
    assert_eq!(doc.defined_bytes(), 2);
    assert_eq!(
        doc.read_range(doc.bounds()).unwrap(),
        vec![
            data(0, &[0xaa]),
            gap(1, 0xffff_fffe),
            data(0xffff_ffff, &[0xff])
        ]
    );
    assert!(matches!(
        error(&t.write(
            "overflow.hex",
            C.replace(":01FFFF00FF02", ":02FFFF001122CD")
        )),
        Error::Hex {
            line: 3,
            reason: HexErrorKind::AddressOutOfRange
        }
    ));
    for variant in [
        D.to_owned(),
        D.replace(":01001000559A", ":0400000312345678E5\n:01001000559A"),
        D.replace(":010010006689", ":04000005000123458E\n:010010006689"),
        D.replace(":00000001FF", ":020000040000FA\n:01000000AA55\n:00000001FF"),
    ] {
        let mut doc = open(&t.write("d.hex", &variant));
        assert_eq!(
            doc.read_range(range(0x12350, 0x12351)).unwrap(),
            vec![data(0x12350, &[0x55])]
        );
        assert_eq!(
            doc.read_range(range(0x10010, 0x10011)).unwrap(),
            vec![data(0x10010, &[0x66])]
        );
        let starts = doc.start_addresses().unwrap().records();
        if variant.contains("0312345678") {
            assert_eq!(
                starts[0].address,
                StartAddress::Segment {
                    cs: 0x1234,
                    ip: 0x5678
                }
            );
        }
        if variant.contains("0500012345") {
            assert_eq!(starts[0].address, StartAddress::Linear(0x12345));
        }
        if variant.contains("020000040000FA") {
            assert_eq!(doc.read_range(range(0, 1)).unwrap(), vec![data(0, &[0xaa])]);
        }
    }
    let text = format!(
        "{}{}:00000001FF",
        hex_record(0, 0, &[1]).to_lowercase().replace('\n', "\r\n"),
        hex_record(1, 0, &[2; 255])
    );
    let mut doc = open(&t.write("long.hex", text));
    assert_eq!(doc.defined_bytes(), 256);
    assert_eq!(
        doc.read_range(range(254, 256)).unwrap(),
        vec![data(254, &[2, 2])]
    );
    let mut doc = open(&t.write("empty.hex", "\n:00000001FF"));
    assert!(doc.bounds().is_empty());
    assert!(doc.read_range(doc.bounds()).unwrap().is_empty());
    assert_eq!(doc.first_address(), None);
    assert_eq!(doc.last_address(), None);
    // Nonzero edge group intersections, not rounded-out data.
    let mut doc = open(&t.write(
        "edge.hex",
        format!("{}:00000001FF", hex_record(3, 0, &[1, 2])),
    ));
    assert_eq!(
        doc.bounds()
            .displayed_groups(AddressUnit::FourBytes, 0, 1)
            .unwrap(),
        range(3, 5)
    );
    assert_eq!(
        doc.read_range(doc.bounds()).unwrap(),
        vec![data(3, &[1, 2])]
    );
    let prefix = ":01100000AA45\n";
    for (tail, reason) in [
        ("01100300BB31\n:00000001FF", HexErrorKind::MissingColon),
        (
            ":01100300BB3\n:00000001FF",
            HexErrorKind::InvalidRecordLength,
        ),
        (":01100300ZZ31\n:00000001FF", HexErrorKind::NonHexDigit),
        (":02100300BB31\n:00000001FF", HexErrorKind::LengthMismatch),
        (":01100300BB30\n:00000001FF", HexErrorKind::ChecksumMismatch),
        (":00000006FA\n:00000001FF", HexErrorKind::UnknownRecordType),
        (":00000101FE", HexErrorKind::InvalidRecordFields),
        (
            ":0100000401FA\n:00000001FF",
            HexErrorKind::InvalidRecordFields,
        ),
    ] {
        assert!(
            matches!(error(&t.write("bad.hex",format!("{prefix}{tail}"))),Error::Hex{line:2,reason:r} if r==reason)
        );
    }
    assert!(matches!(
        error(&t.write("bad.hex", format!("{prefix}{}", "X".repeat(10000)))),
        Error::Hex {
            line: 2,
            reason: HexErrorKind::RecordTooLong
        }
    ));
    for tail in ["", ":00000001FF\n:00000001FF", ":00000001FF\n:01100000AA45"] {
        assert!(matches!(
            error(&t.write("bad.hex", format!("{prefix}{tail}"))),
            Error::Hex { .. }
        ));
    }
    assert!(matches!(
        error(&t.write("bad.hex", "\n\n")),
        Error::Hex {
            line: 3,
            reason: HexErrorKind::MissingEof
        }
    ));
}

#[test] // 15,16,24,30
fn identity_fingerprint_and_released_memory_handles() {
    let t = Temp::new();
    let p = t.write("資料 a.bin", [1, 2, 3]);
    let a = open(&p);
    let same = t.path("hard.bin");
    fs::hard_link(&p, &same).unwrap();
    assert_eq!(
        a.source_opt().unwrap().identity(),
        open(&same).source_opt().unwrap().identity()
    );
    #[cfg(unix)]
    {
        let link = t.path("link.bin");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert_eq!(
            a.source_opt().unwrap().identity(),
            open(&link).source_opt().unwrap().identity()
        );
    }
    fs::create_dir(t.path("other")).unwrap();
    assert_ne!(
        a.source_opt().unwrap().identity(),
        open(&t.write("other/資料 a.bin", [1, 2, 3]))
            .source_opt()
            .unwrap()
            .identity()
    );
    assert_eq!(
        a.source_opt().unwrap().identity(),
        open(&t.path("./資料 a.bin"))
            .source_opt()
            .unwrap()
            .identity()
    );
    let mut a = a;
    fs::rename(&p, t.path("old.bin")).unwrap();
    t.write("資料 a.bin", [9, 8, 7]);
    assert_eq!(a.read_range(a.bounds()).unwrap(), vec![data(0, &[1, 2, 3])]);
    assert_ne!(
        a.source_opt().unwrap().identity(),
        open(&p).source_opt().unwrap().identity()
    );
    let mut hashes = Vec::new();
    for raw in [
        A.to_owned(),
        A.replace('\n', "\r\n"),
        A.trim_end_matches('\n').to_owned(),
    ] {
        let p = t.write("sample.hex", &raw);
        let mut d = open(&p);
        let hash: [u8; 32] = Sha256::digest(raw.as_bytes()).into();
        assert_eq!(d.source_opt().unwrap().fingerprint(), Some(hash));
        assert_eq!(
            d.read_range(d.bounds()).unwrap(),
            vec![data(0x1000, &[0xaa]), gap(0x1001, 2), data(0x1003, &[0xbb])]
        );
        hashes.push(hash);
        #[cfg(target_os = "linux")]
        assert_eq!(fd_count(&p), 0);
        fs::remove_file(p).unwrap();
    }
    let hex = |hash: &[u8; 32]| hash.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(
        hex(&hashes[0]),
        "5e335bba83bf46dbbf12308f4d747df78d31dba8c44e718134bc7886872956a5"
    );
    assert_eq!(
        hex(&hashes[1]),
        "c3c31162554f85d85463932d4f3e0bfb787439727fa8e11ea3ec1bd6a6ec4171"
    );
    assert_ne!(hashes[0], hashes[1]);
    assert_ne!(hashes[1], hashes[2]);
    let p = t.path("資料 a.bin");
    let d = open(&p);
    let baseline = d.source_opt().unwrap().fingerprint();
    let modified = d.source_opt().unwrap().modified();
    fs::write(&p, [4, 5, 6]).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&p)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(d.source_opt().unwrap().fingerprint(), baseline);
    assert_ne!(
        d.source_opt().unwrap().fingerprint(),
        open(&p).source_opt().unwrap().fingerprint()
    );
    #[cfg(target_os = "linux")]
    {
        let paged = t.path("handles.bin");
        fs::File::create(&paged)
            .unwrap()
            .set_len(EDIT_LIMIT + 1)
            .unwrap();
        for _ in 0..24 {
            let mut doc = open(&paged);
            assert_eq!(fd_count(&paged), 1);
            doc.read_range(range(0, 1)).unwrap();
            assert_eq!(fd_count(&paged), 1);
            drop(doc);
            assert_eq!(fd_count(&paged), 0);
            assert_eq!(fd_count(&p), 0);
        }
    }
}

#[cfg(target_os = "linux")]
fn fd_count(path: &Path) -> usize {
    let canonical = fs::canonicalize(path).unwrap();
    fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(Result::ok)
        .filter_map(|f| fs::read_link(f.path()).ok())
        .filter(|p| p == &canonical)
        .count()
}

struct Hook<F> {
    cancel: bool,
    callback: F,
    seen: Vec<Progress>,
}
impl<F: FnMut(Progress) -> bool> Control for Hook<F> {
    fn cancelled(&mut self) -> bool {
        self.cancel
    }
    fn progress(&mut self, p: Progress) {
        self.seen.push(p);
        self.cancel |= (self.callback)(p);
    }
}

#[test] // 17–18,22,29–30
fn progress_cancellation_source_change_and_recovery() {
    let t = Temp::new();
    let a = t.write("a.bin", [1, 2, 3]);
    let mut a = open(&a);
    let a_hash = a.source_opt().unwrap().fingerprint();
    let b = t.write("b.bin", vec![0x55; PAGE_SIZE as usize + 1]);
    let h = t.write("h.hex", A);
    for (path, stage, processed) in [
        (&b, Stage::Open, 0),
        (&b, Stage::ReadSource, PAGE_SIZE),
        (&h, Stage::ReadSource, 1),
        (&h, Stage::OrganizeHex, 0),
        (&h, Stage::VerifySource, 1),
    ] {
        let mut hook = Hook {
            cancel: false,
            seen: vec![],
            callback: |p: Progress| p.stage == stage && p.processed >= processed,
        };
        assert!(matches!(
            Document::open_with_control(path, OpenOptions::default(), &mut hook),
            Err(Error::Cancelled)
        ));
        #[cfg(target_os = "linux")]
        assert_eq!(fd_count(path), 0);
        assert!(Document::open(path, OpenOptions::default()).is_ok());
        assert_eq!(a.read_range(a.bounds()).unwrap(), vec![data(0, &[1, 2, 3])]);
        assert_eq!(a.version(), 0);
        assert_eq!(a.source_opt().unwrap().fingerprint(), a_hash);
        assert_eq!(a.permission(), Permission::Editable);
    }
    for (p, stage) in [(&b, Stage::ReadSource), (&h, Stage::OrganizeHex)] {
        let mut hook = Hook {
            cancel: false,
            seen: vec![],
            callback: |_: Progress| false,
        };
        let _ = Document::open_with_control(p, OpenOptions::default(), &mut hook).unwrap();
        let mut prior = 0;
        for event in hook.seen.iter().filter(|x| x.stage == stage) {
            assert!(event.processed >= prior);
            assert!(event.total.is_none_or(|total| event.processed <= total));
            prior = event.processed;
        }
    }
    for kind in [0, 1, 2] {
        let p = t.write("changing.bin", vec![0x55; PAGE_SIZE as usize + 1]);
        let mut changed = false;
        let mut hook = Hook {
            cancel: false,
            seen: vec![],
            callback: |event: Progress| {
                if !changed
                    && ((kind == 0
                        && event.stage == Stage::ReadSource
                        && event.processed >= PAGE_SIZE)
                        || (kind != 0
                            && event.stage == Stage::VerifySource
                            && event.processed == 1))
                {
                    changed = true;
                    if kind == 0 {
                        fs::OpenOptions::new()
                            .write(true)
                            .open(&p)
                            .unwrap()
                            .set_len(0)
                            .unwrap();
                    } else if kind == 1 {
                        fs::rename(&p, t.path("replaced.bin")).unwrap();
                        fs::write(&p, vec![0x11; PAGE_SIZE as usize + 1]).unwrap();
                    } else {
                        fs::OpenOptions::new()
                            .write(true)
                            .open(&p)
                            .unwrap()
                            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
                            .unwrap();
                    }
                }
                false
            },
        };
        assert!(matches!(
            Document::open_with_control(&p, OpenOptions::default(), &mut hook),
            Err(Error::SourceChanged | Error::SourceCheck(_) | Error::IncompleteRead { .. })
        ));
        #[cfg(target_os = "linux")]
        assert_eq!(fd_count(&p), 0);
        assert!(Document::open(&p, OpenOptions::default()).is_ok());
    }
    let empty = t.write("empty.bin", []);
    let mut empty_hook = Hook {
        cancel: false,
        seen: vec![],
        callback: |_: Progress| false,
    };
    assert!(
        Document::open_with_control(&empty, OpenOptions::default(), &mut empty_hook)
            .unwrap()
            .bounds()
            .is_empty()
    );
    assert!(
        empty_hook
            .seen
            .iter()
            .any(|p| p.stage == Stage::ReadSource && p.total == Some(0) && p.processed == 0)
    );
    // Real HEX changes during processing and final source verification; use a
    // valid large source so the first callback precedes complete parsing.
    for kind in 0..2 {
        let p = t.write("change.hex", format!("{}{}", "\n".repeat(130000), A));
        let mut changed = false;
        let mut hook = Hook {
            cancel: false,
            seen: vec![],
            callback: |event: Progress| {
                if !changed
                    && ((kind == 0 && event.stage == Stage::ReadSource && event.processed > 0)
                        || (kind == 1
                            && event.stage == Stage::VerifySource
                            && event.processed == 1))
                {
                    changed = true;
                    if kind == 0 {
                        fs::OpenOptions::new()
                            .write(true)
                            .open(&p)
                            .unwrap()
                            .set_len(1)
                            .unwrap();
                    } else {
                        fs::rename(&p, t.path("old.hex")).unwrap();
                        fs::write(&p, A).unwrap();
                    }
                }
                false
            },
        };
        assert!(matches!(
            Document::open_with_control(&p, OpenOptions::default(), &mut hook),
            Err(Error::SourceChanged
                | Error::SourceCheck(_)
                | Error::IncompleteRead { .. }
                | Error::Hex { .. })
        ));
        assert!(changed);
        #[cfg(target_os = "linux")]
        assert_eq!(fd_count(&p), 0);
        fs::write(&p, A).unwrap();
        assert_eq!(open(&p).defined_bytes(), 2);
        assert_eq!(a.source_opt().unwrap().fingerprint(), a_hash);
    }
    // A corrupt B must not change retained A; successful retry of B is independent.
    assert!(
        Document::open(
            t.write("bad.hex", A.replace("BB31", "BB30")),
            OpenOptions::default()
        )
        .is_err()
    );
    assert_eq!(a.read_range(a.bounds()).unwrap(), vec![data(0, &[1, 2, 3])]);
}

#[test] // 23 actual sparse large file invalidation with read hits, misses, and cross-page
fn paged_source_changes_never_return_cached_old_data() {
    let t = Temp::new();
    for kind in 0..5 {
        let p = t.path("paged.bin");
        let mut f = fs::File::create(&p).unwrap();
        f.set_len(EDIT_LIMIT + 1).unwrap();
        f.seek(SeekFrom::Start(PAGE_SIZE - 1)).unwrap();
        f.write_all(&[0xaa, 0xbb]).unwrap();
        drop(f);
        let mut d = open(&p);
        assert_eq!(d.storage_kind(), StorageKind::Paged);
        assert_eq!(d.source_opt().unwrap().fingerprint(), None);
        assert_eq!(
            d.read_range(range(PAGE_SIZE - 1, PAGE_SIZE + 1)).unwrap(),
            vec![data(PAGE_SIZE - 1, &[0xaa, 0xbb])]
        );
        #[cfg(target_os = "linux")]
        assert_eq!(fd_count(&p), 1);
        match kind {
            0 => fs::OpenOptions::new()
                .write(true)
                .open(&p)
                .unwrap()
                .set_len(0)
                .unwrap(),
            1 => fs::OpenOptions::new()
                .write(true)
                .open(&p)
                .unwrap()
                .set_len(EDIT_LIMIT + 2)
                .unwrap(),
            2 => {
                let mut f = fs::OpenOptions::new().write(true).open(&p).unwrap();
                f.write_all(&[1]).unwrap();
                f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
                    .unwrap();
            }
            3 => {
                fs::rename(&p, t.path("old-paged.bin")).unwrap();
                fs::File::create(&p)
                    .unwrap()
                    .set_len(EDIT_LIMIT + 1)
                    .unwrap();
            }
            _ => fs::remove_file(&p).unwrap(),
        }
        for requested in [
            range(0, 1),
            range(3 * PAGE_SIZE, 3 * PAGE_SIZE + 1),
            range(PAGE_SIZE - 1, PAGE_SIZE + 1),
        ] {
            assert!(matches!(
                d.read_range(requested),
                Err(Error::SourceChanged | Error::SourceCheck(_))
            ));
            assert_eq!(d.read_stats().cached_pages, 0);
        }
        drop(d);
        if p.exists() {
            fs::remove_file(&p).unwrap();
        }
    }
}

// 22/23 follow-up: the last cancellation callback itself is external code;
// returning false does not establish that the source is still unchanged.
struct CallbackMutation<'a> {
    path: &'a Path,
    stage: Stage,
    at: u64,
    arm_initially: bool,
    armed: bool,
    fired: usize,
    mutate: bool,
    cancel: bool,
    remove_access: bool,
}
impl Control for CallbackMutation<'_> {
    fn progress(&mut self, p: Progress) {
        if p.stage == self.stage && p.processed == self.at {
            self.armed = true;
        }
    }
    fn cancelled(&mut self) -> bool {
        if (self.armed || self.arm_initially) && self.fired == 0 {
            self.fired += 1;
            if self.mutate {
                if self.remove_access {
                    // The handle remains readable but the named path cannot be
                    // verified. Use a disposable directory on Unix.
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(
                            self.path.parent().unwrap(),
                            fs::Permissions::from_mode(0o000),
                        )
                        .unwrap();
                    }
                    #[cfg(not(unix))]
                    fs::remove_file(self.path).unwrap();
                } else {
                    fs::OpenOptions::new()
                        .write(true)
                        .open(self.path)
                        .unwrap()
                        .set_len(1)
                        .unwrap();
                }
            }
            self.cancel
        } else {
            false
        }
    }
}
fn mutation<'a>(
    path: &'a Path,
    stage: Stage,
    at: u64,
    mutate: bool,
    cancel: bool,
) -> CallbackMutation<'a> {
    CallbackMutation {
        path,
        stage,
        at,
        arm_initially: false,
        armed: false,
        fired: 0,
        mutate,
        cancel,
        remove_access: false,
    }
}
fn callback_source_error<T>(outcome: Result<T, Error>) {
    assert!(matches!(
        outcome,
        Err(Error::SourceChanged | Error::SourceCheck(_))
    ));
}
#[test]
fn final_open_callback_cannot_publish_stale_source() {
    let t = Temp::new();
    for name in ["small.bin", "sample.hex", "large.bin"] {
        for (mutate, cancel) in [(false, false), (false, true), (true, false), (true, true)] {
            let p = t.path(name);
            match name {
                "small.bin" => fs::write(&p, [0x11, 0x22, 0x33]).unwrap(),
                "sample.hex" => fs::write(&p, A).unwrap(),
                _ => fs::File::create(&p)
                    .unwrap()
                    .set_len(EDIT_LIMIT + 1)
                    .unwrap(),
            }
            let mut c = mutation(&p, Stage::VerifySource, 1, mutate, cancel);
            let result = Document::open_with_control(&p, OpenOptions::default(), &mut c);
            assert_eq!(c.fired, 1);
            if mutate {
                callback_source_error(result);
            } else if cancel {
                assert!(matches!(result, Err(Error::Cancelled)));
            } else {
                drop(result.expect("normal open"));
            }
            #[cfg(target_os = "linux")]
            assert_eq!(fd_count(&p), 0);
            // Failure never retains a source handle; a clean new attempt works.
            match name {
                "small.bin" => fs::write(&p, [0x11, 0x22, 0x33]).unwrap(),
                "sample.hex" => fs::write(&p, A).unwrap(),
                _ => fs::File::create(&p)
                    .unwrap()
                    .set_len(EDIT_LIMIT + 1)
                    .unwrap(),
            }
            let d = open(&p);
            assert_eq!(
                d.defined_bytes(),
                match name {
                    "small.bin" => 3,
                    "sample.hex" => 2,
                    _ => EDIT_LIMIT + 1,
                }
            );
            drop(d);
        }
    }
}
#[test]
fn paged_callbacks_verify_before_delivering_or_cancelling() {
    let t = Temp::new();
    for (variant, request, mode, arm_initially, trigger) in [
        ("cached hit", range(0, 1), ReadMode::Visible, false, 1),
        (
            "cold miss",
            range(PAGE_SIZE, PAGE_SIZE + 1),
            ReadMode::Visible,
            false,
            1,
        ),
        (
            "cross page",
            range(PAGE_SIZE - 1, PAGE_SIZE + 1),
            ReadMode::Visible,
            false,
            2,
        ),
        (
            "sequential",
            range(PAGE_SIZE - 1, PAGE_SIZE + 1),
            ReadMode::Sequential,
            false,
            2,
        ),
        (
            "initial cancellation",
            range(0, 1),
            ReadMode::Visible,
            true,
            0,
        ),
        ("progress zero", range(0, 1), ReadMode::Visible, false, 0),
        (
            "intermediate page",
            range(PAGE_SIZE - 1, PAGE_SIZE + 1),
            ReadMode::Visible,
            false,
            1,
        ),
        ("empty request", range(0, 0), ReadMode::Visible, false, 0),
    ] {
        for (mutate, cancel) in [(false, false), (false, true), (true, false), (true, true)] {
            let p = t.path("paged.bin");
            let mut f = fs::File::create(&p).unwrap();
            f.set_len(EDIT_LIMIT + 1).unwrap();
            f.write_all(&[0x11]).unwrap();
            f.seek(SeekFrom::Start(PAGE_SIZE - 1)).unwrap();
            f.write_all(&[0xaa, 0xbb]).unwrap();
            drop(f);
            let mut d = open(&p);
            assert_eq!(d.read_range(range(0, 1)).unwrap(), vec![data(0, &[0x11])]);
            let mut c = mutation(&p, Stage::ReadRange, trigger, mutate, cancel);
            c.arm_initially = arm_initially;
            let result = d.read_with_control(request, mode, &mut c);
            assert_eq!(c.fired, 1, "{variant}");
            if mutate {
                // A mid-request shortened file can produce a confirmed short
                // read, which remains the primary failure; no stale result.
                assert!(
                    matches!(
                        result,
                        Err(Error::SourceChanged
                            | Error::SourceCheck(_)
                            | Error::IncompleteRead { .. })
                    ),
                    "{variant}"
                );
                assert_eq!(d.read_stats().cached_pages, 0, "{variant}");
                assert!(
                    matches!(d.read_range(range(0, 1)), Err(Error::SourceChanged)),
                    "{variant}"
                );
                drop(d);
                let mut d = open(&p);
                assert_eq!(d.read_range(range(0, 1)).unwrap(), vec![data(0, &[0x11])]);
            } else {
                if cancel {
                    assert!(matches!(result, Err(Error::Cancelled)), "{variant}");
                } else {
                    let expected = if request.is_empty() {
                        vec![]
                    } else if request.start() == 0 {
                        vec![data(0, &[0x11])]
                    } else if request.start() == PAGE_SIZE {
                        vec![data(PAGE_SIZE, &[0xbb])]
                    } else {
                        vec![data(PAGE_SIZE - 1, &[0xaa, 0xbb])]
                    };
                    assert_eq!(result.unwrap(), expected, "{variant}");
                }
                assert_eq!(d.read_range(range(0, 1)).unwrap(), vec![data(0, &[0x11])]);
                drop(d);
            }
            #[cfg(target_os = "linux")]
            assert_eq!(fd_count(&p), 0, "{variant}");
        }
    }
}
#[cfg(unix)]
#[test]
fn final_named_source_check_failure_wins_over_cancellation() {
    use std::os::unix::fs::PermissionsExt;
    // Permission denial must be genuine; a root process cannot demonstrate it.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let t = Temp::new();
    let dir = t.path("source");
    fs::create_dir(&dir).unwrap();
    let p = dir.join("source.bin");
    for paged in [false, true] {
        fs::File::create(&p)
            .unwrap()
            .set_len(if paged { EDIT_LIMIT + 1 } else { 10 })
            .unwrap();
        if paged {
            let mut d = open(&p);
            d.read_range(range(0, 1)).unwrap();
            let mut c = mutation(&p, Stage::ReadRange, 1, true, true);
            c.remove_access = true;
            let result = d.read_with_control(range(0, 1), ReadMode::Visible, &mut c);
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(matches!(result, Err(Error::SourceCheck(_))));
            assert_eq!(d.read_stats().cached_pages, 0);
            assert!(matches!(
                d.read_range(range(0, 1)),
                Err(Error::SourceChanged)
            ));
        } else {
            let mut c = mutation(&p, Stage::VerifySource, 1, true, true);
            c.remove_access = true;
            let result = Document::open_with_control(&p, OpenOptions::default(), &mut c);
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
            assert!(matches!(result, Err(Error::SourceCheck(_))));
        }
    }
}

#[test]
fn segment_wrap_and_linear_addresses_match_independent_byte_oracle() {
    use std::collections::BTreeMap;
    let t = Temp::new();
    let compare = |text: String, expected: BTreeMap<u64, u8>| {
        let path = t.write("oracle.hex", &text);
        let mut d = open(&path);
        assert_eq!(d.defined_bytes(), expected.len() as u64);
        assert_eq!(
            d.source_opt().unwrap().fingerprint(),
            Some(Sha256::digest(text.as_bytes()).into())
        );
        let bounds = range(
            expected.first_key_value().map_or(0, |(a, _)| *a),
            expected.last_key_value().map_or(0, |(a, _)| a + 1),
        );
        assert_eq!(d.bounds(), bounds);
        let fragments = d.read_range(bounds).unwrap();
        let mut observed = BTreeMap::new();
        let mut cursor = bounds.start();
        for f in fragments {
            match f {
                Fragment::Data { start, bytes } => {
                    assert_eq!(start, cursor);
                    for (i, b) in bytes.iter().enumerate() {
                        observed.insert(start + i as u64, *b);
                    }
                    cursor += bytes.len() as u64;
                }
                Fragment::Gap { start, len } => {
                    assert_eq!(start, cursor);
                    assert!(len > 0);
                    cursor += len;
                }
            }
        }
        assert_eq!(cursor, bounds.end());
        assert_eq!(observed, expected);
    };
    for kind in [2, 4] {
        for extra in [None, Some(0x22), Some(0xaa)] {
            let base = if kind == 2 { 0x1000u16 } else { 1u16 };
            let mut text = hex_record(0, kind, &base.to_be_bytes());
            text.push_str(&hex_record(0xffff, 0, &[0x11, 0x22]));
            if let Some(b) = extra {
                text.push_str(&hex_record(0, 0, &[b]));
            }
            text.push_str(&hex_record(0, 1, &[]));
            if kind == 2 && extra == Some(0xaa) {
                assert!(matches!(
                    error(&t.write("conflict.hex", text)),
                    Error::Conflict {
                        address: 0x10000,
                        first_line: 2,
                        second_line: 3
                    }
                ));
            } else {
                let mut expected = BTreeMap::from([
                    (0x1ffff, 0x11),
                    (if kind == 2 { 0x10000 } else { 0x20000 }, 0x22),
                ]);
                if let Some(b) = extra {
                    expected.insert(0x10000, b);
                }
                compare(text, expected);
            }
        }
    }
    for base in [0u16, 0x1234, 0xffff] {
        for (offset, n) in [
            (0xfffeu16, 2),
            (0xfffe, 3),
            (0xfffe, 4),
            (0xffff, 1),
            (0xffff, 255),
        ] {
            let bytes: Vec<_> = (0..n).map(|i| (i * 29 + 17) as u8).collect();
            let text = format!(
                "{}{}{}",
                hex_record(0, 2, &base.to_be_bytes()),
                hex_record(offset, 0, &bytes),
                hex_record(0, 1, &[])
            );
            let expected = bytes
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    (
                        (u64::from(base) << 4) + u64::from(offset.wrapping_add(i as u16)),
                        *b,
                    )
                })
                .collect();
            compare(text, expected);
        }
    }
    let text = format!(
        "{}{}{}\n{}{}{}{}{}{}",
        hex_record(0, 2, &[0x10, 0]),
        hex_record(0xffff, 0, &[1, 2]),
        hex_record(0, 3, &[0x12, 0x34, 0x56, 0x78]),
        hex_record(0, 4, &[0, 2]),
        hex_record(0xffff, 0, &[3, 4]),
        hex_record(0, 5, &[1, 2, 3, 4]),
        hex_record(0, 2, &[0x30, 0]),
        hex_record(0xffff, 0, &[4, 4]),
        hex_record(0, 1, &[])
    );
    compare(
        text.clone(),
        BTreeMap::from([
            (0x1ffff, 1),
            (0x10000, 2),
            (0x2ffff, 3),
            (0x30000, 4),
            (0x3ffff, 4),
        ]),
    );
    let doc = open(&t.write("mode.hex", text));
    assert_eq!(
        doc.start_addresses().unwrap().records(),
        &[
            StartRecord {
                line: 3,
                address: StartAddress::Segment {
                    cs: 0x1234,
                    ip: 0x5678
                }
            },
            StartRecord {
                line: 7,
                address: StartAddress::Linear(0x01020304)
            },
        ]
    );
}

#[test]
fn sparse_fast_and_overlap_paths_agree_with_byte_oracle() {
    use std::collections::BTreeMap;
    let temp = Temp::new();
    for seed in 0..200u16 {
        let mut text = String::new();
        let mut expected = BTreeMap::<u64, (u8, u64)>::new();
        let mut conflict = None;
        let count = usize::from(seed % 15);
        let mut records: Vec<_> = (0..count)
            .map(|i| {
                let a = if seed % 2 == 0 { i * 4 } else { i * 2 };
                let b = if seed % 2 == 0 {
                    if i % 3 == 0 { 3 } else { 4 }
                } else {
                    3
                };
                (a, b)
            })
            .collect();
        if seed % 3 == 0 {
            records.reverse();
        }
        if seed % 5 == 0 && count > 0 {
            records.push(records[0]);
        }
        for (i, (a, n)) in records.iter().enumerate() {
            let bytes: Vec<_> = (0..*n)
                .map(|j| {
                    let addr = a + j;
                    let b = if addr % 7 == 0 {
                        255
                    } else {
                        (addr * 17 + seed as usize) as u8
                    };
                    if seed % 11 == 0 && i + 1 == records.len() {
                        b ^ 1
                    } else {
                        b
                    }
                })
                .collect();
            text.push_str(&hex_record(*a as u16, 0, &bytes));
            for (j, b) in bytes.iter().enumerate() {
                let addr = (*a + j) as u64;
                let line = i as u64 + 1;
                if let Some(&(old, first)) = expected.get(&addr) {
                    if old != *b {
                        let c = (addr, first, line);
                        if conflict.is_none_or(|old| c < old) {
                            conflict = Some(c);
                        }
                    }
                } else {
                    expected.insert(addr, (*b, line));
                }
            }
        }
        text.push_str(&hex_record(0, 1, &[]));
        let path = temp.write("random.hex", text);
        match conflict {
            Some(c) => assert!(
                matches!(error(&path), Error::Conflict{address,first_line,second_line} if (address,first_line,second_line)==c)
            ),
            None => {
                let mut d = open(&path);
                assert_eq!(d.defined_bytes(), expected.len() as u64);
                let bounds = range(
                    expected.first_key_value().map_or(0, |(a, _)| *a),
                    expected.last_key_value().map_or(0, |(a, _)| a + 1),
                );
                assert_eq!(d.bounds(), bounds);
                let mut actual = BTreeMap::new();
                let mut cursor = bounds.start();
                for f in d.read_range(bounds).unwrap() {
                    match f {
                        Fragment::Data { start, bytes } => {
                            assert_eq!(cursor, start);
                            cursor += bytes.len() as u64;
                            for (i, b) in bytes.into_iter().enumerate() {
                                actual.insert(start + i as u64, b);
                            }
                        }
                        Fragment::Gap { start, len } => {
                            assert_eq!(cursor, start);
                            cursor += len;
                        }
                    }
                }
                assert_eq!(cursor, bounds.end());
                assert_eq!(
                    actual,
                    expected.into_iter().map(|(a, (b, _))| (a, b)).collect()
                );
            }
        }
    }
}

#[test]
fn structured_hex_errors_include_physical_line_and_format_choice() {
    let t = Temp::new();
    // Empty data is checksum-valid, and EOF errors occur at exact physical lines.
    for (suffix, kind, line) in [
        (":0000000000", HexErrorKind::EmptyDataRecord, 3),
        (
            ":00000001FF\r\n:00000001FF",
            HexErrorKind::RecordAfterEof,
            4,
        ),
        (
            ":00000001FF\n:01001000AA45",
            HexErrorKind::RecordAfterEof,
            4,
        ),
    ] {
        // Use a validated first record, then mixed line endings and blank line.
        let text = format!(
            "{}{}",
            hex_record(0x10, 0, &[0xaa]).replace('\n', "\r\n") + "\n",
            suffix
        );
        let file = t.write("error.hex", &text);
        for op in [OpenOptions::default(), explicit(Format::IntelHex)] {
            assert!(
                matches!(Document::open(&file,op),Err(Error::Hex{line:l,reason:r}) if (l,r)==(line,kind))
            );
        }
        let mut raw = Document::open(&file, explicit(Format::Binary)).unwrap();
        assert_eq!(
            raw.read_range(raw.bounds()).unwrap(),
            vec![data(0, text.as_bytes())]
        );
    }
    let record = hex_record(0, 0, &[0xff; 255]).replace('\n', "\r\n");
    let mut d = open(&t.write("max.hex", record + &hex_record(0, 1, &[])));
    assert_eq!(
        d.read_range(d.bounds()).unwrap(),
        vec![data(0, &[0xff; 255])]
    );
    let duplicate = format!(
        "{}{}{}{}{}",
        hex_record(0, 2, &[0x10, 0]),
        hex_record(0xffff, 0, &[0x11, 0x22]),
        hex_record(0, 0, &[0x22]),
        hex_record(0, 0, &[0xaa]),
        hex_record(0, 1, &[])
    );
    assert!(matches!(
        error(&t.write("duplicate.hex", duplicate)),
        Error::Conflict {
            address: 0x10000,
            first_line: 2,
            second_line: 4
        }
    ));
}

#[test]
fn appended_bytes_at_final_read_are_rejected_and_reopen_is_clean() {
    struct Append<'a>(&'a Path, bool);
    impl Control for Append<'_> {
        fn progress(&mut self, p: Progress) {
            if !self.1 && p.stage == Stage::ReadSource && p.total == Some(p.processed) {
                fs::OpenOptions::new()
                    .append(true)
                    .open(self.0)
                    .unwrap()
                    .write_all(&[0x99])
                    .unwrap();
                self.1 = true;
            }
        }
    }
    let temp = Temp::new();
    let path = temp.write("bin.bin", [0, 0xff]);
    let mut hook = Append(&path, false);
    assert!(matches!(
        Document::open_with_control(&path, OpenOptions::default(), &mut hook),
        Err(Error::SourceChanged)
    ));
    assert!(hook.1);
    let mut doc = open(&path);
    assert_eq!(
        doc.read_range(doc.bounds()).unwrap(),
        vec![data(0, &[0, 0xff, 0x99])]
    );
}

#[test]
fn read_only_probe_and_defined_interval_do_not_materialize_gaps() {
    use bineditor_tool_core::{
        ByteRange, Control, Document, Error, NoControl, OpenOptions, SourceInfo,
    };
    let temp = common::Temp::new();
    let a = temp.path("query.hex");
    std::fs::write(
        &a,
        b":01000000AA55\n:02000004FFFFFC\n:01FFFF00FF02\n:00000001FF\n",
    )
    .unwrap();
    let alias = temp.path("other.otp");
    std::fs::hard_link(&a, &alias).unwrap();
    let source = SourceInfo::probe(&a).unwrap();
    assert!(source.same_snapshot(&SourceInfo::probe(&alias).unwrap()));
    let doc = Document::open(&a, OpenOptions::default()).unwrap();
    assert!(source.same_snapshot(doc.source_opt().unwrap()));
    assert_eq!(doc.defined_in(doc.bounds(), &mut NoControl).unwrap(), 2);
    assert_eq!(
        doc.defined_in(ByteRange::new(1, 0xffff_ffff).unwrap(), &mut NoControl)
            .unwrap(),
        0
    );
    assert_eq!(
        doc.defined_in(ByteRange::new(1, 0x1_0000_0000).unwrap(), &mut NoControl)
            .unwrap(),
        1
    );
    assert!(matches!(
        doc.defined_in(ByteRange::new(0, 0x1_0000_0001).unwrap(), &mut NoControl),
        Err(Error::OutOfBounds { .. })
    ));
    struct Cancel;
    impl Control for Cancel {
        fn cancelled(&mut self) -> bool {
            true
        }
    }
    assert!(matches!(
        doc.defined_in(doc.bounds(), &mut Cancel),
        Err(Error::Cancelled)
    ));
    std::fs::write(&a, b"changed").unwrap();
    assert!(!source.same_snapshot(&SourceInfo::probe(&a).unwrap()));
    assert!(SourceInfo::probe(temp.path("missing.bin")).is_err());
}
