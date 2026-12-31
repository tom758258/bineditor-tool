// Exercise the actual grid, menu, dialog and worker handoff with an isolated clipboard.
fn transfer_ready(h: &mut EditUi) {
    phase3b_wait(h, |h| {
        h.app
            .transfer
            .as_ref()
            .is_some_and(|d| d.ready() || d.failed())
    });
    assert!(h.app.transfer.as_ref().unwrap().ready());
    h.frame(vec![]);
}
#[test]
fn transfer_paste_snapshot_cancel_confirmation_and_modes() {
    let mut h = EditUi::new();
    let data = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    h.open("target.bin", &data, false);
    h.key(Key::Insert, Modifiers::NONE, None);
    hex_select(&mut h, 6, 2);
    h.frame(vec![egui::Event::Paste("aa BB".into())]);
    transfer_ready(&mut h);
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(h.app.transfer.is_none());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.frame(vec![]);
    h.app.ws.test_clipboard(Some("aaBB"), false);
    h.key(Key::V, EditUi::ctrl(), None);
    transfer_ready(&mut h);
    h.app.ws.test_clipboard(Some("CC"), false);
    h.click("Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0, 1, 170, 187, 4, 5, 6, 7, 8, 9]);
    assert_eq!(
        h.tab().position.selection,
        Some(model::Selection {
            anchor: 3,
            cursor: 2
        })
    );
    assert_eq!(h.tab().mode, EditMode::Insert);
    assert_eq!(h.app.ws.history_summary().undo, 1);
    h.frame(vec![]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_data(&h, &data);
    hex_select(&mut h, 3, 2);
    h.app.ws.test_clipboard(Some("aa\tbb\r\ncc"), false);
    h.click("Edit");
    h.click(paste(Lang::En));
    transfer_ready(&mut h);
    h.click("Insert data");
    transfer_ready(&mut h);
    h.click("Insert 3 Bytes");
    phase3b_data(&h, &data);
    h.click("Confirm outside selection · 1 Byte");
    h.click("Insert 3 Bytes");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0, 1, 170, 187, 204, 2, 3, 4, 5, 6, 7, 8, 9]);
    assert_eq!(
        h.tab().position.selection,
        Some(model::Selection {
            anchor: 6,
            cursor: 5
        })
    );
    assert_eq!(std::fs::read(h.temp.0.join("target.bin")).unwrap(), data);
}

#[test]
fn transfer_copy_readonly_gaps_busy_and_retry() {
    let mut h = EditUi::new();
    h.open("P.bin", &[0, 0x35, 0x46, 0xf7], true);
    hex_select(&mut h, 3, 0);
    h.frame(vec![egui::Event::Copy]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("00 35 46 F7"));
    h.key(Key::V, EditUi::ctrl(), None);
    assert!(h.app.transfer.is_none());
    phase3b_context_open(&mut h, "35");
    let out = h.frame(vec![]);
    assert!(find_text(&out, paste(Lang::En)).is_none());
    h.click(copy(Lang::En));
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.open("G.hex", HEX_A, false);
    hex_select(&mut h, 0x1003, 0x1000);
    h.key(Key::C, EditUi::ctrl(), None);
    if h.app.ws.failure.is_none() {
        phase3b_wait(&mut h, |h| h.app.ws.failure.is_some());
    }
    // This paste arrived before the failed copy could be shown.
    h.key(Key::V, EditUi::ctrl(), None);
    assert!(h.app.transfer.is_none());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert!(h.app.ws.failure.take().is_some());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("00 35 46 F7"));
    hex_select(&mut h, 0x1000, 0x1000);
    h.app.ws.test_clipboard(None, true);
    h.key(Key::V, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| h.app.transfer.is_none());
    assert!(h.app.ws.failure.take().is_some());
    h.key(Key::C, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert!(h.app.ws.failure.take().is_some());
    h.app.ws.test_clipboard(None, false);
    h.key(Key::C, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("AA"));
    assert_eq!(h.app.ws.history_summary().steps, 0);

    // A supplied sample in the same batch must not displace an earlier Copy.
    h.app.ws.test_clipboard(Some("CD"), false);
    h.frame(vec![
        egui::Event::Key {
            key: Key::C,
            physical_key: Some(Key::C),
            pressed: true,
            repeat: false,
            modifiers: EditUi::ctrl(),
        },
        egui::Event::Paste("CD".into()),
    ]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert!(h.app.transfer.is_none());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("AA"));
}

