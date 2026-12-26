// Actual full-frame status rendering and input tests. A text shape is
// considered readable only if its complete galley lies inside its clip.
fn status_texts(out: &egui::FullOutput) -> Vec<(String, egui::Rect, egui::Rect)> {
    fn visit(s: &egui::Shape, clip: egui::Rect, texts: &mut Vec<(String, egui::Rect, egui::Rect)>) {
        match s {
            egui::Shape::Text(t) => texts.push((
                t.galley.text().to_owned(),
                t.galley.rect.translate(t.pos.to_vec2()),
                clip,
            )),
            egui::Shape::Vec(v) => {
                for s in v {
                    visit(s, clip, texts);
                }
            }
            _ => {}
        }
    }
    let mut texts = Vec::new();
    for s in &out.shapes {
        visit(&s.shape, s.clip_rect, &mut texts);
    }
    texts
}
fn status_readable(out: &egui::FullOutput, phrase: &str) -> Option<Pos2> {
    status_texts(out).into_iter().find_map(|(s, r, c)| {
        (s.contains(phrase) && c.expand(0.5).contains_rect(r)).then_some(r.center())
    })
}
fn status_click(h: &mut EditUi, p: Pos2) {
    let event = |pressed| egui::Event::PointerButton {
        pos: p,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![egui::Event::PointerMoved(p), event(true)]);
    h.frame(vec![event(false)]);
}
const STATUS_HIGH: &[u8] = b":02000004FFFFFC\n:01FFFC00AA5A\n:01FFFF00BB46\n:00000001FF\n";
// Required summary must be readable on the initial viewport, never by
// scrolling and never by matching a toolbar or grid label elsewhere.
fn status_summary_visible(h: &mut EditUi, phrases: &[&str]) {
    let out = h.frame(vec![]);
    let bottom = h.screen.y - if h.screen.x < 900.0 { 168.0 } else { 128.0 };
    let texts: Vec<_> = status_texts(&out)
        .into_iter()
        .filter(|(_, r, _)| r.min.y >= bottom - 0.5)
        .collect();
    for phrase in phrases {
        assert!(
            texts
                .iter()
                .any(|(s, r, c)| s.contains(phrase) && c.expand(0.5).contains_rect(*r)),
            "summary not fully visible: {phrase:?} at {:?}: {texts:?}",
            h.screen
        );
    }
}
const HIGH_SUMMARY: &[&str] = &[
    "長度 / Length: 0x4 (4) Bytes",
    "全檔定義 / File defined: 0x2 (2) Bytes",
    "選取 / Selection 0xFFFFFFFC (4294967292)",
    "0x1 (1) 位址 / addresses",
    "0x1 (1) Bytes",
    "已定義 / Defined: 0x1 (1)",
    "Byte 0xFFFFFFFC (4294967292)",
    "插入 / Insert",
    "未修改 / Unmodified",
    "HEX",
    "尚無法儲存 / Save unavailable",
];

#[test]
fn sparse_status_direct_shift_error_visible_and_dismissible() {
    for size in [
        egui::vec2(1060., 640.),
        egui::vec2(680., 440.),
        egui::vec2(1440., 900.),
        egui::vec2(848., 512.),
    ] {
        let mut h = EditUi::new();
        h.screen = size;
        if size.x == 848. {
            h.ctx.set_zoom_factor(1.25);
        }
        h.open("high.hex", STATUS_HIGH, false);
        h.click("AA");
        h.typing(Key::C, "c");
        h.typing(Key::C, "c");
        c_undo(&mut h);
        h.click("AA");
        assert_eq!(h.tab().position.selection.unwrap().cursor, 0xffff_fffc);
        h.key(Key::Insert, Modifiers::NONE, None);
        let version = h.tab().content_version();
        let history = h.app.ws.history_summary();
        assert_eq!(history.redo, 1);
        status_summary_visible(&mut h, HIGH_SUMMARY);
        h.typing(Key::A, "a");
        h.typing(Key::A, "a");
        assert!(
            h.app
                .ws
                .failure
                .as_ref()
                .unwrap()
                .contains("Shifted last address 0x100000000 exceeds 0xFFFFFFFF")
        );
        let out = h.frame(vec![]);
        for (label, rect, clip) in status_texts(&out).iter().filter(|(s, _, _)| {
            s.contains("Shift") || s.contains("Dismiss") || s.contains("Following addresses")
        }) {
            println!("{label:?} text={rect:?} clip={clip:?}");
        }
        assert_eq!(h.tab().content_version(), version);
        assert_eq!(h.app.ws.history_summary(), history);
        assert_eq!(h.tab().cell(0xffff_fffc), Cell::Data(0xaa));
        assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xbb));
        assert_eq!(h.tab().defined_count(), 2);
        assert_eq!(
            std::fs::read(h.temp.0.join("high.hex")).unwrap(),
            STATUS_HIGH
        );
        assert!(
            status_readable(&out, "Shift does not update pointers").is_some(),
            "warning clipped"
        );
        assert!(
            status_readable(&out, "Shifted last address 0x100000000 exceeds 0xFFFFFFFF").is_some(),
            "direct input failure clipped"
        );
        assert!(
            status_readable(&out, "長度 / Length").is_some(),
            "document length clipped"
        );
        assert!(
            status_readable(&out, "Byte 0xFFFFFFFC").is_some(),
            "current byte address clipped"
        );
        status_summary_visible(&mut h, HIGH_SUMMARY);
        let p = status_readable(&out, "清除 / Dismiss").expect("dismiss clipped");
        status_click(&mut h, p);
        assert!(h.app.ws.failure.is_none());
        assert!(status_readable(&h.frame(vec![]), "Shifted last address").is_none());
        status_summary_visible(&mut h, HIGH_SUMMARY);
        println!("direct shift failure and Dismiss visible at {size:?}");
    }
}

