fn settings_wait(h: &mut EditUi) {
    let until = std::time::Instant::now() + Duration::from_secs(6);
    while h.app.preferences.busy() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
        std::thread::yield_now();
    }
    h.frame(vec![]);
}
#[test]
fn appearance_preview_apply_cancel_and_new_document_defaults() {
    let mut h = EditUi::new();
    let a = h.open(
        "appearance.bin",
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17],
        false,
    );
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .set_address_unit(AddressUnit::TwoBytes);
    h.click("09");
    let old = h.tab().position.selection;
    h.key(Key::Comma, EditUi::ctrl(), None);
    h.frame(vec![]);
    assert!(h.app.preferences.draft.is_some());
    h.click("Editor");
    h.frame(vec![]);
    assert_eq!(h.app.layout.state.settings_category, 1);
    let out = h.frame(vec![]);
    status_click(&mut h, status_readable(&out, "20").unwrap());
    assert_eq!(h.app.preferences.draft.as_ref().unwrap().data_size, 20);
    h.click("Loose");
    h.click("4 Bytes");
    h.frame(vec![]);
    assert_eq!(h.app.view.data_size, 20);
    assert_eq!(h.app.preferences.applied.unit, AddressUnit::Byte);
    assert_eq!(h.tab().position.unit, AddressUnit::TwoBytes);
    h.click("Apply");
    settings_wait(&mut h);
    assert_eq!(h.app.preferences.applied.unit, AddressUnit::FourBytes);
    let persisted = std::fs::read(h.temp.0.join("preferences/settings.json")).unwrap();
    h.click("12");
    h.frame(vec![]);
    assert_eq!(h.app.view.data_size, 12);
    h.click("Cancel");
    h.frame(vec![]);
    assert_eq!(h.app.view.data_size, 20);
    assert_eq!(h.tab().position.selection, old);
    assert_eq!(h.tab().id, a);
    assert_eq!(
        std::fs::read(h.temp.0.join("preferences/settings.json")).unwrap(),
        persisted
    );
    h.open("new.bin", &[0xaa, 0xbb], false);
    assert_eq!(h.tab().position.unit, AddressUnit::FourBytes);
    h.app.ws.switch(a);
    h.frame(vec![]);
    assert_eq!(h.tab().position.unit, AddressUnit::TwoBytes);
    assert_eq!(h.tab().position.selection, old);
}
#[test]
fn toolbar_hiding_and_comparison_return_preserve_page() {
    let mut h = EditUi::new();
    let a = h.open("toolbar-a.bin", &[0x11, 0x22, 0x33], false);
    let b = h.open("toolbar-b.bin", &[0x11, 0xff, 0x33], false);
    h.app
        .ws
        .accept_pair(
            crate::workspace::Pair {
                ids: [a, b],
                bases: [0, 0],
            },
            &h.ctx,
        )
        .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(6);
    while h.app.ws.busy() || !h.app.ws.compare_valid() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
    }
    h.frame(vec![]);
    let pair = h.app.ws.comparison().unwrap().pair;
    let back = TOOLBAR_TARGETS.with(|t| {
        t.borrow()
            .iter()
            .find(|(n, _, _)| n == "Return to editing")
            .unwrap()
            .1
            .center()
    });
    let prev = TOOLBAR_TARGETS.with(|t| {
        t.borrow()
            .iter()
            .find(|(n, _, _)| n == "Previous difference")
            .unwrap()
            .1
            .center()
    });
    assert_ne!(back, prev);
    status_click(&mut h, back);
    assert!(!h.app.ws.comparison_active());
    assert!(h.app.ws.comparison().is_some());
    h.app.ws.enter_comparison();
    h.frame(vec![]);
    h.click("View");
    h.click("Toolbar");
    h.frame(vec![]);
    assert!(!h.app.layout.state.toolbar);
    assert!(TOOLBAR_TARGETS.with(|t| t.borrow().is_empty()));
    h.click("Compare");
    h.click("Return to editing");
    h.frame(vec![]);
    assert!(!h.app.ws.comparison_active());
    assert_eq!(h.app.ws.comparison().unwrap().pair, pair);
    h.click("View");
    h.click("Toolbar");
    h.frame(vec![]);
    assert!(h.app.layout.state.toolbar);
}
#[test]
fn icon_save_disabled_and_undo_first_cancels_draft() {
    let mut h = EditUi::new();
    h.frame(vec![]);
    let pos = TOOLBAR_TARGETS.with(|t| {
        t.borrow()
            .iter()
            .find(|(n, _, _)| n == "Save")
            .unwrap()
            .1
            .center()
    });
    h.frame(vec![egui::Event::PointerMoved(pos)]);
    let mut hint = false;
    for _ in 0..35 {
        let output = h.frame(vec![]);
        hint |= status_texts(&output).iter().any(|(text, rect, clip)| {
            text.contains("Save")
                && text.contains("Ctrl+S")
                && text.contains("No document can be saved")
                && clip.contains_rect(*rect)
        });
    }
    assert!(hint);
    status_click(&mut h, pos);
    assert!(h.app.ws.tabs.is_empty());
    assert!(!h.app.ws.busy());
    h.open("undo-icon.bin", &[0, 1], false);
    h.click("00");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    h.click("01");
    h.typing(Key::B, "b");
    let history = h.app.ws.history_summary();
    h.click("Undo");
    h.frame(vec![]);
    assert!(h.app.grid.draft.is_none());
    assert_eq!(h.tab().cell(0), Cell::Data(0xaa));
    assert_eq!(h.app.ws.history_summary(), history);
    h.click("Undo");
    h.frame(vec![]);
    assert_eq!(h.tab().cell(0), Cell::Data(0));
}

#[test]
fn comparison_preferences_apply_only_to_new_pairs() {
    let mut h = EditUi::new();
    let a = h.open("first-A.bin", &[1, 2, 3], false);
    let b = h.open("first-B.bin", &[1, 4, 3], false);
    let c = h.open("next-C.bin", &[1, 5, 3], false);
    let pair = crate::workspace::Pair {
        ids: [a, b],
        bases: [0, 0],
    };
    h.app.ws.accept_pair(pair, &h.ctx).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(6);
    while h.app.ws.busy() || !h.app.ws.compare_valid() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
    }
    h.app.ws.comparison.as_mut().unwrap().view.unit = AddressUnit::TwoBytes;
    h.click("View");
    hover_language(&mut h);
    h.click("Comparison");
    h.frame(vec![]);
    h.click("Stacked");
    let output = h.frame(vec![]);
    let checkbox = status_texts(&output)
        .into_iter()
        .filter(|(label, rect, clip)| label == "Difference list" && clip.contains_rect(*rect))
        .map(|(_, rect, _)| rect.center())
        .find(|pos| {
            h.ctx
                .layer_id_at(*pos)
                .is_some_and(|layer| layer.id == Id::unique("editor-preferences"))
        })
        .expect("Visible difference-list preference");
    status_click(&mut h, checkbox);
    h.click("Editor");
    h.frame(vec![]);
    h.click("4 Bytes");
    h.click("OK");
    settings_wait(&mut h);
    assert!(h.app.preferences.applied.stacked);
    assert!(!h.app.preferences.applied.list);
    let old = h.app.ws.comparison().unwrap();
    assert!(!old.view.stacked);
    assert!(old.list_open);
    assert_eq!(old.view.unit, AddressUnit::TwoBytes);
    let reversed = crate::workspace::Pair {
        ids: [b, a],
        bases: [0, 0],
    };
    h.app.ws.accept_pair(reversed, &h.ctx).unwrap();
    let old = h.app.ws.comparison().unwrap();
    assert!(!old.view.stacked && old.list_open);
    assert_eq!(old.view.unit, AddressUnit::TwoBytes);
    while h.app.ws.busy() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
    }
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
    let new = h.app.ws.comparison().unwrap();
    assert!(new.view.stacked && !new.list_open);
    assert_eq!(new.view.unit, AddressUnit::FourBytes);
}
fn settings_click(h: &mut EditUi, label: &str) {
    let settings = Id::unique("editor-preferences");
    for _ in 0..25 {
        let out = h.frame(vec![]);
        if let Some(pos) = status_texts(&out)
            .into_iter()
            .filter(|(name, r, clip)| name == label && clip.contains_rect(*r))
            .map(|(_, r, _)| r.center())
            .find(|p| {
                h.ctx
                    .layer_id_at(*p)
                    .is_some_and(|layer| layer.id == settings)
            })
        {
            status_click(h, pos);
            return;
        }
        let body = h
            .ctx
            .memory(|m| m.area_rect(settings))
            .expect("settings area");
        let pos = egui::pos2(body.center().x + 80., body.top() + 120.);
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -55.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    let out = h.frame(vec![]);
    panic!(
        "settings control {label} not visible; {:?}",
        status_texts(&out)
    );
}
#[test]
fn settings_narrow_preview_validity_reset_and_cancel() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.key(Key::Comma, EditUi::ctrl(), None);
    h.frame(vec![]);
    settings_click(&mut h, "18");
    h.frame(vec![]);
    assert_eq!(h.app.preferences.preview().interface_size, 18);
    h.app.preferences.open().data_size = 19;
    h.frame(vec![]);
    h.click("Apply");
    h.frame(vec![]);
    assert!(!h.app.preferences.busy());
    assert_eq!(h.app.preferences.applied.interface_size, 14);
    h.click("Editor");
    h.frame(vec![]);
    h.click("Reset page");
    h.frame(vec![]);
    assert_eq!(h.app.preferences.preview().data_size, 14);
    assert_eq!(h.app.preferences.preview().interface_size, 18);
    h.click("Reset all");
    h.frame(vec![]);
    assert!(h.app.preferences.reset_confirm);
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(h.app.preferences.draft.is_some() && !h.app.preferences.reset_confirm);
    assert_eq!(h.app.preferences.preview().interface_size, 18);
    h.click("Cancel");
    h.frame(vec![]);
    assert!(h.app.preferences.draft.is_none());
    assert_eq!(h.app.preferences.applied.interface_size, 14);
    assert!(!h.temp.0.join("preferences/settings.json").exists());
}