fn transfer_picker(h: &mut EditUi, name: &str) {
    let path = h.temp.0.join(name);
    h.app.import_target = Some(h.app.ws.edit_target().unwrap());
    h.app.picker = Some(Picker {
        join: thread::spawn(move || {
            Some(OpenRequest::selected(path, OpenOptions::default()).map_err(|e|Message::error(&e)))
        }),
        ignored: false,
        native: true,
    });
    phase3b_wait(h, |h| h.app.picker.is_none());
}
#[test]
fn transfer_file_relocation_fill_invalidates_confirmation() {
    let mut h = EditUi::new();
    let target = h.open("B.bin", &[0x11, 0x22, 0x33, 0x44], false);
    std::fs::write(h.temp.0.join("A.hex"), HEX_A).unwrap();
    hex_select(&mut h, 1, 0);
    transfer_picker(&mut h, "A.hex");
    phase3b_wait(&mut h, |h| {
        h.app.transfer.as_ref().is_some_and(TransferDialog::failed)
    });
    phase3b_replace_text(&mut h, "1000", "0");
    transfer_ready(&mut h);
    h.click("Confirm outside selection · 1 Byte");
    h.click("Fill source gaps");
    transfer_ready(&mut h);
    h.click("Overwrite 4 Bytes");
    assert_eq!(h.tab().content_version(), 0);
    h.click("Confirm outside selection · 2 Bytes");
    h.click("Overwrite 4 Bytes");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().id, target);
    assert_eq!(h.app.ws.tabs.len(), 1);
    phase3b_data(&h, &[170, 255, 255, 187]);
    h.frame(vec![]);
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_data(&h, &[17, 34, 51, 68]);
}
#[test]
fn transfer_alias_disk_version_and_late_copy() {
    let mut h = EditUi::new();
    let b = h.open("B.bin", &[0, 0], false);
    let a = h.open("A.bin", &[17, 34], false);
    std::fs::hard_link(h.temp.0.join("A.bin"), h.temp.0.join("alias.bin")).unwrap();
    h.click("11");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    hex_select(&mut h, 1, 0);
    h.key(Key::C, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("AA 22"));
    transfer_picker(&mut h, "alias.bin");
    transfer_ready(&mut h);
    h.click("Overwrite 2 Bytes");
    phase3b_data(&h, &[170, 34]);
    h.click("Import from this document's disk file");
    h.click("Overwrite 2 Bytes");
    h.app.ws.switch(b);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().id, b);
    phase3b_data(&h, &[0, 0]);
    h.app.ws.switch(a);
    phase3b_data(&h, &[17, 34]);
    h.app.ws.copy(&h.ctx);
    h.app.ws.switch(b);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("AA 22"));
    h.app.ws.switch(a);
    h.app.ws.history_move_with_context(false, &h.ctx);
    phase3b_data(&h, &[170, 34]);
}

#[test]
fn transfer_grouped_addresses_text_focus_and_switch_cancel() {
    let mut h = EditUi::new();
    let first = h.open("first.bin", &[0; 10], false);
    h.open("grouped.bin", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], false);
    h.app.ws.active_tab_mut().unwrap().position.unit = AddressUnit::FourBytes;
    hex_select(&mut h, 9, 4);
    h.key(Key::C, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(
        h.app.ws.clipboard_text().as_deref(),
        Some("04 05 06 07 08 09")
    );
    h.frame(vec![egui::Event::Paste("AA".into())]);
    transfer_ready(&mut h);
    for (w, height) in [(680., 440.), (1060., 640.), (1440., 900.)] {
        h.screen = egui::vec2(w, height);
        for _ in 0..4 {
            h.frame(vec![]);
        }
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "Overwrite 1 Byte").is_some(), "{w}");
        assert!(status_readable(&out, "Cancel").is_some());
    }
    let input = *find_texts(&h.frame(vec![]), "4").last().unwrap();
    status_click(&mut h, input);
    h.key(Key::A, EditUi::ctrl(), None);
    h.app.ws.test_clipboard(Some("9"), false);
    h.key(Key::V, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    transfer_ready(&mut h);
    let out = h.frame(vec![]);
    assert!(status_readable(&out, "Byte 0x9–0x9").is_some());
    h.key(Key::Enter, Modifiers::NONE, None);
    assert_eq!(h.tab().content_version(), 0);
    h.key(Key::Tab, EditUi::ctrl(), None);
    assert_eq!(h.tab().id, first);
    assert!(h.app.transfer.is_none());
    assert_eq!(h.app.ws.history_summary().steps, 0);
}
#[test]
fn transfer_unknown_extension_and_changed_source_during_confirmation() {
    let mut h = EditUi::new();
    h.open("target.bin", &[0; 4], false);
    let path = h.temp.0.join("測試 file.otp");
    std::fs::write(&path, [0xaa, 0xbb]).unwrap();
    transfer_picker(&mut h, "測試 file.otp");
    for (lang, prompt) in [
        (Lang::Zh, "請指定來源格式"),
        (Lang::En, "Choose the source format"),
    ] {
        h.app.ws.set_language(lang);
        h.frame(vec![]);
        assert!(find_text(&h.frame(vec![]), prompt).is_some());
        let dialog = h.app.transfer.as_ref().unwrap();
        assert!(!dialog.ready() && !dialog.failed() && dialog.work().is_none());
    }
    h.click("Binary");
    transfer_ready(&mut h);
    h.click("Auto");
    assert!(find_text(&h.frame(vec![]), "Choose the source format").is_some());
    assert!(!h.app.transfer.as_ref().unwrap().ready());
    h.click("Binary");
    transfer_ready(&mut h);
    std::fs::write(&path, [0x11, 0x22]).unwrap();
    h.click("Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert!(h.app.pending_error.is_some());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    phase3b_data(&h, &[0; 4]);
    assert_eq!(std::fs::read(&path).unwrap(), [0x11, 0x22]);
    h.frame(vec![]);
    h.click("Return to original settings");
    transfer_ready(&mut h);
    h.click("Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0x11, 0x22, 0, 0]);
}

#[test]
fn transfer_format_choice_imports_once_without_clearing_other_errors() {
    for (name, bytes, choice) in [
        ("sample.otp", &[0xaa, 0xbb][..], "Binary"),
        (
            "fp.fpga",
            &b":02000000AABB99\n:00000001FF\n"[..],
            "Intel HEX",
        ),
    ] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 320.);
        h.open("target.bin", &[0; 4], false);
        std::fs::write(h.temp.0.join(name), bytes).unwrap();
        if choice == "Binary" {
            h.app
                .ws
                .unseen_transfer_failure("earlier I/O failure".into());
        }
        let previous = h.app.ws.failure.clone();
        transfer_picker(&mut h, name);
        h.frame(vec![]);
        h.click(choice);
        h.screen = egui::vec2(1060., 720.);
        transfer_ready(&mut h);
        h.app.ws.set_language(Lang::Zh);
        h.frame(vec![]);
        assert!(h.app.ws.dirs[2].is_none());
        h.click("覆寫 2 位元組");
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        phase3b_data(&h, &[0xaa, 0xbb, 0, 0]);
        assert_eq!(h.app.ws.history_summary().undo, 1);
        assert_eq!(h.app.ws.dirs[2].as_ref(), Some(&h.temp.0));
        assert_eq!(h.app.ws.failure, previous, "{name}");
        h.frame(vec![]);
        h.key(Key::Z, EditUi::ctrl(), None);
        phase3b_data(&h, &[0; 4]);
        assert_eq!(h.app.ws.history_summary().undo, 0);
    }
}

