fn save_copy(h: &mut EditUi) {
    h.key(
        Key::S,
        Modifiers {
            shift: true,
            ..EditUi::ctrl()
        },
        None,
    );
    wait_reload_button(h, "Preview");
}
fn confirm_copy(h: &mut EditUi) {
    h.click("Preview");
    wait_reload_button(h, "Hide preview");
    h.click("Save");
}
fn save_options(h: &mut EditUi) {
    h.click("File");
    h.click("Save options for this file");
    wait_reload_button(h, "Start save");
    h.click("Keep one .bak when replacing the original");
    h.frame(vec![]);
    h.frame(vec![]);
    h.click("Start save");
}
#[test]
fn save_frames_copy_protected_and_original() {
    let mut h = EditUi::new();
    let b = h.open("other.bin", &[4], true);
    assert!(h.app.ws.save_key(b).is_none());
    h.open("src.bin", &[1, 2], false);
    assert!(h.app.ws.overwrite(0, 3, 0));
    let src = h.temp.0.join("src.bin");
    let dst = h.temp.0.join("src-copy.bin");
    std::fs::write(&dst, [7, 8]).unwrap();
    save_copy(&mut h);
    confirm_copy(&mut h);
    wait_reload_button(&mut h, "Confirm this version");
    h.click("Back");
    settle_save(&mut h);
    assert_eq!(std::fs::read(&dst).unwrap(), [7, 8]);
    assert!(h.tab().modified());
    save_copy(&mut h);
    h.app.export.filename("other.bin");
    confirm_copy(&mut h);
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("other.bin")).unwrap(), [4]);
    save_copy(&mut h);
    h.app.export.filename("src.bin");
    confirm_copy(&mut h);
    wait_reload_button(&mut h, "Start save");
    h.click("Back");
    assert_eq!(std::fs::read(&src).unwrap(), [1, 2]);
    save_copy(&mut h);
    h.click("Verify after writing");
    h.frame(vec![]);
    h.frame(vec![]);
    confirm_copy(&mut h);
    wait_reload_button(&mut h, "Confirm this version");
    h.click("Confirm this version");
    settle_save(&mut h);
    assert_eq!(h.tab().path.as_ref(), Some(&dst));
    assert_eq!(h.app.ws.dirs[1].as_ref(), Some(&h.temp.0));
    h.app.ws.dirs[1] = None;
    assert_eq!(std::fs::read(&dst).unwrap(), [3, 2]);
    assert!(h.app.ws.overwrite(1, 5, 1));
    h.key(Key::S, EditUi::ctrl(), None);
    settle_save(&mut h);
    assert_eq!(std::fs::read(&dst).unwrap(), [3, 5]);
    assert!(h.app.ws.dirs[1].is_none());
    assert_eq!(std::fs::read(&src).unwrap(), [1, 2]);
}
#[test]
fn save_frames_external_backup_and_recreate() {
    let mut h = EditUi::new();
    let id = h.open("disk.bin", &[1, 2], false);
    // Opening also issues a visible-source check, which is independent of
    // the main work queue. Settle it before beginning the deliberate write
    // race, rather than relying on the platform's worker scheduling.
    phase3b_wait(&mut h, |h| !h.tab().external_notice_checking());
    let original_observation = h.tab().external_notice_key();
    let original_history = h.app.ws.history_summary();
    let p = h.temp.0.join("disk.bin");
    let bak = h.temp.0.join("disk.bin.bak");
    std::fs::write(&p, [3, 4]).unwrap();
    h.click("Save");
    wait_reload_button(&mut h, "Overwrite anyway…");
    h.click("Overwrite anyway…");
    std::fs::write(&p, [5, 6, 7]).unwrap();
    h.click("Confirm this version");
    settle_save(&mut h);
    assert_eq!(std::fs::read(&p).unwrap(), [5, 6, 7]);
    assert!(
        !bak.exists(),
        "rejected stale consent must not create a backup"
    );
    assert_eq!(h.tab().cell(0), Cell::Data(1));
    assert_eq!(h.tab().cell(1), Cell::Data(2));
    assert_eq!(h.app.ws.history_summary(), original_history);

    // The source version changed after it was presented for confirmation.
    // Observe that new version explicitly; it is not an already answered
    // save conflict and is entitled to its own central notification.
    h.app.ws.recheck(id, &h.ctx);
    phase3b_wait(&mut h, |h| !h.tab().external_notice_checking());
    wait_reload_button(&mut h, "Keep current content");
    assert!(h.app.external_prompt.is_some());
    let observed = h.tab().external_notice_key();
    assert_ne!(observed, original_observation);
    h.click("Keep current content");
    assert!(h.app.external_prompt.is_none());
    assert_eq!(h.tab().cell(0), Cell::Data(1));
    assert_eq!(h.tab().cell(1), Cell::Data(2));
    assert_eq!(h.app.ws.history_summary(), original_history);
    assert_eq!(std::fs::read(&p).unwrap(), [5, 6, 7]);

    // The same observation must not steal the File menu on the retry.
    h.app.ws.recheck(id, &h.ctx);
    phase3b_wait(&mut h, |h| !h.tab().external_notice_checking());
    h.frame(vec![]);
    assert_eq!(h.tab().external_notice_key(), observed);
    assert!(h.app.external_prompt.is_none());
    save_options(&mut h);
    wait_reload_button(&mut h, "Overwrite anyway…");
    h.click("Overwrite anyway…");
    h.click("Confirm this version");
    settle_save(&mut h);
    assert_eq!(std::fs::read(&p).unwrap(), [1, 2]);
    assert_eq!(std::fs::read(&bak).unwrap(), [5, 6, 7]);
    assert!(h.app.ws.overwrite(0, 8, 0));
    save_options(&mut h);
    settle_save(&mut h);
    assert_eq!(std::fs::read(&bak).unwrap(), [1, 2]);
    assert_eq!(std::fs::read(&p).unwrap(), [8, 2]);
    save_options(&mut h);
    settle_save(&mut h);
    assert_eq!(std::fs::read(&bak).unwrap(), [1, 2]);
    std::fs::remove_file(&p).unwrap();
    h.click("Save");
    wait_reload_button(&mut h, "Recreate…");
    h.click("Back");
    settle_save(&mut h);
    assert!(!p.exists());
    h.frame(vec![]);
    assert!(
        h.app.external_prompt.is_none(),
        "the missing-file save conflict was already presented"
    );
    assert_eq!(h.tab().cell(0), Cell::Data(8));
    assert_eq!(std::fs::read(&bak).unwrap(), [1, 2]);
    h.click("Save");
    wait_reload_button(&mut h, "Recreate…");
    h.click("Recreate…");
    h.click("Confirm this version");
    settle_save(&mut h);
    assert_eq!(std::fs::read(&p).unwrap(), [8, 2]);
    assert_eq!(std::fs::read(&bak).unwrap(), [1, 2]);
}
#[test]
fn save_frames_background_target_and_reload() {
    let mut h = EditUi::new();
    for dir in ["a", "b"] {
        std::fs::create_dir(h.temp.0.join(dir)).unwrap()
    }
    let a = h.open("a/same.bin", &[1, 2], false);
    assert!(h.app.ws.overwrite(0, 9, 0));
    let b = h.open("b/same.bin", &[3, 4], false);
    let p = h.temp.0.join("a/same.bin");
    let pos = find_text(&h.frame(vec![]), "● same.bin").unwrap();
    comparison_context_right(&mut h, pos);
    h.click("Save this tab");
    settle_save(&mut h);
    assert_eq!(h.tab().id, b);
    assert_eq!(std::fs::read(&p).unwrap(), [9, 2]);
    assert_eq!(std::fs::read(h.temp.0.join("b/same.bin")).unwrap(), [3, 4]);
    h.app.ws.switch(a);
    assert!(h.app.ws.overwrite(1, 6, 1));
    h.app.ws.switch(b);
    std::fs::write(&p, [7, 8, 9]).unwrap();
    let pos = find_text(&h.frame(vec![]), "● same.bin").unwrap();
    comparison_context_right(&mut h, pos);
    h.click("Save this tab");
    wait_reload_button(&mut h, "Reload original");
    // Returning from the background tab save focuses A and schedules a
    // fresh visible-source check. Hold that independent check, not the
    // save worker, to exercise the legitimate unavailable Reload interval.
    h.app.ws.hold_source_checks = true;
    h.click("Reload original");
    settle_save(&mut h);
    assert_eq!(h.tab().id, a);
    assert!(h.app.ws.reload_prompt.is_some());
    let observed = h.tab().external_notice_key();
    let history = h.app.ws.history_summary();
    h.click("Back");
    assert!(h.tab().modified());
    let checking = h.frame(vec![]);
    assert!(h.tab().external_notice_checking());
    assert!(!h.tab().can_reload());
    assert!(find_text(&checking, "Reload").is_none());
    assert!(
        h.app.external_prompt.is_none(),
        "the explicit reload decision already acknowledged this observation"
    );
    assert_eq!(h.tab().external_notice_key(), observed);
    assert_eq!(h.app.ws.history_summary(), history);
    h.app.ws.hold_source_checks = false;
    phase3b_wait(&mut h, |h| h.tab().can_reload());
    wait_reload_button(&mut h, "Reload");
    assert_eq!(h.tab().external_notice_key(), observed);
    assert!(h.app.external_prompt.is_none());
    assert_eq!(h.tab().cell(0), Cell::Data(9));
    assert_eq!(h.tab().cell(1), Cell::Data(6));
    assert_eq!(std::fs::read(&p).unwrap(), [7, 8, 9]);
    // The existing confirmation has equivalent safety for Escape and X.
    // Re-entry via the lower status must not regenerate the automatic prompt.
    for close_with_escape in [true, false] {
        phase3b_wait(&mut h, |h| h.tab().can_reload());
        wait_reload_button(&mut h, "Reload");
        assert!(h.app.external_prompt.is_none());
        h.click("Reload");
        assert!(h.app.ws.reload_prompt.is_some());
        if close_with_escape {
            h.key(Key::Escape, Modifiers::NONE, None);
        } else {
            let close = find_texts(&h.frame(vec![]), "×").last().copied().unwrap();
            status_click(&mut h, close);
        }
        h.frame(vec![]);
        assert!(h.app.ws.reload_prompt.is_none());
        assert!(h.app.external_prompt.is_none());
        assert!(h.tab().modified());
        assert_eq!(h.tab().cell(0), Cell::Data(9));
        assert_eq!(h.tab().cell(1), Cell::Data(6));
        assert_eq!(h.tab().external_notice_key(), observed);
        assert_eq!(h.app.ws.history_summary(), history);
        assert_eq!(std::fs::read(&p).unwrap(), [7, 8, 9]);
    }
    h.click("Save");
    wait_reload_button(&mut h, "Reload original");
    h.click("Reload original");
    wait_reload_button(&mut h, "Discard and reload");
    h.click("Discard and reload");
    settle_save(&mut h);
    assert_eq!(h.tab().cell(0), Cell::Data(7));
    assert!(!h.tab().modified());
}
#[test]
fn save_frames_empty_and_sparse() {
    let sparse =
        b":0400000300000001F8\n:0100100011DE\n:0100120022CB\n:0400000500000002F5\n:00000001FF\n";
    for (name, bytes) in [
        ("zero.bin", b"".as_slice()),
        ("eof.hex", b":00000001FF\n"),
        ("s.hex", sparse),
    ] {
        let mut h = EditUi::new();
        h.open(name, bytes, false);
        save_copy(&mut h);
        confirm_copy(&mut h);
        settle_save(&mut h);
        let out = std::fs::read_to_string(h.tab().path.as_ref().unwrap())
            .unwrap()
            .replace("\r\n", "\n");
        assert_ne!(h.tab().path.as_ref().unwrap(), &h.temp.0.join(name));
        if name == "s.hex" {
            assert!(
                out.contains(":0100100011DE") && out.contains(":0100120022CB"),
                "{out}"
            );
            assert!(
                out.ends_with(":0400000300000001F8\n:0400000500000002F5\n:00000001FF\n"),
                "{out}"
            );
            assert_eq!(h.tab().cell(17), Cell::Gap)
        } else {
            assert_eq!(out.as_bytes(), bytes)
        }
    }
}
#[test]
fn save_frames_close_stops_at_failed_backup() {
    let mut h = EditUi::new();
    let a = h.open("a.bin", &[1], false);
    assert!(h.app.ws.overwrite(0, 2, 0));
    h.open("b.bin", &[3], false);
    assert!(h.app.ws.overwrite(0, 4, 0));
    let c = h.open("c.bin", &[5], false);
    assert!(h.app.ws.overwrite(0, 6, 0));
    h.app
        .ws
        .accept_pair(
            crate::workspace::Pair {
                ids: [a, c],
                bases: [0, 0],
            },
            &h.ctx,
        )
        .unwrap();
    comparison_gesture_idle(&mut h);
    h.app.ws.leave_comparison();
    settle_save(&mut h);
    std::fs::write(h.temp.0.join("c.bin.bak"), [99]).unwrap();
    h.app.ws.request_close(Close::All);
    wait_reload_button(&mut h, "Discard");
    h.click("Discard");
    wait_reload_button(&mut h, "Save file");
    h.click("Save file");
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), [4]);
    wait_reload_button(&mut h, "Save file");
    h.click("Keep one .bak when replacing the original");
    h.click("Save file");
    settle_save(&mut h);
    assert!(!h.app.ws.closing());
    assert_eq!(h.app.ws.tabs.len(), 3);
    assert!(h.app.ws.comparison().is_some());
    assert_eq!(
        h.app
            .ws
            .tabs
            .iter()
            .map(|t| t.modified())
            .collect::<Vec<_>>(),
        [true, false, true]
    );
    for (n, v) in [("a.bin", 1), ("c.bin", 5), ("c.bin.bak", 99)] {
        assert_eq!(std::fs::read(h.temp.0.join(n)).unwrap(), [v])
    }
}
#[test]
fn save_frames_unnamed_close_and_external_copy() {
    for named in [false, true] {
        let mut h = EditUi::new();
        let original = h.temp.0.join("orig.bin");
        if named {
            h.open("orig.bin", &[1, 2], false);
            assert!(h.app.ws.overwrite(0, 7, 0));
            std::fs::write(&original, [8, 9]).unwrap()
        } else {
            h.app
                .ws
                .new_bin(2, vec![7, 2], AddressUnit::Byte, &h.ctx)
                .unwrap();
            settle_save(&mut h)
        }
        h.app.ws.request_close(Close::All);
        wait_reload_button(&mut h, "Save file");
        h.click("Save file");
        if named {
            wait_reload_button(&mut h, "Save As");
            h.click("Save As")
        }
        wait_reload_button(&mut h, "Preview");
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
            ..Default::default()
        };
        raw.viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .events
            .push(egui::ViewportEvent::Close);
        let _ = h.ctx.run_ui(raw, |ui| h.app.frame(ui));
        h.app.export.choose(h.temp.0.clone());
        h.app.export.filename("rescue.bin");
        confirm_copy(&mut h);
        settle_save(&mut h);
        assert_eq!(std::fs::read(h.temp.0.join("rescue.bin")).unwrap(), [7, 2]);
        assert!(h.app.ws.tabs.is_empty());
        if named {
            assert_eq!(std::fs::read(original).unwrap(), [8, 9])
        }
    }
}
#[test]
fn save_frames_warning_decisions() {
    for proceed in [false, true] {
        let mut h = EditUi::new();
        let id = h.open("saved.bin", &[1], false);
        assert!(h.app.ws.overwrite(0, 2, 0));
        h.click("Save");
        settle_save(&mut h);
        let p = h.temp.0.join("saved.bin");
        let time = std::fs::metadata(&p).unwrap().modified().unwrap();
        h.open("rest.bin", &[3], false);
        assert!(h.app.ws.overwrite(0, 4, 0));
        h.app.ws.close_prompt = Some(Close::All);
        // Controlled notification after a real successful save. No simulated disk failure.
        h.app
            .ws
            .saved_warning(id, "saved.bin · cleanup warning".into());
        wait_reload_button(&mut h, "Continue");
        if proceed {
            h.click("Continue");
            wait_reload_button(&mut h, "Save file");
            assert!(h.app.ws.closing());
            assert_eq!(h.app.ws.output.saves.batch.current.unwrap().id, h.tab().id);
        } else {
            h.key(Key::Escape, Modifiers::NONE, None);
            assert!(!h.app.ws.closing())
        }
        assert_eq!(h.app.ws.tabs.len(), 2);
        assert_eq!(h.app.ws.tabs[0].id, id);
        assert!(!h.app.ws.tabs[0].modified());
        assert_eq!(std::fs::metadata(p).unwrap().modified().unwrap(), time);
    }
}
#[test]
fn save_frames_wait_switch_cancel_and_confirm() {
    let mut h = EditUi::new();
    let a = h.open("a.bin", &[1, 2], false);
    let b = h.open("b.bin", &[3, 4], false);
    h.app.ws.switch(a);
    assert!(h.app.ws.overwrite(0, 5, 0));
    let path = h.temp.0.join("a.bin");
    std::fs::write(&path, [6, 7]).unwrap();
    let k = h.app.ws.save_key(a).unwrap();
    h.app.ws.plan_save(k, None, &h.ctx);
    h.app.ws.switch(b);
    assert!(h.app.ws.overwrite(0, 8, 0));
    let k = h.app.ws.save_key(b).unwrap();
    h.app.ws.plan_save(k, None, &h.ctx);
    assert!(h.app.ws.queued.is_some());
    wait_reload_button(&mut h, "Cancel job");
    h.app.ws.request_close(Close::Page(a));
    wait_reload_button(&mut h, "Wait then close");
    h.click("Wait then close");
    wait_reload_button(&mut h, "Cancel job");
    h.click("Cancel job");
    wait_reload_button(&mut h, "Confirm save");
    assert_eq!(h.tab().id, b);
    assert_eq!(std::fs::read(&path).unwrap(), [6, 7]);
    assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), [3, 4]);
    assert!(!h.app.ws.closing());
    h.click("Confirm save");
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), [8, 4]);
    assert!(h.app.ws.tabs[0].modified());
    assert!(!h.tab().modified());
    h.app.ws.switch(a);
    h.app.ws.history_move_with_context(false, &h.ctx);
    assert!(!h.tab().modified());
}
#[test]
fn save_frames_half_digit_and_stale_preview() {
    let mut h = EditUi::new();
    let b = h.open("second.bin", &[0], false);
    let a = h.open("digit.bin", &[0, 1], false);
    h.click("00");
    h.typing(Key::A, "a");
    h.key(Key::S, EditUi::ctrl(), None);
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("digit.bin")).unwrap(), [0, 1]);
    h.typing(Key::B, "b");
    h.typing(Key::C, "c");
    assert_eq!(h.tab().cell(0), Cell::Data(0xbc));
    save_copy(&mut h);
    h.click("Preview");
    wait_reload_button(&mut h, "Hide preview");
    h.app.ws.switch(b);
    h.app.ws.switch(a);
    h.frame(vec![]);
    assert!(h.app.ws.output.saves.ready.is_none());
    assert!(!h.temp.0.join("digit-copy.bin").exists());
    assert!(h.tab().modified());
}

