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
    h.click("Tools");
    h.click("Settings (Ctrl+,)");
    h.frame(vec![]);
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
    h.click("Dismiss");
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
    h.click("Dismiss");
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