#[test]
fn transfer_format_escape_has_no_exit_error() {
    for (name, lang) in [("plain", Lang::Zh), ("sample.otp", Lang::En)] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 320.);
        h.open("target.bin", &[0; 4], false);
        std::fs::write(h.temp.0.join(name), [0xaa]).unwrap();
        h.app.ws.set_language(lang);
        transfer_picker(&mut h, name);
        h.frame(vec![]);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.transfer.is_none());
        phase3b_data(&h, &[0; 4]);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        h.app.ws.request_close(Close::Exit);
        assert_eq!(h.app.ws.exit_failure, None);
        assert_eq!(h.app.ws.failure, None);
    }
}

#[test]
fn transfer_format_only_real_hex_failure_reaches_exit() {
    for name in ["known.hex", "broken.otp"] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 320.);
        h.open("target.bin", &[0; 4], false);
        std::fs::write(h.temp.0.join(name), b":01000000AA54\n:00000001FF\n").unwrap();
        transfer_picker(&mut h, name);
        if name == "broken.otp" {
            h.frame(vec![]);
            h.click("Intel HEX");
        }
        phase3b_wait(&mut h, |h| {
            h.app.transfer.as_ref().is_some_and(TransferDialog::failed)
        });
        h.key(Key::Escape, Modifiers::NONE, None);
        phase3b_data(&h, &[0; 4]);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        h.app.ws.request_close(Close::Exit);
        assert_eq!(h.app.ws.failure, h.app.ws.exit_failure);
        let failure = h.app.ws.failure.as_ref().unwrap();
        for (lang, action, reason) in [
            (
                Lang::En,
                "Import failed",
                "Intel HEX line 1: checksum mismatch",
            ),
            (Lang::Zh, "匯入失敗", "第 1 行的 Intel HEX 校驗碼錯誤"),
        ] {
            let text = failure.get(lang);
            assert_eq!(text.matches(action).count(), 1, "{text}");
            assert!(text.contains(name) && text.contains(reason), "{text}");
        }
    }
}

#[test]
fn transfer_pasting_into_start_cannot_apply_the_previous_address() {
    let mut h = EditUi::new();
    let data = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    h.open("target.bin", &data, false);
    hex_select(&mut h, 9, 4);
    h.frame(vec![egui::Event::Paste("AA".into())]);
    transfer_ready(&mut h);
    let field = *find_texts(&h.frame(vec![]), "4").last().unwrap();
    status_click(&mut h, field);
    h.key(Key::A, EditUi::ctrl(), None);
    h.app.ws.test_clipboard(Some("9"), false);
    let clipboard = h.app.ws.clipboard_for_test();
    let hold = clipboard.lock().unwrap();
    h.key(Key::V, EditUi::ctrl(), None);
    let pos = find_text(&h.frame(vec![]), "Overwrite 1 Byte").unwrap();
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
    drop(hold);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![button(false)]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert!(h.app.transfer.is_some());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    phase3b_data(&h, &data);
}

#[test]
fn transfer_exit_keeps_only_clipped_errors_until_seen_or_dismissed() {
    for dismiss in [false, true] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 440.);
        h.open("data.bin", &[0], false);
        let w = &mut h.app.ws;
        w.unseen_transfer_failure("failed".into());
        w.record_failure("history\n".repeat(10).into());
        w.unseen_transfer_failure("failed".into());
        let out = h.frame(vec![]);
        assert!(status_readable_line(&out, "failed").is_some());
        if dismiss {
            h.click("Dismiss message");
        }
        h.app.ws.request_close(Close::Exit);
        assert_eq!(
            h.app.ws.exit_failure.as_ref().map(|m|m.get(Lang::En)),
            (!dismiss).then_some("failed")
        );
    }
}

fn focus_go_to(h: &mut EditUi) {
    h.key(Key::G, EditUi::ctrl(), None);
    for _ in 0..6 {
        h.frame(vec![]);
    }
    let field = *find_texts(&h.frame(vec![]), "0").last().unwrap();
    status_click(h, field);
}

fn transfer_field_frame(h: &mut EditUi, key: Key, presses: &[bool]) {
    transfer_field_keys(h, presses.iter().map(|&down| (key, down)));
}

fn transfer_field_keys(h: &mut EditUi, keys: impl IntoIterator<Item = (Key, bool)>) {
    let mut out = h.ctx.run_ui(
        egui::RawInput {
            events: keys
                .into_iter()
                .map(|(key, pressed)| egui::Event::Key {
                    key,
                    pressed,
                    physical_key: Some(key),
                    repeat: false,
                    modifiers: EditUi::ctrl(),
                })
                .collect(),
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
            focused: true,
            ..Default::default()
        },
        |ui| {
            h.app.frame(ui);
            h.app.send_text_output(ui.ctx());
        },
    );
    out.textures_delta.clear();
    assert!(
        !out.platform_output
            .commands
            .iter()
            .any(|c| matches!(c, egui::OutputCommand::CopyText(_)))
    );
}