#[test]
fn save_frames_history_after_buttons_and_return() {
    let mut h = EditUi::new();
    h.open("key.bin", &[0x65], false);
    h.click("65");
    h.typing(Key::F, "f");
    h.typing(Key::E, "e");
    h.click("Save");
    settle_save(&mut h);
    assert!(!h.tab().modified());
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(h.tab().modified());
    save_copy(&mut h);
    h.click("Cancel");
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(!h.tab().modified());
    save_copy(&mut h);
    confirm_copy(&mut h);
    settle_save(&mut h);
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(h.tab().modified());
    h.click("File");
    h.click("Save (Ctrl+S)");
    settle_save(&mut h);
    assert_eq!(
        std::fs::read(h.temp.0.join("key-copy.bin")).unwrap(),
        [0x65]
    );
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(h.tab().modified());
    assert_eq!(std::fs::read(h.temp.0.join("key.bin")).unwrap(), [0xfe]);
}

fn enter(pressed: bool, repeat: bool) -> egui::Event {
    egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn save_frames_filename_enter_moves_then_previews() {
    let mut h = EditUi::new();
    h.open("key.bin", &[1], false);
    assert!(h.app.ws.overwrite(0, 2, 0));
    let dest = h.temp.0.join("key-copy.bin");
    save_copy(&mut h);
    h.click("key-copy.bin");
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(h.tab().modified());
    h.frame(vec![enter(true, false)]);
    assert!(h.ctx.memory(|m| m.focused().is_some()));
    h.frame(vec![enter(true, true)]);
    h.frame(vec![enter(false, false)]);
    assert!(find_text(&h.frame(vec![]), "Preview").is_some());
    h.key(Key::Enter, Modifiers::NONE, None);
    wait_reload_button(&mut h, "Hide preview");
    assert!(!dest.exists());
    h.click("Cancel");
    assert!(!dest.exists());
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(!h.tab().modified());

    save_copy(&mut h);
    h.app.export.filename("bad/name");
    h.frame(vec![]);
    h.click("bad/name");
    let field = h.ctx.memory(|m| m.focused()).unwrap();
    h.frame(vec![enter(true, false)]);
    h.frame(vec![enter(true, true)]);
    h.frame(vec![enter(false, false)]);
    assert!(h.ctx.memory(|m| m.has_focus(field)));
    for _ in 0..2 {
        h.key(Key::Enter, Modifiers::NONE, None);
        assert!(h.ctx.memory(|m| m.has_focus(field)));
        assert!(h.app.ws.output.running.is_none());
    }
    h.key(Key::Escape, Modifiers::NONE, None);
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(h.tab().modified());
    assert!(!dest.exists());
}

#[test]
fn save_frames_relocate_and_fill() {
    let mut h = EditUi::new();
    let original =
        b":0400000300000001F8\n:01100000AA45\n:02100200FFBB32\n:0400000500000002F5\n:00000001FF\n";
    h.open("map.hex", original, false);
    let reverse = crate::model::Selection {
        anchor: 0x1003,
        cursor: 0x1000,
    };
    assert!(h.app.ws.overwrite(0x1000, 1, 0));
    h.app.ws.history_move_with_context(false, &h.ctx);
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .position
        .set_selection(Some(reverse));
    save_copy(&mut h);
    h.app.export.mapping("1000", "FF");
    confirm_copy(&mut h);
    settle_save(&mut h);
    assert_eq!(h.tab().position.selection, Some(reverse));
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(h.tab().modified());
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(!h.tab().modified());
    for answer in ["Back", "Keep original execution start addresses"] {
        save_copy(&mut h);
        h.app.export.filename("move.hex");
        h.app.export.mapping("FFFFFFFD", "FF");
        h.click("Preview");
        assert!(h.app.ws.output.running.is_none());
        h.app.export.mapping("0", "FF");
        confirm_copy(&mut h);
        wait_reload_button(&mut h, "Keep original execution start addresses");
        h.click(answer);
        settle_save(&mut h);
        if answer == "Back" {
            assert!(!h.temp.0.join("move.hex").exists());
            assert_eq!(h.tab().cell(0x1001), Cell::Gap);
        }
    }
    let data = std::fs::read_to_string(h.temp.0.join("move.hex"))
        .unwrap()
        .replace("\r\n", "\n");
    assert!(data.ends_with(":01000000AA55\n:02000200FFBB42\n:0400000300000001F8\n:0400000500000002F5\n:00000001FF\n"),"{data}");
    assert_eq!(
        h.tab().position.selection,
        Some(crate::model::Selection::single(0))
    );
    assert_eq!(h.tab().cell(1), Cell::Gap);
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(!h.tab().modified());
    h.click("File");
    h.click("Save in another format");
    wait_reload_button(&mut h, "Preview");
    h.click("BIN");
    h.app.export.mapping("", "00");
    confirm_copy(&mut h);
    settle_save(&mut h);
    assert_eq!(h.tab().format, Format::Binary);
    assert_eq!(
        std::fs::read(h.temp.0.join("move-copy.hex")).unwrap(),
        [0xaa, 0, 0xff, 0xbb]
    );
    assert_eq!(std::fs::read(h.temp.0.join("map.hex")).unwrap(), original);
    assert_eq!(h.tab().cell(1), Cell::Data(0));
}

#[test]
fn save_frames_convert_background_and_preserve_pair() {
    let mut h = EditUi::new();
    for dir in ["a", "b"] {
        std::fs::create_dir(h.temp.0.join(dir)).unwrap()
    }
    let a = h.open("a/t.bin", &[0, 10, 13, 128, 255], false);
    assert!(h.app.ws.overwrite(0, 7, 0));
    let b = h.open("b/t.bin", &[1, 2], false);
    h.app
        .ws
        .accept_pair(
            crate::workspace::Pair {
                ids: [a, b],
                bases: [4, 8],
            },
            &h.ctx,
        )
        .unwrap();
    settle_save(&mut h);
    h.app.ws.switch(b);
    let pos = find_text(&h.frame(vec![]), "● t.bin").unwrap();
    comparison_context_right(&mut h, pos);
    h.click("Save this tab as");
    wait_reload_button(&mut h, "Preview");
    h.click("Intel HEX");
    wait_reload_button(&mut h, "Preview");
    confirm_copy(&mut h);
    settle_save(&mut h);
    assert_eq!(h.tab().id, b);
    let file = h.temp.0.join("a/t-copy.bin");
    let data = std::fs::read_to_string(&file).unwrap();
    assert!(data.contains(":05000000070A0D80FF5E"), "{data}");
    assert_eq!(h.app.ws.comparison().unwrap().pair.bases, [0, 8]);
    assert_eq!(
        std::fs::read(h.temp.0.join("a/t.bin")).unwrap(),
        [0, 10, 13, 128, 255]
    );
    assert_eq!(std::fs::read(h.temp.0.join("b/t.bin")).unwrap(), [1, 2]);
    assert!(h.app.ws.overwrite(0, 3, 0));
    h.app.ws.switch(a);
    h.frame(vec![]);
    assert_eq!(h.tab().format, Format::IntelHex);
    save_copy(&mut h);
    h.click("BIN");
    confirm_copy(&mut h);
    settle_save(&mut h);
    assert_eq!(
        h.app.ws.comparison().unwrap().pair,
        crate::workspace::Pair {
            ids: [a, b],
            bases: [0, 8]
        }
    );
    assert_eq!(
        std::fs::read(h.tab().path.as_ref().unwrap()).unwrap(),
        [7, 10, 13, 128, 255]
    );
    h.app.ws.switch(b);
    h.app.ws.history_move_with_context(false, &h.ctx);
    assert!(!h.tab().modified());
}

#[test]
fn save_frames_mapping_enter_keeps_invalid_input_and_previews_once() {
    for (name, data, format, invalid, valid) in [
        ("src.bin", &[1, 2, 3][..], "Intel HEX", "XYZ", "FFFE"),
        (
            "src.hex",
            &b":0100100011DE\n:0100120022CB\n:00000001FF\n"[..],
            "BIN",
            "Q1",
            "00",
        ),
    ] {
        let mut h = EditUi::new();
        h.open(name, data, false);
        let dest = h.temp.0.join("result.dat");
        save_copy(&mut h);
        h.app.export.filename("result.dat");
        h.click(format);
        h.app.export.mapping(invalid, invalid);
        h.frame(vec![]);
        h.frame(vec![]);
        h.click(invalid);
        let field = h.ctx.memory(|m| m.focused()).unwrap();
        let hold = |h: &mut EditUi| {
            h.frame(vec![enter(true, false)]);
            h.frame(vec![enter(true, true)]);
            h.frame(vec![enter(false, false)]);
            assert!(h.app.ws.output.running.is_none());
            assert!(h.app.ws.output.saves.ready.is_none());
        };
        hold(&mut h);
        assert!(h.ctx.memory(|m| m.has_focus(field)), "{format}");
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![
            egui::Event::Text(valid.into()),
            enter(true, false),
            enter(false, false),
        ]);
        assert!(h.ctx.memory(|m| m.has_focus(field)));
        assert!(find_text(&h.frame(vec![]), valid).is_some());
        h.frame(vec![
            egui::Event::Ime(egui::ImeEvent::Preedit {
                text: String::new(),
                active_range_chars: None,
            }),
            enter(true, false),
            enter(false, false),
        ]);
        assert!(h.ctx.memory(|m| m.has_focus(field)));
        hold(&mut h);
        assert!(h.ctx.memory(|m| m.focused().is_some_and(|id| id != field)));
        h.key(Key::Enter, Modifiers::NONE, None);
        wait_reload_button(&mut h, "Hide preview");
        assert!(!dest.exists());
        h.click("Save");
        settle_save(&mut h);
        let bytes = std::fs::read(dest).unwrap();
        if format == "BIN" {
            assert_eq!(bytes, [0x11, 0, 0x22]);
        } else {
            assert!(
                String::from_utf8(bytes)
                    .unwrap()
                    .contains(":02FFFE000102FE")
            );
        }
        assert_eq!(std::fs::read(h.temp.0.join(name)).unwrap(), data);
    }
}

