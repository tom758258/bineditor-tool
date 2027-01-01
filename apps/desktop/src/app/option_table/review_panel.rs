//! Review and manual trial inputs are view state; only explicit decisions
//! use the same editable Table history and worker as ordinary field edits.
use super::super::check_box;
use super::{Intent, forms};
use crate::i18n::Lang;
use bineditor_tool_option_table::{self as opt, lookup, review, *};
use eframe::egui::{self, Id, Ui};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct View<'a> {
    pub table: &'a Table,
    pub feature: Option<&'a str>,
    pub choice: Option<&'a str>,
    pub ready: bool,
    pub view_ready: bool,
}

#[derive(Default)]
pub(super) struct Panel {
    open: bool,
    evidence_open: bool,
    trial_open: bool,
    summary: review::Summary,
    rows: Vec<Issue>,
    filter_status: usize,
    filter_kind: usize,
    filter_level: usize,
    current_only: bool,
    selected: Option<String>,
    checked: BTreeSet<String>,
    confirmation: Option<Vec<review::Resolution>>,
    source_fields: Vec<review::SourceField>,
    source_choices: Vec<Option<String>>,
    saved_sources: BTreeMap<String, Vec<review::SourceLink>>,
    trial: Trial,
}
struct Issue {
    index: usize,
    feature: Option<String>,
    kind: usize,
    limited: bool,
    pending: bool,
}

#[derive(Default)]
struct Trial {
    feature: Option<String>,
    by_address: bool,
    feature_value: String,
    radix: usize,
    address_radix: usize,
    address_values: BTreeMap<lookup::Address, String>,
    addresses: Vec<lookup::AddressInput>,
    address_index: usize,
    width: Option<u16>,
    snapshot_changed: bool,
    text_ids: Vec<Id>,
    result: Option<opt::Result<lookup::Match>>,
}
impl Panel {
    pub(super) fn refresh(&mut self, table: &Table) {
        self.summary = review::summary(table);
        let owners: std::collections::HashMap<_, _> = table
            .features
            .iter()
            .flat_map(|f| {
                std::iter::once((f.id.as_str(), f))
                    .chain(f.options.iter().map(move |c| (c.id.as_str(), f)))
            })
            .collect();
        self.rows = table
            .reviews
            .iter()
            .enumerate()
            .map(|(index, r)| {
                let f = r.target.as_deref().and_then(|id| owners.get(id).copied());
                Issue {
                    index,
                    feature: f.map(|f| f.id.clone()),
                    kind: kind(&r.column),
                    limited: r.status == Status::Pending
                        && (matches!(r.column, Column::Mapping | Column::Rule)
                            || f.is_some_and(|f| f.width.is_none())),
                    pending: r.status == Status::Pending,
                }
            })
            .collect();
        self.rows
            .sort_by_key(|r| (!r.limited, !r.pending, r.kind, r.index));
        self.checked.clear();
        self.confirmation = None;
        self.selected = None;
        self.source_fields.clear();
        self.source_choices.clear();
        self.saved_sources.clear();
        self.trial.snapshot_changed = true;
        self.trial.result = None;
    }

