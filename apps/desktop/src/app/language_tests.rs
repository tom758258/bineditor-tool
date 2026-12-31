// Drive the real menu hierarchy. The System theme and language labels
// can coincide, so restrict the final click to the submenu.
fn open_language(h: &mut EditUi) -> Pos2 {
    let en = h.app.ws.lang == Lang::En;
    h.click(if en { "View" } else { "檢視" });
    hover_language(h)
}
fn hover_language(h: &mut EditUi) -> Pos2 {
    let en = h.app.ws.lang == Lang::En;
    h.frame(vec![]);
    let out = h.frame(vec![]);
    let pos = find_text(&out, if en { "Settings" } else { "設定" }).unwrap_or_else(|| panic!("settings submenu not visible: {:?}", status_texts(&out).iter().map(|(text,_,_)|text).collect::<Vec<_>>()));
    h.frame(vec![egui::Event::PointerMoved(pos)]);
    for _ in 0..6 {
        h.frame(vec![]);
    }
    pos
}
fn click_appearance(h: &mut EditUi) {
    let label = if h.app.ws.lang == Lang::En { "Appearance" } else { "介面外觀" };
    h.click(label);
    for _ in 0..4 { h.frame(vec![]); }
    assert_eq!(h.app.layout.state.settings_category, 0);
    assert!(h.app.preferences.draft.is_some());
}
fn choose_language(h: &mut EditUi, label: &str) {
    open_language(h);
    click_appearance(h);
    let label = if label == "System" && h.app.ws.lang == Lang::Zh { "跟隨系統" } else { label };
    let out = h.frame(vec![]);
    let pos = find_text(&out, label).unwrap();
    status_click(h, pos);
    h.frame(vec![]);
    confirm_preferences(h);
}
fn confirm_preferences(h: &mut EditUi) {
    for _ in 0..4 {h.frame(vec![]);}
    if h.app.preferences.draft.is_some() {
        let label=if h.app.ws.lang==Lang::Zh {"確定"}else{"OK"};
        let out=h.frame(vec![]);
        let pos=status_texts(&out).iter().find_map(|(text,rect,clip)| (text==label && clip.contains_rect(*rect)).then_some(rect.center())).expect("visible settings confirmation");
        status_click(h,pos);
        let until=std::time::Instant::now()+Duration::from_secs(5);
        while h.app.preferences.draft.is_some() {
            h.frame(vec![]);
            assert!(std::time::Instant::now()<until);
            std::thread::yield_now();
        }
        h.frame(vec![]);
    }
}

#[test]
fn language_menu_round_trip_and_escape() {
    for system in [Lang::En, Lang::Zh] {
        let mut h = EditUi::new();
        h.app.system_language = system;
        h.app.ws.set_language(system);
        let first = h.frame(vec![]);
        assert!(
            find_text(
                &first,
                if system == Lang::Zh {
                    "新增 BIN"
                } else {
                    "New BIN"
                }
            )
            .is_some()
        );
        open_language(&mut h);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert_eq!(h.app.preference, Preference::System);
        assert!(h.app.ws.tabs.is_empty());
        assert!(!egui::Popup::is_any_open(&h.ctx));
        for (label, lang) in [
            ("繁體中文", Lang::Zh),
            ("繁體中文", Lang::Zh),
            ("English", Lang::En),
        ] {
            choose_language(&mut h, label);
            assert_eq!(h.app.preference, Preference::Fixed(lang));
            assert_eq!(h.app.ws.lang, lang);
            assert_eq!(h.app.error_language.get(), lang);
            let out = h.frame(vec![]);
            assert_eq!(find_text(&out, "New BIN").is_some(), lang == Lang::En);
            assert_eq!(find_text(&out, "新增 BIN").is_some(), lang == Lang::Zh);
        }
        choose_language(&mut h, "System");
        assert_eq!(h.app.preference, Preference::System);
        assert_eq!(h.app.ws.lang, system);
    }
}

#[test]
fn language_preserves_edit_history_bytes_and_draft_rules() {
    let mut h = EditUi::new();
    let a = h.open(
        "Open 未命名 (100%).bin",
        &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
        false,
    );
    hex_select(&mut h, 9, 9);
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
    h.click("08");
    h.typing(Key::B, "b");
    assert!(h.app.grid.draft.is_some());
    let before = (
        h.tab().content_version(),
        h.tab().position.selection,
        h.app.ws.history_summary(),
    );
    choose_language(&mut h, "繁體中文");
    assert!(h.app.grid.draft.is_none());
    assert_eq!(
        before,
        (
            h.tab().content_version(),
            h.tab().position.selection,
            h.app.ws.history_summary()
        )
    );
    assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
    h.click("復原");
    assert_eq!(h.tab().cell(9), Cell::Data(9));
    hex_select(&mut h, 8, 5);
    h.app.ws.active_tab_mut().unwrap().position.unit = AddressUnit::FourBytes;
    let before = (
        h.tab().content_version(),
        h.tab().position.selection,
        h.app.ws.history_summary(),
    );
    choose_language(&mut h, "English");
    assert_eq!(h.tab().id, a);
    assert_eq!(h.tab().name().en, "Open 未命名 (100%).bin");
    assert_eq!(h.tab().position.unit, AddressUnit::FourBytes);
    assert_eq!(
        before,
        (
            h.tab().content_version(),
            h.tab().position.selection,
            h.app.ws.history_summary()
        )
    );
    h.click("Redo");
    phase3b_data(&h, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 0xaa]);
    assert_eq!(
        std::fs::read(h.temp.0.join("Open 未命名 (100%).bin")).unwrap(),
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
    );
    let ro = h.open("readonly.bin", &[1], true);
    choose_language(&mut h, "繁體中文");
    assert_eq!(h.tab().id, ro);
    assert!(!h.tab().editable());
    status_summary_visible(&mut h, &["指定唯讀", "長度：0x1 (1) 位元組"]);
}

#[test]
fn language_sparse_summary_first_viewport() {
    for (width, height) in [(680., 440.), (1060., 640.), (1440., 900.), (848., 512.)] {
        let mut h = EditUi::new();
        h.screen = egui::vec2(width, height);
        if width == 848. {
            h.ctx.set_zoom_factor(1.25);
        }
        h.open(
            "H.hex",
            b":01100000AA45\n:01100300BB31\n:00000001FF\n",
            false,
        );
        h.app.ws.record_failure("路徑 path ".repeat(150).into());
        for lang in [Lang::Zh, Lang::En] {
            h.app.ws.set_language(lang);
            hex_select(&mut h, 0x1003, 0x1000);
            if lang == Lang::Zh {
                status_summary_visible(
                    &mut h,
                    &[
                        "選取 0x1000 (4096)～0x1003 (4099)",
                        "0x4 (4) 個位址 · 0x4 (4) 位元組",
                        "已定義：0x2 (2)",
                        "長度：0x4 (4)",
                        "全檔定義：0x2 (2)",
                        "覆寫",
                        "未修改",
                        "Ctrl+S",
                    ],
                );
            } else {
                status_summary_visible(
                    &mut h,
                    &[
                        "Selection 0x1000 (4096)～0x1003 (4099)",
                        "0x4 (4) addresses · 0x4 (4) Bytes",
                        "Defined: 0x2 (2)",
                        "Length: 0x4 (4)",
                        "File defined: 0x2 (2)",
                        "Overwrite",
                        "Unmodified",
                        "Ctrl+S",
                    ],
                );
            }
            hex_select(&mut h, 0x1001, 0x1002);
            status_summary_visible(
                &mut h,
                &[if lang == Lang::Zh {
                    "已定義：0x0 (0)"
                } else {
                    "Defined: 0x0 (0)"
                }],
            );
        }
    }
}