#[test]
fn preferences_overlay_distinct_error_survives_until_uncovered() {
    let mut h = EditUi::new();
    h.open("status.bin", &[1, 2, 3], false);
    let error = msg!("相同錯誤", "Repeated diagnostic");
    h.app.ws.unseen_transfer_failure(error.clone());
    h.frame(vec![]);
    // First diagnostic was actually visible, then clear it from status.
    h.click("Dismiss message");
    h.frame(vec![]);
    h.key(Key::Comma, EditUi::ctrl(), None);
    h.frame(vec![]);
    let out = h.frame(vec![]);
    let start = find_text(&out, "Settings").unwrap();
    let dest = start + egui::vec2(0., 200.);
    h.frame(vec![
        egui::Event::PointerMoved(start),
        egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        },
    ]);
    h.frame(vec![egui::Event::PointerMoved(dest)]);
    h.frame(vec![egui::Event::PointerButton {
        pos: dest,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    h.app.ws.unseen_transfer_failure(error);
    // Inject preference preview only; the second occurrence must not be discarded.
    h.app.preferences.open().language = Preference::Fixed(Lang::Zh);
    h.app.preferences.open().interface_size = 16;
    h.frame(vec![]);
    assert_eq!(h.app.ws.failure.as_ref().unwrap().get(Lang::Zh), "相同錯誤");
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(h.app.preferences.draft.is_none());
    let out = h.frame(vec![]);
    assert_eq!(
        status_texts(&out)
            .iter()
            .filter(|(text, rect, clip)| text == "Repeated diagnostic" && clip.contains_rect(*rect))
            .count(),
        1
    );
    h.click("Dismiss message");
    assert!(h.app.ws.failure.is_none());
    h.app.ws.request_close(Close::Exit);
    h.frame(vec![]);
    assert!(h.app.ws.exit_failure.is_none());
}

#[test]
fn data_grid_reflow_keeps_actual_byte_identity() {
    let mut h = EditUi::new();
    h.open("grid-pref.bin", &(0..18).collect::<Vec<u8>>(), false);
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .set_address_unit(AddressUnit::FourBytes);
    h.click("0F");
    h.key(Key::ArrowRight, Modifiers::SHIFT, None);
    h.key(Key::ArrowRight, Modifiers::SHIFT, None);
    let wanted = ByteRange::new(15, 18).unwrap();
    assert_eq!(h.tab().position.selection.unwrap().range(), wanted);
    for (screen, size, spacing) in [
        (egui::vec2(1060., 640.), 12, 0),
        (egui::vec2(680., 440.), 20, 2),
        (egui::vec2(1440., 900.), 16, 1),
    ] {
        h.screen = screen;
        // Controlled preference values drive the same render path as a successful apply.
        h.app.preferences.applied.data_size = size;
        h.app.preferences.applied.spacing = spacing;
        for _ in 0..3 {
            h.frame(vec![]);
        }
        assert_eq!(h.tab().position.selection.unwrap().range(), wanted);
        assert_eq!(h.tab().position.unit, AddressUnit::FourBytes);
        let out = h.frame(vec![]);
        let pos = status_texts(&out)
            .into_iter()
            .find_map(|(text, rect, clip)| {
                (text == "11" && clip.contains_rect(rect)).then_some(rect.center())
            });
        if let Some(pos) = pos {
            status_click(&mut h, pos);
            assert_eq!(h.tab().position.selection.unwrap().cursor, 17);
            h.key(Key::ArrowLeft, Modifiers::SHIFT, None);
            h.key(Key::ArrowLeft, Modifiers::SHIFT, None);
            assert_eq!(h.tab().position.selection.unwrap().range(), wanted);
        }
    }
    for _ in 0..12 {
        h.frame(vec![]);
    }
    h.click("11");
    assert_eq!(
        h.tab().position.selection.unwrap().range(),
        ByteRange::new(17, 18).unwrap()
    );
    assert!(h.tab().hex_input);
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    assert_eq!(h.tab().cell(17), Cell::Data(0xaa));
    h.key(Key::Z, EditUi::ctrl(), None);
    assert_eq!(h.tab().cell(17), Cell::Data(17));
    assert_eq!(
        std::fs::read(h.temp.0.join("grid-pref.bin")).unwrap(),
        (0..18).collect::<Vec<u8>>()
    );
}

fn toolbar_point(h: &mut EditUi, label: &str) -> Pos2 {
    let out = h.frame(vec![]);
    find_text(&out, label).unwrap_or_else(|| panic!("missing {label}"))
}
fn toolbar_pointer(h: &mut EditUi, p: Pos2, pressed: bool) {
    h.frame(vec![
        egui::Event::PointerMoved(p),
        egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]);
}

#[test]
fn toolbar_document_actions_reject_stale_press_scope() {
    let mut h = EditUi::new();
    let a = h.open("gesture-a.bin", &[0x10, 0x11], false);
    h.click("10");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    let b = h.open("gesture-b.bin", &[0x20, 0x21], false);
    h.click("20");
    h.typing(Key::B, "b");
    h.typing(Key::B, "b");
    // Both have Undo history and a selection; an action accidentally
    // delivered to B would be effective, not merely disabled.
    for label in ["Undo", "Find HEX", "Go to", "Repeat write", "Insert", "Overwrite", "1 Byte"] {
        h.app.ws.switch(a);
        if label=="Overwrite" {
            h.app.ws.switch(b);
            h.app.ws.toggle_mode();
            h.app.ws.switch(a);
        }
        let pos = toolbar_point(&mut h, label);
        toolbar_pointer(&mut h, pos, true);
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, b, "{label}: actual keyboard tab switch");
        toolbar_pointer(&mut h, pos, false);
        h.frame(vec![]);
        assert_eq!(h.tab().cell(0), Cell::Data(0xbb), "{label}");
        assert!(!h.app.search.open, "{label}");
        assert!(h.app.number.is_none(), "{label}");
        assert!(h.app.pattern_dialog.is_none(), "{label}");
        if label=="Overwrite" {
            assert_eq!(h.tab().mode,EditMode::Insert);
            h.app.ws.toggle_mode();
        }
        assert_eq!(h.tab().mode, EditMode::Overwrite, "{label}");
        assert_eq!(h.tab().position.unit, AddressUnit::Byte, "{label}");
        assert!(!egui::Popup::is_any_open(&h.ctx), "{label}");
    }
    // A → B → A still invalidates the initial press.
    h.app.ws.switch(a);
    let pos = toolbar_point(&mut h, "Undo");
    toolbar_pointer(&mut h, pos, true);
    h.key(Key::Tab, EditUi::ctrl(), None);
    h.key(Key::Tab, EditUi::ctrl(), None);
    assert_eq!(h.tab().id, a);
    toolbar_pointer(&mut h, pos, false);
    assert_eq!(h.tab().cell(0), Cell::Data(0xaa));
    h.click("Undo");
    assert_eq!(h.tab().cell(0), Cell::Data(0x10));
    h.app.ws.switch(b);
    h.frame(vec![]);
    h.click("Undo");
    assert_eq!(h.tab().cell(0), Cell::Data(0x20));
    h.app.ws.switch(a);
    let pos = toolbar_point(&mut h, "Redo");
    toolbar_pointer(&mut h, pos, true);
    h.key(Key::Tab, EditUi::ctrl(), None);
    toolbar_pointer(&mut h, pos, false);
    assert_eq!(h.tab().cell(0), Cell::Data(0x20));
    h.click("Redo");
    assert_eq!(h.tab().cell(0), Cell::Data(0xbb));
    h.click("Find HEX");
    assert!(h.app.search.open);
}

fn toolbar_hover_hint(h: &mut EditUi, label: &str, expected: &[&str]) {
    let p = toolbar_point(h, label);
    h.frame(vec![egui::Event::PointerMoved(p)]);
    let mut seen = false;
    for _ in 0..40 {
        let output = h.frame(vec![]);
        seen |= status_texts(&output).iter().any(|(text, rect, clip)| {
            expected.iter().all(|part| text.contains(part)) && clip.expand(0.5).contains_rect(*rect)
        });
    }
    assert!(seen, "{label}: {expected:?}");
}
#[test]
fn toolbar_history_hints_keep_enabled_details_and_draft_intent() {
    let mut h = EditUi::new();
    h.open("history-hints.bin", &[0x10, 0x11], false);
    h.click("10");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    toolbar_hover_hint(&mut h, "Undo", &["Ctrl+Z", "0x0–0x0", "Undo 1 · Redo 0"]);
    h.click("11");
    h.typing(Key::B, "b");
    // Hover alone keeps the half-byte draft active.
    toolbar_hover_hint(&mut h, "Undo", &["Ctrl+Z", "Cancel incomplete HEX byte", "Undo 1 · Redo 0"]);
    h.click("Undo");
    assert_eq!(h.tab().cell(0), Cell::Data(0xaa));
    h.click("Undo");
    assert_eq!(h.tab().cell(0), Cell::Data(0x10));
    toolbar_hover_hint(&mut h, "Redo", &["Ctrl+Y", "0x0–0x0", "Undo 0 · Redo 1"]);
    h.click("Redo");
    assert_eq!(h.tab().cell(0), Cell::Data(0xaa));
}

fn settings_close_frame(h: &mut EditUi) {
    h.time += 0.04;
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
        time: Some(h.time),
        ..Default::default()
    };
    raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().events.push(egui::ViewportEvent::Close);
    let mut out = h.ctx.run_ui(raw, |ui| h.app.frame(ui));
    out.textures_delta.clear();
}
fn settings_wait_uncollected(h: &EditUi) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !h.app.preferences.result_ready() {
        assert!(h.app.preferences.busy());
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn settings_failed_save_collection_and_close_keep_draft_until_explicit_resolution() {
    let mut h = EditUi::new();
    h.open("close-dirty.bin", &[0x10, 0x11], false);
    h.click("10");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    let root = h.temp.0.join("preferences");
    std::fs::write(&root, b"block settings directory").unwrap();
    h.key(Key::Comma, EditUi::ctrl(), None);
    h.frame(vec![]);
    settings_click(&mut h, "18");
    h.click("Apply");
    settings_wait_uncollected(&h);
    settings_close_frame(&mut h);
    assert!(h.app.preferences.draft.is_some());
    assert!(h.app.preferences.error.is_some());
    assert_eq!(h.app.preferences.preview().interface_size, 18);
    assert_eq!(h.app.preferences.applied.interface_size, 14);
    assert!(!h.app.settings_close_requested && !h.app.ws.exit_ready);
    assert!(h.app.ws.discard_prompt.is_none());
    settings_close_frame(&mut h);
    assert!(h.app.preferences.draft.is_some() && !h.app.preferences.busy());
    assert_eq!(std::fs::read(&root).unwrap(), b"block settings directory");
    // Explicit retry, then same-frame close after successful publication:
    // the unsaved document still needs its own ordinary confirmation.
    std::fs::remove_file(&root).unwrap();
    h.click("Apply");
    settings_wait_uncollected(&h);
    settings_close_frame(&mut h);
    assert!(h.app.preferences.draft.is_none());
    assert_eq!(h.app.preferences.applied.interface_size, 18);
    assert!(h.app.preferences.error.is_none());
    assert!(h.app.ws.discard_prompt.is_some());
    assert!(!h.app.ws.exit_ready);
    assert_eq!(h.tab().cell(0), Cell::Data(0xaa));
    assert_eq!(std::fs::read(h.temp.0.join("close-dirty.bin")).unwrap(), [0x10, 0x11]);
}

#[test]
fn settings_close_waits_for_pending_success_and_stops_on_uncertain_result() {
    for unknown in [false, true] {
        let mut h = EditUi::new();
        h.key(Key::Comma, EditUi::ctrl(), None);
        h.frame(vec![]);
        settings_click(&mut h, "18");
        h.click("OK");
        let release = h.app.preferences.hold_result(unknown);
        settings_close_frame(&mut h);
        assert!(h.app.settings_close_requested);
        assert!(h.app.preferences.busy() && h.app.preferences.draft.is_some());
        settings_close_frame(&mut h);
        assert!(h.app.settings_close_requested);
        release.send(()).unwrap();
        settings_wait(&mut h);
        if unknown {
            assert!(h.app.preferences.uncertain && h.app.preferences.error.is_some());
            assert!(h.app.preferences.draft.is_some() && !h.app.settings_close_requested);
            settings_close_frame(&mut h);
            assert!(!h.app.ws.exit_ready && !h.app.preferences.busy());
            assert_eq!(h.app.preferences.applied.interface_size, 14);
        } else {
            assert!(h.app.preferences.draft.is_none());
            assert_eq!(h.app.preferences.applied.interface_size, 18);
            assert!(h.app.ws.exit_ready);
        }
    }
}

#[test]
fn settings_close_after_published_sync_failure_requires_explicit_retry() {
    let mut h = EditUi::new();
    h.key(Key::Comma, EditUi::ctrl(), None);
    h.frame(vec![]);
    settings_click(&mut h, "16");
    h.click("Apply");
    settings_wait(&mut h);
    let main = h.temp.0.join("preferences/settings.json");
    let backup = h.temp.0.join("preferences/settings.json.bak");
    let a = std::fs::read(&main).unwrap();
    settings_click(&mut h, "18");
    h.app.preferences.fail_directory_sync(true);
    h.click("Apply");
    settings_wait_uncollected(&h);
    settings_close_frame(&mut h);
    assert!(h.app.preferences.sync_pending);
    assert_eq!(h.app.preferences.applied.interface_size, 18);
    assert!(h.app.preferences.draft.is_some() && !h.app.settings_close_requested);
    let b = std::fs::read(&main).unwrap();
    assert_ne!(a, b);
    assert_eq!(std::fs::read(&backup).unwrap(), a);
    settings_close_frame(&mut h);
    assert!(h.app.preferences.draft.is_some() && !h.app.preferences.busy());
    h.app.preferences.fail_directory_sync(false);
    h.click("Apply");
    settings_wait_uncollected(&h);
    settings_close_frame(&mut h);
    assert!(h.app.preferences.draft.is_none() && !h.app.preferences.sync_pending);
    assert_eq!(std::fs::read(&main).unwrap(), b);
    assert_eq!(std::fs::read(&backup).unwrap(), a);
    assert!(h.app.ws.exit_ready);
}

#[test]
fn settings_close_unsent_and_explicit_failure_resolution_do_not_retry() {
    for choice in [None, Some("Cancel"), Some("Use for this session")] {
        let mut h = EditUi::new();
        h.key(Key::Comma, EditUi::ctrl(), None);
        h.frame(vec![]);
        settings_click(&mut h, "18");
        let root = h.temp.0.join("preferences");
        if let Some(choice) = choice {
            std::fs::write(&root, b"block settings directory").unwrap();
            h.click("Apply");
            let release = h.app.preferences.hold_result(false);
            settings_close_frame(&mut h);
            assert!(h.app.settings_close_requested && h.app.preferences.busy());
            release.send(()).unwrap();
            settings_wait(&mut h);
            assert!(h.app.preferences.apply_failed);
            assert!(!h.app.settings_close_requested && h.app.preferences.draft.is_some());
            h.click(choice);
            h.frame(vec![]);
            assert_eq!(std::fs::read(&root).unwrap(), b"block settings directory");
        }
        settings_close_frame(&mut h);
        assert!(h.app.preferences.draft.is_none());
        assert!(h.app.ws.exit_ready);
        assert!(!h.app.preferences.busy());
        assert_eq!(
            h.app.preferences.applied.interface_size,
            if choice == Some("Use for this session") { 18 } else { 14 }
        );
        if choice.is_none() {
            assert!(!root.exists());
        }
    }
}

#[test]
fn comparison_large_preferences_preserve_two_clickable_panes_and_list() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    let a = h.open("compact-a.bin", &(0..40).map(|i| match i { 2 => 0x02, 6 => 0x51, _ => 0x41 }).collect::<Vec<_>>(), false);
    let b = h.open("compact-b.bin", &(0..40).map(|i| match i { 2 => 0xbb, 6 => 0x52, _ if i % 2 == 0 => 0x42, _ => 0x41 }).collect::<Vec<_>>(), false);
    h.app.ws.accept_pair(crate::workspace::Pair { ids: [a, b], bases: [0, 0] }, &h.ctx).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(8);
    while h.app.ws.busy() || !h.app.ws.compare_valid() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
    }
    h.app.preferences.applied.language = Preference::Fixed(Lang::Zh);
    h.app.preferences.applied.theme = ThemePreference::Light;
    h.app.preferences.applied.interface_size = 18;
    h.app.preferences.applied.data_size = 20;
    h.app.preferences.applied.spacing = 2;
    h.app.preferences.applied.grid.lines = false;
    for (width, height, stacked, list, toolbar) in [
        (680., 440., true, false, true),
        (680., 440., true, false, false),
        (680., 440., true, true, true),
        (680., 440., false, true, true),
        (680., 440., false, true, false),
        (1180., 812., true, true, true),
        (680., 440., true, true, true),
        (1060., 640., false, false, true),
    ] {
        h.screen = egui::vec2(width, height);
        h.app.layout.state.toolbar = toolbar;
        let previous_list_size = h.app.layout.state.list;
        let c = h.app.ws.comparison.as_mut().unwrap();
        c.view.stacked = stacked;
        c.view.unit = AddressUnit::FourBytes;
        c.list_open = list;
        c.view.horizontal = 0.;
        c.view.position_at(0);
        for _ in 0..3 { h.frame(vec![]); }
        let out = h.frame(vec![]);
        let screen = egui::Rect::from_min_size(Pos2::ZERO, h.screen);
        let visible = |needle: &str| status_texts(&out).into_iter()
            .filter(|(text, rect, clip)| text == needle && clip.intersect(screen).expand(0.1).contains_rect(*rect))
            .map(|(_, rect, _)| rect)
            .collect::<Vec<_>>();
        let addresses = visible("0x00000000");
        let aa = visible("41");
        let bb = visible("42");
        eprintln!("size={width}x{height} stacked={stacked} list={list} toolbar={toolbar} rows={} first A={:?} first B={:?}", h.app.ws.comparison().unwrap().view.visible_rows, aa.first(), bb.first());
        assert!(h.app.ws.comparison().unwrap().view.visible_rows >= 1);
        assert!(addresses.len() >= 2, "both visible address rows required");
        assert!(!aa.is_empty() && !bb.is_empty(), "both visible data rows required");
        for (side, rect) in [(0, aa[0]), (1, bb[0])] {
            status_click(&mut h, rect.center());
            let v = &h.app.ws.comparison().unwrap().view;
            assert_eq!(v.side, side, "actual click lands in the intended pane");
            assert_eq!(v.cursor, Some(0), "actual click lands on first byte");
        }
        if width == 680. && stacked && !list && !toolbar {
            for (side, byte) in [(0, "02"), (1, "BB")] {
                let cell = visible(byte);
                assert!(!cell.is_empty(), "offset 2 must be visible");
                status_click(&mut h, cell[0].center());
                let v = &h.app.ws.comparison().unwrap().view;
                assert_eq!((v.side, v.cursor), (side, Some(2)));
            }
        }
        if list {
            let r = visible("1   0x0 – 0x0   1 B");
            if width == 680. {
                assert_eq!(h.app.layout.state.list, previous_list_size, "temporary side list does not save a new bottom height");
            }
            assert!(!r.is_empty(), "first difference item is fully visible");
            status_click(&mut h, r[0].center());
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(0));
        }
    }

    h.screen = egui::vec2(680., 440.);
    h.app.layout.state.toolbar = true;
    let c = h.app.ws.comparison.as_mut().unwrap();
    c.view.stacked = true;
    c.view.unit = AddressUnit::FourBytes;
    c.list_open = true;
    c.view.position_at(0);
    c.view.horizontal = 0.;
    for _ in 0..3 { h.frame(vec![]); }
    let out = h.frame(vec![]);
    let first_hex = status_readable(&out, "41").unwrap();
    let top_before = h.app.ws.comparison().unwrap().view.top;
    for _ in 0..4 {
        h.frame(vec![
            egui::Event::PointerMoved(first_hex),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-900., 0.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    assert!(h.app.ws.comparison().unwrap().view.horizontal > 0.);
    let out = h.frame(vec![]);
    let ascii_a = status_texts(&out).into_iter().find(|(label, r, clip)|
        label == "Q" && (r.center().y - first_hex.y).abs() < 2. && clip.contains_rect(*r))
        .expect("unique ASCII Q accessible in the horizontally scrolled compact pane").1.center();
    status_click(&mut h, ascii_a);
    let v = &h.app.ws.comparison().unwrap().view;
    assert_eq!((v.side, v.cursor, v.top), (0, Some(6), top_before));
    for _ in 0..4 {
        h.frame(vec![
            egui::Event::PointerMoved(first_hex),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-900., 0.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    let out = h.frame(vec![]);
    let ascii_b = status_texts(&out).into_iter().find(|(label, r, clip)|
        label == "R" && r.center().y > first_hex.y + 40. && clip.contains_rect(*r))
        .expect("unique ASCII R accessible in the second pane").1.center();
    status_click(&mut h, ascii_b);
    let v = &h.app.ws.comparison().unwrap().view;
    assert_eq!((v.side, v.cursor), (1, Some(6)));
    let out = h.frame(vec![]);
    let list_point = status_readable(&out, "1   0x0 – 0x0   1 B").unwrap();
    let top_before = h.app.ws.comparison().unwrap().view.top;
    let mut tail = None;
    for _ in 0..20 {
        let out = h.frame(vec![
            egui::Event::PointerMoved(list_point),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -120.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
        tail = status_readable(&out, "20   0x26 – 0x26   1 B");
        if tail.is_some() { break; }
    }
    assert_eq!(h.app.ws.comparison().unwrap().view.top, top_before, "list scrolling does not scroll data");
    status_click(&mut h, tail.expect("last list row is reachable and selectable at the maximum accepted fonts"));
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(0x26));
    // Representative independent font sizes, spacing, and both languages
    // keep an actual row rather than merely reporting a nonzero count.
    for (interface, data, spacing, unit, ascii, lang) in [
        (18, 14, 2, AddressUnit::FourBytes, true, Lang::En),
        (12, 20, 2, AddressUnit::TwoBytes, true, Lang::En),
        (16, 16, 0, AddressUnit::Byte, true, Lang::Zh),
        (18, 20, 2, AddressUnit::Byte, false, Lang::Zh),
    ] {
        h.app.preferences.applied.interface_size = interface;
        h.app.preferences.applied.data_size = data;
        h.app.preferences.applied.spacing = spacing;
        h.app.preferences.applied.grid.ascii = ascii;
        h.app.preferences.applied.language = Preference::Fixed(lang);
        let c = h.app.ws.comparison.as_mut().unwrap();
        c.view.unit = unit;
        c.view.position_at(0);
        c.view.horizontal = 0.;
        for _ in 0..3 { h.frame(vec![]); }
        let out = h.frame(vec![]);
        let addresses = status_texts(&out).into_iter().filter(|(label, rect, clip)|
            label == "0x00000000" && clip.contains_rect(*rect)).count();
        assert!(addresses >= 2, "interface {interface} data {data} spacing {spacing} unit {unit:?} ascii {ascii}");
        assert!(h.app.ws.comparison().unwrap().view.visible_rows > 0);
        assert_eq!((h.app.shown_preferences.interface_size, h.app.view.data_size, h.app.view.spacing), (interface,data,spacing));
        eprintln!("independent font sizes {interface}/{data}; spacing={spacing} unit={unit:?} ASCII={ascii} {lang:?}: both rows");
    }
}

#[test]
fn tall_view_menu_is_scrollable_at_large_interface_size() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(680., 440.);
    h.open("menu.bin", &[0x10; 1024], false);
    h.app.preferences.applied.language = Preference::Fixed(Lang::Zh);
    h.app.preferences.applied.theme = ThemePreference::Light;
    h.app.preferences.applied.interface_size = 18;
    h.frame(vec![]);h.frame(vec![]);h.click("檢視");
    let out=h.frame(vec![]);let pos=status_readable(&out,"重設視窗配置").unwrap();
    let data_top=h.tab().position.top;
    for _ in 0..4 {h.frame(vec![egui::Event::PointerMoved(pos),egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,-80.),phase:egui::TouchPhase::Move,source:egui::MouseWheelSource::Unknown,modifiers:Modifiers::NONE}]);}
    assert_eq!(h.tab().position.top,data_top,"menu wheel must not scroll the underlying document");
    for _ in 0..4 {h.frame(vec![egui::Event::PointerMoved(pos),egui::Event::MouseWheel {unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,80.),phase:egui::TouchPhase::Move,source:egui::MouseWheelSource::Unknown,modifiers:Modifiers::NONE}]);}
    hover_language(&mut h);click_appearance(&mut h);
    h.click("深色");h.frame(vec![]);
    assert_eq!(h.app.preferences.preview().theme,ThemePreference::Dark);assert!(h.app.preferences.draft.is_some());
    h.key(Key::Escape,Modifiers::NONE,None);h.frame(vec![]);
    h.app.layout.state.toolbar=false;h.frame(vec![]);
    h.click("檢視");hover_language(&mut h);click_appearance(&mut h);
    h.click("English");h.frame(vec![]);
    assert_eq!(h.app.preferences.preview().language,Preference::Fixed(Lang::En));assert!(h.app.preferences.draft.is_some());
}

fn click_visible_in_popup(h: &mut EditUi, label: &str) {
    let out = h.frame(vec![]);
    let p = status_texts(&out).into_iter().rev().filter(|(name, rect, clip)| {
        name == label && clip.contains_rect(*rect)
    }).map(|(_, r, _)| r.center()).find(|p|
        h.ctx.layer_id_at(*p).is_some_and(|layer| layer.order > egui::Order::Background))
        .unwrap_or_else(|| panic!("visible popup item {label}"));
    status_click(h, p);
}
fn toggle_inspector(h: &mut EditUi) {
    h.click("檢視");
    click_visible_in_popup(h, "資料檢視器");
    h.frame(vec![]);
}
fn toggle_differences(h: &mut EditUi) {
    h.click("比較");
    click_visible_in_popup(h, "差異清單");
    h.frame(vec![]);
}
fn check_comparison_rows_and_offset(h: &mut EditUi) {
    h.app.ws.comparison.as_mut().unwrap().view.horizontal = 0.;
    h.app.ws.comparison.as_mut().unwrap().view.position_at(0);
    for _ in 0..3 { h.frame(vec![]); }
    let out = h.frame(vec![]);
    let plan = h.app.comparison_ui.dock_plan.unwrap();
    let addresses = status_texts(&out).into_iter().filter(|(text, rect, clip)|
        text == "0x00000000" && clip.intersect(plan.grid).contains_rect(*rect)).collect::<Vec<_>>();
    assert!(addresses.len() >= 2 && h.app.ws.comparison().unwrap().view.visible_rows >= 1,
        "visible row on both sides: {plan:?}");
    for (side, byte) in [(0, "02"), (1, "BB")] {
        let out = h.frame(vec![]);
        let target = status_texts(&out).into_iter().find(|(label, rect, clip)|
            label == byte && clip.intersect(plan.grid).contains_rect(*rect));
        // When two side panels use width, the first complete byte remains
        // visible. Horizontal reveal must expose offset two without changing side.
        let point = if let Some((_, rect, _)) = target { rect.center() } else {
            let c = h.app.ws.comparison.as_mut().unwrap();
            c.view.position_at(2);
            let out = h.frame(vec![]);
            status_texts(&out).into_iter().find(|(label, rect, clip)|
                label == byte && clip.intersect(plan.grid).contains_rect(*rect))
                .unwrap_or_else(|| panic!("offset 2 not reachable: {side} {plan:?}")).1.center()
        };
        status_click(h, point);
        let view = &h.app.ws.comparison().unwrap().view;
        assert_eq!((view.side, view.cursor), (side, Some(2)));
        assert_eq!(view.effective_selection().unwrap().range().len(), 1);
    }
    eprintln!("both rows and offset 2: stacked={}, inspector={}, list={}, plan {plan:?}", h.app.ws.comparison().unwrap().view.stacked, h.app.inspecting, h.app.ws.comparison().unwrap().list_open);
}
fn comparison_fixture(h: &mut EditUi) -> [DocumentId; 2] {
    let a = h.open("layout-A.bin", &(0u8..18).collect::<Vec<_>>(), false);
    let mut data = (0u8..18).collect::<Vec<_>>();
    data[2] = 0xbb;
    data[4] = 0xff;
    let b = h.open("layout-B.bin", &data, false);
    h.app.ws.accept_pair(crate::workspace::Pair { ids: [a,b], bases: [0,0] }, &h.ctx).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(8);
    while h.app.ws.busy() || !h.app.ws.compare_valid() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
    }
    [a,b]
}
fn largest_comparison_preferences(h: &mut EditUi) {
    h.app.preferences.applied.language = Preference::Fixed(Lang::Zh);
    h.app.preferences.applied.theme = ThemePreference::Light;
    h.app.preferences.applied.interface_size = 18;
    h.app.preferences.applied.data_size = 20;
    h.app.preferences.applied.spacing = 2;
    h.app.preferences.applied.grid.lines = false;
    h.app.ws.comparison.as_mut().unwrap().view.unit = AddressUnit::FourBytes;
    h.screen = egui::vec2(680., 440.);
    h.frame(vec![]);
}
fn scroll_aux_to(h: &mut EditUi, rect: egui::Rect, label: &str) -> Pos2 {
    let before = (h.app.ws.comparison().unwrap().view.top, h.app.ws.comparison().unwrap().view.cursor);
    for _ in 0..20 {
        let out = h.frame(vec![]);
        if let Some(pos) = status_texts(&out).into_iter().find_map(|(text, r, clip)|
            (text == label && clip.intersect(rect).contains_rect(r)).then_some(r.center())) {
            assert_eq!((h.app.ws.comparison().unwrap().view.top, h.app.ws.comparison().unwrap().view.cursor), before);
            return pos;
        }
        h.frame(vec![egui::Event::PointerMoved(rect.center()),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -70.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            }]);
    }
    panic!("auxiliary item {label} not fully visible within {rect:?}");
}