#[test]
fn transfer_field_paste_waits_for_grid_publication() {
    for (fail, supplied) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut h = EditUi::new();
        h.open("source.bin", &[4; 64], true);
        h.app.ws.test_clipboard(Some("09"), fail);
        let (release, _) = h.app.ws.hold_visible_read_for_test(&h.ctx);
        h.key(Key::C, EditUi::ctrl(), None);
        focus_go_to(&mut h);
        h.key(Key::A, EditUi::ctrl(), None);
        if supplied {
            h.frame(vec![egui::Event::Paste("09".into())]);
        } else {
            h.key(Key::V, EditUi::ctrl(), None);
        }
        release.send(()).unwrap();
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        if fail {
            // Input can also arrive after collection but before the first error display.
            h.app.ws.test_clipboard(Some("09"), false);
            if supplied {
                h.frame(vec![egui::Event::Paste("09".into())]);
            } else {
                transfer_field_frame(&mut h, Key::V, &[true, false]);
            }
            phase3b_wait(&mut h, |h| !h.app.ws.busy());
        }
        h.frame(vec![]);
        assert_eq!(
            h.app.number.as_ref().unwrap().start,
            if fail { "0" } else { "04" }
        );
        let errors = h.app.ws.failure.as_ref().map(|m|m.get(Lang::En)).unwrap_or_default();
        assert_eq!(errors.lines().count(), usize::from(fail));
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
}

#[test]
fn transfer_field_paste_waits_for_copy_or_cut_and_stops_on_write_failure() {
    for key in [Key::C, Key::X] {
        for fail in [false, true] {
            let mut h = EditUi::new();
            h.open("data.bin", &[0; 64], false);
            focus_go_to(&mut h);
            h.key(Key::A, EditUi::ctrl(), None);
            h.app.ws.test_clipboard(Some("9"), fail);
            let clipboard = h.app.ws.clipboard_for_test();
            let hold = clipboard.lock().unwrap();
            transfer_field_keys(
                &mut h,
                [(key, true), (key, false), (Key::V, true), (Key::V, false)],
            );
            drop(hold);
            phase3b_wait(&mut h, |h| !h.app.ws.busy());
            h.frame(vec![]);
            let field = &h.app.number.as_ref().unwrap().start;
            assert_eq!(field, if fail && key == Key::X { "" } else { "0" });
            assert_eq!(
                h.app.ws.clipboard_text().as_deref(),
                Some(if fail { "9" } else { "0" })
            );
            assert_eq!(
                h.app.ws.failure.as_ref().map(|s| s.get(Lang::En).lines().count()),
                fail.then_some(1)
            );
        }
    }
}

#[test]
fn transfer_paste_keeps_the_order_of_text_and_selection_changes() {
    for before in [true, false] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        h.key(Key::A, EditUi::ctrl(), None);
        h.app.ws.test_clipboard(Some("9"), false);
        let paste = egui::Event::Key {
            key: Key::V,
            physical_key: Some(Key::V),
            pressed: true,
            repeat: false,
            modifiers: EditUi::ctrl(),
        };
        let digit = egui::Event::Text("1".into());
        h.frame(if before {
            vec![paste, digit]
        } else {
            vec![digit, paste]
        });
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(
            h.app.number.as_ref().unwrap().start,
            if before { "1" } else { "19" }
        );
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
    for key in [Key::C, Key::X] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        h.key(Key::End, Modifiers::NONE, None);
        h.app.ws.test_clipboard(Some("3"), false);
        transfer_field_keys(
            &mut h,
            [(key, true), (key, false), (Key::V, true), (Key::V, false)],
        );
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(h.app.number.as_ref().unwrap().start, "03");
        transfer_field_keys(
            &mut h,
            [
                (Key::V, true),
                (Key::V, false),
                (Key::A, true),
                (Key::A, false),
            ],
        );
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(h.app.number.as_ref().unwrap().start, "03");
        assert!(h.app.ws.failure.is_none());
    }
}

#[test]
fn transfer_drag_during_paste_keeps_the_new_selection() {
    let mut h = EditUi::new();
    h.open("data.bin", &[0; 64], false);
    focus_go_to(&mut h);
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("14".into())]);
    h.time += 1.0; // Start a new gesture after the focus click.
    let rect = status_texts(&h.frame(vec![]))
        .into_iter()
        .rfind(|(text, _, _)| text == "14")
        .unwrap()
        .1;
    let right = rect.right_center();
    let left = rect.left_center();
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    h.frame(vec![egui::Event::PointerMoved(right), button(right, true)]);
    h.app.ws.test_clipboard(Some("9"), false);
    let clipboard = h.app.ws.clipboard_for_test();
    let hold = clipboard.lock().unwrap();
    h.key(Key::V, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::PointerMoved(left)]);
    h.frame(vec![button(left, false)]);
    drop(hold);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    assert_eq!(h.app.number.as_ref().unwrap().start, "14");
    h.frame(vec![egui::Event::Text("3".into())]);
    assert_eq!(h.app.number.as_ref().unwrap().start, "3");
}

