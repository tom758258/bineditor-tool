// Focused complete egui-frame acceptance for 3C. All edit/confirm and cancel
// actions use actual input events; controlled worker gates are test-only.
use bineditor_tool_core::EditRequest;

fn c_field(h: &mut EditUi, current: &str, replacement: &str) {
    h.click(current);
    h.key(Key::A, EditUi::ctrl(), None);
    if replacement.is_empty() {
        h.key(Key::Delete, Modifiers::NONE, None);
    } else {
        h.frame(vec![egui::Event::Text(replacement.into())]);
    }
    h.frame(vec![]);
}
fn c_resize(h: &mut EditUi) {
    h.click("編輯 / Edit");
    h.click("調整檔案大小 / Resize file");
    h.frame(vec![]);
    assert!(h.app.size_dialog.is_some());
}
fn c_delete(h: &mut EditUi) {
    h.key(Key::Delete, Modifiers::NONE, None);
    h.frame(vec![]);
    assert!(
        h.app
            .size_dialog
            .as_ref()
            .is_some_and(SizeDialog::is_delete)
    );
}
fn c_settle(h: &mut EditUi) {
    phase3b_wait(h, |h| h.app.size_dialog.is_none() && !h.app.ws.busy());
    h.frame(vec![]);
}
fn c_undo(h: &mut EditUi) {
    h.key(Key::Z, EditUi::ctrl(), None);
    phase3b_wait(h, |h| !h.app.ws.busy());
    h.frame(vec![]);
}
fn c_redo(h: &mut EditUi) {
    h.key(Key::Y, EditUi::ctrl(), None);
    phase3b_wait(h, |h| !h.app.ws.busy());
    h.frame(vec![]);
}
fn c_select(h: &mut EditUi, byte_label: &str, direction: Key, count: usize) {
    h.click(byte_label);
    for _ in 0..count {
        h.key(
            direction,
            Modifiers {
                shift: true,
                ..Default::default()
            },
            None,
        );
    }
}
fn c_texts(out: &egui::FullOutput) -> Vec<String> {
    fn collect(s: &egui::Shape, values: &mut Vec<String>) {
        match s {
            egui::Shape::Text(t) => values.push(t.galley.text().into()),
            egui::Shape::Vec(v) => {
                for s in v {
                    collect(s, values)
                }
            }
            _ => {}
        }
    }
    let mut values = Vec::new();
    for s in &out.shapes {
        collect(&s.shape, &mut values);
    }
    values
}