#[test]
fn language_stage_and_error_details() {
    use bineditor_tool_core::{Error, HexErrorKind};
    for stage in [
        Stage::Open,
        Stage::ReadSource,
        Stage::OrganizeHex,
        Stage::VerifySource,
        Stage::ReadRange,
        Stage::PrepareEdit,
        Stage::CreateDocument,
        Stage::PreviewEdit,
        Stage::ValidateHexText,
        Stage::DecodeHexText,
    ] {
        assert!(!stage_label(Lang::Zh, stage).is_ascii());
        assert!(stage_label(Lang::En, stage).is_ascii());
    }
    for (e, zh, en) in [
        (
            Error::Hex {
                line: 2,
                reason: HexErrorKind::ChecksumMismatch,
            },
            "第 2 行的 Intel HEX 校驗碼錯誤",
            "Intel HEX line 2: checksum mismatch",
        ),
        (
            Error::Conflict {
                address: 4096,
                first_line: 1,
                second_line: 2,
            },
            "Intel HEX 位址 0x1000 衝突，行號 1、2",
            "Intel HEX conflict at 0x1000: lines 1 and 2",
        ),
        (
            Error::HexShiftOverflow {
                last: 0x100000000,
                shift: 1,
            },
            "位移 1 位元組後檔尾 0x100000000 超出 0xFFFFFFFF",
            "Shifted last address 0x100000000 exceeds 0xFFFFFFFF (shift 1 B)",
        ),
    ] {
        let m = crate::workspace::transfer_error(&e);
        assert_eq!(m.zh, zh);
        assert_eq!(m.en, en);
    }
}

#[test]
fn language_non_regular_source_and_os_diagnostics() {
    use bineditor_tool_core::SourceInfo;
    let temp = crate::workspace::tests::Temp::new();
    let path = temp.0.join("source.bin");
    std::fs::write(&path, [0xa5]).unwrap();
    let source = SourceInfo::probe(&path).unwrap();
    std::fs::remove_file(&path).unwrap();

    let errors = || {
        [
            SourceInfo::probe(&path).unwrap_err(),
            source.verify_snapshot().unwrap_err(),
        ]
    };
    let os = std::fs::metadata(&path).unwrap_err().to_string();
    for error in errors() {
        let message = Message::error(&error);
        assert!(message.zh.contains(&os) && message.en.contains(&os));
    }

    std::fs::create_dir(&path).unwrap();
    for error in errors() {
        let message = Message::error(&error);
        assert!(message.zh.contains("一般檔案") && !message.zh.contains("系統"));
        assert!(!message.zh.chars().any(|c| c.is_ascii_alphabetic()));
        assert!(message.en.contains("regular file") && !message.en.contains("OS:"));
    }
}

#[test]
fn language_background_copy_across_unrelated_close_and_paste() {
    for discard in [None, Some(false), Some(true)] {
        let mut h = EditUi::new();
        let dst = h.open("dst.bin", &[0x88], false);
        let other = h.open("other.bin", &[0], false);
        if discard.is_some() {
            assert!(h.app.ws.overwrite(0, 1, 0));
        }
        let source = h.open("source.bin", &[0xa5], true);
        h.app.ws.test_clipboard(Some("CD"), false);
        let (release, cancelled) = h.app.ws.hold_visible_read_for_test(&h.ctx);
        h.app.ws.copy(&h.ctx);
        h.app.ws.request_close(Close::Page(other));
        if let Some(discard) = discard {
            assert_eq!(h.app.ws.discard_prompt, Some(Close::Page(other)));
            if !discard {
                release.send(()).unwrap();
                phase3b_wait(&mut h, |h| !h.app.ws.busy());
                assert!(h.app.ws.grid_copy_pending());
                assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("CD"));
                h.click("Cancel");
            } else {
                h.frame(vec![]);
                h.click("Discard");
                release.send(()).unwrap();
            }
        } else {
            release.send(()).unwrap();
        }
        assert_eq!(h.tab().id, source);
        assert!(!cancelled());
        choose_language(&mut h, "繁體中文");
        phase3b_wait(&mut h, |h| !h.app.ws.grid_copy_pending());
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("A5"));
        assert_eq!(
            h.app.ws.tabs.iter().any(|t| t.id == other),
            discard == Some(false)
        );
        h.app.ws.switch(dst);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::V, EditUi::ctrl(), None);
        transfer_ready(&mut h);
        let out = h.frame(vec![]);
        assert!(status_readable(&out, "88 → A5").is_some());
        h.click("覆寫 1 位元組");
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        phase3b_data(&h, &[0xa5]);
        h.frame(vec![]);
        h.click("復原");
        phase3b_data(&h, &[0x88]);
    }
}

#[test]
fn language_paste_snapshot_and_failed_import_keep_redo() {
    for (lang, apply, undo, redo) in [
        (Lang::Zh, "覆寫 4 位元組", "復原", "重做"),
        (Lang::En, "Overwrite 4 Bytes", "Undo", "Redo"),
    ] {
        let mut h = EditUi::new();
        h.app.ws.set_language(lang);
        h.open("target.bin", &[17, 34, 51, 68], false);
        hex_select(&mut h, 0, 3);
        h.app.ws.test_clipboard(Some("00 35 46 f7"), false);
        h.key(Key::V, EditUi::ctrl(), None);
        transfer_ready(&mut h);
        h.app.ws.test_clipboard(Some("AB CD"), false);
        h.click(apply);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        phase3b_data(&h, &[0, 0x35, 0x46, 0xf7]);
        h.frame(vec![]);
        h.click(undo);
        phase3b_data(&h, &[17, 34, 51, 68]);
        let state = (
            h.tab().content_version(),
            h.tab().position.selection,
            h.app.ws.history_summary(),
        );
        for (record, zh, en) in [
            (
                ":01100300BB30",
                "第 2 行的 Intel HEX 校驗碼錯誤",
                "Intel HEX line 2: checksum mismatch",
            ),
            (
                ":01100000BB34",
                "位址 0x1000 衝突，行號 1、2",
                "conflict at 0x1000: lines 1 and 2",
            ),
        ] {
            std::fs::write(
                h.temp.0.join("bad.hex"),
                format!(":01100000AA45\n{record}\n:00000001FF\n"),
            )
            .unwrap();
            transfer_picker(&mut h, "bad.hex");
            phase3b_wait(&mut h, |h| {
                h.app.transfer.as_ref().is_some_and(TransferDialog::failed)
            });
            h.frame(vec![]);
            assert!(
                status_readable(&h.frame(vec![]), if lang == Lang::Zh { zh } else { en }).is_some()
            );
            h.key(Key::Escape, Modifiers::NONE, None);
            assert_eq!(
                state,
                (
                    h.tab().content_version(),
                    h.tab().position.selection,
                    h.app.ws.history_summary()
                )
            );
            phase3b_data(&h, &[17, 34, 51, 68]);
        }
        h.click(redo);
        phase3b_data(&h, &[0, 0x35, 0x46, 0xf7]);
        assert_eq!(
            std::fs::read(h.temp.0.join("target.bin")).unwrap(),
            [17, 34, 51, 68]
        );
    }
}
#[test]
fn language_new_documents_and_numeric_errors() {
    for (lang, new, create, invalid, overflow, untitled) in [
        (Lang::Zh, "新增", "建立", "無效數字", "數值溢位", "未命名"),
        (
            Lang::En,
            "New",
            "Create",
            "Invalid number",
            "Number overflow",
            "Untitled",
        ),
    ] {
        let mut h = EditUi::new();
        h.app.ws.set_language(lang);
        h.frame(vec![]);
        h.click(new);
        for (bad, reason) in [("3g", invalid), ("18446744073709551616", overflow)] {
            h.app.new_dialog.as_mut().unwrap().size = bad.into();
            h.frame(vec![]);
            assert!(status_readable(&h.frame(vec![]), reason).is_some());
            h.click(create);
            assert!(h.app.ws.tabs.is_empty());
        }
        let d = h.app.new_dialog.as_mut().unwrap();
        d.size = "5".into();
        d.set_pattern("FF 03");
        h.click(create);
        phase3b_wait(&mut h, |h| !h.app.ws.tabs.is_empty());
        let id = h.tab().id;
        phase3b_data(&h, &[255, 3, 255, 3, 255]);
        h.click(new);
        let d = h.app.new_dialog.as_mut().unwrap();
        d.inclusive_end = true;
        d.unit = AddressUnit::TwoBytes;
        d.size = "255".into();
        h.click(create);
        phase3b_wait(&mut h, |h| h.app.ws.tabs.len() == 2);
        assert_eq!(h.tab().position.bounds.len(), 512);
        assert_eq!(
            h.app.ws.tabs[0].name().get(lang),
            format!("{untitled} {id}")
        );
        assert_ne!(h.tab().id, id);
    }
}