#[test]
fn transfer_field_paste_follows_selection_changes_during_a_hold() {
    for scroll in [false, true] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        let text = format!("{}14", "0".repeat(if scroll { 100 } else { 0 }));
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text(text.clone())]);
        h.key(Key::End, Modifiers::NONE, None);
        h.time += 1.;
        let (_, rect, clip) = status_texts(&h.frame(vec![]))
            .into_iter()
            .rfind(|(s, _, _)| s == &text)
            .unwrap();
        let start = rect.right_center() - egui::vec2(1., 0.);
        let end = if scroll {
            egui::pos2(clip.left() - 24., start.y)
        } else {
            start + egui::vec2(2., 0.)
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
        if scroll {
            h.frame(vec![egui::Event::PointerMoved(end)]);
        }
        h.app.ws.test_clipboard(Some("3"), false);
        let clipboard = h.app.ws.clipboard_for_test();
        let hold = clipboard.lock().unwrap();
        h.key(Key::V, EditUi::ctrl(), None);
        if !scroll {
            h.frame(vec![egui::Event::PointerMoved(end)]);
        }
        h.time += 1.;
        for _ in 0..8 {
            h.frame(vec![]);
        }
        h.frame(vec![button(end, false)]);
        drop(hold);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(
            h.app.number.as_ref().unwrap().start,
            if scroll { text.as_str() } else { "143" }
        );
    }
}

#[test]
fn transfer_held_paste_respects_event_order() {
    let chord = |key| {
        [true, false].map(|pressed| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: EditUi::ctrl(),
        })
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    for (action, expected) in [
        ("select", "9"),
        ("type", "29"),
        ("drag after paste", "12"),
        ("reissue", "9"),
        ("supplied", "1234"),
    ] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("12".into())]);
        h.time += 1.;
        let rect = status_texts(&h.frame(vec![]))
            .into_iter()
            .rfind(|(s, _, _)| s == "12")
            .unwrap()
            .1;
        let right = rect.right_center() + egui::vec2(1., 0.);
        let left = rect.left_center();
        h.frame(vec![egui::Event::PointerMoved(right), button(right, true)]);
        if matches!(action, "reissue" | "supplied") {
            h.app.ws.test_clipboard(Some("3"), false);
            h.frame(chord(Key::V).to_vec());
            phase3b_wait(&mut h, |h| !h.app.ws.field_clipboard_busy());
        }
        h.app.ws.test_clipboard(Some("9"), false);
        let mut events = vec![];
        if matches!(action, "select" | "type") {
            events.extend(chord(Key::A));
        }
        if action == "type" {
            events.push(egui::Event::Text("2".into()));
        }
        if action == "reissue" {
            events.push(egui::Event::PointerMoved(left));
        }
        events.extend(chord(Key::V));
        if action == "supplied" {
            events.push(egui::Event::Paste("4".into()));
        }
        let end = if matches!(action, "drag after paste" | "reissue") {
            left - egui::vec2(1., 0.)
        } else {
            right + egui::vec2(1., 0.)
        };
        events.push(egui::Event::PointerMoved(end));
        h.frame(events);
        h.frame(vec![button(end, false)]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(h.app.number.as_ref().unwrap().start, expected, "{action}");
        assert!(h.app.ws.failure.is_none());
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
}

#[test]
fn transfer_empty_copy_or_cut_cannot_bypass_a_failed_write() {
    for key in [Key::C, Key::X] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        h.key(Key::A, EditUi::ctrl(), None);
        h.app.ws.test_clipboard(Some("9"), true);
        let clipboard = h.app.ws.clipboard_for_test();
        let hold = clipboard.lock().unwrap();
        transfer_field_frame(&mut h, Key::X, &[true, false]);
        drop(hold);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !h.app.ws.field_finished_for_test() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        h.app.ws.test_clipboard(None, false);
        transfer_field_keys(
            &mut h,
            [(key, true), (key, false), (Key::V, true), (Key::V, false)],
        );
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert!(h.app.ws.failure.is_some());
        assert!(h.app.number.as_ref().unwrap().start.is_empty());
        h.key(Key::V, EditUi::ctrl(), None);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(h.app.number.as_ref().unwrap().start, "9");
    }
}

#[test]
fn transfer_two_quick_pastes_reject_an_out_of_range_address() {
    for together in [true, false] {
        let mut h = EditUi::new();
        let data = [0; 64];
        h.open("data.bin", &data, false);
        hex_select(&mut h, 63, 4);
        h.frame(vec![egui::Event::Paste("AA".into())]);
        transfer_ready(&mut h);
        let field = *find_texts(&h.frame(vec![]), "4").last().unwrap();
        status_click(&mut h, field);
        h.key(Key::A, EditUi::ctrl(), None);
        h.app.ws.test_clipboard(Some("9"), false);
        let clipboard = h.app.ws.clipboard_for_test();
        let hold = clipboard.lock().unwrap();
        if together {
            transfer_field_frame(&mut h, Key::V, &[true, false, true, false]);
        } else {
            for _ in 0..2 {
                transfer_field_keys(
                    &mut h,
                    [
                        (Key::ControlLeft, true),
                        (Key::V, true),
                        (Key::V, false),
                        (Key::ControlLeft, false),
                    ],
                );
            }
        }
        drop(hold);
        phase3b_wait(&mut h, |h| {
            !h.app.ws.busy() && h.app.transfer.as_ref().unwrap().failed()
        });
        let out = h.frame(vec![]);
        assert!(!find_texts(&out, "99").is_empty());
        assert!(!h.app.transfer.as_ref().unwrap().ready());
        assert!(h.app.ws.failure.is_none());
        phase3b_data(&h, &data);
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
}

#[test]
fn transfer_exit_before_picker_or_confirmation_error_is_drawn() {
    for confirm in [false, true] {
        let mut h = EditUi::new();
        h.open("target.bin", &[0x33], false);
        if confirm {
            let path = h.temp.0.join("source.bin");
            std::fs::write(&path, [0xaa]).unwrap();
            transfer_picker(&mut h, "source.bin");
            transfer_ready(&mut h);
            std::fs::remove_file(path).unwrap();
            h.click("Overwrite 1 Byte");
            if h.app.pending_error.is_none() {
                phase3b_wait(&mut h, |h| h.app.pending_error.is_some());
            }
        } else {
            transfer_picker(&mut h, "missing.bin");
        }
        let error = h.app.ws.failure.clone().unwrap();
        phase3b_data(&h, &[0x33]);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        h.app.ws.request_close(Close::Exit);
        assert_eq!(h.app.ws.exit_failure, Some(error));
    }
}

#[test]
fn transfer_exit_reports_only_unseen_preview_failures() {
    for reveal in [false, true] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 320.);
        h.open("target.bin", &[0x33], false);
        std::fs::write(h.temp.0.join("bad.hex"), b":01000000AA54\n:00000001FF\n").unwrap();
        transfer_picker(&mut h, "bad.hex");
        phase3b_wait(&mut h, |h| {
            h.app.transfer.as_ref().is_some_and(TransferDialog::failed)
        });
        assert!(status_readable_line(&h.frame(vec![]), "checksum").is_none());
        if reveal {
            h.screen = egui::vec2(1060., 720.);
            phase3b_wait(&mut h, |h| !h.app.ws.busy());
            assert!(status_readable_line(&h.frame(vec![]), "checksum").is_some());
        }
        phase3b_data(&h, &[0x33]);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.app.ws.request_close(Close::Exit);
        assert_eq!(h.app.ws.exit_failure.is_some(), !reveal);
        if let Some(error) = &h.app.ws.exit_failure {
            for (lang, action) in [(Lang::Zh, "匯入"), (Lang::En, "Import")] {
                let text = error.get(lang);
                assert!(text.contains(action) && text.contains("bad.hex"), "{text}");
            }
        }
    }
}