#[test]
fn phase3c_first_workflow_cancel_delete_expand_crop_clear_and_branch() {
    let mut h = EditUi::new();
    let src = [0, 1, 2, 3, 4];
    let id = h.open("3c-flow.bin", &src, false);
    c_select(&mut h, "01", Key::ArrowRight, 2);
    let selected = h.tab().position.selection;
    c_delete(&mut h);
    phase3b_data(&h, &src);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("取消 / Cancel");
    h.frame(vec![]);
    assert_eq!(h.tab().position.selection, selected);
    c_delete(&mut h);
    h.click("起點＋長度 / Start + length");
    h.click("刪除 / Delete 3 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 4]);
    assert_eq!(
        h.tab().position.selection,
        Some(model::Selection::single(1))
    );
    assert!(h.app.history_action(false).1.contains("Delete"));
    c_undo(&mut h);
    phase3b_data(&h, &src);
    assert!(!h.tab().modified());
    c_redo(&mut h);
    phase3b_data(&h, &[0, 4]);
    c_undo(&mut h);
    phase3b_data(&h, &src);
    c_resize(&mut h);
    c_field(&mut h, "5", "7");
    h.click("擴充 / Expand 2 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3, 4, 0xff, 0xff]);
    assert!(h.app.history_action(false).1.contains("Expand"));
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "7", "3");
    h.click("裁切 / Crop 4 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2]);
    assert!(h.app.history_action(false).1.contains("Crop"));
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "3", "0");
    h.click("裁切 / Crop 3 Bytes");
    assert!(h.app.size_dialog.is_some());
    phase3b_data(&h, &[0, 1, 2]);
    h.click("確認清空整份文件 / Confirm clearing the entire document");
    h.click("裁切 / Crop 3 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[]);
    assert_eq!(h.tab().id, id);
    assert!(h.tab().position.selection.is_none());
    assert!(h.tab().modified());
    h.key(Key::Delete, Modifiers::NONE, None);
    assert!(h.app.size_dialog.is_none());
    h.key(Key::R, EditUi::ctrl(), None);
    assert!(h.app.pattern_dialog.is_none());
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    h.click("插入 / Insert 2 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none());
    phase3b_data(&h, &[0xaa, 0xbb]);
    c_undo(&mut h);
    phase3b_data(&h, &[]);
    assert!(h.app.ws.history_summary().redo > 0);
    c_resize(&mut h);
    c_field(&mut h, "0", "2");
    h.click("擴充 / Expand 2 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0xff, 0xff]);
    assert_eq!(h.app.ws.history_summary().redo, 0);
    assert!(h.tab().modified());
    assert_eq!(std::fs::read(h.temp.0.join("3c-flow.bin")).unwrap(), src);
}

#[test]
fn phase3c_display_units_reverse_selection_and_exact_size() {
    let mut h = EditUi::new();
    let src = (0..20u8).collect::<Vec<_>>();
    h.open("units.bin", &src, false);
    h.click("1 Byte");
    h.click("4 Bytes");
    c_select(&mut h, "0F", Key::ArrowRight, 2);
    let selection = h.tab().position.selection.unwrap();
    assert_eq!(selection.range(), ByteRange::new(15, 18).unwrap());
    c_delete(&mut h);
    assert_eq!(
        h.app.size_dialog.as_ref().unwrap().target.selection,
        Some(selection)
    );
    h.click("取消 / Cancel");
    h.frame(vec![]);
    assert_eq!(h.tab().position.selection, Some(selection));
    c_select(&mut h, "11", Key::ArrowLeft, 2);
    let reverse = h.tab().position.selection.unwrap();
    assert_eq!((reverse.anchor, reverse.cursor), (17, 15));
    c_delete(&mut h);
    assert_eq!(
        h.app.size_dialog.as_ref().unwrap().target.selection,
        Some(reverse)
    );
    h.click("刪除 / Delete 3 Bytes");
    c_settle(&mut h);
    let expected: Vec<_> = src[..15].iter().chain(&src[18..]).copied().collect();
    phase3b_data(&h, &expected);
    assert_eq!(h.tab().position.unit, AddressUnit::FourBytes);
    c_undo(&mut h);
    phase3b_data(&h, &src);
    // 10 Bytes under 4 Bytes / display address; partial final group.
    h.open("partial.bin", &(0..10u8).collect::<Vec<_>>(), false);
    h.click("1 Byte");
    h.click("4 Bytes");
    h.click("08");
    c_delete(&mut h);
    h.click("刪除 / Delete 1 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3, 4, 5, 6, 7, 9]);
    c_undo(&mut h);
    h.app
        .ws
        .active_tab_mut()
        .unwrap()
        .position
        .choose_range(ByteRange::new(4, 10).unwrap(), 1);
    h.app.focus_grid = true;
    h.frame(vec![]);
    c_delete(&mut h);
    h.click("刪除 / Delete 6 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3]);
    c_undo(&mut h);
    c_resize(&mut h);
    h.click("含尾最終位址 / Inclusive final address");
    let out = h.frame(vec![]);
    assert!(
        c_texts(&out)
            .iter()
            .any(|x| x.contains("Cannot convert exactly"))
    );
    h.click("目標大小 (Bytes) / Target size");
    c_field(&mut h, "10", "12");
    h.click("含尾最終位址 / Inclusive final address");
    h.click("目標大小 (Bytes) / Target size");
    c_field(&mut h, "12", "5");
    h.click("含尾最終位址 / Inclusive final address");
    assert!(
        c_texts(&h.frame(vec![]))
            .iter()
            .any(|x| x.contains("Cannot convert exactly"))
    );
    // The previously representable 12-byte draft must not reappear silently.
    h.click("套用 / Apply");
    assert!(h.app.size_dialog.is_some());
    phase3b_data(&h, &(0..10u8).collect::<Vec<_>>());
    h.click("目標大小 (Bytes) / Target size");
    // The grid also has a column header "5"; the mode change has
    // already focused the modal's numeric input, so don't click that header.
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("12".into())]);
    h.frame(vec![]);
    h.click("含尾最終位址 / Inclusive final address");
    h.click("擴充 / Expand 2 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0xff, 0xff]);
    c_undo(&mut h);
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "10", "4");
    h.click("含尾最終位址 / Inclusive final address");
    h.click("裁切 / Crop 6 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3]);
    assert_eq!(h.tab().position.unit, AddressUnit::FourBytes);
    assert_eq!(std::fs::read(h.temp.0.join("units.bin")).unwrap(), src);
}

#[test]
fn phase3c_confirmation_reset_context_and_field_isolation() {
    let mut h = EditUi::new();
    let src = [0, 1, 2, 3, 4, 5];
    h.open("risk.bin", &src, false);
    c_select(&mut h, "04", Key::ArrowLeft, 2);
    let selection = h.tab().position.selection;
    phase3b_context_open(&mut h, "03");
    h.click("範圍刪除 / Delete range");
    h.frame(vec![]);
    assert_eq!(
        h.app.size_dialog.as_ref().unwrap().target.selection,
        selection
    );
    c_field(&mut h, "2", "1");
    c_field(&mut h, "4", "5");
    h.click("刪除 / Delete 5 Bytes");
    phase3b_data(&h, &src);
    assert!(h.app.size_dialog.is_some());
    h.click("確認額外刪除 / Confirm outside selection: 2 Bytes");
    c_field(&mut h, "5", "4");
    h.click("刪除 / Delete 4 Bytes");
    phase3b_data(&h, &src);
    assert!(h.app.size_dialog.is_some());
    h.click("確認額外刪除 / Confirm outside selection: 1 Bytes");
    c_field(&mut h, "1", "0");
    c_field(&mut h, "4", "5");
    h.click("確認額外刪除 / Confirm outside selection: 3 Bytes");
    h.click("刪除 / Delete 6 Bytes");
    assert!(h.app.size_dialog.is_some());
    phase3b_data(&h, &src);
    h.click("取消 / Cancel");
    h.frame(vec![]);
    assert_eq!(h.tab().position.selection, selection);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    // Context relocation outside original selection and invalid blank target.
    phase3b_context_open(&mut h, "00");
    h.click("範圍刪除 / Delete range");
    assert_eq!(
        h.app.size_dialog.as_ref().unwrap().target.selection,
        Some(model::Selection::single(0))
    );
    h.click("取消 / Cancel");
    h.frame(vec![]);
    let rect = h.ctx.read_response(grid::grid_id()).unwrap().rect;
    let width = h
        .ctx
        .fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(14.), '0'))
        .max(7.);
    let cell = width * 2. + 6.;
    let x = rect.left() + width * 10. + 12. + 7. * (cell + 3.) + cell / 2.;
    phase3b_context_at(&mut h, egui::pos2(x, rect.top() + 23. + 12.));
    assert!(find_text(&h.frame(vec![]), "範圍刪除 / Delete range").is_none());
    h.key(Key::Escape, Modifiers::NONE, None);
    // Keyboard context is the same valid command, and edits remain text-local.
    h.click("01");
    h.key(
        Key::F10,
        Modifiers {
            shift: true,
            ..Default::default()
        },
        None,
    );
    h.click("範圍刪除 / Delete range");
    h.frame(vec![]);
    h.key(Key::A, EditUi::ctrl(), None);
    h.key(Key::Delete, Modifiers::NONE, None);
    h.key(Key::Z, EditUi::ctrl(), None);
    h.key(Key::Escape, Modifiers::NONE, None);
    h.frame(vec![]);
    phase3b_data(&h, &src);
    assert!(h.app.size_dialog.is_none());
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert_eq!(std::fs::read(h.temp.0.join("risk.bin")).unwrap(), src);
}

#[test]
fn phase3c_empty_readonly_invalid_and_noop_keep_history() {
    let mut h = EditUi::new();
    h.frame(vec![]);
    h.key(Key::Delete, Modifiers::NONE, None);
    assert!(h.app.size_dialog.is_none());
    let id = h.open("empty.bin", &[], false);
    c_resize(&mut h);
    h.click("擴充 / Expand 0 Bytes");
    c_settle(&mut h);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    assert!(!h.tab().modified());
    c_resize(&mut h);
    c_field(&mut h, "0", "3");
    c_field(&mut h, "FF", "A");
    h.click("套用 / Apply");
    assert!(h.app.size_dialog.is_some());
    phase3b_data(&h, &[]);
    c_field(&mut h, "A", "00");
    h.click("擴充 / Expand 3 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 0, 0]);
    c_undo(&mut h);
    phase3b_data(&h, &[]);
    let before = h.app.ws.history_summary();
    let v = h.tab().content_version();
    c_resize(&mut h);
    h.click("裁切 / Crop");
    h.click("裁切 / Crop 0 Bytes");
    c_settle(&mut h);
    assert_eq!(h.app.ws.history_summary(), before);
    assert_eq!(h.tab().content_version(), v);
    c_redo(&mut h);
    phase3b_data(&h, &[0, 0, 0]);
    assert_eq!(h.tab().id, id);
    let b = h.open("readonly.bin", &[1, 2, 3], true);
    h.click("02");
    h.key(Key::Delete, Modifiers::NONE, None);
    assert!(h.app.size_dialog.is_none());
    h.click("編輯 / Edit");
    h.click("調整檔案大小 / Resize file");
    assert!(h.app.size_dialog.is_none());
    h.key(Key::Escape, Modifiers::NONE, None);
    assert_eq!(h.tab().id, b);
    phase3b_data(&h, &[1, 2, 3]);
    h.app.ws.switch(id);
    h.app.focus_grid = true;
    h.frame(vec![]);
    phase3b_data(&h, &[0, 0, 0]);
    assert_eq!(std::fs::read(h.temp.0.join("empty.bin")).unwrap(), []);
}

#[test]
fn phase3c_same_frame_escape_and_fresh_enter_are_once_only() {
    for key_escape_first in [false, true] {
        let mut h = EditUi::new();
        let src = [0, 1, 2];
        h.open("esc.bin", &src, false);
        h.click("01");
        c_delete(&mut h);
        let pos = r3_press(&mut h, "刪除 / Delete 1 Bytes");
        let events = if key_escape_first {
            vec![r3_escape(), r3_release(pos)]
        } else {
            vec![r3_release(pos), r3_escape()]
        };
        h.frame(events);
        h.frame(vec![]);
        assert!(h.app.size_dialog.is_none());
        phase3b_data(&h, &src);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        h.frame(vec![egui::Event::Key {
            key: Key::Escape,
            physical_key: Some(Key::Escape),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        h.click("01");
        c_delete(&mut h);
        h.key(Key::Enter, Modifiers::NONE, None);
        assert!(h.app.size_dialog.is_some());
        h.frame(vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        }]);
        assert!(h.app.size_dialog.is_some());
        phase3b_data(&h, &src);
        h.frame(vec![egui::Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        h.key(Key::Enter, Modifiers::NONE, None);
        c_settle(&mut h);
        phase3b_data(&h, &[0, 2]);
        assert_eq!(h.app.ws.history_summary().steps, 1);
    }
    for expand in [false, true] {
        let mut h = EditUi::new();
        let src = vec![0; 270000];
        h.open("large-esc.bin", &src, false);
        c_resize(&mut h);
        if expand {
            c_field(&mut h, "270000", "540001");
        } else {
            h.click("裁切 / Crop");
            c_field(&mut h, "270000", "0");
            h.click("確認清空整份文件 / Confirm clearing the entire document");
        }
        let label = if expand {
            "擴充 / Expand 270001 Bytes"
        } else {
            "裁切 / Crop 270000 Bytes"
        };
        let pos = r3_press(&mut h, label);
        h.frame(vec![r3_release(pos), r3_escape()]);
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert!(h.app.size_dialog.is_none());
        assert!(h.app.pending_dialog.is_none());
        assert!(h.app.ws.take_edit_completion().is_none());
        phase3b_data(&h, &src);
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
}

#[test]
fn phase3c_gated_cancel_same_frame_and_explicit_retry() {
    let mut h = EditUi::new();
    let src = vec![0; 270000];
    let a = h.open("a.bin", &src, false);
    h.click("00");
    h.typing(Key::F, "f");
    h.typing(Key::F, "f");
    c_undo(&mut h);
    let history = h.app.ws.history_summary();
    let version = h.tab().content_version();
    let selection = h.tab().position.selection;
    let target = h.app.ws.edit_target().unwrap();
    let request = EditRequest::Crop { target: 0 };
    let release = crate::workspace::tests::hold_resize_edit(&mut h.app.ws, &h.ctx, request, false);
    h.app.pending_dialog = Some(PendingDialog::Size(Box::new(SizeDialog::resize(
        target,
        "a.bin".into(),
    ))));
    std::thread::sleep(std::time::Duration::from_millis(320));
    h.frame(vec![]);
    let pos = r3_press(&mut h, "取消 / Cancel");
    release.send(()).unwrap();
    crate::workspace::tests::wait_for_edit_finished(&h.app.ws);
    h.frame(vec![r3_release(pos)]);
    h.frame(vec![]);
    assert_eq!(h.tab().id, a);
    phase3b_data(&h, &src);
    assert_eq!(h.app.ws.history_summary(), history);
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.tab().position.selection, selection);
    assert!(
        h.app
            .pending_error
            .as_deref()
            .is_some_and(|e| e.contains("cancel"))
    );
    // New edit settings cannot silently replace the cancelled operation's draft.
    h.key(Key::N, EditUi::ctrl(), None);
    assert!(h.app.new_dialog.is_none());
    assert!(h.app.pending_dialog.is_some());
    let b = h.open("b.bin", &[0, 1], false);
    h.click("00");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    phase3b_data(&h, &[0xaa, 1]);
    assert_eq!(h.tab().id, b);
    for _ in 0..3 {
        h.frame(vec![]);
    }
    h.click("返回原文件設定 / Return to original settings");
    assert_eq!(h.tab().id, a);
    assert!(h.app.size_dialog.is_some());
    assert!(h.app.pending_dialog.is_none());
    h.frame(vec![]);
    h.click("取消 / Cancel");
    h.app.ws.switch(b);
    h.frame(vec![]);
    phase3b_data(&h, &[0xaa, 1]);
    assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), src);
}

#[test]
fn phase3c_overwrite_eof_requires_separate_expand_and_clear_close() {
    let mut h = EditUi::new();
    let src = [0, 1, 2, 3];
    let id = h.open("eof.bin", &src, false);
    h.click("03");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    let out = h.frame(vec![]);
    assert!(
        c_texts(&out)
            .iter()
            .any(|x| x.contains("Expand file first") && x.contains("Missing 0x1"))
    );
    h.click("套用 / Apply");
    phase3b_data(&h, &src);
    h.click("取消 / Cancel");
    c_resize(&mut h);
    c_field(&mut h, "4", "5");
    h.click("擴充 / Expand 1 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3, 0xff]);
    h.click("03");
    h.key(Key::R, EditUi::ctrl(), None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("AA BB".into())]);
    h.click("覆寫 / Overwrite 2 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none());
    phase3b_data(&h, &[0, 1, 2, 0xaa, 0xbb]);
    c_undo(&mut h);
    phase3b_data(&h, &[0, 1, 2, 3, 0xff]);
    c_undo(&mut h);
    phase3b_data(&h, &src);
    assert!(!h.tab().modified());
    c_redo(&mut h);
    c_redo(&mut h);
    phase3b_data(&h, &[0, 1, 2, 0xaa, 0xbb]);
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "5", "0");
    h.click("確認清空整份文件 / Confirm clearing the entire document");
    h.click("裁切 / Crop 5 Bytes");
    c_settle(&mut h);
    phase3b_data(&h, &[]);
    assert!(h.tab().modified());
    h.key(Key::W, EditUi::ctrl(), None);
    assert_eq!(h.app.ws.discard_prompt, Some(Close::Page(id)));
    h.click("取消 / Cancel");
    assert_eq!(h.tab().id, id);
    phase3b_data(&h, &[]);
    h.key(Key::W, EditUi::ctrl(), None);
    h.click("捨棄 / Discard");
    assert!(h.app.ws.tabs.is_empty());
    h.open("eof.bin", &src, false);
    phase3b_data(&h, &src);
    assert!(!h.tab().modified());
}

#[test]
fn phase3c_status_cancel_old_gesture_cannot_cancel_next_resize() {
    let mut h = EditUi::new();
    let src = vec![0; 270000];
    h.open("status-cancel.bin", &src, false);
    let release = crate::workspace::tests::hold_resize_edit(
        &mut h.app.ws,
        &h.ctx,
        EditRequest::Crop { target: 1 },
        false,
    );
    std::thread::sleep(std::time::Duration::from_millis(320));
    h.frame(vec![]);
    let pos = r3_press(&mut h, "取消 / Cancel");
    release.send(()).unwrap();
    crate::workspace::tests::wait_for_edit_finished(&h.app.ws);
    h.frame(vec![]);
    phase3b_data(&h, &[0]);
    let next = crate::workspace::tests::hold_resize_edit(
        &mut h.app.ws,
        &h.ctx,
        EditRequest::Expand {
            target: 2,
            fill: 0xff,
        },
        false,
    );
    std::thread::sleep(std::time::Duration::from_millis(320));
    h.frame(vec![]);
    h.frame(vec![r3_release(pos)]);
    next.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    phase3b_data(&h, &[0, 0xff]);
    assert_eq!(h.app.ws.history_summary().steps, 2);
    assert!(h.app.ws.take_edit_completion().is_none());
    assert_eq!(
        std::fs::read(h.temp.0.join("status-cancel.bin")).unwrap(),
        src
    );
}

#[test]
fn phase3c_background_delete_keeps_other_tab_and_retries_only_exact_target() {
    for result in [0, 1, 2] {
        // 0 succeeds, 1 cancels, 2 injects a material allocation failure.
        let mut h = EditUi::new();
        let src = vec![0; 270000];
        let a = h.open("cross-a.bin", &src, false);
        let b = h.open("cross-b.bin", &[0, 1], false);
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, a);
        c_resize(&mut h);
        h.click("裁切 / Crop");
        c_field(&mut h, "270000", "1");
        let settings = h.app.size_dialog.take().unwrap();
        let target = settings.target;
        let release = crate::workspace::tests::hold_resize_edit(
            &mut h.app.ws,
            &h.ctx,
            EditRequest::Crop { target: 1 },
            result == 2,
        );
        h.app.pending_dialog = Some(PendingDialog::Size(Box::new(settings)));
        // Genuine keyboard tab switch and independent B typed edit during the
        // gated A operation, not an artificial post-completion update.
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, b);
        h.click("00");
        h.typing(Key::A, "a");
        h.typing(Key::A, "a");
        phase3b_data(&h, &[0xaa, 1]);
        if result == 1 {
            std::thread::sleep(std::time::Duration::from_millis(320));
            h.frame(vec![]);
            h.click("取消 / Cancel");
        }
        release.send(()).unwrap();
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert_eq!(h.tab().id, b);
        phase3b_data(&h, &[0xaa, 1]);
        let tab = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
        if result == 0 {
            assert_eq!(tab.position.bounds.len(), 1);
            assert_eq!(tab.cell(0), Cell::Data(0));
            assert!(h.app.pending_dialog.is_none());
        } else {
            assert_eq!(tab.position.bounds.len(), 270000);
            assert_eq!(tab.content_version(), 0);
            assert!(h.app.pending_error.is_some());
            if result == 2 {
                // Unit changed after the failed operation, so retry is stale.
                h.app.ws.switch(a);
                h.app.ws.active_tab_mut().unwrap().position.unit = AddressUnit::TwoBytes;
                h.app.ws.switch(b);
            }
            for _ in 0..3 {
                h.frame(vec![]);
            }
            h.click("返回原文件設定 / Return to original settings");
            if result == 1 {
                assert_eq!(h.tab().id, a);
                assert!(h.app.size_dialog.is_some());
                for _ in 0..3 {
                    h.frame(vec![]);
                }
                assert!(find_text(&h.frame(vec![]), "裁切 / Crop 269999 Bytes").is_some());
                h.click("取消 / Cancel");
            } else {
                assert_eq!(h.tab().id, b);
                assert!(h.app.size_dialog.is_none());
                assert!(h.app.pending_dialog.is_some());
                assert!(
                    h.app
                        .pending_error
                        .as_deref()
                        .is_some_and(|e| e.contains("Cannot return to settings"))
                );
                assert_ne!(
                    h.app
                        .ws
                        .tabs
                        .iter()
                        .find(|t| t.id == a)
                        .unwrap()
                        .position
                        .unit,
                    target.unit
                );
            }
        }
        assert_eq!(std::fs::read(h.temp.0.join("cross-a.bin")).unwrap(), src);
        assert_eq!(std::fs::read(h.temp.0.join("cross-b.bin")).unwrap(), [0, 1]);
    }
}

#[test]
fn phase3c_review_resize_cleared_target_never_resurrects() {
    let mut h = EditUi::new();
    let src = (0..10u8).collect::<Vec<_>>();
    h.open("review-resize.bin", &src, false);
    h.click("1 Byte");
    h.click("4 Bytes");
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "10", "4");
    h.click("含尾最終位址 / Inclusive final address");
    // Focus is already in target numeric field, avoid selecting grid labels.
    h.key(Key::A, EditUi::ctrl(), None);
    h.frame(vec![egui::Event::Text("1".into())]);
    h.frame(vec![]);
    assert!(find_text(&h.frame(vec![]), "裁切 / Crop 2 Bytes").is_some());
    h.key(Key::A, EditUi::ctrl(), None);
    h.key(Key::Delete, Modifiers::NONE, None);
    h.frame(vec![]);
    h.click("目標大小 (Bytes) / Target size");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "套用 / Apply").is_some(), "cleared target must not resurrect");
    h.click("套用 / Apply");
    phase3b_data(&h, &src);
    assert_eq!(h.tab().content_version(), 0);
    assert_eq!(h.app.ws.history_summary().steps, 0);
    h.click("取消 / Cancel");
    phase3b_data(&h, &src);
}

