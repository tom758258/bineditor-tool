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
    h.click("Create");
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
    dialog.set_pattern("FF 03");
    dialog.unit = bineditor_tool_core::AddressUnit::FourBytes;
    h.click("Create");
    phase3b_wait(&mut h, |h| {
        h.app.new_dialog.is_none() && !h.app.ws.busy() && h.app.ws.tabs.len() == 2
    });
    phase3b_data(&h, &[0xff, 3, 0xff, 3, 0xff]);
    let second = h.tab().id;
    assert_ne!(first, second);
    let a = h.app.ws.tabs.iter().find(|t| t.id == first).unwrap();
    assert_ne!(a.name().get(Lang::En), h.tab().name().get(Lang::En));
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
    h.click("Cancel");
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
        h.click("Fill selection");
    };
    open_and_type(&mut h);
    h.click("Cancel");
    assert!(h.app.pattern_dialog.is_none());
    assert_eq!(h.tab().id, id);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.tab().content_version(), version);
    phase3b_data(&h, &[0; 6]);
    assert_eq!(h.app.ws.history_summary(), before);

    open_and_type(&mut h);
    h.click("Fill selection 5 Bytes");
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
    h.click("Edit");
    h.click("Append at EOF");
    assert!(h.app.pattern_dialog.is_some());
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF".into())]);
    h.click("Insert 1 Byte");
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
        [0u8;0]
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
    h.click("Fill selection");
    let target = h.app.pattern_dialog.as_ref().expect("context Fill").target;
    assert_eq!(target.id, id);
    assert_eq!(target.selection, Some(selection));
    h.click("Cancel");
    phase3b_data(&h, &[0, 1, 2, 3, 4]);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.app.ws.history_summary().steps, 0);

    // Outside the original range, context relocation must bind the new Byte.
    phase3b_context_open(&mut h, "04");
    h.click("Repeat write");
    let target = h
        .app
        .pattern_dialog
        .as_ref()
        .expect("context Repeat")
        .target;
    assert_eq!(target.selection, Some(model::Selection::single(4)));
    h.click("Cancel");

    // A blank cell beyond EOF is part of the painted grid geometry but not
    // an editable target. Do not expose writes against the preceding cursor.
    h.frame(vec![]);
    let rect = h.ctx.read_response(grid::grid_id()).unwrap().rect;
    let width = h
        .ctx
        .fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(14.), '0'))
        .max(7.);
    let base = width * 2. + 6.;
    let factor = ((rect.width() - (10. * width + 12.) - 45. - 12.) / (16. * (base + width + 3.))).max(1.);
    let cell = base * factor;
    let x = rect.left() + width * 10. + 12. + 6. * (cell + 3.) + cell / 2.;
    phase3b_context_at(&mut h, egui::pos2(x, rect.top() + 23. + 12.));
    let out = h.frame(vec![]);
    // Toolbar now uses the same wording; only menu-painted text counts.
    assert!(!status_texts(&out).iter().any(|(label, _, _)| label == "Repeat write"));
    assert!(find_text(&out, "Fill selection").is_none());
    h.key(Key::Escape, Modifiers::NONE, None);
    assert_eq!(
        h.tab().position.selection,
        Some(model::Selection::single(4))
    );

    let readonly = h.open("context-readonly.bin", &[0, 1, 2, 3, 4], true);
    phase3b_context_open(&mut h, "02");
    let out = h.frame(vec![]);
    // Toolbar now uses the same wording; only menu-painted text counts.
    assert!(!status_texts(&out).iter().any(|(label, _, _)| label == "Repeat write"));
    assert!(find_text(&out, "Fill selection").is_none());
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
    h.click("Insert");
    h.click("Insert 2 Bytes");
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
    h.click("Total Bytes");
    phase3b_replace_text(&mut h, "3", "302");
    assert!(find_text(&h.frame(vec![]), "Overwrite 302 Bytes").is_some());
    h.click("Groups");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "100 groups = 300 Bytes").is_some());
    assert!(find_text(&out, "101 groups = 303 Bytes").is_some());
    h.click("100 groups = 300 Bytes");
    assert!(find_text(&h.frame(vec![]), "Overwrite 300 Bytes").is_some());

    h.click("Total Bytes");
    phase3b_replace_text(&mut h, "300", "302");
    h.click("Groups");
    assert!(find_text(&h.frame(vec![]), "100 groups = 300 Bytes").is_some());
    // Changing the pattern invalidates any pending old rounded count.
    phase3b_replace_text(&mut h, "35 46 F7", "11 22");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "100 groups = 300 Bytes").is_none());
    assert!(find_text(&out, "101 groups = 303 Bytes").is_none());
    h.click("Groups");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "151").is_some());
    assert!(find_text(&out, "Overwrite 302 Bytes").is_some());

    h.click("Cancel");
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
    let confirm = "Confirm outside selection: 2 Bytes";
    let submit = "Overwrite 4 Bytes";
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
    for _ in 0..4 {
        h.frame(vec![]);
    }
    h.click("Cancel current then open");
    let signal = cancelled();
    let queued = h.app.ws.queued.is_some();
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy() && h.app.ws.queued.is_none());
    let t = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
    eprintln!(
        "Cancel current then open: cancel signal={signal}, A version={}, byte0={:?}, tabs={}",
        t.content_version(),
        t.cell(0),
        h.app.ws.tabs.len()
    );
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
    for choice in [
        "Wait then open",
        "Return",
        "Cancel current then open",
    ] {
        let mut h = EditUi::new();
        let source = vec![0; 270000];
        let a = h.open("a.bin", &source, false);
        let path = h.temp.0.join("b.bin");
        std::fs::write(&path, [7]).unwrap();
        let (release, cancelled) = crate::workspace::tests::hold_actual_edit(&mut h.app.ws, &h.ctx);
        h.app.pending_open =
            Some(OpenRequest::selected(path.clone(), OpenOptions::default()).unwrap());
        for _ in 0..3 {
            h.frame(vec![]);
        }
        // When the current operation has committed before the action, the
        // dialog must not retroactively cancel it or report cancellation.
        let late = choice == "Cancel current then open";
        if late {
            release.send(()).unwrap();
            phase3b_wait(&mut h, |h| !h.app.ws.editing());
            assert!(
                find_text(&h.frame(vec![]), "Current work finished").is_some()
            );
            h.click("Open now");
        } else {
            h.click(choice);
            release.send(()).unwrap();
        }
        phase3b_wait(&mut h, |h| !h.app.ws.busy() && h.app.ws.queued.is_none());
        assert!(!cancelled());
        assert!(h.app.pending_open.is_none());
        assert_eq!(h.app.ws.active == Some(a), choice == "Return");
        let t = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
        assert_eq!(t.content_version(), 1);
        assert!(t.modified());
        assert!((0..270000).all(|i| t.cell(i) == Cell::Data(0xaa) && t.modified_at(i)));
        assert_eq!(h.app.ws.history_summary().steps, 1);
        assert_eq!(
            h.app.ws.tabs.len(),
            if choice == "Return" { 1 } else { 2 }
        );
        assert!(h.app.ws.notice.as_ref().map(|m|m.get(Lang::En)) != Some("Cancelled"));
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
            h.app.ws.format_prompt =
                Some(OpenRequest::selected(a.clone(), OpenOptions::default()).unwrap());
            None
        } else {
            Some(crate::workspace::tests::hold_actual_open(
                &mut h.app.ws,
                a.clone(),
                &h.ctx,
            ))
        };
        h.app.pending_open =
            Some(OpenRequest::selected(b.clone(), OpenOptions::default()).unwrap());
        for _ in 0..3 {
            h.frame(vec![]);
        }
        h.click("Cancel current then open");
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
    h.open("four.bin", &[0, 1, 2, 3], false);
    h.click("03");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    let out = h.frame(vec![]);
    fn texts(s: &egui::Shape, out: &mut Vec<String>) {
        match s {
            egui::Shape::Text(t) => out.push(t.galley.text().into()),
            egui::Shape::Vec(v) => {
                for s in v {
                    texts(s, out)
                }
            }
            _ => (),
        }
    }
    let mut painted = vec![];
    for s in &out.shapes {
        texts(&s.shape, &mut painted);
    }
    eprintln!("actual overwrite past tail dialog: {}", painted.join(" | "));
    assert!(painted.iter().any(|s| s.contains("Requested 0x3～0x4")
        && s.contains("EOF 0x3")
        && s.contains("Missing 0x1 (1) Byte")));
    assert!(
        !painted
            .iter()
            .any(|s| s.contains("Overwrite 2 Bytes"))
    );
    h.click("Apply");
    assert!(h.app.pattern_dialog.is_some());
    phase3b_data(&h, &[0, 1, 2, 3]);
    assert_eq!(h.tab().content_version(), 0);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("Cancel");
    assert_eq!(
        std::fs::read(h.temp.0.join("four.bin")).unwrap(),
        [0, 1, 2, 3]
    );
    assert!(
        painted.iter().any(|s| s.to_lowercase().contains("expand")),
        "plan requires explicit expand-first hint"
    );
}

