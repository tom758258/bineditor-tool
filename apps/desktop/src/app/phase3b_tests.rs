// Focused full-frame acceptance paths for 3B; included in app.rs's test module.

fn phase3b_wait(h: &mut EditUi, mut done: impl FnMut(&EditUi) -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        h.frame(vec![]);
        if done(h) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "3B UI did not settle");
        std::thread::yield_now();
    }
}

fn phase3b_data(h: &EditUi, expected: &[u8]) {
    assert_eq!(h.tab().position.bounds.len(), expected.len() as u64);
    for (offset, byte) in expected.iter().enumerate() {
        assert_eq!(
            h.tab().cell(offset as u64),
            Cell::Data(*byte),
            "Byte {offset}"
        );
    }
    assert_eq!(h.tab().cell(expected.len() as u64), Cell::Outside);
}

#[test]
fn phase3b_new_command_creates_independent_unsaved_baselines() {
    let mut h = EditUi::new();
    h.frame(vec![]);
    assert!(h.app.ws.tabs.is_empty());

    h.key(Key::N, EditUi::ctrl(), None);
    let dialog = h.app.new_dialog.as_mut().expect("Ctrl+N opens New");
    dialog.size = "5".into();
    // The untouched default pattern is 20.
    h.click("建立 / Create");
    phase3b_wait(&mut h, |h| {
        h.app.new_dialog.is_none() && !h.app.ws.busy() && h.app.ws.tabs.len() == 1
    });
    phase3b_data(&h, &[0x20; 5]);
    let first = h.tab().id;
    assert!(h.tab().path.is_none());
    assert!(h.tab().modified());
    assert!((0..5).all(|i| !h.tab().modified_at(i)));
    assert_eq!(h.app.ws.history_summary().steps, 0);

    h.key(Key::N, EditUi::ctrl(), None);
    let dialog = h.app.new_dialog.as_mut().expect("new independent dialog");
    dialog.size = "5".into();
    dialog.pattern = "FF 03".into();
    dialog.unit = bineditor_tool_core::AddressUnit::FourBytes;
    h.click("建立 / Create");
    phase3b_wait(&mut h, |h| {
        h.app.new_dialog.is_none() && !h.app.ws.busy() && h.app.ws.tabs.len() == 2
    });
    phase3b_data(&h, &[0xff, 3, 0xff, 3, 0xff]);
    let second = h.tab().id;
    assert_ne!(first, second);
    let a = h.app.ws.tabs.iter().find(|t| t.id == first).unwrap();
    assert_ne!(a.name(), h.tab().name());
    assert!(a.path.is_none() && h.tab().path.is_none());
    assert!(a.modified() && h.tab().modified());
    assert_eq!(
        h.tab().position.unit,
        bineditor_tool_core::AddressUnit::FourBytes
    );
    assert!((0..5).all(|i| !h.tab().modified_at(i)));
    assert_eq!(h.app.ws.history_summary().steps, 0);

    h.key(Key::W, EditUi::ctrl(), None);
    assert!(
        h.app.ws.discard_prompt.is_some(),
        "untouched unnamed tab still needs discard"
    );
    h.click("取消 / Cancel");
    assert_eq!(h.app.ws.tabs.len(), 2);
    assert_eq!(h.tab().id, second);
    phase3b_data(&h, &[0xff, 3, 0xff, 3, 0xff]);
}