#[test]
fn save_frames_readable_summary_and_safe_return() {
    let mut h = EditUi::new();
    let original: Vec<u8> = (0..1874).map(|i| (i % 251) as u8).collect();
    h.open("sample.bin", &original, false);
    let folder = h
        .temp
        .0
        .join("測試 目錄")
        .join("long path with spaces".repeat(4));
    std::fs::create_dir_all(&folder).unwrap();
    let destination = folder.join("sample-copy.otp");
    for (filename, confirm) in [
        ("sample.bin", false),
        ("sample-copy.otp", false),
        ("sample-copy.otp", true),
    ] {
        save_copy(&mut h);
        h.app.export.choose(folder.clone());
        h.app.export.filename(filename);
        h.click("Preview");
        wait_reload_button(&mut h, "Hide preview");
        let preview = h.frame(vec![]);
        for name in [
            "Source file",
            "sample.bin",
            "Save location",
            filename,
            "Output format and size: BIN · 1874 Bytes",
            "Original backup: Not applicable; Save As leaves the original untouched",
            "Keep position, undo and redo",
        ] {
            assert!(find_text(&preview, name).is_some(), "missing {name}");
        }
        fn has_hex_details(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Text(t) => {
                    t.galley.text().contains("03/05") || t.galley.text().contains("Gap byte")
                }
                egui::Shape::Vec(shapes) => shapes.iter().any(has_hex_details),
                _ => false,
            }
        }
        assert!(!preview.shapes.iter().any(|s| has_hex_details(&s.shape)));
        let rows = status_texts(&preview);
        assert!(rows.iter().any(|(s, _, _)| s == &details::compact(&folder)));
        assert_eq!(
            h.app.export.destination().as_ref(),
            Some(&folder.join(filename))
        );
        h.click("Location");
        for _ in 0..10 {
            h.frame(vec![]);
        }
        assert!(
            status_texts(&h.frame(vec![]))
                .iter()
                .any(|(s, _, _)| s == &source_text(&h.temp.0.join("sample.bin"))
                    || s == &source_text(&folder))
        );
        h.click("Location");
        for _ in 0..10 {
            h.frame(vec![]);
        }
        assert!(find_text(&preview, "Details").is_some());
        h.click("Details");
        assert!(!folder.join(filename).exists());
        let expanded = h.frame(vec![]);
        assert!(find_text(&expanded, "Effective range: 0x0–0x751 (1874 B)").is_some());
        h.click("Details");
        h.screen = egui::vec2(680., 440.);
        let narrow = h.frame(vec![]);
        for name in ["Save", "Cancel", "×"] {
            let point = find_text(&narrow, name).expect(name);
            assert!(egui::Rect::from_min_size(Pos2::ZERO, h.screen).contains(point));
        }
        h.click(if confirm { "Save" } else { "Cancel" });
        if !confirm {
            assert!(!folder.join(filename).exists());
            h.screen = egui::vec2(1000., 700.);
        }
    }
    settle_save(&mut h);
    assert_eq!(std::fs::read(&destination).unwrap(), original);
    assert_eq!(
        std::fs::read(h.temp.0.join("sample.bin")).unwrap(),
        original
    );
    assert_eq!(h.tab().path.as_deref(), Some(destination.as_path()));
}