    pub(super) fn focus_details(&mut self) {
        // Navigation explicitly returns to the field editor. Leave the
        // review selection and values intact, but give the form its space.
        self.open = false;
        self.trial_open = false;
        self.evidence_open = false;
        self.trial.text_ids.clear();
    }
    pub(super) fn refresh_trial(&mut self) {
        self.trial.snapshot_changed = true;
        self.trial.result = None;
    }
    pub(super) fn owns_text(&self, id: Id) -> bool {
        self.trial_open && self.trial.text_ids.contains(&id)
    }
    pub(super) fn focused_text(&self, ctx: &egui::Context) -> Option<Id> {
        ctx.memory(|m| m.focused()).filter(|&id| self.owns_text(id))
    }
    pub(super) fn text_focus(&self, ctx: &egui::Context) -> bool {
        self.focused_text(ctx).is_some()
    }
    pub(super) fn current_or_previous_text_focus(&self, ctx: &egui::Context) -> Option<Id> {
        self.focused_text(ctx).or_else(|| {
            if ctx.memory(|m| m.focused().is_none()) {
                self.previous_text_focus(ctx)
            } else {
                None
            }
        })
    }
    pub(super) fn previous_text_focus(&self, ctx: &egui::Context) -> Option<Id> {
        self.trial
            .text_ids
            .iter()
            .copied()
            .find(|&id| ctx.memory(|m| m.had_focus_last_frame(id)))
    }
    pub(super) fn explicit_text_choice(&self, ctx: &egui::Context) -> bool {
        self.trial_open && (ctx.input(|i| i.key_pressed(egui::Key::Tab)) && self.text_focus(ctx)
            || self.trial.text_ids.iter().any(|&id| {
                let Some(rect) = ctx.read_response(id).map(|r| r.rect) else { return false };
                ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed:true, .. } if rect.contains(*pos))))
            }))
    }
    pub(super) fn escape(&mut self, ctx: &egui::Context) -> bool {
        if self.current_or_previous_text_focus(ctx).is_some() {
            for &id in &self.trial.text_ids {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            true
        } else {
            self.confirmation.take().is_some()
        }
    }

    fn select(&mut self, table: &Table, r: &Review) {
        self.selected = Some(r.id.clone());
        self.source_fields = review::source_fields(table, r);
        self.source_choices = self
            .source_fields
            .iter()
            .map(|f| {
                self.saved_sources
                    .get(&r.id)
                    .and_then(|links| {
                        links
                            .iter()
                            .find(|link| link.target == f.target && link.column == f.column)
                    })
                    .map_or_else(|| f.inferred.clone(), |link| link.evidence.clone())
            })
            .collect();
    }
    fn current_sources(&self) -> Vec<review::SourceLink> {
        self.source_fields
            .iter()
            .zip(&self.source_choices)
            .map(|(field, selected)| review::SourceLink {
                target: field.target.clone(),
                column: field.column.clone(),
                evidence: selected.clone(),
            })
            .collect()
    }

    fn decision(&self, table: &Table, r: &Review, outcome: review::Outcome) -> review::Resolution {
        let sources = if outcome == review::Outcome::KeepSource {
            vec![]
        } else if let Some(links) = self.saved_sources.get(&r.id) {
            links.clone()
        } else {
            review::source_fields(table, r)
                .into_iter()
                .map(|field| review::SourceLink {
                    target: field.target,
                    column: field.column,
                    evidence: field.inferred,
                })
                .collect()
        };
        review::Resolution {
            id: r.id.clone(),
            outcome,
            sources,
        }
    }

    fn batch_decisions(&self, table: &Table) -> Vec<review::Resolution> {
        self.checked
            .iter()
            .filter_map(|id| table.reviews.iter().find(|r| &r.id == id))
            .map(|r| self.decision(table, r, review::Outcome::Adopt))
            .collect()
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        view: View<'_>,
        intent: &mut Option<Intent>,
    ) -> bool {
        let View {
            table,
            feature,
            choice,
            ready,
            view_ready,
        } = view;
        let view_before = (self.open, self.trial_open, self.evidence_open);
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(
                &mut self.open,
                tr!(
                    l,
                    "校對問題 ({})",
                    "Review issues ({})",
                    self.summary.pending
                ),
            );
            ui.toggle_value(&mut self.trial_open, l.text("手動試查", "Manual lookup"));
            ui.toggle_value(
                &mut self.evidence_open,
                l.text("來源證據", "Source evidence"),
            );
        });
        if self.open {
            self.issues(ui, l, table, feature, ready, intent);
        }
        let f = table
            .features
            .iter()
            .find(|f| Some(f.id.as_str()) == feature);
        if self.evidence_open {
            egui::ScrollArea::vertical()
                .id_salt("feature-evidence")
                .max_height(155.)
                .show(ui, |ui| {
                    if let Some(f) = f {
                        ui.strong(&f.name);
                        evidence(ui, l, table, &f.evidence);
                        if let Some(c) = f.options.iter().find(|c| Some(c.id.as_str()) == choice) {
                            ui.strong(&c.name);
                            evidence(ui, l, table, &c.evidence);
                        }
                    } else {
                        ui.label(l.text("請先選擇功能。", "Select a feature first."));
                    }
                });
        }
        if self.trial_open {
            self.trial.show(ui, l, table, f, view_ready);
        } else {
            self.trial.text_ids.clear();
        }
        if self.open || self.trial_open || self.evidence_open {
            ui.separator();
        }
        view_before != (self.open, self.trial_open, self.evidence_open)
    }

    fn issues(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        table: &Table,
        feature: Option<&str>,
        ready: bool,
        intent: &mut Option<Intent>,
    ) {
        ui.label(tr!(
            l,
            "受影響功能 {} · 待確認 {} · 局部停用 {}",
            "Affected features {} · Pending {} · Limited {}",
            self.summary.affected,
            self.summary.pending,
            self.summary.limited
        ));
        ui.horizontal_wrapped(|ui| {
            filter(
                ui,
                "issue-status",
                &mut self.filter_status,
                &[
                    l.text("待確認", "Pending"),
                    l.text("僅保留原文", "Source only"),
                    l.text("所有狀態", "All statuses"),
                ],
            );
            filter(
                ui,
                "issue-kind",
                &mut self.filter_kind,
                &[
                    l.text("所有類別", "All categories"),
                    l.text("位址與位元", "Mapping"),
                    l.text("選項與規則", "Options / rules"),
                    l.text("名稱與文字", "Names / text"),
                ],
            );
            filter(
                ui,
                "issue-level",
                &mut self.filter_level,
                &[
                    l.text("所有等級", "All levels"),
                    l.text("局部停用", "Limited"),
                    l.text("僅待確認", "Review only"),
                ],
            );
            ui.checkbox(
                &mut self.current_only,
                l.text("目前功能", "Current feature"),
            );
        });
        let visible: Vec<_> = self
            .rows
            .iter()
            .filter(|r| {
                (self.filter_status == 2 || r.pending == (self.filter_status == 0))
                    && (self.filter_kind == 0 || self.filter_kind == r.kind)
                    && (self.filter_level == 0 || r.limited == (self.filter_level == 1))
                    && (!self.current_only || r.feature.as_deref() == feature)
            })
            .collect();
        if visible.is_empty() {
            ui.label(l.text("沒有符合的項目。", "No matching issues."));
        }
        if self
            .selected
            .as_ref()
            .is_some_and(|id| !visible.iter().any(|row| &table.reviews[row.index].id == id))
        {
            self.selected = None;
            self.source_fields.clear();
            self.source_choices.clear();
        }
        let mut clicked = None;
        let h = ui.spacing().interact_size.y;
        egui::ScrollArea::vertical()
            .id_salt("issue-list")
            .max_height(130.)
            .show_rows(ui, h, visible.len(), |ui, range| {
                for n in range {
                    let row = visible[n];
                    let r = &table.reviews[row.index];
                    ui.push_id(&r.id, |ui| {
                        ui.horizontal(|ui| {
                            if review::batchable(table, r) {
                                let mut check = self.checked.contains(&r.id);
                                if ui.add(check_box(&mut check, "")).changed() {
                                    if check {
                                        self.checked.insert(r.id.clone());
                                    } else {
                                        self.checked.remove(&r.id);
                                    }
                                    self.confirmation = None;
                                }
                            }
                            let name = review::feature_for(table, r).map_or_else(
                                || r.id.clone(),
                                |f| {
                                    f.options
                                        .iter()
                                        .find(|c| r.target.as_ref() == Some(&c.id))
                                        .map_or_else(
                                            || f.name.clone(),
                                            |c| format!("{} · {}", f.name, c.name),
                                        )
                                },
                            );
                            let label = format!(
                                "{} · {} · {}",
                                name,
                                column(l, table, &r.column),
                                reason(l, &r.reason)
                            );
                            if ui
                                .add(
                                    egui::Button::selectable(
                                        self.selected.as_ref() == Some(&r.id),
                                        label,
                                    )
                                    .truncate(),
                                )
                                .clicked()
                            {
                                clicked = Some(row.index);
                            }
                        });
                    });
                }
            });
        if let Some(index) = clicked {
            self.select(table, &table.reviews[index]);
        }
        let mut review_batch = false;
        let mut confirm_batch = false;
        if !self.checked.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!(
                    l,
                    "已選 {} 筆候選",
                    "Selected {} proposals",
                    self.checked.len()
                ));
                if ui.button(l.text("清除勾選", "Clear selection")).clicked() {
                    self.checked.clear();
                    self.confirmation = None;
                }
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new(l.text("核對批次採用…", "Review batch adoption…")),
                    )
                    .clicked()
                {
                    review_batch = true;
                }
            });
        }
        if let Some(actions) = &self.confirmation {
            ui.strong(tr!(l, "適用 {} 筆；未選及其他項目不變。若衝突整批拒絕。", "Apply {} selected proposals; all other items remain. Conflicts reject the entire batch.", actions.len()));
            egui::ScrollArea::vertical()
                .id_salt("batch-confirmation")
                .max_height(80.)
                .show(ui, |ui| {
                    for action in actions {
                        if let Some(r) = table.reviews.iter().find(|r| r.id == action.id) {
                            ui.label(format!("{} · {}", r.id, reason(l, &r.reason)));
                            for link in &action.sources {
                                let source = link
                                    .evidence
                                    .as_ref()
                                    .and_then(|id| table.evidence.iter().find(|e| &e.id == id));
                                let label = source.map_or_else(
                                    || l.text("無基準", "No baseline").to_owned(),
                                    |e| {
                                        let sheet = table
                                            .batches
                                            .iter()
                                            .find(|b| b.id == e.batch)
                                            .map_or("?", |b| b.sheet.as_str());
                                        format!(
                                            "{sheet} · {}: {}",
                                            e.cell,
                                            source_value(l, &e.stored)
                                        )
                                    },
                                );
                                ui.label(format!(
                                    "{} · {}: {label}",
                                    link.target,
                                    column(l, table, &link.column)
                                ));
                            }
                        }
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        ready,
                        egui::Button::new(l.text("確認整批採用", "Confirm batch adoption")),
                    )
                    .clicked()
                {
                    confirm_batch = true;
                }
            });
            if ui.button(l.text("取消批次", "Cancel batch")).clicked() {
                self.confirmation = None;
            }
        }
        self.issue_details(ui, l, table, ready, intent);
        // A source edit in the detail controls may have invalidated the snapshot.
        // Dispatch only after all controls have processed this frame.
        if confirm_batch
            && intent.is_none()
            && let Some(actions) = &self.confirmation
            && *actions == self.batch_decisions(table)
        {
            *intent = Some(Intent::Resolve(actions.clone()));
        }
        if review_batch && intent.is_none() && !self.checked.is_empty() {
            self.confirmation = Some(self.batch_decisions(table));
        }
    }

    fn issue_details(
        &mut self,
        ui: &mut Ui,
        l: Lang,
        table: &Table,
        ready: bool,
        intent: &mut Option<Intent>,
    ) {
        let Some(r) = table
            .reviews
            .iter()
            .find(|r| Some(&r.id) == self.selected.as_ref())
        else {
            return;
        };
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            let f = review::feature_for(table, r);
            if let Some(f) = f {
                ui.strong(&f.name);
            }
            ui.label(column(l, table, &r.column));
            ui.label(if r.status == Status::Pending {
                l.text("待確認", "Pending")
            } else {
                l.text("僅保留原文", "Source only")
            });
            ui.label(reason(l, &r.reason));
        });
        let previous_sources = self.current_sources();
        egui::ScrollArea::vertical().id_salt(("issue-evidence", &r.id)).max_height(145.).show(ui, |ui| {
            current(ui, l, table, r);
            if let Some(c) = &r.candidate { ui.label(l.text("提案", "Proposal")); ui.label(candidate(l, c)); }
            evidence(ui, l, table, &r.evidence);
            if matches!(r.candidate, Some(Candidate::Option(_) | Candidate::Feature(_))) && self.source_fields.is_empty() {
                ui.label(l.text("未能核對原始結構鍵，採用會保留證據但不建立來源基準。", "Original source key is unverified. Adoption retains evidence without creating a baseline."));
            }
            if !self.source_fields.is_empty() {
                ui.label(l.text("來源歸屬：只確認可追溯的欄位，可保留無基準。", "Source ownership: confirm only traceable fields; unresolved baselines may remain absent."));
                for (i, (field, selected)) in self.source_fields.iter().zip(&mut self.source_choices).enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{} · {}", column(l, table, &field.column), field.value));
                        if let Some(id) = &field.inferred {
                            let cell = table.evidence.iter().find(|e| &e.id == id).map_or(id.as_str(), |e| e.cell.as_str());
                            ui.label(tr!(l, "已核對來源 {}", "Verified source {}", cell));
                            return;
                        }
                        egui::ComboBox::from_id_salt(("source-choice", i))
                            .selected_text(selected.as_ref().and_then(|id| table.evidence.iter().find(|e| &e.id == id)).map_or(l.text("無基準", "No baseline"), |e| e.cell.as_str()))
                            .show_ui(ui, |ui| {
                                // Inferred uniquely identified fields remain source-owned.
                                ui.selectable_value(selected, None, l.text("無基準", "No baseline"));
                                for id in &field.evidence {
                                    if let Some(e) = table.evidence.iter().find(|e| &e.id == id) {
                                        ui.selectable_value(selected, Some(id.clone()), format!("{}: {}", e.cell, source_value(l, &e.stored)));
                                    }
                                }
                            });
                    });
                }
            }
        });
        let sources = self.current_sources();
        if sources != previous_sources {
            self.saved_sources.insert(r.id.clone(), sources);
            self.confirmation = None;
        }
        ui.horizontal_wrapped(|ui| {
            // An ambiguous source is shown, never automatically interpreted.
            // The chosen base only prefills the existing mapping editor.
            if r.column == Column::Mapping
                && r.status == Status::Pending
                && review::feature_for(table, r)
                    .is_some_and(|f| f.segments.len() == 1 && f.segments[0].address.is_none())
            {
                for id in &r.evidence {
                    if let Some(e) = table.evidence.iter().find(|e| &e.id == id) {
                        let stored = match &e.stored {
                            SourceValue::Number(s) | SourceValue::Text(s) => Some(s.as_str()),
                            _ => None,
                        };
                        for (raw, radix, label) in [
                            (
                                Some(e.display.as_str()),
                                Radix::Hex,
                                l.text("顯示 HEX", "display HEX"),
                            ),
                            (stored, Radix::Decimal, l.text("儲存 DEC", "stored DEC")),
                        ] {
                            if let Some(address) =
                                raw.and_then(|raw| opt::edit::address_preview(raw, radix))
                                && ui
                                    .add_enabled(
                                        ready,
                                        egui::Button::new(tr!(
                                            l,
                                            "使用 {} {} → {}",
                                            "Use {} {} → {}",
                                            e.cell,
                                            label,
                                            address
                                        )),
                                    )
                                    .clicked()
                            {
                                *intent = Some(Intent::ReviewNavigate(r.id.clone(), Some(address)));
                            }
                        }
                    }
                }
            }
        });
        if !ready {
            ui.label(l.text(
                "請先修正或撤銷尚未套用的欄位。",
                "Correct or revert the unfinished field before deciding.",
            ));
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    ready && r.target.is_some(),
                    egui::Button::new(l.text("前往欄位", "Go to field")),
                )
                .clicked()
            {
                *intent = Some(Intent::ReviewNavigate(r.id.clone(), None));
            }
            if r.status == Status::Pending {
                if review::can_adopt(r)
                    && ui
                        .add_enabled(
                            ready,
                            egui::Button::new(l.text("採用提案", "Adopt proposal")),
                        )
                        .clicked()
                {
                    *intent = Some(Intent::Resolve(vec![self.decision(
                        table,
                        r,
                        review::Outcome::Adopt,
                    )]));
                }
                if review::can_confirm(table, r)
                    && ui
                        .add_enabled(
                            ready,
                            egui::Button::new(l.text("確認目前修正", "Confirm current correction")),
                        )
                        .clicked()
                {
                    *intent = Some(Intent::Resolve(vec![self.decision(
                        table,
                        r,
                        review::Outcome::ConfirmCurrent,
                    )]));
                }
                if ui
                    .add_enabled(
                        ready && review::can_keep_source(r),
                        egui::Button::new(l.text("僅保留原文", "Keep source only")),
                    )
                    .clicked()
                {
                    *intent = Some(Intent::Resolve(vec![self.decision(
                        table,
                        r,
                        review::Outcome::KeepSource,
                    )]));
                }
                if ui.button(l.text("稍後決定", "Decide later")).clicked() {
                    self.selected = None;
                    self.source_fields.clear();
                    self.source_choices.clear();
                }
            }
        });
    }
}