#[test]
fn phase3c_review_closed_target_retires_retry() {
    for close_first in [true, false] {
        let mut h = EditUi::new();
        let src = vec![0; 270000];
        let a = h.open("review-a.bin", &src, false);
        let b = h.open("review-b.bin", &[0, 1], false);
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.tab().id, a);
        c_resize(&mut h);
        h.click("裁切 / Crop");
        c_field(&mut h, "270000", "1");
        let settings = h.app.size_dialog.take().unwrap();
        let release = crate::workspace::tests::hold_resize_edit(
            &mut h.app.ws, &h.ctx, EditRequest::Crop { target: 1 }, false,
        );
        h.app.pending_dialog = Some(PendingDialog::Size(Box::new(settings)));
        if close_first {
            h.key(Key::W, EditUi::ctrl(), None);
            h.click("取消工作並關閉 / Cancel work then close");
        } else {
            std::thread::sleep(std::time::Duration::from_millis(320));
            h.frame(vec![]);
            h.click("取消 / Cancel");
        }
        release.send(()).unwrap();
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        if !close_first {
            assert!(h.app.pending_error.is_some());
            h.key(Key::W, EditUi::ctrl(), None);
        }
        h.frame(vec![]);
        assert!(h.app.ws.tabs.iter().all(|t| t.id != a));
        assert_eq!(h.tab().id, b);
        assert!(h.app.pending_dialog.is_none(), "closed target retains obsolete retry");
        assert!(h.app.pending_error.is_none());
        phase3b_data(&h, &[0, 1]);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        c_resize(&mut h);
        h.click("取消 / Cancel");
        assert_eq!(std::fs::read(h.temp.0.join("review-a.bin")).unwrap(), src);
    }
}