#[test]
fn save_frames_sparse_conversion_summary_shows_nonzero_effects() {
    let mut h = EditUi::new();
    // data at 0 and 2, execution-start address, end-of-file.
    let data = b":0100000011EE\n:0100020033CA\n:0400000500000001F6\n:00000001FF\n";
    h.open("sparse-preview.hex", data, false);
    save_copy(&mut h);
    h.click("BIN");
    h.app.export.filename("filled.bin");
    h.app.export.mapping("", "FF");
    h.click("Preview");
    wait_reload_button(&mut h, "Hide preview");
    let preview = h.frame(vec![]);
    for name in [
        "Output format and size: BIN · 3 Bytes",
        "Convert format: Intel HEX → BIN",
        "Fill 1 gap Bytes with FF",
        "Omit 1 execution-start address records (03/05)",
        "Clear this tab’s undo and redo and return to start",
    ] {
        assert!(find_text(&preview, name).is_some(), "missing {name}");
    }
    h.click("Save");
    settle_save(&mut h);
    assert_eq!(
        std::fs::read(h.temp.0.join("filled.bin")).unwrap(),
        [0x11, 0xFF, 0x33]
    );
    assert_eq!(
        std::fs::read(h.temp.0.join("sparse-preview.hex")).unwrap(),
        data
    );
}