#[test]
fn transfer_exit_preserves_an_unshown_preview_start_error() {
    let mut h = EditUi::new();
    h.open("data.bin", &[0x33], false);
    let target = h.app.ws.edit_target().unwrap();
    let clipboard = h.app.ws.clipboard_for_test();
    let hold = clipboard.lock().unwrap();
    h.app.ws.write_field("AA".into(), &h.ctx);
    h.app.open_paste(target, None, &h.ctx);
    let mut dialog = h.app.transfer.take().unwrap();
    assert!(dialog.failed());
    dialog.cancel(&mut h.app.ws);
    h.app.ws.request_close(Close::Exit);
    drop(hold);
    h.app.ws.answer_close(Some(false));
    phase3b_wait(&mut h, |h| h.app.ws.exit_ready);
    assert!(h.app.ws.exit_failure.is_some());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert_eq!(std::fs::read(h.temp.0.join("data.bin")).unwrap(), [0x33]);
}

#[test]
fn transfer_cancelled_exit_keeps_only_unread_occurrences() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.open("data.bin", &[0x33], false);
    assert!(h.app.ws.overwrite(0, 0xaa, 0));
    h.app.ws.record_failure("older\n".repeat(16).into());
    for _ in 0..16 {
        h.app.ws.unseen_transfer_failure("picker error".into());
    }
    h.app.ws.request_close(Close::Exit);
    for _ in 0..4 {
        h.frame(vec![]);
    }
    let shown = status_texts(&h.frame(vec![]))
        .into_iter()
        .filter(|(s, rect, clip)| s == "picker error" && clip.contains_rect(*rect))
        .count();
    assert!((1..16).contains(&shown));
    h.click("Cancel");
    h.app.ws.request_close(Close::Exit);
    let report = h.app.ws.exit_failure.clone().unwrap();
    assert_eq!(report.get(Lang::En).lines().count(), 16 - shown);
    h.click("Discard");
    assert!(h.app.ws.exit_ready);
    assert_eq!(h.app.ws.exit_failure, Some(report));
    assert_eq!(std::fs::read(h.temp.0.join("data.bin")).unwrap(), [0x33]);
}

#[test]
fn transfer_picker_failure_survives_cancelled_exit_until_shown() {
    let mut h = EditUi::new();
    h.open("target.bin", &[0x33], false);
    assert!(h.app.ws.overwrite(0, 0xaa, 0));
    h.app.ws.record_failure("older message\n".repeat(12).into());
    h.app.import_target = Some(h.app.ws.edit_target().unwrap());
    h.app.picker = Some(Picker {
        join: thread::spawn(|| Some(Err("picker error".into()))),
        ignored: false,
        native: true,
    });
    h.app.ws.begin_picker_exit();
    phase3b_wait(&mut h, |h| h.app.ws.discard_prompt.is_some());
    assert_eq!(h.app.ws.exit_failure.as_ref().map(|m|m.get(Lang::En)), Some("picker error"));
    h.app.ws.answer_discard(false);
    h.app.ws.request_close(Close::Exit);
    assert_eq!(h.app.ws.exit_failure.as_ref().map(|m|m.get(Lang::En)), Some("picker error"));
    for _ in 0..4 {
        h.frame(vec![]);
    }
    assert!(status_readable_line(&h.frame(vec![]), "picker error").is_some());
    h.click("Cancel");
    phase3b_data(&h, &[0xaa]);
    h.app.ws.request_close(Close::Exit);
    assert!(h.app.ws.exit_failure.is_none());
    assert_eq!(std::fs::read(h.temp.0.join("target.bin")).unwrap(), [0x33]);
}

