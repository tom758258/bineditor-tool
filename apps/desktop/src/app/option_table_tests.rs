fn open_table_tool(h: &mut EditUi) {
    h.frame(vec![]);
    h.click("Tools");
    h.click("Option Table…");
    h.frame(vec![]);
    h.frame(vec![]);
    assert!(h.app.table.is_some());
}
fn table_wait(h: &mut EditUi) {
    wait_for_source_data(h, |h| h.app.table.as_ref().is_none_or(|e| !e.active_job()));
    h.frame(vec![]);
    h.frame(vec![]);
}
fn table_text(h: &mut EditUi, previous: &str, value: &str) {
    h.click(previous);
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text(value.into())]);
}

#[test]
fn option_table_edits_commit_before_save_and_restore_the_saved_revision() {
    let mut h = EditUi::new();
    open_table_tool(&mut h);
    h.click("New blank");
    h.frame(vec![]);
    assert!(h.app.ws.tabs.is_empty());
    let path = h.temp.0.join("表格 A.bopt.json");
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(true, Some(path.clone()));
    table_wait(&mut h);
    let read =
        || serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(read()["name"], "Untitled");
    table_text(&mut h, "Untitled", "Beacon");
    h.click("Stacked");
    assert!(!h.app.table.as_ref().unwrap().active_job());
    h.key(Key::F1, Modifiers::NONE, None);
    assert!(h.app.help.front_open());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(!h.app.table.as_ref().unwrap().active_job());
    h.click("Save");
    table_wait(&mut h);
    assert_eq!(read()["name"], "Beacon");
    h.key(Key::Z, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "*Untitled").is_some());
    h.key(Key::Y, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "· Beacon ·").is_some());
    table_text(&mut h, "Beacon", "   ");
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert_eq!(read()["name"], "Beacon");
    assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());
    h.key(Key::W, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());
    assert!(status_readable(&h.frame(vec![]), "Leave this table?").is_none());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.key(Key::W, EditUi::ctrl(), None);
    assert!(h.app.table.is_none());
}

#[test]
fn option_table_keeps_background_commands_and_exit_separate() {
    let mut h = EditUi::new();
    h.open("unchanged.bin", &[0, 1], false);
    h.click("00");
    h.typing(Key::A, "a");
    h.typing(Key::B, "b");
    h.typing(Key::C, "c");
    assert!(h.app.grid.draft.is_some());
    let version = h.tab().content_version();
    let selection = h.tab().position.selection;
    let steps = h.app.ws.history_summary().steps;
    assert_eq!(h.tab().cell(0), Cell::Data(0xab));
    open_table_tool(&mut h);
    for key in [
        Key::S,
        Key::Z,
        Key::Y,
        Key::N,
        Key::O,
        Key::I,
        Key::Tab,
        Key::F,
    ] {
        h.key(key, EditUi::ctrl(), None);
    }
    for key in [Key::F3, Key::F7, Key::Delete, Key::Insert] {
        h.key(key, Modifiers::NONE, None);
    }
    h.frame_with_focus(vec![], false);
    h.frame(vec![egui::Event::Paste("01".into())]);
    h.click("New blank");
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "編".into(),
        active_range_chars: None,
    })]);
    h.key(Key::W, EditUi::ctrl(), None);
    h.frame(vec![
        egui::Event::Ime(egui::ImeEvent::Commit("編".into())),
        comparison_gesture_key(Key::Escape, Modifiers::NONE, true),
    ]);
    assert!(status_readable(&h.frame(vec![]), "Leave this table?").is_none());
    h.key(Key::W, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.click("Back");
    h.frame(vec![]);
    assert!(h.app.table.is_some());
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.tab().position.selection, selection);
    assert_eq!(h.tab().cell(0), Cell::Data(0xab));
    assert_eq!(h.app.ws.history_summary().steps, steps);
    assert_eq!(
        std::fs::read(h.temp.0.join("unchanged.bin")).unwrap(),
        [0, 1]
    );
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    h.ctx
        .run_ui(input, |ui| h.app.frame(ui))
        .textures_delta
        .clear();
    h.frame(vec![]);
    h.click("Discard and continue");
    h.frame(vec![]);
    assert!(h.app.table.is_none());
    assert!(h.app.ws.discard_prompt.is_some() || h.app.ws.close_prompt.is_some());
    assert!(!h.app.ws.exit_ready);
}

#[test]
fn option_table_preserves_comparison_side_on_cancel_and_failed_open() {
    let mut h = ordered_bytes_pair();
    let before = h.app.ws.comparison().unwrap().view.side;
    let page = h.app.ws.active;
    open_table_tool(&mut h);
    h.click("New blank");
    h.frame(vec![]);
    table_text(&mut h, "Untitled", "Kept");
    h.key(Key::Enter, Modifiers::NONE, None);
    table_wait(&mut h);
    let invalid = h.temp.0.join("invalid.bopt.json");
    std::fs::write(&invalid, b"{").unwrap();
    for path in [None, Some(invalid)] {
        h.app.table.as_mut().unwrap().selected_file(false, path);
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "*Kept").is_some());
    }
    h.key(Key::Z, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "*Untitled").is_some());
    h.key(Key::W, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.click("Discard and continue");
    h.frame(vec![]);
    assert!(h.app.ws.comparison_active());
    assert_eq!(h.app.ws.active, page);
    assert_eq!(h.app.ws.comparison().unwrap().view.side, before);
}

#[test]
fn option_table_exit_observes_text_from_the_same_frame() {
    let mut h = EditUi::new();
    open_table_tool(&mut h);
    h.click("New blank");
    let path = h.temp.0.join("last.bopt.json");
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(true, Some(path.clone()));
    table_wait(&mut h);
    h.click("Untitled");
    h.key(Key::A, EditUi::ctrl(), None);
    let mut input = egui::RawInput {
        focused: true,
        events: vec![egui::Event::Text("Last".into())],
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    h.ctx
        .run_ui(input, |ui| h.app.frame(ui))
        .textures_delta
        .clear();
    table_wait(&mut h);
    assert!(h.app.table.is_some());
    h.click("Back");
    h.frame(vec![]);
    assert!(!h.app.table.as_ref().unwrap().active_job());
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    let val: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(val["name"], "Last");
    // Ctrl+W belongs to the window even inside a text selection.
    h.click("Last");
    h.key(Key::A, EditUi::ctrl(), None);
    h.key(Key::W, EditUi::ctrl(), None);
    assert!(h.app.table.is_none());
}

fn table_routes(h: &mut EditUi) -> std::path::PathBuf {
    open_table_tool(h);
    let path = h.temp.0.join("routes.bopt.json");
    std::fs::write(
        &path,
        include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json"),
    )
    .unwrap();
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(false, Some(path.clone()));
    table_wait(h);
    path
}

fn table_pointer(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn option_table_last_input_before_toolbar_click() {
    for (label, split) in [
        ("Save", false),
        ("Save", true),
        ("New blank", false),
        ("Open Table…", false),
    ] {
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        h.click("Routes");
        h.key(Key::A, EditUi::ctrl(), None);
        let p = find_text(&h.frame(vec![]), label).unwrap();
        let mut events = vec![
            egui::Event::PointerMoved(p),
            egui::Event::Text("Edited".into()),
            table_pointer(p, true),
        ];
        if split {
            h.frame(std::mem::take(&mut events));
        }
        events.push(table_pointer(p, false));
        h.frame(events);
        table_wait(&mut h);
        if label != "Save" {
            assert!(status_readable(&h.frame(vec![]), "Leave this table?").is_some());
            h.click("Back");
            h.key(Key::S, EditUi::ctrl(), None);
            table_wait(&mut h);
        }
        let t: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(t["name"], "Edited", "{label}");
    }
}

#[test]
fn option_table_field_switch_routes_text_once_in_either_direction() {
    use egui::Event::{Ime, Paste, PointerMoved, Text};
    for reverse in [false, true] {
        for event in [
            Text("Z".into()),
            Paste("Z".into()),
            Ime(egui::ImeEvent::Commit("Z".into())),
        ] {
            let mut h = EditUi::new();
            let path = table_routes(&mut h);
            let field = |h: &mut EditUi, name| {
                find_texts(&h.frame(vec![]), name)
                    .into_iter()
                    .max_by(|a, b| a.x.total_cmp(&b.x))
                    .unwrap()
                    + egui::vec2(60., 0.)
            };
            let (first, second) = if reverse {
                ("ARC_ROUTE", "Routes")
            } else {
                ("Routes", "ARC_ROUTE")
            };
            let old = field(&mut h, first);
            status_click(&mut h, old);
            h.key(Key::A, EditUi::ctrl(), None);
            h.frame(vec![Text("Ocean".into())]);
            let next = field(&mut h, second);
            h.frame(vec![
                PointerMoved(next),
                Text("Y".into()),
                table_pointer(next, true),
                event.clone(),
            ]);
            h.frame(vec![table_pointer(next, false)]);
            table_wait(&mut h);
            h.key(Key::S, EditUi::ctrl(), None);
            table_wait(&mut h);
            let t: serde_json::Value =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let expected = if reverse {
                ("RoutesZ", "OceanY")
            } else {
                ("OceanY", "ARC_ROUTEZ")
            };
            assert_eq!(
                (
                    t["name"].as_str().unwrap(),
                    t["features"][0]["name"].as_str().unwrap()
                ),
                expected,
                "{event:?}, reverse={reverse}"
            );
        }
    }
}

#[test]
fn option_table_manual_return_to_saved_contents() {
    let mut h = EditUi::new();
    table_routes(&mut h);
    for (before, after) in [("Routes", "Other"), ("Other", "Routes")] {
        table_text(&mut h, before, after);
        h.key(Key::Enter, Modifiers::NONE, None);
        table_wait(&mut h);
    }
    assert!(status_readable(&h.frame(vec![]), "· Routes ·").is_some());
    h.key(Key::W, EditUi::ctrl(), None);
    assert!(h.app.table.is_none());
}

fn read_table_json(path: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn option_table_unchanged_rule_retains_its_explicit_value() {
    // The same raw spelling is meaningful in two radices. Use a real
    // 8-bit rule, save and reopen, then finish without a change.
    for (radix, bits) in [("HEX", "11010001"), ("DEC", "00000001")] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1350., 1020.);
        open_table_tool(&mut h);
        let path = h.temp.0.join("manual.bopt.json");
        let mut t: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json"
        ))
        .unwrap();
        for key in ["reviews", "evidence", "regions", "batches"] {
            t[key] = serde_json::json!([]);
        }
        let f = &mut t["features"][0];
        f["evidence"] = serde_json::json!([]);
        f["width"] = 8.into();
        for key in ["source_bits", "target_bits"] {
            f["segments"][0][key] = serde_json::json!([7, 6, 5, 4, 3, 2, 1, 0]);
        }
        f["options"][0]["rule"] =
            serde_json::json!({"raw":"00000001","bits":"00000001","kind":"exact"});
        std::fs::write(&path, serde_json::to_vec(&t).unwrap()).unwrap();
        h.app
            .table
            .as_mut()
            .unwrap()
            .selected_file(false, Some(path.clone()));
        table_wait(&mut h);
        h.click("Edit value");
        h.frame(vec![]);
        h.frame(vec![]);
        table_text(&mut h, "00000001", "0D1");
        h.click(radix);
        h.frame(vec![]);
        h.click("Done");
        table_wait(&mut h);
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        let expected = read_table_json(&path)["features"][0]["options"][0]["rule"].clone();
        assert_eq!(expected["bits"], bits);
        h.key(Key::W, EditUi::ctrl(), None);
        assert!(h.app.table.is_none());
        open_table_tool(&mut h);
        h.app
            .table
            .as_mut()
            .unwrap()
            .selected_file(false, Some(path.clone()));
        table_wait(&mut h);
        h.click("Edit value");
        h.frame(vec![]);
        assert!(status_readable(&h.frame(vec![]), bits).is_some());
        h.click("Done");
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "· Routes ·").is_some());
        // No history means Undo and close remain harmless.
        h.key(Key::Z, EditUi::ctrl(), None);
        table_wait(&mut h);
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        assert_eq!(
            read_table_json(&path)["features"][0]["options"][0]["rule"],
            expected
        );
        h.key(Key::W, EditUi::ctrl(), None);
        assert!(h.app.table.is_none());
    }
}

#[test]
fn option_table_last_input_before_help_or_filter_keeps_its_owner() {
    use egui::Event::{Paste, Text};
    for (key, same, input) in [
        (Key::F1, true, Text("Y".into())),
        (Key::F1, false, Text("Y".into())),
        (Key::F1, true, Paste("Y".into())),
        (Key::F, true, Text("Y".into())),
        (Key::F, false, Text("Y".into())),
        (Key::F, true, Paste("Y".into())),
    ] {
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        table_text(&mut h, "Routes", "Ocean");
        let mods = if key == Key::F1 {
            Modifiers::NONE
        } else {
            EditUi::ctrl()
        };
        let mut events = vec![input];
        if !same {
            h.frame(std::mem::take(&mut events));
        }
        events.push(comparison_gesture_key(key, mods, true));
        // A following keystroke cannot go back to the original field.
        events.push(Text("After".into()));
        h.frame(events);
        h.frame(vec![comparison_gesture_key(key, mods, false)]);
        if key == Key::F1 {
            assert!(h.app.help.front_open());
            h.key(Key::Escape, Modifiers::NONE, None);
            h.frame(vec![]);
        } else {
            assert!(status_readable(&h.frame(vec![]), "After").is_some());
        }
        table_wait(&mut h);
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        assert_eq!(
            read_table_json(&path)["name"],
            "OceanY",
            "{key:?}, same={same}"
        );
    }
}

#[test]
fn option_table_return_preserves_an_unfinished_group_and_redo() {
    for action in ["Close", "New blank"] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1350., 1020.);
        let path = table_routes(&mut h);
        table_text(&mut h, "Routes", "Plan");
        h.key(Key::Enter, Modifiers::NONE, None);
        table_wait(&mut h);
        h.key(Key::Z, EditUi::ctrl(), None);
        table_wait(&mut h);
        h.click("Add field");
        h.frame(vec![]);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("Notes".into())]);
        if action == "Close" {
            h.key(Key::W, EditUi::ctrl(), None);
        } else {
            h.click(action);
        }
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "Leave this table?").is_some());
        h.click("Back");
        table_wait(&mut h);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "Notes").is_some());
        assert!(status_readable(&out, "Done").is_some());
        h.click("Cancel");
        h.frame(vec![]);
        h.click("Redo");
        table_wait(&mut h);
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        let t = read_table_json(&path);
        assert_eq!(t["name"], "Plan");
        assert_eq!(t["fields"], serde_json::json!([]));
    }
}

#[test]
fn option_table_help_blocks_later_pointer_from_old_editor() {
    let mut h = EditUi::new();
    let path = table_routes(&mut h);
    table_text(&mut h, "Routes", "Ocean");
    let button = find_text(&h.frame(vec![]), "Save").unwrap();
    h.frame(vec![
        egui::Event::Text("Y".into()),
        comparison_gesture_key(Key::F1, Modifiers::NONE, true),
        egui::Event::PointerMoved(button),
        table_pointer(button, true),
        table_pointer(button, false),
    ]);
    h.frame(vec![comparison_gesture_key(
        Key::F1,
        Modifiers::NONE,
        false,
    )]);
    assert!(h.app.help.front_open());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    table_wait(&mut h);
    assert_eq!(
        read_table_json(&path)["name"],
        "Routes",
        "later click must not save through Help"
    );
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert_eq!(read_table_json(&path)["name"], "OceanY");
}

#[test]
fn option_table_editing_keys_before_save_click_reach_the_old_field() {
    for key in [Key::Backspace, Key::Delete, Key::X] {
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        h.app.ws.test_clipboard(Some("KEEP"), false);
        h.click("Routes");
        h.key(Key::A, EditUi::ctrl(), None);
        let pos = find_text(&h.frame(vec![]), "Save").unwrap();
        let mods = if key == Key::X {
            EditUi::ctrl()
        } else {
            Modifiers::NONE
        };
        h.frame(vec![
            comparison_gesture_key(key, mods, true),
            egui::Event::PointerMoved(pos),
            table_pointer(pos, true),
            table_pointer(pos, false),
        ]);
        h.frame(vec![comparison_gesture_key(key, mods, false)]);
        table_wait(&mut h);
        let out = h.frame(vec![]);
        assert_eq!(read_table_json(&path)["name"], "Routes");
        assert!(
            status_readable(&out, "Enter a name").is_some(),
            "deleted/cut name must fail validation instead of silently saving old name: {key:?}"
        );
    }
}