fn filter(ui: &mut Ui, id: &str, selection: &mut usize, options: &[&str]) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(options[*selection])
        .show_ui(ui, |ui| {
            for (i, label) in options.iter().enumerate() {
                ui.selectable_value(selection, i, *label);
            }
        });
}

fn kind(c: &Column) -> usize {
    match c {
        Column::Mapping | Column::NewFeature => 1,
        Column::Rule | Column::NewOption => 2,
        _ => 3,
    }
}
fn column(l: Lang, table: &Table, c: &Column) -> String {
    match c {
        Column::Extra(id) => table
            .fields
            .iter()
            .find(|f| &f.id == id)
            .map_or(id.as_str(), |f| f.title.as_str()),
        Column::Mapping => l.text("位址與位元", "Mapping"),
        Column::Name => l.text("名稱", "Name"),
        Column::Description => l.text("說明", "Description"),
        Column::Rule => l.text("規則", "Rule"),
        Column::NewFeature => l.text("候選功能", "Proposed feature"),
        Column::NewOption => l.text("候選選項", "Proposed option"),
    }
    .to_owned()
}
fn reason(l: Lang, r: &str) -> &str {
    match r {
        "covered" | "covered_cells" | "covered-field" | "covered-mapping" => {
            l.text("合併覆蓋格待確認", "Covered cells need review")
        }
        "strike" => l.text("刪除線修訂", "Struck-out revision"),
        "width" => l.text("位寬未確認", "Width not confirmed"),
        "address" => l.text("位址未確認", "Address not confirmed"),
        "bit-order" => l.text("位元配對未確認", "Bit order not confirmed"),
        "pattern" => l.text("萬用位元模式", "Wildcard pattern"),
        "rule" => l.text("數值規則疑義", "Uncertain value rule"),
        "unpaired" | "slash" | "data-pair" | "data-line" => {
            l.text("選項配對待確認", "Option pairing needs review")
        }
        "formula" | "formula-cache" | "missing-cache" | "error" | "cell-error" => {
            l.text("儲存值／公式疑義", "Stored value / formula needs review")
        }
        "display" => l.text("顯示值疑義", "Displayed value needs review"),
        "mapping-conflict" => l.text("位址配對衝突", "Mapping conflict"),
        "ownership" => l.text("來源歸屬待確認", "Source ownership needs review"),
        "segment-option" => l.text("跨段選項待確認", "Segment option needs review"),
        _ => r,
    }
}
fn source_value(l: Lang, v: &SourceValue) -> String {
    match v {
        SourceValue::Text(s) => format!("{}: {:?}", l.text("文字", "Text"), s),
        SourceValue::Number(s) => format!("{}: {s}", l.text("數字", "Number")),
        SourceValue::Boolean(v) => format!("{}: {v}", l.text("布林", "Boolean")),
        SourceValue::Missing => l.text("缺值", "Missing").into(),
        SourceValue::Error(s) => format!("{}: {s}", l.text("錯誤", "Error")),
    }
}

