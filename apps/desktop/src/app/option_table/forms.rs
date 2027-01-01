//! The editor owns only transient input. One accepted command changes the document.
mod structure;

use super::super::{check_box, segment_value, transfer_dialog::show_field};
use crate::i18n::{Lang, Message};
use bineditor_tool_option_table::{
    Choice, Column, Feature, Field, Level, Radix, Rule, RuleKind, Table,
    edit::{Edit, Mapping, Part, RuleInput},
};
use eframe::egui::{self, Id, Ui};
use std::borrow::Cow;
use structure::Group;

#[derive(Default)]
pub(super) struct Forms {
    input: Input,
    // A focus change and input for the next field can arrive in one frame.
    // Keep both edits until each has passed its own validation.
    drafts: std::collections::VecDeque<Draft>,
    group: Option<Group>,
    choice: Option<String>,
    field: Option<String>,
    custom: bool,
    serial: u64,
    after: Option<Next>,
    reveal: Option<(String, Column)>,
}

// The current content owns its validation outcome; changing or removing
// that content retires the outcome. The editor's job owns in-flight work.
struct Draft {
    id: Id,
    edit: Edit,
    status: DraftStatus,
}

enum DraftStatus {
    Pending,
    Rejected(Message),
    Interrupted,
}

impl Draft {
    fn new(id: Id, edit: Edit) -> Self {
        Self {
            id,
            edit,
            status: DraftStatus::Pending,
        }
    }
}

enum Next {
    Start(Edit),
    Choice(String),
    Field(String),
    Custom(bool),
}

#[derive(Default)]
struct Input {
    active: Option<Id>,
    restore: Option<Id>,
    // Inside a compound edit, Escape restores the field as it was on entry.
    original: Option<String>,
    revert: Option<Id>,
}

// TextEdit processes keyboard input before placing the caret, and a complete
// click can already have surrendered focus. Route each side of the press to
// its owner independently of widget order. Keep TextEdit's selection and undo.
#[derive(Clone, Copy)]
pub(super) struct FilterTransfer {
    pub(super) from: Option<Id>,
    pub(super) to: Id,
    pub(super) boundary: usize,
}

pub(super) fn text_field(ui: &mut Ui, id: Id, edit: egui::TextEdit<'_>) -> egui::Response {
    use egui::Event;
    let edit = edit.id(id);
    let transfer = ui.data(|d| d.get_temp::<FilterTransfer>(Id::unique("option-filter-transfer")));
    let boundary = ui.input(|i| {
        if let Some(t) = transfer {
            return (ui.is_enabled() && t.from != Some(t.to))
                .then_some(t.boundary.min(i.events.len()));
        }
        if !ui.is_enabled()
            || !(i.pointer.primary_pressed() || i.pointer.primary_released())
            || !i.events.iter().any(|e| {
                // A focus-changing click must not lose editing keys or
                // clipboard operations any more than inserted text.
                matches!(
                    e,
                    Event::Text(_)
                        | Event::Paste(_)
                        | Event::Ime(_)
                        | Event::Copy
                        | Event::Cut
                        | Event::Key { pressed: true, .. }
                )
            })
        {
            return None;
        }
        i.events.iter().position(|e| {
            matches!(
                e,
                Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    ..
                }
            )
        })
    });
    let Some(boundary) = boundary else {
        return show_field(ui, edit).response.response;
    };
    let (old, new) = if let Some(t) = transfer {
        (t.from == Some(id), t.to == id)
    } else {
        (
            ui.memory(|m| m.had_focus_last_frame(id)),
            ui.ctx()
                .read_response(id)
                .is_some_and(|r| r.clicked() || r.is_pointer_button_down_on()),
        )
    };
    if old == new {
        return show_field(ui, edit).response.response;
    }

    // Split without copying clipboard contents. The pointer state is already
    // computed by egui for this frame and remains available to both fields.
    let mut other = ui.input_mut(|i| i.events.split_off(boundary));
    if new {
        ui.input_mut(|i| std::mem::swap(&mut i.events, &mut other));
    }
    // Only this widget may finish the input that preceded a blur.
    let policy = ui.ctx().options_mut(|o| {
        std::mem::replace(
            &mut o.input_options.surrender_focus_on,
            egui::SurrenderFocusOn::Never,
        )
    });
    let previous = ui.memory(|m| m.focused());
    ui.memory_mut(|m| m.request_focus(id));
    let response = show_field(ui, edit).response.response;
    ui.ctx()
        .options_mut(|o| o.input_options.surrender_focus_on = policy);
    ui.input_mut(|i| {
        if new {
            std::mem::swap(&mut i.events, &mut other);
        }
        i.events.append(&mut other);
    });
    // A button press on its own need not blur yet. Starting validation
    // before release would disable the very button the user is clicking.
    if old && previous != Some(id) {
        ui.memory_mut(|m| {
            m.surrender_focus(id);
            if let Some(other) = previous {
                m.request_focus(other);
            }
        });
    }
    response
}