#[test]
fn option_table_text_undo_or_redo_before_save_is_not_an_editor_command() {
    for (undo_key, undo_shift, as_new) in [
        (Key::Z, false, false),
        (Key::Y, false, true),
        (Key::Z, true, false),
    ] {
        // An independently committed but unsaved feature name proves Save
        // actually ran even when text Undo restores the stored table name.
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        let feature = find_texts(&h.frame(vec![]), "ARC_ROUTE")
            .into_iter()
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap()
            + egui::vec2(60., 0.);
        status_click(&mut h, feature);
        h.key(Key::A, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("New feature".into())]);
        h.key(Key::Enter, Modifiers::NONE, None);
        table_wait(&mut h);
        table_text(&mut h, "Routes", "Ocean");
        // Establish two actual text undo points without committing the
        // field to the table's history. Redo then has a distinct value.
        h.time += 1.2;
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("Y".into())]);
        h.time += 1.2;
        h.frame(vec![]);
        let redo = undo_key != Key::Z || undo_shift;
        if redo {
            h.key(Key::Z, EditUi::ctrl(), None);
            let id = h.ctx.memory(|m| m.focused()).unwrap();
            let state = egui::TextEdit::load_state(&h.ctx, id).unwrap();
            let range = state.cursor.char_range().unwrap();
            assert!(state.undoer().has_redo(&(range, "Ocean".to_owned())));
            assert!(status_readable(&h.frame(vec![]), "Ocean").is_some());
        }
        // Keep the first chord with TextEdit and execute the following save.
        let text_mods = Modifiers {
            shift: undo_shift,
            ..EditUi::ctrl()
        };
        let save_mods = Modifiers {
            shift: as_new,
            ..EditUi::ctrl()
        };
        h.frame(vec![
            comparison_gesture_key(undo_key, text_mods, true),
            comparison_gesture_key(Key::S, save_mods, true),
        ]);
        let destination = if as_new {
            let target = h.temp.0.join("saved-with-redo.bopt.json");
            // Save As may first apply the text edit in a worker. Supply
            // the dialog response only after the real picker was requested.
            wait_for_source_data(&mut h, |h| {
                h.app
                    .table
                    .as_ref()
                    .is_some_and(|editor| editor.awaiting_file_picker())
            });
            h.app
                .table
                .as_mut()
                .unwrap()
                .selected_file(true, Some(target.clone()));
            target
        } else {
            path.clone()
        };
        h.frame(vec![
            comparison_gesture_key(undo_key, text_mods, false),
            comparison_gesture_key(Key::S, save_mods, false),
        ]);
        table_wait(&mut h);
        let saved = read_table_json(&destination);
        assert_eq!(
            saved["features"][0]["name"], "New feature",
            "save command was skipped"
        );
        assert_eq!(
            saved["name"],
            if redo { "OceanY" } else { "Ocean" },
            "text operation {undo_key:?}, shift={undo_shift}, as_new={as_new}"
        );
        if as_new {
            assert_eq!(read_table_json(&path)["features"][0]["name"], "ARC_ROUTE");
        }
    }
}

#[test]
fn option_table_first_filter_keeps_input_after_validation() {
    use egui::Event::{Paste, Text};
    for (dirty, paste) in [(false, false), (true, false), (true, true)] {
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        if dirty {
            table_text(&mut h, "Routes", "Ocean");
        } else {
            h.click("Routes");
        }
        let m = EditUi::ctrl();
        let mut prefix = if dirty {
            vec![Text("Y".into())]
        } else {
            Vec::new()
        };
        prefix.push(comparison_gesture_key(Key::F, m, true));
        h.frame(prefix);
        h.frame(vec![comparison_gesture_key(Key::F, m, false)]);
        table_wait(&mut h);
        // The first post-command payload arrives in a different frame,
        // after the old field's worker has settled. No second Ctrl+F.
        h.frame(vec![if paste { Paste("After".into()) } else { Text("After".into()) }]);
        h.frame(vec![Text("Z".into())]);
        assert!(status_readable(&h.frame(vec![]), "AfterZ").is_some());
        h.key(Key::S, m, None);
        table_wait(&mut h);
        assert_eq!(read_table_json(&path)["name"], if dirty { "OceanY" } else { "Routes" });
        // Save may release focus while the file is written; explicitly use
        // the editor's Undo button, not Escape which could close the editor.
        // Filtering does not introduce another model history entry.
        h.click("Undo");
        table_wait(&mut h);
        h.key(Key::S, m, None);
        table_wait(&mut h);
        assert_eq!(read_table_json(&path)["name"], "Routes");
    }
}

#[test]
fn option_table_filter_retains_cursor_when_help_or_layout_changes() {
    let mut h = EditUi::new();
    let path = table_routes(&mut h);
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("Sea".into())]);
    h.key(Key::Home, Modifiers::NONE, None);
    h.key(Key::ArrowRight, Modifiers::NONE, None);
    h.key(Key::F1, Modifiers::NONE, None);
    assert!(h.app.help.front_open());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![egui::Event::Text("X".into())]);
    assert!(status_readable(&h.frame(vec![]), "SXea").is_some());
    h.key(Key::ArrowRight, Modifiers { shift: true, ..Modifiers::NONE }, None);
    h.click("Stacked");
    h.frame(vec![egui::Event::Text("Z".into())]);
    assert!(status_readable(&h.frame(vec![]), "SXZa").is_some());
    h.screen = egui::vec2(820., 720.);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("Q".into())]);
    assert!(status_readable(&h.frame(vec![]), "SXZQa").is_some());
    h.key(Key::ArrowLeft, Modifiers { shift: true, ..Modifiers::NONE }, None);
    h.key(Key::F1, Modifiers::NONE, None);
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![egui::Event::Text("R".into())]);
    assert!(status_readable(&h.frame(vec![]), "SXZRa").is_some());
    assert_eq!(read_table_json(&path)["name"], "Routes");
    assert!(status_readable(&h.frame(vec![]), "· Routes ·").is_some());
}

#[test]
fn option_table_rejected_name_can_filter_but_cannot_save() {
    for mouse in [false, true] {
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        let before = std::fs::read(&path).unwrap();
        h.click("Routes");
        h.key(Key::A, EditUi::ctrl(), None);
        h.key(Key::Backspace, Modifiers::NONE, None);
        h.key(Key::Enter, Modifiers::NONE, None);
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());

        if mouse {
            h.click("Filter features (Ctrl+F)");
        } else {
            h.key(Key::F, EditUi::ctrl(), None);
        }
        assert!(!h.app.table.as_ref().unwrap().active_job());
        h.frame(vec![]);
        h.frame(vec![egui::Event::Paste("After".into())]);
        h.frame(vec![egui::Event::Text("Z".into())]);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "AfterZ").is_some());
        assert!(status_readable(&out, "Enter a name").is_some());
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());

        // The explicit Save returns to the invalid draft, but a fresh
        // filter selection is still legal and must not duplicate the job.
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("Q".into())]);
        assert!(status_readable(&h.frame(vec![]), "AfterZQ").is_some());
        assert!(!h.app.table.as_ref().unwrap().active_job());
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        h.frame(vec![egui::Event::Text("Repaired".into())]);
        h.key(Key::S, EditUi::ctrl(), None);
        table_wait(&mut h);
        assert_eq!(read_table_json(&path)["name"], "Repaired");
        assert!(status_readable(&h.frame(vec![]), "Enter a name").is_none());
    }
}

#[test]
fn option_table_rejected_name_error_retires_with_the_draft() {
    for mode in 0..3 {
        let mut h = EditUi::new();
        let path = table_routes(&mut h);
        let before = std::fs::read(&path).unwrap();
        h.click("Routes");
        h.time += 1.2;
        h.frame(vec![]);
        h.key(Key::A, EditUi::ctrl(), None);
        h.key(Key::Backspace, Modifiers::NONE, None);
        h.time += 1.2;
        h.frame(vec![]);
        h.key(Key::Enter, Modifiers::NONE, None);
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());
        match mode {
            0 => { h.frame(vec![egui::Event::Text("Routes".into())]); }
            1 => h.key(Key::Escape, Modifiers::NONE, None),
            _ => h.key(Key::Z, EditUi::ctrl(), None),
        }
        table_wait(&mut h);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "Enter a name").is_none(), "restore mode {mode}");
        assert!(status_readable(&out, "· Routes ·").is_some());
        assert!(status_readable(&out, "*Routes").is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
fn option_table_offline_review_trial_and_history_use_real_file() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1350., 1020.);
    h.open("background.bin", &[0, 1], false);
    let background = h.tab().content_version();
    let selection = h.tab().position.selection;
    let path = table_routes(&mut h);
    let original = std::fs::read(&path).unwrap();
    h.click("Manual lookup");
    h.click("Address data");
    h.click("Enter full address value");
    h.frame(vec![egui::Event::Text("00".into())]);
    assert!(status_readable(&h.frame(vec![]), "Pending:").is_some());
    h.click("4:0→0");
    assert!(status_readable(&h.frame(vec![]), "1 → North arc").is_some());
    h.click("0:0");
    assert!(status_readable(&h.frame(vec![]), "1 → North arc").is_some());
    h.click("11");
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("100".into())]);
    assert!(status_readable(&h.frame(vec![]), "Enter a valid value").is_some());
    assert!(status_readable(&h.frame(vec![]), "1 → North arc").is_none());
    h.click("Manual lookup");
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(status_readable(&h.frame(vec![]), "*Routes").is_none());
    h.click("Review issues (1)");
    h.click("ARC_ROUTE · Proposed option · Covered cells need review");
    assert!(status_readable(&h.frame(vec![]), "Routes · F7").is_some());
    h.click("Adopt proposal");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
    assert!(status_readable(&h.frame(vec![]), "*Routes").is_some());
    h.click("Undo");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (1)").is_some());
    assert!(status_readable(&h.frame(vec![]), "*Routes").is_none());
    h.click("Redo");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let copy = h.temp.0.join("reviewed.bopt.json");
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(true, Some(copy.clone()));
    table_wait(&mut h);
    assert_eq!(
        read_table_json(&copy)["features"][0]["options"][1]["name"],
        "South arc"
    );
    assert_eq!(
        read_table_json(&copy)["reviews"].as_array().unwrap().len(),
        0
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(h.tab().content_version(), background);
    assert_eq!(h.tab().position.selection, selection);
}

#[test]
fn option_table_rejected_draft_protects_review_and_trial_focus() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1350., 1020.);
    let path = table_routes(&mut h);
    let original = std::fs::read(&path).unwrap();
    h.click("Routes");
    h.key(Key::A, EditUi::ctrl(), None);
    h.key(Key::Backspace, Modifiers::NONE, None);
    h.key(Key::Enter, Modifiers::NONE, None);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());
    h.click("Manual lookup");
    h.click("Enter feature value");
    h.frame(vec![egui::Event::Paste("0".into())]);
    assert!(status_readable(&h.frame(vec![]), "Pending:").is_some());
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("ARC".into())]);
    assert!(status_readable(&h.frame(vec![]), "ARC").is_some());
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(status_readable(&h.frame(vec![]), "Enter a name").is_some());
    h.click("Manual lookup");
    h.click("Review issues (1)");
    h.click("ARC_ROUTE · Proposed option · Covered cells need review");
    h.click("Adopt proposal");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (1)").is_some());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    h.click("Review issues (1)");
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    h.frame(vec![egui::Event::Text("Repaired".into())]);
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert_eq!(read_table_json(&path)["name"], "Repaired");
    assert_eq!(
        read_table_json(&path)["reviews"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn option_table_issue_navigation_and_source_only_keep_saved_state() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1350., 1020.);
    let path = table_routes(&mut h);
    let original = std::fs::read(&path).unwrap();
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("no such feature".into())]);
    h.click("Review issues (1)");
    h.click("ARC_ROUTE · Proposed option · Covered cells need review");
    h.click("Go to field");
    h.frame(vec![]);
    assert!(status_readable(&h.frame(vec![]), "Filter features (Ctrl+F)").is_some());
    assert!(status_readable(&h.frame(vec![]), "*Routes").is_none());
    h.click("Review issues (1)");
    h.click("Keep source only");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
    h.click("Save");
    table_wait(&mut h);
    let doc = read_table_json(&path);
    assert_eq!(doc["features"][0]["options"].as_array().unwrap().len(), 1);
    assert_eq!(doc["reviews"][0]["status"], "source_only");
    assert!(doc["reviews"][0]["candidate"].is_null());
    assert_ne!(std::fs::read(&path).unwrap(), original);
    h.click("Review issues (0)");
    h.click("Manual lookup");
    h.click("Enter feature value");
    h.frame(vec![egui::Event::Text("0".into())]);
    assert!(status_readable(&h.frame(vec![]), "No matching option").is_some());
    h.key(Key::F1, Modifiers::NONE, None);
    assert!(h.app.help.front_open());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(status_readable(&h.frame(vec![]), "No matching option").is_some());
    assert!(status_readable(&h.frame(vec![]), "*Routes").is_none());
}

#[test]
fn option_table_review_click_cannot_replay_after_preceding_text_change() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1350., 1020.);
    let path = table_routes(&mut h);
    h.click("Review issues (1)");
    h.click("ARC_ROUTE · Proposed option · Covered cells need review");
    h.click("Routes");
    h.key(Key::A, EditUi::ctrl(), None);
    let out = h.frame(vec![]);
    let pos = find_text(&out, "Adopt proposal").expect("review button");
    h.frame(vec![
        egui::Event::Text("Edited".into()),
        egui::Event::PointerMoved(pos),
        table_pointer(pos, true),
        table_pointer(pos, false),
    ]);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (1)").is_some());
    h.key(Key::S, EditUi::ctrl(), None);
    table_wait(&mut h);
    let doc = read_table_json(&path);
    assert_eq!(doc["name"], "Edited");
    assert_eq!(doc["reviews"].as_array().unwrap().len(), 1);
    assert_eq!(doc["features"][0]["options"].as_array().unwrap().len(), 1);
}

#[test]
fn option_table_review_address_base_only_prefills_the_explicit_correction() {
    for (label, expected) in [
        ("Use B6 display HEX → 0x88", "0x88"),
        ("Use B6 stored DEC → 0x58", "0x58"),
    ] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1350., 1020.);
        open_table_tool(&mut h);
        let path = h.temp.0.join("ambiguous.bopt.json");
        let mut t: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json"
        ))
        .unwrap();
        t["features"][0]["segments"][0]["address"] = serde_json::Value::Null;
        t["evidence"][0]["display"] = "$ 88".into();
        t["evidence"][0]["stored"] = serde_json::json!({"number":"88"});
        t["reviews"] = serde_json::json!([{"id":"mapping","batch":"first","evidence":["address"],"target":"arc","column":"mapping","status":"pending","reason":"address","candidate":null}]);
        std::fs::write(&path, serde_json::to_vec(&t).unwrap()).unwrap();
        let before = std::fs::read(&path).unwrap();
        h.app
            .table
            .as_mut()
            .unwrap()
            .selected_file(false, Some(path.clone()));
        table_wait(&mut h);
        h.click("Review issues (1)");
        h.click("ARC_ROUTE · Mapping · Address not confirmed");
        h.click(label);
        h.frame(vec![]);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, expected).is_some());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        // A mapping editor has an independent details scroll area. Verify
        // the real confirmation remains reachable below its advanced fields.
        // Point inside the details viewport, not a clipped Add segment
        // label (visible shapes can extend beyond the scroll clip).
        let pos = status_readable(&out, "Feature width").expect("visible mapping details");
        for _ in 0..12 {
            if find_text(&h.frame(vec![]), "Done").is_some() {
                break;
            }
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -80.),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ]);
            h.frame(vec![]);
        }
        h.click("Done");
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "Review issues (1)").is_some());
        h.click("Review issues (1)");
        h.click("ARC_ROUTE · Mapping · Address not confirmed");
        h.click("Confirm current correction");
        table_wait(&mut h);
        assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
        h.click("Save");
        table_wait(&mut h);
        assert_eq!(
            read_table_json(&path)["features"][0]["segments"][0]["address"],
            expected
        );
    }
}