#[test]
fn phase3c_review_ime_end_escape_owns_only_composition() {
    for deletion in [false, true] {
        let mut h = EditUi::new();
        h.open("review-ime.bin", &[0, 1, 2], false);
        if deletion { c_delete(&mut h); } else { c_resize(&mut h); }
        h.frame(vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "編".into(), active_range_chars: None,
        })]);
        assert!(h.app.ime);
        h.frame(vec![
            egui::Event::Ime(egui::ImeEvent::Preedit {
                text: String::new(), active_range_chars: None,
            }),
            egui::Event::Key { key: Key::Escape, physical_key: Some(Key::Escape), pressed: true, repeat: false, modifiers: Modifiers::NONE },
        ]);
        assert!(h.app.size_dialog.is_some(), "IME end + Esc closed the dialog");
        h.frame(vec![egui::Event::Key { key: Key::Escape, physical_key: Some(Key::Escape), pressed: false, repeat: false, modifiers: Modifiers::NONE }]);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.size_dialog.is_none());
        phase3b_data(&h, &[0, 1, 2]);
    }
}

#[test]
fn phase3c_review_narrow_retry_error_actions_reachable() {
    let mut h = EditUi::new();
    let long_dir = (0..12).map(|i| format!("{i}-{}", "longpath".repeat(16))).collect::<Vec<_>>().join("/");
    std::fs::create_dir_all(h.temp.0.join(&long_dir)).unwrap();
    let a = h.open(&format!("{long_dir}/long.bin"), &[0, 1, 2], false);
    c_resize(&mut h);
    let settings = h.app.size_dialog.take().unwrap();
    h.app.pending_dialog = Some(PendingDialog::Size(Box::new(settings)));
    h.app.pending_error = Some(format!("{}\nERROR-END-SENTINEL", "allocation failure at very long path\n".repeat(90)));
    h.screen = egui::vec2(680., 440.);
    for _ in 0..4 { h.frame(vec![]); }
    h.click("返回原文件設定 / Return to original settings");
    assert_eq!(h.tab().id, a);
    assert!(h.app.size_dialog.is_some(), "retry not reachable in narrow window");
    for _ in 0..4 { h.frame(vec![]); }
    h.click("取消 / Cancel");
    assert!(h.app.size_dialog.is_none());
    phase3b_data(&h, &[0, 1, 2]);
}