impl Input {
    fn text(&mut self, ui: &mut Ui, id: Id, value: &str, multi: bool) -> Option<String> {
        let enabled = ui.is_enabled();
        let revert = enabled && self.revert == Some(id);
        if revert {
            self.revert = None;
            ui.memory_mut(|m| m.surrender_focus(id));
            egui::TextEdit::store_state(ui.ctx(), id, Default::default());
        }
        let restoring = enabled && self.restore == Some(id);
        if restoring {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let mut buffer = Cow::Borrowed(value);
        let edit = if multi {
            egui::TextEdit::multiline(&mut buffer).desired_rows(2)
        } else {
            egui::TextEdit::singleline(&mut buffer)
        };
        let response = text_field(ui, id, edit.desired_width(f32::INFINITY));
        if enabled && ui.memory(|m| m.has_focus(id)) {
            if self.active != Some(id) {
                self.original = Some(value.to_owned());
            }
            self.active = Some(id);
            if restoring || response.gained_focus() {
                response.scroll_to_me(None);
            }
            if restoring {
                self.restore = None;
            }
        }
        if revert {
            self.original.take()
        } else {
            (enabled && response.changed()).then(|| buffer.into_owned())
        }
    }
}

impl Forms {
    pub(super) fn busy(&self) -> bool {
        self.group.is_some()
    }

    pub(super) fn dirty(&self) -> bool {
        !self.drafts.is_empty() || self.group.as_ref().is_some_and(|g| g.changed)
    }

    pub(super) fn editing(&self) -> bool {
        self.input.active.is_some()
    }

    pub(super) fn focused_field(&self) -> Option<Id> {
        self.input.active
    }

    pub(super) fn filter_has_focus(&mut self) {
        // A real move to the filter supersedes any old automatic restoration.
        self.input.restore = None;
        self.input.active = None;
    }

    pub(super) fn recovery_field(&self) -> Option<Id> {
        self.input.restore
    }

    pub(super) fn pending(&self) -> Option<Edit> {
        self.drafts.front().map(|d| d.edit.clone()).or_else(|| {
            self.group
                .as_ref()
                .filter(|g| g.changed && g.valid())
                .map(|g| g.edit.clone())
        })
    }

    pub(super) fn inline_submission(&self, edit: &Edit) -> bool {
        self.drafts.front().is_some_and(|d| &d.edit == edit)
    }

    pub(super) fn rejection(&self) -> Option<&Message> {
        match &self.drafts.front()?.status {
            DraftStatus::Rejected(message) => Some(message),
            _ => None,
        }
    }

    pub(super) fn interrupted(&self) -> bool {
        self.drafts
            .front()
            .is_some_and(|d| matches!(d.status, DraftStatus::Interrupted))
    }

    pub(super) fn interrupt(&mut self) {
        if let Some(draft) = self.drafts.front_mut() {
            draft.status = DraftStatus::Interrupted;
        }
    }

    pub(super) fn reject(
        &mut self,
        error: &bineditor_tool_option_table::Error,
        message: Message,
    ) -> bool {
        use bineditor_tool_option_table::Error;
        let Some(draft) = self.drafts.front_mut() else {
            return false;
        };
        // Only a definite validation rejection belonging to this inline
        // field makes unchanged content ineligible for another submission.
        // Cancellation, capacity and task errors permit an explicit retry.
        if matches!(
            (&draft.edit, error),
            (Edit::TableName(_), Error::Invalid("table" | "name"))
                | (
                    Edit::Text {
                        column: Column::Name,
                        ..
                    },
                    Error::Invalid("name" | "features.name" | "options.name")
                )
                | (Edit::RenameField { .. }, Error::Invalid("fields.title"))
        ) {
            draft.status = DraftStatus::Rejected(message);
            true
        } else {
            false
        }
    }

    pub(super) fn cancel_restore(&mut self) {
        self.input.restore = None;
    }

