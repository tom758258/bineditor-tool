// Full egui input frames against editable HEX rather than a synthetic editor.
const HEX_A: &[u8] = b":01100000AA45\n:01100300BB31\n:00000001FF\n";
fn hex_select(h: &mut EditUi, a: u64, b: u64) {
    let t = h.app.ws.active_tab_mut().unwrap();
    t.position.choose_selection(
        model::Selection {
            anchor: a,
            cursor: b,
        },
        t.visible_rows,
    );
    t.hex_input = true;
    h.app.focus_grid = true;
    h.frame(vec![]);
}
fn hex_values(h: &EditUi, range: std::ops::Range<u64>, values: &[Option<u8>]) {
    assert_eq!(range.end - range.start, values.len() as u64);
    for (a, v) in range.zip(values) {
        assert_eq!(
            h.tab().cell(a),
            v.map_or(Cell::Gap, Cell::Data),
            "address {a:X}"
        );
    }
}
#[test]
fn sparse_frames_half_code_gaps_and_readonly() {
    let mut h = EditUi::new();
    let id = h.open("gap.hex", HEX_A, false);
    assert!(h.tab().editable());
    hex_select(&mut h, 0x1001, 0x1001);
    h.typing(Key::F, "f");
    assert!(h.app.grid.draft.is_some());
    assert_eq!(h.tab().cell(0x1001), Cell::Gap);
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(h.app.grid.draft.is_none());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    assert_eq!(h.tab().cell(0x1001), Cell::Data(0xff));
    assert_eq!(h.tab().defined_count(), 3);
    assert!(h.tab().modified_at(0x1001));
    assert!(!h.tab().modified_at(0x1002));
    hex_select(&mut h, 0x1001, 0x1002);
    assert_eq!(h.tab().selection_defined(), Some(1));
    c_undo(&mut h);
    hex_select(&mut h, 0x1001, 0x1002);
    assert_eq!(h.tab().selection_defined(), Some(0));
    c_redo(&mut h);
    hex_select(&mut h, 0x1001, 0x1002);
    assert_eq!(h.tab().selection_defined(), Some(1));
    assert_eq!(std::fs::read(h.temp.0.join("gap.hex")).unwrap(), HEX_A);
    h.open("readonly-gap.hex", HEX_A, true);
    hex_select(&mut h, 0x1001, 0x1001);
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    h.key(Key::Delete, Modifiers::NONE, None);
    assert_eq!(h.tab().cell(0x1001), Cell::Gap);
    assert!(!h.tab().modified());
    assert!(h.app.size_dialog.is_none());
    h.app.ws.switch(id);
    h.frame(vec![]);
    assert_eq!(h.tab().cell(0x1001), Cell::Data(0xff));
}
#[test]
fn sparse_frames_shift_delete_clear_anchor_and_append() {
    let mut h = EditUi::new();
    let id = h.open("shift.hex", HEX_A, false);
    hex_select(&mut h, 0x1001, 0x1001);
    h.key(Key::Insert, Modifiers::NONE, None);
    let warning = c_texts(&h.frame(vec![]));
    assert!(warning.iter().any(|l| l.contains("Following addresses +1")));
    assert!(
        warning
            .iter()
            .any(|l| l.contains("Shift does not update pointers"))
    );
    h.typing(Key::C, "c");
    h.typing(Key::D, "d");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    hex_values(
        &h,
        0x1000..0x1005,
        &[Some(0xaa), Some(0xcd), None, None, Some(0xbb)],
    );
    c_undo(&mut h);
    hex_values(&h, 0x1000..0x1004, &[Some(0xaa), None, None, Some(0xbb)]);
    c_redo(&mut h);
    c_undo(&mut h);
    hex_select(&mut h, 0x1002, 0x1001);
    c_delete(&mut h);
    let labels = c_texts(&h.frame(vec![]));
    assert!(labels.iter().any(|l| l.contains("Removed: 0x0 (0) Bytes")));
    h.click("刪除 / Delete 2 Bytes");
    c_settle(&mut h);
    hex_values(&h, 0x1000..0x1002, &[Some(0xaa), Some(0xbb)]);
    assert_eq!(h.tab().defined_count(), 2);
    c_undo(&mut h);
    hex_values(&h, 0x1000..0x1004, &[Some(0xaa), None, None, Some(0xbb)]);
    hex_select(&mut h, 0x1000, 0x1003);
    c_delete(&mut h);
    h.click("刪除 / Delete 4 Bytes");
    assert!(h.app.size_dialog.is_some());
    h.click("確認清空整份文件 / Confirm clearing the entire document");
    h.click("刪除 / Delete 4 Bytes");
    c_settle(&mut h);
    assert_eq!(h.tab().id, id);
    assert!(h.tab().position.bounds.is_empty());
    assert_eq!(h.tab().defined_count(), 0);
    assert!(h.tab().position.selection.is_none());
    h.app.open_size(false);
    assert!(h.app.size_dialog.is_none());
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("33".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    assert_eq!(
        h.tab().position.bounds,
        ByteRange::new(0x1000, 0x1001).unwrap()
    );
    assert_eq!(h.tab().cell(0x1000), Cell::Data(0x33));
    c_undo(&mut h);
    assert!(h.tab().position.bounds.is_empty());
    c_undo(&mut h);
    hex_values(&h, 0x1000..0x1004, &[Some(0xaa), None, None, Some(0xbb)]);
    assert!(!h.tab().modified());
    assert_eq!(std::fs::read(h.temp.0.join("shift.hex")).unwrap(), HEX_A);
}
#[test]
fn sparse_frames_fill_reverse_batches_and_narrow_preview() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1000., 700.);
    h.open("fill.hex", HEX_A, false);
    hex_select(&mut h, 0x1003, 0x1000);
    let orig = h.tab().position.selection;
    h.app
        .open_pattern(EditKind::Fill, false, false, "AA 55".into());
    h.frame(vec![]);
    h.click("取消 / Cancel");
    h.frame(vec![]);
    assert_eq!(orig, h.tab().position.selection);
    h.app
        .open_pattern(EditKind::Fill, false, false, "AA 55".into());
    h.app.pattern_dialog.as_mut().unwrap().name =
        format!("C:/{}fill.hex", "long source folder/".repeat(16));
    h.frame(vec![]);
    let p = h
        .app
        .pattern_dialog
        .as_ref()
        .unwrap()
        .ready_preview()
        .unwrap();
    assert_eq!(
        p.sparse.as_ref().unwrap().before_cells,
        [Some(0xaa), None, None, Some(0xbb)]
    );
    assert_eq!(p.first, [0xaa, 0x55, 0xaa, 0x55]);
    h.scroll_pattern_labels(&["AA — — BB"]);
    h.click("填滿選區 / Fill selection 4 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    hex_values(
        &h,
        0x1000..0x1004,
        &[Some(0xaa), Some(0x55), Some(0xaa), Some(0x55)],
    );
    assert_eq!(h.tab().selection_defined(), Some(4));
    c_undo(&mut h);
    h.screen = egui::vec2(680., 440.);
    h.frame(vec![]);
    hex_select(&mut h, 0x1001, 0x1002);
    h.app
        .open_pattern(EditKind::Fill, false, false, "FF".into());
    let out = h.frame(vec![]);
    let pos = find_text(&out, "取消 / Cancel").expect("cancel");
    assert!(pos.y < h.screen.y);
    h.click("取消 / Cancel");
    assert!(h.app.pattern_dialog.is_none());
    assert_eq!(h.tab().defined_count(), 2);
}