#[test]
fn option_table_trial_escape_leaves_editor_open() {
    for addr in [false, true] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1350., 1020.);
        let path = table_routes(&mut h);
        let before = std::fs::read(&path).unwrap();
        h.click("Manual lookup");
        if addr { h.click("Address data"); }
        h.click(if addr {"Enter full address value"} else {"Enter feature value"});
        h.frame(vec![egui::Event::Text(if addr {"10".into()} else {"1".into()})]);
        assert!(status_readable(&h.frame(vec![]), "Trial value: 1").is_some());
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(h.app.table.is_some(), "Escape with trial text focused closed the entire editor; address={addr}");
        assert!(status_readable(&h.frame(vec![]), "Leave this table?").is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        h.click("Manual lookup");
    }
}

#[test]
fn option_table_trial_escape_does_not_discard_rejected_name() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1350.,1020.);
    let path=table_routes(&mut h);
    let before=std::fs::read(&path).unwrap();
    h.click("Manual lookup");
    h.click("Routes");h.key(Key::A,EditUi::ctrl(),None);
    h.key(Key::Backspace,Modifiers::NONE,None);
    h.key(Key::Enter,Modifiers::NONE,None);table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]),"Enter a name").is_some());
    h.click("Enter feature value");h.frame(vec![egui::Event::Text("1".into())]);
    assert!(status_readable(&h.frame(vec![]),"Trial value: 1").is_some());
    h.key(Key::Escape,Modifiers::NONE,None);
    let out=h.frame(vec![]);
    assert!(h.app.table.is_some());
    assert!(status_readable(&out,"Enter a name").is_some(),"Escape in trial unexpectedly discarded invalid name draft");
    assert_eq!(std::fs::read(&path).unwrap(),before);
}

#[test]
fn option_table_trial_focus_selection_and_explicit_transfer() {
    for address in [false, true] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1350., 1020.);
        let path = table_routes(&mut h);
        let before = std::fs::read(&path).unwrap();
        h.click("Manual lookup");
        if address { h.click("Address data"); }
        h.click(if address { "Enter full address value" } else { "Enter feature value" });
        h.frame(vec![egui::Event::Text(if address { "10".into() } else { "1".into() })]);
        assert!(status_readable(&h.frame(vec![]), "Trial value: 1").is_some());
        h.key(Key::A, EditUi::ctrl(), None);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Paste("0".into())]);
        assert!(status_readable(&h.frame(vec![]), "Trial value: 0").is_some(), "Help lost text selection");
        h.key(Key::A, EditUi::ctrl(), None);
        h.click("Stacked");
        h.frame(vec![]);
        h.frame(vec![egui::Event::Paste(if address {"10".into()} else {"1".into()})]);
        assert!(status_readable(&h.frame(vec![]), "Trial value: 1").is_some(), "layout lost text selection");
        h.key(Key::F1, Modifiers::NONE, None);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("missing-feature".into())]);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "missing-feature").is_some(), "explicit filter move must supersede Help return");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[test]
fn option_table_help_return_escape_has_one_owner_and_can_close_afterward() {
    // The next Escape after Help exits its text field, not the editor.
    // A third independent Escape can still close a clean Table normally.
    for mode in ["filter", "feature", "address"] {
        let mut h=EditUi::new();
        h.screen=egui::vec2(1350.,1020.);
        let path=table_routes(&mut h);
        let before=std::fs::read(&path).unwrap();
        if mode=="filter" {
            h.key(Key::F,EditUi::ctrl(),None);
            h.frame(vec![egui::Event::Text("ARC".into())]);
        } else {
            h.click("Manual lookup");
            if mode=="address" { h.click("Address data"); }
            h.click(if mode=="address" {"Enter full address value"} else {"Enter feature value"});
            h.frame(vec![egui::Event::Text(if mode=="address" {"10".into()} else {"1".into()})]);
        }
        h.key(Key::F1,Modifiers::NONE,None);
        assert!(h.app.help.front_open());
        h.key(Key::Escape,Modifiers::NONE,None);
        assert!(!h.app.help.front_open());
        h.key(Key::Escape,Modifiers::NONE,None);
        assert!(h.app.table.is_some(),"first editor Escape closes {mode} owner only");
        h.key(Key::Escape,Modifiers::NONE,None);
        h.frame(vec![]);
        assert!(h.app.table.is_none(),"next independent Escape must still close clean {mode} Table");
        assert_eq!(std::fs::read(&path).unwrap(),before);
    }
}

#[test]
fn option_table_trial_help_immediate_escape_keeps_other_rejected_draft() {
    let mut h=EditUi::new(); h.screen=egui::vec2(1350.,1020.);
    let path=table_routes(&mut h);let before=std::fs::read(&path).unwrap();
    h.click("Manual lookup");h.click("Routes");
    h.key(Key::A,EditUi::ctrl(),None);h.key(Key::Backspace,Modifiers::NONE,None);
    h.key(Key::Enter,Modifiers::NONE,None);table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]),"Enter a name").is_some());
    h.click("Enter feature value");h.frame(vec![egui::Event::Text("1".into())]);
    assert!(status_readable(&h.frame(vec![]),"Trial value: 1").is_some());
    h.key(Key::F1,Modifiers::NONE,None);assert!(h.app.help.front_open());
    h.key(Key::Escape,Modifiers::NONE,None);assert!(!h.app.help.front_open());
    // Fresh second Escape, without inserting an idle frame after Help.
    h.key(Key::Escape,Modifiers::NONE,None);
    let out=h.frame(vec![]);
    assert!(h.app.table.is_some(),"second Esc closed table instead of ending trial focus");
    assert!(status_readable(&out,"Enter a name").is_some(),"second Esc after Help discarded the unrelated rejected draft");
    assert_eq!(std::fs::read(&path).unwrap(),before);
}

#[test]
fn option_table_batch_adoption_preserves_selected_source() {
    let mut failures = vec![];
    for (case, label, expected) in [
        ("formula", "F3: Missing", serde_json::json!("missing")),
        (
            "error",
            "F3: Error: #VALUE!",
            serde_json::json!({"error":"#VALUE!"}),
        ),
    ] {
        for method in ["single", "batch", "batch-no-link"] {
            let mut h = EditUi::new();
            h.screen = egui::vec2(1550., 1180.);
            open_table_tool(&mut h);
            let path = h.temp.0.join("table.bopt.json");
            let original = if case == "formula" {
                include_bytes!("../../../../tests/fixtures/option-table/formula.json").as_slice()
            } else {
                include_bytes!("../../../../tests/fixtures/option-table/error.json").as_slice()
            };
            std::fs::write(&path, original).unwrap();
            h.app
                .table
                .as_mut()
                .unwrap()
                .selected_file(false, Some(path.clone()));
            table_wait(&mut h);
            h.click("Review issues (1)");
            let row = "Beacon · Proposed option · Covered cells need review";
            let out = h.frame(vec![]);
            let (_, r, c) = status_texts(&out)
                .into_iter()
                .find(|(s, _, _)| s == row)
                .unwrap();
            assert!(c.contains(r.center()));
            if method.starts_with("batch") {
                let check = egui::pos2(r.left() - 22., r.center().y);
                assert!(c.contains(check));
                status_click(&mut h, check);
                assert!(
                    status_readable(&h.frame(vec![]), "Review batch adoption").is_some(),
                    "Checkbox did not select the proposal"
                );
            }
            h.click(row);
            let pos = find_text(&h.frame(vec![]), "Proposal").unwrap();
            for _ in 0..24 {
                if status_readable(&h.frame(vec![]), "No baseline").is_some() {
                    break;
                }
                h.frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., -65.),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: Modifiers::NONE,
                    },
                ]);
            }
            assert!(status_readable(&h.frame(vec![]), "No baseline").is_some());
            if method != "batch-no-link" {
                h.click("No baseline");
                assert!(status_readable(&h.frame(vec![]), label).is_some());
                h.click(label);
                let out = h.frame(vec![]);
                assert!(!egui::Popup::is_any_open(&h.ctx));
                assert!(
                    status_texts(&out)
                        .iter()
                        .any(|(s, r, c)| s == "F3" && c.contains(r.center()))
                );
                assert!(status_readable(&out, "No baseline").is_none());
            }
            if method.starts_with("batch") {
                h.click("Review batch adoption…");
                let out = h.frame(vec![]);
                let choice = status_texts(&out)
                    .into_iter()
                    .filter(|(s, r, c)| {
                        (s == "F3" || s == "No baseline" || s.contains("Apply 1 selected"))
                            && c.contains(r.center())
                    })
                    .map(|(s, _, _)| s)
                    .collect::<Vec<_>>();
                eprintln!("before confirm {case} {method}: {choice:?}");
                assert!(status_readable(&out, "Confirm batch adoption").is_some());
                h.click("Confirm batch adoption");
            } else {
                h.click("Adopt proposal");
            }
            table_wait(&mut h);
            assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
            let copy = h.temp.0.join("copy.bopt.json");
            h.app
                .table
                .as_mut()
                .unwrap()
                .selected_file(true, Some(copy.clone()));
            table_wait(&mut h);
            assert_eq!(std::fs::read(&path).unwrap(), original);
            let doc = read_table_json(&copy);
            let original_doc = read_table_json(&path);
            assert_eq!(
                doc["features"][0]["options"][0],
                original_doc["features"][0]["options"][0]
            );
            assert!(
                original_doc["baselines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|b| doc["baselines"].as_array().unwrap().contains(b))
            );

            let new = &doc["features"][0]["options"][1];
            assert_eq!(new["name"], "Off");
            assert_eq!(
                new["description"],
                if case == "formula" {
                    ""
                } else {
                    "Reviewed note"
                }
            );
            assert!(doc["reviews"].as_array().unwrap().is_empty());
            let baseline = doc["baselines"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["target"] == new["id"] && b["column"] == "description")
                .map(|b| b["value"].clone());
            eprintln!(
                "after {case} {method}: original unchanged, pending 0, current {}, baseline {baseline:?}",
                new["description"]
            );
            if method == "batch-no-link" {
                assert!(baseline.is_none());
            } else if baseline.as_ref() != Some(&expected) {
                failures.push((case, method));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "explicit source not retained {failures:?}"
    );
}

#[test]
fn option_table_batch_source_choices_survive_switch_and_cancel() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1550., 1180.);
    open_table_tool(&mut h);
    let path = h.temp.0.join("table.bopt.json");
    let bytes = include_bytes!("../../../../tests/fixtures/option-table/two.json");
    std::fs::write(&path, bytes).unwrap();
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(false, Some(path.clone()));
    table_wait(&mut h);
    h.click("Review issues (2)");
    let rows = [
        "Beacon · Proposed option · Covered cells need review",
        "Signal · Proposed option · Covered cells need review",
    ];
    for (row, label) in rows.into_iter().zip(["F3: Missing", "F3: Error: #VALUE!"]) {
        let out = h.frame(vec![]);
        let (_, r, c) = status_texts(&out)
            .into_iter()
            .find(|(s, _, _)| s == row)
            .unwrap();
        let check = egui::pos2(r.left() - 22., r.center().y);
        assert!(c.contains(check));
        status_click(&mut h, check);
        h.click(row);
        let pos = find_text(&h.frame(vec![]), "Proposal").unwrap();
        for _ in 0..24 {
            if status_readable(&h.frame(vec![]), "No baseline").is_some() {
                break;
            }
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -65.),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        h.click("No baseline");
        h.click(label);
    }
    h.click("Review batch adoption…");
    h.click("Cancel batch");
    // Wheel events in the evidence pane can propagate to the window body.
    // Return to the top before checking the pending count or changing rows.
    let pos = status_readable(&h.frame(vec![]), "Selected 2 proposals").unwrap();
    h.frame(vec![
        egui::Event::PointerMoved(pos),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., 600.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        },
    ]);
    for _ in 0..8 {
        h.frame(vec![]);
    }
    assert!(status_readable(&h.frame(vec![]), "Review issues (2)").is_some());
    h.click(rows[0]);
    h.click("Review batch adoption…");
    let out = h.frame(vec![]);
    let (_, r, c) = status_texts(&out)
        .into_iter()
        .find(|(s, _, _)| s == rows[1])
        .unwrap();
    let check = egui::pos2(r.left() - 22., r.center().y);
    assert!(c.contains(check));
    status_click(&mut h, check);
    assert!(status_readable(&h.frame(vec![]), "Confirm batch adoption").is_none());
    status_click(&mut h, check);
    h.click("Review batch adoption…");
    let out = h.frame(vec![]);
    let pos = status_readable(&out, "Source ownership")
        .or_else(|| status_readable(&out, "Proposal"))
        .or_else(|| status_readable(&out, "Verified source"))
        .unwrap();
    for _ in 0..24 {
        if status_texts(&h.frame(vec![]))
            .into_iter()
            .any(|(s, r, c)| s == "F3" && c.contains(r.center()))
        {
            break;
        }
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -65.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    let out = h.frame(vec![]);
    let (_, r, c) = status_texts(&out)
        .into_iter()
        .find(|(s, r, c)| s == "F3" && c.contains(r.center()))
        .unwrap();
    assert!(c.contains(r.center()));
    status_click(&mut h, r.center());
    h.click("No baseline");
    assert!(status_readable(&h.frame(vec![]), "Confirm batch adoption").is_none());
    h.click("No baseline");
    h.click("F3: Missing");
    h.click("Review batch adoption…");
    h.click("Confirm batch adoption");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
    h.click("Undo");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (2)").is_some());
    h.click("Redo");
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "Review issues (0)").is_some());
    let copy = h.temp.0.join("copy.bopt.json");
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(true, Some(copy.clone()));
    table_wait(&mut h);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let doc = read_table_json(&copy);
    let original = read_table_json(&path);
    assert!(doc["reviews"].as_array().unwrap().is_empty());
    for (index, expected) in [
        serde_json::json!("missing"),
        serde_json::json!({"error":"#VALUE!"}),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            doc["features"][index]["options"][0],
            original["features"][index]["options"][0]
        );
        let target = &doc["features"][index]["options"][1]["id"];
        assert!(
            doc["baselines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| &b["target"] == target
                    && b["column"] == "description"
                    && b["value"] == expected)
        );
    }
    assert!(
        original["baselines"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| doc["baselines"].as_array().unwrap().contains(b))
    );
    let mut reopened = EditUi::new();
    open_table_tool(&mut reopened);
    reopened
        .app
        .table
        .as_mut()
        .unwrap()
        .selected_file(false, Some(copy));
    table_wait(&mut reopened);
    assert!(status_readable(&reopened.frame(vec![]), "Review issues (0)").is_some());
}