    pub(super) fn escape(&mut self) -> bool {
        if let Some(id) = self.input.active.take() {
            self.input.revert = Some(id);
            if !self.busy() {
                self.input.original = None;
            }
            self.input.restore = None;
            self.drafts.retain(|draft| draft.id != id);
            true
        } else if self.drafts.pop_front().is_some() {
            self.input = Input::default();
            true
        } else {
            self.input = Input::default();
            self.group.take().is_some()
        }
    }

    pub(super) fn applied(&mut self) {
        if let Some(group) = self.group.take() {
            match group.edit {
                Edit::AddChoice { .. } => self.choice = None,
                Edit::AddField { .. } => self.field = None,
                _ => {}
            }
            self.input = Input::default();
        }
        self.drafts.pop_front();
        if let Some(action) = self.after.take() {
            self.go(action);
        }
    }

    pub(super) fn failed(&mut self) {
        self.after = None;
        self.input.restore = self.drafts.front().map(|d| d.id).or(self.input.active);
    }

    fn start(&mut self, edit: Edit) {
        self.go(Next::Start(edit));
    }

    // A click that leaves a dirty field must wait for its validation. Keep
    // showing that field on failure, including its selected option and column.
    fn go(&mut self, action: Next) {
        if !self.drafts.is_empty() {
            // A blocked action must not unexpectedly execute after the
            // user later corrects (or retries) a retained draft.
            if self.rejection().is_none() && !self.interrupted() {
                self.after = Some(action);
            }
            return;
        }
        match action {
            Next::Start(edit) => {
                self.serial += 1;
                self.input = Input::default();
                self.group = Some(Group::new(edit));
            }
            Next::Choice(id) => self.choice = Some(id),
            Next::Field(id) => self.field = Some(id),
            Next::Custom(open) => self.custom = open,
        }
    }

    /// Select the stable target of a review after the editor has admitted
    /// any outstanding draft. Never change selection on a rejected edit.
    pub(super) fn navigate(
        &mut self,
        feature: &Feature,
        review: &bineditor_tool_option_table::Review,
        address: Option<String>,
    ) {
        let Some(target) = review.target.as_ref() else {
            return;
        };
        if target != &feature.id {
            self.choice = Some(target.clone());
        }
        if let Column::Extra(id) = &review.column {
            self.custom = true;
            self.field = Some(id.clone());
        }
        match review.column {
            Column::Mapping => {
                let mut mapping = structure::mapping(feature);
                if mapping.parts.len() == 1
                    && feature.segments[0].address.is_none()
                    && let Some(address) = address
                {
                    mapping.parts[0].address = address;
                }
                self.start(Edit::SetMapping {
                    feature: feature.id.clone(),
                    mapping,
                });
            }
            Column::Rule => {
                if let Some(c) = feature.options.iter().find(|c| &c.id == target) {
                    self.start(Edit::SetRule {
                        choice: c.id.clone(),
                        rule: existing_rule_input(&c.rule, feature.width),
                    });
                }
            }
            _ => self.reveal = Some((target.clone(), review.column.clone())),
        }
    }
    pub(super) fn selected_choice(&self) -> Option<&str> {
        self.choice.as_deref()
    }
    fn reveal(&mut self, ui: &Ui, target: &str, column: Column, id: Id) {
        if ui.is_enabled()
            && self
                .reveal
                .as_ref()
                .is_some_and(|(t, c)| t == target && *c == column)
        {
            self.reveal = None;
            self.input.restore = Some(id);
        }
    }

    pub(super) fn add_feature(&mut self, table: &Table) {
        let space = table.spaces.first().map_or("main", |s| s.id.as_str());
        self.start(Edit::AddFeature {
            name: String::new(),
            mapping: Mapping {
                new_space: table.spaces.is_empty().then(structure::new_space),
                width: 0,
                parts: vec![Part {
                    space: space.to_owned(),
                    address: String::new(),
                    source: String::new(),
                    target: String::new(),
                }],
            },
        });
    }