#[test]
fn language_view_preserves_grid_keyboard_owner() {
    let mut h = EditUi::new();
    let original = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    let id = h.open("A.bin", &original, false);
    h.click("09");
    for _ in 0..2 {
        h.typing(Key::A, "a");
    }
    let undo = |h: &mut EditUi| h.key(Key::Z, EditUi::ctrl(), None);
    let redo = |h: &mut EditUi| h.key(Key::Y, EditUi::ctrl(), None);
    undo(&mut h);
    redo(&mut h);
    assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
    undo(&mut h);
    let state = |h: &EditUi| {
        (
            h.tab().id,
            h.tab().content_version(),
            h.tab().position.selection,
            h.app.ws.history_summary(),
        )
    };
    let saved = state(&h);
    assert!(h.ctx.memory(|m| m.has_focus(grid::grid_id())));
    // A shortcut delivered with the release still belongs to the menu.
    // The very next frame must accept a fresh shortcut without an idle frame.
    open_language(&mut h);
    click_appearance(&mut h);
    let pos = find_text(&h.frame(vec![]), "繁體中文").unwrap();
    let pointer = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let shortcut = |pressed| egui::Event::Key {
        key: Key::Y,
        physical_key: Some(Key::Y),
        pressed,
        repeat: false,
        modifiers: EditUi::ctrl(),
    };
    h.frame(vec![egui::Event::PointerMoved(pos), pointer(true)]);
    h.frame(vec![pointer(false), shortcut(true), shortcut(false)]);
    assert_eq!(state(&h), saved);
    confirm_preferences(&mut h);
    assert_eq!(h.app.ws.lang, Lang::Zh);
    assert_eq!(state(&h), saved);
    redo(&mut h);
    assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
    choose_language(&mut h, "English");
    undo(&mut h);
    assert_eq!(h.tab().cell(9), Cell::Data(9));
    choose_language(&mut h, "System");
    h.typing(Key::B, "b");
    assert!(h.app.grid.draft.is_some());
    choose_language(&mut h, "English");
    assert!(h.app.grid.draft.is_none());
    assert_eq!(h.tab().cell(9), Cell::Data(9));
    for _ in 0..2 {
        h.typing(Key::B, "b");
    }
    assert_eq!(h.tab().cell(9), Cell::Data(0xbb));
    h.click("View");
    hover_language(&mut h);
    click_appearance(&mut h);
    h.click("Light");
    confirm_preferences(&mut h);
    undo(&mut h);
    assert_eq!(h.tab().cell(9), Cell::Data(9));
    assert_eq!(h.tab().id, id);
    assert_eq!(std::fs::read(h.temp.0.join("A.bin")).unwrap(), original);
}

#[test]
fn language_view_does_not_claim_unowned_input() {
    let mut h = EditUi::new();
    let other = h.open("other.bin", &[2], false);
    h.open("current.bin", &[1], false);
    // Escape and window deactivation must retire the pending owner.
    open_language(&mut h);
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert_eq!(h.app.preference, Preference::System);
    h.click("01");
    open_language(&mut h);
    h.frame_with_focus(vec![], false);
    h.frame(vec![]);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    h.ctx.memory_mut(|m| m.surrender_focus(grid::grid_id()));
    choose_language(&mut h, "繁體中文");
    assert!(!h.ctx.memory(|m| m.has_focus(grid::grid_id())));
    h.typing(Key::A, "a");
    assert!(h.app.grid.draft.is_none());
    // Simulate another document becoming active while the menu is open.
    h.click("01");
    open_language(&mut h);
    h.app.ws.switch(other);
    click_appearance(&mut h);
    h.click("English");
    confirm_preferences(&mut h);
    h.frame(vec![]);
    assert_eq!(h.app.ws.lang, Lang::En);
    assert!(!h.ctx.memory(|m| m.has_focus(grid::grid_id())));
    phase3b_data(&h, &[2]);
    h.click("02");
    focus_go_to(&mut h);
    let field = h.ctx.memory(|m| m.focused()).unwrap();
    assert_ne!(field, grid::grid_id());
    h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "編".into(),
        active_range_chars: None,
    })]);
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(h.app.number.is_some());
    assert_eq!(h.ctx.memory(|m| m.focused()), Some(field));
    assert_eq!(h.tab().content_version(), 0);
}

#[test]
fn language_view_cross_menu_keyboard_owner() {
    let mut h = EditUi::new();
    let data = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    h.open("A.bin", &data, false);
    h.click("04");
    for _ in 0..2 {
        h.typing(Key::A, "a");
    }
    h.key(Key::Z, EditUi::ctrl(), None);
    let hover = |h: &mut EditUi, label: &str| {
        let pos = find_text(&h.frame(vec![]), label).unwrap();
        h.frame(vec![egui::Event::PointerMoved(pos)]);
        h.frame(vec![]);
        assert!(egui::Popup::is_any_open(&h.ctx));
    };
    let state = |h: &EditUi| {
        (
            h.tab().id,
            h.tab().content_version(),
            h.tab().position.selection,
            h.app.ws.history_summary(),
        )
    };
    let saved = state(&h);
    h.click("File");
    hover(&mut h, "View");
    hover_language(&mut h);
    click_appearance(&mut h);
    h.click("繁體中文");
    confirm_preferences(&mut h);
    assert_eq!(h.app.ws.lang, Lang::Zh);
    assert_eq!(state(&h), saved);
    h.key(Key::Y, EditUi::ctrl(), None);
    assert_eq!(h.tab().cell(4), Cell::Data(0xaa));
    h.key(Key::Z, EditUi::ctrl(), None);
    h.click("檢視");
    for label in ["檔案", "編輯", "搜尋", "檢視"] {
        hover(&mut h, label);
    }
    hover_language(&mut h);
    click_appearance(&mut h);
    h.click("English");
    confirm_preferences(&mut h);
    assert_eq!(h.app.ws.lang, Lang::En);
    for _ in 0..2 {
        h.typing(Key::B, "b");
    }
    assert_eq!(h.tab().cell(4), Cell::Data(0xbb));
    h.click("Edit");
    hover(&mut h, "View");
    hover_language(&mut h);
    click_appearance(&mut h);
    h.click("Light");
    confirm_preferences(&mut h);
    h.key(Key::Z, EditUi::ctrl(), None);
    // Ending a menu session must not lend its focus to the next one.
    let saved = state(&h);
    h.click("Search");
    hover(&mut h, "View");
    hover_language(&mut h);
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert_eq!(h.app.ws.lang, Lang::En);
    h.ctx.memory_mut(|m| m.surrender_focus(grid::grid_id()));
    h.click("File");
    hover(&mut h, "View");
    hover_language(&mut h);
    click_appearance(&mut h);
    h.click("繁體中文");
    confirm_preferences(&mut h);
    assert_eq!(h.app.ws.lang, Lang::Zh);
    h.key(Key::Y, EditUi::ctrl(), None);
    assert!(!h.ctx.memory(|m| m.has_focus(grid::grid_id())));
    assert_eq!(state(&h), saved);
    phase3b_data(&h, &data);
    assert_eq!(std::fs::read(h.temp.0.join("A.bin")).unwrap(), data);
}