#[test]
fn comparison_combined_panels_prioritize_actual_grid_and_keep_requested_switches() {
    use super::compare_layout::Aux;
    let mut h = EditUi::new();
    let ids = comparison_fixture(&mut h);
    largest_comparison_preferences(&mut h);
    h.app.ws.comparison.as_mut().unwrap().list_open = false;
    h.app.layout.state.inspector_width = 280.;
    h.app.layout.state.list = Some(60.);
    for stacked in [true, false] {
        h.app.ws.comparison.as_mut().unwrap().view.stacked = stacked;
        assert!(!h.app.inspecting && !h.app.ws.comparison().unwrap().list_open);
        h.frame(vec![]);
        check_comparison_rows_and_offset(&mut h);
        toggle_inspector(&mut h);
        assert!(h.app.inspecting);
        check_comparison_rows_and_offset(&mut h);
        toggle_differences(&mut h);
        assert!(h.app.ws.comparison().unwrap().list_open);
        check_comparison_rows_and_offset(&mut h);
        if let Some(rect) = h.app.comparison_ui.dock_plan.unwrap().shared {
            assert_eq!(h.app.comparison_ui.dock_choice, Aux::Differences);
            let first = scroll_aux_to(&mut h, rect, "1   0x2 – 0x2   1 B");
            status_click(&mut h, first);
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(2));
            let last = scroll_aux_to(&mut h, rect, "2   0x4 – 0x4   1 B");
            status_click(&mut h, last);
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(4));
            check_comparison_rows_and_offset(&mut h);
            h.click("檢視器");
            h.frame(vec![]);
            assert_eq!(h.app.comparison_ui.dock_choice, Aux::Inspector);
            scroll_aux_to(&mut h, rect, "187   0xBB");
            let plan = h.app.comparison_ui.dock_plan.unwrap();
            let out = h.frame(vec![]);
            let a = status_texts(&out).into_iter().find(|(text, r, clip)|
                text == "02" && clip.intersect(plan.grid).contains_rect(*r)).unwrap().1.center();
            status_click(&mut h, a);
            assert_eq!(h.app.ws.comparison().unwrap().view.side, 0);
            scroll_aux_to(&mut h, rect, "2   0x02");
            // A press before a layout switch may not acquire a new byte on release.
            toolbar_pointer(&mut h, a, true);
            let origin = (h.app.ws.comparison().unwrap().view.side,h.app.ws.comparison().unwrap().view.cursor);
            h.screen = egui::vec2(1180.,812.);
            h.frame(vec![]);
            toolbar_pointer(&mut h, a, false);
            assert_eq!((h.app.ws.comparison().unwrap().view.side,h.app.ws.comparison().unwrap().view.cursor),origin);
            h.screen = egui::vec2(680.,440.);
            h.frame(vec![]);
            assert_eq!(h.app.comparison_ui.dock_choice, Aux::Inspector);
        }
        toggle_inspector(&mut h);
        assert!(!h.app.inspecting && h.app.ws.comparison().unwrap().list_open);
        check_comparison_rows_and_offset(&mut h);
        toggle_inspector(&mut h);
        assert!(h.app.inspecting && h.app.ws.comparison().unwrap().list_open);
        check_comparison_rows_and_offset(&mut h);
        if h.app.comparison_ui.dock_plan.unwrap().shared.is_some() {
            assert_eq!(h.app.comparison_ui.dock_choice, Aux::Inspector);
            h.click("差異");
            h.frame(vec![]);
            assert_eq!(h.app.comparison_ui.dock_choice, Aux::Differences);
        }
        h.app.layout.state.toolbar = false;
        check_comparison_rows_and_offset(&mut h);
        h.screen = egui::vec2(1180.,812.);
        check_comparison_rows_and_offset(&mut h);
        let wide = h.app.comparison_ui.dock_plan.unwrap();
        assert!(wide.inspector.is_some() && wide.list.is_some() && !wide.list_beside && wide.shared.is_none());
        assert_eq!(h.app.layout.state.list, Some(60.));
        assert_eq!(h.app.layout.state.inspector_width, 280.);
        h.screen = egui::vec2(680.,440.);
        check_comparison_rows_and_offset(&mut h);
        h.app.layout.state.toolbar = true;
        toggle_differences(&mut h);
        assert!(h.app.inspecting && !h.app.ws.comparison().unwrap().list_open);
        check_comparison_rows_and_offset(&mut h);
        toggle_inspector(&mut h);
        check_comparison_rows_and_offset(&mut h);
    }
    assert_eq!(h.app.ws.comparison().unwrap().pair.ids, ids);
    h.app.ws.leave_comparison();
    h.app.ws.switch(ids[0]);
    h.screen = egui::vec2(1060., 640.);
    h.frame(vec![]);
    toggle_inspector(&mut h);
    let out = h.frame(vec![]);
    let byte = status_texts(&out).into_iter().find(|(text,r,clip)|
        text == "02" && clip.contains_rect(*r)).unwrap().1.center();
    status_click(&mut h, byte);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 2);
    assert!(h.app.inspecting);
    assert_eq!(h.app.layout.state.list, Some(60.));
    assert_eq!(h.app.layout.state.inspector_width, 280.);
}