#[test]
fn sparse_empty_append_requires_explicit_eof_after_dialog_changes() {
    let mut h = EditUi::new();
    let source = b":02000004FFFFFC\n:01FFFF00A55C\n:00000001FF\n";
    let id = h.open("high-empty.hex", source, false);
    hex_select(&mut h, 0xffff_ffff, 0xffff_ffff);
    c_delete(&mut h);
    h.click("確認清空整份文件 / Confirm clearing the entire document");
    h.click("刪除 / Delete 1 Bytes");
    c_settle(&mut h);
    let summary = h.app.ws.history_summary();
    let version = h.tab().content_version();
    assert!(h.tab().position.selection.is_none());
    assert!(h.tab().position.bounds.is_empty());
    assert_eq!(h.app.ws.edit_target().unwrap().append, 0xffff_ffff);
    assert_eq!(
        h.app.edit_menu_disabled_hint(Command::Sequence, true),
        "無選區 / No selection"
    );
    assert_eq!(
        h.app.edit_menu_disabled_hint(Command::Resize, false),
        "Intel HEX · 調整大小不可用 / Resize unavailable"
    );
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF".into())]);
    h.click("檔尾追加 / Append at EOF");
    let out = h.frame(vec![]);
    assert!(
        find_text(&out, "無選區 / No selection").is_some(),
        "unchecked append still permits an implicit no-cursor insertion"
    );
    assert!(find_text(&out, "游標起點 / Starting at cursor").is_none());
    h.key(Key::Enter, Modifiers::NONE, None);
    h.click("套用 / Apply");
    assert!(h.app.pattern_dialog.is_some());
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.app.ws.history_summary(), summary);
    assert!(h.tab().position.bounds.is_empty());
    h.click("覆寫 / Overwrite");
    h.click("插入 / Insert");
    assert!(find_text(&h.frame(vec![]), "無選區 / No selection").is_some());
    h.click("檔尾追加 / Append at EOF");
    h.click("取消 / Cancel");
    assert_eq!(h.app.ws.history_summary(), summary);
    assert!(h.tab().position.bounds.is_empty());

    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF FF".into())]);
    assert!(find_text(&h.frame(vec![]), "套用 / Apply").is_some());
    assert_eq!(h.app.ws.history_summary(), summary);
    h.click("取消 / Cancel");
    assert_eq!(h.tab().content_version(), version);

    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    assert_eq!(h.tab().id, id);
    assert_eq!(
        h.tab().position.bounds,
        ByteRange::new(0xffff_ffff, 0x1_0000_0000).unwrap()
    );
    assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xff));
    c_undo(&mut h);
    assert!(h.tab().position.bounds.is_empty());
    c_undo(&mut h);
    assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xa5));
    assert!(!h.tab().modified());
    c_redo(&mut h);
    c_redo(&mut h);
    assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xff));
    assert_eq!(
        std::fs::read(h.temp.0.join("high-empty.hex")).unwrap(),
        source
    );

    // A source containing only EOF has no cursor and a different append
    // anchor (zero). Explicit append remains its sole valid insertion path.
    let empty = b":00000001FF\n";
    h.open("only-eof.hex", empty, false);
    assert_eq!(h.app.ws.edit_target().unwrap().append, 0);
    h.key(Key::Insert, Modifiers::NONE, None);
    h.key(Key::Enter, Modifiers::NONE, None);
    assert!(h.app.pattern_dialog.is_none());
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("11".into())]);
    h.click("檔尾追加 / Append at EOF");
    assert!(find_text(&h.frame(vec![]), "無選區 / No selection").is_some());
    h.click("檔尾追加 / Append at EOF");
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    assert_eq!(h.tab().position.bounds, ByteRange::new(0, 1).unwrap());
    assert_eq!(h.tab().cell(0), Cell::Data(0x11));
    c_undo(&mut h);
    assert!(h.tab().position.bounds.is_empty());
    assert!(!h.tab().modified());
    c_redo(&mut h);
    assert_eq!(h.tab().cell(0), Cell::Data(0x11));
    // A valid selected insertion must continue to work without Append.
    hex_select(&mut h, 0, 0);
    h.key(Key::Enter, Modifiers::NONE, None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("22".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    hex_values(&h, 0..2, &[Some(0x22), Some(0x11)]);
    assert_eq!(std::fs::read(h.temp.0.join("only-eof.hex")).unwrap(), empty);
}

#[test]
fn sparse_outside_click_does_not_type_old_gap() {
    let mut h = EditUi::new();
    h.open("outside.hex", HEX_A, false);
    let out = h.frame(vec![]);
    let a = find_text(&out, "AA").unwrap();
    let b = find_text(&out, "BB").unwrap();
    let step = (b.x - a.x) / 3.;
    let click = |h: &mut EditUi, pos: Pos2, same: bool| {
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        if same {
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                event(true),
                event(false),
            ]);
        } else {
            h.frame(vec![egui::Event::PointerMoved(pos), event(true)]);
            h.frame(vec![event(false)]);
        }
    };
    for same in [false, true] {
        click(&mut h, a + egui::vec2(step, 0.), same);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 0x1001);
        h.typing(Key::A, "a");
        assert!(h.app.grid.draft.is_some());
        let version = h.tab().content_version();
        let history = h.app.ws.history_summary();
        click(&mut h, b + egui::vec2(step, 0.), same);
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        assert_eq!(h.tab().cell(0x1001), Cell::Gap);
        assert_eq!(h.tab().content_version(), version);
        assert_eq!(h.app.ws.history_summary(), history);
        assert!(h.app.grid.draft.is_none());
    }
    // A deliberate navigated address re-enables HEX typing.
    h.key(Key::ArrowRight, Modifiers::NONE, None);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 0x1002);
    h.typing(Key::E, "e");
    h.typing(Key::E, "e");
    assert_eq!(h.tab().cell(0x1002), Cell::Data(0xee));
    // BIN tail and HEX pre-start cells share the exact same grid route.
    h.open("tail.bin", &[1, 2, 3, 4], false);
    let out = h.frame(vec![]);
    let a = find_text(&out, "01").unwrap();
    let b = find_text(&out, "04").unwrap();
    let step = (b.x - a.x) / 3.;
    click(&mut h, a, false);
    click(&mut h, b + egui::vec2(step, 0.), true);
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    assert_eq!(h.tab().cell(0), Cell::Data(1));
    assert_eq!(h.tab().content_version(), 0);
    click(&mut h, a, true);
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    assert_eq!(h.tab().cell(0), Cell::Data(0xff));
    h.open(
        "offset.hex",
        b":01100300BB31\n:01100600AA3F\n:00000001FF\n",
        false,
    );
    let out = h.frame(vec![]);
    let a = find_text(&out, "BB").unwrap();
    let b = find_text(&out, "AA").unwrap();
    let step = (b.x - a.x) / 3.;
    click(&mut h, a + egui::vec2(step, 0.), false);
    click(&mut h, a - egui::vec2(step, 0.), false);
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    assert_eq!(h.tab().cell(0x1004), Cell::Gap);
    assert_eq!(h.tab().content_version(), 0);
}