#[test]
fn search_field_clipboard_language_and_first_key() {
    let mut h = EditUi::new();
    h.key(Key::F3, Modifiers::NONE, None);
    assert!(!h.app.search.open);
    h.open("A.bin", &[0x11, 0xaa, 0xaa, 0xaa], false);
    h.key(Key::F3, Modifiers::SHIFT, None);
    h.frame(vec![]);
    assert!(h.app.owns_search(&h.ctx));
    h.frame(vec![egui::Event::Paste("Aa AA".into())]);
    h.frame(vec![]);
    assert_eq!(h.tab().search.text, "Aa AA");
    h.key(Key::F3, Modifiers::NONE, None);
    for _ in 0..100 {
        h.frame(vec![]);
        if !h.app.ws.busy() {
            break;
        }
    }
    assert_eq!(h.tab().search.hit.unwrap(), ByteRange::new(1, 3).unwrap());
    assert!(h.app.owns_search(&h.ctx));
    h.key(Key::Enter, Modifiers::NONE, None);
    assert!(h.tab().search.text.contains('\n'));
    h.key(Key::A, EditUi::ctrl(), None);
    h.key(Key::Delete, Modifiers::NONE, None);
    assert!(h.tab().search.text.is_empty());
    h.click("Search");
    let view = find_text(&h.frame(vec![]), "View").unwrap();
    h.frame(vec![egui::Event::PointerMoved(view)]);
    hover_language(&mut h);
    click_appearance(&mut h);
    h.click("繁體中文");
    confirm_preferences(&mut h);
    assert_eq!(h.app.ws.lang, Lang::Zh);
    assert!(h.app.owns_search(&h.ctx));
    h.typing(Key::F, "f");
    assert_eq!(h.tab().search.text, "f");
    h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "候".into(),
        active_range_chars: None,
    })]);
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(h.app.search.open);
    h.frame(vec![egui::Event::Ime(egui::ImeEvent::Commit("選".into()))]);
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(!h.app.search.open);
    assert_eq!(h.tab().content_version(), 0);
    phase3b_data(&h, &[0x11, 0xaa, 0xaa, 0xaa]);
}

#[test]
fn search_field_waits_for_copy_and_discards_interrupted_paste() {
    for interrupt in ["", "type", "selection", "close", "focus", "failure"] {
        let mut h = EditUi::new();
        h.open("A.bin", &[0xa5, 0x12], true);
        h.app.ws.test_clipboard(Some("CD"), interrupt == "failure");
        let (release, _) = h.app.ws.hold_visible_read_for_test(&h.ctx);
        h.key(Key::C, EditUi::ctrl(), None);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("12".into())]);
        h.key(Key::A, EditUi::ctrl(), None);
        h.key(Key::V, EditUi::ctrl(), None);
        assert!(h.app.ws.field_read_pending());
        match interrupt {
            "type" => h.typing(Key::B, "b"),
            "selection" => h.key(Key::ArrowLeft, Modifiers::NONE, None),
            "close" => {
                h.key(Key::Escape, Modifiers::NONE, None);
                h.key(Key::F, EditUi::ctrl(), None)
            }
            "focus" => {
                h.frame_with_focus(vec![], false);
            }
            _ => {}
        }
        release.send(()).unwrap();
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert_eq!(
            h.tab().search.text,
            match interrupt {
                "" => "A5",
                "type" => "b",
                _ => "12",
            },
            "{interrupt}"
        );
        assert_eq!(h.app.ws.failure.is_some(), interrupt == "failure");
        assert_eq!(h.tab().content_version(), 0);
    }
}

#[test]
fn search_step_reopens_only_for_current_invalid_input() {
    for (i, text) in ["A", "g", "", " \t\n", "F F", "AA B", "0xFF", "ＡＡ", "AA??"]
        .iter()
        .enumerate()
    {
        let mut h = EditUi::new();
        h.open("A.bin", &[0xaa, 0xbb, 0xaa], false);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("aa".into())]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.key(Key::F3, Modifiers::NONE, None);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert!(!h.app.search.open);
        assert_eq!(h.tab().search.hit.unwrap().start(), 0);
        h.key(Key::F, EditUi::ctrl(), None);
        h.key(Key::A, EditUi::ctrl(), None);
        h.key(Key::Delete, Modifiers::NONE, None);
        h.frame(vec![egui::Event::Text((*text).into())]);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.search.open);
        let back = i % 2 == 1;
        if i < 4 {
            h.key(
                Key::F3,
                Modifiers {
                    shift: back,
                    ..Default::default()
                },
                None,
            );
        } else {
            h.click("Search");
            h.click(if back {
                "Previous (Shift+F3)"
            } else {
                "Next (F3)"
            });
        }
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        h.frame(vec![]);
        assert!(h.app.search.open, "{text:?}");
        assert!(h.app.owns_search(&h.ctx), "{text:?}");
        assert_eq!(h.tab().search.text, *text);
        assert_eq!(
            h.tab().search.status.get(Lang::En),
            "Enter complete HEX bytes"
        );
        assert!(h.tab().search.hit.is_none() && h.tab().search.list.is_none());
        assert_eq!(h.tab().content_version(), 0);
    }
}

#[test]
fn search_typing_keeps_focus_through_background_open() {
    use crate::workspace::tests::{hold_checked_open, wait_for_checked_open};
    for repeat in [false, true] {
        let mut h = EditUi::new();
        let a = h.open("A.bin", &[1], false);
        let path = h.temp.0.join("B.bin");
        if repeat {
            h.open("B.bin", &[2], false);
            h.app.ws.switch(a);
            h.frame(vec![]);
        } else {
            std::fs::write(&path, [2]).unwrap();
        }
        let release = hold_checked_open(&mut h.app.ws, &h.ctx, path, repeat);
        h.key(Key::F, EditUi::ctrl(), None);
        h.typing(Key::A, "a");
        assert!(h.app.owns_search(&h.ctx));
        release.send(()).unwrap();
        wait_for_checked_open(&h.app.ws);
        h.frame(vec![]);
        h.frame(vec![]);
        h.typing(Key::B, "b");
        h.typing(Key::C, "c");
        assert_eq!(h.app.ws.active, Some(a));
        assert!(h.app.owns_search(&h.ctx));
        assert_eq!(h.tab().search.text, "abc");
        let b = &h.app.ws.tabs[1];
        assert_eq!(b.cell(0), Cell::Data(2));
        assert_eq!(b.content_version(), 0);
        assert_eq!(h.app.ws.history_summary().undo, 0);
    }
}

#[test]
fn search_controls_reject_interrupted_clicks() {
    let mut h = EditUi::new();
    let a = h.open("A.bin", &[0, 0xaa], false);
    h.app.ws.active_tab_mut().unwrap().search.text = "aa".into();
    h.open("B.bin", &[0, 0xbb], false);
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("bb".into())]);
    h.frame(vec![]);
    for label in ["Use current selection", "Next", "List all"] {
        let pos = find_text(&h.frame(vec![]), label).unwrap();
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
        if label == "Next" {
            h.frame_with_focus(vec![], false);
            h.frame(vec![]);
        } else {
            h.key(Key::Tab, EditUi::ctrl(), None);
        }
        h.frame(vec![button(false)]);
        h.frame(vec![]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        let s = &h.tab().search;
        assert!(
            s.fixed.is_none() && s.hit.is_none() && s.list.is_none(),
            "{label}"
        );
    }
    assert_ne!(h.app.ws.active, Some(a));
    h.click("Next");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().search.hit.unwrap().start(), 1);
}

#[test]
fn search_row_selection_keeps_the_visible_batch() {
    let mut h = EditUi::new();
    h.open("rows.bin", &[0xaa; 128], false);
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("aa".into())]);
    h.frame(vec![]);
    h.click("List all");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    let anchor = status_readable_line(&h.frame(vec![]), "0x2   (").unwrap();
    h.frame(vec![
        egui::Event::PointerMoved(anchor),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -480.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        },
    ]);
    for _ in 0..30 {
        h.frame(vec![]);
    }
    let pos = status_readable_line(&h.frame(vec![]), "0x16   (").unwrap();
    for _ in 0..2 {
        status_click(&mut h, pos);
        h.frame(vec![]);
        assert_eq!(h.tab().search.hit.unwrap().start(), 22);
        assert!(status_readable_line(&h.frame(vec![]), "0x16   (").is_some());
    }
}