// Get individual painted lines, including those in multiline messages,
// instead of assuming that a partially clipped galley is readable.
fn status_readable_line(out: &egui::FullOutput, phrase: &str) -> Option<Pos2> {
    fn row(s: &egui::Shape, clip: egui::Rect, phrase: &str) -> Option<Pos2> {
        match s {
            egui::Shape::Text(t) => t.galley.rows.iter().find_map(|line| {
                let rect = line.rect().translate(t.pos.to_vec2());
                (line.text().contains(phrase) && clip.expand(0.5).contains_rect(rect))
                    .then_some(rect.center())
            }),
            egui::Shape::Vec(v) => v.iter().find_map(|s| row(s, clip, phrase)),
            _ => None,
        }
    }
    out.shapes
        .iter()
        .find_map(|s| row(&s.shape, s.clip_rect, phrase))
}
fn status_assert_visible(h: &mut EditUi, labels: &[&str]) {
    let out = h.frame(vec![]);
    for phrase in labels {
        assert!(
            status_readable(&out, phrase).is_some(),
            "not fully readable {phrase:?} in screen {:?}: {:?}",
            h.screen,
            status_texts(&out)
                .into_iter()
                .filter(|(s, _, _)| s.contains(phrase))
                .collect::<Vec<_>>()
        );
    }
}
#[test]
fn sparse_status_outside_and_success_at_representative_viewports() {
    for size in [
        egui::vec2(1060., 640.),
        egui::vec2(680., 440.),
        egui::vec2(1440., 900.),
        egui::vec2(848., 512.),
    ] {
        let mut h = EditUi::new();
        h.screen = size;
        if size.x == 848. {
            h.ctx.set_zoom_factor(1.25);
        }
        h.open("hole.hex", HEX_A, false);
        let out = h.frame(vec![]);
        let a = find_text(&out, "AA").unwrap();
        let b = find_text(&out, "BB").unwrap();
        let step = (b.x - a.x) / 3.;
        status_click(&mut h, a + egui::vec2(step, 0.));
        assert_eq!(h.tab().position.selection.unwrap().cursor, 0x1001);
        h.key(Key::Insert, Modifiers::NONE, None);
        let rows = h.tab().visible_rows;
        status_assert_visible(
            &mut h,
            &[
                "Following addresses +1",
                "Shift does not update pointers",
                "長度 / Length",
                "Byte 0x1001",
            ],
        );
        status_click(&mut h, b + egui::vec2(step, 0.));
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        assert_eq!(h.tab().cell(0x1001), Cell::Gap);
        assert_eq!(h.tab().defined_count(), 2);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert!(h.app.grid.draft.is_none());
        status_assert_visible(
            &mut h,
            &[
                "Following addresses +1",
                "Select one editable Byte",
                "長度 / Length",
            ],
        );
        assert_eq!(h.tab().visible_rows, rows);
        // Genuine insertion and Undo. Undo's Complete notice remains
        // readable while still in Insert mode; no fake notice injection.
        // Recompute hit centers from the already-presented current frame
        // (zoom, font and viewport can change coordinate quantization).
        let out = h.frame(vec![]);
        let a = find_text(&out, "AA").unwrap();
        let b = find_text(&out, "BB").unwrap();
        let p = a + (b - a) / 3.;
        status_click(&mut h, p);
        println!(
            "reselection: p={p:?} selection={:?} allowed={} blocked={} focus={}",
            h.tab().position.selection,
            h.tab().hex_input,
            h.tab().outside_input_blocked,
            h.ctx.memory(|m| m.has_focus(grid::grid_id()))
        );
        h.typing(Key::C, "c");
        h.typing(Key::C, "c");
        assert_eq!(
            h.tab().cell(0x1001),
            Cell::Data(0xcc),
            "viewport {:?}, notice {:?}",
            size,
            h.app.ws.notice
        );
        assert_eq!(h.tab().cell(0x1004), Cell::Data(0xbb));
        assert_eq!(h.tab().defined_count(), 3);
        status_summary_visible(
            &mut h,
            &[
                "長度 / Length: 0x5 (5) Bytes",
                "全檔定義 / File defined: 0x3 (3) Bytes",
                "已修改 / Modified",
                "尚無法儲存 / Save unavailable",
            ],
        );
        c_undo(&mut h);
        status_summary_visible(
            &mut h,
            &["未修改 / Unmodified", "長度 / Length: 0x4 (4) Bytes"],
        );
        assert_eq!(h.tab().defined_count(), 2);
        assert_eq!(h.tab().cell(0x1001), Cell::Gap);
        assert_eq!(h.tab().cell(0x1003), Cell::Data(0xbb));
        status_assert_visible(
            &mut h,
            &[
                "Following addresses +1",
                "Shift does not update pointers",
                "完成 / Complete",
                "長度 / Length",
            ],
        );
        assert_eq!(h.tab().visible_rows, rows);
        // A single real timer test is sufficient: the other sizes test
        // rendering, while expiration is size-independent.
        if size.x == 1060. {
            std::thread::sleep(Duration::from_millis(3100));
            h.frame(vec![]);
            let out = h.frame(vec![]);
            assert!(h.app.ws.notice.is_none());
            assert!(status_readable(&out, "完成 / Complete").is_none());
            assert_eq!(h.tab().visible_rows, rows);
        }
        h.key(Key::Insert, Modifiers::NONE, None);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "Shift does not update pointers").is_none());
        assert!(status_readable(&out, "長度 / Length").is_some());
        assert_eq!(h.tab().visible_rows, rows);
        assert_eq!(std::fs::read(h.temp.0.join("hole.hex")).unwrap(), HEX_A);
        println!(
            "viewport {size:?}: outside blocked, warning/selection/length visible, insert & Undo/notice, mode switch, stable rows={rows}"
        );
    }
}

