use super::*;
use bineditor_tool_option_table::{RuleKind, Space};

pub(super) fn new_space() -> Space {
    Space {
        id: "main".into(),
        unit: "byte".into(),
        valid_bits: 8,
    }
}

pub(super) fn mapping(f: &Feature) -> Mapping {
    Mapping {
        new_space: None,
        width: f.width.unwrap_or_default(),
        parts: f
            .segments
            .iter()
            .map(|s| Part {
                space: s.space.clone(),
                address: s.address.clone().unwrap_or_default(),
                source: format!("{:?}", s.source_bits),
                target: s
                    .target_bits
                    .as_ref()
                    .map(|bits| format!("{bits:?}"))
                    .unwrap_or_default(),
            })
            .collect(),
    }
}

pub(super) struct Group {
    pub(super) edit: Edit,
    pub(super) changed: bool,
    fresh: bool,
    mapping: MappingFields,
}

// Keep partially typed numbers until corrected. Never submit a previous
// numeric value while the visible field contains different, invalid text.
struct MappingFields {
    advanced: bool,
    part: usize,
    width: String,
    bits: String,
    invalid: bool,
}

impl Group {
    pub(super) fn new(edit: Edit) -> Self {
        let width = match &edit {
            Edit::SetMapping { mapping, .. } => Some(mapping.width),
            _ => None,
        };
        Self {
            edit,
            fresh: true,
            mapping: MappingFields {
                advanced: width.is_some(),
                part: 0,
                width: width.unwrap_or_default().to_string(),
                bits: new_space().valid_bits.to_string(),
                invalid: false,
            },
            changed: false,
        }
    }

    pub(super) fn valid(&self) -> bool {
        !self.mapping.invalid
    }

    pub(super) fn removal(&self) -> bool {
        matches!(
            self.edit,
            Edit::RemoveFeature(_) | Edit::RemoveChoice(_) | Edit::RemoveField(_)
        )
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        table: &Table,
        feature: Option<&Feature>,
        input: &mut Input,
    ) {
        if self.removal() {
            removal(ui, l, table, feature, &self.edit);
            return;
        }
        if self.fresh {
            input.restore = Some(ui.make_persistent_id("first"));
            self.fresh = false;
        }
        match &mut self.edit {
            Edit::AddFeature { name, .. } => {
                ui.heading(l.text("新增功能", "Add feature"));
                self.changed |= input.line(ui, "first", l.text("功能名稱", "Feature name"), name);
            }
            Edit::SetMapping { .. } => {
                ui.heading(l.text("編輯位址與位元", "Edit mapping"));
                if feature.is_some_and(|f| !f.mapping_complete()) {
                    ui.label(l.text(
                        "請明確補齊未決的位址、位寬及目的位元。",
                        "Specify any unresolved address, width and destination bits.",
                    ));
                }
            }
            Edit::AddChoice { .. } => {
                ui.heading(l.text("新增選項", "Add option"));
            }
            Edit::SetRule { .. } => {
                ui.heading(l.text("編輯值", "Edit value"));
            }
            Edit::AddField { title, level } => {
                ui.heading(l.text("新增欄位", "Add field"));
                self.changed |= input.line(ui, "first", l.text("欄位名稱", "Field title"), title);
                ui.horizontal_wrapped(|ui| {
                    ui.label(l.text("適用範圍", "Applies to"));
                    self.changed |=
                        segment_value(ui, level, Level::Feature, l.text("功能", "Feature"))
                            .changed();
                    self.changed |=
                        segment_value(ui, level, Level::Option, l.text("選項", "Option")).changed();
                });
            }
            _ => unreachable!(),
        }
        let editing = matches!(self.edit, Edit::SetMapping { .. });
        match &mut self.edit {
            Edit::AddFeature { mapping, .. } | Edit::SetMapping { mapping, .. } => {
                self.changed |= input.location(ui, l, table, mapping, &mut self.mapping, editing);
            }
            Edit::AddChoice { rule, name, .. } => {
                self.changed |= input.rule(ui, l, feature, rule, Some(name), None)
            }
            Edit::SetRule { choice, rule } => {
                let stored = if self.changed {
                    None
                } else {
                    feature
                        .and_then(|f| f.options.iter().find(|c| c.id == *choice))
                        .map(|c| &c.rule)
                };
                self.changed |= input.rule(ui, l, feature, rule, None, stored);
            }
            _ => {}
        }
    }
}

impl Input {
    fn line(&mut self, ui: &mut Ui, key: &'static str, label: &str, value: &mut String) -> bool {
        ui.label(label);
        if let Some(new) = self.text(ui, ui.make_persistent_id(key), value, false) {
            *value = new;
            return true;
        }
        false
    }