#[test]
fn phase3b_typed_insertion_keeps_per_tab_mode_and_shifted_original_byte() {
    use bineditor_tool_core::EditMode;
    let mut h = EditUi::new();
    let a = h.open("insert-a.bin", &[0, 1, 2, 3], false);
    let b = h.open("insert-b.bin", &[0, 1, 2, 3], false);
    assert_eq!(h.tab().id, b);
    assert_eq!(h.tab().mode, EditMode::Overwrite);
    h.key(Key::Tab, EditUi::ctrl(), None);
    assert_eq!(h.tab().id, a);
    h.click("02");
    h.key(Key::Insert, Modifiers::NONE, None);
    assert_eq!(h.tab().mode, EditMode::Insert);
    h.typing(Key::F, "f");
    phase3b_data(&h, &[0, 1, 2, 3]);
    h.typing(Key::F, "f");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0, 1, 0xff, 2, 3]);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 3);
    assert_eq!(h.tab().cell(3), Cell::Data(2));
    assert!(!h.tab().modified_at(0) && !h.tab().modified_at(1));
    assert!((2..5).all(|i| h.tab().modified_at(i)));
    assert_eq!(h.app.ws.history_summary().undo, 1);

    h.key(Key::Tab, EditUi::ctrl(), None);
    assert_eq!(h.tab().id, b);
    assert_eq!(h.tab().mode, EditMode::Overwrite);
    phase3b_data(&h, &[0, 1, 2, 3]);
    assert!(!h.tab().modified());

    h.key(Key::Tab, EditUi::ctrl(), None);
    assert_eq!(h.tab().id, a);
    assert_eq!(h.tab().mode, EditMode::Insert);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0, 1, 2, 3]);
    assert!(!h.tab().modified());
    assert!((0..4).all(|i| !h.tab().modified_at(i)));
    assert_eq!(h.app.ws.history_summary().redo, 1);
    h.key(Key::Y, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0, 1, 0xff, 2, 3]);
    assert!((2..5).all(|i| h.tab().modified_at(i)));
    assert_eq!(
        std::fs::read(h.temp.0.join("insert-a.bin")).unwrap(),
        [0, 1, 2, 3]
    );
    assert_eq!(
        std::fs::read(h.temp.0.join("insert-b.bin")).unwrap(),
        [0, 1, 2, 3]
    );
}

#[test]
fn phase3b_multiselection_first_nibble_routes_to_sequence_then_fill() {
    let mut h = EditUi::new();
    let id = h.open("sequence-fill.bin", &[0; 6], false);
    let selection = model::Selection {
        anchor: 4,
        cursor: 0,
    };
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .position
        .choose_selection(selection, 1);
    h.app.focus_grid = true;
    h.frame(vec![]);
    let version = h.tab().content_version();
    let before = h.app.ws.history_summary();
    let open_and_type = |h: &mut EditUi| {
        // First key+text must route exactly one nibble to text entry, not data.
        h.typing(Key::A, "a");
        let dialog = h
            .app
            .pattern_dialog
            .as_ref()
            .expect("multiselect opens sequence");
        assert!(dialog.inline);
        phase3b_data(h, &[0; 6]);
        assert_eq!(h.tab().position.selection, Some(selection));
        assert_eq!(h.app.ws.history_summary(), before);
        h.frame(vec![]);
        // Complete the carried 'A' into "AA 55". A dropped or duplicated
        // initial nibble makes the pattern invalid or the expected result wrong.
        h.frame(vec![egui::Event::Text("A 55".into())]);
        h.click("填滿選區 / Fill selection");
    };
    open_and_type(&mut h);
    h.click("取消 / Cancel");
    assert!(h.app.pattern_dialog.is_none());
    assert_eq!(h.tab().id, id);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.tab().content_version(), version);
    phase3b_data(&h, &[0; 6]);
    assert_eq!(h.app.ws.history_summary(), before);

    open_and_type(&mut h);
    h.click("填滿選區 / Fill selection 5 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    phase3b_data(&h, &[0xaa, 0x55, 0xaa, 0x55, 0xaa, 0]);
    assert_eq!(h.tab().content_version(), version + 1);
    assert_eq!(h.app.ws.history_summary().undo, 1);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0; 6]);
    assert!(!h.tab().modified());
    h.key(Key::Y, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0xaa, 0x55, 0xaa, 0x55, 0xaa, 0]);
    assert_eq!(
        std::fs::read(h.temp.0.join("sequence-fill.bin")).unwrap(),
        [0; 6]
    );
}

#[test]
fn phase3b_empty_bin_append_can_undo_to_no_cursor() {
    let mut h = EditUi::new();
    let id = h.open("empty-append.bin", &[], false);
    assert_eq!(h.tab().position.selection, None);
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    assert!(h.app.pattern_dialog.is_some());
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| {
        !h.app.ws.busy() && h.app.pattern_dialog.is_none()
    });
    assert_eq!(h.tab().id, id);
    phase3b_data(&h, &[0xff]);
    assert!(h.tab().modified_at(0));
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[]);
    assert_eq!(h.tab().position.selection, None);
    assert!(!h.tab().modified());
    h.key(Key::Y, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0xff]);
    assert_eq!(
        std::fs::read(h.temp.0.join("empty-append.bin")).unwrap(),
        []
    );
}