#[test]
fn sparse_status_long_error_and_progress_actions_remain_reachable() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.open("read.bin", &[0xaa; 128], true);
    let rows = h.tab().visible_rows;
    let (release, cancelled) = h.app.ws.hold_visible_read_for_test(&h.ctx);
    h.app.ws.record_failure(format!(
        "{}END-ERROR-SENTINEL",
        "long error line\n".repeat(25)
    ));
    let out = h.frame(vec![]);
    assert!(status_readable(&out, "取消 / Cancel").is_some());
    assert!(status_readable(&out, "清除 / Dismiss").is_some());
    assert!(status_readable(&out, "Reading").is_some());
    status_summary_visible(
        &mut h,
        &[
            "長度 / Length: 0x80 (128) Bytes",
            "0x1 (1) 位址 / addresses · 0x1 (1) Bytes",
            "BIN",
            "指定唯讀 / Requested read-only",
        ],
    );
    assert!(!cancelled());
    let anchor = status_readable_line(&out, "long error line").expect("first message row readable");
    let mut last = false;
    for _ in 0..30 {
        h.frame(vec![
            egui::Event::PointerMoved(anchor),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -75.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
        for _ in 0..4 {
            let out = h.frame(vec![]);
            assert_eq!(h.tab().visible_rows, rows);
            assert!(status_readable(&out, "清除 / Dismiss").is_some());
            assert!(status_readable(&out, "取消 / Cancel").is_some());
            assert!(!cancelled(), "layout caused unrelated read demand");
            assert!(status_readable(&out, "0x1 (1) 位址 / addresses · 0x1 (1) Bytes").is_some());
            assert!(status_readable(&out, "長度 / Length: 0x80 (128) Bytes").is_some());
            if status_readable_line(&out, "END-ERROR-SENTINEL").is_some() {
                last = true;
                break;
            }
        }
        if last {
            break;
        }
    }
    assert!(last, "last line of long failure not reachable");
    let out = h.frame(vec![]);
    status_click(&mut h, status_readable(&out, "清除 / Dismiss").unwrap());
    assert!(h.app.ws.failure.is_none());
    assert_eq!(h.tab().visible_rows, rows);
    assert!(!cancelled());
    // Reap successful held read; its geometry remains fixed on both sides.
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let out = h.frame(vec![]);
    assert!(status_readable(&out, "取消 / Cancel").is_none());
    assert_eq!(h.tab().visible_rows, rows);
    assert!(status_readable(&out, "Following addresses +1").is_none());
    // Actual click on Retry read: a retryable active error is cleared.
    h.app.ws.active_tab_mut().unwrap().error = Some("synthetic retryable read failure".into());
    let out = h.frame(vec![]);
    let retry = status_readable(&out, "重試讀取 / Retry read").unwrap();
    status_click(&mut h, retry);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert!(h.tab().error.is_none());
    assert_eq!(h.tab().visible_rows, rows);
    // A genuine controlled opening keeps a real second open queued.
    let path = h.temp.0.join("pending.bin");
    let queued = h.temp.0.join("queued.bin");
    std::fs::write(&path, b"new").unwrap();
    std::fs::write(&queued, b"not opened").unwrap();
    let release = crate::workspace::tests::hold_checked_open(&mut h.app.ws, &h.ctx, path, false);
    h.app
        .ws
        .launch_open(OpenRequest::new(queued, OpenOptions::default()), &h.ctx);
    assert!(h.app.ws.queued.is_some());
    std::thread::sleep(Duration::from_millis(320));
    let out = h.frame(vec![]);
    assert!(status_readable(&out, "One waiting").is_some());
    // Even overlapping primary error, queued open and a cancellable
    // operation must leave all corresponding controls reachable.
    h.app.ws.record_failure("queued-open primary error".into());
    let out = h.frame(vec![]);
    let withdraw = status_readable(&out, "撤回 / Withdraw").unwrap();
    let cancel = status_readable(&out, "取消 / Cancel").unwrap();
    assert!(status_readable(&out, "清除 / Dismiss").is_some());
    status_click(&mut h, withdraw);
    assert!(h.app.ws.queued.is_none());
    assert!(h.app.ws.opening());
    status_click(&mut h, cancel);
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().name(), "read.bin");
    assert_eq!(h.tab().visible_rows, rows);
    assert_eq!(
        std::fs::read(h.temp.0.join("read.bin")).unwrap(),
        [0xaa; 128]
    );
}