fn spreadsheet_click(h: &mut EditUi, label: &str) {
    let point =
        find_text(&h.frame(vec![]), "Return to previous Table").unwrap_or(egui::pos2(75., 100.));
    for _ in 0..50 {
        let out = h.frame(vec![]);
        if let Some((_, rect, _)) = status_texts(&out)
            .into_iter()
            .find(|(s, r, c)| s == label && c.contains_rect(*r))
        {
            status_click(h, rect.center());
            return;
        }
        h.frame(vec![
            egui::Event::PointerMoved(point + egui::vec2(0., 160.)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., -80.),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    panic!("spreadsheet action not visible: {label}");
}
fn spreadsheet_wait(h: &mut EditUi) {
    wait_for_source_data(h, |h| {
        h.app.table.as_ref().is_none_or(|e| e.spreadsheet_idle())
    });
    h.frame(vec![]);
    h.frame(vec![]);
}
#[test]
fn option_table_spreadsheet_creates_new_table_and_protects_source() {
    let mut h = EditUi::new();
    open_table_tool(&mut h);
    let path = h.temp.0.join("demo.xlsx");
    let original = include_bytes!("../../../../tests/fixtures/option-table/demo.xlsx");
    std::fs::write(&path, original).unwrap();
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_spreadsheet(Some(path.clone()));
    spreadsheet_wait(&mut h);
    assert!(h.app.table.as_ref().unwrap().spreadsheet_active());
    h.app
        .table
        .as_mut()
        .unwrap()
        .spreadsheet_set_area(0, 1, 2, 3, 1, 6);
    h.frame(vec![]);
    h.click("Inspect range");
    spreadsheet_wait(&mut h);
    spreadsheet_click(&mut h, "Preview extraction");
    spreadsheet_wait(&mut h);
    let t = h
        .app
        .table
        .as_ref()
        .unwrap()
        .spreadsheet_result()
        .expect("preview");
    assert_eq!(t.features.len(), 1);
    assert_eq!(t.features[0].options.len(), 2);
    assert_eq!(t.features[0].options[1].name, "Loud");
    spreadsheet_click(&mut h, "Confirm this batch and formula caches");
    spreadsheet_click(&mut h, "Finish new Table");
    spreadsheet_wait(&mut h);
    assert!(!h.app.table.as_ref().unwrap().spreadsheet_active());
    // The imported source cannot become an output even if explicitly named.
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(true, Some(path.clone()));
    table_wait(&mut h);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let to = h.temp.0.join("out.bopt.json");
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_file(true, Some(to.clone()));
    table_wait(&mut h);
    assert_eq!(
        read_table_json(&to)["features"][0]["options"][1]["name"],
        "Loud"
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn option_table_spreadsheet_cancel_keeps_old_draft_and_background_document() {
    let mut h = EditUi::new();
    h.open("background.bin", &[0, 1], false);
    let version = h.tab().content_version();
    let selection = h.tab().position.selection;
    let steps = h.app.ws.history_summary().steps;
    open_table_tool(&mut h);
    h.click("New blank");
    h.frame(vec![]);
    table_text(&mut h, "Untitled", "Kept");
    h.key(Key::Enter, Modifiers::NONE, None);
    table_wait(&mut h);
    let path = h.temp.0.join("demo.xlsx");
    std::fs::write(
        &path,
        include_bytes!("../../../../tests/fixtures/option-table/demo.xlsx"),
    )
    .unwrap();
    h.app
        .table
        .as_mut()
        .unwrap()
        .selected_spreadsheet(Some(path));
    spreadsheet_wait(&mut h);
    h.app
        .table
        .as_mut()
        .unwrap()
        .spreadsheet_set_area(0, 1, 2, 3, 1, 6);
    h.frame(vec![]);
    h.click("Inspect range");
    spreadsheet_wait(&mut h);
    spreadsheet_click(&mut h, "Preview extraction");
    spreadsheet_wait(&mut h);
    assert!(h.app.table.as_ref().unwrap().spreadsheet_result().is_some());
    h.key(Key::S, EditUi::ctrl(), None);
    h.key(Key::Z, EditUi::ctrl(), None);
    h.key(Key::W, EditUi::ctrl(), None);
    spreadsheet_wait(&mut h);
    assert!(!h.app.table.as_ref().unwrap().spreadsheet_active());
    assert!(status_readable(&h.frame(vec![]), "*Kept").is_some());
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.tab().position.selection, selection);
    assert_eq!(h.app.ws.history_summary().steps, steps);
    h.key(Key::Z, EditUi::ctrl(), None);
    table_wait(&mut h);
    assert!(status_readable(&h.frame(vec![]), "*Untitled").is_some());
}

fn option_panel_confirm(h: &mut EditUi) {
    h.frame(vec![]);
    assert!(h.app.option_panel.test_draft());
    h.app.option_panel.test_file_start("0");
    h.click("Preview");
    wait_for_source_data(h, |h| h.app.option_panel.test_prepared());
    wait_for_source_data(h, |h|h.app.option_panel.test_preview_ready(&h.app.ws));
    // Give a native-read equivalent worker a chance to fetch the preview.
    for _ in 0..4 {h.frame(vec![]);}
    h.click("Apply for this session");
    h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft());
}

#[test]
fn option_panel_applies_editor_snapshot_and_restores_draft() {
    let mut h=EditUi::new();
    let id=h.open("routes.bin",&[0x10,0],false);
    let initial=h.tab().position.selection;
    let source=table_routes(&mut h);
    table_text(&mut h,"Routes","My Routes");
    h.click("View in current BIN");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    assert!(h.app.table.is_none() && h.app.parked_table.is_some());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
    assert_eq!(h.app.ws.active,Some(id));
    assert_eq!(h.tab().position.selection,initial);
    assert_eq!(h.app.ws.history_summary().steps,0);
    // BIN edits and Undo are independent of the parked draft.
    h.click("10");
    h.typing(Key::Num0,"0");
    h.typing(Key::Num0,"0");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("0"));
    h.key(Key::Z,EditUi::ctrl(),None);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
    open_table_tool(&mut h);
    assert!(status_readable(&h.frame(vec![]),"*My Routes").is_some() || status_readable(&h.frame(vec![]),"My Routes").is_some());
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(source).unwrap()).unwrap()["name"],"Routes");
}

#[test]
fn option_panel_loads_independently_and_rejects_other_document() {
    let mut h=EditUi::new();
    let id=h.open("routes.bin",&[0x10],false);
    let file=h.temp.0.join("routes.bopt.json");
    std::fs::write(&file,include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting=true;
    h.app.option_panel.tab=true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    assert!(h.app.table.is_none());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
    let other=h.open("other.bin",&[0],false);
    assert_ne!(id,other);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    assert_eq!(h.app.option_panel.test_count(),1);
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.click("Cancel");
    h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_count(),1);
}

#[test]
fn option_panel_layout_suggestions_are_explicit_history_steps() {
    let mut h=EditUi::new();
    let path=table_routes(&mut h);
    h.click("Suggested layouts…");
    h.frame(vec![]);
    h.app.table.as_mut().unwrap().test_suggestion_start("0");
    h.click("Remember in Table");
    table_wait(&mut h);
    assert_eq!(h.app.table.as_ref().unwrap().test_suggestion_count(),1);
    h.key(Key::Z,EditUi::ctrl(),None);table_wait(&mut h);
    assert_eq!(h.app.table.as_ref().unwrap().test_suggestion_count(),0);
    h.key(Key::Y,EditUi::ctrl(),None);table_wait(&mut h);
    assert_eq!(h.app.table.as_ref().unwrap().test_suggestion_count(),1);
    h.click("Save");table_wait(&mut h);
    let value:serde_json::Value=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(value["layouts"][0]["file_start"],"0x0");
    h.click("Suggested layouts…");h.frame(vec![]);
    h.click("Remove suggestion");table_wait(&mut h);
    assert_eq!(h.app.table.as_ref().unwrap().test_suggestion_count(),0);
    h.key(Key::Z,EditUi::ctrl(),None);table_wait(&mut h);
    assert_eq!(h.app.table.as_ref().unwrap().test_suggestion_count(),1);
}

#[test]
fn option_panel_protects_stale_table_confirmation_and_wrong_kind() {
    let mut h=EditUi::new();
    h.open("current.bin",&[0x10],false);
    let file=h.temp.0.join("routes.bopt.json");
    let fixture=include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json");
    std::fs::write(&file,fixture).unwrap();
    h.app.inspecting=true;h.app.option_panel.tab=true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.app.option_panel.test_file_start("0");
    h.click("Preview");wait_for_source_data(&mut h,|h|h.app.option_panel.test_prepared());
    std::fs::write(&file,b"bad").unwrap();
    h.click("Apply for this session");
    assert!(h.app.option_panel.test_draft());
    assert_eq!(h.app.option_panel.test_count(),0);
    h.click("Cancel");
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|!h.app.option_panel.test_loading());
    assert!(h.app.option_panel.test_message(Lang::En).is_some());
    assert_eq!(h.app.option_panel.test_count(),0);
    std::fs::write(&file,fixture).unwrap();
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    assert!(h.app.option_panel.test_message(Lang::En).is_none());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
}

#[test]
fn option_panel_reads_read_only_bin_without_editing_or_losing_selection() {
    let mut h=EditUi::new();
    let bin=h.temp.0.join("readonly.bin");
    h.open("readonly.bin",&[0x10,0x20],true);
    let selected=h.tab().position.selection;
    let file=h.temp.0.join("routes.bopt.json");
    std::fs::write(&file,include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting=true;h.app.option_panel.tab=true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_value(&h.app.ws,"arc").as_deref()==Some("1"));
    assert_eq!(h.tab().position.selection,selected);
    assert_eq!(std::fs::read(bin).unwrap(),[0x10,0x20]);
    h.screen=egui::vec2(680.,440.);
    h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
    assert_eq!(h.tab().position.selection,selected);
    assert_eq!(h.app.ws.history_summary().steps,0);
}

#[test]
fn option_panel_rejects_low_budget_and_switch_back_confirmation() {
    let mut h=EditUi::new();
    let a=h.open("a.bin",&[0x10,0],false);
    let b=h.open("b.bin",&[0],false);
    h.app.ws.switch(a);
    h.frame(vec![]);
    let file=h.temp.0.join("routes.bopt.json");
    std::fs::write(&file,include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting=true;h.app.option_panel.tab=true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.app.option_panel.test_file_start("0");
    h.app.option_panel.test_limit(1);
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft_error());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
    h.app.option_panel.test_limit(256<<20);
    h.click("Cancel");
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.app.option_panel.test_file_start("0");
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_prepared());
    h.app.ws.switch(b);
    h.app.ws.switch(a);
    h.frame(vec![]);
    // Even the original document at the original revision is a new intent.
    h.click("Apply for this session");
    assert!(h.app.option_panel.test_draft());
    h.click("Cancel");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
}

#[test]
fn option_panel_requires_reconfirmation_after_insert_and_undo() {
    let mut h=EditUi::new();
    h.open("resize.bin",&[0x10,0],false);
    let file=h.temp.0.join("routes.bopt.json");
    std::fs::write(&file,include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting=true;h.app.option_panel.tab=true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    h.click("Edit");h.click("Append at EOF");h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA".into())]);
    h.click("Insert 1 Byte");
    phase3b_wait(&mut h,|h|h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    assert_eq!(h.tab().position.bounds.len(),3);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    h.key(Key::Z,EditUi::ctrl(),None);
    assert_eq!(h.tab().position.bounds.len(),2);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    h.click("Confirm layout again");option_panel_confirm(&mut h);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
}

#[test]
fn option_panel_waiting_cancels_only_its_own_intent() {
    use std::sync::atomic::{AtomicBool,Ordering};
    let mut h=EditUi::new();
    h.open("routes.bin",&[0x10,0],false);
    let file=h.temp.0.join("routes.bopt.json");
    std::fs::write(&file,include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting=true;h.app.option_panel.tab=true;
    // A completed, not-yet-adopted worker still owns the shared lane.
    let called=std::sync::Arc::new(AtomicBool::new(false));
    let witness=called.clone();
    let mut incumbent=h.app.ws.table_edit(&h.ctx,move|cancel|{
        witness.store(true,Ordering::SeqCst);
        !cancel()
    }).unwrap();
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    h.frame(vec![]);
    assert!(h.app.option_panel.test_waiting());
    h.click("Stop waiting");
    assert!(!h.app.option_panel.test_waiting());
    assert!(!incumbent.cancelling());
    wait_for_source_data(&mut h,|_|called.load(Ordering::SeqCst));
    loop { if let Some(result)=incumbent.poll(&mut h.app.ws) {assert!(matches!(result,Ok(crate::workspace::option_table::Done::Edit(true))));break;} std::thread::yield_now(); }
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.app.option_panel.test_file_start("0");
    let mut incumbent=h.app.ws.table_edit(&h.ctx,move|cancel|!cancel()).unwrap();
    h.click("Preview");
    assert!(h.app.option_panel.test_waiting());
    assert!(!h.app.option_panel.test_prepared());
    loop { if let Some(result)=incumbent.poll(&mut h.app.ws) {assert!(matches!(result,Ok(crate::workspace::option_table::Done::Edit(true))));break;} std::thread::yield_now(); }
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_prepared());
    h.click("Apply for this session");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
}

#[test]
fn option_panel_current_editor_can_save_twice_and_shows_layout_and_choice_details() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1600.,1100.);
    h.open("routes.bin",&[0x10,0],false);
    let path=table_routes(&mut h);
    // The public Routes fixture has no active choice description/custom value;
    // enter those values in an isolated copy then reload it.
    let mut raw:serde_json::Value=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    raw["fields"]=serde_json::json!([{"id":"zone","title":"Zone","level":"option"}]);
    raw["features"][0]["options"][0]["description"]="North option description".into();
    raw["features"][0]["options"][0]["extra"]=serde_json::json!({"zone":"Harbor"});
    std::fs::write(&path,serde_json::to_vec(&raw).unwrap()).unwrap();
    h.app.table.as_mut().unwrap().selected_file(false,Some(path.clone()));
    table_wait(&mut h);
    h.click("View in current BIN");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"0x8C3D").is_some());
    assert!(status_readable(&frame,"BIN Byte 0x0").is_some());
    assert!(status_readable(&frame,"LE").is_some());
    assert!(status_readable(&frame,"North option description").is_some());
    assert!(status_readable(&frame,"Harbor").is_some());
    open_table_tool(&mut h);
    for (old,new) in [("Routes","Routes revised"),("Routes revised","Routes second")] {
        let frame=h.frame(vec![]);
        let field=*find_texts(&frame,old).last().expect("foreground Table name field");
        status_click(&mut h,field);
        h.key(Key::A,EditUi::ctrl(),None);
        h.frame(vec![egui::Event::Text(new.into())]);
        h.key(Key::S,EditUi::ctrl(),None);
        table_wait(&mut h);
        let val:serde_json::Value=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let frame=h.frame(vec![]);
        assert_eq!(val["name"],new,"visible status: {:?}",status_texts(&frame).iter().map(|(s,_,_)|s).collect::<Vec<_>>());
    }
    // Save does not replace the previously applied version.
    assert!(h.app.option_panel.test_count()==1);
}

#[test]
fn option_panel_saved_definition_reopens_after_close_without_replacing_snapshot() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1600.,1100.);
    h.open("routes.bin",&[0x10,0],false);
    let path=table_routes(&mut h);
    h.click("View in current BIN");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    open_table_tool(&mut h);
    let frame=h.frame(vec![]);
    status_click(&mut h,*find_texts(&frame,"Routes").last().unwrap());
    h.key(Key::A,EditUi::ctrl(),None);
    h.frame(vec![egui::Event::Text("Revised".into())]);
    h.key(Key::S,EditUi::ctrl(),None);
    table_wait(&mut h);
    h.key(Key::W,EditUi::ctrl(),None);
    table_wait(&mut h);
    assert!(h.app.table.is_none());
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"Updated Table available").is_some());
    assert!(status_readable(&frame,"North arc").is_some());
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()["name"],"Revised");
    for _ in 0..2 {
        h.click("Open Table editor");
        table_wait(&mut h);
        let frame=h.frame(vec![]);
        assert!(status_readable(&frame,"Option Table · Revised").is_some());
        assert!(status_readable(&frame,"View in current BIN").is_some());
        assert!(status_readable(&frame,"Create or open a definition").is_none());
        h.key(Key::W,EditUi::ctrl(),None);
        table_wait(&mut h);
        assert!(h.app.table.is_none());
    }
    assert!(status_readable(&h.frame(vec![]),"Updated Table available").is_some());
    h.click("Open Table editor");table_wait(&mut h);
    h.click("View in current BIN");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"Updated Table available").is_none());
    assert!(status_readable(&frame,"Revised").is_some());
}

#[test]
fn option_panel_discarded_draft_is_not_restored_as_saved_editor() {
    let mut h=EditUi::new();h.screen=egui::vec2(1600.,1100.);
    h.open("routes.bin",&[0x10,0],false);
    let path=table_routes(&mut h);
    table_text(&mut h,"Routes","Draft only");
    h.click("View in current BIN");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    assert!(status_readable(&h.frame(vec![]),"Unsaved snapshot").is_some());
    open_table_tool(&mut h);
    h.key(Key::W,EditUi::ctrl(),None);
    table_wait(&mut h);
    h.click("Discard and continue");
    table_wait(&mut h);
    assert!(h.app.table.is_none() && h.app.parked_table.is_none());
    assert!(status_readable(&h.frame(vec![]),"Draft only").is_some()); // snapshot remains explicitly applied
    h.click("Open Table editor");table_wait(&mut h);
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"Option Table · Routes").is_some());
    assert!(status_readable(&frame,"*Draft only").is_none());
    assert!(status_readable(&frame,"View in current BIN").is_some());
    assert_eq!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()["name"],"Routes");
}

