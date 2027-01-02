//! Read-only views of explicitly confirmed Table snapshots beside a BIN.
use super::*;
use bineditor_tool_core::ByteRange;
use bineditor_tool_option_table::{
    Endian, Layout,
    binary::{Evaluation, Index, ReadUnit},
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(in crate::app) struct Target {
    id: DocumentId,
    identity: u64,
    version: u64,
    epoch: u64,
    health: u64,
    page_epoch: u64,
    comparison: Option<CompareTarget>,
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct CompareTarget {
    page: DocumentId,
    side: usize,
    base: u64,
    revision: u64,
    freshness: u64,
    selection: u64,
}
type ApplicationKey = (DocumentId, Option<DocumentId>);
impl Target {
    fn active_key(ws: &Workspace) -> Option<ApplicationKey> {
        if ws.comparison_active() {
            let c = ws.comparison()?;
            Some((c.pair.ids[c.view.side], Some(c.page_id)))
        } else {
            Some((ws.active_tab()?.id, None))
        }
    }
    pub fn current(ws: &Workspace) -> Option<Self> {
        if ws.comparison_active() {
            Self::from_comparison(ws, ws.option_compare_tab(ws.comparison()?.view.side)?)
        } else {
            Self::from_tab(ws, ws.active_tab()?, None)
        }
    }
    fn from_comparison(ws: &Workspace, t: &crate::workspace::Tab) -> Option<Self> {
        let c = ws.comparison()?;
        let side = c.view.side;
        Self::from_tab(
            ws,
            t,
            Some(CompareTarget {
                page: c.page_id,
                side,
                base: c.base(side),
                revision: c.revision(),
                freshness: c.gesture_freshness(),
                selection: c.view.selection_epoch,
            }),
        )
    }
    fn from_tab(
        ws: &Workspace,
        t: &crate::workspace::Tab,
        comparison: Option<CompareTarget>,
    ) -> Option<Self> {
        (t.format == Format::Binary
            && !t.invalid
            && t.error.is_none()
            && !t.position.bounds.is_empty()
            && (t.can_edit() || !t.has_external_notice()))
        .then(|| Self {
            id: t.id,
            identity: t.identity(),
            version: t.content_version(),
            epoch: t.option_layout_epoch,
            health: if t.can_edit() { 0 } else { t.bookmark_epoch() },
            page_epoch: ws.tab_revision(),
            comparison,
        })
    }
    // Compare stable ownership only for an unconsumed picker choice. All
    // subsequent jobs still receive a new, fully verified Target.
    fn owns_comparison_picker(self, ws: &Workspace) -> bool {
        let Some(old) = self.comparison else {
            return false;
        };
        let Some(mut now) = ws
            .comparison()
            .and_then(|c| ws.option_compare_picker_tab(c.view.side))
            .and_then(|t| Self::from_comparison(ws, t))
        else {
            return false;
        };
        now.comparison.as_mut().unwrap().freshness = old.freshness;
        now == self
    }
    fn key(self) -> ApplicationKey {
        (self.id, self.comparison.map(|c| c.page))
    }
    pub(in crate::app) fn tab(self, ws: &Workspace) -> Option<&crate::workspace::Tab> {
        ws.tabs
            .iter()
            .find(|t| t.id == self.id && t.identity() == self.identity)
    }
    pub(super) fn label(self, ws: &Workspace) -> Option<String> {
        let tab = self.tab(ws)?;
        Some(if let Some(c) = self.comparison {
            format!(
                "{} · {} · 0x{:X}",
                if c.side == 0 { "A" } else { "B" },
                tab.name().get(ws.lang),
                c.base
            )
        } else {
            tab.name().get(ws.lang).to_owned()
        })
    }
    fn selection(self, ws: &Workspace) -> Option<u64> {
        if let Some(c) = self.comparison {
            Some(c.selection)
        } else {
            Some(self.tab(ws)?.position.selection_revision())
        }
    }
    fn original(self, ws: &Workspace, byte: u64) -> Option<u64> {
        if let Some(c) = self.comparison {
            ws.comparison()?.original_address(c.side, byte)
        } else {
            Some(byte)
        }
    }
    fn aligned(self, byte: u64) -> Option<u64> {
        byte.checked_add(self.comparison.map_or(0, |c| c.base))
    }
    fn same_layout(self, other: Self) -> bool {
        self.key() == other.key()
            && self.identity == other.identity
            && self.epoch == other.epoch
            && self.health == other.health
            && self.comparison.map(|c| c.base) == other.comparison.map(|c| c.base)
    }
}

#[derive(Clone)]
struct LayoutRow {
    layout: Layout,
    enabled: bool,
    valid_bits: u8,
    start: String,
    end: String,
    file: String,
}
pub(super) struct LayoutForm {
    rows: Vec<LayoutRow>,
}
pub(super) enum Suggestion {
    Keep,
    Cancel,
    Edit(Edit),
}
impl LayoutForm {
    pub(super) fn new(table: &Table, layouts: &[Layout]) -> Self {
        let rows = table
            .spaces
            .iter()
            .map(|space| {
                let mut addresses = table
                    .features
                    .iter()
                    .flat_map(|f| &f.segments)
                    .filter(|s| s.space == space.id)
                    .filter_map(|s| s.address.as_ref())
                    .filter_map(|s| u64::from_str_radix(s.strip_prefix("0x")?, 16).ok());
                let first = addresses.next().unwrap_or(0);
                let (lo, hi) = addresses.fold((first, first), |(lo, hi), x| (lo.min(x), hi.max(x)));
                let saved = layouts.iter().find(|l| l.space == space.id).cloned();
                let bytes = space.valid_bits.div_ceil(8);
                let layout = saved.clone().unwrap_or(Layout {
                    space: space.id.clone(),
                    first: format!("0x{lo:X}"),
                    last: format!("0x{hi:X}"),
                    file_start: String::new(),
                    step: 1,
                    stride: u64::from(bytes),
                    bytes,
                    endian: Some(Endian::Le),
                    lsb: 0,
                });
                LayoutRow {
                    start: layout.first.clone(),
                    end: layout.last.clone(),
                    file: layout.file_start.clone(),
                    layout,
                    enabled: true,
                    valid_bits: space.valid_bits,
                }
            })
            .collect();
        Self { rows }
    }
    fn parse(row: &LayoutRow) -> Option<Layout> {
        let canonical = |s: &str| {
            let s = s.trim().strip_prefix("0x").unwrap_or(s.trim());
            u64::from_str_radix(s, 16).ok().map(|n| format!("0x{n:X}"))
        };
        let mut layout = row.layout.clone();
        layout.first = canonical(&row.start)?;
        layout.last = canonical(&row.end)?;
        layout.file_start = canonical(&row.file)?;
        Some(layout)
    }
    fn layouts(&self) -> Option<Vec<Layout>> {
        self.rows
            .iter()
            .filter(|r| r.enabled)
            .map(Self::parse)
            .collect()
    }
    fn row(ui: &mut egui::Ui, l: Lang, row: &mut LayoutRow) {
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut row.enabled, &row.layout.space);
            ui.label(format!("{} bits", row.valid_bits));
        });
        ui.add_enabled_ui(row.enabled, |ui| {
            for (name, field) in [
                (
                    l.text("起始 Address (HEX)", "First address (HEX)"),
                    &mut row.start,
                ),
                (
                    l.text("末尾 Address (HEX)", "Last address (HEX)"),
                    &mut row.end,
                ),
                (
                    l.text("BIN 起始 Byte (HEX)", "BIN first byte (HEX)"),
                    &mut row.file,
                ),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(name);
                    ui.add(egui::TextEdit::singleline(field).desired_width(120.));
                });
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(l.text("每址 Byte", "Bytes per address"));
                if ui
                    .add(egui::DragValue::new(&mut row.layout.bytes).range(1..=4))
                    .changed()
                {
                    row.layout.stride = u64::from(row.layout.bytes);
                }
                if row.layout.bytes > 1 {
                    ui.selectable_value(&mut row.layout.endian, Some(Endian::Le), "LE");
                    ui.selectable_value(&mut row.layout.endian, Some(Endian::Be), "BE");
                }
            });
            ui.collapsing(l.text("進階排列", "Advanced layout"), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(l.text("有效位元起點", "Least significant bit"));
                    ui.add(egui::DragValue::new(&mut row.layout.lsb).range(0..=31));
                    ui.label("step");
                    ui.add(egui::DragValue::new(&mut row.layout.step).range(1..=u64::MAX));
                    ui.label("stride");
                    ui.add(egui::DragValue::new(&mut row.layout.stride).range(1..=u64::MAX));
                });
            });
        });
    }
    pub(super) fn suggestion(&mut self, ctx: &egui::Context, l: Lang) -> Suggestion {
        let mut action = Suggestion::Keep;
        egui::Modal::new(Id::unique("suggested-layouts")).show(ctx, |ui| {
            ui.heading(l.text("建議排列", "Suggested layouts"));
            ui.label(l.text(
                "每次修改一個空間；儲存 Table 才寫入。",
                "Change one space at a time; Save writes the Table.",
            ));
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 120.).max(80.))
                .show(ui, |ui| {
                    for row in &mut self.rows {
                        Self::row(ui, l, row);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(
                                    Self::parse(row).is_some(),
                                    egui::Button::new(l.text("記入 Table", "Remember in Table")),
                                )
                                .clicked()
                            {
                                action = Suggestion::Edit(Edit::SetLayout {
                                    space: row.layout.space.clone(),
                                    layout: Self::parse(row),
                                });
                            }
                            if ui.button(l.text("移除建議", "Remove suggestion")).clicked() {
                                action = Suggestion::Edit(Edit::SetLayout {
                                    space: row.layout.space.clone(),
                                    layout: None,
                                });
                            }
                        });
                        ui.separator();
                    }
                });
            if ui.button(l.text("取消", "Cancel")).clicked()
                || edit_dialog::fresh_key(ctx, Key::Escape)
            {
                action = Suggestion::Cancel;
            }
        });
        action
    }
}
#[derive(Clone)]
struct Definition {
    table: Arc<Table>,
    file: File,
    version: Option<bineditor_tool_core::safe_output::FileVersion>,
    saved_differs: bool,
    unavailable: bool,
    dirty: bool,
    selected: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Loaded,
    Editor,
    Remap,
}
struct Draft {
    target: Target,
    entry: Entry,
    definition: Definition,
    form: LayoutForm,
    prepared: Option<Prepared>,
    message: Option<Message>,
}
struct Prepared {
    index: Arc<Index>,
    layouts: Vec<Layout>,
    table_cost: usize,
}
struct Applied {
    target: Target,
    definition: Definition,
    prepared: Prepared,
    chosen: Option<String>,
    filter: String,
    page: usize,
    live_checked: Option<(u64, u64, bool)>,
    generation: u64,
    reverse: Option<(u64, Option<u8>)>,
    source: Option<u64>,
    observed: u64,
    intent_revision: u64,
    last_row_click: Option<(Target, u64, String, u64)>,
}
type ReadResult = Vec<Option<Vec<u8>>>;
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(in crate::app) struct ByteIntent {
    target: Target,
    generation: u64,
    selection: u64,
    source_epoch: u64,
    byte: u64,
}
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct Location {
    origin: ByteIntent,
    revision: u64,
    feature: String,
    mask: u8,
}
struct Reading {
    target: Target,
    index: Arc<Index>,
    units: Vec<ReadUnit>,
    job: Job<ReadResult>,
}
struct Cache {
    target: Target,
    index: Arc<Index>,
    values: Vec<(ReadUnit, Option<Vec<u8>>)>,
}
#[derive(Clone, Copy)]
enum OpenIntent {
    Exact(Target),
    ComparisonPicker(Target),
}
#[derive(Default)]
pub(in crate::app) struct Panel {
    pub shown: bool,
    pub tab: bool,
    applied: BTreeMap<ApplicationKey, Applied>,
    generation: u64,
    context: Option<ByteIntent>,
    requested: Option<(Location, bool)>,
    bookmark: Option<(Location, String)>,
    draft: Option<Draft>,
    picker: Option<(Target, JoinHandle<Option<PathBuf>>)>,
    picker_ignored: bool,
    opening: Option<(Target, Job<()>)>,
    waiting_open: Option<(OpenIntent, PathBuf)>,
    waiting_preview: bool,
    preparing: Option<Job<Result<Prepared, Message>>>,
    reading: Option<Reading>,
    cache: Option<Cache>,
    read_cancelled: Option<(Target, Vec<ReadUnit>)>,
    message: Option<Message>,
    #[cfg(test)]
    budget_override: Option<usize>,
}
impl Panel {
    pub(super) fn note_file(&mut self, file: &File, confirmed: Option<&Arc<Table>>) {
        for b in self
            .applied
            .values_mut()
            .filter(|b| b.definition.file.owner() == file.owner())
        {
            b.definition.file = file.clone();
            if let Some(saved) = confirmed {
                b.definition.unavailable = false;
                b.definition.saved_differs = !same_table(saved, &b.definition.table);
                if !b.definition.saved_differs {
                    b.definition.dirty = false;
                }
            }
            b.live_checked = None;
        }
    }
    pub(super) fn note_reopen_failed(&mut self, owner: u64) {
        for b in self
            .applied
            .values_mut()
            .filter(|b| b.definition.file.owner() == owner)
        {
            b.definition.unavailable = true;
        }
    }
    fn retained(applied: &BTreeMap<ApplicationKey, Applied>) -> (usize, Vec<&Arc<Table>>) {
        let mut seen = Vec::<&Arc<Table>>::new();
        let cost = applied
            .values()
            .map(|b| {
                let duplicate = seen.iter().any(|t| Arc::ptr_eq(t, &b.definition.table));
                if !duplicate {
                    seen.push(&b.definition.table);
                }
                b.prepared.index.allocated_bytes()
                    + if duplicate { 0 } else { b.prepared.table_cost }
            })
            .sum();
        (cost, seen)
    }
    pub(super) fn native_picker_active(&self) -> bool {
        self.picker.is_some()
    }
    pub(in crate::app) fn bookmark_open(&self) -> bool {
        self.bookmark.is_some()
    }
    pub fn modal(&self) -> bool {
        self.bookmark.is_some()
            || self.draft.is_some()
            || self.picker.is_some()
            || self.opening.is_some()
            || self.preparing.is_some()
            || self.waiting_open.is_some()
    }
    pub fn cancel(&mut self) {
        self.bookmark = None;
        self.requested = None;
        self.waiting_open = None;
        // Keep the native handle until it returns, but never adopt a
        // selection from an explicitly cancelled operation.
        self.picker_ignored |= self
            .picker
            .as_ref()
            .is_some_and(|(target, _)| target.comparison.is_some());
        self.waiting_preview = false;
        if let Some(reading) = &self.reading {
            reading.job.cancel();
        }
        if let Some((_, job)) = &self.opening {
            job.cancel();
        }
        if let Some(job) = &self.preparing {
            job.cancel();
        }
        self.draft = None;
    }
    fn begin(&mut self, target: Target, definition: Definition, layouts: &[Layout], entry: Entry) {
        self.message = None;
        let form = LayoutForm::new(&definition.table, layouts);
        self.draft = Some(Draft {
            target,
            entry,
            definition,
            form,
            prepared: None,
            message: None,
        });
    }
    pub(super) fn begin_editor(&mut self, target: Target, editor: &Editor, ws: &Workspace) -> bool {
        if Target::current(ws) != Some(target) {
            return false;
        }
        let Some(table) = editor.table.clone() else {
            return false;
        };
        let layouts = table.layouts.clone();
        let saved_differs = editor.file.pending().is_none()
            && editor
                .history
                .checkpoint_table()
                .is_some_and(|saved| !same_table(saved, &table));
        self.begin(
            target,
            Definition {
                table,
                version: editor.file.version(),
                file: editor.file.clone(),
                saved_differs,
                unavailable: false,
                dirty: editor.dirty(),
                selected: editor.selected.clone(),
            },
            &layouts,
            Entry::Editor,
        );
        true
    }
    fn pick(&mut self, ctx: &egui::Context, target: Target, l: Lang) {
        let repaint = ctx.clone();
        match std::thread::Builder::new()
            .name("option-panel-picker".into())
            .spawn(move || {
                let path = rfd::FileDialog::new()
                    .set_title(l.text("載入 Table", "Load Table"))
                    .add_filter("Option Table", &["bopt.json"])
                    .pick_file();
                repaint.request_repaint();
                path
            }) {
            Ok(p) => {
                self.picker = Some((target, p));
                self.picker_ignored = false;
                self.message = None;
            }
            Err(_) => self.message = Some(msg!("無法啟動選檔", "Cannot start file picker")),
        }
    }
    fn open_path(
        &mut self,
        ws: &mut Workspace,
        ctx: &egui::Context,
        target: Target,
        path: PathBuf,
    ) {
        if !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.to_ascii_lowercase().ends_with(".bopt.json"))
        {
            self.message = Some(msg!("需要 .bopt.json", "Expected .bopt.json"));
        } else if !ws.table_ready() && ws.queued.is_none() && ws.incumbent().is_some() {
            self.message = None;
            self.waiting_open = Some((OpenIntent::Exact(target), path));
        } else {
            match ws.table_file(ctx, &File::default(), None, Request::Open(path, 1)) {
                Ok(job) => {
                    self.message = None;
                    self.opening = Some((target, job));
                }
                Err(e) => self.message = Some(e),
            }
        }
    }
    fn byte_intent(&self, ws: &Workspace, byte: u64) -> Option<ByteIntent> {
        let target = Target::current(ws)?;
        let b = self.applied.get(&target.key())?;
        let tab = target.tab(ws)?;
        let selection = target.selection(ws)?;
        (b.target.same_layout(target) && tab.position.contains(byte)).then(|| ByteIntent {
            target,
            byte,
            generation: b.generation,
            selection,
            source_epoch: tab.bookmark_epoch(),
        })
    }
    pub(in crate::app) fn capture_context(&mut self, ws: &Workspace, byte: Option<u64>) {
        self.context = byte.and_then(|b| self.byte_intent(ws, b));
    }
    pub(in crate::app) fn context(&self, ws: &Workspace) -> Option<ByteIntent> {
        self.context
            .filter(|intent| self.byte_intent(ws, intent.byte) == Some(*intent))
    }
    pub(in crate::app) fn reverse_byte(&mut self, ws: &Workspace, intent: ByteIntent) -> bool {
        if self.byte_intent(ws, intent.byte) != Some(intent) {
            return false;
        }
        let b = self.applied.get_mut(&intent.target.key()).unwrap();
        b.reverse = Some((intent.byte, None));
        b.filter.clear();
        b.page = 0;
        b.chosen = b
            .prepared
            .index
            .reverse(intent.byte, None)
            .find(|(id, _)| Some(*id) == b.chosen.as_deref())
            .or_else(|| b.prepared.index.reverse(intent.byte, None).next())
            .map(|(id, _)| id.to_owned());
        b.source = Some(intent.byte);
        b.observed = intent.selection;
        b.intent_revision = b.intent_revision.wrapping_add(1);
        true
    }
    pub(in crate::app) fn observe_cursor(&mut self, ws: &Workspace, clicked: Option<u64>) {
        let Some(target) = Target::current(ws) else {
            return;
        };
        let Some(t) = target.tab(ws) else {
            return;
        };
        let Some(b) = self.applied.get_mut(&target.key()) else {
            return;
        };
        let Some(revision) = target.selection(ws) else {
            return;
        };
        if b.observed == revision && clicked.is_none() {
            return;
        }
        b.observed = revision;
        let cursor = if target.comparison.is_some() {
            ws.comparison().and_then(|c| c.view.cursor)
        } else {
            (!t.outside_input_blocked)
                .then(|| t.position.selection.map(|s| s.cursor))
                .flatten()
        };
        if self.shown {
            if let Some(byte) = clicked.or(cursor).and_then(|b| target.original(ws, b))
                && let Some(intent) = self.byte_intent(ws, byte)
            {
                self.reverse_byte(ws, intent);
            } else if target.comparison.is_some()
                && let Some(b) = self.applied.get_mut(&target.key())
            {
                b.reverse = None;
                b.chosen = None;
                b.source = None;
                b.intent_revision = b.intent_revision.wrapping_add(1);
            }
        }
    }
    pub(in crate::app) fn capture_comparison_context(&mut self, ws: &Workspace, byte: Option<u64>) {
        let original = Target::current(ws).and_then(|t| t.original(ws, byte?));
        self.capture_context(ws, original);
    }
    pub(in crate::app) fn highlighted_bytes(&self, ws: &Workspace) -> Vec<u64> {
        if !self.shown {
            return Vec::new();
        }
        let Some(target) = Target::current(ws) else {
            return Vec::new();
        };
        let Some(b) = self.applied.get(&target.key()) else {
            return Vec::new();
        };
        if !b.target.same_layout(target) {
            return Vec::new();
        }
        let Some(id) = &b.chosen else {
            return Vec::new();
        };
        b.prepared
            .index
            .feature_sources(id)
            .map(|s| s.byte)
            .filter(|&byte| target.tab(ws).is_some_and(|t| t.position.contains(byte)))
            .filter_map(|byte| target.aligned(byte))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    fn validate_location(&self, ws: &Workspace, loc: &Location) -> bool {
        if self.byte_intent(ws, loc.origin.byte) != Some(loc.origin)
            || self
                .read_cancelled
                .as_ref()
                .is_some_and(|(t, _)| *t == loc.origin.target)
        {
            return false;
        }
        let b = &self.applied[&loc.origin.target.key()];
        if b.intent_revision != loc.revision || b.chosen.as_ref() != Some(&loc.feature) {
            return false;
        }
        let cache = self
            .cache
            .as_ref()
            .filter(|c| c.target == loc.origin.target && Arc::ptr_eq(&c.index, &b.prepared.index));
        let evaluation = loc
            .origin
            .target
            .tab(ws)
            .and_then(|t| value_for(&b.prepared.index, &loc.feature, t, cache));
        evaluation.as_ref().is_some_and(location_ready)
            && b.prepared
                .index
                .reverse(loc.origin.byte, None)
                .any(|(id, mask)| id == loc.feature && mask == loc.mask)
    }
    fn prune(&mut self, ws: &Workspace) {
        self.applied.retain(|(id, page), b| {
            ws.tabs
                .iter()
                .any(|t| t.id == *id && t.identity() == b.target.identity)
                && page.is_none_or(|page| {
                    ws.comparison()
                        .is_some_and(|c| c.page_id == page && c.pair.ids.contains(id))
                })
        });
    }
    pub(super) fn poll_hidden(&mut self, ws: &mut Workspace, ctx: &egui::Context) {
        if let Some(reading) = &self.reading {
            reading.job.cancel();
        }
        self.poll(ws, ctx);
    }
    fn source_failed(&mut self, ws: &mut Workspace, target: Target, error: Message) {
        let same = |t: &crate::workspace::Tab| {
            t.id == target.id
                && t.identity() == target.identity
                && t.content_version() == target.version
                && t.option_layout_epoch == target.epoch
                && t.bookmark_epoch() == target.health
                && !t.can_edit()
        };
        if ws.tabs.iter().any(same) {
            // A known failure retires the mapping even if Retry subsequently
            // clears the error. A late result cannot use the previous epoch.
            if self
                .cache
                .as_ref()
                .is_some_and(|c| c.target.same_layout(target) && c.target.version == target.version)
            {
                self.cache = None;
            }
            if let Some(r) = &self.reading
                && r.target.same_layout(target)
                && r.target.version == target.version
            {
                r.job.cancel();
            }
            ws.read_failed(target.id, error, true);
            ws.retire_option_compare_source(target.id);
        } else {
            // Preserve a real diagnostic without invalidating a different
            // document or a newly opened/revised source.
            ws.record_failure(error);
        }
    }
    // Retire only the pending comparison selection, not the old applied
    // layout or an unrelated read. Keep an in-flight native handle until
    // it returns, but ignore its result.
    fn withdraw_comparison_picker(&mut self) -> bool {
        if matches!(
            self.waiting_open,
            Some((OpenIntent::ComparisonPicker(_), _))
        ) {
            self.waiting_open = None;
            true
        } else if self
            .picker
            .as_ref()
            .is_some_and(|(target, _)| target.comparison.is_some())
        {
            self.picker_ignored = true;
            true
        } else {
            false
        }
    }
    fn admit_comparison_picker(&mut self, ws: &mut Workspace, ctx: &egui::Context) {
        let Some((OpenIntent::ComparisonPicker(previous), _)) = &self.waiting_open else {
            return;
        };
        if !previous.owns_comparison_picker(ws) {
            self.waiting_open = None;
            self.message = Some(msg!("目標已變更", "Target changed"));
        } else if ws.queued.is_some() {
            // Do not displace another request's waiting position.
            self.waiting_open = None;
            self.message = Some(msg!(
                "工作進行中，請於完成後重試",
                "Work in progress. Retry when complete."
            ));
        } else if ctx.input(|i| i.focused && !i.pointer.primary_down())
            && ws.option_compare_picker_verified()
        {
            if ws.table_ready() {
                let (_, path) = self.waiting_open.take().unwrap();
                if let Some(target) = Target::current(ws) {
                    self.open_path(ws, ctx, target, path);
                } else {
                    self.message = Some(msg!("目標已變更", "Target changed"));
                }
            } else if !ws.busy() && ws.incumbent().is_none() {
                // No pending work could make this request available.
                self.waiting_open = None;
                self.message = Some(msg!(
                    "工作進行中，請於完成後重試",
                    "Work in progress. Retry when complete."
                ));
            }
        }
    }

    fn poll(&mut self, ws: &mut Workspace, ctx: &egui::Context) {
        self.prune(ws);
        if self
            .cache
            .as_ref()
            .is_some_and(|c| Target::current(ws) != Some(c.target))
        {
            self.cache = None;
        }
        // A true ownership change observed while the native picker is still
        // open retires its choice, even if the user later returns to the side.
        if self.picker.as_ref().is_some_and(|(target, _)| {
            target.comparison.is_some() && !target.owns_comparison_picker(ws)
        }) && !self.picker_ignored
        {
            self.picker_ignored = true;
            self.message = Some(msg!("目標已變更", "Target changed"));
        }
        if self.picker.as_ref().is_some_and(|(_, p)| p.is_finished()) {
            let (target, p) = self.picker.take().unwrap();
            let ignored = std::mem::take(&mut self.picker_ignored);
            match p.join() {
                Ok(_) if ignored => {}
                Ok(Some(path)) if target.comparison.is_some() => {
                    self.waiting_open = Some((OpenIntent::ComparisonPicker(target), path));
                }
                Ok(Some(path)) if Target::current(ws) == Some(target) => {
                    self.open_path(ws, ctx, target, path);
                }
                Ok(None) => {}
                _ => {
                    self.message = Some(msg!(
                        "選檔失敗或目標已變更",
                        "Selection failed or target changed"
                    ))
                }
            }
        }
        if let Some((intent, _)) = &self.waiting_open {
            let intent = *intent;
            let owned = match intent {
                OpenIntent::Exact(target) => Target::current(ws) == Some(target),
                OpenIntent::ComparisonPicker(target) => target.owns_comparison_picker(ws),
            };
            if !owned {
                self.waiting_open = None;
                self.message = Some(msg!("目標已變更", "Target changed"));
            } else if matches!(intent, OpenIntent::Exact(_))
                && ws.table_ready()
                && let Some((OpenIntent::Exact(target), path)) = self.waiting_open.take()
            {
                self.open_path(ws, ctx, target, path);
            }
        }
        if let Some((target, job)) = &mut self.opening
            && let Some(result) = job.poll(ws)
        {
            let target = *target;
            self.opening = None;
            match result {
                Ok(Done::Opened(table, file)) if Target::current(ws) == Some(target) => {
                    if let Some(version) = file.version()
                        && version.check().is_ok()
                    {
                        let layouts = table.layouts.clone();
                        self.begin(
                            target,
                            Definition {
                                table,
                                version: Some(version),
                                file,
                                saved_differs: false,
                                unavailable: false,
                                dirty: false,
                                selected: None,
                            },
                            &layouts,
                            Entry::Loaded,
                        );
                    } else {
                        self.message = Some(msg!(
                            "Table 已變更，請重新載入",
                            "Table changed; load again"
                        ));
                    }
                }
                Err(e) => self.message = Some(e),
                _ => self.message = Some(msg!("目標已變更", "Target changed")),
            }
        }
        if let Some(job) = &mut self.preparing
            && let Some(result) = job.poll(ws)
        {
            self.preparing = None;
            if let Some(d) = &mut self.draft {
                match result {
                    Ok(Done::Edit(Ok(p))) if Target::current(ws) == Some(d.target) => {
                        d.prepared = Some(p)
                    }
                    Ok(Done::Edit(Err(e))) | Err(e) => d.message = Some(e),
                    _ => d.message = Some(msg!("目標已變更", "Target changed")),
                }
            }
        }
        if let Some(r) = &mut self.reading {
            let current = Target::current(ws);
            if current != Some(r.target) {
                r.job.cancel();
            }
            if let Some(result) = r.job.poll(ws) {
                let r = self.reading.take().unwrap();
                let same = current == Some(r.target);
                match result {
                    Err(e) if e != crate::workspace::option_table::stopped() => {
                        self.source_failed(ws, r.target, e);
                        ctx.request_repaint();
                    }
                    Ok(Done::Edit(values)) if same => {
                        if let Err(e) = ws.verify_option_source(r.target.id) {
                            self.source_failed(ws, r.target, e);
                            ctx.request_repaint();
                        } else if self
                            .applied
                            .get(&r.target.key())
                            .is_some_and(|a| Arc::ptr_eq(&a.prepared.index, &r.index))
                            || self
                                .draft
                                .as_ref()
                                .and_then(|d| d.prepared.as_ref())
                                .is_some_and(|p| Arc::ptr_eq(&p.index, &r.index))
                        {
                            self.cache = Some(Cache {
                                target: r.target,
                                index: r.index,
                                values: r.units.into_iter().zip(values).collect(),
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn choose_preview(
    chosen: &mut Option<String>,
    source: &mut Option<u64>,
    revision: &mut u64,
    id: Option<&str>,
) -> bool {
    if chosen.as_deref() == id {
        return false;
    }
    *chosen = id.map(str::to_owned);
    *source = None;
    *revision = revision.wrapping_add(1);
    true
}

fn location_ready(e: &Evaluation) -> bool {
    e.location_ready() && e.value.as_ref().is_some_and(|v| !v.bits.contains('?'))
}
fn bit_label(mask: u8) -> String {
    (0..8)
        .rev()
        .filter(|n| mask & (1 << n) != 0)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

fn same_table(a: &Arc<Table>, b: &Arc<Table>) -> bool {
    Arc::ptr_eq(a, b) || a.as_ref() == b.as_ref()
}

const TOTAL_BUDGET: usize = 256 << 20;
const HISTORY_ALLOWANCE: usize = 64 << 20;
const PAGE: usize = 24;
fn unit_bytes(tab: &crate::workspace::Tab, cache: Option<&Cache>, u: ReadUnit) -> Option<Vec<u8>> {
    if tab.can_edit() {
        return (0..u64::from(u.bytes))
            .map(|n| match u.offset.checked_add(n).map(|b| tab.cell(b)) {
                Some(Cell::Data(v)) => Some(v),
                _ => None,
            })
            .collect();
    }
    cache?.values.iter().find(|(key, _)| *key == u)?.1.clone()
}
fn value_for(
    index: &Index,
    id: &str,
    tab: &crate::workspace::Tab,
    cache: Option<&Cache>,
) -> Option<Evaluation> {
    let plan = index.evaluate(id, |_| None, &|| false).ok()?;
    let data = plan
        .units
        .iter()
        .filter_map(|u| u.unit)
        .map(|u| (u, unit_bytes(tab, cache, u)))
        .collect::<Vec<_>>();
    index
        .evaluate(
            id,
            |u| {
                data.iter()
                    .find(|(key, _)| *key == u)
                    .and_then(|(_, v)| v.as_deref())
                    .or_else(|| {
                        cache.and_then(|c| {
                            c.values
                                .iter()
                                .find(|(key, _)| *key == u)
                                .and_then(|(_, v)| v.as_deref())
                        })
                    })
            },
            &|| false,
        )
        .ok()
}
fn result_text(l: Lang, e: Option<&Evaluation>, f: &opt::Feature) -> String {
    let Some(e) = e else {
        return l.text("讀取中", "Pending").into();
    };
    let Some(v) = &e.value else {
        return l.text("待確認", "Unconfirmed").into();
    };
    if v.bits.contains('?') {
        return format!(
            "{} · {}",
            v.bits,
            l.text("未確認或資料不足", "Unconfirmed or incomplete data")
        );
    }
    let name = v
        .active
        .as_ref()
        .and_then(|id| f.options.iter().find(|c| &c.id == id))
        .map(|c| c.name.as_str())
        .unwrap_or_else(|| {
            if !v.pending.is_empty() {
                l.text("候選待確認", "Candidate pending")
            } else {
                l.text("尚無對應選項", "No active match")
            }
        });
    format!("{} → {}", v.bits, name)
}
impl Panel {
    fn confirm_ui(
        &mut self,
        ws: &mut Workspace,
        ctx: &egui::Context,
        editor: Option<&Editor>,
        comparison_escape: bool,
    ) -> bool {
        let Some(d) = &mut self.draft else {
            if self.opening.is_some() || self.waiting_open.is_some() {
                egui::Modal::new(Id::unique("option-panel-loading")).show(ctx, |ui| {
                    let waiting = self.waiting_open.is_some();
                    if let Some((OpenIntent::ComparisonPicker(target), _)) = &self.waiting_open {
                        // Keep the cancellation control stable when the reason
                        // changes from verification to a ready background slot.
                        ui.set_width((ctx.content_rect().width() - 48.).clamp(100., 340.));
                        if let Some(label) = target.label(ws) {
                            ui.strong(label);
                        }
                    }
                    ui.label(if waiting {
                        if matches!(
                            self.waiting_open,
                            Some((OpenIntent::ComparisonPicker(_), _))
                        ) {
                            if !ctx.input(|i| i.focused) {
                                ws.lang
                                    .text("等候視窗重新取得焦點", "Waiting for window focus")
                            } else if !ws.option_compare_picker_verified() {
                                ws.lang
                                    .text("正在查驗比較來源", "Verifying comparison sources")
                            } else {
                                ws.lang
                                    .text("等候背景操作", "Waiting for background operation")
                            }
                        } else {
                            ws.lang
                                .text("等候背景操作", "Waiting for background operation")
                        }
                    } else {
                        ws.lang.text("正在載入 Table", "Loading Table")
                    });
                    let label = if waiting {
                        ws.lang.text("取消等候", "Stop waiting")
                    } else {
                        ws.lang.text("取消", "Cancel")
                    };
                    let escape = if matches!(
                        self.waiting_open,
                        Some((OpenIntent::ComparisonPicker(_), _))
                    ) {
                        comparison_escape
                    } else {
                        edit_dialog::fresh_key(ctx, Key::Escape)
                    };
                    if ui.button(label).clicked() || escape {
                        self.waiting_open = None;
                        if let Some((_, j)) = &self.opening {
                            j.cancel();
                        }
                    }
                });
            }
            return false;
        };
        let l = ws.lang;
        let current = Target::current(ws) == Some(d.target);
        let mut cancel = false;
        let mut preview = self.waiting_preview && ws.table_ready() && current;
        if !current {
            self.waiting_preview = false;
        }
        let mut requested_preview = Vec::new();
        let mut preview_ready = true;
        let mut confirm = false;
        egui::Modal::new(Id::unique("option-layout-confirm")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(100., 760.));
            ui.heading(l.text("核對 BIN 排列", "Confirm binary layout"));
            if let Some(t) = d.target.tab(ws) {
                if let Some(c) = d.target.comparison {
                    ui.strong(format!(
                        "{} · {} · 0x{:X}",
                        if c.side == 0 { "A" } else { "B" },
                        t.name().get(l),
                        c.base
                    ));
                } else {
                    ui.strong(t.name().get(l));
                }
            }
            ui.strong(&d.definition.table.name);
            if d.definition.dirty {
                ui.label(l.text(
                    "使用目前未儲存的 Table 內容",
                    "Using the current unsaved Table",
                ));
            }
            if !current {
                ui.label(l.text("目標已變更，請重新開始", "Target changed; start again"));
            }
            if let Some(m) = &d.message {
                ui.label(m.get(l));
            }
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 170.).max(80.))
                .show(ui, |ui| {
                    if d.prepared.is_none() {
                        ui.add_enabled_ui(
                            self.preparing.is_none() && !self.waiting_preview && current,
                            |ui| {
                                for row in &mut d.form.rows {
                                    LayoutForm::row(ui, l, row);
                                    ui.separator();
                                }
                            },
                        );
                    } else if let Some(p) = &d.prepared {
                        ui.label(l.text("試算（尚未套用）", "Preview only (not applied)"));
                        let t = d.target.tab(ws).filter(|_| current);
                        egui::ComboBox::from_id_salt("preview-feature")
                            .selected_text(
                                d.definition.selected.as_deref().unwrap_or("First feature"),
                            )
                            .show_ui(ui, |ui| {
                                for f in d.definition.table.features.iter().take(128) {
                                    ui.selectable_value(
                                        &mut d.definition.selected,
                                        Some(f.id.clone()),
                                        &f.name,
                                    );
                                }
                            });
                        let feature = d
                            .definition
                            .selected
                            .as_ref()
                            .and_then(|id| d.definition.table.features.iter().find(|f| &f.id == id))
                            .or_else(|| d.definition.table.features.first());
                        if let Some(f) = feature {
                            ui.strong(&f.name);
                            let cache = self.cache.as_ref().filter(|c| {
                                c.target == d.target && Arc::ptr_eq(&c.index, &p.index)
                            });
                            if let Some(t) = t
                                && !t.can_edit()
                            {
                                if let Ok(e) = p.index.evaluate(&f.id, |_| None, &|| false) {
                                    requested_preview = e
                                        .units
                                        .into_iter()
                                        .filter_map(|u| u.unit)
                                        .filter(|u| {
                                            u.offset.checked_add(u64::from(u.bytes)).is_some()
                                        })
                                        .take(8192)
                                        .collect();
                                }
                                preview_ready = requested_preview.iter().all(|u| {
                                    cache.is_some_and(|c| c.values.iter().any(|(key, _)| key == u))
                                });
                                if preview_ready {
                                    requested_preview.clear();
                                }
                            }
                            let e = t.and_then(|t| value_for(&p.index, &f.id, t, cache));
                            ui.label(result_text(l, e.as_ref(), f));
                            if let Some(t) = t
                                && let Some(e) = &e
                            {
                                for u in e.units.iter().filter_map(|u| u.unit) {
                                    ui.monospace(format!(
                                        "Byte 0x{:X}: {}",
                                        u.offset,
                                        unit_bytes(t, cache, u)
                                            .map(|v| v
                                                .iter()
                                                .map(|b| format!("{b:02X}"))
                                                .collect::<Vec<_>>()
                                                .join(" "))
                                            .unwrap_or_else(|| "??".into())
                                    ));
                                }
                            }
                            if p.index.feature_sources(&f.id).nth(128).is_some() {
                                ui.label(l.text(
                                    "僅顯示前 128 個來源位元",
                                    "Showing first 128 source bits",
                                ));
                            }
                            for source in p.index.feature_sources(&f.id).take(128) {
                                let physical = format!(
                                    "{}:{}[{}] → Byte 0x{:X}[{}]",
                                    source.space,
                                    source.logical_address,
                                    source.logical_bit,
                                    source.byte,
                                    source.bit
                                );
                                if d.target.comparison.is_some() {
                                    let aligned = t
                                        .filter(|t| t.position.contains(source.byte))
                                        .and_then(|_| d.target.aligned(source.byte));
                                    ui.monospace(match aligned {
                                        Some(byte) => format!("{physical} → 0x{byte:X}"),
                                        None => format!(
                                            "{physical} · {}",
                                            l.text("來源不存在", "Source absent")
                                        ),
                                    });
                                } else {
                                    ui.monospace(physical);
                                }
                            }
                        }
                    }
                });
            ui.horizontal_wrapped(|ui| {
                if self.preparing.is_some() || self.waiting_preview {
                    ui.spinner();
                    if self.waiting_preview {
                        ui.label(l.text("等候背景操作", "Waiting for background operation"));
                    } else {
                        ui.label(l.text("正在準備", "Preparing"));
                    }
                }
                if d.prepared.is_some() {
                    if ui.button(l.text("返回核對", "Edit layout")).clicked() {
                        d.prepared = None;
                    }
                    confirm = ui
                        .add_enabled(
                            current && preview_ready,
                            egui::Button::new(l.text("套用至本次", "Apply for this session")),
                        )
                        .clicked();
                } else {
                    preview |= ui
                        .add_enabled(
                            current && self.preparing.is_none() && !self.waiting_preview,
                            egui::Button::new(l.text("試算", "Preview")),
                        )
                        .clicked();
                }
                cancel = ui.button(l.text("取消", "Cancel")).clicked()
                    || if d.target.comparison.is_some() {
                        comparison_escape
                    } else {
                        edit_dialog::fresh_key(ctx, Key::Escape)
                    };
            });
        });
        if cancel {
            self.cancel();
            return false;
        }
        if preview {
            self.waiting_preview = false;
            if !ws.table_ready() && ws.queued.is_none() && ws.incumbent().is_some() {
                self.waiting_preview = true;
                d.message = None;
                return false;
            }
            if let Some(layouts) = d.form.layouts().filter(|l| !l.is_empty()) {
                let table = d.definition.table.clone();
                let (used, seen) = Self::retained(&self.applied);
                let already_charged = seen.iter().any(|t| Arc::ptr_eq(t, &table));
                let editor_table = editor
                    .and_then(|e| e.table.clone())
                    .filter(|t| !Arc::ptr_eq(t, &table) && !seen.iter().any(|s| Arc::ptr_eq(s, t)));
                #[cfg(test)]
                let budget = self.budget_override.unwrap_or(TOTAL_BUDGET);
                #[cfg(not(test))]
                let budget = TOTAL_BUDGET;
                let other = budget.saturating_sub(HISTORY_ALLOWANCE + used + 32 * 1024 * 1024);
                let request = ws.table_edit(ctx, move |cancel| {
                    let encoded = serde_json::to_vec(&*table)
                        .map_err(|_| msg!("無法估算 Table", "Cannot estimate Table"))?;
                    let estimate = encoded.len().saturating_mul(8).saturating_add(128 << 10);
                    let editor_charge = editor_table
                        .as_ref()
                        .map(|t| {
                            serde_json::to_vec(&**t)
                                .map(|v| v.len().saturating_mul(8).saturating_add(128 << 10))
                        })
                        .transpose()
                        .map_err(|_| msg!("無法估算 Table", "Cannot estimate Table"))?
                        .unwrap_or(0);
                    let charge =
                        (if already_charged { 0 } else { estimate }).saturating_add(editor_charge);
                    if charge >= other {
                        return Err(msg!("Table 超過共用額度", "Table exceeds shared allowance"));
                    }
                    let index =
                        Index::new(table, Arc::from(layouts.clone()), other - charge, cancel)
                            .map_err(edit_error)?;
                    Ok(Prepared {
                        index: Arc::new(index),
                        layouts,
                        table_cost: estimate,
                    })
                });
                match request {
                    Ok(job) => {
                        d.message = None;
                        self.preparing = Some(job)
                    }
                    Err(e) => d.message = Some(e),
                }
            } else {
                d.message = Some(msg!(
                    "請填寫有效的十六進位位址",
                    "Enter valid hexadecimal addresses"
                ));
            }
        }
        if !requested_preview.is_empty()
            && self.reading.is_none()
            && ws.table_ready()
            && let Some(p) = &d.prepared
        {
            let ranges = requested_preview
                .iter()
                .filter_map(|u| ByteRange::from_len(u.offset, u64::from(u.bytes)).ok())
                .collect();
            if let Ok(job) = ws.option_read(ctx, d.target.id, ranges) {
                self.reading = Some(Reading {
                    target: d.target,
                    index: p.index.clone(),
                    units: requested_preview,
                    job,
                });
            }
        }
        if confirm && current {
            if let Err(e) = ws.verify_option_source(d.target.id) {
                let target = d.target;
                d.message = Some(e.clone());
                d.prepared = None;
                self.source_failed(ws, target, e);
                ctx.request_repaint();
                return false;
            }
            if d.entry == Entry::Loaded
                && d.definition
                    .version
                    .as_ref()
                    .is_none_or(|v| v.check().is_err())
            {
                d.message = Some(msg!(
                    "Table 已變更，請重新載入",
                    "Table changed; load again"
                ));
                d.prepared = None;
                return false;
            }
            let d = self.draft.take().unwrap();
            let from_editor = d.entry == Entry::Editor;
            let chosen = d
                .definition
                .selected
                .clone()
                .or_else(|| d.definition.table.features.first().map(|f| f.id.clone()));
            self.generation = self.generation.wrapping_add(1);
            self.applied.insert(
                d.target.key(),
                Applied {
                    target: d.target,
                    definition: d.definition,
                    prepared: d.prepared.unwrap(),
                    chosen,
                    filter: String::new(),
                    page: 0,
                    live_checked: None,
                    generation: self.generation,
                    reverse: None,
                    source: None,
                    observed: d.target.selection(ws).unwrap_or_default(),
                    intent_revision: 0,
                    last_row_click: None,
                },
            );
            self.message = None;
            self.shown = true;
            self.tab = true;
            return from_editor;
        }
        false
    }
    fn rows(
        &mut self,
        ui: &mut egui::Ui,
        ws: &mut Workspace,
        editor: Option<&Editor>,
        actions_allowed: bool,
    ) {
        let l = ws.lang;
        if let Some(m) = &self.message {
            ui.label(m.get(l));
        }
        if ws.comparison_active() {
            let c = ws.comparison().unwrap();
            let side = c.view.side;
            if let Some(t) = ws.tabs.iter().find(|t| t.id == c.pair.ids[side]) {
                ui.strong(format!(
                    "{} · {} · 0x{:X}",
                    if side == 0 { "A" } else { "B" },
                    t.name().get(l),
                    c.base(side)
                ));
            }
            ui.label(l.text(
                "比較僅供查閱與定位",
                "Read-only comparison: inspect and locate",
            ));
        }
        let Some(target) = Target::current(ws) else {
            if let Some(key) = Target::active_key(ws)
                && let Some(b) = self.applied.get(&key)
            {
                ui.strong(&b.definition.table.name);
                ui.label(l.text(
                    "來源不可用，需重新核對排列",
                    "Source unavailable; confirm layout again",
                ));
                if let Some(t) = ws.tabs.iter().find(|t| t.id == key.0) {
                    if let Some(e) = &t.error {
                        ui.label(e.get(l));
                    } else if let Some(notice) = t.external_notice(l) {
                        ui.label(notice);
                    }
                }
                if ui.button(l.text("卸載", "Unload")).clicked() {
                    self.applied.remove(&key);
                    self.cache = None;
                }
                return;
            }
            if ws.comparison_active() {
                ui.label(l.text(
                    "選取已查驗的 BIN 來源後載入 Table",
                    "Select a verified BIN source before loading a Table",
                ));
            } else {
                ui.label(l.text(
                    "開啟有效的 BIN 後載入 Table",
                    "Open a valid BIN before loading a Table",
                ));
            }
            return;
        };
        if ui.button(l.text("載入 Table…", "Load Table…")).clicked() {
            self.pick(ui.ctx(), target, l);
            return;
        }
        if target.comparison.is_some()
            && ws
                .comparison()
                .and_then(|c| c.view.cursor)
                .is_some_and(|byte| target.original(ws, byte).is_none())
        {
            ui.label(l.text(
                "目前比較游標沒有此側來源 Byte",
                "No source Byte on this side at the comparison cursor",
            ));
        }
        let Some(b) = self.applied.get_mut(&target.key()) else {
            ui.label(l.text("尚未套用 Table", "No Table applied"));
            return;
        };
        ui.strong(&b.definition.table.name);
        egui::CollapsingHeader::new(l.text("本次排列", "Current layout"))
            .default_open(true)
            .show(ui, |ui| {
                for layout in &b.prepared.layouts {
                    ui.label(format!(
                        "{}: {}–{} → BIN Byte {}",
                        layout.space, layout.first, layout.last, layout.file_start
                    ));
                    ui.small(format!(
                        "{} B · {} · step {} · stride {} · lsb {}",
                        layout.bytes,
                        match layout.endian {
                            Some(Endian::Le) => "LE",
                            Some(Endian::Be) => "BE",
                            None => "—",
                        },
                        layout.step,
                        layout.stride,
                        layout.lsb
                    ));
                }
            });
        let live = editor.filter(|e| e.file.owner() == b.definition.file.owner());
        let updated = if let Some(e) = live {
            let doc = e.document;
            let rev = e.history.revision();
            let differs = if let Some((_, _, differs)) =
                b.live_checked.filter(|(d, r, _)| *d == doc && *r == rev)
            {
                differs
            } else {
                let differs = e
                    .table
                    .as_ref()
                    .is_some_and(|t| !same_table(t, &b.definition.table));
                b.live_checked = Some((doc, rev, differs));
                differs
            };
            differs || e.forms.dirty()
        } else {
            b.definition.saved_differs
        };
        if updated {
            ui.label(l.text("有更新，可重新套用", "Updated Table available; apply again"));
        }
        if b.definition.dirty {
            ui.label(l.text("未儲存版本", "Unsaved snapshot"));
        }
        if live.is_none()
            && (b.definition.unavailable
                || b.definition.file.saved().is_none()
                || b.definition.file.pending().is_some()
                || b.definition.file.version().is_none())
        {
            ui.label(l.text(
                "原稿已不可直接開啟，請重新載入已存 Table",
                "Original draft unavailable; reopen a saved Table",
            ));
        }
        let mut unload = false;
        let mut remap = false;
        ui.horizontal_wrapped(|ui| {
            unload = ui.button(l.text("卸載", "Unload")).clicked();
            remap = ui
                .button(l.text("重新核對排列", "Confirm layout again"))
                .clicked();
        });
        if unload {
            self.applied.remove(&target.key());
            self.cache = None;
            return;
        }
        if remap {
            let mut definition = b.definition.clone();
            definition.selected = b.chosen.clone();
            let layouts = b.prepared.layouts.clone();
            self.begin(target, definition, &layouts, Entry::Remap);
            return;
        }
        if !b.target.same_layout(target) {
            ui.label(l.text(
                "BIN 位置可能已變更，請重新核對排列",
                "BIN positions may have changed; confirm layout again",
            ));
            return;
        }
        let prev_filter = b.filter.clone();
        ui.add(
            egui::TextEdit::singleline(&mut b.filter)
                .hint_text(l.text("篩選功能", "Filter features")),
        );
        if b.filter != prev_filter {
            b.page = 0;
            b.intent_revision = b.intent_revision.wrapping_add(1);
        }
        if let Some((byte, bit)) = &mut b.reverse {
            let previous_bit = *bit;
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("Byte 0x{byte:X}"));
                if ui
                    .selectable_label(bit.is_none(), l.text("全部 Bit", "All bits"))
                    .clicked()
                {
                    *bit = None;
                }
                for n in 0..8 {
                    if ui
                        .selectable_label(*bit == Some(n), format!("Bit {n}"))
                        .clicked()
                    {
                        *bit = Some(n);
                    }
                }
            });
            if *bit != previous_bit {
                b.page = 0;
                b.intent_revision = b.intent_revision.wrapping_add(1);
            }
            if ui
                .button(l.text("清除 Byte 篩選", "Clear byte filter"))
                .clicked()
            {
                b.reverse = None;
                b.page = 0;
                b.intent_revision = b.intent_revision.wrapping_add(1);
            } else if !b
                .prepared
                .index
                .reverse(*byte, *bit)
                .any(|(id, _)| Some(id) == b.chosen.as_deref())
            {
                b.chosen = b
                    .prepared
                    .index
                    .reverse(*byte, *bit)
                    .next()
                    .map(|(id, _)| id.to_owned());
                b.source = Some(*byte);
                b.intent_revision = b.intent_revision.wrapping_add(1);
            }
        }
        let filter = b.filter.trim().to_lowercase();
        let features = &b.definition.table.features;
        // Read the sparse reverse index once per query, not once per feature.
        let hits = b.reverse.map(|(byte, bit)| {
            b.prepared
                .index
                .reverse(byte, bit)
                .map(|(id, _)| id)
                .collect::<BTreeSet<_>>()
        });
        let matches = |f: &&opt::Feature| {
            f.name.to_lowercase().contains(&filter)
                && hits.as_ref().is_none_or(|ids| ids.contains(f.id.as_str()))
        };
        let count = features.iter().filter(matches).count();
        let pages = count.div_ceil(PAGE).max(1);
        b.page = b.page.min(pages - 1);
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(b.page > 0, egui::Button::new("◀")).clicked() {
                b.page -= 1;
            }
            ui.label(format!("{} / {} · {}", b.page + 1, pages, count));
            if ui
                .add_enabled(b.page + 1 < pages, egui::Button::new("▶"))
                .clicked()
            {
                b.page += 1;
            }
        });
        let visible = features
            .iter()
            .filter(matches)
            .skip(b.page * PAGE)
            .take(PAGE)
            .collect::<Vec<_>>();
        // A hidden feature is not a valid action target. The first row of a
        // new nonempty page is a preview only; no result clears the preview.
        if !visible.iter().any(|f| Some(&f.id) == b.chosen.as_ref())
            && choose_preview(
                &mut b.chosen,
                &mut b.source,
                &mut b.intent_revision,
                visible.first().map(|f| f.id.as_str()),
            )
        {
            ui.ctx().request_repaint();
        }
        let tab = target.tab(ws).unwrap();
        let selection = target.selection(ws).unwrap_or_default();
        let mut requested = Vec::<ReadUnit>::new();
        if !tab.can_edit() {
            for f in visible
                .iter()
                .copied()
                .chain(features.iter().filter(|f| Some(&f.id) == b.chosen.as_ref()))
            {
                if let Ok(e) = b.prepared.index.evaluate(&f.id, |_| None, &|| false) {
                    for unit in e.units.into_iter().filter_map(|u| u.unit) {
                        if unit.offset.checked_add(u64::from(unit.bytes)).is_some()
                            && !requested.contains(&unit)
                            && requested.len() < 8192
                        {
                            requested.push(unit);
                        }
                    }
                }
            }
        }
        let cache = self
            .cache
            .as_ref()
            .filter(|c| c.target == target && Arc::ptr_eq(&c.index, &b.prepared.index));
        let mut locate = None::<String>;
        if count == 0 {
            ui.label(l.text("沒有對應功能", "No matching features"));
        }
        egui::ScrollArea::vertical()
            .id_salt("option-panel-feature-list")
            .max_height((ui.available_height() * 0.55).max(100.))
            .show(ui, |ui| {
                let mut rows = Vec::with_capacity(visible.len());
                for f in visible.iter().copied() {
                    let e = value_for(&b.prepared.index, &f.id, tab, cache);
                    let label = format!("{} · {}", f.name, result_text(l, e.as_ref(), f));
                    let row = ui
                        .push_id((target, b.generation, selection, &f.id), |ui| {
                            ui.selectable_label(b.chosen.as_ref() == Some(&f.id), label)
                        })
                        .inner;
                    if row.clicked_by(egui::PointerButton::Primary) || row.double_clicked() {
                        row.request_focus();
                        let previous = b.last_row_click.as_ref().is_some_and(
                            |(t, prior_selection, id, revision)| {
                                *t == target
                                    && *prior_selection == selection
                                    && *id == f.id
                                    && *revision == b.intent_revision
                            },
                        );
                        if choose_preview(
                            &mut b.chosen,
                            &mut b.source,
                            &mut b.intent_revision,
                            Some(&f.id),
                        ) {
                            ui.ctx().request_repaint();
                        }
                        if row.double_clicked() && previous {
                            locate = Some(f.id.clone());
                        }
                        b.last_row_click =
                            Some((target, selection, f.id.clone(), b.intent_revision));
                    }
                    rows.push(row);
                    for s in &f.segments {
                        ui.small(format!(
                            "{} {} {:?}",
                            s.space,
                            s.address.as_deref().unwrap_or("?"),
                            s.source_bits
                        ));
                    }
                }

                // Resolve keyboard actions once, from the actual focused row.
                // Tab and Shift+Tab may move the focus without clicking it.
                // Arrow keys explicitly hand focus to the same new preview.
                if ui.is_enabled()
                    && let Some(i) = rows.iter().position(egui::Response::has_focus)
                    && ui.input(|i| {
                        i.focused && !i.events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
                    })
                {
                    let (n, moved, enter) = ui.input_mut(|input| {
                        let step = if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                            Some(i.saturating_sub(1))
                        } else if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                            Some((i + 1).min(rows.len() - 1))
                        } else {
                            None
                        };
                        // A packed traversal/click plus Enter must not use an
                        // old focus or a new widget from partial input.
                        let enter = input.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                        (
                            step.unwrap_or(i),
                            step.is_some(),
                            enter
                                && !input.key_pressed(egui::Key::Tab)
                                && !input.pointer.any_pressed()
                                && !input.pointer.any_released(),
                        )
                    });
                    if moved {
                        // Like the ordinary grid, prevent egui's pending
                        // directional focus traversal from also moving
                        // from the explicitly focused destination.
                        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                        rows[n].request_focus();
                        if n != i {
                            rows[n].scroll_to_me(None);
                        }
                    }
                    ui.memory_mut(|m| {
                        m.set_focus_lock_filter(
                            rows[n].id,
                            egui::EventFilter {
                                vertical_arrows: true,
                                ..Default::default()
                            },
                        );
                    });
                    if choose_preview(
                        &mut b.chosen,
                        &mut b.source,
                        &mut b.intent_revision,
                        Some(&visible[n].id),
                    ) {
                        ui.ctx().request_repaint();
                    }
                    if enter {
                        locate = Some(visible[n].id.clone());
                    }
                }
            });
        ui.separator();
        if let Some(f) = visible
            .iter()
            .copied()
            .find(|f| Some(&f.id) == b.chosen.as_ref())
        {
            ui.strong(&f.name);
            ui.label(&f.description);
            let e = value_for(&b.prepared.index, &f.id, tab, cache);
            ui.label(result_text(l, e.as_ref(), f));
            for (key, value) in &f.extra {
                ui.label(format!("{key}: {value}"));
            }
            if let Some(e) = e {
                if let Some(v) = &e.value {
                    if let Some(option) = v
                        .active
                        .as_ref()
                        .and_then(|id| f.options.iter().find(|o| &o.id == id))
                    {
                        ui.strong(&option.name);
                        if !option.description.is_empty() {
                            ui.label(&option.description);
                        }
                        for (key, value) in &option.extra {
                            ui.label(format!("{key}: {value}"));
                        }
                    }
                    for id in &v.pending {
                        if let Some(r) = b.definition.table.reviews.iter().find(|r| &r.id == id) {
                            let label = match &r.candidate {
                                Some(opt::Candidate::Option(c)) => c.name.as_str(),
                                _ => r.reason.as_str(),
                            };
                            ui.label(format!(
                                "{}: {}",
                                l.text("待確認候選", "Pending candidate"),
                                label
                            ));
                        }
                    }
                }
                for u in &e.units {
                    if let Some(unit) = u.unit {
                        let label = format!(
                            "{} {} → Byte 0x{:X} +{}",
                            u.address.space, u.address.address, unit.offset, unit.bytes
                        );
                        if target.comparison.is_some() && u.unavailable.is_some() {
                            ui.label(format!(
                                "{label} · {}",
                                l.text("儲存單位未完整讀取", "Incomplete storage unit")
                            ));
                        } else {
                            ui.label(label);
                        }
                    } else {
                        ui.label(l.text("未映射", "Unmapped"));
                    }
                }
                if b.prepared.index.feature_sources(&f.id).nth(128).is_some() {
                    ui.label(l.text("僅顯示前 128 個來源位元", "Showing first 128 source bits"));
                }
                let mut sources = BTreeMap::<u64, u8>::new();
                for s in b.prepared.index.feature_sources(&f.id) {
                    *sources.entry(s.byte).or_default() |= 1 << s.bit;
                }
                let selected = b
                    .source
                    .filter(|byte| sources.contains_key(byte))
                    .or_else(|| sources.keys().next().copied());
                ui.label(l.text("實體來源（青色標線）", "Physical sources (teal lines)"));
                for (&byte, &mask) in &sources {
                    let bits = bit_label(mask);
                    if ui
                        .push_id((target, b.generation, selection, &f.id, byte), |ui| {
                            ui.selectable_label(
                                selected == Some(byte),
                                if target.comparison.is_some() {
                                    if let Some(aligned) =
                                        target.aligned(byte).filter(|_| tab.position.contains(byte))
                                    {
                                        format!("Byte 0x{byte:X} [{bits}] → 0x{aligned:X}")
                                    } else {
                                        format!(
                                            "Byte 0x{byte:X} [{bits}] · {}",
                                            l.text("來源不存在", "Source absent")
                                        )
                                    }
                                } else if tab.position.unit.bytes() == 1 {
                                    format!("Byte 0x{byte:X} [{bits}]")
                                } else {
                                    format!(
                                        "{} [{bits}]",
                                        crate::app::bookmarks::position_label(
                                            tab.position.unit,
                                            byte,
                                            l
                                        )
                                    )
                                },
                            )
                        })
                        .inner
                        .clicked()
                    {
                        b.source = Some(byte);
                        b.intent_revision = b.intent_revision.wrapping_add(1);
                    }
                }
                let selected = b
                    .source
                    .filter(|byte| sources.contains_key(byte))
                    .or_else(|| sources.keys().next().copied());
                if let Some(byte) = selected {
                    let origin = ByteIntent {
                        target,
                        generation: b.generation,
                        selection,
                        source_epoch: tab.bookmark_epoch(),
                        byte,
                    };
                    let location = Location {
                        origin,
                        revision: b.intent_revision,
                        feature: f.id.clone(),
                        mask: sources[&byte],
                    };
                    let ready = ui.is_enabled() && actions_allowed && location_ready(&e);
                    ui.push_id(&location, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(ready, egui::Button::new(l.text("定位", "Locate")))
                                .clicked()
                                || (ready && locate.as_deref() == Some(f.id.as_str()))
                            {
                                self.requested = Some((location.clone(), false));
                            }
                            if target.comparison.is_none()
                                && ui
                                    .add_enabled(
                                        ready,
                                        egui::Button::new(
                                            l.text("新增 Byte 書籤", "Add Byte bookmark"),
                                        ),
                                    )
                                    .clicked()
                            {
                                self.requested = Some((location.clone(), true));
                            }
                        });
                    });
                }
                for s in b.prepared.index.feature_sources(&f.id).take(128) {
                    let v = if tab.can_edit() {
                        match tab.cell(s.byte) {
                            Cell::Data(v) => Some(v),
                            _ => None,
                        }
                    } else {
                        cache.and_then(|c| {
                            c.values.iter().find_map(|(u, v)| {
                                let i = s.byte.checked_sub(u.offset)?;
                                v.as_ref()?.get(usize::try_from(i).ok()?).copied()
                            })
                        })
                    };
                    ui.monospace(format!(
                        "Byte 0x{:X} [{}] · {}",
                        s.byte,
                        s.bit,
                        v.map(|v| format!("{v:08b}"))
                            .unwrap_or_else(|| "????????".into())
                    ));
                }
            }
        }
        if self
            .read_cancelled
            .as_ref()
            .is_some_and(|(t, u)| *t != target || u != &requested)
        {
            self.read_cancelled = None;
        }
        if self.read_cancelled.is_some() && ui.button(l.text("重新讀取", "Retry read")).clicked()
        {
            self.read_cancelled = None;
        }
        let need_read = self.read_cancelled.is_none()
            && !requested.is_empty()
            && cache.is_none_or(|c| {
                requested
                    .iter()
                    .any(|u| !c.values.iter().any(|(key, _)| key == u))
            });
        if need_read && self.reading.is_none() && ws.table_ready() {
            let index = b.prepared.index.clone();
            let units = requested
                .into_iter()
                .filter(|u| u.offset.checked_add(u64::from(u.bytes)).is_some())
                .collect::<Vec<_>>();
            let ranges = units
                .iter()
                .filter_map(|u| ByteRange::from_len(u.offset, u64::from(u.bytes)).ok())
                .collect();
            if let Ok(job) = ws.option_read(ui.ctx(), target.id, ranges) {
                self.reading = Some(Reading {
                    target,
                    index,
                    units,
                    job,
                });
            }
        }
        if let Some(r) = &self.reading {
            ui.spinner();
            if ui.button(l.text("取消讀取", "Cancel read")).clicked() {
                r.job.cancel();
                self.cache = None;
                self.read_cancelled = Some((r.target, r.units.clone()));
            }
        }
    }
}
impl App {
    pub(in crate::app) fn refresh_option_protection(&mut self) {
        self.ws.option_files.clear();
        self.ws.option_pending_paths.clear();
        self.ws.option_retained = Panel::retained(&self.option_panel.applied).0;
        for definition in self
            .option_panel
            .applied
            .values()
            .map(|b| &b.definition)
            .chain(self.option_panel.draft.iter().map(|d| &d.definition))
        {
            let file = &definition.file;
            if let Some(v) = &definition.version {
                self.ws.option_files.push((file.owner(), v.clone()));
            }
            if let Some(v) = file.version() {
                self.ws.option_files.push((file.owner(), v));
            }
            if let Some((path, _)) = file.pending() {
                self.ws
                    .option_pending_paths
                    .push((file.owner(), path.to_owned()));
            }
        }
        for editor in self.table.iter().chain(self.parked_table.iter()) {
            if let Some(v) = editor.file.version() {
                self.ws.option_files.push((editor.file.owner(), v));
            }
            if let Some((path, _)) = editor.file.pending() {
                self.ws
                    .option_pending_paths
                    .push((editor.file.owner(), path.to_owned()));
            }
            if let Some(copy) = &editor.copy_pending
                && let Some((path, _)) = copy.pending()
            {
                self.ws
                    .option_pending_paths
                    .push((copy.owner(), path.to_owned()));
            }
        }
    }
    pub(in crate::app) fn option_navigation_dialog(
        &mut self,
        ctx: &egui::Context,
        escape: bool,
    ) -> bool {
        let Some((location, mut name)) = self.option_panel.bookmark.take() else {
            return false;
        };
        let valid = !self.ws.comparison_active()
            && location.origin.target.comparison.is_none()
            && self.option_panel.validate_location(&self.ws, &location)
            && self.bookmark_target().is_some();
        if !valid {
            self.ws.record_failure(msg!(
                "Option 書籤目標已變更",
                "Option bookmark target changed"
            ));
            return true;
        }
        let t = self.ws.active_tab().unwrap();
        let byte = location.origin.byte;
        let id = t.id;
        let path = t.path.clone();
        let l = self.ws.lang;
        let existing = self
            .ws
            .bookmarks
            .marks(id, path.as_deref())
            .and_then(|m| m.get(&byte));
        let mut close = escape;
        let mut accept = false;
        egui::Modal::new(egui::Id::unique(("option-bookmark", &location))).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 430.));
            ui.heading(l.text("新增 Byte 書籤", "Add Byte bookmark"));
            ui.label(t.name().get(l));
            if let Some(path) = &path {
                crate::app::details::location(ui, l, path);
            }
            ui.label(format!("Byte 0x{byte:X} [{}]", bit_label(location.mask)));
            ui.label(l.text("名稱", "Name"));
            if let Some(original) = existing {
                ui.label(if original.is_empty() {
                    l.text("未命名書籤", "Unnamed bookmark")
                } else {
                    original.as_str()
                });
                ui.label(l.text(
                    "此位置已有書籤，保留原項",
                    "A bookmark already exists; the original is preserved",
                ));
            } else {
                ui.text_edit_singleline(&mut name);
            }
            if ui.button(l.text("取消", "Cancel")).clicked() {
                close = true;
            }
            if ui
                .add_enabled(
                    existing.is_none() && crate::layout::bookmarks::clean_name(&name).is_some(),
                    egui::Button::new(l.text("確認新增", "Confirm add")),
                )
                .clicked()
            {
                accept = true;
            }
        });
        if accept && !close && !self.ime && self.option_panel.validate_location(&self.ws, &location)
        {
            if let Err(error) = self.ws.verify_option_source(id) {
                self.option_panel
                    .source_failed(&mut self.ws, location.origin.target, error);
                return true;
            }
            if !self
                .ws
                .bookmarks
                .marks(id, path.as_deref())
                .is_some_and(|m| m.contains_key(&byte))
                && let Some(name) = crate::layout::bookmarks::clean_name(&name)
            {
                self.ws.bookmarks.set(id, path.as_deref(), byte, Some(name));
                self.ws.bookmarks.tick(ctx);
            }
            close = true;
        }
        if !close {
            self.option_panel.bookmark = Some((location, name));
        }
        true
    }
    fn option_actions_allowed(&self, ctx: &egui::Context) -> bool {
        !self.modal()
            && !self.ime
            && self.grid.draft.is_none()
            && !egui::Popup::is_any_open(ctx)
            && ctx
                .input(|i| i.focused && !i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
            && if self.ws.comparison_active() {
                self.compare_pointer_allowed() && Target::current(&self.ws).is_some()
            } else {
                self.bookmark_target().is_some()
            }
    }
    fn focus_option_location(&mut self, ctx: &egui::Context, grid: egui::Id) {
        // The right panel renders after the grid. Hand off actual keyboard
        // ownership now, before the next frame processes its first event;
        // keep the normal redraw focus request and directional lock.
        self.focus_grid = true;
        ctx.memory_mut(|m| {
            m.request_focus(grid);
            m.set_focus_lock_filter(
                grid,
                egui::EventFilter {
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                    ..Default::default()
                },
            );
        });
    }
    fn execute_option_navigation(&mut self, ctx: &egui::Context) {
        let Some((location, bookmark)) = self.option_panel.requested.take() else {
            return;
        };
        if (bookmark
            && (self.ws.comparison_active() || location.origin.target.comparison.is_some()))
            || !self.option_actions_allowed(ctx)
            || !self.option_panel.validate_location(&self.ws, &location)
        {
            return;
        }
        if let Err(error) = self.ws.verify_option_source(location.origin.target.id) {
            self.option_panel
                .source_failed(&mut self.ws, location.origin.target, error);
            return;
        }
        if bookmark {
            let b = &self.option_panel.applied[&location.origin.target.key()];
            let name = b
                .definition
                .table
                .features
                .iter()
                .find(|f| f.id == location.feature)
                .map(|f| f.name.clone())
                .unwrap_or_default();
            self.option_panel.bookmark = Some((location, name));
        } else if let Some(target) = location.origin.target.comparison {
            if let Some(byte) = location.origin.target.aligned(location.origin.byte)
                && let Some(c) = self.ws.comparison.as_mut()
                && c.page_id == target.page
                && c.view.side == target.side
            {
                let prior = (
                    c.view.selection_epoch,
                    c.view.manual_epoch,
                    c.view.location_epoch,
                );
                if c.view.choose(byte, false) {
                    let selection = c.view.selection_epoch;
                    self.option_panel
                        .applied
                        .get_mut(&location.origin.target.key())
                        .unwrap()
                        .observed = selection;
                    self.ws.compare_changed_manually(prior.0, prior.1, prior.2);
                    self.focus_option_location(ctx, crate::compare_grid::grid_id(target.side));
                }
            }
        } else if self.bookmark_jump(location.origin.byte) {
            let t = self.ws.active_tab().unwrap();
            self.option_panel
                .applied
                .get_mut(&location.origin.target.key())
                .unwrap()
                .observed = t.position.selection_revision();
            self.focus_option_location(ctx, crate::grid::grid_id());
        }
        ctx.request_repaint();
    }
    pub(in crate::app) fn option_panel_frame(&mut self, ctx: &egui::Context) {
        let escape = self.fresh_escape(ctx) && !egui::Popup::is_any_open(ctx);
        self.option_panel_frame_with_escape(ctx, escape);
    }
    pub(in crate::app) fn option_panel_frame_with_escape(
        &mut self,
        ctx: &egui::Context,
        comparison_escape: bool,
    ) {
        // Cancel before taking a native result or admitting a retained one.
        // If the picker owned this Escape, it cannot also close a draft.
        let comparison_escape =
            comparison_escape && !self.option_panel.withdraw_comparison_picker();
        self.option_panel.poll(&mut self.ws, ctx);
        let had_draft = self.option_panel.draft.is_some();
        let from_editor = self.option_panel.confirm_ui(
            &mut self.ws,
            ctx,
            self.table.as_deref().or(self.parked_table.as_deref()),
            comparison_escape,
        );
        // A waiting cancellation (including a held button's release or
        // Escape in the delivery frame) takes precedence over admission.
        self.option_panel.admit_comparison_picker(&mut self.ws, ctx);
        if had_draft
            && self.option_panel.draft.is_none()
            && self.ws.comparison_active()
            && self.option_panel.tab
        {
            self.comparison_ui.dock_choice = crate::app::compare_layout::Aux::Inspector;
        }
        if from_editor && self.table.is_some() && self.option_panel.draft.is_none() {
            self.parked_table = self.table.take();
            self.inspecting = true;
            self.ime = false;
            self.focus_grid = true;
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            ctx.request_repaint();
        } else if had_draft && self.option_panel.draft.is_none() && self.option_panel.tab {
            self.inspecting = true;
        }
    }
    pub(in crate::app) fn draw_option_panel(&mut self, ui: &mut egui::Ui) {
        self.help.see_surface(
            help::Surface::OptionPanel,
            self.ws.active,
            self.ws.tab_revision(),
            ui.ctx(),
            (ui.max_rect().intersect(ui.clip_rect()), ui.layer_id()),
            ui.is_enabled(),
        );
        let mut open_editor = false;
        let actions_allowed = self.option_actions_allowed(ui.ctx());
        egui::ScrollArea::vertical()
            .id_salt("option-panel")
            .max_height(ui.available_height())
            .min_scrolled_height(0.)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.option_panel.rows(
                    ui,
                    &mut self.ws,
                    self.parked_table.as_deref(),
                    actions_allowed,
                );
                open_editor = ui
                    .button(self.ws.lang.text("回到製作視窗", "Open Table editor"))
                    .clicked();
            });
        self.execute_option_navigation(ui.ctx());
        if open_editor {
            let loaded = Target::active_key(&self.ws)
                .and_then(|key| self.option_panel.applied.get(&key))
                .map(|a| a.definition.file.clone());
            let had_parked = self.parked_table.is_some();
            self.start_table(ui.ctx());
            if let Some(file) = loaded
                && let Some(editor) = &mut self.table
            {
                if had_parked {
                    if editor.file.owner() != file.owner() {
                        editor.message = Some(msg!(
                            "先處理已開啟的另一份 Table 草稿",
                            "Another Table draft is open; finish it first"
                        ));
                    }
                } else if file.saved().is_some()
                    && file.pending().is_none()
                    && file.version().is_some()
                {
                    editor.file = file;
                    editor.start(
                        &mut self.ws,
                        ui.ctx(),
                        Work::File(Request::Reopen(History::default().revision())),
                    );
                } else {
                    editor.message = Some(msg!(
                        "原稿已不可直接開啟，請開啟已存 Table",
                        "Original draft unavailable; open a saved Table"
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
impl Panel {
    // Replace only the OS picker boundary; poll and all admission checks are
    // the real application paths.
    pub(in crate::app) fn test_pick(
        &mut self,
        ws: &Workspace,
    ) -> std::sync::mpsc::Sender<Option<PathBuf>> {
        let target = Target::current(ws).unwrap();
        assert!(self.picker.is_none());
        let (send, recv) = std::sync::mpsc::channel();
        self.picker = Some((
            target,
            std::thread::spawn(move || recv.recv().unwrap_or(None)),
        ));
        self.picker_ignored = false;
        self.message = None;
        send
    }
    pub(in crate::app) fn test_picker_ready(&self) -> bool {
        self.picker.as_ref().is_some_and(|(_, p)| p.is_finished())
    }
    pub(in crate::app) fn test_current_draft(&self, ws: &Workspace) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| Target::current(ws) == Some(d.target))
    }
    pub(in crate::app) fn test_load(
        &mut self,
        ws: &mut Workspace,
        ctx: &egui::Context,
        path: PathBuf,
    ) {
        if let Some(target) = Target::current(ws) {
            self.open_path(ws, ctx, target, path);
        }
    }
    pub(in crate::app) fn test_file_start(&mut self, start: &str) {
        self.draft.as_mut().unwrap().form.rows[0].file = start.to_owned();
    }
    pub(in crate::app) fn test_draft(&self) -> bool {
        self.draft.is_some()
    }
    pub(in crate::app) fn test_prepared(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.prepared.is_some())
    }
    pub(in crate::app) fn test_value(&self, ws: &Workspace, id: &str) -> Option<String> {
        let target = Target::current(ws)?;
        let b = self.applied.get(&target.key())?;
        if !b.target.same_layout(target) {
            return None;
        }
        let cache = self
            .cache
            .as_ref()
            .filter(|c| c.target == target && Arc::ptr_eq(&c.index, &b.prepared.index));
        value_for(&b.prepared.index, id, target.tab(ws)?, cache)?
            .value
            .map(|v| v.bits)
    }
    pub(in crate::app) fn test_chosen(&self, ws: &Workspace) -> Option<&str> {
        self.applied
            .get(&Target::active_key(ws)?)?
            .chosen
            .as_deref()
    }
    pub(in crate::app) fn test_count(&self) -> usize {
        self.applied.len()
    }
    pub(in crate::app) fn test_retained(&self) -> usize {
        Self::retained(&self.applied).0
    }
}

#[cfg(test)]
impl Editor {
    pub(in crate::app) fn test_suggestion_start(&mut self, start: &str) {
        self.layout_editor.as_mut().unwrap().rows[0].file = start.into();
    }
    pub(in crate::app) fn test_suggestion_count(&self) -> usize {
        self.table.as_ref().unwrap().layouts.len()
    }
}
#[cfg(test)]
impl Panel {
    pub(in crate::app) fn test_message(&self, l: Lang) -> Option<&str> {
        self.message.as_ref().map(|m| m.get(l))
    }
    pub(in crate::app) fn test_limit(&mut self, limit: usize) {
        self.budget_override = Some(limit);
    }
    pub(in crate::app) fn test_loading(&self) -> bool {
        self.opening.is_some() || self.waiting_open.is_some()
    }
    pub(in crate::app) fn test_open_ready(&self) -> bool {
        self.opening
            .as_ref()
            .is_some_and(|(_, job)| job.ready_for_test())
    }
    pub(in crate::app) fn test_waiting(&self) -> bool {
        self.waiting_open.is_some() || self.waiting_preview
    }
    pub(in crate::app) fn test_preview_ready(&self, ws: &Workspace) -> bool {
        let Some(d) = &self.draft else {
            return false;
        };
        let Some(p) = &d.prepared else {
            return false;
        };
        d.target.tab(ws).is_some_and(|t| t.can_edit())
            || self
                .cache
                .as_ref()
                .is_some_and(|c| c.target == d.target && Arc::ptr_eq(&p.index, &c.index))
    }
}

#[cfg(test)]
impl Panel {
    pub(in crate::app) fn test_draft_error(&self) -> bool {
        self.draft.as_ref().is_some_and(|d| d.message.is_some())
    }
}