#[test]
fn panel_memory_changes_only_on_actual_separator_drag_and_survives_restart() {
    for remembered in [Some(60.), Some(149.), None] {
        let mut h = EditUi::new();
        let root = h.temp.0.join("window");
        std::fs::create_dir_all(&root).unwrap();
        let mut saved = serde_json::json!({"schema_version":1, "width":1180, "height":812, "inspector_width":280});
        if let Some(height) = remembered { saved["difference_height"] = serde_json::json!(height); }
        std::fs::write(root.join("state.json"), serde_json::to_vec(&saved).unwrap()).unwrap();
        h.app.layout = crate::layout::Layout::isolated(root.clone());
        comparison_fixture(&mut h);
        largest_comparison_preferences(&mut h);
        h.app.inspecting = true;
        h.app.ws.comparison.as_mut().unwrap().list_open = true;
        h.app.ws.comparison.as_mut().unwrap().view.stacked = false;
        for size in [egui::vec2(680.,440.), egui::vec2(1180.,812.), egui::vec2(680.,440.), egui::vec2(1180.,812.)] {
            h.screen = size;
            check_comparison_rows_and_offset(&mut h);
            assert_eq!(h.app.layout.state.list, remembered);
            assert_eq!(h.app.layout.state.inspector_width, 280.);
        }
        let mut actual = remembered;
        let mut width = 280.;
        // Positive control: only real drags at the remembered bottom and right
        // dividers may update their respective settings.
        if remembered == Some(149.) {
            let p = h.app.comparison_ui.dock_plan.unwrap();
            let list = p.list.unwrap();
            let start = egui::pos2(list.center().x, list.top()-3.);
            toolbar_pointer(&mut h, start, true);
            let end = start - egui::vec2(0.,30.);
            h.frame(vec![egui::Event::PointerMoved(end)]);
            toolbar_pointer(&mut h, end, false);
            h.frame(vec![]);
            actual = h.app.layout.state.list;
            assert!(actual.unwrap() > 149., "real bottom separator drag");
            assert_eq!(h.app.layout.state.inspector_width, width);
            let r = h.app.comparison_ui.dock_plan.unwrap().inspector.unwrap();
            let start = egui::pos2(r.left()-3.,r.center().y);
            toolbar_pointer(&mut h, start, true);
            let end = start - egui::vec2(30.,0.);
            h.frame(vec![egui::Event::PointerMoved(end)]);
            toolbar_pointer(&mut h, end, false);
            h.frame(vec![]);
            width = h.app.layout.state.inspector_width;
            assert!(width > 280., "real right separator drag");
            assert_eq!(h.app.layout.state.list, actual);
            h.screen = egui::vec2(680.,440.);
            h.frame(vec![]);
            h.screen = egui::vec2(1180.,812.);
            h.frame(vec![]);
            assert_eq!(h.app.layout.state.list, actual);
            assert_eq!(h.app.layout.state.inspector_width, width);
        }
        settings_close_frame(&mut h);
        let deadline = std::time::Instant::now() + Duration::from_secs(6);
        while !h.app.layout.closing { h.frame(vec![]); assert!(std::time::Instant::now() < deadline); std::thread::yield_now(); }
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join("state.json")).unwrap()).unwrap();
        assert_eq!(v.get("difference_height").and_then(|x| x.as_f64()).map(|x| x as f32), actual);
        assert_eq!(v["inspector_width"].as_f64().unwrap() as f32, width);
        let reopened = crate::layout::Layout::isolated(root);
        assert_eq!((reopened.state.list, reopened.state.inspector_width),(actual,width));
        eprintln!("remembered before={remembered:?}, after={actual:?}, inspector={width}; read from real state.json after close/reopen");
    }
}