#[test]
fn inspection_form_fits_content_and_rejects_invalid_names() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.app.preferences.applied.interface_size = 18;
    h.app.inspect_destination();
    for _ in 0..5 {
        h.frame(vec![]);
    }
    let out = h.frame(vec![]);
    let area = h
        .ctx
        .memory(|m| m.area_rect(Id::unique("selection-output")))
        .unwrap();
    let title = status_readable(&out, "Check for leftover temporary files").unwrap();
    let inspect = status_readable(&out, "Inspect only").unwrap();
    let hint = status_readable(&out, "Choose a folder and enter").unwrap();
    assert!((title.x - area.center().x).abs() < 2.);
    assert!(inspect.y > hint.y && inspect.y - hint.y < 60.);
    assert!(area.bottom() - inspect.y < 40.);
    status_click(&mut h, inspect);
    assert!(h.app.output_modal());
    let dir = h
        .temp
        .0
        .join("long parent directory for inspection")
        .join("test")
        .join("output");
    std::fs::create_dir_all(&dir).unwrap();
    h.app.export.choose(dir.clone());
    for _ in 0..4 {
        h.frame(vec![]);
    }
    let summary = details::compact(&dir);
    assert!(summary.contains('…') && summary.ends_with("output"));
    assert!(status_readable(&h.frame(vec![]), &summary).is_some());
    h.click("Location");
    for _ in 0..10 {
        h.frame(vec![]);
    }
    for name in ["", "bad/name"] {
        h.app.export.filename(name);
        for _ in 0..3 {
            h.frame(vec![]);
        }
        let out = h.frame(vec![]);
        assert!(status_texts(&out).iter().any(|(text, rect, clip)| {
            text.replace('\n', "") == source_text(&dir) && clip.intersects(*rect)
        }));
        h.click("Inspect only");
        assert!(h.app.output_modal() && !h.app.ws.busy());
    }
    h.app.export.filename("missing.bin");
    for _ in 0..3 {
        h.frame(vec![]);
    }
    h.click("Inspect only");
    wait_for_source_data(&mut h, |h| !h.app.ws.busy() && !h.app.output_modal());
    assert!(!dir.join("missing.bin").exists());
}