fn phase3b_context_open(h: &mut EditUi, label: &str) {
    let pos = find_text(&h.frame(vec![]), label).expect("visible Byte");
    phase3b_context_at(h, pos);
}

fn phase3b_context_at(h: &mut EditUi, pos: egui::Pos2) {
    let event = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![egui::Event::PointerMoved(pos), event(true)]);
    h.frame(vec![event(false)]);
    assert!(egui::Popup::is_any_open(&h.ctx));
}

#[test]
fn phase3b_context_edit_targets_same_reverse_selection_but_readonly_has_no_write() {
    let mut h = EditUi::new();
    let id = h.open("context-edit.bin", &[0, 1, 2, 3, 4], false);
    let selection = model::Selection {
        anchor: 3,
        cursor: 2,
    };
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .position
        .choose_selection(selection, 1);
    h.app.focus_grid = true;
    h.frame(vec![]);

    phase3b_context_open(&mut h, "02");
    assert_eq!(h.tab().position.selection, Some(selection));
    h.click("填滿選區 / Fill selection");
    let target = h.app.pattern_dialog.as_ref().expect("context Fill").target;
    assert_eq!(target.id, id);
    assert_eq!(target.selection, Some(selection));
    h.click("取消 / Cancel");
    phase3b_data(&h, &[0, 1, 2, 3, 4]);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.app.ws.history_summary().steps, 0);

    // Outside the original range, context relocation must bind the new Byte.
    phase3b_context_open(&mut h, "04");
    h.click("重複寫入 / Repeat write");
    let target = h
        .app
        .pattern_dialog
        .as_ref()
        .expect("context Repeat")
        .target;
    assert_eq!(target.selection, Some(model::Selection::single(4)));
    h.click("取消 / Cancel");

    // A blank cell beyond EOF is part of the painted grid geometry but not
    // an editable target. Do not expose writes against the preceding cursor.
    h.frame(vec![]);
    let rect = h.ctx.read_response(grid::grid_id()).unwrap().rect;
    let width = h
        .ctx
        .fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(14.), '0'))
        .max(7.);
    let cell = width * 2. + 6.;
    let x = rect.left() + width * 10. + 12. + 6. * (cell + 3.) + cell / 2.;
    phase3b_context_at(&mut h, egui::pos2(x, rect.top() + 23. + 12.));
    let out = h.frame(vec![]);
    assert!(find_text(&out, "重複寫入 / Repeat write").is_none());
    assert!(find_text(&out, "填滿選區 / Fill selection").is_none());
    h.key(Key::Escape, Modifiers::NONE, None);
    assert_eq!(
        h.tab().position.selection,
        Some(model::Selection::single(4))
    );

    let readonly = h.open("context-readonly.bin", &[0, 1, 2, 3, 4], true);
    phase3b_context_open(&mut h, "02");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "重複寫入 / Repeat write").is_none());
    assert!(find_text(&out, "填滿選區 / Fill selection").is_none());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.key(Key::R, EditUi::ctrl(), None);
    assert!(h.app.pattern_dialog.is_none());
    assert_eq!(h.tab().id, readonly);
    phase3b_data(&h, &[0, 1, 2, 3, 4]);
    assert_eq!(h.app.ws.history_summary().steps, 0);
}

#[test]
fn phase3b_inline_insert_preserves_reverse_selected_bytes_across_rows() {
    use bineditor_tool_core::{AddressUnit, EditMode};
    let mut h = EditUi::new();
    let source = (0..18u8).collect::<Vec<_>>();
    h.open("reverse-insert.bin", &source, false);
    {
        let t = h.app.ws.active_tab_mut().unwrap();
        t.position.unit = AddressUnit::FourBytes;
        t.position.choose_selection(
            model::Selection {
                anchor: 17,
                cursor: 15,
            },
            1,
        );
    }
    h.app.focus_grid = true;
    h.frame(vec![]);
    h.key(Key::Enter, Modifiers::NONE, None);
    assert!(h.app.pattern_dialog.as_ref().unwrap().inline);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    h.click("插入 / Insert");
    h.click("插入 / Insert 2 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    let expected = source[..15]
        .iter()
        .copied()
        .chain([0xaa, 0xbb])
        .chain(source[15..].iter().copied())
        .collect::<Vec<_>>();
    phase3b_data(&h, &expected);
    let s = h.tab().position.selection.unwrap();
    assert_eq!((s.anchor, s.cursor), (19, 17));
    assert_eq!(h.tab().position.unit, AddressUnit::FourBytes);
    assert_eq!(
        h.tab().mode,
        EditMode::Overwrite,
        "dialog choice must not change typing mode"
    );
    assert_eq!(&expected[17..20], &source[15..18]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &source);
    assert!(!h.tab().modified());
    h.key(Key::Y, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &expected);
    assert_eq!(
        std::fs::read(h.temp.0.join("reverse-insert.bin")).unwrap(),
        source
    );
}

fn phase3b_replace_text(h: &mut EditUi, current: &str, replacement: &str) {
    h.click(current);
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text(replacement.into())]);
}

