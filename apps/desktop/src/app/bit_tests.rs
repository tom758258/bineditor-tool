fn choose_bit(h: &mut EditUi, bit: u8, choice: &str) {
    for _ in 0..3 {
        h.frame(vec![]);
    }
    if matches!(bit, 1 | 31) {
        for _ in 0..if bit == 31 { 1 } else { 6 } {
            h.frame(vec![
                egui::Event::PointerMoved(h.screen.to_pos2() * 0.5),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., if bit == 31 { -82. } else { -160. }),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        for _ in 0..10 {
            h.frame(vec![]);
        }
    }
    let out = h.frame(vec![]);
    let label = find_text(&out, &format!("Bit {bit}")).unwrap();
    let pos = find_texts(&out, "Keep")
        .into_iter()
        .filter(|p| p.y > label.y)
        .min_by_key(|p| p.distance(label) as u32)
        .unwrap();
    for pressed in [true, false] {
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]);
    }
    assert!(egui::Popup::is_any_open(&h.ctx), "Bit {bit}, {pos:?}");
    h.click(choice);
}
#[test]
fn edit_bits_at_context_byte_save_and_compare() {
    let mut h = EditUi::new();
    let mut bytes = vec![0; 80];
    bytes[68..70].copy_from_slice(&[0x34, 0x12]);
    h.open("bits.bin", &bytes, false);
    let tab = h.app.ws.active_tab_mut().unwrap();
    tab.set_address_unit(AddressUnit::TwoBytes);
    tab.position.choose(73, false, 10);
    tab.position.choose(64, true, 10);
    h.open_context("12");
    h.click("Edit bits…");
    for _ in 0..3 {
        h.frame(vec![]);
    }
    assert!(find_text(&h.frame(vec![]), "Address 0x22   Byte 0x44–0x45   16 bits").is_some());
    choose_bit(&mut h, 8, "Set to 1");
    choose_bit(&mut h, 2, "Set to 0");
    assert!(find_text(&h.frame(vec![]), "Value  0x1234 → 0x1330    Changed 2 bits").is_some());
    h.click("Big Endian");
    assert!(find_text(&h.frame(vec![]), "Value  0x3412 → 0x3013    Changed 2 bits").is_some());
    assert!(!h.app.big_endian);
    h.click("Apply");
    assert_eq!(h.tab().cell(68), Cell::Data(0x30));
    assert_eq!(h.tab().cell(69), Cell::Data(0x13));
    h.key(Key::Z, EditUi::ctrl(), None);
    assert!(!h.tab().modified());
    h.key(Key::Y, EditUi::ctrl(), None);
    save_copy(&mut h);
    h.click("Save");
    settle_save(&mut h);
    settle_save(&mut h);
    assert_eq!(std::fs::read(h.temp.0.join("bits.bin")).unwrap(), bytes);
    let new = std::fs::read(h.temp.0.join("bits-copy.bin")).unwrap();
    let mut expected = bytes.clone();
    expected[68..70].copy_from_slice(&[0x30, 0x13]);
    assert_eq!(new, expected);
    let mut h = EditUi::new();
    h.open("bits.bin", &bytes, false);
    h.open("bits-copy.bin", &new, false);
    h.key(Key::M, EditUi::ctrl(), None);
    h.click("Start comparison");
    wait_for_source_data(&mut h, |h| {
        h.app.ws.compare_valid() && h.app.ws.comparison().unwrap().result_total().is_some()
    });
    assert_eq!(h.app.ws.comparison().unwrap().result_total(), Some(1));
    assert_eq!(
        h.app.ws.comparison().unwrap().shown_page().unwrap().1,
        &[ByteRange::new(68, 70).unwrap()]
    );
    h.key(Key::F7, Modifiers::NONE, None);
    assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(68));
}
#[test]
fn edit_bits_ascii_keyboard_and_stale_target() {
    let mut h = EditUi::new();
    h.open("char.bin", b"qwxy", false);
    h.open_context("w");
    h.click("Edit bits…");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "Byte order").is_none());
    choose_bit(&mut h, 0, "Set to 0");
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .position
        .choose(3, false, 5);
    h.click("Apply");
    assert!(!h.tab().modified());
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    h.key(Key::F10, Modifiers::SHIFT, None);
    h.click("Edit bits…");
    choose_bit(&mut h, 0, "Set to 0");
    h.click("Apply");
    assert_eq!(h.tab().cell(3), Cell::Data(b'x'));
}