fn evidence(ui: &mut Ui, l: Lang, table: &Table, ids: &[String]) {
    if ids.is_empty() {
        ui.label(l.text(
            "手動欄位：無來源證據。",
            "Manual field: no source evidence.",
        ));
    }
    for id in ids {
        if let Some(e) = table.evidence.iter().find(|e| &e.id == id) {
            let batch = table.batches.iter().find(|b| b.id == e.batch);
            ui.label(format!(
                "{} · {}",
                batch.map_or("?", |b| b.sheet.as_str()),
                e.cell
            ));
            if let Some(b) = batch {
                let region = table
                    .regions
                    .iter()
                    .find(|r| r.id == b.region)
                    .map_or(b.region.as_str(), |r| r.label.as_str());
                ui.label(tr!(
                    l,
                    "來源區 {} · 範圍 {}",
                    "Source region {} · Range {}",
                    region,
                    b.range
                ));
            }
            if let Some(merge) = &e.merge {
                ui.label(tr!(l, "合併範圍 {}", "Merged range {}", merge));
            }
            ui.label(tr!(l, "顯示文字：{}", "Displayed text: {}", e.display));
            ui.label(source_value(l, &e.stored));
            let cache = match e.cache {
                Cache::Literal => l.text("原始值", "Literal"),
                Cache::Cached => l.text("公式快取", "Cached formula"),
                Cache::Missing => l.text("缺快取", "Missing cache"),
                Cache::Error => l.text("錯誤快取", "Error cache"),
            };
            ui.label(cache);
            if !e.runs.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    for run in &e.runs {
                        let mut text = egui::RichText::new(&run.text);
                        if run.strike {
                            text = text.strikethrough();
                        }
                        ui.label(text);
                    }
                });
            }
            if let Some(fill) = &e.fill {
                ui.label(tr!(l, "底色：{}", "Fill: {}", fill));
            }
            if let Some(font) = &e.font {
                ui.label(tr!(l, "字色：{}", "Font: {}", font));
            }
        }
    }
}
fn mapping_text(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|s| {
            format!(
                "{} {} {:?} → {}",
                s.space,
                s.address.as_deref().unwrap_or("?"),
                s.source_bits,
                s.target_bits
                    .as_ref()
                    .map_or_else(|| "?".into(), |bits| format!("{bits:?}"))
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn candidate(l: Lang, c: &Candidate) -> String {
    match c {
        Candidate::Option(o) => format!("{} → {} · {}", o.rule.bits, o.name, o.description),
        Candidate::Feature(f) => tr!(
            l,
            "{} · {} · {} 個選項",
            "{} · {} · {} options",
            f.name,
            mapping_text(&f.segments),
            f.options.len()
        ),
        Candidate::Rule(r) => format!("{} → {}", r.raw, r.bits),
        Candidate::Mapping(s) => mapping_text(s),
        Candidate::Value(v) => source_value(l, v),
    }
}
fn current(ui: &mut Ui, l: Lang, table: &Table, r: &Review) {
    let Some(f) = review::feature_for(table, r) else {
        return;
    };
    let c = f.options.iter().find(|c| r.target.as_ref() == Some(&c.id));
    let current = match &r.column {
        Column::Name => c.map_or_else(|| f.name.clone(), |c| c.name.clone()),
        Column::Description => c.map_or_else(|| f.description.clone(), |c| c.description.clone()),
        Column::Extra(id) => c
            .map_or(&f.extra, |c| &c.extra)
            .get(id)
            .cloned()
            .unwrap_or_else(|| l.text("未填", "Unset").into()),
        Column::Rule => c.map_or(String::new(), |c| c.rule.bits.clone()),
        Column::Mapping => mapping_text(&f.segments),
        _ => l.text("尚未採用", "Not adopted").into(),
    };
    ui.label(tr!(l, "目前：{}", "Current: {}", current));
}

impl Trial {
    fn show(&mut self, ui: &mut Ui, l: Lang, table: &Table, f: Option<&Feature>, ready: bool) {
        self.text_ids.clear();
        let Some(f) = f else {
            ui.label(l.text("請先選擇功能。", "Select a feature first."));
            return;
        };
        let switched = self.feature.as_ref() != Some(&f.id);
        if switched || self.snapshot_changed {
            if switched || self.width != f.width {
                self.feature_value.clear();
            }
            self.feature = Some(f.id.clone());
            self.width = f.width;
            let old = self
                .addresses
                .get(self.address_index)
                .map(|a| a.address.clone());
            self.addresses = lookup::addresses(table, f);
            self.address_values
                .retain(|key, _| self.addresses.iter().any(|a| &a.address == key));
            self.address_index = old
                .and_then(|key| self.addresses.iter().position(|a| a.address == key))
                .unwrap_or(0);
            self.result = None;
            self.snapshot_changed = false;
        }
        let Some(width) = f.width else {
            ui.label(l.text(
                "位寬未確認，無法試查。",
                "Width not confirmed; lookup unavailable.",
            ));
            return;
        };
        let mut changed = self.result.is_none();
        ui.label(tr!(
            l,
            "手動試查 · {} · {} 位元（不讀取 BIN）",
            "Manual lookup · {} · {} bits (no binary read)",
            f.name,
            width
        ));
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .selectable_value(
                    &mut self.by_address,
                    false,
                    l.text("功能值", "Feature value"),
                )
                .changed();
            changed |= ui
                .selectable_value(
                    &mut self.by_address,
                    true,
                    l.text("位址資料", "Address data"),
                )
                .changed();
        });
        if self.by_address {
            if !lookup::address_ready(table, f) {
                ui.label(l.text(
                    "位址或配對仍待確認，不能解讀完整值。",
                    "Address or pairing needs review; complete lookup unavailable.",
                ));
            }
            let old_radix = self.address_radix;
            ui.horizontal_wrapped(|ui| {
                ui.label(l.text("進位", "Radix"));
                for (i, label) in ["HEX", "BIN", "DEC"].into_iter().enumerate() {
                    ui.selectable_value(&mut self.address_radix, i, label);
                }
            });
            if old_radix != self.address_radix {
                self.address_values.clear();
                changed = true;
            }
            let h = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical()
                .id_salt("trial-addresses")
                .max_height(72.)
                .show_rows(ui, h, self.addresses.len(), |ui, rows| {
                    for i in rows {
                        let a = &self.addresses[i];
                        ui.selectable_value(
                            &mut self.address_index,
                            i,
                            tr!(
                                l,
                                "{} · 位址 {} · {} 位元",
                                "{} · Address {} · {} bits",
                                a.address.space,
                                a.address.address,
                                a.width
                            ),
                        );
                    }
                });
            if let Some(a) = self.addresses.get(self.address_index) {
                ui.push_id((&a.address.space, &a.address.address), |ui| {
                    let radix = address_radix(self.address_radix);
                    let raw = self.address_values.entry(a.address.clone()).or_default();
                    let id = ui.make_persistent_id(("trial-address-value", self.address_radix));
                    self.text_ids.push(id);
                    let response = ui
                        .add_enabled_ui(ready, |ui| {
                            forms::text_field(
                                ui,
                                id,
                                egui::TextEdit::singleline(raw)
                                    .hint_text(l.text("輸入完整位址值", "Enter full address value"))
                                    .desired_width(150.),
                            )
                        })
                        .inner;
                    changed |= response.changed();
                    let mut number = lookup::address_value(raw, radix.clone(), a.width).ok();
                    ui.horizontal_wrapped(|ui| {
                        for bit in (0..a.width).rev() {
                            let value =
                                number.map_or("?", |n| if n & (1 << bit) != 0 { "1" } else { "0" });
                            let target = a
                                .pairs
                                .iter()
                                .find(|(src, _)| *src == bit)
                                .and_then(|(_, dest)| *dest);
                            let label = target.map_or_else(
                                || format!("{bit}:{value}"),
                                |dest| format!("{bit}:{value}→{dest}"),
                            );
                            if ui
                                .add_enabled(
                                    ready && number.is_some(),
                                    egui::Button::selectable(target.is_some(), label),
                                )
                                .on_hover_text(target.map_or_else(
                                    || {
                                        l.text("本功能未使用或尚未配對", "Unused or unpaired")
                                            .into()
                                    },
                                    |b| tr!(l, "目的 Bit {}", "Target bit {}", b),
                                ))
                                .clicked()
                                && let Some(n) = number.as_mut()
                            {
                                *n ^= 1 << bit;
                                *raw = match radix {
                                    Radix::Hex => format!(
                                        "{:0width$X}",
                                        n,
                                        width = usize::from(a.width).div_ceil(4)
                                    ),
                                    Radix::Binary => {
                                        format!("{:0width$b}", n, width = usize::from(a.width))
                                    }
                                    _ => n.to_string(),
                                };
                                changed = true;
                            }
                        }
                    });
                });
            }
        } else {
            if !lookup::address_ready(table, f) {
                ui.label(l.text(
                    "純規則試算（位址未確認）。",
                    "Rule-only lookup (address not confirmed).",
                ));
            }
            ui.horizontal_wrapped(|ui| {
                for (i, label) in ["BIN", "HEX", "DEC"].into_iter().enumerate() {
                    if ui.selectable_value(&mut self.radix, i, label).changed() {
                        self.feature_value.clear();
                        changed = true;
                    }
                }
                let id = ui.make_persistent_id(("trial-feature-value", &f.id, self.radix));
                self.text_ids.push(id);
                changed |= ui
                    .add_enabled_ui(ready, |ui| {
                        forms::text_field(
                            ui,
                            id,
                            egui::TextEdit::singleline(&mut self.feature_value)
                                .hint_text(l.text("輸入功能值", "Enter feature value"))
                                .desired_width(180.),
                        )
                    })
                    .inner
                    .changed();
            });
        }
        if ui
            .button(l.text("清空試值", "Clear trial values"))
            .clicked()
        {
            self.feature_value.clear();
            self.address_values.clear();
            changed = true;
        }
        if changed {
            self.result = Some(if self.by_address {
                let mut values = BTreeMap::new();
                let mut invalid = false;
                for a in &self.addresses {
                    let Some(raw) = self
                        .address_values
                        .get(&a.address)
                        .filter(|s| !s.trim().is_empty())
                    else {
                        continue;
                    };
                    match lookup::address_value(raw, address_radix(self.address_radix), a.width) {
                        Ok(value) => {
                            values.insert(a.address.clone(), value);
                        }
                        Err(_) => invalid = true,
                    }
                }
                if invalid {
                    Err(opt::Error::Invalid("lookup.value"))
                } else {
                    lookup::address_values(table, f, &values)
                }
            } else {
                lookup::feature_value(
                    table,
                    f,
                    &self.feature_value,
                    [Radix::Binary, Radix::Hex, Radix::Decimal][self.radix].clone(),
                )
            });
        }
        if let Some(result) = &self.result {
            match result {
                Err(_) => {
                    ui.label(l.text(
                        "請輸入有效且未超寬的值（不能含萬用字元）。",
                        "Enter a valid value within the bit width (no wildcards).",
                    ));
                }
                Ok(result) => {
                    ui.label(tr!(l, "試值：{}", "Trial value: {}", result.bits));
                    if !result.bits.contains('?')
                        && (!self.by_address || lookup::address_ready(table, f))
                    {
                        if let Ok(n) = u64::from_str_radix(&result.bits, 2) {
                            ui.label(tr!(l, "十進位：{}", "Decimal: {}", n));
                        }
                        if let Some(c) = f
                            .options
                            .iter()
                            .find(|c| result.active.as_ref() == Some(&c.id))
                        {
                            ui.strong(format!("{} → {}", c.rule.bits, c.name));
                            ui.label(&c.description);
                            for (id, value) in &c.extra {
                                ui.label(format!(
                                    "{}: {value}",
                                    column(l, table, &Column::Extra(id.clone()))
                                ));
                            }
                        } else if result.pending.is_empty() {
                            ui.label(l.text("尚無對應選項", "No matching option"));
                        } else {
                            for id in &result.pending {
                                if let Some(r) = table.reviews.iter().find(|r| &r.id == id) {
                                    ui.label(tr!(
                                        l,
                                        "待確認：{}",
                                        "Pending: {}",
                                        r.candidate.as_ref().map_or_else(
                                            || reason(l, &r.reason).to_owned(),
                                            |c| candidate(l, c)
                                        )
                                    ));
                                }
                            }
                        }
                    } else {
                        ui.label(l.text(
                            "完整值與命中不可用。",
                            "Complete value and match unavailable.",
                        ));
                    }
                }
            }
        }
    }
}
fn address_radix(i: usize) -> Radix {
    [Radix::Hex, Radix::Binary, Radix::Decimal][i].clone()
}