    pub(super) fn remove_feature(&mut self, feature: &Feature) {
        self.start(Edit::RemoveFeature(feature.id.clone()));
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        lang: Lang,
        table: &Table,
        selected: Option<&str>,
        preserve_focus: bool,
    ) -> Option<Edit> {
        let feature = table
            .features
            .iter()
            .find(|f| Some(f.id.as_str()) == selected);
        let active = self.input.active;
        let enter = ui.input(|i| {
            i.events.iter().any(|event| {
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            })
        });
        let mut result = None;
        let mut cancel = false;
        let group = self.group.as_ref().map(|_| self.serial);
        egui::ScrollArea::vertical()
            .id_salt(("details", selected, group))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(group) = self.group.as_mut() {
                    ui.push_id(self.serial, |ui| {
                        group.show(ui, lang, table, feature, &mut self.input);
                        ui.separator();
                        ui.horizontal_wrapped(|ui| {
                            let confirm = if group.removal() {
                                lang.text("移除", "Remove")
                            } else {
                                lang.text("完成", "Done")
                            };
                            if ui
                                .add_enabled(group.valid(), egui::Button::new(confirm))
                                .clicked()
                            {
                                // Finishing an unchanged rule must not reinterpret its raw spelling.
                                if matches!(group.edit, Edit::SetRule { .. }) && !group.changed {
                                    cancel = true;
                                } else {
                                    result = Some(group.edit.clone());
                                }
                            }
                            cancel |= ui.button(lang.text("取消", "Cancel")).clicked();
                        });
                    });
                } else {
                    self.details(ui, lang, table, feature);
                }
            });
        // Modal prompts and background jobs temporarily disable the panel.
        // Preserve focus without routing any input back through the modal.
        if !ui.is_enabled() {
            self.input.restore = self.input.restore.or(active);
            return None;
        }
        // The restored field may belong to a previously selected item.
        self.input.restore = None;
        if cancel {
            self.group = None;
            self.input = Input::default();
        } else if preserve_focus
            && self.input.active == active
            && let Some(id) = active
        {
            ui.memory_mut(|m| m.request_focus(id));
        }
        if self
            .input
            .active
            .is_some_and(|id| !ui.memory(|m| m.has_focus(id)))
        {
            self.input.active = None;
        }
        // Decide after all widgets have seen the event, including a click into
        // a later field. Enter surrenders focus only for single-line editors.
        if let Some(draft) = self.drafts.front()
            && !preserve_focus
            && !ui.memory(|m| m.has_focus(draft.id))
            && (matches!(draft.status, DraftStatus::Pending)
                || matches!(draft.status, DraftStatus::Interrupted)
                    && enter
                    && active == Some(draft.id))
        {
            return Some(draft.edit.clone());
        }
        result
    }

    fn inline(
        &mut self,
        ui: &mut Ui,
        id: Id,
        value: &str,
        multi: bool,
        make: impl FnOnce(String) -> Edit,
    ) {
        let current = match self.drafts.iter().find(|d| d.id == id).map(|d| &d.edit) {
            Some(
                Edit::TableName(s)
                | Edit::RenameField { title: s, .. }
                | Edit::Text { value: Some(s), .. },
            ) => s.as_str(),
            _ => value,
        };
        if let Some(text) = self.input.text(ui, id, current, multi) {
            if text == value {
                self.drafts.retain(|draft| draft.id != id);
            } else if let Some(draft) = self.drafts.iter_mut().find(|d| d.id == id) {
                let edit = make(text);
                if draft.edit != edit {
                    draft.edit = edit;
                    draft.status = DraftStatus::Pending;
                }
            } else {
                let draft = Draft::new(id, make(text));
                if ui.memory(|m| m.had_focus_last_frame(id)) {
                    self.drafts.push_front(draft);
                } else {
                    self.drafts.push_back(draft);
                }
            }
        }
    }

    fn details(&mut self, ui: &mut Ui, l: Lang, table: &Table, feature: Option<&Feature>) {
        ui.horizontal(|ui| {
            ui.label(l.text("表格名稱", "Table name"));
            self.inline(
                ui,
                ui.make_persistent_id("table"),
                &table.name,
                false,
                Edit::TableName,
            );
        });
        ui.separator();
        let mut choice = None;
        if let Some(f) = feature {
            ui.horizontal(|ui| {
                ui.label(l.text("功能名稱", "Feature name"));
                let id = ui.make_persistent_id(("name", &f.id));
                self.reveal(ui, &f.id, Column::Name, id);
                self.inline(ui, id, &f.name, false, |name| {
                    text(&f.id, Column::Name, Some(name))
                });
            });
            ui.horizontal_wrapped(|ui| {
                let s = &f.segments[0];
                let bits = f.width.map_or_else(|| "?".to_owned(), |w| w.to_string());
                ui.monospace(tr!(
                    l,
                    "{}   位址 {}   位元 {:?}   ·   位寬 {}",
                    "{}   Address {}   Bits {:?}   ·   Width {}",
                    s.space,
                    s.address.as_deref().unwrap_or("?"),
                    s.source_bits,
                    bits
                ));
                if f.segments.len() > 1 {
                    ui.label(tr!(l, "共 {} 段", "{} segments", f.segments.len()));
                }
                if ui
                    .button(l.text("編輯位址與位元", "Edit mapping"))
                    .clicked()
                {
                    self.start(Edit::SetMapping {
                        feature: f.id.clone(),
                        mapping: structure::mapping(f),
                    });
                }
            });
            if !f.mapping_complete() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    l.text(
                        "位址、位寬或配對尚待確認。",
                        "Address, width or bit order needs review.",
                    ),
                );
            }
            self.description(ui, l, &f.id, &f.description);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.strong(l.text("值與選項", "Value / Option"));
                let add = ui
                    .add_enabled(
                        f.width.is_some(),
                        egui::Button::new(l.text("新增選項", "Add option")),
                    )
                    .on_disabled_hover_text(
                        l.text("請先確定位寬。", "Set the feature width first."),
                    );
                if ui.is_enabled()
                    && self
                        .reveal
                        .as_ref()
                        .is_some_and(|(id, c)| id == &f.id && *c == Column::NewOption)
                {
                    self.reveal = None;
                    add.scroll_to_me(None);
                }
                if add.clicked() {
                    self.start(Edit::AddChoice {
                        feature: f.id.clone(),
                        name: String::new(),
                        rule: RuleInput {
                            raw: String::new(),
                            radix: Radix::Binary,
                            confirmed: false,
                        },
                    });
                }
            });
            let (current, clicked) = pick(
                ui,
                ("options", &f.id),
                &f.options,
                &mut self.choice,
                |c| &c.id,
                |c| format!("{}     {}", c.rule.bits, c.name),
            );
            if let Some(id) = clicked {
                self.go(Next::Choice(id));
            }
            choice = current;
            if let Some(c) = choice {
                self.option(ui, l, c, f.width);
            }
        } else {
            ui.label(l.text(
                "新增或選取功能以編輯位址與選項。",
                "Add or select a feature to edit its address and options.",
            ));
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .selectable_label(self.custom, l.text("自訂欄位", "Custom fields"))
                .clicked()
            {
                self.go(Next::Custom(!self.custom));
            }
            if ui.button(l.text("新增欄位", "Add field")).clicked() {
                self.custom = true;
                self.start(Edit::AddField {
                    title: String::new(),
                    level: Level::Feature,
                });
            }
        });
        if self.custom {
            let (selected, clicked) = pick(
                ui,
                "custom",
                &table.fields,
                &mut self.field,
                |f| &f.id,
                |f| {
                    let scope = match f.level {
                        Level::Feature => l.text("功能", "Feature"),
                        Level::Option => l.text("選項", "Option"),
                    };
                    format!("{scope}   {}   ({})", f.title, f.id)
                },
            );
            if let Some(id) = clicked {
                self.go(Next::Field(id));
            }
            if let Some(field) = selected {
                self.extra(ui, l, field, feature, choice);
            }
        }
    }

    fn description(&mut self, ui: &mut Ui, l: Lang, id: &str, description: &str) {
        ui.label(l.text("說明", "Description"));
        let key = ui.make_persistent_id(("description", id));
        self.reveal(ui, id, Column::Description, key);
        self.inline(ui, key, description, true, |value| {
            text(id, Column::Description, Some(value))
        });
    }

    fn option(&mut self, ui: &mut Ui, l: Lang, choice: &Choice, width: Option<u16>) {
        let rule = &choice.rule;
        ui.horizontal_wrapped(|ui| {
            ui.monospace(format!("{}  →  {}", rule.raw, rule.bits));
            if ui.button(l.text("編輯值", "Edit value")).clicked() {
                self.start(Edit::SetRule {
                    choice: choice.id.clone(),
                    rule: existing_rule_input(rule, width),
                });
            }
            if ui.button(l.text("移除選項", "Remove option")).clicked() {
                self.start(Edit::RemoveChoice(choice.id.clone()));
            }
        });
        ui.horizontal(|ui| {
            ui.label(l.text("選項名稱", "Option name"));
            let id = ui.make_persistent_id(("name", &choice.id));
            self.reveal(ui, &choice.id, Column::Name, id);
            self.inline(ui, id, &choice.name, false, |value| {
                text(&choice.id, Column::Name, Some(value))
            });
        });
        self.description(ui, l, &choice.id, &choice.description);
    }

    fn extra(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        field: &Field,
        feature: Option<&Feature>,
        choice: Option<&Choice>,
    ) {
        ui.horizontal(|ui| {
            ui.label(l.text("欄位名稱", "Field title"));
            self.inline(
                ui,
                ui.make_persistent_id(("title", &field.id)),
                &field.title,
                false,
                |title| Edit::RenameField {
                    field: field.id.clone(),
                    title,
                },
            );
        });
        if ui.button(l.text("移除欄位", "Remove field")).clicked() {
            self.start(Edit::RemoveField(field.id.clone()));
        }
        let target = match field.level {
            Level::Feature => feature.map(|f| (&f.id, &f.name, &f.extra)),
            Level::Option => choice.map(|c| (&c.id, &c.name, &c.extra)),
        };
        let Some((id, name, extra)) = target else {
            ui.label(match field.level {
                Level::Feature => l.text("請先選取功能。", "Select a feature first."),
                Level::Option => l.text("請先選取選項。", "Select an option first."),
            });
            return;
        };
        let key = ui.make_persistent_id(("extra", id, &field.id));
        self.reveal(ui, id, Column::Extra(field.id.clone()), key);
        let value = extra.get(&field.id);
        let edit = |value| text(id, Column::Extra(field.id.clone()), value);
        ui.horizontal_wrapped(|ui| {
            ui.strong(name);
            if value.is_none() {
                ui.label(l.text("未填", "Unset"));
                if ui.button(l.text("設為空字串", "Set empty")).clicked() && !self.dirty() {
                    self.drafts
                        .push_back(Draft::new(key, edit(Some(String::new()))));
                }
            } else {
                if value.is_some_and(|s| s.is_empty()) {
                    ui.label(l.text("空字串", "Empty text"));
                }
                if ui.button(l.text("改為未填", "Unset")).clicked() && !self.dirty() {
                    self.drafts.push_back(Draft::new(key, edit(None)));
                }
            }
        });
        self.inline(ui, key, value.map_or("", String::as_str), true, |v| {
            edit(Some(v))
        });
    }
}