#[test]
fn transfer_exit_covered_error_waits_until_the_window_moves_away() {
    for uncover in [false, true] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 440.);
        h.open("target.bin", &[0; 64], false);
        h.frame(vec![egui::Event::Paste("AA BB CC DD".into())]);
        transfer_ready(&mut h);
        for _ in 0..4 {
            h.frame(vec![]);
        }
        let dialog = |h: &EditUi| {
            h.ctx
                .memory(|m| m.area_rect(Id::unique("transfer-dialog")))
                .unwrap()
        };
        let start = dialog(&h).min + egui::vec2(100., 14.);
        let end = egui::pos2(100., h.screen.y - 46.);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(start)]);
        h.frame(vec![button(start, true)]);
        h.frame(vec![egui::Event::PointerMoved(end)]);
        h.frame(vec![button(end, false)]);
        h.app.ws.unseen_transfer_failure("hidden error".into());
        let out = h.frame(vec![]);
        assert!(dialog(&h).contains(status_readable_line(&out, "hidden error").unwrap()));
        if uncover {
            h.key(Key::Escape, Modifiers::NONE, None);
            h.frame(vec![]);
        }
        h.app.ws.request_close(Close::Exit);
        assert_eq!(
            h.app.ws.exit_failure.as_ref().map(|m|m.get(Lang::En)),
            (!uncover).then_some("hidden error")
        );
    }
}

#[test]
fn transfer_held_field_shortcuts_do_not_cancel_or_repeat() {
    let mut h = EditUi::new();
    h.open("data.bin", &[0; 64], false);
    focus_go_to(&mut h);
    h.key(Key::A, EditUi::ctrl(), None);
    h.app.ws.test_clipboard(Some("3"), false);
    let clipboard = h.app.ws.clipboard_for_test();
    let hold = clipboard.lock().unwrap();
    transfer_field_frame(&mut h, Key::V, &[true]);
    transfer_field_frame(&mut h, Key::V, &[true]);
    drop(hold);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    transfer_field_frame(&mut h, Key::V, &[true]);
    assert!(!h.app.ws.busy());
    assert_eq!(h.app.number.as_ref().unwrap().start, "3");
    transfer_field_frame(&mut h, Key::V, &[false]);
    h.key(Key::V, EditUi::ctrl(), None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    assert_eq!(h.app.number.as_ref().unwrap().start, "33");
    h.key(Key::A, EditUi::ctrl(), None);
    transfer_field_frame(&mut h, Key::C, &[true]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("33"));
    h.app.ws.test_clipboard(Some("external"), false);
    transfer_field_frame(&mut h, Key::C, &[true, false]);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("external"));
}

#[test]
fn transfer_queued_cut_survives_later_copy_and_cut() {
    let mut h = EditUi::new();
    h.open("data.bin", &[0; 64], false);
    focus_go_to(&mut h);
    let clipboard = h.app.ws.clipboard_for_test();
    let hold = clipboard.lock().unwrap();
    for (text, key) in [
        ("12", Key::C),
        ("23", Key::X),
        ("34", Key::C),
        ("45", Key::X),
    ] {
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text(text.into())]);
        h.key(Key::A, EditUi::ctrl(), None);
        transfer_field_frame(&mut h, key, &[true, false]);
        if text == "23" {
            assert_eq!(h.app.number.as_ref().unwrap().start, "");
        }
    }
    assert_eq!(h.app.number.as_ref().unwrap().start, "45");
    assert!(h.app.ws.failure.is_some() && h.app.ws.cut_pending());
    h.app.ws.request_close(Close::Exit);
    h.app.ws.answer_close(Some(false));
    drop(hold);
    phase3b_wait(&mut h, |h| h.app.ws.exit_ready);
    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("23"));
}

#[test]
fn transfer_newer_text_copy_and_cut_supersede_waiting_grid_copy() {
    for key in [Key::C, Key::X] {
        let mut h = EditUi::new();
        h.open("read.bin", &[0xaa, 0xbb], true);
        let (release, _) = h.app.ws.hold_visible_read_for_test(&h.ctx);
        h.key(Key::C, EditUi::ctrl(), None);
        focus_go_to(&mut h);
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("12".into())]);
        h.key(Key::A, EditUi::ctrl(), None);
        transfer_field_frame(&mut h, key, &[true, false]);
        assert_eq!(h.app.ws.cut_pending(), key == Key::X);
        release.send(()).unwrap();
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("12"));
    }
}

#[test]
fn transfer_paste_uses_effective_selection_during_drag() {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: Modifiers::NONE,
    };
    let selection = |h: &EditUi| {
        let id = h.ctx.memory(|m| m.focused()).unwrap();
        let range = egui::TextEdit::load_state(&h.ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        (range.primary.index, range.secondary.index)
    };
    for clicks in [1, 2, 3] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        let scroll = clicks == 1;
        let text = if scroll {
            format!("{}14", "0".repeat(80))
        } else {
            "1234".into()
        };
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text(text.clone())]);
        h.key(Key::End, Modifiers::NONE, None);
        h.time += 1.;
        let (_, r, clip) = status_texts(&h.frame(vec![]))
            .into_iter()
            .rfind(|(s, _, _)| s == &text)
            .unwrap();
        let right = r.right_center() - egui::vec2(1., 0.);
        let start = if scroll {
            right
        } else {
            r.left_center() + egui::vec2(1., 0.)
        };
        for _ in 1..clicks {
            status_click(&mut h, start);
        }
        h.frame(vec![egui::Event::PointerMoved(start), button(start, true)]);
        let end = if scroll {
            egui::pos2(clip.left() - 26., right.y)
        } else {
            right
        };
        let mut events = Vec::new();
        if scroll {
            h.frame(vec![egui::Event::PointerMoved(end)]);
            h.frame(vec![]);
        } else {
            events.push(egui::Event::PointerMoved(r.center()));
        }
        let before = selection(&h);
        h.app.ws.test_clipboard(Some("9"), false);
        events.extend([true, false].map(|pressed| egui::Event::Key {
            key: Key::V,
            physical_key: Some(Key::V),
            pressed,
            repeat: false,
            modifiers: EditUi::ctrl(),
        }));
        if !scroll {
            events.push(egui::Event::PointerMoved(end));
        }
        h.frame(events);
        assert_eq!(selection(&h) != before, scroll);
        h.frame(vec![button(end, false)]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(
            h.app.number.as_ref().unwrap().start,
            if scroll { text.as_str() } else { "9" }
        );
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
}