#[test]
fn phase3b_repeat_rounding_choices_are_explicit_and_pattern_bound() {
    let mut h = EditUi::new();
    h.open("repeat-rounding.bin", &[0; 400], false);
    h.click("00");
    h.key(Key::R, EditUi::ctrl(), None);
    assert!(h.app.pattern_dialog.is_some());
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("35 46 F7".into())]);
    h.click("總 Bytes / Total Bytes");
    phase3b_replace_text(&mut h, "3", "302");
    assert!(find_text(&h.frame(vec![]), "覆寫 / Overwrite 302 Bytes").is_some());
    h.click("組數 / Groups");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "100 組 / groups = 300 Bytes").is_some());
    assert!(find_text(&out, "101 組 / groups = 303 Bytes").is_some());
    h.click("100 組 / groups = 300 Bytes");
    assert!(find_text(&h.frame(vec![]), "覆寫 / Overwrite 300 Bytes").is_some());

    h.click("總 Bytes / Total Bytes");
    phase3b_replace_text(&mut h, "300", "302");
    h.click("組數 / Groups");
    assert!(find_text(&h.frame(vec![]), "100 組 / groups = 300 Bytes").is_some());
    // Changing the pattern invalidates any pending old rounded count.
    phase3b_replace_text(&mut h, "35 46 F7", "11 22");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "100 組 / groups = 300 Bytes").is_none());
    assert!(find_text(&out, "101 組 / groups = 303 Bytes").is_none());
    h.click("組數 / Groups");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "151").is_some());
    assert!(find_text(&out, "覆寫 / Overwrite 302 Bytes").is_some());

    h.click("取消 / Cancel");
    assert!(h.app.pattern_dialog.is_none());
    phase3b_data(&h, &[0; 400]);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert_eq!(
        std::fs::read(h.temp.0.join("repeat-rounding.bin")).unwrap(),
        [0; 400]
    );
}

#[test]
fn phase3b_outside_selection_confirmation_is_bound_to_the_exact_pattern() {
    let mut h = EditUi::new();
    let source = [0, 1, 2, 3, 4, 5, 6, 7];
    h.open("outside-confirm.bin", &source, false);
    let selection = model::Selection {
        anchor: 3,
        cursor: 2,
    };
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .position
        .choose_selection(selection, 1);
    h.app.focus_grid = true;
    h.frame(vec![]);
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB CC DD".into())]);
    let confirm = "確認額外寫入 / Confirm outside selection: 2 Bytes";
    let submit = "覆寫 / Overwrite 4 Bytes";
    let history = h.app.ws.history_summary();
    let version = h.tab().content_version();

    // The visible action is disabled until the additional range is approved.
    assert!(find_text(&h.frame(vec![]), confirm).is_some());
    h.click(submit);
    assert!(h.app.pattern_dialog.is_some());
    phase3b_data(&h, &source);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.app.ws.history_summary(), history);

    h.click(confirm);
    phase3b_replace_text(&mut h, "AA BB CC DD", "11 22 33 44");
    // The new pattern has identical length and addresses, but requires its
    // own confirmation; the old checkbox must not authorize these values.
    h.click(submit);
    assert!(h.app.pattern_dialog.is_some());
    phase3b_data(&h, &source);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.app.ws.history_summary(), history);

    h.click(confirm);
    h.click(submit);
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    let expected = [0, 1, 0x11, 0x22, 0x33, 0x44, 6, 7];
    phase3b_data(&h, &expected);
    assert_eq!(
        h.tab().position.selection.unwrap().range(),
        ByteRange::new(2, 6).unwrap()
    );
    assert_eq!(h.app.ws.history_summary().undo, 1);
    assert_eq!(h.tab().content_version(), version + 1);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &source);
    h.key(Key::Y, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &expected);
    assert_eq!(
        std::fs::read(h.temp.0.join("outside-confirm.bin")).unwrap(),
        source
    );
}