#[test]
fn phase3b_overwrite_guidance_not_for_valid_or_other_edits() {
    let mut h = EditUi::new();
    h.open("five.bin", &[0, 1, 2, 3, 4], false);
    h.click("03");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    h.click("Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    phase3b_data(&h, &[0, 1, 2, 0xaa, 0xbb]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_data(&h, &[0, 1, 2, 3, 4]);
    h.click("04");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    // Same pattern would exceed EOF for overwrite, but is valid in Insert.
    h.click("Insert");
    h.click("Insert 2 Bytes");
    phase3b_wait(&mut h, |h| {
        h.app.pattern_dialog.is_none() && !h.app.ws.busy()
    });
    phase3b_data(&h, &[0, 1, 2, 3, 0xaa, 0xbb, 4]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_data(&h, &[0, 1, 2, 3, 4]);
    assert_eq!(
        std::fs::read(h.temp.0.join("five.bin")).unwrap(),
        [0, 1, 2, 3, 4]
    );
}

#[test]
fn phase3b_inline_overwrite_past_eof_uses_same_guidance() {
    let mut h = EditUi::new();
    let source = [0, 1, 2, 3];
    h.open("inline-tail.bin", &source, false);
    h.click("02");
    h.key(
        Key::ArrowRight,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        None,
    );
    let selection = h.tab().position.selection;
    h.typing(Key::A, "a");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("A BB CC".into())]);
    let out = h.frame(vec![]);
    let message = "Expand file first before overwriting: Requested 0x2～0x4, EOF 0x3, Missing 0x1 (1) Byte";
    assert!(
        find_text(&out, message).is_some(),
        "inline preview must display the same expand-first guidance"
    );
    h.click("Apply");
    assert!(h.app.pattern_dialog.is_some());
    phase3b_data(&h, &source);
    assert_eq!(h.tab().position.selection, selection);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("Cancel");
    assert_eq!(
        std::fs::read(h.temp.0.join("inline-tail.bin")).unwrap(),
        source
    );
}