#[test]
fn phase3c_review_retry_owner_survives_discard_cancel_but_not_close() {
    let mut h = EditUi::new();
    let src = vec![0; 270000];
    let a = h.open("review-keep-a.bin", &src, false);
    let b = h.open("review-keep-b.bin", &[0, 1], false);
    h.key(Key::Tab, EditUi::ctrl(), None);
    h.click("00");
    h.typing(Key::A, "a");
    h.typing(Key::A, "a");
    assert!(h.tab().modified());
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "270000", "1");
    let settings = h.app.size_dialog.take().unwrap();
    let release = crate::workspace::tests::hold_resize_edit(
        &mut h.app.ws, &h.ctx, EditRequest::Crop { target: 1 }, false,
    );
    h.app.pending_dialog = Some(PendingDialog::Size(Box::new(settings)));
    h.key(Key::W, EditUi::ctrl(), None);
    h.click("取消工作並關閉 / Cancel work then close");
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert_eq!(h.app.ws.discard_prompt, Some(Close::Page(a)));
    for _ in 0..4 { h.frame(vec![]); }
    assert!(find_text(&h.frame(vec![]), "取消 / Cancel").is_some(), "discard cancel missing");
    h.click("取消 / Cancel");
    h.frame(vec![]);
    assert_eq!(h.tab().id, a);
    assert!(h.app.pending_error.is_some());
    h.key(Key::Tab, EditUi::ctrl(), None);
    assert_eq!(h.tab().id, b);
    assert!(h.app.pending_dialog.is_some());
    h.click("返回原文件設定 / Return to original settings");
    assert_eq!(h.tab().id, a);
    assert!(h.app.size_dialog.is_some());
    for _ in 0..4 { h.frame(vec![]); }
    assert!(find_text(&h.frame(vec![]), "取消 / Cancel").is_some(), "retried size dialog cancel missing");
    h.click("取消 / Cancel");
    assert_eq!(h.tab().cell(0), Cell::Data(0xaa));
    assert_eq!(h.app.ws.history_summary().steps, 1);
    assert_eq!(std::fs::read(h.temp.0.join("review-keep-a.bin")).unwrap(), src);
}