#[test]
fn replace_preview_confirm_once_and_preserve_draft() {
    let mut h = EditUi::new();
    h.open("replace.bin",&[0xaa;6],false);
    h.key(Key::H,EditUi::ctrl(),None);
    h.frame(vec![]);
    assert!(h.app.owns_search(&h.ctx));
    h.frame(vec![egui::Event::Text("AA AA".into())]);
    h.key(Key::H,EditUi::ctrl(),None);
    h.frame(vec![]);
    assert!(h.app.owns_replacement(&h.ctx));
    h.frame(vec![egui::Event::Text("11 22".into())]);
    h.click("Preview replace all");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    phase3b_data(&h,&[0xaa;6]);
    assert!(h.app.search.replace_plan.is_some(),"pending={:?} q={:?} p={:?} notice={:?} failure={:?}",h.app.search.replace_pending,h.app.search.replacement,h.tab().search.text,h.app.ws.notice.as_ref().map(|m|m.get(Lang::En)),h.app.ws.failure.as_ref().map(|m|m.get(Lang::En)));
    for _ in 0..20 {
        let out=h.frame(vec![]);
        if find_text(&out, "Replace all 3").is_some() {break;}
        let pos=find_text(&out,"Preview replace all").unwrap();
        h.frame(vec![egui::Event::PointerMoved(pos),egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,-80.),phase:egui::TouchPhase::Move,source:egui::MouseWheelSource::Unknown,modifiers:Modifiers::NONE}]);
    }
    h.click("Replace all 3");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h,&[0x11,0x22,0x11,0x22,0x11,0x22]);
    assert_eq!(h.app.ws.history_summary().steps,1);
    h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
    assert!(h.app.owns_replacement(&h.ctx));
    assert_eq!(h.app.search.replacement,"11 22");
    assert!(h.tab().search.hit.is_none());
    h.app.execute(Command::Undo,&h.ctx);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h,&[0xaa;6]);
    assert_eq!(h.app.search.replacement,"11 22");
    assert_eq!(std::fs::read(h.temp.0.join("replace.bin")).unwrap(),[0xaa;6]);
}

#[test]
fn replace_current_requires_real_match_and_clears_draft_on_switch() {
    let mut h=EditUi::new();
    let a=h.open("a-replace.bin",&[0xaa;3],false);
    h.key(Key::F,EditUi::ctrl(),None);h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA AA".into())]);
    h.key(Key::F3,Modifiers::NONE,None);
    phase3b_wait(&mut h,|h|!h.app.ws.busy());
    h.key(Key::F3,Modifiers::NONE,None);
    phase3b_wait(&mut h,|h|!h.app.ws.busy());
    assert_eq!(h.tab().search.hit,Some(ByteRange::new(1,3).unwrap()));
    h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
    h.frame(vec![egui::Event::Text("11 22".into())]);
    h.click("Replace current match");
    phase3b_wait(&mut h,|h|!h.app.ws.busy());
    phase3b_data(&h,&[0xaa,0x11,0x22]);
    assert_eq!(h.app.ws.history_summary().steps,1);
    assert_eq!(h.app.search.replacement,"11 22");
    assert!(h.tab().search.hit.is_none());
    h.click("Replace current match");h.frame(vec![]);
    phase3b_data(&h,&[0xaa,0x11,0x22]);
    let b=h.open("b-replace.bin",&[0x33],false);
    assert_ne!(a,b);
    h.frame(vec![]);assert!(h.app.search.replacement.is_empty());
    h.app.ws.switch(a);h.frame(vec![]);assert!(h.app.search.replacement.is_empty());
    phase3b_data(&h,&[0xaa,0x11,0x22]);
}

#[test]
fn replace_fixed_scope_and_interrupted_confirmation_gesture() {
    let mut h=EditUi::new();h.screen=egui::vec2(1200.,900.);
    h.open("fixed-replace.bin",&[0xaa;6],false);
    h.app.ws.active_tab_mut().unwrap().position.choose_selection(crate::model::Selection{anchor:4,cursor:1},20);
    h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA AA".into())]);h.click("Use current selection");
    h.key(Key::F3,Modifiers::NONE,None);phase3b_wait(&mut h,|h|!h.app.ws.busy());
    h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);h.frame(vec![egui::Event::Text("11 22".into())]);
    h.click("Preview replace all");phase3b_wait(&mut h,|h|!h.app.ws.busy());h.frame(vec![]);
    assert_eq!(h.app.search.replace_plan.as_ref().unwrap().0.preview().hits,2);
    h.key(Key::Escape,Modifiers::NONE,None);phase3b_data(&h,&[0xaa;6]);assert_eq!(h.app.search.replacement,"11 22");
    h.click("Preview replace all");phase3b_wait(&mut h,|h|!h.app.ws.busy());
    for _ in 0..20 {
        let out=h.frame(vec![]);
        if find_text(&out,"Replace all 2").is_some(){break;}
        let pos=find_text(&out,"Preview replace all").unwrap();
        h.frame(vec![egui::Event::PointerMoved(pos),egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,-80.),phase:egui::TouchPhase::Move,source:egui::MouseWheelSource::Unknown,modifiers:Modifiers::NONE}]);
    }
    let pos=find_text(&h.frame(vec![]),"Replace all 2").unwrap();
    h.frame(vec![egui::Event::PointerMoved(pos),egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed:true,modifiers:Modifiers::NONE}]);
    h.frame_with_focus(vec![],false);
    h.frame(vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed:false,modifiers:Modifiers::NONE}]);
    phase3b_data(&h,&[0xaa;6]);assert_eq!(h.app.ws.history_summary().steps,0);
    h.click("Replace all 2");phase3b_wait(&mut h,|h|!h.app.ws.busy());
    phase3b_data(&h,&[0xaa,0x11,0x22,0x11,0x22,0xaa]);
    assert_eq!(h.app.ws.history_summary().steps,1);
}

#[test]
fn replace_readonly_and_two_field_input_routing() {
    let mut h=EditUi::new();h.open("readonly-replace.bin",&[0xaa;2],true);
    h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
    assert!(!h.app.owns_replacement(&h.ctx));assert!(h.app.ws.start_replace(false,"11".into(),&h.ctx).is_err());
    h.key(Key::F,EditUi::ctrl(),None);h.frame(vec![egui::Event::Text("AA".into())]);
    h.key(Key::F3,Modifiers::NONE,None);phase3b_wait(&mut h,|h|!h.app.ws.busy());assert!(h.tab().search.hit.is_some());
    phase3b_data(&h,&[0xaa;2]);h.key(Key::Escape,Modifiers::NONE,None);
    h.open("editable-replace.bin",&[0xaa;2],false);h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
    h.frame(vec![egui::Event::Paste("AA".into())]);h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
    h.frame(vec![egui::Event::Paste("11".into())]);assert_eq!(h.app.search.replacement,"11");
    h.key(Key::Enter,Modifiers::NONE,None);assert!(h.app.search.replacement.contains('\n'));
    for _ in 0..60 {h.frame(vec![]);}
    h.key(Key::A,EditUi::ctrl(),None);h.key(Key::Delete,Modifiers::NONE,None);assert!(h.app.search.replacement.is_empty());
    h.key(Key::Z,EditUi::ctrl(),None);assert!(!h.app.search.replacement.is_empty());
    assert_eq!(h.tab().search.text,"AA");assert_eq!(h.tab().content_version(),0);
    h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit{text:"候".into(),active_range_chars:None})]);h.key(Key::Escape,Modifiers::NONE,None);
    assert!(h.app.search.open);
    h.frame(vec![egui::Event::Ime(egui::ImeEvent::Commit("選".into()))]);
    h.key(Key::Escape,Modifiers::NONE,None);assert!(!h.app.search.open);
    assert!(h.app.search.replacement.is_empty());phase3b_data(&h,&[0xaa;2]);
}

