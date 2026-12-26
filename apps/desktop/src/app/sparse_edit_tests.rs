// Full egui input frames against editable HEX rather than a synthetic editor.
const HEX_A:&[u8]=b":01100000AA45\n:01100300BB31\n:00000001FF\n";
fn hex_select(h:&mut EditUi,a:u64,b:u64){
    let t=h.app.ws.active_tab_mut().unwrap();
    t.position.choose_selection(model::Selection{anchor:a,cursor:b},t.visible_rows);
    t.hex_input=true;
    h.app.focus_grid=true;
    h.frame(vec![]);
}
fn hex_values(h:&EditUi,range:std::ops::Range<u64>,values:&[Option<u8>]){
    assert_eq!(range.end-range.start,values.len()as u64);
    for (a,v) in range.zip(values){assert_eq!(h.tab().cell(a),v.map_or(Cell::Gap,Cell::Data),"address {a:X}");}
}
#[test]
fn sparse_frames_half_code_gaps_and_readonly(){
    let mut h=EditUi::new();
    let id=h.open("gap.hex",HEX_A,false);
    assert!(h.tab().editable());
    hex_select(&mut h,0x1001,0x1001);
    h.typing(Key::F,"f");assert!(h.app.grid.draft.is_some());assert_eq!(h.tab().cell(0x1001),Cell::Gap);
    h.key(Key::Z,EditUi::ctrl(),None);assert!(h.app.grid.draft.is_none());assert_eq!(h.app.ws.history_summary().steps,0);
    h.typing(Key::F,"f");h.typing(Key::F,"f");assert_eq!(h.tab().cell(0x1001),Cell::Data(0xff));assert_eq!(h.tab().defined_count(),3);
    assert!(h.tab().modified_at(0x1001));assert!(!h.tab().modified_at(0x1002));
    hex_select(&mut h,0x1001,0x1002);assert_eq!(h.tab().selection_defined(),Some(1));
    c_undo(&mut h);hex_select(&mut h,0x1001,0x1002);assert_eq!(h.tab().selection_defined(),Some(0));
    c_redo(&mut h);hex_select(&mut h,0x1001,0x1002);assert_eq!(h.tab().selection_defined(),Some(1));
    assert_eq!(std::fs::read(h.temp.0.join("gap.hex")).unwrap(),HEX_A);
    h.open("readonly-gap.hex",HEX_A,true);
    hex_select(&mut h,0x1001,0x1001);h.typing(Key::F,"f");h.typing(Key::F,"f");h.key(Key::Delete,Modifiers::NONE,None);
    assert_eq!(h.tab().cell(0x1001),Cell::Gap);assert!(!h.tab().modified());assert!(h.app.size_dialog.is_none());
    h.app.ws.switch(id);h.frame(vec![]);assert_eq!(h.tab().cell(0x1001),Cell::Data(0xff));
}
#[test]
fn sparse_frames_shift_delete_clear_anchor_and_append(){
    let mut h=EditUi::new();let id=h.open("shift.hex",HEX_A,false);
    hex_select(&mut h,0x1001,0x1001);
    h.key(Key::Insert,Modifiers::NONE,None);h.typing(Key::C,"c");h.typing(Key::D,"d");
    phase3b_wait(&mut h,|h|!h.app.ws.busy());
    hex_values(&h,0x1000..0x1005,&[Some(0xaa),Some(0xcd),None,None,Some(0xbb)]);
    c_undo(&mut h);hex_values(&h,0x1000..0x1004,&[Some(0xaa),None,None,Some(0xbb)]);
    c_redo(&mut h);c_undo(&mut h);
    hex_select(&mut h,0x1002,0x1001);c_delete(&mut h);
    let labels=c_texts(&h.frame(vec![]));assert!(labels.iter().any(|l|l.contains("Removed: 0x0 (0) Bytes")));
    h.click("刪除 / Delete 2 Bytes");c_settle(&mut h);
    hex_values(&h,0x1000..0x1002,&[Some(0xaa),Some(0xbb)]);assert_eq!(h.tab().defined_count(),2);
    c_undo(&mut h);hex_values(&h,0x1000..0x1004,&[Some(0xaa),None,None,Some(0xbb)]);
    hex_select(&mut h,0x1000,0x1003);c_delete(&mut h);
    h.click("刪除 / Delete 4 Bytes");assert!(h.app.size_dialog.is_some());
    h.click("確認清空整份文件 / Confirm clearing the entire document");
    h.click("刪除 / Delete 4 Bytes");c_settle(&mut h);
    assert_eq!(h.tab().id,id);assert!(h.tab().position.bounds.is_empty());assert_eq!(h.tab().defined_count(),0);
    assert!(h.tab().position.selection.is_none());h.app.open_size(false);assert!(h.app.size_dialog.is_none());
    h.click("編輯 / Edit");h.click("檔尾追加 / Append at EOF");h.frame(vec![]);
    h.frame(vec![egui::Event::Text("33".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h,|h|h.app.pattern_dialog.is_none()&&!h.app.ws.busy());
    assert_eq!(h.tab().position.bounds,ByteRange::new(0x1000,0x1001).unwrap());assert_eq!(h.tab().cell(0x1000),Cell::Data(0x33));
    c_undo(&mut h);assert!(h.tab().position.bounds.is_empty());c_undo(&mut h);
    hex_values(&h,0x1000..0x1004,&[Some(0xaa),None,None,Some(0xbb)]);
    assert!(!h.tab().modified());assert_eq!(std::fs::read(h.temp.0.join("shift.hex")).unwrap(),HEX_A);
}
#[test]
fn sparse_frames_fill_reverse_batches_and_narrow_preview(){
    let mut h=EditUi::new();h.screen=egui::vec2(1000.,700.);
    h.open("fill.hex",HEX_A,false);
    hex_select(&mut h,0x1003,0x1000);
    let orig=h.tab().position.selection;
    h.app.open_pattern(EditKind::Fill,false,false,"AA 55".into());
    h.frame(vec![]);
    h.click("取消 / Cancel");h.frame(vec![]);assert_eq!(orig,h.tab().position.selection);
    h.app.open_pattern(EditKind::Fill,false,false,"AA 55".into());
    h.app.pattern_dialog.as_mut().unwrap().name =
        format!("C:/{}fill.hex", "long source folder/".repeat(16));
    h.frame(vec![]);
    let p = h.app.pattern_dialog.as_ref().unwrap().ready_preview().unwrap();
    assert_eq!(p.sparse.as_ref().unwrap().before_cells, [Some(0xaa), None, None, Some(0xbb)]);
    assert_eq!(p.first, [0xaa, 0x55, 0xaa, 0x55]);
    h.scroll_pattern_labels(&["AA — — BB"]);
    h.click("填滿選區 / Fill selection 4 Bytes");
    phase3b_wait(&mut h,|h|h.app.pattern_dialog.is_none()&&!h.app.ws.busy());
    hex_values(&h,0x1000..0x1004,&[Some(0xaa),Some(0x55),Some(0xaa),Some(0x55)]);
    assert_eq!(h.tab().selection_defined(),Some(4));c_undo(&mut h);
    h.screen=egui::vec2(680.,440.);h.frame(vec![]);hex_select(&mut h,0x1001,0x1002);
    h.app.open_pattern(EditKind::Fill,false,false,"FF".into());let out=h.frame(vec![]);
    let pos=find_text(&out,"取消 / Cancel").expect("cancel");assert!(pos.y<h.screen.y);
    h.click("取消 / Cancel");assert!(h.app.pattern_dialog.is_none());
    assert_eq!(h.tab().defined_count(),2);
}

#[test]
fn sparse_empty_append_requires_explicit_eof_after_dialog_changes() {
    let mut h = EditUi::new();
    let source = b":02000004FFFFFC\n:01FFFF00A55C\n:00000001FF\n";
    let id = h.open("high-empty.hex", source, false);
    hex_select(&mut h, 0xffff_ffff, 0xffff_ffff);
    c_delete(&mut h);
    h.click("確認清空整份文件 / Confirm clearing the entire document");
    h.click("刪除 / Delete 1 Bytes");
    c_settle(&mut h);
    let summary = h.app.ws.history_summary();
    let version = h.tab().content_version();
    assert!(h.tab().position.selection.is_none());
    assert!(h.tab().position.bounds.is_empty());
    assert_eq!(h.app.ws.edit_target().unwrap().append, 0xffff_ffff);
    assert_eq!(h.app.edit_menu_disabled_hint(Command::Sequence, true), "無選區 / No selection");
    assert_eq!(h.app.edit_menu_disabled_hint(Command::Resize, false), "Intel HEX · 調整大小不可用 / Resize unavailable");
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF".into())]);
    h.click("檔尾追加 / Append at EOF");
    let out = h.frame(vec![]);
    assert!(find_text(&out, "無選區 / No selection").is_some(), "unchecked append still permits an implicit no-cursor insertion");
    assert!(find_text(&out, "游標起點 / Starting at cursor").is_none());
    h.key(Key::Enter, Modifiers::NONE, None);
    h.click("套用 / Apply");
    assert!(h.app.pattern_dialog.is_some());
    assert_eq!(h.tab().content_version(), version);
    assert_eq!(h.app.ws.history_summary(), summary);
    assert!(h.tab().position.bounds.is_empty());
    h.click("覆寫 / Overwrite");
    h.click("插入 / Insert");
    assert!(find_text(&h.frame(vec![]), "無選區 / No selection").is_some());
    h.click("檔尾追加 / Append at EOF");
    h.click("取消 / Cancel");
    assert_eq!(h.app.ws.history_summary(), summary);
    assert!(h.tab().position.bounds.is_empty());

    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF FF".into())]);
    assert!(find_text(&h.frame(vec![]), "套用 / Apply").is_some());
    assert_eq!(h.app.ws.history_summary(), summary);
    h.click("取消 / Cancel");
    assert_eq!(h.tab().content_version(), version);

    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("FF".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    assert_eq!(h.tab().id, id);
    assert_eq!(h.tab().position.bounds, ByteRange::new(0xffff_ffff, 0x1_0000_0000).unwrap());
    assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xff));
    c_undo(&mut h);
    assert!(h.tab().position.bounds.is_empty());
    c_undo(&mut h);
    assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xa5));
    assert!(!h.tab().modified());
    c_redo(&mut h);
    c_redo(&mut h);
    assert_eq!(h.tab().cell(0xffff_ffff), Cell::Data(0xff));
    assert_eq!(std::fs::read(h.temp.0.join("high-empty.hex")).unwrap(), source);

    // A source containing only EOF has no cursor and a different append
    // anchor (zero). Explicit append remains its sole valid insertion path.
    let empty = b":00000001FF\n";
    h.open("only-eof.hex", empty, false);
    assert_eq!(h.app.ws.edit_target().unwrap().append, 0);
    h.key(Key::Insert, Modifiers::NONE, None);
    h.key(Key::Enter, Modifiers::NONE, None);
    assert!(h.app.pattern_dialog.is_none());
    h.click("編輯 / Edit");
    h.click("檔尾追加 / Append at EOF");
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("11".into())]);
    h.click("檔尾追加 / Append at EOF");
    assert!(find_text(&h.frame(vec![]), "無選區 / No selection").is_some());
    h.click("檔尾追加 / Append at EOF");
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    assert_eq!(h.tab().position.bounds, ByteRange::new(0, 1).unwrap());
    assert_eq!(h.tab().cell(0), Cell::Data(0x11));
    c_undo(&mut h);
    assert!(h.tab().position.bounds.is_empty());
    assert!(!h.tab().modified());
    c_redo(&mut h);
    assert_eq!(h.tab().cell(0), Cell::Data(0x11));
    // A valid selected insertion must continue to work without Append.
    hex_select(&mut h, 0, 0);
    h.key(Key::Enter, Modifiers::NONE, None);
    h.frame(vec![]);
    h.frame(vec![egui::Event::Text("22".into())]);
    h.click("插入 / Insert 1 Bytes");
    phase3b_wait(&mut h, |h| h.app.pattern_dialog.is_none() && !h.app.ws.busy());
    hex_values(&h, 0..2, &[Some(0x22), Some(0x11)]);
    assert_eq!(std::fs::read(h.temp.0.join("only-eof.hex")).unwrap(), empty);
}