#[test]
fn sparse_status_summary_exact_counts_without_scrolling() {
    for size in [
        egui::vec2(1060., 640.),
        egui::vec2(680., 440.),
        egui::vec2(1440., 900.),
        egui::vec2(848., 512.),
    ] {
        let mut h = EditUi::new();
        h.screen = size;
        if size.x == 848. {
            h.ctx.set_zoom_factor(1.25);
        }
        h.open("hole.hex", HEX_A, false);
        h.key(Key::A, EditUi::ctrl(), None);
        assert_eq!(h.tab().position.selection.unwrap().range().len(), 4);
        assert_eq!(h.tab().selection_defined(), Some(2));
        status_summary_visible(
            &mut h,
            &[
                "選取 / Selection 0x1000 (4096)～0x1003 (4099)",
                "0x4 (4) 位址 / addresses · 0x4 (4) Bytes",
                "已定義 / Defined: 0x2 (2)",
                "全檔定義 / File defined: 0x2 (2) Bytes",
                "長度 / Length: 0x4 (4) Bytes",
                "覆寫 / Overwrite",
                "未修改 / Unmodified",
                "HEX",
            ],
        );
        let out = h.frame(vec![]);
        let a = find_text(&out, "AA").unwrap();
        let b = find_text(&out, "BB").unwrap();
        status_click(&mut h, a + (b - a) / 3.);
        h.key(
            Key::ArrowRight,
            Modifiers {
                shift: true,
                ..Modifiers::NONE
            },
            None,
        );
        assert_eq!(h.tab().position.selection.unwrap().range().start(), 0x1001);
        assert_eq!(h.tab().position.selection.unwrap().range().len(), 2);
        assert_eq!(h.tab().selection_defined(), Some(0));
        h.key(Key::Insert, Modifiers::NONE, None);
        status_summary_visible(
            &mut h,
            &[
                "選取 / Selection 0x1001 (4097)～0x1002 (4098)",
                "0x2 (2) 位址 / addresses · 0x2 (2) Bytes",
                "已定義 / Defined: 0x0 (0)",
                "全檔定義 / File defined: 0x2 (2) Bytes",
                "長度 / Length: 0x4 (4) Bytes",
                "插入 / Insert",
                "未修改 / Unmodified",
            ],
        );
        let rows = h.tab().visible_rows;
        let grid_y = find_text(&h.frame(vec![]), "Address").unwrap().y;
        h.app
            .ws
            .record_failure("synthetic selection summary and message".into());
        status_summary_visible(
            &mut h,
            &[
                "選取 / Selection 0x1001 (4097)～0x1002 (4098)",
                "0x2 (2) 位址 / addresses · 0x2 (2) Bytes",
                "已定義 / Defined: 0x0 (0)",
            ],
        );
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "synthetic selection summary and message").is_some());
        status_click(&mut h, status_readable(&out, "清除 / Dismiss").unwrap());
        assert_eq!(h.tab().visible_rows, rows);
        assert_eq!(find_text(&h.frame(vec![]), "Address").unwrap().y, grid_y);
        for (unit, range, count) in [
            (
                AddressUnit::TwoBytes,
                "0x800 (2048)～0x801 (2049)",
                "0x2 (2)",
            ),
            (AddressUnit::FourBytes, "0x400 (1024)", "0x1 (1)"),
        ] {
            h.app.ws.active_tab_mut().unwrap().position.unit = unit;
            status_summary_visible(
                &mut h,
                &[
                    range,
                    &format!("{count} 位址 / addresses · 0x2 (2) Bytes"),
                    "已定義 / Defined: 0x0 (0)",
                ],
            );
        }
        println!("sparse selection and grouped counts, first viewport, {size:?}");
    }
}