    fn rule(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        feature: Option<&Feature>,
        rule: &mut RuleInput,
        name: Option<&mut String>,
        stored: Option<&Rule>,
    ) -> bool {
        if let Some(f) = feature {
            ui.label(tr!(
                l,
                "{} · 位寬 {} bit",
                "{} · Width {} bit",
                f.name,
                f.width.unwrap_or_default()
            ));
        }
        let mut changed = self.line(ui, "first", l.text("值", "Value"), &mut rule.raw);
        let name_changed = name
            .is_some_and(|name| self.line(ui, "option", l.text("選項名稱", "Option name"), name));
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text("進位", "Radix"));
            for (radix, name) in [
                (Radix::Binary, "BIN"),
                (Radix::Decimal, "DEC"),
                (Radix::Hex, "HEX"),
                (Radix::Auto, l.text("自動", "Auto")),
            ] {
                changed |= segment_value(ui, &mut rule.radix, radix, name).changed();
            }
        });
        // A wildcard approval applies only to this spelling and radix.
        if changed {
            rule.confirmed = false;
        }

        if rule.radix == Radix::Binary {
            ui.label(l.text(
                "請輸入完整位寬。x 可代表 0 或 1。",
                "Enter the full bit width. An x matches either 0 or 1.",
            ));
        } else if rule.radix == Radix::Auto {
            ui.label(l.text(
                "有歧義時請指定進位。",
                "Select a radix for ambiguous values.",
            ));
        }
        let preview = if !changed {
            stored
                .cloned()
                .or_else(|| rule.preview(feature.and_then(|f| f.width)))
        } else {
            rule.preview(feature.and_then(|f| f.width))
        };
        if let Some(value) = preview {
            ui.monospace(value.bits);
            if value.kind == RuleKind::Pattern {
                changed |= ui
                    .add(check_box(
                        &mut rule.confirmed,
                        l.text("確認使用萬用位元模式", "Confirm wildcard pattern"),
                    ))
                    .changed();
            }
        }
        changed || name_changed
    }

    fn location(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        table: &Table,
        mapping: &mut Mapping,
        fields: &mut MappingFields,
        editing: bool,
    ) -> bool {
        let index = &mut fields.part;
        fields.invalid = false;
        let mut changed = false;
        if mapping.parts.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!(
                    l,
                    "來源段 {} / {}",
                    "Segment {} / {}",
                    *index + 1,
                    mapping.parts.len()
                ));
                if ui
                    .add_enabled(*index > 0, egui::Button::new(l.text("上一段", "Previous")))
                    .clicked()
                {
                    *index -= 1;
                }
                if ui
                    .add_enabled(
                        *index + 1 < mapping.parts.len(),
                        egui::Button::new(l.text("下一段", "Next")),
                    )
                    .clicked()
                {
                    *index += 1;
                }
                if ui.button(l.text("移除此段", "Remove segment")).clicked() {
                    mapping.parts.remove(*index);
                    *index = (*index).min(mapping.parts.len() - 1);
                    changed = true;
                }
            });
        }
        let single = mapping.parts.len() == 1;
        let part = &mut mapping.parts[*index];
        if editing && self.restore == Some(ui.make_persistent_id("first")) {
            self.restore = Some(ui.make_persistent_id(*index).with("address"));
        }
        ui.push_id(*index, |ui| {
            changed |= self.line(
                ui,
                "address",
                l.text("位址 (HEX)", "Address (HEX)"),
                &mut part.address,
            );
            changed |= self.line(
                ui,
                "source",
                l.text("來源位元", "Source bits"),
                &mut part.source,
            );
            ui.label(l.text(
                "位元 0 為最低位。例如 0 或 [3:2]。",
                "Bit 0 is the least significant. Use 0 or [3:2].",
            ));
            if fields.advanced {
                changed |= self.line(
                    ui,
                    "target",
                    l.text("目的位元", "Destination bits"),
                    &mut part.target,
                );
                ui.label(l.text(
                    "多段或列表須逐位配對，例如 [3,2] → [1,0]。",
                    "For lists or multiple segments, pair each bit, e.g. [3,2] → [1,0].",
                ));
            }
        });
        let space = mapping
            .new_space
            .as_ref()
            .or_else(|| table.spaces.iter().find(|s| s.id == part.space));
        if let Some(s) = space {
            ui.label(tr!(
                l,
                "空間 {} · 每址 {} bit",
                "Space {} · {} bits per address",
                s.id,
                s.valid_bits
            ));
        }
        if !fields.advanced {
            fields.advanced = ui.button(l.text("進階設定", "Advanced")).clicked();
            return changed;
        }
        changed |= self.line(
            ui,
            "width",
            l.text("功能位寬", "Feature width"),
            &mut fields.width,
        );
        ui.label(if !editing && single {
            l.text("0 為自動判定", "0 for automatic width")
        } else {
            l.text("請指定總位寬", "Set the total width")
        });
        if let Ok(width) = fields.width.trim().parse::<u16>() {
            mapping.width = width;
        } else {
            fields.invalid = true;
            ui.colored_label(
                ui.visuals().error_fg_color,
                l.text(
                    "請輸入 0 到 65535 之間的整數。",
                    "Enter a whole number from 0 to 65535.",
                ),
            );
        }
        if !table.spaces.is_empty() {
            if mapping.parts.len() == 1 {
                let mut add = mapping.new_space.is_some();
                if ui
                    .add(check_box(
                        &mut add,
                        l.text("建立新空間", "Create a new space"),
                    ))
                    .changed()
                {
                    mapping.new_space = add.then(new_space);
                    if let Some(space) = &mapping.new_space {
                        fields.bits = space.valid_bits.to_string();
                    }
                    mapping.parts[0].space = mapping
                        .new_space
                        .as_ref()
                        .unwrap_or(&table.spaces[0])
                        .id
                        .clone();
                    changed = true;
                }
            }
            if mapping.new_space.is_none() {
                let part = &mut mapping.parts[*index];
                ui.label(l.text("位址空間", "Address space"));
                egui::ComboBox::from_id_salt("space")
                    .selected_text(&part.space)
                    .truncate()
                    .show_ui(ui, |ui| {
                        egui::ScrollArea::vertical().max_height(150.).show_rows(
                            ui,
                            ui.spacing().interact_size.y,
                            table.spaces.len(),
                            |ui, rows| {
                                for i in rows {
                                    let s = &table.spaces[i];
                                    changed |= ui
                                        .selectable_value(&mut part.space, s.id.clone(), &s.id)
                                        .changed();
                                }
                            },
                        );
                    });
            }
        }
        if let Some(space) = &mut mapping.new_space {
            changed |= self.line(
                ui,
                "space-id",
                l.text("空間識別碼", "Space ID"),
                &mut space.id,
            );
            changed |= self.line(
                ui,
                "unit",
                l.text("位址單位", "Address unit"),
                &mut space.unit,
            );
            changed |= self.line(
                ui,
                "bits",
                l.text("每址有效位數", "Valid bits per address"),
                &mut fields.bits,
            );
            match fields.bits.trim().parse::<u8>() {
                Ok(n @ 1..=32) => space.valid_bits = n,
                _ => {
                    fields.invalid = true;
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        l.text(
                            "請輸入 1 到 32 之間的整數。",
                            "Enter a whole number from 1 to 32.",
                        ),
                    );
                }
            }
            if space.id.len() > 128 {
                fields.invalid = true;
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    l.text(
                        "空間識別碼上限為 128 Bytes。",
                        "Space ID must fit in 128 bytes.",
                    ),
                );
            } else {
                for part in &mut mapping.parts {
                    if part.space != space.id {
                        part.space.clone_from(&space.id);
                    }
                }
            }
        }
        if ui.button(l.text("新增來源段", "Add segment")).clicked() {
            let space = mapping.parts[*index].space.clone();
            *index = mapping.parts.len();
            mapping.parts.push(Part {
                space,
                address: String::new(),
                source: String::new(),
                target: String::new(),
            });
            changed = true;
        }
        changed
    }
}