#[test]
fn replace_preview_bilingual_narrow_labels_return_and_confirm() {
    for lang in [Lang::En,Lang::Zh] {
      for (format,name,data) in [
        ("BIN","narrow-%-same.bin",&[0xaa,0,0xaa][..]),
        ("Intel HEX","narrow-同名.hex",&b":01000000AA55\n:01000200AA53\n:00000001FF\n"[..]),
      ] {
       for insert in [false,true] {
        let mut h=EditUi::new();
        h.screen=if insert {egui::vec2(848.,550.)} else {egui::vec2(680.,440.)};
        if insert { h.ctx.set_zoom_factor(1.25); }
        h.app.ws.set_language(lang);
        h.open(name,data,false);
        if insert { h.key(Key::Insert,Modifiers::NONE,None); h.frame(vec![]); }
        assert_eq!(h.tab().mode == EditMode::Insert,insert);
        let out=h.frame(vec![]);
        if insert && format=="Intel HEX" {
            assert!(status_texts(&out).iter().any(|(text,_,_)|
                text.contains(lang.text("格線插入", "Grid insertion"))));
        }
        h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
        h.frame(vec![egui::Event::Text("AA".into())]);
        h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
        h.frame(vec![egui::Event::Text("BB".into())]);
        let visible = |h:&mut EditUi, phrase:&str| {
            for _ in 0..40 {
                let out=h.frame(vec![]);
                if let Some(pos)=status_readable_line(&out,phrase) {return pos;}
                let title=*find_texts(&out,lang.text("搜尋 HEX","Find HEX")).last().unwrap();
                h.frame(vec![egui::Event::PointerMoved(title+egui::vec2(0.,110.)),egui::Event::MouseWheel{
                    unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.,-50.),phase:egui::TouchPhase::Move,
                    source:egui::MouseWheelSource::Unknown,modifiers:Modifiers::NONE
                }]);
            }
            let out=h.frame(vec![]);panic!("not readable in {:?}: {phrase}; {:?}",h.screen,status_texts(&out));
        };
        let start=visible(&mut h,lang.text("預覽全部取代","Preview replace all"));
        status_click(&mut h,start);
        phase3b_wait(&mut h,|h|!h.app.ws.busy());h.frame(vec![]);
        assert!(h.app.search.replace_plan.is_some());
        // Read all of the essential fields in their actual displayed order.
        for phrase in [format,lang.text("目前記憶體內容","Current memory contents"),
            lang.text("等長覆寫","Equal-length overwrite"),
            lang.text("後段位址不移動","no address shift")] {
            visible(&mut h,phrase);
        }
        if format=="Intel HEX" {
            visible(&mut h,lang.text("空缺不變","gaps unchanged"));
            visible(&mut h,lang.text("起始記錄不變","Start records unchanged"));
        }
        for phrase in ["P: AA → Q: BB","n = 1 Bytes",lang.text("全檔:","Full file:"),
            lang.text("筆數: 2","Matches: 2"),lang.text("首尾跨度:","First-to-last span:")] {
            visible(&mut h,phrase);
        }
        let confirm=visible(&mut h,lang.text("全部取代 2","Replace all 2"));
        if insert {
            status_click(&mut h,confirm);
            phase3b_wait(&mut h,|h|!h.app.ws.busy());
            assert_eq!(h.tab().cell(0),Cell::Data(0xbb));
            assert_eq!(h.tab().cell(2),Cell::Data(0xbb));
            assert_eq!(h.tab().cell(1),if format=="BIN" {Cell::Data(0)} else {Cell::Gap});
        } else { h.key(Key::Escape,Modifiers::NONE,None); }
        assert!(h.app.search.replace_plan.is_none());
        assert_eq!(h.app.search.replacement,"BB");
        assert_eq!(h.tab().content_version(),u64::from(insert));
        assert_eq!(h.app.ws.history_summary().steps,usize::from(insert));
        assert_eq!(std::fs::read(h.temp.0.join(name)).unwrap(),data);
        eprintln!("preview {lang:?}/{format}/insert={insert} zoom={} readable",h.ctx.zoom_factor());
       }
      }
    }
}


#[test]
fn replace_boundary_after_tab_switch_requires_fresh_location() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1200., 900.);
    let b = h.open("current-b.bin", &[0x55], false);
    let a = h.open("current-a.bin", &[0, 0xaa], false);
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA".into())]);
    h.key(Key::F3, Modifiers::NONE, None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let first = Some(ByteRange::new(1, 2).unwrap());
    assert_eq!(h.tab().search.replacement_hit(), first);
    h.key(Key::Tab, EditUi::ctrl(), None);
    h.frame(vec![]);
    assert_eq!(h.tab().id, b);
    h.key(Key::Tab, EditUi::ctrl(), None);
    h.frame(vec![]);
    assert_eq!(h.tab().id, a);
    assert!(h.tab().search.replacement_hit().is_none());
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("BB".into())]);
    assert_eq!(h.app.search.replacement, "BB");
    h.click("Replace current match");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().cell(1), Cell::Data(0xaa));
    h.click("Next");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let auth = h.tab().search.replacement_hit().is_some();
    eprintln!(
        "post-boundary status={:?}, authorization={auth}",
        h.tab().search.status.get(Lang::En)
    );
    h.click("Replace current match");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    let actual = (
        auth,
        h.tab().cell(1),
        h.tab().content_version(),
        h.app.ws.history_summary().steps,
    );
    assert_eq!(
        std::fs::read(h.temp.0.join("current-a.bin")).unwrap(),
        [0, 0xaa]
    );
    assert_eq!(actual, (false, Cell::Data(0xaa), 0, 0));
    // A fresh successful location, not the boundary response, authorizes writing.
    h.click("AA");
    h.key(Key::F3, Modifiers { shift: true, ..Default::default() }, None);
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().search.replacement_hit(), first);
    h.click("Replace current match");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.tab().cell(1), Cell::Data(0xbb));
}

#[test]
fn replace_repeat_open_first_frame_keeps_its_own_text() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1200., 900.);
    let b = h.open("repeat-b.bin", &[0xff, 0x11], false);
    let bp = h.temp.0.join("repeat-b.bin");
    h.key(Key::F, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("11".into())]);
    assert_eq!(h.tab().search.text, "11");
    h.click("FF");
    h.frame(vec![]);
    let a = h.open("repeat-a.bin", &[0xfe, 0xaa], false);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA".into())]);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("BB".into())]);
    assert_eq!(h.tab().search.text, "AA");
    assert_eq!(h.app.search.replacement, "BB");
    h.click("FE");
    h.frame(vec![]);
    assert!(h.ctx.memory(|m| m.has_focus(grid::grid_id())));
    // Standard opening path after the picker, no injected worker or poll.
    h.app.ws.launch_open(
        OpenRequest::selected(bp.clone(), OpenOptions::default()).unwrap(),
        &h.ctx,
    );
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while h.app.ws.opening() {
        h.frame(vec![]);
        assert!(std::time::Instant::now() < until);
    }
    assert_ne!(a, b);
    assert_eq!(h.tab().id, b);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    assert_eq!(h.tab().search.text, "11");
    let q = h.app.search.replacement.clone();
    h.click("Preview replace all");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    let samples = h
        .app
        .search
        .replace_plan
        .as_ref()
        .map(|(plan, _, _)| plan.preview().samples.clone());
    eprintln!("repeat-open B: P=11 Q={q:?}, preview samples={samples:?}");
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert_eq!(h.tab().cell(1), Cell::Data(0x11));
    assert_eq!(std::fs::read(bp).unwrap(), [0xff, 0x11]);
    assert!(
        q.is_empty() && samples.is_none(),
        "A replacement text became usable in B"
    );
    h.click("Search");
    h.click("Replace HEX (Ctrl+H)");
    h.frame(vec![]);
    assert!(h.app.owns_replacement(&h.ctx));
    h.frame(vec![egui::Event::Text("22".into())]);
    h.click("Preview replace all");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    assert_eq!(h.app.search.replace_plan.as_ref().unwrap().0.preview().samples, [(1, 0x11, 0x22)]);
}