#[test]
fn phase3b_pending_open_cancel_current_edit() {
    let mut h = EditUi::new();
    let source = vec![0; 270000];
    let a = h.open("a.bin", &source, false);
    let path = h.temp.0.join("b.bin");
    std::fs::write(&path, [7]).unwrap();
    let before_selection = h.tab().position.selection;
    let (release, cancelled) = crate::workspace::tests::hold_actual_edit(&mut h.app.ws, &h.ctx);
    h.app.pending_open = Some(OpenRequest::selected(path, OpenOptions::default()).unwrap());
    for _ in 0..4 { h.frame(vec![]); }
    h.click("取消目前，再開啟 / Cancel current then open");
    let signal = cancelled();
    let queued = h.app.ws.queued.is_some();
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy() && h.app.ws.queued.is_none());
    let t = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
    eprintln!("Cancel current then open: cancel signal={signal}, A version={}, byte0={:?}, tabs={}", t.content_version(), t.cell(0), h.app.ws.tabs.len());
    assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), source);
    assert!(queued && signal && t.content_version() == 0 && t.cell(0) == Cell::Data(0));
    assert_eq!(h.app.ws.tabs.len(), 2);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert!(!t.modified());
    assert_eq!(t.position.selection, before_selection);
    assert!((0..270000).all(|i| t.cell(i) == Cell::Data(0) && !t.modified_at(i)));
}

#[test]
fn phase3b_pending_open_wait_return_and_committed_edit() {
    for choice in ["等待後開啟 / Wait then open", "返回 / Return", "取消目前，再開啟 / Cancel current then open"] {
        let mut h = EditUi::new();
        let source = vec![0; 270000];
        let a = h.open("a.bin", &source, false);
        let path = h.temp.0.join("b.bin");
        std::fs::write(&path, [7]).unwrap();
        let (release, cancelled) = crate::workspace::tests::hold_actual_edit(&mut h.app.ws, &h.ctx);
        h.app.pending_open = Some(OpenRequest::selected(path.clone(), OpenOptions::default()).unwrap());
        for _ in 0..3 { h.frame(vec![]); }
        // When the current operation has committed before the action, the
        // dialog must not retroactively cancel it or report cancellation.
        let late = choice.starts_with("取消目前");
        if late {
            release.send(()).unwrap();
            phase3b_wait(&mut h, |h| !h.app.ws.editing());
            assert!(find_text(&h.frame(vec![]), "目前工作已完成 / Current work finished").is_some());
            h.click(choice);
        } else {
            h.click(choice);
            release.send(()).unwrap();
        }
        phase3b_wait(&mut h, |h| !h.app.ws.busy() && h.app.ws.queued.is_none());
        assert!(!cancelled());
        assert!(h.app.pending_open.is_none());
        let t = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
        assert_eq!(t.content_version(), 1);
        assert!(t.modified());
        assert!((0..270000).all(|i| t.cell(i) == Cell::Data(0xaa) && t.modified_at(i)));
        assert_eq!(h.app.ws.history_summary().steps, 1);
        assert_eq!(h.app.ws.tabs.len(), if choice.starts_with("返回") { 1 } else { 2 });
        assert!(h.app.ws.notice.as_deref() != Some("已取消 / Cancelled"));
        assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), source);
        assert_eq!(std::fs::read(path).unwrap(), [7]);
        eprintln!("{choice}: late={late}, committed exactly once, no cancellation");
    }
}