fn removal(ui: &mut Ui, l: Lang, table: &Table, feature: Option<&Feature>, edit: &Edit) {
    match edit {
        Edit::RemoveField(id) => {
            ui.heading(l.text("移除欄位？", "Remove field?"));
            if let Some(f) = table.fields.iter().find(|f| f.id == *id) {
                ui.strong(&f.title);
            }
            ui.label(l.text("將一併移除所有使用此欄位的值。來源批次仍使用的欄位無法移除。", "All values in this field will be removed. A field used by a source batch cannot be removed."));
            return;
        }
        Edit::RemoveFeature(id) => {
            ui.heading(l.text("移除功能？", "Remove feature?"));
            if let Some(f) = table.features.iter().find(|f| f.id == *id) {
                ui.strong(&f.name);
                ui.label(tr!(
                    l,
                    "一併移除的選項數量為 {}。",
                    "Options removed with this feature · {}",
                    f.options.len()
                ));
            }
        }
        Edit::RemoveChoice(id) => {
            ui.heading(l.text("移除選項？", "Remove option?"));
            if let Some(c) = feature.and_then(|f| f.options.iter().find(|o| o.id == *id)) {
                ui.strong(&c.name);
            }
        }
        _ => unreachable!(),
    }
    ui.label(l.text("將一併移除相關的校對項目、基準及不再使用的證據。已有來源基準的項目會留下移除紀錄。", "Associated reviews, baselines and unused evidence will be removed. Items with source baselines leave a removal record."));
}