#[test]
fn replace_same_frame_tab_roundtrip_clears_text() {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1200., 900.);
    let b = h.open("sameframe-b.bin", &[0xff, 0xaa], false);
    let a = h.open("sameframe-a.bin", &[0xfe, 0xaa], false);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA".into())]);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("BB".into())]);
    assert_eq!(h.tab().search.text, "AA");
    assert_eq!(h.app.search.replacement, "BB");
    let pos = find_texts(&h.frame(vec![]), "sameframe-a.bin")
        .into_iter()
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .unwrap();
    let mouse = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let key = |pressed| egui::Event::Key {
        key: Key::Tab,
        physical_key: Some(Key::Tab),
        pressed,
        repeat: false,
        modifiers: EditUi::ctrl(),
    };
    h.frame(vec![egui::Event::PointerMoved(pos), mouse(true)]);
    assert_eq!(h.tab().id, a);
    let revision = |h: &EditUi, id| {
        h.app
            .ws
            .tabs
            .iter()
            .find(|t| t.id == id)
            .unwrap()
            .search
            .replacement_revision()
    };
    let before = (revision(&h, a), revision(&h, b));
    // Ctrl+Tab switches to B in keys(), mouse-up over A reselects it in tabs().
    h.frame(vec![key(true), key(false), mouse(false)]);
    h.frame(vec![]);
    let after = (revision(&h, a), revision(&h, b));
    eprintln!(
        "same-frame before={before:?} after={after:?} active={} A={a} B={b} Q={:?}",
        h.tab().id,
        h.app.search.replacement
    );
    assert_eq!(h.tab().id, a);
    assert_ne!(before.0, after.0, "A was not deactivated");
    assert_ne!(before.1, after.1, "B was not deactivated");
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert!(
        h.app.search.replacement.is_empty(),
        "Q survived a real A-B-A switch"
    );
}

fn replace_selection_return(same_frame: bool) {
    let mut h = EditUi::new();
    h.screen = egui::vec2(1200., 1100.);
    h.open("selection.bin", &[0xfe, 0xaa], false);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA".into())]);
    h.key(Key::H, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("BB".into())]);
    h.click("FE");
    h.frame(vec![]);
    h.click("Preview replace all");
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    assert!(h.app.search.replace_plan.is_some());
    if !h.ctx.memory(|m| m.has_focus(grid::grid_id())) {
        h.click("FE");
        h.frame(vec![]);
    }
    assert!(h.ctx.memory(|m| m.has_focus(grid::grid_id())));
    let start = h.app.search.replace_plan.as_ref().unwrap().2;
    assert_eq!(h.tab().position.selection.unwrap().cursor, 0);
    let before = (
        h.tab().search.control_key(),
        h.tab().search.replacement_revision(),
    );
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    if same_frame {
        h.frame(vec![
            key(Key::ArrowRight, true),
            key(Key::ArrowRight, false),
            key(Key::ArrowLeft, true),
            key(Key::ArrowLeft, false),
        ]);
    } else {
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 1);
        h.key(Key::ArrowLeft, Modifiers::NONE, None);
    }
    h.frame(vec![]);
    assert_eq!(h.tab().position.selection.unwrap().cursor, 0);
    let after = (
        h.tab().search.control_key(),
        h.tab().search.replacement_revision(),
    );
    assert_ne!(before.0, after.0, "navigation was not processed");
    let old = h.app.search.replace_plan.as_ref().map(|p| p.2);
    eprintln!(
        "selection roundtrip same_frame={same_frame} before={before:?} after={after:?} start={start} ready={old:?}"
    );
    if old.is_some() {
        for _ in 0..20 {
            let out = h.frame(vec![]);
            if find_text(&out, "Replace all 1").is_some() {
                break;
            }
            let pos = find_text(&out, "Preview replace all").unwrap();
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
        }
        h.click("Replace all 1");
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
    }
    assert_eq!(
        std::fs::read(h.temp.0.join("selection.bin")).unwrap(),
        [0xfe, 0xaa]
    );
    assert_eq!(
        (
            old,
            h.tab().cell(1),
            h.tab().content_version(),
            h.app.ws.history_summary().steps
        ),
        (None, Cell::Data(0xaa), 0, 0)
    );
}
#[test]
fn replace_same_frame_selection_roundtrip() {
    replace_selection_return(true);
}
#[test]
fn replace_separate_frames_selection_roundtrip() {
    replace_selection_return(false);
}

#[test]
fn replace_mode_roundtrip_retires_preview_and_keeps_q() {
    for same_frame in [false,true] {
        let mut h=EditUi::new();h.screen=egui::vec2(1200.,1100.);
        h.open("mode-preview.bin",&[0xfe,0xaa],false);
        h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);h.frame(vec![egui::Event::Text("AA".into())]);
        h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);h.frame(vec![egui::Event::Text("BB".into())]);
        h.click("FE");h.frame(vec![]);h.click("Preview replace all");phase3b_wait(&mut h,|h|!h.app.ws.busy());h.frame(vec![]);
        if !h.ctx.memory(|m|m.has_focus(grid::grid_id())) {h.click("FE");h.frame(vec![]);}
        assert!(h.app.search.replace_plan.is_some());
        let key=|pressed|egui::Event::Key{key:Key::Insert,physical_key:Some(Key::Insert),pressed,repeat:false,modifiers:Modifiers::NONE};
        if same_frame {h.frame(vec![key(true),key(false),key(true),key(false)]);}
        else {h.key(Key::Insert,Modifiers::NONE,None);assert!(h.app.search.replace_plan.is_none());h.key(Key::Insert,Modifiers::NONE,None);}
        h.frame(vec![]);assert_eq!(h.tab().mode,EditMode::Overwrite);
        assert!(h.app.search.replace_plan.is_none());assert_eq!(h.app.search.replacement,"BB");
        assert_eq!(h.tab().content_version(),0);assert_eq!(h.app.ws.history_summary().steps,0);
        assert_eq!(h.tab().cell(1),Cell::Data(0xaa));
        h.click("Preview replace all");phase3b_wait(&mut h,|h|!h.app.ws.busy());h.frame(vec![]);
        assert_eq!(h.app.search.replace_plan.as_ref().unwrap().0.preview().samples,[(1,0xaa,0xbb)]);
        assert_eq!(std::fs::read(h.temp.0.join("mode-preview.bin")).unwrap(),[0xfe,0xaa]);
    }
}

fn replacement_control(h: &mut EditUi, caption: &str) -> Pos2 {
    let delta = if caption == "Replace all 2" { -55.0 } else { 55.0 };
    for _ in 0..55 {
        let out = h.frame(vec![]);
        if status_readable_line(&out, caption).is_some() {
            // Wait for the existing scroll motion before using a hit position.
            for _ in 0..15 { h.frame(vec![]); }
            if let Some(pos) = status_readable_line(&h.frame(vec![]), caption) { return pos; }
        }
        let title = *find_texts(&out, "Find HEX").last().unwrap();
        h.frame(vec![
            egui::Event::PointerMoved(title + egui::vec2(0.,110.)),
            egui::Event::MouseWheel {
                unit:egui::MouseWheelUnit::Point,
                delta:egui::vec2(0.,delta),
                phase:egui::TouchPhase::Move,
                source:egui::MouseWheelSource::Unknown,
                modifiers:Modifiers::NONE,
            },
        ]);
    }
    panic!("unreachable replacement control: {caption}")
}