// Raw spelling can admit several interpretations. Match the stored rule
// through the existing parser instead of guessing from its spelling.
fn existing_rule_input(rule: &Rule, width: Option<u16>) -> RuleInput {
    let mut input = RuleInput {
        raw: rule.raw.clone(),
        radix: Radix::Auto,
        confirmed: rule.kind == RuleKind::Pattern,
    };
    for radix in [Radix::Binary, Radix::Auto, Radix::Decimal, Radix::Hex] {
        input.radix = radix;
        if input.preview(width).as_ref() == Some(rule) {
            return input;
        }
    }
    // Imported raw text need not be valid manual input. Display the
    // original value until the user actually edits the form.
    input.radix = Radix::Auto;
    input
}

fn text(target: &str, column: Column, value: Option<String>) -> Edit {
    Edit::Text {
        target: target.to_owned(),
        column,
        value,
    }
}

// Only lay out visible rows. Keep the selection by ID across renames and undo.
fn pick<'a, T>(
    ui: &mut Ui,
    salt: impl egui::AsIdSalt,
    items: &'a [T],
    selected: &mut Option<String>,
    id: impl Fn(&T) -> &str,
    label: impl Fn(&T) -> String,
) -> (Option<&'a T>, Option<String>) {
    let Some(last) = items.last() else {
        return (None, None);
    };
    let mut clicked = None;
    let index = selected
        .as_ref()
        .and_then(|key| items.iter().position(|item| key == id(item)))
        .unwrap_or(items.len() - 1);
    let h = ui
        .spacing()
        .interact_size
        .y
        .max(ui.text_style_height(&egui::TextStyle::Button) + 4.);
    let mut list = egui::ScrollArea::vertical()
        .id_salt(salt)
        .max_height(4. * (h + ui.spacing().item_spacing.y))
        .min_scrolled_height(h);
    if selected.is_none() {
        list = list.vertical_scroll_offset((h + ui.spacing().item_spacing.y) * index as f32);
        *selected = Some(id(last).to_owned());
    }
    list.show_rows(ui, h, items.len(), |ui, rows| {
        for i in rows {
            if ui
                .add_sized(
                    [ui.available_width(), h],
                    egui::Button::selectable(i == index, label(&items[i])).truncate(),
                )
                .clicked()
            {
                clicked = Some(id(&items[i]).to_owned());
            }
        }
    });
    (Some(&items[index]), clicked)
}