#[test]
fn transfer_paste_queued_before_the_write_error_is_drawn() {
    for key in [Key::C, Key::X] {
        let mut h = EditUi::new();
        h.open("data.bin", &[0; 64], false);
        focus_go_to(&mut h);
        h.key(Key::A, EditUi::ctrl(), None);
        h.app.ws.test_clipboard(Some("9"), true);
        transfer_field_frame(&mut h, key, &[true, false]);
        phase3b_wait(&mut h, |h| !h.app.ws.field_clipboard_busy());
        assert!(h.app.ws.failure.is_some());
        // The worker failed after routing input. No frame has displayed the error yet.
        h.app.ws.test_clipboard(Some("9"), false);
        transfer_field_frame(&mut h, Key::V, &[true, false]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(
            h.app.number.as_ref().unwrap().start,
            if key == Key::C { "0" } else { "" }
        );
        h.app.ws.test_clipboard(Some("7"), false);
        h.key(Key::A, EditUi::ctrl(), None);
        transfer_field_frame(&mut h, Key::V, &[true, false]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(h.app.number.as_ref().unwrap().start, "7");
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
}

#[test]
fn selection_export_resident_snapshot_identifies_source() {
    // The worker asks about the source (not the output) after a previously
    // valid preview. Both responses must preserve the disk source and page.
    for confirm in [false, true] {
        let mut h = EditUi::new();
        let old = [0x81, 0x12, 0x23];
        h.open("resident.bin", &old, true);
        phase3b_wait(&mut h, |h| !h.tab().external_notice_checking());
        hex_select(&mut h, 2, 1);
        h.key(Key::E, EditUi::ctrl(), None);
        h.app.export.choose(h.temp.0.clone());
        h.app.export.filename("output.bin");
        h.frame(vec![]);
        h.click("Preview");
        phase3b_wait(&mut h, |h| h.app.ws.output.ready.is_some());
        let source = h.temp.0.join("resident.bin");
        let destination = h.temp.0.join("output.bin");
        let new = [0x41, 0x42, 0x43, 0x44];
        std::fs::write(&source, new).unwrap();
        h.click("Confirm export");
        wait_reload_button(&mut h, "Confirm this version");
        let shown = h.frame(vec![]);
        assert!(
            find_text(
                &shown,
                "Source changed. Use the previous read-only snapshot?"
            )
            .is_some()
        );
        assert!(status_texts(&shown)
            .windows(2)
            .any(|w| w[0].0 == "Source file" && w[1].0 == "resident.bin"));
        assert!(find_text(&shown, "Destination file").is_none());
        assert!(!destination.exists());
        h.click(if confirm {
            "Confirm this version"
        } else {
            "Back"
        });
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert_eq!(std::fs::read(&source).unwrap(), new);
        assert_eq!(h.tab().path.as_deref(), Some(source.as_path()));
        assert!(!h.tab().editable());
        phase3b_data(&h, &old);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        if confirm {
            assert_eq!(std::fs::read(destination).unwrap(), [0x12, 0x23]);
        } else {
            assert!(!destination.exists());
        }
    }
}

#[test]
fn transfer_narrow_import_outside_consent_and_cancel() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.app.preferences.applied.interface_size = 18;
    h.app.preferences.applied.data_size = 20;
    let original = [0x11, 0x22, 0x33, 0x44];
    h.open("target.bin", &original, false);
    let input = [0xaa, 0xbb, 0xcc];
    let source = h.temp.0.join("source.bin");
    std::fs::write(&source, input).unwrap();
    for confirm in [false, true] {
        // Two selected Bytes, three input Bytes: precisely one outside.
        hex_select(&mut h, 1, 0);
        assert_eq!(h.tab().position.selection.unwrap().range().len(), 2);
        transfer_picker(&mut h, "source.bin");
        transfer_ready(&mut h);
        let shown = h.frame(vec![]);
        let consent =
            status_readable(&shown, "Confirm outside selection · 1 Byte").expect("visible consent");
        let apply = status_readable(&shown, "Overwrite 3 Bytes").expect("visible apply");
        let cancel = status_readable(&shown, "Cancel").expect("visible cancel");
        let bounds = egui::Rect::from_min_size(Pos2::ZERO, h.screen);
        assert!(
            [consent, apply, cancel]
                .into_iter()
                .all(|p| bounds.contains(p))
        );
        status_click(&mut h, apply);
        phase3b_data(&h, &original);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        status_click(&mut h, consent);
        h.click(if confirm {
            "Overwrite 3 Bytes"
        } else {
            "Cancel"
        });
        phase3b_wait(&mut h, |h| h.app.transfer.is_none() && !h.app.ws.busy());
        assert_eq!(std::fs::read(&source).unwrap(), input);
        assert_eq!(
            std::fs::read(h.temp.0.join("target.bin")).unwrap(),
            original
        );
        if confirm {
            phase3b_data(&h, &[0xaa, 0xbb, 0xcc, 0x44]);
            assert_eq!(h.app.ws.history_summary().undo, 1);
        } else {
            phase3b_data(&h, &original);
            assert_eq!(h.app.ws.history_summary().steps, 0);
        }
    }
}