#[test]
fn save_frames_direct_and_collapsed_preview() {
    for preview in [false, true] {
        let mut h = EditUi::new();
        h.open("source.bin", &[1, 2], false);
        assert!(h.app.ws.overwrite(0, 3, 0));
        let dest = h.temp.0.join("source-copy.bin");
        save_copy(&mut h);
        h.click("Verify after writing");
        if preview {
            h.click("Preview");
            wait_reload_button(&mut h, "Hide preview");
            h.click("Hide preview");
            assert!(!dest.exists() && h.tab().modified());
        }
        h.click("Save");
        settle_save(&mut h);
        settle_save(&mut h);
        assert_eq!(std::fs::read(&dest).unwrap(), [3, 2]);
        assert_eq!(h.tab().path.as_ref(), Some(&dest));
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(h.tab().modified());
        h.key(Key::S, EditUi::ctrl(), None);
        settle_save(&mut h);
        assert_eq!(std::fs::read(dest).unwrap(), [1, 2]);
        assert_eq!(std::fs::read(h.temp.0.join("source.bin")).unwrap(), [1, 2]);
    }
}
#[test]
fn save_frames_direct_conversion_and_late_cancel() {
    let mut h = EditUi::new();
    h.open(
        "gap.hex",
        b":0100100011DE\n:0100120033BA\n:00000001FF\n",
        false,
    );
    let dest = h.temp.0.join("new.bin");
    for cancel in [true, false] {
        save_copy(&mut h);
        h.click("BIN");
        h.app.export.filename("new.bin");
        h.app.export.mapping("", "AA");
        h.click("Save");
        wait_reload_button(&mut h, "Hide preview");
        assert!(find_text(&h.frame(vec![]), "Fill 1 gap Bytes with AA").is_some());
        assert!(!dest.exists());
        if cancel {
            h.click("Cancel");
            assert!(!dest.exists());
        } else {
            h.click("Save");
            settle_save(&mut h);
            assert_eq!(std::fs::read(&dest).unwrap(), [0x11, 0xaa, 0x33]);
        }
    }
    save_copy(&mut h);
    h.click("Save");
    h.key(Key::Escape, Modifiers::NONE, None);
    settle_save(&mut h);
    assert!(!h.temp.0.join("new-copy.bin").exists());
}