#[test]
fn file_defaults_roundtrip_invalid_draft_and_save_options() {
    let mut h = EditUi::new();
    h.open("file-defaults.bin", &[1,2,3], false);
    {
        let draft = h.app.preferences.open();
        draft.new_fill = "0".into();
        draft.gap_fill = "a5".into();
        draft.backup = true;
        draft.verify = true;
        assert!(!draft.valid());
    }
    h.app.preferences.apply(false, &h.ctx);
    assert!(!h.app.preferences.busy());
    assert!(!h.app.preferences.applied.backup);
    h.app.preferences.open().new_fill = " 00 ".into();
    h.app.preferences.apply(true, &h.ctx);
    settings_wait(&mut h);
    assert_eq!(h.app.preferences.applied.new_fill, "00");
    assert_eq!(h.app.preferences.applied.gap_fill, "A5");
    let stored = std::fs::read(h.temp.0.join("preferences/settings.json")).unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&stored).unwrap();
    assert_eq!(parsed["new_fill"], 0);
    assert_eq!(parsed["gap_fill"], 165);
    assert!(h.app.ws.overwrite(0, 9, 0));
    let key = h.app.ws.save_key(h.tab().id).unwrap();
    assert!(key.backup && key.verify);
    h.key(Key::S, EditUi::ctrl(), None);
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("file-defaults.bin")).unwrap(), [9,2,3]);
    assert_eq!(std::fs::read(h.temp.0.join("file-defaults.bin.bak")).unwrap(), [1,2,3]);
    assert_eq!(std::fs::read(h.temp.0.join("preferences/settings.json")).unwrap(), stored);
}

