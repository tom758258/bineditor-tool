use super::*;
use crate::layout::bookmarks::{Marks, clean_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Target {
    id: DocumentId,
    core: u64,
    version: u64,
    source_epoch: u64,
    tabs: u64,
    selection: u64,
    cursor: Option<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Toggle,
    Next(bool),
    Manage,
}
#[derive(Clone)]
enum Confirm {
    Remove(u64, String),
    Clear(Marks),
}
struct Manager {
    target: Target,
    selected: Option<u64>,
    name: String,
    confirm: Option<Confirm>,
    standalone: bool,
}

#[derive(Default)]
pub(super) struct Panel {
    manager: Option<Manager>,
    pub(super) context: Option<Target>,
}
impl Panel {
    pub(super) fn open(&self) -> bool {
        self.manager.is_some()
    }
    pub(super) fn close(&mut self) {
        self.manager = None;
        self.context = None;
    }
}

fn address_label(unit: bineditor_tool_core::AddressUnit, byte: u64) -> String {
    let address = unit.display_address(byte);
    if unit.bytes() == 1 {
        format!("0x{byte:X}")
    } else {
        format!("0x{:X} +{}", address.address, address.offset)
    }
}
pub(super) fn position_label(unit: bineditor_tool_core::AddressUnit, byte: u64, l: Lang) -> String {
    let shown = address_label(unit, byte);
    if unit.bytes() == 1 {
        shown
    } else {
        format!("{shown} · {} 0x{byte:X}", l.text("位元組", "Byte"))
    }
}
fn cursor(t: &crate::workspace::Tab) -> Option<u64> {
    (!t.outside_input_blocked)
        .then_some(t.position.selection)
        .flatten()
        .map(|s| s.cursor)
        .filter(|&b| t.position.contains(b))
}
pub(super) fn commands(l: Lang) -> [(&'static str, Action); 4] {
    [
        (
            l.text(
                "新增／移除書籤 (Ctrl+F2)",
                "Add / remove bookmark (Ctrl+F2)",
            ),
            Action::Toggle,
        ),
        (
            l.text("下一個書籤 (F2)", "Next bookmark (F2)"),
            Action::Next(false),
        ),
        (
            l.text("上一個書籤 (Shift+F2)", "Previous bookmark (Shift+F2)"),
            Action::Next(true),
        ),
        (l.text("管理書籤…", "Manage bookmarks…"), Action::Manage),
    ]
}
pub(super) fn next(marks: &Marks, t: &crate::workspace::Tab, back: bool) -> Option<(u64, bool)> {
    let cur = cursor(t)?;
    let mut valid = marks
        .keys()
        .copied()
        .filter(|&b| t.position.contains(b) && b != cur);
    if back {
        let wrap = valid.clone().next_back()?;
        Some(
            valid
                .rfind(|&b| b < cur)
                .map_or((wrap, true), |b| (b, false)),
        )
    } else {
        let wrap = valid.clone().next()?;
        Some(
            valid
                .find(|&b| b > cur)
                .map_or((wrap, true), |b| (b, false)),
        )
    }
}
impl App {
    pub(super) fn bookmark_target(&self) -> Option<Target> {
        if self.ws.comparison_active()
            || self.ws.editing()
            || self.ws.closing()
            || self.ws.picker_exit_pending()
        {
            return None;
        }
        let t = self
            .ws
            .active_tab()
            .filter(|t| !t.invalid && t.error.is_none() && t.pending_save.is_none())?;
        if self
            .ws
            .output
            .running
            .as_ref()
            .is_some_and(|r| r.target() == Some(t.id) || t.path.as_ref() == Some(&r.path))
        {
            return None;
        }
        Some(Target {
            id: t.id,
            core: t.identity(),
            version: t.content_version(),
            source_epoch: t.bookmark_epoch(),
            tabs: self.ws.tab_revision(),
            selection: t.position.selection_revision(),
            cursor: cursor(t),
        })
    }
    fn bookmark_matches(&self, target: Target) -> bool {
        self.bookmark_target() == Some(target)
    }
    pub(super) fn bookmark_enabled(&self, target: Target, action: Action) -> bool {
        if self.ime || !self.bookmark_matches(target) {
            return false;
        }
        match action {
            Action::Manage => true,
            Action::Toggle => target.cursor.is_some_and(|b| {
                self.ws
                    .active_tab()
                    .is_some_and(|t| matches!(t.status_cell(b), Cell::Data(_) | Cell::Gap))
            }),
            Action::Next(_) => target.cursor.is_some(),
        }
    }
    pub(super) fn bookmark_command(&mut self, action: Action, target: Target, ctx: &egui::Context) {
        if !self.bookmark_enabled(target, action) {
            return;
        }
        let t = self.ws.active_tab().unwrap();
        let path = t.path.clone();
        let marks = self.ws.bookmarks.marks(target.id, path.as_deref());
        match action {
            Action::Toggle => {
                let byte = target.cursor.unwrap();
                match marks.and_then(|m| m.get(&byte)) {
                    Some(name) if !name.is_empty() => {
                        self.bookmarks_ui.manager = Some(Manager {
                            target,
                            selected: Some(byte),
                            name: name.clone(),
                            confirm: Some(Confirm::Remove(byte, name.clone())),
                            standalone: true,
                        });
                    }
                    existing => {
                        let name = existing.is_none().then(String::new);
                        self.ws
                            .bookmarks
                            .set(target.id, path.as_deref(), byte, name);
                        self.ws.bookmarks.tick(ctx);
                        self.focus_grid = true;
                    }
                }
            }
            Action::Next(back) => {
                if let Some((byte, wrap)) = marks.and_then(|m| next(m, t, back)) {
                    if self.bookmark_jump(byte) && wrap {
                        self.ws
                            .success(msg!("書籤已循環跳轉", "Wrapped to bookmark"));
                    }
                } else {
                    self.ws
                        .success(msg!("沒有其他有效書籤", "No other valid bookmark"));
                }
            }
            Action::Manage => {
                let selected = target
                    .cursor
                    .filter(|b| marks.is_some_and(|m| m.contains_key(b)));
                let name = selected
                    .and_then(|b| marks.and_then(|m| m.get(&b)))
                    .cloned()
                    .unwrap_or_default();
                self.bookmarks_ui.manager = Some(Manager {
                    target,
                    selected,
                    name,
                    confirm: None,
                    standalone: false,
                });
            }
        }
        ctx.request_repaint();
    }
    pub(super) fn bookmark_jump(&mut self, byte: u64) -> bool {
        let Some(t) = self
            .ws
            .active_tab_mut()
            .filter(|t| t.position.contains(byte) && !t.invalid && t.error.is_none())
        else {
            return false;
        };
        t.tail_stop = false;
        t.search.reset_step();
        t.position.choose(byte, false, t.visible_rows);
        if t.outside_input_blocked {
            t.outside_input_blocked = false;
            t.hex_input = true;
        }
        t.position.reveal_column = true;
        self.grid.reset();
        self.focus_grid = true;
        true
    }
    pub(super) fn bookmark_dialog(&mut self, ctx: &egui::Context, escape: bool) -> bool {
        let Some(mut d) = self.bookmarks_ui.manager.take() else {
            return false;
        };
        if !self.bookmark_matches(d.target) {
            self.ws
                .record_failure(msg!("書籤目標已變更", "Bookmark target changed"));
            self.focus_grid = true;
            return true;
        }
        let t = self.ws.active_tab().unwrap();
        let path = t.path.clone();
        let marks = self
            .ws
            .bookmarks
            .marks(t.id, path.as_deref())
            .cloned()
            .unwrap_or_default();
        let l = self.ws.lang;
        if let Some(confirm) = d.confirm.clone() {
            let mut accept = false;
            let mut close = escape;
            egui::Modal::new(Id::unique(("bookmark-confirm", d.target))).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 430.));
                match &confirm {
                    Confirm::Remove(byte, name) => {
                        title_band(
                            ui,
                            l.text("移除具名書籤？", "Remove named bookmark?"),
                            false,
                        );
                        ui.label(format!(
                            "{} · {name}",
                            position_label(t.position.unit, *byte, l)
                        ));
                    }
                    Confirm::Clear(list) => {
                        title_band(
                            ui,
                            l.text("清空本檔書籤？", "Clear this file's bookmarks?"),
                            false,
                        );
                        ui.label(format!("{} {}", list.len(), l.text("筆", "marks")));
                    }
                }
                let source = t.name();
                if let Some(path) = &t.path {
                    details::location(ui, l, path);
                }
                ui.add(egui::Label::new(source.get(l)).truncate())
                    .on_hover_text(source.get(l));
                if ui.button(l.text("返回", "Back")).clicked() {
                    close = true;
                }
                if ui.button(l.text("確定移除", "Confirm removal")).clicked() {
                    accept = true;
                }
            });
            if accept && !escape && !self.ime {
                match confirm {
                    Confirm::Remove(byte, name) if marks.get(&byte) == Some(&name) => {
                        self.ws
                            .bookmarks
                            .set(d.target.id, path.as_deref(), byte, None);
                        d.selected = None;
                    }
                    Confirm::Clear(list) if list == marks => {
                        self.ws.bookmarks.clear(d.target.id, path.as_deref());
                        d.selected = None;
                    }
                    _ => self.ws.record_failure(msg!(
                        "書籤已變，請重新確認",
                        "Bookmarks changed. Confirm again."
                    )),
                }
                self.ws.bookmarks.tick(ctx);
                close = true;
            }
            if close {
                d.confirm = None;
                if d.standalone {
                    self.focus_grid = true;
                    return true;
                }
            }
            self.bookmarks_ui.manager = Some(d);
            return true;
        }
        let mut done = escape;
        let mut jump = None;
        let mut update = None;
        let mut remove = None;
        let cur = d
            .target
            .cursor
            .filter(|&b| matches!(t.status_cell(b), Cell::Data(_) | Cell::Gap));
        egui::Modal::new(Id::unique(("bookmark-manager", d.target))).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 520.));
            if dialog_heading(ui, l.text("管理書籤", "Manage bookmarks")) {
                done = true;
                return;
            }
            let source = t.name();
            if let Some(path) = &t.path {
                details::location(ui, l, path);
            }
            ui.add(egui::Label::new(source.get(l)).truncate())
                .on_hover_text(source.get(l));
            ui.label(format!("{} {}", marks.len(), l.text("筆", "marks")));
            ui.label(l.text(
                "書籤固定於 Byte 位址，不隨插入或刪除移動。",
                "Bookmarks stay at fixed byte addresses after insertion or deletion.",
            ));
            if path.is_none() {
                ui.label(l.text("本次工作階段", "This session"));
            }
            if let Some(b) = cur {
                ui.label(format!(
                    "{} {}",
                    l.text("目前位置", "Current position"),
                    position_label(t.position.unit, b, l)
                ));
            }
            details::field(
                ui,
                l.text("名稱", "Name"),
                l.text(
                    "具名文件依路徑保存書籤，未命名文件只保留於本次工作階段。",
                    "Marks are stored by file path. Unnamed files keep marks for this session.",
                ),
            );
            ui.text_edit_singleline(&mut d.name);
            let name = clean_name(&d.name);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        cur.is_some() && name.is_some(),
                        egui::Button::new(
                            l.text("新增或改名游標處的書籤", "Add or rename bookmark at cursor"),
                        ),
                    )
                    .clicked()
                {
                    update = cur.zip(name.clone());
                }
                if ui
                    .add_enabled(
                        d.selected.is_some() && name.is_some(),
                        egui::Button::new(l.text("重新命名所選書籤", "Rename selected bookmark")),
                    )
                    .clicked()
                {
                    update = d.selected.zip(name.clone());
                }
            });
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() * 0.40).clamp(60., 250.))
                .show(ui, |ui| {
                    let unit = t.position.unit;
                    let grouped = unit.bytes() != 1;
                    let caption = if grouped {
                        format!("{} ({} B)", l.text("位址", "Address"), unit.bytes())
                    } else {
                        l.text("位元組位址", "Byte address").into()
                    };
                    egui::Grid::new("bookmark-columns")
                        .num_columns(if grouped { 4 } else { 3 })
                        .spacing([6., 4.])
                        .max_col_width(if grouped { 124. } else { 166. })
                        .striped(true)
                        .show(ui, |ui| {
                            ui.strong(l.text("名稱", "Name"));
                            ui.strong(caption);
                            if grouped {
                                ui.strong(l.text("位元組位址", "Byte address"));
                            }
                            ui.strong(l.text("狀態", "Status"));
                            ui.end_row();
                            for (&byte, name) in &marks {
                                let status = match t.status_cell(byte) {
                                    Cell::Outside => l.text("超界", "Out of range"),
                                    Cell::Gap => l.text("未定義", "Undefined"),
                                    Cell::Data(_) => l.text("可跳轉", "Available"),
                                    Cell::Pending => l.text("讀取中", "Pending"),
                                    Cell::Unavailable => l.text("錯誤", "Error"),
                                };
                                let shown_name = if name.is_empty() {
                                    l.text("未命名書籤", "Unnamed bookmark")
                                } else {
                                    name
                                };
                                let selected = d.selected == Some(byte);
                                let short = if shown_name.chars().count() > 10 {
                                    shown_name
                                        .chars()
                                        .take(9)
                                        .chain(std::iter::once('…'))
                                        .collect::<String>()
                                } else {
                                    shown_name.to_owned()
                                };
                                let mut clicked = ui
                                    .add(egui::Button::selectable(selected, short).wrap())
                                    .on_hover_text(shown_name)
                                    .clicked();
                                clicked |= ui
                                    .add(
                                        egui::Button::selectable(
                                            selected,
                                            address_label(unit, byte),
                                        )
                                        .wrap(),
                                    )
                                    .clicked();
                                if grouped {
                                    clicked |= ui
                                        .add(
                                            egui::Button::selectable(
                                                selected,
                                                format!("0x{byte:X}"),
                                            )
                                            .wrap(),
                                        )
                                        .clicked();
                                }
                                clicked |= ui
                                    .add(egui::Button::selectable(selected, status).wrap())
                                    .clicked();
                                if clicked {
                                    d.selected = Some(byte);
                                    d.name = name.clone();
                                }
                                ui.end_row();
                            }
                        });
                });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        d.selected.is_some_and(|b| t.position.contains(b)),
                        egui::Button::new(l.text("跳至", "Jump")),
                    )
                    .clicked()
                {
                    jump = d.selected;
                }
                if ui
                    .add_enabled(
                        d.selected.is_some(),
                        egui::Button::new(l.text("移除", "Remove")),
                    )
                    .clicked()
                {
                    remove = d.selected;
                }
                if ui
                    .add_enabled(
                        !marks.is_empty(),
                        egui::Button::new(
                            l.text("清空本檔書籤…", "Clear bookmarks for this file…"),
                        ),
                    )
                    .clicked()
                {
                    d.confirm = Some(Confirm::Clear(marks.clone()));
                }
                if ui.button(l.text("關閉", "Close")).clicked() {
                    done = true;
                }
            });
        });
        if !done && !self.ime {
            if let Some((byte, name)) = update {
                self.ws
                    .bookmarks
                    .set(d.target.id, path.as_deref(), byte, Some(name));
                d.selected = Some(byte);
                self.ws.bookmarks.tick(ctx);
            }
            if let Some(byte) = remove
                && let Some(name) = marks.get(&byte)
            {
                if name.is_empty() {
                    self.ws
                        .bookmarks
                        .set(d.target.id, path.as_deref(), byte, None);
                    self.ws.bookmarks.tick(ctx);
                    d.selected = None;
                } else {
                    d.confirm = Some(Confirm::Remove(byte, name.clone()));
                }
            }
            if let Some(byte) = jump {
                done = self.bookmark_jump(byte);
            }
        }
        if done {
            self.focus_grid = true;
        } else {
            self.bookmarks_ui.manager = Some(d);
        }
        true
    }
}