#[test]
fn phase3c_review_close_failed_owner_keeps_real_error_and_new_retry() {
    let mut h = EditUi::new();
    let src = vec![0; 270000];
    let a = h.open("review-fail-a.bin", &src, false);
    c_resize(&mut h);
    h.click("裁切 / Crop");
    c_field(&mut h, "270000", "1");
    let settings = h.app.size_dialog.take().unwrap();
    let release = crate::workspace::tests::hold_resize_edit(
        &mut h.app.ws, &h.ctx, EditRequest::Crop { target: 1 }, true,
    );
    h.app.pending_dialog = Some(PendingDialog::Size(Box::new(settings)));
    h.key(Key::W, EditUi::ctrl(), None);
    h.click("等待後關閉 / Wait then close");
    release.send(()).unwrap();
    phase3b_wait(&mut h, |h| !h.app.ws.busy());
    assert!(!h.app.ws.tabs.iter().any(|t| t.id == a));
    assert!(h.app.pending_dialog.is_none());
    assert!(h.app.ws.failure.is_some());
    assert_eq!(std::fs::read(h.temp.0.join("review-fail-a.bin")).unwrap(), src);
    // A new-file failure has no document owner and must remain retryable.
    h.app.execute(Command::New, &h.ctx);
    let d = h.app.new_dialog.take().unwrap();
    h.app.pending_dialog = Some(PendingDialog::New(d));
    h.app.pending_error = Some("synthetic new-file failure".into());
    h.frame(vec![]);
    assert!(matches!(h.app.pending_dialog, Some(PendingDialog::New(_))));
}