#[test]
fn row_width_preview_preserves_absolute_selection_and_keyboard_stride() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1920.,1080.);
    h.open("rows.bin", &(0..96).collect::<Vec<u8>>(), false);
    h.app.preferences.open().grid.row_bytes = 32;
    h.frame(vec![]);
    assert_eq!(h.tab().position.row_bytes, 32);
    h.app.preferences.apply(true, &h.ctx);
    settings_wait(&mut h);
    h.app.focus_grid = true;
    h.frame(vec![]);
    h.click("1F");
    assert_eq!(h.tab().position.selection.unwrap().cursor, 0x1f);
    h.key(Key::ArrowDown, Modifiers::NONE, None);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 0x3f);
    h.key(Key::Home, Modifiers::NONE, None);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 0x20);
    let selection = h.tab().position.selection;
    h.app.preferences.open().grid.row_bytes = 16;
    h.frame(vec![]);
    assert_eq!(h.tab().position.row_bytes, 16);
    assert_eq!(h.tab().position.selection, selection);
    h.app.preferences.cancel();
    h.frame(vec![]);
    assert_eq!(h.tab().position.row_bytes, 32);
    assert_eq!(h.tab().position.selection, selection);
}


#[test]
fn export_uses_applied_verification_and_keeps_source_unchanged() {
    let mut h = EditUi::new();
    h.open("export-defaults.bin", &[0x11, 0x22, 0x33], false);
    h.app.preferences.open().verify = true;
    h.app.preferences.apply(true, &h.ctx);
    settings_wait(&mut h);
    for verify in [true, false] {
        h.app.ws.active_tab_mut().unwrap().position.all(1);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::E, EditUi::ctrl(), None);
        h.app.export.choose(h.temp.0.clone());
        let name = format!("selected-{verify}.bin");
        h.app.export.filename(&name);
        h.frame(vec![]);
        if !verify { h.click("Verify after writing"); h.frame(vec![]); }
        h.click("Preview");
        wait_reload_button(&mut h, "Confirm export");
        h.click("Confirm export");
        wait_for_source_data(&mut h, |h| !h.app.ws.busy());
        assert_eq!(h.app.ws.output.last_core_options, Some((verify, false)));
        assert_eq!(std::fs::read(h.temp.0.join(name)).unwrap(), [0x11, 0x22, 0x33]);
        assert_eq!(std::fs::read(h.temp.0.join("export-defaults.bin")).unwrap(), [0x11, 0x22, 0x33]);
    }
    assert!(h.app.preferences.applied.verify);
}

#[test]
fn comparison_export_switch_side_and_hex_preview_preserves_applied_gap_fill() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1120.,820.);
    let a = h.open("left.bin", &[1,2,3], false);
    let b = h.open("right.hex", b":0110000012DD\n:0110020034B9\n:00000001FF\n", false);
    h.app.preferences.open().gap_fill = "A5".into();
    h.app.preferences.apply(true, &h.ctx);
    settings_wait(&mut h);
    h.app.ws.accept_pair(crate::workspace::Pair { ids:[a,b], bases:[0x1000,0] }, &h.ctx).unwrap();
    comparison_gesture_idle(&mut h);
    let v = &mut h.app.ws.comparison.as_mut().unwrap().view;
    for side in [1,0] {
        v.set_side(side);
        v.choose_range(ByteRange::new(0x1000,0x1003).unwrap());
    }
    h.app.focus_grid = true;
    h.frame(vec![]);
    wait_for_source_data(&mut h, |h| h.app.ws.export_side(1).is_some());
    h.key(Key::E, EditUi::ctrl(), None);
    h.app.export.choose(h.temp.0.clone());
    h.app.export.mapping("", "3C");
    h.frame(vec![]);
    h.click("Verify after writing");
    h.click("Export B");
    h.frame(vec![]);
    h.click("Preview");
    wait_reload_button(&mut h, "Confirm export");
    assert_eq!(h.app.ws.output.ready.as_ref().unwrap().0.gap_fill_draft, "A5");
    h.click("BIN");
    h.frame(vec![]);
    h.app.export.filename("gaps.bin");
    h.click("Preview");
    wait_reload_button(&mut h, "Confirm export");
    let spec = &h.app.ws.output.ready.as_ref().unwrap().0;
    assert!(spec.verify);
    assert_eq!(spec.target, bineditor_tool_core::output::Target::Binary(Some(0xA5)));
    h.click("Confirm export");
    comparison_gesture_idle(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("gaps.bin")).unwrap(), [0x12,0xA5,0x34]);
    assert_eq!(h.app.ws.output.last_core_options, Some((true,false)));
}

#[test]
fn sequence_keeps_first_nibble_and_selection_when_docking_cannot_fit() {
    let mut h = EditUi::new();
    h.open("sequence-layout.bin", &[0,1,2,3,4,5,6,7], false);
    h.screen = egui::vec2(1280., 800.);
    let selection = model::Selection { anchor: 1, cursor: 2 };
    h.app.ws.active_tab_mut().unwrap().position.choose_selection(selection, 1);
    h.app.focus_grid = true;
    h.frame(vec![]);
    h.typing(Key::A, "a");
    assert!(h.app.pattern_dialog.as_ref().unwrap().inline);
    eprintln!("focus before resize: {:?}", h.ctx.memory(|m| m.focused()));
    let version = h.tab().content_version();
    h.screen = egui::vec2(680., 440.);
    h.frame(vec![]);
    h.frame(vec![]);
    let dialog = h.app.pattern_dialog.as_ref().unwrap();
    assert!(dialog.sequence && !dialog.inline);
    eprintln!("focus before continuation: {:?}", h.ctx.memory(|m| m.focused()));
    h.frame(vec![egui::Event::Text("A BB CC".into())]);
    eprintln!("focus after continuation: {:?}", h.ctx.memory(|m| m.focused()));
    h.screen = egui::vec2(1280., 800.);
    h.frame(vec![]);
    assert!(!h.app.pattern_dialog.as_ref().unwrap().inline);
    wait_for_source_data(&mut h, |h| h.app.pattern_dialog.as_ref().and_then(|d| d.ready_preview()).is_some());
    let p = h.app.pattern_dialog.as_ref().unwrap().ready_preview().unwrap();
    assert_eq!(p.range.len(), 3);
    assert_eq!(h.tab().position.selection, Some(selection));
    assert_eq!(h.tab().content_version(), version);
    h.click("Overwrite 3 Bytes");
    assert_eq!(h.tab().content_version(), version);
    h.click("Confirm outside selection: 1 Byte");
    h.click("AA BB CC");
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("DD EE FF".into())]);
    h.frame(vec![]);
    h.click("Overwrite 3 Bytes");
    assert_eq!(h.tab().content_version(), version);
    h.click("Confirm outside selection: 1 Byte");
    h.click("Overwrite 3 Bytes");
    wait_for_source_data(&mut h, |h| h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    assert_eq!(h.tab().content_version(), version+1);
    for (i, expected) in [0,0xdd,0xee,0xff,4,5,6,7].into_iter().enumerate() {
        assert_eq!(h.tab().cell(i as u64), crate::workspace::Cell::Data(expected));
    }
    h.frame(vec![]);
    h.key(Key::Z, EditUi::ctrl(), None);
    wait_for_source_data(&mut h, |h| !h.app.ws.busy());
    for i in 0..8 { assert_eq!(h.tab().cell(i), crate::workspace::Cell::Data(i as u8)); }
}

#[test]
fn new_and_import_use_applied_fill_without_changing_other_operations() {
    let mut h = EditUi::new();
    h.frame(vec![]);
    h.app.preferences.open().new_fill = "00".into();
    h.app.preferences.open().gap_fill = "A5".into();
    h.app.preferences.apply(true, &h.ctx);
    settings_wait(&mut h);
    for (pattern, expected) in [(None, [0;5]), (Some("FF 03"), [255,3,255,3,255]), (None,[0;5])] {
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::N, EditUi::ctrl(), None);
        let d = h.app.new_dialog.as_mut().unwrap();
        d.size = "5".into();
        if let Some(p) = pattern { d.set_pattern(p); }
        h.click("Create");
        wait_for_source_data(&mut h, |h| h.app.new_dialog.is_none() && !h.app.ws.busy());
        phase3b_data(&h, &expected);
    }
    let target = h.open("import-target.bin", &[0x11,0x22,0x33,0x44], false);
    std::fs::write(h.temp.0.join("source.hex"), HEX_A).unwrap();
    for (fill, expected) in [(false,[0xaa,0x22,0x33,0xbb]),(true,[0xaa,0xa5,0xa5,0xbb])] {
        hex_select(&mut h, 3, 0);
        transfer_picker(&mut h,"source.hex");
        phase3b_wait(&mut h, |h| h.app.transfer.as_ref().is_some_and(TransferDialog::failed));
        phase3b_replace_text(&mut h,"1000","0");
        transfer_ready(&mut h);
        if fill { h.click("Fill source gaps"); transfer_ready(&mut h); }
        h.click(if fill {"Overwrite 4 Bytes"} else {"Overwrite 2 Bytes"});
        phase3b_wait(&mut h,|h| !h.app.ws.busy());
        assert_eq!(h.tab().id, target);
        phase3b_data(&h, &expected);
        h.key(Key::Z, EditUi::ctrl(), None);
        phase3b_data(&h, &[0x11,0x22,0x33,0x44]);
    }
}