fn r3_press(h: &mut EditUi, label: &str) -> egui::Pos2 {
    let out = h.frame(vec![]);
    let pos = find_text(&out, label).unwrap_or_else(|| panic!("missing {label}"));
    h.frame(vec![
        egui::Event::PointerMoved(pos),
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    pos
}
fn r3_release(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }
}
fn r3_escape() -> egui::Event {
    egui::Event::Key {
        key: Key::Escape,
        physical_key: Some(Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}
#[test]
fn r3_floating_cancel_before_completed_worker_poll() {
    let mut h = EditUi::new();
    let source = vec![0; 270000];
    h.open("a.bin", &source, false);
    // Existing redo survives cancellation of a completely prepared bulk operation.
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    h.key(Key::Z, EditUi::ctrl(), None);
    h.frame(vec![]);
    let v = h.tab().content_version();
    let selection = h.tab().position.selection;
    let history = h.app.ws.history_summary();
    let target = h.app.ws.edit_target().unwrap();
    let release = crate::workspace::tests::hold_dialog_edit(&mut h.app.ws, &h.ctx, false);
    h.app.pending_dialog = Some(PendingDialog::Pattern(Box::new(PatternDialog::new(
        target,
        "a.bin".into(),
        EditKind::Overwrite,
        false,
        false,
        "AA".into(),
    ))));
    // Only UI progress delay uses time; worker completion is gated exactly.
    std::thread::sleep(std::time::Duration::from_millis(320));
    h.frame(vec![]);
    let pos = r3_press(&mut h, "Cancel");
    release.send(()).unwrap();
    crate::workspace::tests::wait_for_edit_finished(&h.app.ws);
    h.frame(vec![r3_release(pos)]);
    h.frame(vec![]);
    eprintln!(
        "float release after worker finish: version {} -> {}, byte0 {:?}, history {:?}, pending_error {:?}",
        v,
        h.tab().content_version(),
        h.tab().cell(0),
        h.app.ws.history_summary(),
        h.app.pending_error
    );
    assert_eq!(h.tab().content_version(), v);
    assert_eq!(h.tab().position.selection, selection);
    assert_eq!(h.app.ws.history_summary(), history);
    phase3b_data(&h, &source);
    assert!(
        h.app
            .pending_error
            .as_ref().map(|m|m.get(Lang::En))
            .is_some_and(|e| e.contains("cancel"))
    );
    assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), source);
}
#[test]
fn r3_create_and_escape_same_frame() {
    for size in [5, 262145] {
        let mut h = EditUi::new();
        h.frame(vec![]);
        h.key(Key::N, EditUi::ctrl(), None);
        h.app.new_dialog.as_mut().expect("new dialog").size = size.to_string();
        let pos = r3_press(&mut h, "Create");
        h.frame(vec![r3_release(pos), r3_escape()]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        let completion = h.app.ws.take_edit_completion();
        eprintln!(
            "Create+Esc {size} tabs={} dialog={} pending={} completion={completion:?}",
            h.app.ws.tabs.len(),
            h.app.new_dialog.is_some(),
            h.app.pending_dialog.is_some()
        );
        assert!(h.app.ws.tabs.is_empty());
        assert!(h.app.new_dialog.is_none());
        assert!(h.app.pending_dialog.is_none());
        assert!(completion.is_none());
        h.frame(vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        h.key(Key::N, EditUi::ctrl(), None);
        h.app.new_dialog.as_mut().unwrap().size = "262145".into();
        h.click("Create");
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert_eq!(h.app.ws.tabs.len(), 1);
        assert!(h.app.pending_dialog.is_none());
    }
}
#[test]
fn r3_repeat_apply_and_escape_same_frame() {
    let mut h = EditUi::new();
    let src = vec![0; 270000];
    h.open("repeat.bin", &src, false);
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA".into())]);
    // Set the quantity using actual input from the default Groups field.
    h.click("1");
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("270000".into())]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let pos = r3_press(&mut h, "Overwrite 270000 Bytes");
    h.frame(vec![r3_release(pos), r3_escape()]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let completion = h.app.ws.take_edit_completion();
    eprintln!(
        "Apply+Esc version={} pending={} completion={completion:?}",
        h.tab().content_version(),
        h.app.pending_dialog.is_some()
    );
    assert_eq!(h.tab().content_version(), 0);
    phase3b_data(&h, &src);
    assert!(h.app.pattern_dialog.is_none());
    assert!(completion.is_none());
    assert!(h.app.pending_dialog.is_none());
}

#[test]
fn r3_floating_cancel_after_finish_error_preserved_and_postcommit() {
    for fail in [false, true] {
        let mut h = EditUi::new();
        let source = vec![0; 270000];
        h.open("a.bin", &source, false);
        let target = h.app.ws.edit_target().unwrap();
        let release = crate::workspace::tests::hold_dialog_edit(&mut h.app.ws, &h.ctx, fail);
        h.app.pending_dialog = Some(PendingDialog::Pattern(Box::new(PatternDialog::new(
            target,
            "a.bin".into(),
            EditKind::Overwrite,
            false,
            false,
            "AA".into(),
        ))));
        std::thread::sleep(std::time::Duration::from_millis(320));
        h.frame(vec![]);
        let pos = r3_press(&mut h, "Cancel");
        release.send(()).unwrap();
        crate::workspace::tests::wait_for_edit_finished(&h.app.ws);
        if fail {
            h.frame(vec![r3_release(pos)]);
            h.frame(vec![]);
            assert!(
                h.app
                    .pending_error
                    .as_ref().map(|m|m.get(Lang::En))
                    .is_some_and(|e| e.contains("Cannot allocate 270000 B"))
            );
            assert!(
                h.app
                    .ws
                    .failure
                    .as_ref().map(|m|m.get(Lang::En))
                    .is_some_and(|e| e.contains("Cannot allocate 270000 B"))
            );
            assert_eq!(h.tab().content_version(), 0);
        } else {
            // Poll on an intervening frame before the release; committed data
            // must not be retroactively reported as cancelled.
            h.frame(vec![]);
            assert_eq!(h.tab().content_version(), 1);
            h.frame(vec![r3_release(pos)]);
            h.frame(vec![]);
            assert_eq!(h.tab().content_version(), 1);
            assert!(h.app.pending_dialog.is_none());
            assert!(h.app.pending_error.is_none());
            assert_eq!(h.app.ws.history_summary().steps, 1);
        }
        assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), source);
    }
}
#[test]
fn r3_inline_apply_escape_and_new_dropdown_escape() {
    let mut h = EditUi::new();
    h.frame(vec![]);
    h.key(Key::N, EditUi::ctrl(), None);
    h.frame(vec![]);
    assert!(find_text(&h.frame(vec![]),"1 Byte").is_none());
    h.click("Last address");
    h.frame(vec![]);
    h.click("1 Byte");
    h.frame(vec![]);
    assert!(egui::Popup::is_any_open(&h.ctx));
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert!(h.app.new_dialog.is_some());
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(h.app.new_dialog.is_none());
    h.open("inline.bin", &[0, 1, 2], false);
    h.click("00");
    h.key(
        Key::ArrowRight,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        None,
    );
    h.typing(Key::A, "a");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("A BB".into())]);
    let pos = r3_press(&mut h, "Overwrite 2 Bytes");
    h.frame(vec![r3_release(pos), r3_escape()]);
    h.frame(vec![]);
    phase3b_data(&h, &[0, 1, 2]);
    assert!(h.app.pattern_dialog.is_none());
    assert!(h.app.pending_dialog.is_none());
    assert_eq!(h.app.ws.history_summary().steps, 0);
}
#[test]
fn r3_retry_explicit_original_target_and_reject_stale() {
    for fail in [false, true] {
        let mut h = EditUi::new();
        let source = vec![0; 270000];
        let a = h.open("a.bin", &source, false);
        let b = h.open("b.bin", &[0, 1], false);
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, a);
        let target = h.app.ws.edit_target().unwrap();
        h.key(Key::R, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("AA BB".into())]);
        h.click("1");
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("135000".into())]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        let settings = h.app.pattern_dialog.take().unwrap();
        let release = crate::workspace::tests::hold_dialog_edit(&mut h.app.ws, &h.ctx, fail);
        h.app.pending_dialog = Some(PendingDialog::Pattern(Box::new(settings)));
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, b);
        h.click("00");
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        phase3b_data(&h, &[0xff, 1]);
        if !fail {
            std::thread::sleep(std::time::Duration::from_millis(320));
            h.frame(vec![]);
            h.click("Cancel");
        }
        release.send(()).unwrap();
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert_eq!(h.tab().id, b);
        assert!(h.app.pending_error.is_some());
        for _ in 0..3 {
            h.frame(vec![]);
        }
        eprintln!(
            "retry window: pending_error={:?} modal={} active={:?}",
            h.app.pending_error,
            h.app.modal(),
            h.app.ws.active
        );
        h.click("Return to original settings");
        assert_eq!(h.tab().id, a);
        assert!(h.app.pattern_dialog.is_some());
        assert!(h.app.pending_dialog.is_none());
        for _ in 0..3 {
            h.frame(vec![]);
        }
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        let out = h.frame(vec![]);
        assert!(find_text(&out, "AA BB").is_some());
        assert!(find_text(&out, "135000").is_some());
        fn texts(shape: &egui::Shape, result: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => result.push(t.galley.text().into()),
                egui::Shape::Vec(v) => {
                    for s in v {
                        texts(s, result)
                    }
                }
                _ => (),
            }
        }
        let mut labels = Vec::new();
        for s in &out.shapes {
            texts(&s.shape, &mut labels);
        }
        eprintln!("restored settings: {}", labels.join(" | "));
        assert!(find_text(&out, "Overwrite 270000 Bytes").is_some());
        assert_eq!(h.tab().content_version(), 0);
        phase3b_data(&h, &source);
        h.click("Cancel");
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, b);
        phase3b_data(&h, &[0xff, 1]);
        // A version changed or the path reopened must never redirect retry.
        h.app.pending_dialog = Some(PendingDialog::Pattern(Box::new(PatternDialog::new(
            target,
            "a.bin".into(),
            EditKind::Overwrite,
            false,
            false,
            "AA BB".into(),
        ))));
        h.app.pending_error = Some("original controlled failure".into());
        h.app.ws.switch(a);
        if fail {
            h.app.ws.request_close(Close::Page(a));
            h.open("a.bin", &source, false);
        } else {
            h.app
                .ws
                .active_tab_mut()
                .unwrap()
                .position
                .choose(1, false, 1);
        }
        h.app.ws.switch(b);
        h.frame(vec![]);
        for _ in 0..3 {
            h.frame(vec![]);
        }
        eprintln!(
            "retry window: pending_error={:?} modal={} active={:?}",
            h.app.pending_error,
            h.app.modal(),
            h.app.ws.active
        );
        if fail {
            // Reopening the same path produces a different document ID.
            // A removed owner no longer blocks unrelated settings.
            assert!(h.app.pending_dialog.is_none());
            assert!(h.app.pending_error.is_none());
            assert!(h.app.settings_available());
            let reopened = h.app.ws.tabs.iter().find(|t| t.name().get(Lang::En) == "a.bin").unwrap();
            assert_ne!(reopened.id, a);
            assert_eq!(reopened.content_version(), 0);
            assert_eq!(reopened.cell(0), Cell::Data(0));
        } else {
            h.click("Return to original settings");
            assert!(h.app.pending_dialog.is_some());
            assert!(
                h.app
                    .pending_error
                    .as_ref().map(|m|m.get(Lang::En))
                    .is_some_and(|e| e.contains("original controlled failure")
                        && h.app.retry_error.as_ref().unwrap().en.contains("Cannot return to settings"))
            );
        }
        assert_eq!(h.tab().id, b);
        assert!(h.app.pattern_dialog.is_none());
        phase3b_data(&h, &[0xff, 1]);
        assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), [0, 1]);
    }
}
#[test]
fn r3_preview_and_submit_copy_failure_retries() {
    let mut h = EditUi::new();
    let src = [0, 0x11, 0x22, 0x33];
    h.open("preview.bin", &src, false);
    h.click("11");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("11 FF".into())]);
    let out = h.frame(vec![]);
    assert!(find_text(&out, "Before").is_some());
    assert!(find_text(&out, "After").is_some());
    assert!(find_text(&out, "11 22").is_some());
    assert!(find_text(&out, "11 FF").is_some());
    edit_dialog::fail_next_pattern_copy();
    h.click("Overwrite 2 Bytes");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "Cannot allocate pattern: 2 Bytes").is_some());
    phase3b_data(&h, &src);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none());
    phase3b_data(&h, &[0, 0x11, 0xff, 0x33]);
    h.click("11");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("11 FF".into())]);
    // The actual native source label can be much longer under Windows.
    // Validate the preview contract and scroll the rendered label into view.
    h.app.pattern_dialog.as_mut().unwrap().name =
        format!("C:/{}preview.bin", "long source folder/".repeat(16)).into();
    h.frame(vec![]);
    let p = h.app.pattern_dialog.as_ref().unwrap().ready_preview().unwrap();
    assert_eq!(p.history_payload_bytes, 0);
    assert_eq!(p.changed_bytes, 0);
    assert_eq!(p.before_first, [0x11, 0xff]);
    assert_eq!(p.first, [0x11, 0xff]);
    h.scroll_pattern_labels(&[
        "No change",
        "History payload: 0x0 (0) Bytes, allocation checked at commit",
    ]);
    let history = h.app.ws.history_summary();
    h.click("Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none());
    assert_eq!(h.app.ws.history_summary(), history);
    h.key(Key::N, EditUi::ctrl(), None);
    h.app.new_dialog.as_mut().unwrap().size = "5".into();
    h.frame(vec![]);
    edit_dialog::fail_next_pattern_copy();
    h.click("Create");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "Cannot allocate pattern: 1 Byte").is_some());
    assert_eq!(h.app.ws.tabs.len(), 1);
    h.click("Create");
    phase3b_wait(&mut h, |h| h.app.new_dialog.is_none());
    phase3b_data(&h, &[0x20; 5]);
    assert_eq!(std::fs::read(h.temp.0.join("preview.bin")).unwrap(), src);
}

