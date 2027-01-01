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