#[test]
fn status_summary_sparse_large_span_empty_and_read_only() {
    let edge = b":0100000011EE\n:02000004FFFFFC\n:01FFFF00FF02\n:00000001FF\n";
    for size in [
        egui::vec2(1060., 640.),
        egui::vec2(680., 440.),
        egui::vec2(848., 512.),
    ] {
        let mut h = EditUi::new();
        h.screen = size;
        if size.x == 848. {
            h.ctx.set_zoom_factor(1.25);
        }
        h.open("edge.hex", edge, false);
        h.key(Key::A, EditUi::ctrl(), None);
        h.key(Key::Insert, Modifiers::NONE, None);
        assert_eq!(h.tab().position.bounds.len(), 1u64 << 32);
        assert_eq!(h.tab().selection_defined(), Some(2));
        // Pointer at the current cursor's concrete end, not a dense data buffer.
        h.frame(vec![egui::Event::PointerGone]);
        status_summary_visible(
            &mut h,
            &[
                "選取 / Selection 0x0 (0)～0xFFFFFFFF (4294967295)",
                "0x100000000 (4294967296) 位址 / addresses",
                "0x100000000 (4294967296) Bytes",
                "長度 / Length: 0x100000000 (4294967296) Bytes",
                "全檔定義 / File defined: 0x2 (2) Bytes",
                "已定義 / Defined: 0x2 (2)",
                "插入 / Insert",
                "未修改 / Unmodified",
                "尚無法儲存 / Save unavailable",
            ],
        );
        h.app.ws.record_failure("edge limit status error".into());
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "edge limit status error").is_some());
        assert!(status_readable(&out, "0x100000000 (4294967296) 位址 / addresses").is_some());
        assert!(status_readable(&out, "尚無法儲存 / Save unavailable").is_some());
        status_click(&mut h, status_readable(&out, "清除 / Dismiss").unwrap());
        h.open("empty.hex", b":00000001FF\n", false);
        status_summary_visible(
            &mut h,
            &[
                "空檔 / Empty file · 0 Bytes",
                "長度 / Length: 0x0 (0) Bytes",
                "全檔定義 / File defined: 0x0 (0) Bytes",
                "HEX",
                "覆寫 / Overwrite",
            ],
        );
        h.open("bin.bin", &[0xaa, 0xbb, 0xcc], true);
        h.key(Key::A, EditUi::ctrl(), None);
        status_summary_visible(
            &mut h,
            &[
                "選取 / Selection 0x0 (0)～0x2 (2)",
                "0x3 (3) 位址 / addresses · 0x3 (3) Bytes",
                "長度 / Length: 0x3 (3) Bytes",
                "BIN",
                "指定唯讀 / Requested read-only",
            ],
        );
    }
}