// Read-only view refresh can schedule its worker in the next rendered
// frame. Being idle before that frame is not proof that a Table job can
// start. Keep these waits local to the ordinary (not intentionally busy)
// read-only verification test.
fn option_panel_readonly_wait(h: &mut EditUi, stage: &str, ready: impl Fn(&EditUi) -> bool) {
    let end=std::time::Instant::now()+Duration::from_secs(10);
    while !ready(h) {
        h.frame(vec![]);
        assert!(std::time::Instant::now()<end,
            "{stage}: source not ready (view={}, busy={}, table_ready={}, source_error={:?}, panel_message={:?}, draft_error={})",
            h.tab().view.is_some(),h.app.ws.busy(),h.app.ws.table_ready(),
            h.tab().error.as_ref().map(|e|e.get(Lang::En)),
            h.app.option_panel.test_message(Lang::En),
            h.app.option_panel.test_draft_error());
    }
}
fn option_panel_readonly_source_ready(h:&EditUi)->bool {
    h.tab().view.is_some() && h.app.ws.table_ready() &&
        h.tab().error.is_none() && !h.tab().has_external_notice()
}
fn option_panel_readonly_wait_ready(h:&mut EditUi,stage:&str) {
    h.frame(vec![]);
    option_panel_readonly_wait(h,&format!("{stage}: workspace and visible view"),|h|{
        assert!(h.tab().error.is_none() && !h.tab().has_external_notice(),
            "{stage}: unhealthy source: {:?}",
            h.tab().error.as_ref().map(|e|e.get(Lang::En)));
        option_panel_readonly_source_ready(h)
    });
}
fn option_panel_readonly_load(h:&mut EditUi, path:std::path::PathBuf, stage:&str) {
    option_panel_readonly_wait_ready(h,stage);
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,path);
    option_panel_readonly_wait(h,&format!("{stage}: load result"),|h|{
        let draft=h.app.option_panel.test_draft();
        assert!(draft || h.app.option_panel.test_loading(),
            "{stage}: Table load ended without draft: {:?}", h.app.option_panel.test_message(Lang::En));
        draft
    });
}
fn option_panel_readonly_preview(h:&mut EditUi,stage:&str,mapped:bool) {
    option_panel_readonly_wait_ready(h,stage);
    assert!(h.app.option_panel.test_draft(),"{stage}: expected layout draft");
    h.click("Preview");
    option_panel_readonly_wait(h,&format!("{stage}: prepared index"),|h|{
        assert!(h.app.option_panel.test_draft() && !h.app.option_panel.test_draft_error(),
            "{stage}: Preview was rejected");
        h.app.option_panel.test_prepared()
    });
    if mapped {
        option_panel_readonly_wait(h,&format!("{stage}: preview bytes"),|h|{
            assert!(h.tab().error.is_none() && !h.tab().has_external_notice(),
                "{stage}: mapped preview read failed: {:?}",h.tab().error.as_ref().map(|e|e.get(Lang::En)));
            h.app.option_panel.test_preview_ready(&h.app.ws)
        });
    }
}
fn option_panel_readonly_confirm(h:&mut EditUi,stage:&str) {
    h.app.option_panel.test_file_start("0");
    option_panel_readonly_preview(h,stage,true);
    h.click("Apply for this session");
    h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft(),"{stage}: Apply did not complete");
    option_panel_readonly_wait(h,&format!("{stage}: live value"),|h|{
        assert!(h.tab().error.is_none() && !h.tab().has_external_notice(),
            "{stage}: source failed after Apply: {:?}",h.tab().error.as_ref().map(|e|e.get(Lang::En)));
        h.app.option_panel.test_value(&h.app.ws,"arc").as_deref()==Some("1")
    });
}

#[test]
fn option_panel_final_readonly_verification_retires_previous_values() {
    let mut h=EditUi::new();h.screen=egui::vec2(1600.,1100.);
    let path=h.temp.0.join("readonly.bin");
    h.open("readonly.bin",&[0x10,0x20],true);
    let table=h.temp.0.join("ro.bopt.json");
    std::fs::write(&table,include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting=true;h.app.option_panel.tab=true;
    option_panel_readonly_load(&mut h,table.clone(),"initial Table load");
    option_panel_readonly_confirm(&mut h,"initial mapped Preview and Apply");
    // A normal viewport read diagnostic also revokes the Option epoch.
    // This is a controlled diagnostic; the separate real truncation below
    // exercises final source verification without a read request.
    let id=h.app.ws.active.unwrap();
    h.app.ws.read_failed(id, "controlled read error".into(),false);
    h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    let key=h.app.ws.retry_key().unwrap();
    h.app.ws.retry_read(key);
    option_panel_readonly_wait_ready(&mut h,"viewport Retry");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    h.click("Confirm layout again");
    option_panel_readonly_confirm(&mut h,"reconfirm after Retry");
    // Healthy cancellation does not invalidate current snapshot.
    h.click("Confirm layout again");h.click("Cancel");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc").as_deref(),Some("1"));
    // New definition has an unmapped feature, so Preview performs no reads.
    let mut raw:serde_json::Value=serde_json::from_slice(&std::fs::read(&table).unwrap()).unwrap();
    raw["name"]="Other".into();
    raw["layouts"]=serde_json::json!([{"space":"stage","first":"0x99","last":"0x99","file_start":"0x0","step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]);
    let other=h.temp.0.join("other.bopt.json");
    std::fs::write(&other,serde_json::to_vec(&raw).unwrap()).unwrap();
    option_panel_readonly_load(&mut h,other,"unmapped Table load");
    option_panel_readonly_preview(&mut h,"unmapped Preview",false);
    std::fs::write(&path,[]).unwrap();
    h.click("Apply for this session");h.frame(vec![]);
    assert!(h.tab().error.is_some() || h.tab().has_external_notice());
    h.click("Cancel");h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    assert!(status_readable(&h.frame(vec![]),"North arc").is_none());
    if let Some(key)=h.app.ws.retry_key(){h.app.ws.retry_read(key);}
    for _ in 0..4 {h.frame(vec![]);}
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
    // Another document does not adopt or revive the rejected association.
    h.open("different.bin",&[0],false);
    h.click("readonly.bin");h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"arc"),None);
}

// Synthetic exact physical-source examples, independent of spreadsheet inference.
fn navigation_table(h: &mut EditUi, features: serde_json::Value, layouts: serde_json::Value) -> std::path::PathBuf {
    let path = h.temp.0.join("navigation.bopt.json");
    let table = serde_json::json!({
        "kind":"option_table", "format_version":1, "name":"Navigation",
        "spaces":[{"id":"stage","unit":"byte","valid_bits":8}], "fields":[],
        "features":features, "regions":[], "batches":[], "evidence":[], "reviews":[],
        "baselines":[], "removals":[], "layouts":layouts
    });
    std::fs::write(&path, serde_json::to_vec(&table).unwrap()).unwrap();
    path
}

fn navigation_feature(id: &str, name: &str, address: &str, bits: &[u8], value: &str, choice: &str) -> serde_json::Value {
    serde_json::json!({
        "id":id,"name":name,"description":"","width":bits.len(),
        "segments":[{"space":"stage","address":address,"source_bits":bits,
            "target_bits":(0..bits.len()).rev().collect::<Vec<_>>()}],
        "options":[{"id":format!("{id}_choice"),"name":choice,"description":"",
            "rule":{"raw":value,"kind":"exact","bits":value},"extra":{},"evidence":[]}],
        "extra":{},"evidence":[]
    })
}

fn navigation_load(h: &mut EditUi, path: std::path::PathBuf) {
    h.app.inspecting = true;
    h.app.option_panel.tab = true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,path);
    wait_for_source_data(h, |h| h.app.option_panel.test_draft());
    h.click("Preview");
    wait_for_source_data(h, |h| h.app.option_panel.test_prepared());
    h.click("Apply for this session");
    h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft());
}

#[test]
fn option_navigation_preview_add_locate_and_fixed_bookmark() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1920.,1080.);
    let mut data = [0u8;34];
    data[30] = 0xc9;
    data[31] = 0x04;
    let id = h.open("venue.bin", &data, false);
    let mut venue=navigation_feature("venue","VENUE","0x8CE7",&[5,4,3],"000","Coral");
    venue["options"].as_array_mut().unwrap().push(serde_json::json!({"id":"amber","name":"Amber","description":"","rule":{"raw":"001","kind":"exact","bits":"001"},"extra":{},"evidence":[]}));
    let features=serde_json::json!([venue]);
    let layouts = serde_json::json!([{"space":"stage","first":"0x8CE0","last":"0x8CE8",
        "file_start":"0x10","step":1,"stride":2,"bytes":2,"endian":"BE","lsb":0}]);
    let path = navigation_table(&mut h,features,layouts);
    h.app.ws.active_tab_mut().unwrap().position.choose_range(ByteRange::from_len(1,3).unwrap(),10);
    let initial = h.tab().position.selection;
    let version = h.tab().content_version();
    navigation_load(&mut h,path.clone());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("000"));
    h.click("VENUE · 000 → Coral");
    assert_eq!(h.tab().position.selection,initial);
    h.click("Add Byte bookmark");
    h.click("Confirm add");
    assert_eq!(h.tab().position.selection,initial);
    let src = h.tab().path.clone();
    assert_eq!(h.app.ws.bookmarks.marks(id,src.as_deref()).unwrap().get(&31).map(String::as_str),Some("VENUE"));
    assert_eq!(h.app.ws.bookmarks.marks(id,src.as_deref()).unwrap().len(),1);
    // Existing named or unnamed bookmark must never be toggled or replaced.
    h.app.ws.bookmarks.set(id,src.as_deref(),31,Some(String::new()));
    h.click("Add Byte bookmark");
    assert!(status_readable(&h.frame(vec![]),"Unnamed bookmark").is_some());
    h.click("Cancel");
    assert_eq!(h.app.ws.bookmarks.marks(id,src.as_deref()).unwrap().get(&31).map(String::as_str),Some(""));
    for unit in [AddressUnit::Byte,AddressUnit::TwoBytes,AddressUnit::FourBytes] {
        h.app.ws.active_tab_mut().unwrap().set_address_unit(unit);
        h.click("Locate");
        assert_eq!(h.tab().position.selection.unwrap().cursor,31);
        assert_eq!(h.tab().position.selection.unwrap().anchor,31);
    }
    assert_eq!(h.tab().content_version(),version);
    assert_eq!(h.app.ws.history_summary().steps,0);
    // Reverse lookup excludes other bytes in a storage unit. Then remap to
    // LE: same logical feature now belongs to the low byte at 0x1E.
    h.click("C9");
    assert!(status_readable(&h.frame(vec![]),"No matching features").is_some());
    h.click("Confirm layout again");
    h.click("LE");
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_prepared());
    h.click("Apply for this session");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("001"));
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor,30);
    assert_eq!(h.app.ws.bookmarks.marks(id,src.as_deref()).unwrap().keys().copied().collect::<Vec<_>>(),vec![31]);
    // Disassociation does not move the saved mark.
    h.click("Unload");
    h.app.ws.active_tab_mut().unwrap().position.choose(0,false,10);
    h.app.focus_grid = true;
    h.frame(vec![]);
    h.key(Key::F2,Modifiers::NONE,None);
    assert_eq!(h.tab().position.selection.unwrap().cursor,31);
    assert_eq!(std::fs::read(src.unwrap()).unwrap(),data);
}

#[test]
fn option_navigation_reverse_and_partial_source() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    h.open("bits.bin",&[0xa8,0x08],false);
    let mut banner=navigation_feature("banner","BANNER","0x8C12",&[3,2],"110","Combined");
    banner["width"]=3.into();
    banner["segments"].as_array_mut().unwrap().push(serde_json::json!({"space":"stage","address":"0x8C13","source_bits":[5],"target_bits":[2]}));
    let path=navigation_table(&mut h,serde_json::json!([
        navigation_feature("aura","AURA_HINT","0x8C11",&[5],"1","Moonbow"),
        navigation_feature("dome","DOME_TINT","0x8C11",&[3,2],"10","Cobalt"),
        navigation_feature("lantern","LANTERN","0x8C11",&[7],"1","Mica"),
        banner
    ]),serde_json::json!([{"space":"stage","first":"0x8C11","last":"0x8C13","file_start":"0x0",
        "step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    navigation_load(&mut h,path);
    h.click("·");
    assert_eq!(h.tab().position.selection.unwrap().cursor,0);
    h.key(Key::F10,Modifiers::SHIFT,None);
    assert!(egui::Popup::is_any_open(&h.ctx));
    h.click("View this Byte’s Option");
    h.click("A8");
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"Moonbow").is_some());
    assert!(status_readable(&frame,"Cobalt").is_some());
    assert!(status_readable(&frame,"Mica").is_some());
    h.app.ws.active_tab_mut().unwrap().position.choose_range(ByteRange::from_len(0,2).unwrap(),10);
    h.frame(vec![]);
    let selected=h.tab().position.selection;
    h.open_context("A8");
    h.click("View this Byte’s Option");
    assert_eq!(h.tab().position.selection,selected);
    h.click("Bit 3");
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"Cobalt").is_some());
    assert!(status_readable(&frame,"Moonbow").is_none());
    h.click("Bit 0");
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"No matching features").is_some());
    h.click("Clear byte filter");
    h.click("AURA_HINT · 1 → Moonbow");
    let unchanged=h.tab().position.selection;
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("aura"));
    h.key(Key::ArrowDown,Modifiers::NONE,None);
    assert_eq!(h.tab().position.selection,unchanged);
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("dome"));
    h.key(Key::Enter,Modifiers::NONE,None);
    assert_eq!(h.tab().position.selection.unwrap().cursor,0);
    assert_eq!(h.tab().position.selection.unwrap().anchor,0);
    h.click("08");
    h.click("Clear byte filter");
    h.time += 1.;
    h.click("LANTERN · 1 → Mica");
    assert_eq!(h.tab().position.selection.unwrap().cursor,1);
    h.click("LANTERN · 1 → Mica");
    assert_eq!(h.tab().position.selection.unwrap().cursor,0);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"banner").as_deref(),Some("?10"));
    h.click("BANNER · ?10 · Unconfirmed or incomplete data");
    let initial=h.tab().position.selection;
    let frame=h.frame(vec![]);
    assert!(status_readable(&frame,"Byte 0x1").is_some());
    // The incomplete function cannot contribute a located byte or bookmark.
    h.click("Locate");
    assert_eq!(h.tab().position.selection,initial);
    h.click("Add Byte bookmark");
    assert!(!h.app.option_panel.modal());
    assert_eq!(h.tab().cell(0),Cell::Data(0xa8));
}