#[test]
fn status_gestures_bind_to_one_open_wait_read_and_retry() {
    use crate::workspace::tests::hold_actual_open;
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.open("read.bin", &[7; 64], true);
    let path = h.temp.0.join("same.bin");
    std::fs::write(&path, [8]).unwrap();
    let waiting = h.temp.0.join("other").join("same.bin");
    std::fs::create_dir(waiting.parent().unwrap()).unwrap();
    std::fs::write(&waiting, [9]).unwrap();
    let request = || OpenRequest::new(waiting.clone(), OpenOptions::default());
    let (release, _) = hold_actual_open(&mut h.app.ws, path.clone(), &h.ctx);
    h.frame(vec![]);
    let pos = r3_press(&mut h, "Cancel");
    h.app.ws.cancel_open();
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.opening());
    let (release, cancelled) = hold_actual_open(&mut h.app.ws, path.clone(), &h.ctx);
    h.frame(vec![]);
    h.frame(vec![r3_release(pos)]);
    assert!(!cancelled());
    h.app.ws.launch_open(request(), &h.ctx);
    let out = h.frame(vec![]);
    let name = std::path::Path::new("other").join("same.bin");
    assert!(status_readable(&out, &format!("One waiting · {}", name.display())).is_some());
    assert!(status_readable(&out, &format!("Opening · {}", h.temp.0.file_name().unwrap().to_string_lossy())).is_some());
    let pos = r3_press(&mut h, "Cancel queued request");
    let old = h.app.ws.queued.as_ref().unwrap().serial;
    h.app.ws.withdraw(old);
    h.app.ws.launch_open(request(), &h.ctx);
    h.frame(vec![]);
    h.frame(vec![r3_release(pos)]);
    assert!(h.app.ws.queued.is_some());
    h.click("Cancel queued request");
    assert!(h.app.ws.queued.is_none());
    let pos = r3_press(&mut h, "Cancel");
    h.frame_with_focus(vec![], false);
    h.frame(vec![r3_release(pos)]);
    assert!(!cancelled());
    h.click("Cancel");
    assert!(cancelled());
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let (release, _) = h.app.ws.hold_visible_read_for_test(&h.ctx);
    h.frame(vec![]);
    let pos = r3_press(&mut h, "Cancel");
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let (release, cancelled) = h.app.ws.hold_visible_read_for_test(&h.ctx);
    h.frame(vec![]);
    h.frame(vec![r3_release(pos)]);
    assert!(!cancelled());
    h.click("Cancel");
    assert!(cancelled());
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    let pos = r3_press(&mut h, "Retry read");
    let key = h.app.ws.retry_key().unwrap();
    h.app.ws.retry_read(key);
    let (release, _) = h.app.ws.hold_visible_read_for_test(&h.ctx);
    h.app.ws.cancel_read();
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    h.frame(vec![r3_release(pos)]);
    assert!(h.app.ws.retry_key().is_some());
    h.click("Retry read");
    phase3b_wait(&mut h, |h| {
        !h.app.ws.busy() && h.tab().cell(0) == Cell::Data(7)
    });
}