#[test]
fn save_frames_location_and_hint_do_not_grant_consent() {
    let mut h = EditUi::new();
    h.open("firmware.bin", &[1, 2], false);
    h.app.ws.test_clipboard(Some("KEEP"), false);
    save_copy(&mut h);
    let dir = h
        .temp
        .0
        .join("測試版 資料")
        .join("case ".repeat(8))
        .join("輸出");
    h.app.export.choose(dir.clone());
    h.click("?");
    assert!(egui::Popup::is_any_open(&h.ctx));
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(h.app.export.save.is_some());
    let point = *find_texts(&h.frame(vec![]), "Location").last().unwrap();
    status_click(&mut h, point);
    for _ in 0..10 {
        h.frame(vec![]);
    }
    let path = source_text(&dir);
    h.click(&path);
    h.key(Key::A, EditUi::ctrl(), None);
    h.time += 0.04;
    let mut out = h.ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
            time: Some(h.time),
            focused: true,
            events: vec![egui::Event::Copy],
            ..Default::default()
        },
        |ui| {
            h.app.frame(ui);
            h.app.send_text_output(ui.ctx());
        },
    );
    out.textures_delta.clear();
    settle_save(&mut h);
    assert_eq!(h.app.ws.clipboard_text(), Some(path));
    assert_eq!(
        h.app.export.destination(),
        Some(dir.join("firmware-copy.bin"))
    );
    h.click("Cancel");
    assert!(!dir.exists());
}