#[test]
fn option_navigation_held_actions_and_readonly_bookmark_revalidation() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    let other=h.open("other.bin",&[0,0],false);
    let id=h.open("readonly.bin",&[0,0xa8],true);
    let path=navigation_table(&mut h,serde_json::json!([
        navigation_feature("aura","AURA_HINT","0x8C11",&[5],"1","Moonbow")
    ]),serde_json::json!([{"space":"stage","first":"0x8C11","last":"0x8C11","file_start":"0x1",
        "step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    h.app.inspecting=true;h.app.option_panel.tab=true;
    option_panel_readonly_load(&mut h,path,"readonly navigation");
    option_panel_readonly_preview(&mut h,"readonly navigation",true);
    h.click("Apply for this session");
    option_panel_readonly_wait(&mut h,"readonly value",|h|h.app.option_panel.test_value(&h.app.ws,"aura").as_deref()==Some("1"));
    let init=h.tab().position.selection;
    let frame=h.frame(vec![]);
    let button=find_text(&frame,"Locate").unwrap();
    let event=|pressed|egui::Event::PointerButton{pos:button,button:egui::PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
    h.frame(vec![egui::Event::PointerMoved(button),event(true)]);
    h.app.ws.switch(other);h.frame(vec![]);
    h.app.ws.switch(id);h.frame(vec![]);
    h.frame(vec![event(false)]);
    assert_eq!(h.tab().position.selection,init);
    option_panel_readonly_wait(&mut h,"readonly value refresh",|h|h.app.option_panel.test_value(&h.app.ws,"aura").as_deref()==Some("1"));
    h.click("Add Byte bookmark");
    let src=h.tab().path.clone();
    assert!(h.app.option_panel.modal());
    h.app.ws.bookmarks.set(id,src.as_deref(),1,Some("existing".into()));
    assert!(status_readable(&h.frame(vec![]),"existing").is_some());
    h.click("Confirm add");
    assert_eq!(h.app.ws.bookmarks.marks(id,src.as_deref()).unwrap().get(&1).map(String::as_str),Some("existing"));
    h.click("Cancel");
    h.app.ws.bookmarks.set(id,src.as_deref(),1,None);
    h.click("Add Byte bookmark");
    h.click("Confirm add");
    assert_eq!(h.app.ws.bookmarks.marks(id,src.as_deref()).unwrap().get(&1).map(String::as_str),Some("AURA_HINT"));
    assert_eq!(h.tab().position.selection,init);
    assert_eq!(h.app.ws.history_summary().steps,0);
    assert_eq!(std::fs::read(src.as_ref().unwrap()).unwrap(),[0,0xa8]);
    // Confirm intent must not survive leaving and returning to the same tab.
    h.app.ws.bookmarks.set(id,src.as_deref(),1,None);
    h.click("Add Byte bookmark");
    h.app.ws.switch(other);h.frame(vec![]);
    h.app.ws.switch(id);h.frame(vec![]);
    assert!(!h.app.option_panel.modal());
    assert!(h.app.ws.bookmarks.marks(id,src.as_deref()).is_none_or(|m|m.is_empty()));
    option_panel_readonly_wait(&mut h,"readonly refresh after stale confirmation",|h|h.app.option_panel.test_value(&h.app.ws,"aura").as_deref()==Some("1"));
    h.click("Add Byte bookmark");
    let pos=find_text(&h.frame(vec![]),"Confirm add").unwrap();
    // Actual source truncation while the confirmation is on screen.
    std::fs::write(src.as_ref().unwrap(),[0]).unwrap();
    let event=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
    h.frame(vec![egui::Event::PointerMoved(pos),event(true)]);
    h.frame(vec![event(false)]);
    assert!(h.app.ws.bookmarks.marks(id,src.as_deref()).is_none_or(|m|m.is_empty()));
    assert_eq!(std::fs::read(src.unwrap()).unwrap(),[0]);
}

#[test]
fn option_navigation_complete_sources_choose_the_physical_byte() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    h.open("banner.bin",&[0x08,0x20],false);
    let mut banner=navigation_feature("banner","BANNER","0x919F",&[3,2],"110","Combined");
    banner["width"]=3.into();
    banner["segments"].as_array_mut().unwrap().push(serde_json::json!({"space":"stage","address":"0x91A0","source_bits":[5],"target_bits":[2]}));
    let path=navigation_table(&mut h,serde_json::json!([banner]),serde_json::json!([
        {"space":"stage","first":"0x919F","last":"0x91A0","file_start":"0x0","step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}
    ]));
    navigation_load(&mut h,path);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"banner").as_deref(),Some("110"));
    h.click("Byte 0x1 [5]");
    assert_eq!(h.tab().position.selection.unwrap().cursor,0);
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor,1);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"banner").as_deref(),Some("110"));
    h.click("Byte 0x0 [3,2]");
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor,0);
    h.open("high.bin",&[0x6c,0xa9],false);
    let path=navigation_table(&mut h,serde_json::json!([navigation_feature("high","HIGH","0x100",&[7,6,5],"010","High example")]),serde_json::json!([
        {"space":"stage","first":"0x100","last":"0x100","file_start":"0x0","step":1,"stride":2,"bytes":2,"endian":"LE","lsb":2}
    ]));
    let mut raw:serde_json::Value=serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    raw["spaces"][0]["valid_bits"]=14.into();
    std::fs::write(&path,serde_json::to_vec(&raw).unwrap()).unwrap();
    navigation_load(&mut h,path);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"high").as_deref(),Some("010"));
    h.click("Byte 0x1 [1,0]");
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor,1);
    h.click("Byte 0x0 [7]");
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor,0);
    assert_eq!(h.tab().cell(0),Cell::Data(0x6c));
    assert_eq!(h.tab().cell(1),Cell::Data(0xa9));
    assert_eq!(h.app.ws.history_summary().steps,0);
}

fn navigation_focus_contains(h: &mut EditUi, label: &str) -> bool {
    let out = h.frame(vec![]);
    let focus = h.ctx.memory(|m| m.focused()).and_then(|id| h.ctx.read_response(id));
    focus.zip(find_text(&out,label)).is_some_and(|(r,p)| r.rect.contains(p))
}

#[test]
fn option_navigation_distinct_keyboard_rows_and_filters() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    let id=h.open("distinct.bin",&[0,0x20,0x80,0x99],false);
    let path=navigation_table(&mut h,serde_json::json!([
        navigation_feature("alpha","ALPHA","0x1",&[5],"1","One"),
        navigation_feature("beta","BETA","0x2",&[7],"1","Two")
    ]),serde_json::json!([{"space":"stage","first":"0x0","last":"0x3","file_start":"0x0",
        "step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    navigation_load(&mut h,path);
    h.app.ws.active_tab_mut().unwrap().position.choose_range(ByteRange::from_len(0,3).unwrap(),10);
    h.frame(vec![]);
    h.click("Clear byte filter");
    let selection=h.tab().position.selection;
    h.click("ALPHA · 1 → One");
    h.key(Key::Tab,Modifiers::NONE,None);
    assert!(navigation_focus_contains(&mut h,"BETA · 1 → Two"));
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("beta"));
    assert_eq!(h.tab().position.selection,selection);
    h.key(Key::Enter,Modifiers::NONE,None);
    assert_eq!(h.tab().position.selection.unwrap().cursor,2);
    h.click("BETA · 1 → Two");
    h.key(Key::Tab,Modifiers::SHIFT,None);
    assert!(navigation_focus_contains(&mut h,"ALPHA · 1 → One"));
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("alpha"));
    h.key(Key::Enter,Modifiers::NONE,None);
    assert_eq!(h.tab().position.selection.unwrap().cursor,1);
    h.click("ALPHA · 1 → One");
    let packed_before=h.tab().position.selection;
    h.frame(vec![
        comparison_gesture_key(Key::Tab,Modifiers::NONE,true),
        comparison_gesture_key(Key::Enter,Modifiers::NONE,true),
        comparison_gesture_key(Key::Tab,Modifiers::NONE,false),
        comparison_gesture_key(Key::Enter,Modifiers::NONE,false),
    ]);
    assert_eq!(h.tab().position.selection,packed_before);
    h.click("Filter features");
    h.frame(vec![egui::Event::Text("GAMMA".into())]);
    let out=h.frame(vec![]);
    assert!(status_readable(&out,"No matching features").is_some());
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),None);
    assert!(h.app.option_panel.highlighted_bytes(&h.app.ws).is_empty());
    assert!(find_text(&out,"Locate").is_none());
    assert!(find_text(&out,"Add Byte bookmark").is_none());
    assert_eq!(h.tab().position.selection.unwrap().cursor,1);
    assert!(h.app.ws.bookmarks.marks(id,h.tab().path.as_deref()).is_none_or(|m| m.is_empty()));
    h.key(Key::A,EditUi::ctrl(),None);
    h.frame(vec![egui::Event::Text("BETA".into())]);
    h.key(Key::Tab,Modifiers::NONE,None);
    assert!(navigation_focus_contains(&mut h,"BETA · 1 → Two"));
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("beta"));
    h.key(Key::Enter,Modifiers::NONE,None);
    assert_eq!(h.tab().position.selection.unwrap().cursor,2);
    assert_eq!(h.app.ws.history_summary().steps,0);
    assert_eq!(std::fs::read(h.tab().path.as_ref().unwrap()).unwrap(),[0,0x20,0x80,0x99]);
}

#[test]
fn option_navigation_paging_updates_preview_without_relocating() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    h.open("paged.bin",&[1;25],false);
    let features=(0..25).map(|i|navigation_feature(&format!("f{i}"),&format!("Feature{i}"),&format!("0x{i:X}"),&[0],"1","On")).collect::<Vec<_>>();
    let path=navigation_table(&mut h,serde_json::json!(features),serde_json::json!([{"space":"stage","first":"0x0","last":"0x18","file_start":"0x0",
        "step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    navigation_load(&mut h,path);
    let selection=h.tab().position.selection;
    h.click("▶");
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("f24"));
    assert_eq!(h.tab().position.selection,selection);
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor,24);
    h.click("◀");
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("f0"));
    assert_eq!(h.tab().position.selection.unwrap().cursor,24);
}

#[test]
fn option_navigation_missing_source_has_no_grid_highlight() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    h.open("partial.bin",&[8],false);
    let mut banner=navigation_feature("banner","BANNER","0x0",&[3,2],"110","Combined");
    banner["width"]=3.into();
    banner["segments"].as_array_mut().unwrap().push(serde_json::json!({"space":"stage","address":"0x1","source_bits":[5],"target_bits":[2]}));
    let path=navigation_table(&mut h,serde_json::json!([banner]),serde_json::json!([{"space":"stage","first":"0x0","last":"0x1","file_start":"0x0",
        "step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    navigation_load(&mut h,path);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"banner").as_deref(),Some("?10"));
    assert_eq!(h.app.option_panel.highlighted_bytes(&h.app.ws).into_iter().collect::<std::collections::BTreeSet<_>>(),[0].into_iter().collect());
    let selection=h.tab().position.selection;
    h.click("Locate");
    h.click("Add Byte bookmark");
    assert!(!h.app.option_panel.bookmark_open());
    assert_eq!(h.tab().position.selection,selection);
}

#[test]
fn option_comparison_independent_side_and_exact_location() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1920.,1080.);
    let mut data = [0u8;34];
    data[30..].copy_from_slice(&[0xc9,0x04,0x04,0xa0]);
    let a = h.open("left.bin", &data, false);
    let b = h.open("right.bin", &data, false);
    let mut venue=navigation_feature("venue","VENUE","0x8CE7",&[5,4,3],"000","Coral");
    venue["options"].as_array_mut().unwrap().push(serde_json::json!({"id":"amber","name":"Amber","description":"","rule":{"raw":"001","kind":"exact","bits":"001"},"extra":{},"evidence":[]}));
    let path = navigation_table(&mut h,serde_json::json!([venue]),serde_json::json!([{
        "space":"stage","first":"0x8CE0","last":"0x8CE8","file_start":"0x10",
        "step":1,"stride":2,"bytes":2,"endian":"BE","lsb":0}]));
    let before = h.app.ws.tabs.iter().map(|t| (t.id,t.content_version(),t.position.selection)).collect::<Vec<_>>();
    let history = h.app.ws.history_summary();
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[a,b],bases:[0x4000,0x4001]}, &h.ctx).unwrap();
    wait_for_source_data(&mut h, |h| h.app.ws.compare_valid());
    h.click("A");
    navigation_load(&mut h,path.clone());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("000"));
    assert_eq!(h.app.option_panel.highlighted_bytes(&h.app.ws),vec![0x401f]);
    assert!(status_readable(&h.frame(vec![]),"Add Byte bookmark").is_none());
    let initial_selection = h.app.ws.comparison().unwrap().view.selection;
    h.click("VENUE · 000 → Coral");
    assert_eq!(h.app.ws.comparison().unwrap().view.selection,initial_selection);
    for unit in [AddressUnit::Byte, AddressUnit::TwoBytes, AddressUnit::FourBytes] {
        h.app.ws.comparison.as_mut().unwrap().view.unit=unit;
        h.frame(vec![]);
        h.click("Locate");
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x401f));
    }
    h.key(Key::F2, EditUi::ctrl(), None);
    h.typing(Key::A,"A");h.typing(Key::A,"A");
    assert_eq!(h.app.ws.history_summary(),history);
    h.click("B");
    assert!(h.app.option_panel.test_value(&h.app.ws,"venue").is_none());
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,path);
    wait_for_source_data(&mut h, |h| h.app.option_panel.test_draft());
    h.click("LE");
    h.click("Preview");
    wait_for_source_data(&mut h, |h| h.app.option_panel.test_preview_ready(&h.app.ws));
    h.click("Apply for this session");
    h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("001"));
    assert_eq!(h.app.option_panel.highlighted_bytes(&h.app.ws),vec![0x401f]);
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x401f));
    // Search and difference controls retain their old comparison authority
    // while the Option panel is visible.
    h.key(Key::F7,Modifiers::NONE,None);
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x4000));
    h.key(Key::F,EditUi::ctrl(),None);
    assert!(h.app.comparison_ui.search_open);
    h.app.ws.comparison.as_mut().unwrap().searches[1].text="C9".into();
    h.key(Key::F3,Modifiers::NONE,None);
    wait_for_source_data(&mut h,|h|h.app.ws.comparison().unwrap().view.cursor==Some(0x401f));
    h.key(Key::Escape,Modifiers::NONE,None);
    assert!(h.app.ws.comparison_active());
    h.click("A");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("000"));
    assert_eq!(h.app.ws.tabs.iter().map(|t| (t.id,t.content_version(),t.position.selection)).collect::<Vec<_>>(),before);
    assert_eq!(h.app.ws.history_summary(),history);
    assert!(h.app.ws.bookmarks.marks(a,h.app.ws.tabs.iter().find(|t|t.id==a).unwrap().path.as_deref()).is_none_or(|m| m.is_empty()));
}

#[test]
fn option_comparison_stale_confirmation_short_source_swap_and_rebase() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    let mut data=[0u8;34]; data[30..].copy_from_slice(&[0xc9,4,4,0xa0]);
    let a=h.open("left.bin",&data,false);
    let b=h.open("short.bin",&data[..31],false);
    let file=navigation_table(&mut h,serde_json::json!([navigation_feature("venue","VENUE","0x8CE7",&[5,4,3],"000","Coral")]),serde_json::json!([{"space":"stage","first":"0x8CE0","last":"0x8CE8","file_start":"0x10","step":1,"stride":2,"bytes":2,"endian":"BE","lsb":0}]));
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[a,b],bases:[0x4000,0x4001]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());
    h.click("A");
    navigation_load(&mut h,file.clone());
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.app.option_panel.test_limit(1);
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft_error());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("000"));
    h.app.option_panel.test_limit(256<<20);
    h.click("Cancel");
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_preview_ready(&h.app.ws));
    h.app.ws.switch(b);
    h.app.ws.enter_comparison();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());
    h.click("Apply for this session");
    assert!(h.app.option_panel.test_draft(),"late confirmation must not apply");
    h.click("Cancel");
    h.click("B");
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.click("LE");
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_preview_ready(&h.app.ws));
    h.click("Apply for this session");
    h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("???"));
    let cursor=h.app.ws.comparison().unwrap().view.cursor;
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,cursor);
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[b,a],bases:[0x4001,0x4000]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());
    h.click("B");
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("000"));
    h.click("Clear byte filter");
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x401f));
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[b,a],bases:[0x4001,0x5000]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());
    assert!(h.app.option_panel.test_value(&h.app.ws,"venue").is_none());
    assert!(status_readable(&h.frame(vec![]),"BIN positions may have changed; confirm layout again").is_some());
    h.click("Confirm layout again");
    h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_preview_ready(&h.app.ws));
    h.click("Apply for this session");
    h.frame(vec![]);
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x501f));
    h.app.ws.leave_comparison();
    let absent=h.open("absent.bin",&data[..30],false);
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[a,absent],bases:[0x4000,0x4001]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());h.click("B");
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    h.click("LE");h.click("Preview");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_preview_ready(&h.app.ws));
    h.click("Apply for this session");h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"venue").as_deref(),Some("???"));
    assert!(h.app.option_panel.highlighted_bytes(&h.app.ws).is_empty(),"missing physical byte has no marker");
}