// Both preview dialogs intentionally bound their scroll area. Collect
// actually painted text from real wheel input across the scrollable body,
// independent of path length, platform font metrics and cached scroll offset.
fn review_visible_dialog_labels(h: &mut EditUi, required: &[&str]) -> Vec<String> {
    fn visible_texts(out: &egui::FullOutput) -> Vec<(String, Pos2)> {
        fn collect(s: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, Pos2)>) {
            match s {
                egui::Shape::Text(t) => {
                    let center = t.pos + t.galley.rect.center().to_vec2();
                    if clip.contains(center) {
                        out.push((t.galley.text().to_owned(), center));
                    }
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        collect(s, clip, out);
                    }
                }
                _ => {}
            }
        }
        let mut v = Vec::new();
        for s in &out.shapes {
            collect(&s.shape, s.clip_rect, &mut v);
        }
        v
    }
    let out = h.frame(vec![]);
    let texts = visible_texts(&out);
    let mut seen: std::collections::BTreeSet<_> = texts.iter().map(|(s, _)| s.clone()).collect();
    let complete =
        |seen: &std::collections::BTreeSet<String>| required.iter().all(|s| seen.contains(*s));
    if complete(&seen) {
        return seen.into_iter().collect();
    }
    // These uniquely identify content INSIDE the scroll area. Their
    // current clip-checked center is a fixed wheel position in the viewport.
    let anchor = texts
        .iter()
        .find(|(s, _)| {
            s == "起點 (Byte) / Start"
                || s == "HEX 序列 / HEX pattern"
                || s == "HEX"
                || s == "DEC"
                || s.starts_with("Before: ")
                || s.starts_with("After: ")
                || s == "修改前 / Before"
                || s == "修改後 / After"
                || s.starts_with("保留前段 / Retained prefix:")
        })
        .map(|(_, p)| *p)
        .expect("visible scroll area anchor");
    // A new dialog may inherit a stale scroll position. Search both
    // directions, rather than assuming its first rendered frame is at the top.
    for delta in [72., -72.] {
        for _ in 0..24 {
            h.frame(vec![
                egui::Event::PointerMoved(anchor),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., delta),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ]);
            for _ in 0..4 {
                let out = h.frame(vec![]);
                seen.extend(visible_texts(&out).into_iter().map(|(s, _)| s));
                if complete(&seen) {
                    return seen.into_iter().collect();
                }
            }
        }
    }
    panic!("preview labels not reachable: required={required:?}, seen={seen:?}");
}