#[test]
fn dismiss_gesture_cannot_clear_an_unseen_arrival() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.open("test.bin", &[0], false);
    h.app.ws.record_failure("original".into());
    let pos = r3_press(&mut h, "Dismiss message");
    let new = "未讀 repeated error\n".repeat(40);
    h.app.ws.unseen_transfer_failure(new.clone().into());
    h.frame(vec![r3_release(pos)]);
    let (release, _) = crate::workspace::tests::hold_actual_edit(&mut h.app.ws, &h.ctx);
    h.app.ws.request_close(Close::Exit);
    assert_eq!(h.app.ws.exit_failure, Some(new.into()));
    assert!(h.app.ws.failure.is_some());
    h.app.ws.answer_close(None);
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.app.ws.set_language(Lang::Zh);
    let pos = r3_press(&mut h, "清除訊息");
    h.frame_with_focus(vec![], false);
    h.frame(vec![r3_release(pos)]);
    assert!(h.app.ws.failure.is_some());
    h.click("清除訊息");
    assert!(h.app.ws.failure.is_none());
    h.app.ws.unseen_transfer_failure("same".into());
    let pos = r3_press(&mut h, "清除訊息");
    h.app.ws.unseen_transfer_failure("same".into());
    h.frame(vec![r3_release(pos)]);
    assert_eq!(
        h.app
            .ws
            .failure
            .as_ref()
            .unwrap()
            .get(Lang::Zh)
            .matches("same")
            .count(),
        2
    );
}