#[test]
fn edit_bits_widths_order_and_insert_history() {
    for (unit, big, expected) in [
        (AddressUnit::Byte, false, vec![1]),
        (AddressUnit::FourBytes, false, vec![2, 0, 0, 128]),
        (AddressUnit::FourBytes, true, vec![128, 0, 0, 2]),
    ] {
        let mut h = EditUi::new();
        let original = if expected.len() == 1 {
            vec![128]
        } else {
            vec![0; 4]
        };
        h.screen = egui::vec2(680., 440.);
        h.app.preferences.applied.interface_size = 18;
        h.app.preferences.applied.theme = ThemePreference::Dark;
        h.open("word.bin", &original, false);
        h.app.ws.active_tab_mut().unwrap().set_address_unit(unit);
        h.app.ws.toggle_mode();
        h.app.big_endian = big;
        h.open_context(if expected.len() == 1 { "80" } else { "00" });
        h.click("Edit bits…");
        if expected.len() == 1 {
            choose_bit(&mut h, 7, "Set to 0");
            choose_bit(&mut h, 0, "Set to 1");
        } else {
            choose_bit(&mut h, 31, "Set to 1");
            choose_bit(&mut h, 1, "Set to 1");
            assert!(
                find_text(
                    &h.frame(vec![]),
                    "Value  0x00000000 → 0x80000002    Changed 2 bits"
                )
                .is_some()
            );
        }
        h.click("Apply");
        assert_eq!(h.tab().mode, EditMode::Insert);
        assert_eq!(h.tab().position.bounds.len(), expected.len() as u64);
        for (i, b) in expected.iter().enumerate() {
            assert_eq!(h.tab().cell(i as u64), Cell::Data(*b));
        }
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(!h.tab().modified());
        h.key(Key::Y, EditUi::ctrl(), None);
        assert!(h.tab().modified());
        assert_eq!(std::fs::read(h.temp.0.join("word.bin")).unwrap(), original);
    }
}

#[test]
fn edit_bits_sparse_group_gaps_reset_and_history() {
    let mut h = EditUi::new();
    let data = b":01000100FFFF\n:02000400FF00FB\n:0400000500000001F6\n:00000001FF\n";
    h.open("islands.hex", data, false);
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .set_address_unit(AddressUnit::TwoBytes);
    let target = h.app.ws.edit_target().unwrap();
    assert!(h.app.ws.bit_group(target, 1).is_none());
    assert!(h.app.ws.bit_group(target, 2).is_none());
    assert_eq!(h.app.ws.bit_group(target, 5), Some((4, vec![255, 0])));
    h.open_context("00");
    h.click("Edit bits…");
    choose_bit(&mut h, 0, "Set to 0");
    h.key(Key::F1, Modifiers::NONE, None);
    assert!(h.app.help.front_open());
    h.key(Key::Escape, Modifiers::NONE, None);
    assert!(h.app.bits.is_some());
    h.click("Apply");
    settle_save(&mut h);
    assert_eq!(h.tab().cell(4), Cell::Data(254));
    assert_eq!(h.tab().cell(3), Cell::Gap);
    h.key(Key::Z, EditUi::ctrl(), None);
    settle_save(&mut h);
    assert_eq!(h.tab().cell(4), Cell::Data(255));
    h.open_context("00");
    h.click("Edit bits…");
    choose_bit(&mut h, 0, "Set to 0");
    h.click("Reset");
    h.click("Apply");
    assert!(h.app.bits.is_some());
    h.click("Cancel");
    h.key(Key::Y, EditUi::ctrl(), None);
    settle_save(&mut h);
    assert_eq!(h.tab().cell(4), Cell::Data(254));
    assert_eq!(std::fs::read(h.temp.0.join("islands.hex")).unwrap(), data);
}