#[test]
fn sparse_review_previews_show_clipped_bounds_and_shift_warnings() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1000., 700.);
    h.open("review.hex", HEX_A, false);
    hex_select(&mut h, 0x1000, 0x1000);
    c_delete(&mut h);
    // Force wrapping/clipping in Linux too, without changing actual target.
    h.app.size_dialog.as_mut().unwrap().name =
        format!("C:/{}review.hex", "long fixture folder/".repeat(18));
    h.frame(vec![]);
    let preview = h.app.size_dialog.as_ref().unwrap().ready_preview().unwrap();
    let sparse = preview.sparse.as_ref().unwrap();
    assert_eq!(sparse.new_bounds, ByteRange::new(0x1002, 0x1003).unwrap());
    assert_eq!(sparse.after_cells, [Some(0xbb)]);
    assert!(sparse.after_tail.is_empty());
    assert_eq!(sparse.after_omitted, 0);
    assert_eq!(sparse.moved_segments, 1);
    let labels = review_visible_dialog_labels(
        &mut h,
        &[edit_dialog::HEX_SHIFT_WARNING, "After: 0x1002–0x1002"],
    );
    assert!(!labels.iter().any(|s| s == "— — BB"));
    h.click("取消 / Cancel");
    hex_select(&mut h, 0x1003, 0x1003);
    c_delete(&mut h);
    h.app.size_dialog.as_mut().unwrap().name =
        format!("C:/{}review.hex", "long fixture folder/".repeat(18));
    h.frame(vec![]);
    let preview = h.app.size_dialog.as_ref().unwrap().ready_preview().unwrap();
    let sparse = preview.sparse.as_ref().unwrap();
    assert_eq!(sparse.new_bounds, ByteRange::new(0x1000, 0x1001).unwrap());
    assert!(sparse.after_cells.is_empty());
    assert_eq!(sparse.moved_segments, 0);
    let labels = review_visible_dialog_labels(
        &mut h,
        &[
            "處理長度 / Operation length: 0x1 (1) Bytes · 無搬移 / No movement",
            "保留前段 / Retained prefix: 0x1000～0x1000",
        ],
    );
    assert!(!labels.iter().any(|s| s == edit_dialog::HEX_SHIFT_WARNING));
    h.click("取消 / Cancel");
    h.open(
        "review-high.hex",
        b":02000004FFFFFC\n:01FFFC0012F2\n:01FFFF00FF02\n:00000001FF\n",
        false,
    );
    hex_select(&mut h, 0xffff_fffc, 0xffff_fffc);
    h.key(Key::Insert, Modifiers::NONE, None);
    h.key(Key::Enter, Modifiers::NONE, None);
    h.frame(vec![egui::Event::Text("AA".into())]);
    h.frame(vec![]);
    assert!(h.app.pattern_dialog.is_some());
    let expected =
        "位移後檔尾超界 / Shifted last address 0x100000000 exceeds 0xFFFFFFFF (shift 1 Bytes)";
    review_visible_dialog_labels(&mut h, &[expected]);
    h.click("取消 / Cancel");
    assert_eq!(h.tab().content_version(), 0);
}