fn settle_replacement(h:&mut EditUi) {
    phase3b_wait(h, |h| !h.app.ws.busy());
    h.frame(vec![]);
    h.frame(vec![]);
}

fn click_replacement_control(h:&mut EditUi,caption:&str) {
    let pos=replacement_control(h,caption);
    status_click(h,pos);
    settle_replacement(h);
}

#[test]
fn replace_step_and_held_action() {
    // Both physical event orders, the earlier-frame step, and an ordinary
    // click must share the same three operation boundaries.
    for action in ["single","preview","confirm"] {
        for back in [false,true] {
            for order in ["click","split","key_first","release_first"] {
                let mut h=EditUi::new();h.screen=egui::vec2(1280.,1050.);
                let bytes=[0xaa,0,0xaa];
                h.open("held.bin",&bytes,false);
                h.key(Key::F,EditUi::ctrl(),None);h.frame(vec![]);
                h.frame(vec![egui::Event::Text("AA".into())]);
                for _ in 0..if back {2}else{1} {
                    h.key(Key::F3,Modifiers::NONE,None);settle_replacement(&mut h);
                }
                let start=if back {2}else{0};let next=2-start;
                assert_eq!(h.tab().search.replacement_hit(),Some(ByteRange::new(start,start+1).unwrap()));
                h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);
                h.frame(vec![egui::Event::Text("BB".into())]);
                let mut old=None;
                let caption=match action {
                    "single"=>"Replace current match",
                    "preview"=>"Preview replace all",
                    _=>{
                        click_replacement_control(&mut h,"Preview replace all");
                        let plan=h.app.search.replace_plan.as_ref().unwrap();
                        old=Some(plan.2);assert_eq!(plan.0.preview().hits,2);
                        "Replace all 2"
                    }
                };
                let pos=replacement_control(&mut h,caption);
                let mods=Modifiers{shift:back,..Modifiers::NONE};
                let mouse=|pressed,modifiers|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers};
                let key=|pressed|egui::Event::Key{key:Key::F3,physical_key:Some(Key::F3),pressed,repeat:false,modifiers:mods};
                h.frame(vec![egui::Event::PointerMoved(pos),mouse(true,Modifiers::NONE)]);
                assert!(!h.app.ws.busy());assert_eq!(h.app.ws.history_summary().steps,0);
                match order {
                    "click"=>{h.frame(vec![mouse(false,Modifiers::NONE)]);}
                    "split"=>{h.frame(vec![key(true)]);h.frame(vec![mouse(false,mods)]);}
                    "key_first"=>{h.frame(vec![key(true),key(false),mouse(false,mods)]);}
                    "release_first"=>{h.frame(vec![mouse(false,Modifiers::NONE),key(true)]);}
                    _=>unreachable!(),
                }
                let sent=h.app.search.replace_pending.is_some();
                let deferred=h.app.search.pending.is_some();
                if order!="click" {h.frame(vec![key(false)]);}
                settle_replacement(&mut h);
                if order=="click" {
                    if action=="preview" {
                        assert_eq!(h.app.search.replace_plan.as_ref().unwrap().0.preview().hits,2);
                        phase3b_data(&h,&bytes);assert_eq!(h.tab().content_version(),0);
                        assert!(!h.tab().modified());assert_eq!(h.app.ws.history_summary().steps,0);
                    } else {
                        let expected=if action=="confirm" {[0xbb,0,0xbb]}else if back {[0xaa,0,0xbb]}else{[0xbb,0,0xaa]};
                        phase3b_data(&h,&expected);assert_eq!(h.tab().content_version(),1);
                        assert!(h.tab().modified());assert_eq!(h.app.ws.history_summary().steps,1);
                    }
                } else {
                    phase3b_data(&h,&bytes);
                    assert_eq!(h.tab().content_version(),0);assert_eq!(h.app.ws.history_summary().steps,0);assert!(!h.tab().modified());
                    assert!(!sent && !deferred && h.app.search.replace_plan.is_none());
                    assert!(h.app.ws.queued.is_none());
                    assert_eq!(h.tab().search.replacement_hit(),Some(ByteRange::new(next,next+1).unwrap()));
                    assert_eq!(h.tab().position.selection.unwrap().cursor,next);
                    assert_eq!(h.app.search.replacement,"BB");
                    // New explicit clicks still work; the old gesture cannot revive.
                    for _ in 0..3 {h.frame(vec![]);}
                    phase3b_data(&h,&bytes);
                    assert_eq!(h.app.ws.history_summary().steps,0);
                    if action=="single" {
                        click_replacement_control(&mut h,"Replace current match");
                        phase3b_data(&h,&if back {[0xbb,0,0xaa]}else{[0xaa,0,0xbb]});
                    } else {
                        click_replacement_control(&mut h,"Preview replace all");
                        let p=h.app.search.replace_plan.as_ref().unwrap();assert_ne!(Some(p.2),old);assert_eq!(p.0.preview().hits,2);
                        assert_eq!(h.tab().content_version(),0);assert_eq!(h.app.ws.history_summary().steps,0);
                        click_replacement_control(&mut h,"Replace all 2");
                        phase3b_data(&h,&[0xbb,0,0xbb]);
                    }
                    assert_eq!(h.tab().content_version(),1);assert_eq!(h.app.ws.history_summary().steps,1);
                    assert!(h.tab().modified());assert!(h.tab().search.replacement_hit().is_none());
                    assert!(h.app.search.replace_plan.is_none());
                }
                assert_eq!(h.app.search.replacement,"BB");
                assert_eq!(std::fs::read(h.temp.0.join("held.bin")).unwrap(),bytes);
                eprintln!("{action} reverse={back} order={order} PASS");
            }
        }
    }
}

#[test]
fn replace_step_boundary_and_unrouted_modifier_control() {
    // Shift+F3 before address zero is a routed step with no query to dispatch.
    // Ctrl/Alt+F3 do not generate a step and must not newly block a normal click.
    for (step,mods) in [
        (true,Modifiers{shift:true,..Modifiers::NONE}),
        (false,Modifiers{ctrl:true,command:true,..Modifiers::NONE}),
        (false,Modifiers{alt:true,..Modifiers::NONE}),
    ] {
        let mut h=EditUi::new();h.screen=egui::vec2(1280.,1050.);
        h.open("boundary-held.bin",&[0xaa],false);
        h.key(Key::F,EditUi::ctrl(),None);h.frame(vec![]);h.frame(vec![egui::Event::Text("AA".into())]);
        h.key(Key::F3,Modifiers::NONE,None);settle_replacement(&mut h);
        h.key(Key::H,EditUi::ctrl(),None);h.frame(vec![]);h.frame(vec![egui::Event::Text("BB".into())]);
        let pos=replacement_control(&mut h,"Replace current match");
        let mouse=|pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
        let key=|pressed|egui::Event::Key{key:Key::F3,physical_key:Some(Key::F3),pressed,repeat:false,modifiers:mods};
        h.frame(vec![egui::Event::PointerMoved(pos),mouse(true)]);
        h.frame(vec![mouse(false),key(true),key(false)]);settle_replacement(&mut h);
        if step {
            phase3b_data(&h,&[0xaa]);assert_eq!(h.app.ws.history_summary().steps,0);assert_eq!(h.tab().content_version(),0);
            assert!(!h.tab().modified());assert!(h.app.ws.queued.is_none());
            assert!(h.tab().search.status.get(Lang::En).contains("No previous"));
            assert_eq!(h.tab().search.replacement_hit(),Some(ByteRange::new(0,1).unwrap()));
            click_replacement_control(&mut h,"Replace current match");
        }
        phase3b_data(&h,&[0xbb]);assert_eq!(h.app.ws.history_summary().steps,1);assert_eq!(h.tab().content_version(),1);
        assert!(h.tab().modified());assert_eq!(h.app.search.replacement,"BB");
        assert_eq!(std::fs::read(h.temp.0.join("boundary-held.bin")).unwrap(),[0xaa]);
    }
}