#[test]
fn save_frames_edit_after_preview_invalidates_destination_and_options() {
    let mut h = EditUi::new();
    h.open("draft.bin", &[1, 2], false);
    assert!(h.app.ws.overwrite(0, 3, 0));
    save_copy(&mut h);
    h.click("Preview");
    wait_reload_button(&mut h, "Hide preview");
    h.click("draft-copy.bin");
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("other".into())]);
    h.frame(vec![egui::Event::Text(".bin".into())]);
    assert!(h.app.ws.output.saves.ready.is_none());
    assert_eq!(h.app.export.destination(), Some(h.temp.0.join("other.bin")));
    h.click("Preview");
    wait_reload_button(&mut h, "Hide preview");
    for _ in 0..4 {
        h.frame(vec![
            egui::Event::PointerMoved(h.screen.to_pos2() * 0.5),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -160.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    for _ in 0..10 {
        h.frame(vec![]);
    }
    assert!(
        status_texts(&h.frame(vec![]))
            .iter()
            .any(|(s, r, c)| s == "Verify after writing" && c.contains_rect(*r))
    );
    h.click("Verify after writing");
    assert!(h.app.ws.output.saves.ready.is_none());
    h.click("Cancel");
    assert!(h.tab().modified());
    for name in ["other.bin", "draft-copy.bin"] {
        assert!(!h.temp.0.join(name).exists());
    }
}

fn retry_missing_save_folder(action: &str) {
    let mut h = EditUi::new();
    h.open("one.bin", &[1, 2], false);
    assert!(h.app.ws.overwrite(0, 3, 0));
    save_copy(&mut h);
    let dir = h.temp.0.join("drop");
    std::fs::create_dir(&dir).unwrap();
    h.app.export.choose(dir.clone());
    h.app.export.filename("custom.bin");
    std::fs::remove_dir(&dir).unwrap();
    h.click(action);
    settle_save(&mut h);
    assert!(h.app.ws.failure.is_some() && h.tab().modified());
    assert_eq!(std::fs::read(h.temp.0.join("one.bin")).unwrap(), [1, 2]);
    assert!(!dir.exists());
    assert_eq!(h.app.export.destination(), Some(dir.join("custom.bin")));
    assert!(h.app.ws.output.saves.ready.is_none());
    h.app.export.choose(h.temp.0.clone());
    let file = h.temp.0.join("custom.bin");
    for _ in 0..5 {
        h.frame(vec![]);
    }
    assert!(!file.exists() && !h.app.ws.busy());
    h.click("Save");
    settle_save(&mut h);
    settle_save(&mut h);
    assert_eq!(std::fs::read(file).unwrap(), [3, 2]);
    assert_eq!(std::fs::read(h.temp.0.join("one.bin")).unwrap(), [1, 2]);
}
#[test]
fn missing_folder_preview_keeps_draft() {
    retry_missing_save_folder("Preview");
}
#[test]
fn missing_folder_save_keeps_draft() {
    retry_missing_save_folder("Save");
}

#[test]
fn missing_folder_stops_close_without_losing_unnamed_draft() {
    let mut h = EditUi::new();
    h.app
        .ws
        .new_bin(2, vec![7, 2], AddressUnit::Byte, &h.ctx)
        .unwrap();
    settle_save(&mut h);
    h.app.ws.request_close(Close::All);
    wait_reload_button(&mut h, "Save file");
    h.click("Save file");
    wait_reload_button(&mut h, "Preview");
    let dir = h.temp.0.join("missing");
    h.app.export.choose(dir.clone());
    h.app.export.filename("custom.bin");
    h.click("Save");
    settle_save(&mut h);
    assert!(h.app.ws.failure.is_some());
    assert!(!h.app.ws.closing() && h.app.ws.discard_prompt.is_none());
    assert_eq!(h.app.export.destination(), Some(dir.join("custom.bin")));
    assert!(h.tab().modified());
    h.app.export.choose(h.temp.0.clone());
    h.frame(vec![]);
    h.click("Save");
    settle_save(&mut h);
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("custom.bin")).unwrap(), [7, 2]);
    assert!(!h.tab().modified() && !h.app.ws.closing());
}