#[test]
fn phase3b_pending_open_cancels_existing_open_or_format_prompt() {
    for format in [false, true] {
        let mut h = EditUi::new();
        let a = h.temp.0.join("a.bin");
        let b = h.temp.0.join("b.bin");
        std::fs::write(&a, [0xaa]).unwrap();
        std::fs::write(&b, [0xbb]).unwrap();
        let gate = if format {
            h.app.ws.format_prompt = Some(OpenRequest::selected(a.clone(), OpenOptions::default()).unwrap());
            None
        } else {
            Some(crate::workspace::tests::hold_actual_open(&mut h.app.ws, a.clone(), &h.ctx))
        };
        h.app.pending_open = Some(OpenRequest::selected(b.clone(), OpenOptions::default()).unwrap());
        for _ in 0..3 { h.frame(vec![]); }
        h.click("取消目前，再開啟 / Cancel current then open");
        if let Some((release, cancelled)) = gate {
            let signal = cancelled();
            release.send(()).unwrap();
            assert!(signal);
        }
        phase3b_wait(&mut h, |h| !h.app.ws.busy() && h.app.ws.queued.is_none());
        assert!(h.app.ws.format_prompt.is_none());
        assert_eq!(h.app.ws.tabs.len(), 1);
        assert_eq!(h.tab().path.as_ref(), Some(&b));
        phase3b_data(&h, &[0xbb]);
        assert_eq!(std::fs::read(a).unwrap(), [0xaa]);
        assert_eq!(std::fs::read(b).unwrap(), [0xbb]);
    }
}

#[test]
fn phase3b_overwrite_past_tail_guidance() {
    let mut h = EditUi::new();
    h.open("four.bin", &[0,1,2,3], false);
    h.click("03");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    let out = h.frame(vec![]);
    fn texts(s: &egui::Shape, out: &mut Vec<String>) { match s { egui::Shape::Text(t) => out.push(t.galley.text().into()), egui::Shape::Vec(v) => for s in v { texts(s, out) }, _ => () } }
    let mut painted = vec![];
    for s in &out.shapes { texts(&s.shape, &mut painted); }
    eprintln!("actual overwrite past tail dialog: {}", painted.join(" | "));
    assert!(painted.iter().any(|s| s.contains("outside")));
    assert!(!painted.iter().any(|s| s.contains("覆寫 / Overwrite 2 Bytes")));
    h.click("套用 / Apply");
    assert!(h.app.pattern_dialog.is_some());
    phase3b_data(&h, &[0,1,2,3]);
    assert_eq!(h.tab().content_version(), 0);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("取消 / Cancel");
    assert_eq!(std::fs::read(h.temp.0.join("four.bin")).unwrap(), [0,1,2,3]);
    assert!(painted.iter().any(|s| s.to_lowercase().contains("expand")), "plan requires explicit expand-first hint");
}

#[test]
fn phase3b_overwrite_guidance_not_for_valid_or_other_edits() {
    let mut h = EditUi::new();
    h.open("five.bin", &[0,1,2,3,4], false);
    h.click("03");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    h.click("覆寫 / Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    phase3b_data(&h, &[0,1,2,0xaa,0xbb]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_data(&h, &[0,1,2,3,4]);
    h.click("04");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    // Same pattern would exceed EOF for overwrite, but is valid in Insert.
    h.click("插入 / Insert");
    h.click("插入 / Insert 2 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    phase3b_data(&h, &[0,1,2,3,0xaa,0xbb,4]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_data(&h, &[0,1,2,3,4]);
    assert_eq!(std::fs::read(h.temp.0.join("five.bin")).unwrap(), [0,1,2,3,4]);
}

#[test]
fn phase3b_inline_overwrite_past_eof_uses_same_guidance() {
    let mut h = EditUi::new();
    let source = [0,1,2,3];
    h.open("inline-tail.bin", &source, false);
    h.click("02");
    h.key(Key::ArrowRight, Modifiers { shift: true, ..Default::default() }, None);
    let selection = h.tab().position.selection;
    h.typing(Key::A, "a");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("A BB CC".into())]);
    let out = h.frame(vec![]);
    let message = "請先擴大檔案，再覆寫 / Expand file first before overwriting: range ByteRange { start: 2, end: 5 } outside ByteRange { start: 0, end: 4 }";
    assert!(find_text(&out, message).is_some(), "inline preview must display the same expand-first guidance");
    h.click("套用 / Apply");
    assert!(h.app.pattern_dialog.is_some());
    phase3b_data(&h, &source);
    assert_eq!(h.tab().position.selection, selection);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("取消 / Cancel");
    assert_eq!(std::fs::read(h.temp.0.join("inline-tail.bin")).unwrap(), source);
}