#[test]
fn sparse_edit_progress_uses_checkpoints_not_bytes() {
    use bineditor_tool_core::{Control, Document, History, Progress};
    #[derive(Default)]
    struct Events(Vec<Progress>);
    impl Control for Events {
        fn cancelled(&mut self) -> bool {
            false
        }
        fn progress(&mut self, p: Progress) {
            self.0.push(p);
        }
    }
    let temp = crate::workspace::tests::Temp::new();
    let path = temp.0.join("empty.hex");
    std::fs::write(&path, b":00000001FF\n").unwrap();
    let mut doc = Document::open(path, OpenOptions::default()).unwrap();
    let id = doc.id();
    let mut history = History::default();
    let mut events = Events::default();
    let edit = doc
        .edit_snapshot()
        .unwrap()
        .prepare_pattern(id, 0, 0, &[0xaa], 270_017, EditMode::Insert, &mut events)
        .unwrap();
    history.commit_prepared(&mut doc, edit).unwrap();
    let mut replay = Events::default();
    let undo = history
        .prepare_move(id, false)
        .unwrap()
        .prepare(&doc.edit_snapshot().unwrap(), doc.version(), &mut replay)
        .unwrap();
    history.commit_prepared(&mut doc, undo).unwrap();
    assert_eq!(doc.defined_bytes(), 0);
    let mut labels = Vec::new();
    for (events, stage) in [
        (&events, Stage::PreviewEdit),
        (&events, Stage::PrepareEdit),
        (&replay, Stage::PrepareEdit),
    ] {
        let p = events
            .0
            .iter()
            .rev()
            .find(|p| p.stage == stage && p.processed > 0)
            .unwrap();
        assert_eq!(p.total, None);
        for lang in [Lang::En, Lang::Zh] {
            let r = crate::workspace::ProgressReport {
                id: 1,
                serial: None,
                operation: "HEX",
                cancellable: true,
                opening: false,
                editing: true,
                source: "empty.hex".into(),
                full_path: None,
                value: Some(*p),
                elapsed: Duration::from_secs(2),
                cancelling: false,
            };
            let text = progress_text(lang, &r);
            assert!(text.contains(lang.text("進行中", "Working")));
            labels.push(text);
        }
    }
    assert!(
        labels
            .iter()
            .all(|s| !s.contains("Bytes") && !s.contains('%')),
        "{labels:?}"
    );
}