#[test]
fn option_comparison_context_exact_byte_and_late_open() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    let a=h.open("left.bin",&[0x10,0x20,0x30],false);
    let b=h.open("right.bin",&[0x11,0x21,0x31],false);
    let file=navigation_table(&mut h,serde_json::json!([
        navigation_feature("alpha","ALPHA","0x0",&[4],"1","One"),
        navigation_feature("beta","BETA","0x1",&[5],"1","Two")
    ]),serde_json::json!([{"space":"stage","first":"0x0","last":"0x1","file_start":"0x0","step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[a,b],bases:[0x100,0x101]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());h.click("A");
    navigation_load(&mut h,file.clone());
    h.app.ws.comparison.as_mut().unwrap().view.choose_range(ByteRange::new(0x100,0x103).unwrap());
    h.frame(vec![]);
    let first=h.app.ws.comparison().unwrap().view.selection[0];
    let pos=find_text(&h.frame(vec![]),"20").unwrap();
    let out=comparison_context_right(&mut h,pos);
    assert!(find_text(&out,"View this Byte’s Option").is_some());
    h.click("View this Byte’s Option");
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws),Some("beta"));
    assert_eq!(h.app.ws.comparison().unwrap().view.selection[0],first);
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x101));
    // Capture a full read result before its owner accepts it. Changing sides
    // even twice cannot grant the old operation authority again.
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    let end=std::time::Instant::now()+Duration::from_secs(5);
    while !h.app.option_panel.test_open_ready(){std::thread::yield_now();assert!(std::time::Instant::now()<end);}
    h.app.ws.comparison.as_mut().unwrap().view.set_side(1);
    h.app.ws.comparison.as_mut().unwrap().view.set_side(0);
    h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"beta").as_deref(),Some("1"));
    // Cancel another completed, unaccepted job. A subsequent real operation
    // still works, and no old completion replays afterwards.
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    let end=std::time::Instant::now()+Duration::from_secs(5);
    while !h.app.option_panel.test_open_ready(){std::thread::yield_now();assert!(std::time::Instant::now()<end);}
    h.app.option_panel.cancel();h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft());
    h.click("B");navigation_load(&mut h,file);
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x101));
    assert_eq!(h.app.ws.history_summary().steps,0);
}

#[test]
fn option_comparison_readonly_source_failure_and_mixed_format() {
    let mut h=EditUi::new();h.screen=egui::vec2(1920.,1080.);
    let a=h.open("readonly.bin",&[0x10,0x20],true);
    let b=h.open("other.bin",&[0x10,0x30],false);
    let file=navigation_table(&mut h,serde_json::json!([navigation_feature("alpha","ALPHA","0x0",&[4],"1","One")]),serde_json::json!([{"space":"stage","first":"0x0","last":"0x0","file_start":"0x0","step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[a,b],bases:[0x100,0x101]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());h.click("A");
    h.app.inspecting=true;h.app.option_panel.tab=true;
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_draft());
    option_panel_confirm(&mut h);
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_value(&h.app.ws,"alpha").as_deref()==Some("1"));
    // Source invalidation between cached data and execution must reject
    // the cached value as well as the action on that side.
    std::fs::write(h.temp.0.join("readonly.bin"),[]).unwrap();
    h.click("Locate");
    wait_for_source_data(&mut h,|h|h.app.option_panel.test_value(&h.app.ws,"alpha").is_none());
    let t=h.app.ws.tabs.iter().find(|t|t.id==a).unwrap();
    assert!(t.error.is_some() || t.invalid || t.has_external_notice());
    h.click("B");
    navigation_load(&mut h,file.clone());
    assert_eq!(h.app.option_panel.test_value(&h.app.ws,"alpha").as_deref(),Some("1"));
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0x101));
    h.app.ws.leave_comparison();
    let hex=h.open("mixed.hex",b":0100000010EF\n:00000001FF\n",false);
    assert_eq!(h.tab().format,Format::IntelHex);
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[b,hex],bases:[0,0]},&h.ctx).unwrap();
    wait_for_source_data(&mut h,|h|h.app.ws.compare_valid());
    h.click("B");
    h.app.option_panel.test_load(&mut h.app.ws,&h.ctx,file.clone());h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft());
    assert!(h.app.option_panel.test_value(&h.app.ws,"alpha").is_none());
    h.click("A");
    navigation_load(&mut h,file);
    h.click("Locate");
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor,Some(0));
}
// The resource test exercises retained layout accounting, not rejection of
// Table requests while a passive viewport reader is still outstanding.
// Like the ordinary read-only verification, wait for actual admission and
// report a rejected operation immediately rather than waiting for a result
// which was never scheduled. Keep its existing ten-second wait limit.
fn option_comparison_resource_wait(
    h: &mut EditUi,
    stage: &str,
    ready: impl Fn(&EditUi) -> bool,
) {
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while !ready(h) {
        h.frame(vec![]);
        assert!(
            std::time::Instant::now() < end,
            "{stage}: source not ready (comparison_valid={}, busy={}, table_ready={}, loading={}, draft={}, prepared={}, draft_error={}, panel_message={:?})",
            h.app.ws.compare_valid(),
            h.app.ws.busy(),
            h.app.ws.table_ready(),
            h.app.option_panel.test_loading(),
            h.app.option_panel.test_draft(),
            h.app.option_panel.test_prepared(),
            h.app.option_panel.test_draft_error(),
            h.app.option_panel.test_message(Lang::En)
        );
    }
}

fn option_comparison_resource_apply(h: &mut EditUi, path: std::path::PathBuf, stage: &str) {
    let healthy = |h: &EditUi| {
        let ws = &h.app.ws;
        let tab = if let Some(c) = ws.comparison().filter(|_| ws.comparison_active()) {
            ws.tabs.iter().find(|t| t.id == c.pair.ids[c.view.side])
        } else {
            ws.active_tab()
        }.expect("resource source exists");
        assert!(
            tab.error.is_none() && !tab.invalid && !tab.has_external_notice(),
            "{stage}: source unavailable: {:?}",
            tab.error.as_ref().map(|e| e.get(Lang::En))
        );
    };
    let ready = |h: &EditUi| {
        healthy(h);
        h.app.ws.table_ready()
            && (!h.app.ws.comparison_active() || h.app.ws.compare_valid())
            && option_table::binary_panel::Target::current(&h.app.ws).is_some()
    };
    h.frame(vec![]);
    option_comparison_resource_wait(h, &format!("{stage}: load admission"), ready);
    assert!(!h.app.option_panel.test_draft(), "{stage}: unexpected old draft");
    h.app.option_panel.test_load(&mut h.app.ws, &h.ctx, path);
    option_comparison_resource_wait(h, &format!("{stage}: load"), |h| {
        healthy(h);
        let draft = h.app.option_panel.test_draft();
        assert!(
            draft || h.app.option_panel.test_loading(),
            "{stage}: Table load rejected: {:?}",
            h.app.option_panel.test_message(Lang::En)
        );
        draft
    });
    h.frame(vec![]);
    option_comparison_resource_wait(h, &format!("{stage}: preview admission"), ready);
    h.click("Preview");
    option_comparison_resource_wait(h, &format!("{stage}: preview"), |h| {
        healthy(h);
        assert!(
            h.app.option_panel.test_draft() && !h.app.option_panel.test_draft_error(),
            "{stage}: Preview rejected"
        );
        h.app.option_panel.test_preview_ready(&h.app.ws)
    });
    h.click("Apply for this session");
    h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft(), "{stage}: Apply did not finish");
}

// Budget accounting includes each independently confirmed comparison layout.
#[test]
fn option_comparison_small_budget_and_unload_return_resources() {
    let mut h=EditUi::new();
    h.screen=egui::vec2(1920.,1080.);
    let a=h.open("a.bin",&[0x10;8],false);
    let b=h.open("b.bin",&[0;8],true);
    let features=(0..8).map(|i| navigation_feature(&format!("f{i}"),&format!("Feature {i}"),&format!("0x{:X}",i),&[4],"1","North arc with synthetic description")).collect::<Vec<_>>();
    let file=navigation_table(&mut h,serde_json::json!(features),serde_json::json!([{"space":"stage","first":"0x0","last":"0x7","file_start":"0x0","step":1,"stride":1,"bytes":1,"endian":"LE","lsb":0}]));
    let doc=bineditor_tool_option_table::Codec::default().read(&std::fs::read(&file).unwrap(),bineditor_tool_option_table::Kind::OptionTable,&||false).expect("8 feature fixture must meet real Codec limits");
    drop(doc);
    h.app.ws.switch(a);h.frame(vec![]);
    h.app.inspecting=true;h.app.option_panel.tab=true;
    option_comparison_resource_apply(&mut h,file.clone(),"ordinary");
    let initial=h.app.option_panel.test_retained();
    assert!(initial>0);
    h.app.ws.accept_pair(crate::workspace::Pair{ids:[a,b],bases:[0,1]},&h.ctx).unwrap();
    option_comparison_resource_wait(&mut h,"comparison",|h|h.app.ws.compare_valid());
    h.click("A");
    option_comparison_resource_apply(&mut h,file.clone(),"comparison A");
    let both=h.app.option_panel.test_retained(); assert!(both>initial);
    h.click("B");
    option_comparison_resource_apply(&mut h,file,"comparison B");
    option_comparison_resource_wait(&mut h,"comparison B live value",|h|{
        let t=h.app.ws.tabs.iter().find(|t|t.id==b).unwrap();
        assert!(t.error.is_none() && !t.invalid && !t.has_external_notice(),
            "comparison B live read failed: {:?}",t.error.as_ref().map(|e|e.get(Lang::En)));
        h.app.option_panel.test_value(&h.app.ws,"f0").as_deref()==Some("0")
    });
    let all=h.app.option_panel.test_retained();
    assert!(all>both && all<160<<20);
    for _ in 0..10{h.frame(vec![]);}
    h.click("Unload");h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_retained(),both);
    h.click("A");h.click("Unload");h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_retained(),initial);
    h.app.ws.leave_comparison();h.app.ws.switch(a);h.frame(vec![]);
    h.click("Unload");h.frame(vec![]);
    assert_eq!(h.app.option_panel.test_retained(),0);
}

#[test]
fn option_locate_hands_off_keyboard_to_exact_data_grid() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1920., 1080.);
    let left = [0x11, 0x20, 0x80];
    let right = [0x21, 0x40, 0x90];
    let a = h.open("ordinary.bin", &left, false);
    let path = navigation_table(&mut h, serde_json::json!([
        navigation_feature("beta","BETA","0x1",&[5],"1","Two"),
        navigation_feature("gamma","GAMMA","0x2",&[7],"1","Three")
    ]), serde_json::json!([{"space":"stage","first":"0x0","last":"0x2","file_start":"0x0",
        "step":1,"stride":1,"bytes":1,"endian":null,"lsb":0}]));
    navigation_load(&mut h, path.clone());

    // The actual next input frame must work without a synthetic repaint.
    h.click("Locate");
    assert_eq!(h.tab().position.selection.unwrap().cursor, 1);
    assert!(h.ctx.memory(|m| m.has_focus(crate::grid::grid_id())));
    h.key(Key::ArrowRight, Modifiers::NONE, None);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 2);
    assert!(h.ctx.memory(|m| m.has_focus(crate::grid::grid_id())));
    h.key(Key::F10, Modifiers::SHIFT, None);
    assert!(find_text(&h.frame(vec![]), "View this Byte’s Option").is_some());
    h.click("View this Byte’s Option");
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws), Some("gamma"));

    // Both comparison sides have their own focused grid and exact address.
    let b = h.open("other.bin", &right, false);
    h.app.ws.accept_pair(crate::workspace::Pair {
        ids: [a, b], bases: [0x100, 0x101],
    }, &h.ctx).unwrap();
    wait_for_source_data(&mut h, |h| h.app.ws.compare_valid());
    h.click("A");
    navigation_load(&mut h, path.clone());
    // Let the preceding Apply click expire; egui otherwise counts the
    // second row click as a triple click (including recent clicks elsewhere).
    for _ in 0..9 {
        h.frame(vec![]);
    }
    let before = h.app.ws.comparison().unwrap().view.cursor;
    h.click("BETA · 1 → Two");
    // A single click is preview-only; a genuine second click locates.
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws), Some("beta"));
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, before);
    assert_ne!(before, Some(0x101));
    h.click("BETA · 1 → Two");
    assert!(h.ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)));
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(0x101));
    assert!(h.ctx.memory(|m| m.has_focus(crate::compare_grid::grid_id(0))));
    h.key(Key::ArrowRight, Modifiers::NONE, None);
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(0x102));
    assert!(h.ctx.memory(|m| m.has_focus(crate::compare_grid::grid_id(0))));

    h.click("B");
    navigation_load(&mut h, path);
    h.click("BETA · 0 → No active match");
    h.key(Key::Enter, Modifiers::NONE, None);
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(0x102));
    assert!(h.ctx.memory(|m| m.has_focus(crate::compare_grid::grid_id(1))));
    h.key(Key::F10, Modifiers::SHIFT, None);
    assert!(find_text(&h.frame(vec![]), "View this Byte’s Option").is_some());
    h.click("View this Byte’s Option");
    assert_eq!(h.app.option_panel.test_chosen(&h.app.ws), Some("beta"));
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(0x102));
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert_eq!(std::fs::read(h.temp.0.join("ordinary.bin")).unwrap(), left);
    assert_eq!(std::fs::read(h.temp.0.join("other.bin")).unwrap(), right);
}

// Picker tests use a real comparison, source verification, and application
// frames. Only the OS chooser's result is controlled by a channel.
fn comparison_picker_pair(side: usize, readonly: bool) -> (EditUi, std::path::PathBuf) {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1888., 984.);
    let mut data = [0u8; 34];
    data[30..].copy_from_slice(&[0xc9, 4, 4, 0xa0]);
    let a = h.open("left.bin", &data, readonly);
    let b = h.open("right.bin", &data, false);
    let path = navigation_table(&mut h, serde_json::json!([
        navigation_feature("venue","VENUE","0x8CE7",&[5,4,3],"000","Coral")
    ]), serde_json::json!([{"space":"stage","first":"0x8CE0","last":"0x8CE8",
        "file_start":"0x10","step":1,"stride":2,"bytes":2,"endian":"BE","lsb":0}]));
    h.app.ws.accept_pair(crate::workspace::Pair { ids: [a, b], bases: [0x4000, 0x4001] }, &h.ctx).unwrap();
    comparison_picker_settle(&mut h);
    h.click(if side == 0 {"A"} else {"B"});
    h.app.inspecting = true;
    h.app.option_panel.tab = true;
    h.frame(vec![]);
    comparison_picker_settle(&mut h);
    (h, path)
}

fn comparison_picker_settle(h: &mut EditUi) {
    option_comparison_resource_wait(h, "picker source", |h| {
        h.app.ws.option_compare_picker_verified() && h.app.ws.table_ready()
            && option_table::binary_panel::Target::current(&h.app.ws).is_some()
    });
}

fn comparison_picker_return(
    h: &mut EditUi,
    send: std::sync::mpsc::Sender<Option<std::path::PathBuf>>,
    path: Option<std::path::PathBuf>,
) {
    send.send(path).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !h.app.option_panel.test_picker_ready() {
        std::thread::yield_now();
        assert!(std::time::Instant::now() < end);
    }
}

fn comparison_picker_apply(h: &mut EditUi, side: usize) {
    let history = h.app.ws.history_summary();
    option_comparison_resource_wait(h, "picker draft", |h| {
        assert!(h.app.option_panel.test_draft() || h.app.option_panel.test_loading(),
            "picker rejected: {:?}", h.app.option_panel.test_message(Lang::En));
        h.app.option_panel.test_draft()
    });
    assert!(h.app.option_panel.test_current_draft(&h.app.ws));
    if side == 1 {
        h.click("LE");
    }
    h.click("Preview");
    wait_for_source_data(h, |h| h.app.option_panel.test_preview_ready(&h.app.ws));
    // Collect the read and settle the preview layout as in option_panel_confirm.
    for _ in 0..4 { h.frame(vec![]); }
    h.click("Apply for this session");
    let out = h.frame(vec![]);
    assert!(!h.app.option_panel.test_draft(), "preview/apply: {:?}",
        status_texts(&out).into_iter().map(|(s,_,_)|s).collect::<Vec<_>>());
    wait_for_source_data(h, |h| h.app.option_panel.test_value(&h.app.ws, "venue").as_deref()
        == Some(if side == 0 {"000"} else {"001"}));
    let c = h.app.ws.comparison().unwrap();
    let physical_byte = if side == 0 { 0x1f } else { 0x1e };
    assert_eq!(h.app.option_panel.highlighted_bytes(&h.app.ws), vec![c.base(side) + physical_byte]);
    assert_eq!(c.view.side, side);
    assert_eq!(h.app.ws.history_summary(), history);
    for name in ["left.bin", "right.bin"] {
        let mut expected = [0u8; 34]; expected[30..].copy_from_slice(&[0xc9, 4, 4, 0xa0]);
        assert_eq!(std::fs::read(h.temp.0.join(name)).unwrap(), expected);
    }
}