#[test]
fn save_uses_independent_applied_backup_and_verification_options() {
    for (backup,verify) in [(false,false),(true,false),(false,true),(true,true)] {
        let mut h = EditUi::new();
        h.open("save-options.bin",&[0x11,0x22],false);
        h.app.preferences.open().backup=backup;
        h.app.preferences.open().verify=verify;
        h.app.preferences.apply(true,&h.ctx);
        settings_wait(&mut h);
        assert!(h.app.ws.overwrite(0,0x33,0));
        let original=h.temp.0.join("save-options.bin");
        let bak=h.temp.0.join("save-options.bin.bak");
        h.app.focus_grid=true;
        h.frame(vec![]);
        h.key(Key::S,EditUi::ctrl(),None);
        settle_save(&mut h);
        assert_eq!(h.app.ws.output.last_core_options,Some((verify,backup)));
        assert_eq!(std::fs::read(&original).unwrap(), [0x33,0x22]);
        if backup {assert_eq!(std::fs::read(&bak).unwrap(),[0x11,0x22]);} else {assert!(!bak.exists());}
        h.click("33");
        assert!(h.app.ws.overwrite(0,0x44,0));
        h.key(Key::S,EditUi::ctrl(),None);
        settle_save(&mut h);
        assert_eq!(std::fs::read(&original).unwrap(),[0x44,0x22]);
        if backup { assert_eq!(std::fs::read(&bak).unwrap(),[0x33,0x22]); }
        h.key(Key::S,EditUi::ctrl(),None);
        settle_save(&mut h);
        if backup { assert_eq!(std::fs::read(&bak).unwrap(),[0x33,0x22]); }
    }
}

#[test]
fn save_as_original_recovers_backup_choice_and_never_backs_up_other_destination() {
    for use_original in [false, true] {
        let mut h = EditUi::new();
        h.open("source.bin", &[1, 2], false);
        h.app.preferences.open().backup=true;
        h.app.preferences.open().verify=true;
        h.app.preferences.apply(true,&h.ctx);
        settings_wait(&mut h);
        assert!(h.app.ws.overwrite(0,3,0));
        h.app.focus_grid=true;
        h.frame(vec![]);
        save_copy(&mut h);
        let src=h.temp.0.join("source.bin");
        let copy=h.temp.0.join("source-copy.bin");
        if use_original { h.app.export.filename("source.bin"); }
        confirm_copy(&mut h);
        if use_original {
            wait_reload_button(&mut h,"Start save");
            assert_eq!(std::fs::read(&src).unwrap(),[1,2]);
            h.click("Start save");
            settle_save(&mut h);
            assert_eq!(std::fs::read(&src).unwrap(),[3,2]);
            assert_eq!(std::fs::read(h.temp.0.join("source.bin.bak")).unwrap(),[1,2]);
            assert_eq!(h.app.ws.output.last_core_options, Some((true,true)));
        } else {
            settle_save(&mut h);
            assert_eq!(std::fs::read(&src).unwrap(),[1,2]);
            assert_eq!(std::fs::read(&copy).unwrap(),[3,2]);
            assert!(!h.temp.0.join("source.bin.bak").exists());
            assert!(!h.temp.0.join("source-copy.bin.bak").exists());
            assert_eq!(h.app.ws.output.last_core_options,Some((true,false)));
        }
    }
}

#[test]
fn sequence_quantity_controls_fit_and_editing_caret_survives_float() {
    for width in [1920., 1280.] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(width, if width > 1500. {1080.} else {800.});
        h.open("quantity.bin", &[0;256],false);
        let chosen = model::Selection {anchor:1,cursor:2};
        h.app.ws.active_tab_mut().unwrap().position.choose_selection(chosen,1);
        h.app.focus_grid=true;
        h.frame(vec![]);
        h.typing(Key::A,"a");
        h.frame(vec![]);
        assert!(h.app.pattern_dialog.as_ref().unwrap().inline, "{width}: normal window must dock");
        h.frame(vec![egui::Event::Text("A BB CC".into())]);
        let out=h.frame(vec![]);
        for label in ["HEX pattern","Groups","Total Bytes"] {
            assert!(status_readable(&out,label).is_some(),"{width}: {label} must be visible without scrolling");
        }
        let hint=*find_texts(&out,"?").last().unwrap();
        status_click(&mut h,hint);
        assert!(egui::Popup::is_any_open(&h.ctx));
        h.key(Key::Escape,Modifiers::NONE,None);
        assert!(!egui::Popup::is_any_open(&h.ctx));
        assert_eq!(h.app.pattern_dialog.as_ref().unwrap().ready_preview().unwrap().range.len(),3);
        h.click("Total Bytes");
        let out=h.frame(vec![]);
        let amount=status_readable(&out,"Total Bytes").unwrap();
        let position=status_texts(&out).into_iter().find_map(|(t,r,c)|{
            (t=="3" && r.left()>amount.x && (r.center().y-amount.y).abs()<12. && c.contains_rect(r)).then_some(r.center())
        }).expect("quantity input must be visible without scrolling");
        status_click(&mut h, position);
        h.key(Key::A, EditUi::ctrl(),None);
        h.frame(vec![egui::Event::Text("14".into())]);
        h.frame(vec![]);
        h.click("Confirm outside selection: 12 Bytes");
        h.click("14");
        h.key(Key::Home, Modifiers::NONE,None);
        h.key(Key::ArrowRight, Modifiers::NONE,None);
        let before=h.ctx.memory(|m|m.focused());
        assert!(before.is_some());
        h.screen=egui::vec2(680.,440.);
        h.frame(vec![]);
        h.frame(vec![]);
        assert!(!h.app.pattern_dialog.as_ref().unwrap().inline);
        assert_eq!(h.ctx.memory(|m|m.focused()), before);
        h.key(Key::Num2, Modifiers::NONE,Some("2"));
        h.frame(vec![]);
        assert_eq!(h.app.pattern_dialog.as_ref().unwrap().ready_preview().unwrap().range.len(),124);
        assert_eq!(h.tab().position.selection,Some(chosen));
        assert_eq!(h.tab().content_version(),0);
        h.screen=egui::vec2(width,800.);
        h.frame(vec![]);
        assert!(!h.app.pattern_dialog.as_ref().unwrap().inline);
        h.click("Overwrite 124 Bytes");
        assert_eq!(h.tab().content_version(),0, "quantity change must revoke prior consent");
        h.key(Key::Escape, Modifiers::NONE,None);
        assert!(h.app.pattern_dialog.is_none());
        assert_eq!(h.tab().content_version(),0);
        assert_eq!(h.app.ws.history_summary().steps,0);
    }
}

// Match the actual interaction rectangle to its painted track and thumb,
// rather than expecting the removed "Horizontal" text. Reading a response
// can also return last frame's widget, so require its paint in this frame.
fn painted_horizontal_bar(h: &EditUi, out: &egui::FullOutput) -> Option<(egui::Rect, egui::Rect)> {
    fn visit(
        shape: &egui::Shape,
        clip: egui::Rect,
        track: egui::Rect,
        painted: &mut bool,
        thumb: &mut Option<egui::Rect>,
    ) {
        match shape {
            egui::Shape::Rect(r) if clip.expand(0.01).contains_rect(r.rect) => {
                if r.rect == track {
                    *painted = true;
                } else if r.rect.top() == track.top()
                    && r.rect.bottom() == track.bottom()
                    && track.expand(0.01).contains_rect(r.rect)
                    && r.rect.width() > 0.
                    && r.rect.width() < track.width()
                {
                    *thumb = Some(r.rect);
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, clip, track, painted, thumb);
                }
            }
            _ => {}
        }
    }
    let response = h.ctx.read_response(grid::grid_id().with("horizontal-scroll"))?;
    let track = response.rect;
    let mut painted = false;
    let mut thumb = None;
    for shape in &out.shapes {
        visit(&shape.shape, shape.clip_rect, track, &mut painted, &mut thumb);
    }
    if !painted {
        return None;
    }
    assert!(response.interact_rect.expand(0.01).contains_rect(track));
    let data = h.ctx.read_response(grid::grid_id()).unwrap().rect;
    assert!(data.bottom() <= track.top());
    assert!(track.left() > data.left() && (track.right()-data.right()).abs() < 0.1);
    let thumb = thumb.expect("a painted proportional thumb must fit inside the track");
    Some((track, thumb))
}

#[test]
fn narrow_large_font_thirty_two_columns_preserve_horizontal_slider() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(680.,440.);
    h.open("slider.bin",&(0..96).collect::<Vec<u8>>(),false);
    let d=h.app.preferences.open();
    d.interface_size=18; d.data_size=20; d.spacing=2; d.grid.row_bytes=32;
    h.app.preferences.apply(true,&h.ctx);
    settings_wait(&mut h);
    h.app.ws.active_tab_mut().unwrap().position.unit=AddressUnit::TwoBytes;
    h.frame(vec![]);
    let out=h.frame(vec![]);
    let (track,thumb)=painted_horizontal_bar(&h,&out)
        .expect("entire horizontal track must remain above status area");
    let status_top=status_texts(&out).into_iter().filter_map(|(t,r,_)| {
        (t.starts_with("Selection ") || t.contains(" · BIN · ")).then_some(r.top())
    }).fold(f32::INFINITY, f32::min);
    assert!(status_top.is_finite() && track.bottom() < status_top, "scrollbar must not overlap status summary");
    let previous=h.tab().position.selection;
    let pos=egui::pos2((thumb.right()+track.right())/2., track.center().y);
    status_click(&mut h,pos);
    let right = h.tab().position.horizontal;
    assert!(right>0.);
    let out=h.frame(vec![]);
    let (_, thumb)=painted_horizontal_bar(&h,&out).expect("scrollbar after paging");
    let pos=thumb.center();
    let left=egui::pos2(track.left(), track.center().y);
    toolbar_pointer(&mut h,pos,true);
    h.frame(vec![egui::Event::PointerMoved(left)]);
    toolbar_pointer(&mut h,left,false);
    assert!(h.tab().position.horizontal<right, "visible scrollbar drag must update the view");
    assert_eq!(h.tab().position.selection,previous);
    assert_eq!(h.tab().content_version(),0);
}

