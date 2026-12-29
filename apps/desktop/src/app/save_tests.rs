fn save_copy(h: &mut EditUi) {
    h.key(
        Key::S,
        Modifiers {
            shift: true,
            ..EditUi::ctrl()
        },
        None,
    );
    wait_reload_button(h, "Preview save");
}
fn confirm_copy(h: &mut EditUi) {
    h.click("Preview save");
    wait_reload_button(h, "Confirm save");
    h.click("Confirm save");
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
    std::fs::write(&dst, [9]).unwrap();
    save_copy(&mut h);
    confirm_copy(&mut h);
    wait_reload_button(&mut h, "Confirm this version");
    h.click("Back");
    settle_save(&mut h);
    assert_eq!(std::fs::read(&dst).unwrap(), [9]);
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
    assert_eq!(std::fs::read(&dst).unwrap(), [3, 2]);
    assert!(h.app.ws.overwrite(1, 5, 1));
    h.key(Key::S, EditUi::ctrl(), None);
    settle_save(&mut h);
    assert_eq!(std::fs::read(&dst).unwrap(), [3, 5]);
    assert_eq!(std::fs::read(&src).unwrap(), [1, 2]);
}
#[test]
fn save_frames_external_backup_and_recreate() {
    let mut h = EditUi::new();
    h.open("disk.bin", &[1, 2], false);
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
    h.click("Reload original");
    settle_save(&mut h);
    assert_eq!(h.tab().id, a);
    assert!(h.app.ws.reload_prompt.is_some());
    h.click("Back");
    assert!(h.tab().modified());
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
        wait_reload_button(&mut h, "Preview save");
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
    h.click("Preview save");
    wait_reload_button(&mut h, "Confirm save");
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
    h.click("Back");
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
    let enter = |pressed, repeat| egui::Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed,
        repeat,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![enter(true, false)]);
    assert!(h.ctx.memory(|m| m.focused().is_some()));
    h.frame(vec![enter(true, true)]);
    h.frame(vec![enter(false, false)]);
    assert!(find_text(&h.frame(vec![]), "Preview save").is_some());
    h.key(Key::Enter, Modifiers::NONE, None);
    wait_reload_button(&mut h, "Confirm save");
    assert!(!dest.exists());
    h.click("Back");
    assert!(!dest.exists());
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(!h.tab().modified());

    save_copy(&mut h);
    h.app.export.filename("bad/name");
    h.frame(vec![]);
    h.click("bad/name");
    let field = h.ctx.memory(|m| m.focused()).unwrap();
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