#[test]
fn option_comparison_picker_keeps_only_the_same_verified_choice() {
    // A/B: steady, after recheck, while unfocused, and on the regain frame.
    for side in 0..2 {
        for timing in ["steady", "verified", "unfocused", "regain"] {
            let (mut h, path) = comparison_picker_pair(side, false);
            let bytes = std::fs::read(&path).unwrap();
            let send = h.app.option_panel.test_pick(&h.app.ws);
            if timing != "steady" {
                h.frame_with_focus(vec![], false);
                if timing == "verified" {
                    h.frame_with_focus(vec![], true);
                    comparison_picker_settle(&mut h);
                }
            }
            comparison_picker_return(&mut h, send, Some(path.clone()));
            if timing == "unfocused" {
                h.frame_with_focus(vec![], false);
                let out = h.frame_with_focus(vec![], false);
                assert!(h.app.option_panel.test_waiting());
                assert!(!h.app.option_panel.test_draft());
                assert!(find_text(&out, "Waiting for window focus").is_some(), "{:?}",
                    status_texts(&out).into_iter().map(|(s,_,_)|s).collect::<Vec<_>>());
            }
            h.frame_with_focus(vec![], true);
            comparison_picker_apply(&mut h, side);
            assert_eq!(h.app.option_panel.test_count(), 1);
            for _ in 0..3 { h.frame(vec![]); }
            assert!(!h.app.option_panel.test_loading() && !h.app.option_panel.test_draft());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            eprintln!("picker accepted side={side} timing={timing}; exact physical location and value");
        }
    }
}

#[test]
fn option_comparison_picker_passive_read_and_wait_cancellation() {
    // A direct Load at the exact passive-read boundary is NOT a previously
    // accepted chooser result; it must still reject the request.
    let (mut h, path) = comparison_picker_pair(0, true);
    h.app.ws.comparison.as_mut().unwrap().view.visible_rows = 1;
    h.app.ws.demand_comparison_view(&h.ctx);
    assert!(h.app.ws.compare_valid() && h.app.ws.busy() && !h.app.ws.table_ready());
    assert!(h.app.ws.incumbent().is_none());
    h.app.option_panel.test_load(&mut h.app.ws, &h.ctx, path.clone());
    assert!(!h.app.option_panel.test_loading());
    assert!(h.app.option_panel.test_message(Lang::En).unwrap().contains("Work in progress"));
    comparison_picker_settle(&mut h);
    eprintln!("direct busy load rejected without replay");
    let send = h.app.option_panel.test_pick(&h.app.ws);
    comparison_picker_return(&mut h, send, Some(path.clone()));
    h.app.ws.comparison.as_mut().unwrap().view.visible_rows = 1;
    h.app.ws.demand_comparison_view(&h.ctx);
    assert!(h.app.ws.compare_valid() && h.app.ws.busy() && !h.app.ws.table_ready());
    assert!(h.app.ws.incumbent().is_none());
    h.app.option_panel_frame(&h.ctx);
    assert!(h.app.option_panel.test_waiting() && !h.app.option_panel.test_draft());
    comparison_picker_apply(&mut h, 0);
    eprintln!("accepted selection survived passive read; first layout verified");

    // Keep a real source check outstanding so the visible Stop waiting
    // button can be held through readiness. Use a separate editable fixture:
    // this tests retaining an old snapshot without conflating the existing
    // read-only re-preview cache interaction.
    let (mut h, path) = comparison_picker_pair(0, false);
    let send = h.app.option_panel.test_pick(&h.app.ws);
    comparison_picker_return(&mut h, send, Some(path.clone()));
    h.frame(vec![]);
    comparison_picker_apply(&mut h, 0);
    comparison_picker_settle(&mut h);
    let send = h.app.option_panel.test_pick(&h.app.ws);
    h.app.ws.hold_source_checks = true;
    h.frame_with_focus(vec![], false);
    comparison_picker_return(&mut h, send, Some(path.clone()));
    h.frame_with_focus(vec![], true);
    h.frame(vec![]);
    let out = h.frame(vec![]);
    assert!(h.app.option_panel.test_waiting());
    assert!(find_text(&out, "Verifying comparison sources").is_some(), "{:?}",
        status_texts(&out).into_iter().map(|(s,_,_)|s).collect::<Vec<_>>());
    let stop = find_text(&out, "Stop waiting").unwrap();
    h.frame(vec![egui::Event::PointerMoved(stop), egui::Event::PointerButton {
        pos: stop, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE,
    }]);
    h.app.ws.hold_source_checks = false;
    comparison_picker_settle(&mut h);
    assert!(h.app.option_panel.test_waiting() && !h.app.option_panel.test_draft());
    h.frame(vec![egui::Event::PointerButton {
        pos: stop, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE,
    }]);
    assert!(!h.app.option_panel.test_loading() && !h.app.option_panel.test_draft());
    comparison_picker_settle(&mut h);
    assert_eq!(h.app.option_panel.test_count(), 1);
    assert_eq!(h.app.option_panel.test_value(&h.app.ws, "venue").as_deref(), Some("000"));
    eprintln!("held cancellation retained the previous layout and discarded the picker choice");
    let send = h.app.option_panel.test_pick(&h.app.ws);
    comparison_picker_return(&mut h, send, Some(path));
    h.frame(vec![]);
    comparison_picker_apply(&mut h, 0);
    assert_eq!(h.app.option_panel.test_count(), 1);
    eprintln!("next independent same-side choice accepted");
}

#[test]
fn option_comparison_picker_rejects_retired_choices_without_replay() {
    for mode in ["side-return", "page-return", "rebase", "version", "closed", "cancel-dialog", "cancel-late", "truncated", "truncated-waiting", "draft-then-focus"] {
        let invalid = matches!(mode, "truncated" | "truncated-waiting");
        let (mut h, path) = comparison_picker_pair(0, invalid);
        let pair = h.app.ws.comparison().unwrap().pair;
        let send = h.app.option_panel.test_pick(&h.app.ws);
        match mode {
            "side-return" => {
                h.app.ws.comparison.as_mut().unwrap().view.set_side(1);
                h.app.ws.comparison.as_mut().unwrap().view.set_side(0);
            }
            "page-return" => {
                h.app.ws.leave_comparison();
                h.app.ws.enter_comparison();
                comparison_picker_settle(&mut h);
            }
            "rebase" => {
                h.app.ws.accept_pair(crate::workspace::Pair { ids: pair.ids, bases: [0x5000, 0x4001] }, &h.ctx).unwrap();
                comparison_picker_settle(&mut h);
            }
            "version" => {
                h.app.ws.leave_comparison();
                h.app.ws.switch(pair.ids[0]);
                let t = h.app.ws.active_tab_mut().unwrap();
                t.position.choose(0, false, t.visible_rows);
                let before = t.content_version();
                assert!(h.app.ws.type_byte(0, 0xa5, 1, &h.ctx));
                assert_ne!(h.app.ws.active_tab().unwrap().content_version(), before);
                h.app.ws.enter_comparison();
                comparison_picker_settle(&mut h);
            }
            "closed" => {
                h.app.ws.request_close(crate::workspace::Close::Page(pair.ids[0]));
                if h.app.ws.close_prompt.is_some() {
                    h.app.ws.answer_close(Some(true));
                }
                option_comparison_resource_wait(&mut h, "close source", |h| {
                    h.app.ws.tabs.iter().all(|t| t.id != pair.ids[0])
                });
            }
            "cancel-late" => h.app.option_panel.cancel(),
            "truncated-waiting" => {
                h.frame_with_focus(vec![], false);
            }
            "truncated" => {
                h.frame_with_focus(vec![], false);
                std::fs::write(h.temp.0.join("left.bin"), []).unwrap();
                h.frame_with_focus(vec![], true);
                option_comparison_resource_wait(&mut h, "source failure", |h| {
                    let t = h.app.ws.tabs.iter().find(|t| t.id == pair.ids[0]).unwrap();
                    t.invalid || t.error.is_some() || t.has_external_notice()
                });
            }
            _ => {}
        }
        comparison_picker_return(&mut h, send, (mode != "cancel-dialog").then_some(path.clone()));
        if mode == "truncated-waiting" {
            h.frame_with_focus(vec![], false);
            assert!(h.app.option_panel.test_waiting());
            std::fs::write(h.temp.0.join("left.bin"), []).unwrap();
            h.frame_with_focus(vec![], true);
            option_comparison_resource_wait(&mut h, "retire waiting source", |h| {
                let t = h.app.ws.tabs.iter().find(|t| t.id == pair.ids[0]).unwrap();
                (t.invalid || t.error.is_some() || t.has_external_notice()) && !h.app.option_panel.test_loading()
            });
        } else {
            h.frame(vec![]);
        }
        if mode == "draft-then-focus" {
            wait_for_source_data(&mut h, |h| h.app.option_panel.test_draft());
            h.frame_with_focus(vec![], false);
            h.frame_with_focus(vec![], true);
            comparison_picker_settle(&mut h);
            assert!(!h.app.option_panel.test_current_draft(&h.app.ws));
            h.click("Cancel");
        }
        if !invalid && mode != "closed" {
            comparison_picker_settle(&mut h);
        }
        assert!(!h.app.option_panel.test_loading() && !h.app.option_panel.test_draft(), "{mode}");
        assert_eq!(h.app.option_panel.test_count(), 0, "{mode}");
        assert_eq!(h.app.ws.history_summary().steps, usize::from(mode == "version"));
        if invalid {
            assert_eq!(std::fs::read(h.temp.0.join("left.bin")).unwrap().len(), 0);
        } else {
            if mode == "closed" {
                let mut data = [0u8;34]; data[30..].copy_from_slice(&[0xc9,4,4,0xa0]);
                let a = h.open("left.bin", &data, false);
                assert_ne!(a, pair.ids[0]);
                h.app.ws.accept_pair(crate::workspace::Pair { ids: [a, pair.ids[1]], bases: pair.bases }, &h.ctx).unwrap();
                comparison_picker_settle(&mut h);
                h.click("A");
                h.app.inspecting = true; h.app.option_panel.tab = true;
                h.frame(vec![]); comparison_picker_settle(&mut h);
            }
            let send = h.app.option_panel.test_pick(&h.app.ws);
            comparison_picker_return(&mut h, send, Some(path));
            h.frame(vec![]);
            comparison_picker_apply(&mut h, 0);
        }
        eprintln!("picker retired mode={mode}");
    }
}

#[test]
fn option_comparison_picker_escape_is_owned_once_in_full_frames() {
    for mode in ["visible", "delivery", "late", "ime", "upper", "layout"] {
        let (mut h, path) = comparison_picker_pair(0, false);
        let bytes = std::fs::read(&path).unwrap();
        let send = h.app.option_panel.test_pick(&h.app.ws);
        comparison_picker_return(&mut h, send, Some(path.clone()));
        h.frame(vec![]);
        comparison_picker_apply(&mut h, 0);
        comparison_picker_settle(&mut h);
        let history = h.app.ws.history_summary();
        let cursor = h.app.ws.comparison().unwrap().view.cursor;
        let send = h.app.option_panel.test_pick(&h.app.ws);
        if mode == "late" {
            h.key(Key::Escape, Modifiers::NONE, None);
            comparison_picker_return(&mut h, send, Some(path.clone()));
            h.frame(vec![]);
        } else if mode == "delivery" {
            comparison_picker_return(&mut h, send, Some(path.clone()));
            h.key(Key::Escape, Modifiers::NONE, None);
        } else if mode == "layout" {
            comparison_picker_return(&mut h, send, Some(path.clone()));
            h.frame(vec![]);
            wait_for_source_data(&mut h, |h| h.app.option_panel.test_current_draft(&h.app.ws));
            let out = h.frame(vec![]);
            assert!(find_text(&out, "Confirm binary layout").is_some());
            assert!(find_text(&out, "Stop waiting").is_none());
            h.click("Preview");
            wait_for_source_data(&mut h, |h| h.app.option_panel.test_preview_ready(&h.app.ws));
            h.click("First feature");
            assert!(egui::Popup::is_any_open(&h.ctx));
            h.key(Key::Escape, Modifiers::NONE, None);
            assert!(!egui::Popup::is_any_open(&h.ctx));
            assert!(h.app.option_panel.test_draft());
            h.key(Key::Escape, Modifiers::NONE, None);
        } else {
            h.app.ws.hold_source_checks = true;
            h.frame_with_focus(vec![], false);
            comparison_picker_return(&mut h, send, Some(path.clone()));
            h.frame_with_focus(vec![], true);
            h.frame(vec![]);
            let out = h.frame(vec![]);
            assert!(find_text(&out, "Stop waiting").is_some());
            assert!(find_text(&out, "Verifying comparison sources").is_some());
            assert!(h.app.option_panel.test_waiting());
            if mode == "ime" {
                h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: "編".into(), active_range_chars: None,
                })]);
                h.key(Key::Escape, Modifiers::NONE, None);
                assert!(h.app.option_panel.test_waiting());
                h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                    text: String::new(), active_range_chars: None,
                }), comparison_gesture_key(Key::Escape, Modifiers::NONE, true),
                    comparison_gesture_key(Key::Escape, Modifiers::NONE, false)]);
                assert!(h.app.option_panel.test_waiting());
            } else if mode == "upper" {
                h.app.open_options = Some(OpenOptions::default());
                h.frame(vec![]);
                h.frame(vec![comparison_gesture_key(Key::Escape, Modifiers::NONE, true)]);
                assert!(h.app.open_options.is_none());
                assert!(h.app.option_panel.test_waiting());
                h.frame(vec![egui::Event::Key { key: Key::Escape,
                    physical_key: Some(Key::Escape), pressed: true,
                    repeat: true, modifiers: Modifiers::NONE }]);
                assert!(h.app.option_panel.test_waiting());
                h.frame(vec![comparison_gesture_key(Key::Escape, Modifiers::NONE, false)]);
            }
            h.key(Key::Escape, Modifiers::NONE, None);
            assert!(!h.app.option_panel.test_waiting(), "{mode}");
            h.app.ws.hold_source_checks = false;
        }
        comparison_picker_settle(&mut h);
        for _ in 0..4 {
            let out = h.frame(vec![]);
            assert!(!h.app.option_panel.test_loading() && !h.app.option_panel.test_draft(), "{mode}");
            assert!(find_text(&out, "Confirm binary layout").is_none(), "{mode}");
        }
        assert_eq!(h.app.option_panel.test_count(), 1, "{mode}");
        assert_eq!(h.app.option_panel.test_value(&h.app.ws, "venue").as_deref(), Some("000"));
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, cursor);
        assert_eq!(h.app.ws.history_summary(), history);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        for name in ["left.bin", "right.bin"] {
            let mut expected = [0u8; 34];
            expected[30..].copy_from_slice(&[0xc9, 4, 4, 0xa0]);
            assert_eq!(std::fs::read(h.temp.0.join(name)).unwrap(), expected);
        }
        let send = h.app.option_panel.test_pick(&h.app.ws);
        comparison_picker_return(&mut h, send, Some(path));
        h.frame(vec![]);
        comparison_picker_apply(&mut h, 0);
        assert_eq!(h.app.option_panel.test_count(), 1);
        eprintln!("full frame Escape owner: {mode}; prior value/bytes/history intact, next picker passed");
    }
}

#[test]
fn option_comparison_escape_handoff_does_not_change_ordinary_picker() {
    let mut h = EditUi::new();
    h.open("ordinary.bin", &[0x10], false);
    let file = h.temp.0.join("routes.bopt.json");
    std::fs::write(&file, include_bytes!("../../../../crates/bineditor-tool-option-table/samples/routes.bopt.json")).unwrap();
    h.app.inspecting = true;
    h.app.option_panel.tab = true;
    let send = h.app.option_panel.test_pick(&h.app.ws);
    comparison_picker_return(&mut h, send, Some(file));
    h.key(Key::Escape, Modifiers::NONE, None);
    wait_for_source_data(&mut h, |h| h.app.option_panel.test_current_draft(&h.app.ws));
    assert!(!h.app.ws.comparison_active());
    assert_eq!(h.app.option_panel.test_count(), 0);
    h.click("Cancel");
    assert!(!h.app.option_panel.test_draft());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert_eq!(std::fs::read(h.temp.0.join("ordinary.bin")).unwrap(), [0x10]);
}