#[test]
fn progress_labels_are_localized_and_reset_totals() {
    let mut report = crate::workspace::ProgressReport {
        id: 1,
        serial: None,
        operation: "Opening",
        cancellable: true,
        opening: true,
        editing: false,
        source: "A.bin".into(),
        full_path: None,
        elapsed: Duration::from_secs(2),
        cancelling: false,
        value: None,
    };
    for (processed, total, expected) in [
        (96, Some(256), "37.5%"),
        (0, Some(1), "0.0%"),
        (1, Some(1), "100.0%"),
        (1, None, ""),
        (1, Some(0), ""),
    ] {
        report.value = Some(bineditor_tool_core::Progress {
            stage: Stage::OrganizeHex,
            processed,
            total,
        });
        let text = progress_text(Lang::En, &report);
        assert!(text.contains(expected) && text.contains("records") && text.contains("A.bin"));
        assert_eq!(text.contains('%'), !expected.is_empty());
        assert!(progress_text(Lang::Zh, &report).contains("記錄"));
    }
    for stage in [Stage::PreviewEdit, Stage::PrepareEdit] {
        report.value = Some(bineditor_tool_core::Progress {
            stage,
            processed: 96,
            total: Some(256),
        });
        for lang in [Lang::En, Lang::Zh] {
            assert!(progress_text(lang, &report).contains("96 / 256 Bytes (37.5%)"));
        }
    }
    report.operation = "開啟中";
    report.value = Some(bineditor_tool_core::Progress {
        stage: Stage::VerifySource,
        processed: 0,
        total: None,
    });
    let text = progress_text(Lang::Zh, &report);
    assert!(text.contains("查驗來源") && !text.contains('%') && !text.contains("records"));
}

#[test]
fn completed_work_removes_cancel_from_open_close_prompt() {
    let mut h = EditUi::new();
    let id = h.open("closing.bin", &[0; 32], false);
    let (release, cancelled) = crate::workspace::tests::hold_actual_edit(&mut h.app.ws, &h.ctx);
    h.app.ws.request_close(Close::Page(id));
    h.frame(vec![]);
    let pos = r3_press(&mut h, "Cancel work then close");
    release.send(()).unwrap();
    crate::workspace::tests::wait_for_edit_finished(&h.app.ws);
    h.frame(vec![]);
    h.frame(vec![]);
    let out = h.frame(vec![r3_release(pos)]);
    assert!(find_text(&out, "Current work finished").is_some());
    assert!(find_text(&out, "Cancel work then close").is_none());
    assert_eq!(h.app.ws.close_prompt, Some(Close::Page(id)));
    assert!(!cancelled());
    h.click("Close");
    assert_eq!(h.app.ws.discard_prompt, Some(Close::Page(id)));
    h.frame(vec![]);
    h.click("Cancel");
    assert_eq!(h.app.ws.history_summary().undo, 1);
    phase3b_data(&h, &[0xaa; 32]);
}