// A clipped selection top edge alone does not establish usable ASCII.
// Actual fully painted glyph rectangles must support both pointer routes.
#[test]
fn ordinary_grid_keeps_both_data_lines_and_slider_at_minimum_window() {
    for (width,height,cols,unit,ascii,inspector,sparse) in [
        (680.,440.,32,AddressUnit::TwoBytes,true,false,false),
        (680.,440.,32,AddressUnit::FourBytes,true,true,false),
        (680.,440.,16,AddressUnit::Byte,true,false,false),
        (680.,440.,32,AddressUnit::TwoBytes,false,true,false),
        (1920.,1080.,32,AddressUnit::FourBytes,true,false,false),
        (680.,440.,32,AddressUnit::TwoBytes,true,false,true),
    ] {
        let mut h=EditUi::new();
        h.screen=egui::vec2(width,height);
        let mut bytes=vec![0;96]; bytes[1]=0x41;
        let (name,bytes,target_byte)=if sparse {
            ("both-data-lines.hex",b":0110010041AD\n:01101F0000D0\n:00000001FF\n".to_vec(),0x1001)
        } else { ("both-data-lines.bin",bytes,1) };
        h.open(name,&bytes,false);
        let d=h.app.preferences.open();
        d.interface_size=18; d.data_size=20; d.spacing=2;
        d.grid.row_bytes=cols; d.grid.ascii=ascii;
        d.theme=ThemePreference::Dark;
        h.app.preferences.apply(true,&h.ctx); settings_wait(&mut h);
        h.app.inspecting=inspector;
        h.app.ws.active_tab_mut().unwrap().set_address_unit(unit);
        h.app.focus_grid=true; h.frame(vec![]);
        if sparse { h.key(Key::Insert,Modifiers::NONE,None); }
        let out=h.frame(vec![]);
        assert_eq!((h.app.preferences.applied.interface_size,h.app.view.data_size,h.app.view.spacing,h.app.view.row_bytes,h.app.view.ascii),(18,20,2,cols,ascii));
        let texts=status_texts(&out);
        let (hex,hex_clip)=texts.iter().find_map(|(t,r,c)| (t=="41").then_some((*r,*c)))
            .expect("first row HEX data glyph");
        let ascii_data=texts.iter().find_map(|(t,r,c)| {
            (t=="A" && (r.center().y>hex.center().y+1. || ((r.center().y-hex.center().y).abs()<=1. && r.center().x>hex.center().x))).then_some((*r,*c))
        });
        let slider=painted_horizontal_bar(&h,&out);
        if width==1920. {
            assert!(slider.is_none(),"a wide fitting grid must not paint a scrollbar");
        }
        let status_top=texts.iter().filter_map(|(t,_,c)| t.starts_with("Selection ").then_some(c.top())).fold(f32::INFINITY,f32::min);
        assert!(status_top.is_finite(),"status summary must be present");
        eprintln!("{width}x{height} {cols} cols {unit:?} ascii={ascii} inspector={inspector} sparse={sparse}; HEX={hex:?} clip={hex_clip:?}; ASCII={ascii_data:?}; slider={slider:?}; status_top={status_top}");
        assert!(hex_clip.contains_rect(hex),"HEX glyph clipped");
        assert!(hex.bottom()<status_top);
        status_click(&mut h,hex.center());
        assert_eq!(h.tab().position.selection.unwrap().cursor,target_byte);
        assert!(h.tab().hex_input);
        if ascii {
            let (a,ac)=if sparse {
                // The HEX insertion warning and required status in this
                // exact viewport cannot accommodate a stacked row.
                assert!(ascii_data.is_none_or(|(r,c)| !c.contains_rect(r)),"narrow fallback initially shows HEX, with ASCII outside the horizontal clip");
                let (track,_)=slider.expect("fallback requires horizontal scrolling");
                let mut reached=None;
                for _ in 0..8 {
                    let out=h.frame(vec![]);
                    if let Some(glyph)=status_texts(&out).into_iter().find_map(|(t,r,c)| {
                        // The second HEX header also paints the text "A"
                        // for Byte column 0xA. Only match the actual data
                        // band of the previously verified 41 glyph.
                        (t=="A" && c==hex_clip
                            && (r.center().y-hex.center().y).abs()<=1.
                            && r.bottom()<status_top && c.contains_rect(r)).then_some((r,c))
                    }) {
                        reached=Some(glyph);
                        break;
                    }
                    let (_,thumb)=painted_horizontal_bar(&h,&out).expect("fallback track while paging");
                    let page=egui::pos2((thumb.right()+track.right())/2.,track.center().y);
                    let before=h.tab().position.horizontal;
                    status_click(&mut h,page);
                    assert!(h.tab().position.horizontal>before,"scrolling must bring the ASCII band into reach");
                }
                reached.expect("side-by-side ASCII must be reachable by the scrollbar")
            } else { ascii_data.expect("ASCII data glyph must exist") };
            assert!(ac.contains_rect(a) && a.bottom()<status_top,"ASCII data glyph clipped");
            let before=h.tab().position.horizontal;
            status_click(&mut h,a.center());
            assert_eq!(h.tab().position.selection.unwrap().cursor,target_byte);
            assert!(!h.tab().hex_input);
            assert_eq!(h.tab().position.horizontal,before);
        } else {
            assert!(!texts.iter().any(|(t,r,c)| t=="A" && *c==hex_clip && r.center().y>=hex.center().y-0.5),"hidden ASCII must not paint a data glyph");
        }
        if let Some((track,_))=slider {
            assert!(track.bottom()<status_top,"scrollbar must not overlap the summary");
            if width==680. && cols==32 && unit==AddressUnit::TwoBytes && ascii {
                let chosen=h.tab().position.selection;
                let out=h.frame(vec![]);
                let (_,thumb)=painted_horizontal_bar(&h,&out).expect("scrollbar still present");
                // ASCII may already be scrolled to the last page: move
                // left first, then page right so drag has nonzero travel.
                if (thumb.right()-track.right()).abs()<0.1 {
                    let left=egui::pos2(track.left(),track.center().y);
                    toolbar_pointer(&mut h,thumb.center(),true);
                    h.frame(vec![egui::Event::PointerMoved(left)]);
                    toolbar_pointer(&mut h,left,false);
                }
                let out=h.frame(vec![]);
                let (_,thumb)=painted_horizontal_bar(&h,&out).expect("scrollbar after moving left");
                let right=egui::pos2((thumb.right()+track.right())/2.,track.center().y);
                status_click(&mut h,right);
                let shifted=h.tab().position.horizontal;
                assert!(shifted>0.);
                let out=h.frame(vec![]);
                let (_,thumb)=painted_horizontal_bar(&h,&out).expect("scrollbar after paging right");
                let left=egui::pos2(track.left(),track.center().y);
                toolbar_pointer(&mut h,thumb.center(),true);
                h.frame(vec![egui::Event::PointerMoved(left)]);
                toolbar_pointer(&mut h,left,false);
                assert!(h.tab().position.horizontal<shifted);
                assert_eq!(h.tab().position.selection,chosen);
            }
        }
        if width==680. && cols==32 && unit==AddressUnit::TwoBytes && ascii {
            let rows=h.tab().visible_rows;
            h.app.ws.record_failure("Synthetic layout diagnostic".into());
            let out=h.frame(vec![]);
            assert!(status_readable(&out,"Synthetic layout diagnostic").is_some());
            if sparse {
                assert!(status_readable(&out,"Shift does not update pointers").is_some());
                assert!(status_readable(&out,"File defined").is_some());
            } else {
                assert!(status_readable(&out,"Length: 0x60 (96) Bytes").is_some());
            }
            let dismiss=status_readable(&out,"Dismiss message").expect("clear control must remain visible");
            status_click(&mut h,dismiss);
            assert!(h.app.ws.failure.is_none());
            assert_eq!(h.tab().visible_rows,rows,"error visibility must not resize the grid");
        }
        if sparse {
            let chosen=h.tab().position.selection;
            h.screen=egui::vec2(1920.,1080.);
            h.frame(vec![]);
            let out=h.frame(vec![]);
            let texts=status_texts(&out);
            assert!(texts.iter().any(|(t,r,c)| t=="41" && c.contains_rect(*r)));
            assert!(texts.iter().any(|(t,r,c)| t=="A" && c.contains_rect(*r) && r.top()>100.));
            assert_eq!(h.tab().position.selection,chosen);
        }
        assert_eq!(h.tab().content_version(),0);
        assert_eq!(h.app.ws.history_summary().steps,0);
        assert_eq!(std::fs::read(h.temp.0.join(name)).unwrap(),bytes);
    }
}

#[test]
fn settings_categories_share_single_view_entry_and_shortcut_remembers_last() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(680.,440.);
    h.app.preferences.applied.interface_size=18;
    for _ in 0..3 {h.frame(vec![]);}
    let before=h.app.preferences.applied.clone();
    for (index,name) in ["Appearance","Editor","Comparison","File defaults"].into_iter().enumerate() {
        h.click("View");hover_language(&mut h);h.click(name);h.frame(vec![]);
        assert_eq!(h.app.layout.state.settings_category,index as u8);
        assert_eq!(h.app.preferences.draft.as_ref(),Some(&before));
        h.key(Key::Escape,Modifiers::NONE,None);h.frame(vec![]);
        assert!(h.app.preferences.draft.is_none());
    }
    h.key(Key::Comma,EditUi::ctrl(),None);h.frame(vec![]);
    assert_eq!(h.app.layout.state.settings_category,3);
}

#[test]
fn recent_entry_empty_workspace_and_file_menu_are_same_record() {
    let mut h=EditUi::new();
    h.open("recent-menu.bin", &[0x42],false);
    h.app.ws.request_close(Close::All);
    let until=std::time::Instant::now()+Duration::from_secs(10);
    while !h.app.ws.tabs.is_empty(){h.frame(vec![]);assert!(std::time::Instant::now()<until);}
    h.frame(vec![]);
    assert_eq!(h.app.layout.state.recent.len(),1);
    h.click("recent-menu.bin · BIN");
    while h.app.picker.is_some()||h.app.ws.busy(){h.frame(vec![]);assert!(std::time::Instant::now()<until);}
    h.frame(vec![]);assert_eq!(h.tab().cell(0),Cell::Data(0x42));
    h.click("File");
    let p=find_text(&h.frame(vec![]),"Recent files").unwrap();h.frame(vec![egui::Event::PointerMoved(p)]);
    for _ in 0..6{h.frame(vec![]);}
    h.click("Manage recent files…");h.frame(vec![]);assert!(h.app.recent_ui.managing);
    h.click("Remove");h.frame(vec![]);assert!(h.app.layout.state.recent.is_empty());
    assert_eq!(h.tab().cell(0),Cell::Data(0x42));
}
