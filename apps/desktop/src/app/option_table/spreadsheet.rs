//! A disposable extraction draft. Only a verified finished preview can replace
//! the editor document. No spreadsheet editing is performed.
use super::*;
use crate::workspace::option_table::stopped;
use bineditor_tool_core::safe_output::{FileVersion, Problem, Reservations};
use bineditor_tool_option_table::{extract as ex, workbook as book};
use egui::{Context, Ui};

type Outcome = Result<Update, Message>;
enum Update {
    Open(Arc<book::Workbook>, Vec<ex::Suggestion>),
    Inspect(ex::Inspection),
    Preview(
        ex::Request,
        ex::Preview,
        Option<Message>,
        Arc<book::Workbook>,
    ),
    Finished(Table, FileVersion),
    Template(
        opt::Template,
        FileVersion,
        Vec<ex::ColumnMatch>,
        Arc<ex::Inspection>,
    ),
    Mapping(Vec<opt::Assignment>, FileVersion, Arc<ex::Inspection>),
    Gray(Vec<book::Position>, Arc<ex::Inspection>),
}
#[derive(Clone, Copy)]
enum Picker {
    Template,
    SaveTemplate,
}

#[derive(Default)]
pub(super) struct Panel {
    book: Option<Arc<book::Workbook>>,
    suggestions: Vec<ex::Suggestion>,
    sheet: usize,
    header: u32,
    first_row: u32,
    last_row: u32,
    first_col: u32,
    last_col: u32,
    inspection: Option<Arc<ex::Inspection>>,
    input: Option<ex::Input>,
    inputs: Vec<ex::Input>,
    name: String,
    gray_fill: bool,
    gray_font: bool,
    preview: Option<(ex::Request, ex::Preview)>,
    permit: bool,
    feature_page: usize,
    review_page: usize,
    formula_page: usize,
    job: Option<Job<Outcome>>,
    waiting: Option<PathBuf>,
    picker: Option<(Picker, JoinHandle<Option<PathBuf>>)>,
    template: Option<(opt::Template, FileVersion, Vec<ex::ColumnMatch>)>,
    template_skip: Vec<u32>,
    message: Option<Message>,
    finished: Option<(Table, FileVersion)>,
    replacement_approved: bool,
    replacing_dirty: bool,
    cancel_panel: bool,
    pub(super) text_focus: Option<Id>,
    exit_requested: bool,
    template_file: Option<File>,
    grid_start: Option<book::Position>,
    grid_end: Option<book::Position>,
    gray_positions: Option<std::collections::BTreeSet<book::Position>>,
    correction_row: u32,
    correction_col: u32,
    correction: String,
    continuation: u32,
    pair_group: String,
    pair_targets: String,
}
fn issue(e: impl std::fmt::Debug) -> Message {
    let e = format!("{e:?}");
    msg!(
        "提取未完成：{e}。請檢查來源、選區或欄位後重試。",
        "Extraction not completed: {e}. Check the source, range or mapping and retry."
    )
}
fn workbook_issue(e: book::Failure) -> Message {
    match e {
        book::Failure::Cancelled => msg!("已取消讀取", "Reading cancelled"),
        book::Failure::Stale => msg!(
            "來源已變更，請返回後重新開啟",
            "Source changed. Return and reopen it."
        ),
        book::Failure::Limit(part) => msg!(
            "超出試算表讀取限制：{part}",
            "Workbook exceeds reading limit: {part}"
        ),
        book::Failure::Unsupported | book::Failure::Encrypted => msg!(
            "不支援此試算表格式或加密檔案",
            "Unsupported or encrypted workbook"
        ),
        book::Failure::Range => msg!("選取範圍無效或過大", "Range is invalid or too large"),
        other => issue(other),
    }
}
fn extract_issue(e: ex::Failure) -> Message {
    match e {
        ex::Failure::Cancelled => msg!("已取消提取", "Extraction cancelled"),
        ex::Failure::Stale => msg!(
            "來源或設定已變更，請重新預覽",
            "Source or settings changed; preview again"
        ),
        ex::Failure::Book(e) => workbook_issue(e),
        ex::Failure::At { area, cell, reason } => {
            let sheet = area.sheet + 1;
            let address = cell.a1();
            msg!(
                "工作表 {sheet}，儲存格 {address}：{reason}，請修正欄位或資料區。",
                "Sheet {sheet}, cell {address}: {reason}. Check the mapping or region."
            )
        }
        ex::Failure::Invalid("required roles") => msg!(
            "必須指派位址、位元、名稱、值及選項；合併資料欄須替代值與選項。",
            "Assign Address, Bit, Name, Value and Option. A combined Data column replaces both Value and Option."
        ),
        ex::Failure::Limit(part) => {
            msg!("超出提取限制：{part}", "Extraction exceeds limit: {part}")
        }
        other => issue(other),
    }
}
fn verify_source(v: &FileVersion) -> Result<(), Message> {
    v.check().map_err(|e| match e {
        Problem::Changed => workbook_issue(book::Failure::Stale),
        other => issue(other),
    })
}
fn template_changed() -> Message {
    msg!(
        "模板已變更，請重新開啟模板",
        "Template changed; reopen the template"
    )
}
fn verify_template(v: &FileVersion) -> Result<(), Message> {
    v.check().map_err(|e| match e {
        Problem::Changed => template_changed(),
        other => {
            let e = format!("{other:?}");
            msg!(
                "無法核對模板：{e}，請重新開啟模板",
                "Could not verify template: {e}. Reopen the template."
            )
        }
    })
}
fn role_label(l: Lang, role: &opt::Role) -> &str {
    match role {
        opt::Role::Address => l.text("位址", "Address"),
        opt::Role::Bit => l.text("位元", "Bit"),
        opt::Role::Name => l.text("名稱", "Name"),
        opt::Role::Value => l.text("值", "Value"),
        opt::Role::Option => l.text("選項", "Option"),
        opt::Role::Description => l.text("說明", "Description"),
        opt::Role::Custom(_) => l.text("自訂", "Custom"),
    }
}
fn radix(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, r: &mut opt::Radix) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(format!("{r:?}"))
        .show_ui(ui, |ui| {
            for item in [
                opt::Radix::Auto,
                opt::Radix::Binary,
                opt::Radix::Decimal,
                opt::Radix::Hex,
            ] {
                ui.selectable_value(r, item.clone(), format!("{item:?}"));
            }
        });
}
impl Panel {
    fn launch(
        &mut self,
        ws: &mut Workspace,
        ctx: &Context,
        run: impl FnOnce(&dyn Fn() -> bool) -> Outcome + Send + 'static,
    ) {
        self.message = None;
        match ws.table_edit(ctx, run) {
            Ok(j) => self.job = Some(j),
            Err(e) => self.message = Some(e),
        }
    }
    pub(super) fn open(&mut self, ws: &mut Workspace, ctx: &Context, path: PathBuf) {
        if !ws.table_ready() {
            self.waiting = Some(path);
            return;
        }
        self.launch(ws, ctx, move |cancel| {
            let b = book::Workbook::open(
                &path,
                book::Limits::default(),
                &mut Reservations::default(),
                &|_| cancel(),
            )
            .map_err(workbook_issue)?;
            let choices = ex::suggest(&b, &|_| cancel()).map_err(extract_issue)?;
            Ok(Update::Open(Arc::new(b), choices))
        });
    }
    fn set_area(&mut self, area: ex::Area) {
        self.sheet = area.sheet;
        self.header = area.header.unwrap_or(0);
        self.first_row = area.range.first.row;
        self.last_row = area.range.last.row;
        self.first_col = area.range.first.col;
        self.last_col = area.range.last.col;
    }
    fn invalidate(&mut self) {
        self.replacement_approved = false;
        self.preview = None;
        self.finished = None;
        self.permit = false;
        self.feature_page = 0;
        self.review_page = 0;
        self.formula_page = 0;
    }
    fn reset_area(&mut self) {
        self.inspection = None;
        self.input = None;
        self.gray_positions = None;
        self.gray_fill = false;
        self.gray_font = false;
        self.grid_start = None;
        self.grid_end = None;
        self.template = None;
        self.template_skip.clear();
        self.invalidate();
    }
    fn area(&self) -> book::Result<ex::Area> {
        Ok(ex::Area {
            sheet: self.sheet,
            header: (self.header != 0).then_some(self.header),
            range: book::Rect::new(self.first_row, self.first_col, self.last_row, self.last_col)?,
        })
    }
    fn analyze(&mut self, ws: &mut Workspace, ctx: &Context) {
        let Some(b) = self.book.clone() else { return };
        let area = match self.area() {
            Ok(a) => a,
            Err(e) => {
                self.message = Some(issue(e));
                return;
            }
        };
        self.reset_area();
        self.launch(ws, ctx, move |cancel| {
            Ok(Update::Inspect(
                ex::inspect(&b, area, &|_| cancel()).map_err(extract_issue)?,
            ))
        });
    }
    fn preview(&mut self, ws: &mut Workspace, ctx: &Context) {
        let Some(b) = self.book.clone() else { return };
        let mut inputs = self.inputs.clone();
        if let Some(i) = self.input.clone() {
            inputs.push(i)
        }
        let request = ex::Request::new(&self.name, inputs);
        self.invalidate();
        self.launch(ws, ctx, move |cancel| {
            let preview = ex::preview(&b, &request, &|_| cancel()).map_err(extract_issue)?;
            Ok(Update::Preview(request, preview, None, b))
        });
    }
    fn finish(&mut self, ws: &mut Workspace, ctx: &Context) {
        let Some(b) = self.book.clone() else { return };
        if !self.permit || (self.replacing_dirty && !self.replacement_approved) {
            return;
        }
        let Some((request, preview)) = self.preview.take() else {
            return;
        };
        self.permit = false;
        self.launch(ws, ctx, move |cancel| {
            let table = preview
                .finish(&b, &request, |_| true, &|_| cancel())
                .map_err(extract_issue)?;
            Ok(Update::Finished(table, b.version().clone()))
        });
    }
    fn resolve(&mut self, ws: &mut Workspace, ctx: &Context, id: String, d: opt::Decision) {
        let Some(b) = self.book.clone() else {
            return;
        };
        let Some((r, mut p)) = self.preview.take() else {
            return;
        };
        self.permit = false;
        self.launch(ws, ctx, move |cancel| {
            let warning = p.resolve(&id, d, &|_| cancel()).err().map(extract_issue);
            Ok(Update::Preview(r, p, warning, b))
        });
    }
    fn poll(&mut self, ws: &mut Workspace, ctx: &Context) {
        if self.waiting.is_some() && ws.table_ready() {
            let p = self.waiting.take().unwrap();
            self.open(ws, ctx, p);
        }
        if self.picker.as_ref().is_some_and(|(_, h)| h.is_finished()) {
            let (kind, h) = self.picker.take().unwrap();
            let picked = h.join();
            if picked.is_err() {
                self.message = Some(issue("file picker stopped unexpectedly"));
                self.exit_requested = false;
            }
            if let Ok(Some(path)) = picked
                && !self.cancel_panel
            {
                match kind {
                    Picker::Template => {
                        if let Some(i) = self.inspection.clone() {
                            self.launch(ws, ctx, move |cancel| {
                                let (bytes, v) =
                                    FileVersion::read(&path, opt::Codec::default().bytes, cancel)
                                        .map_err(issue)?;
                                let opt::Document::Template(t) = opt::Codec::default()
                                    .read(&bytes, opt::Kind::ParseTemplate, cancel)
                                    .map_err(issue)?
                                else {
                                    return Err(issue("template kind"));
                                };
                                let changes =
                                    i.compare(&t, &|_| cancel()).map_err(extract_issue)?;
                                verify_template(&v)?;
                                Ok(Update::Template(t, v, changes, i))
                            });
                        }
                    }
                    Picker::SaveTemplate => {
                        if let (Some(b), Some(input)) = (&self.book, &self.input) {
                            match input.template(&self.name) {
                                Ok(t) => match ws.table_file(
                                    ctx,
                                    &File::extracted(b.version().clone()),
                                    None,
                                    Request::SaveTemplate(t, path),
                                ) {
                                    Ok(j) => self.job = Some(j),
                                    Err(e) => self.message = Some(e),
                                },
                                Err(e) => self.message = Some(issue(e)),
                            }
                        }
                    }
                }
            }
        }
        let Some(result) = self.job.as_mut().and_then(|j| j.poll(ws)) else {
            return;
        };
        self.job = None;
        if self.cancel_panel {
            match &result {
                Ok(Done::Saved(..) | Done::Checked(..)) => {}
                // Returning revokes read-only adoption, not an actual writer or
                // verification error. A cancelled job has a distinct result.
                Err(e) if *e != stopped() => {
                    self.message = Some(e.clone());
                    self.exit_requested = false;
                    return;
                }
                _ => return,
            }
        }
        if let Ok(Done::Edit(Ok(update))) = &result
            && let Err(e) = self.check_update(update)
        {
            if matches!(update, Update::Mapping(..)) {
                self.template = None;
                self.template_skip.clear();
            }
            if matches!(update, Update::Gray(..)) {
                self.gray_fill = false;
                self.gray_font = false;
                self.gray_positions = None;
            }
            self.message = Some(e);
            return;
        }
        match result {
            Ok(Done::Edit(Ok(Update::Open(b, choices)))) => {
                self.book = Some(b);
                self.suggestions = choices;
                self.name = "Untitled".into();
                if let Some(a) = self.suggestions.first().map(|s| s.area) {
                    self.set_area(a)
                } else {
                    self.first_row = 1;
                    self.last_row = 20;
                    self.first_col = 1;
                    self.last_col = 8;
                }
            }
            Ok(Done::Edit(Ok(Update::Inspect(i)))) => {
                self.input = Some(ex::Input::new(
                    i.area,
                    i.suggested.clone(),
                    opt::Space {
                        id: "default".into(),
                        unit: "address".into(),
                        valid_bits: 8,
                    },
                ));
                // A Data heading is ambiguous: it may be Value beside a separate
                // Option heading, or both fields in one column. Never select it
                // automatically over existing explicit assignments.
                self.inspection = Some(Arc::new(i));
                self.correction_row = self.first_row;
                self.correction_col = self.first_col;
            }
            Ok(Done::Edit(Ok(Update::Preview(r, p, warning, _)))) => {
                self.preview = Some((r, p));
                self.message = warning;
            }
            Ok(Done::Edit(Ok(Update::Finished(t, v)))) => self.finished = Some((t, v)),
            Ok(Done::Edit(Ok(Update::Template(t, v, c, _)))) => {
                self.template = Some((t, v, c));
                self.template_skip.clear();
            }
            Ok(Done::Edit(Ok(Update::Mapping(m, _, _)))) => {
                if let Some(i) = &mut self.input {
                    i.columns = m;
                    i.data_offset = None;
                }
                self.template = None;
                self.invalidate();
            }
            Ok(Done::Saved(file, result, m)) => {
                self.template_file = file.pending().is_some().then_some(file);
                self.message = Some(m);
                if result != SaveResult::Saved {
                    self.cancel_panel = false;
                    self.exit_requested = false;
                }
            }
            Ok(Done::Checked(_, revision)) => {
                self.template_file = None;
                self.message = Some(msg!(
                    "已核對模板第 {revision} 版",
                    "Template revision {revision} verified"
                ));
            }
            Ok(Done::Edit(Ok(Update::Gray(p, _)))) => {
                self.gray_positions = Some(p.into_iter().collect())
            }
            Ok(Done::Edit(Err(e))) | Err(e) => {
                self.message = Some(e);
                if self.gray_positions.is_none() {
                    self.gray_fill = false;
                    self.gray_font = false;
                }
            }
            _ => self.message = Some(issue("unexpected result")),
        }
    }
    // The active job locks the extraction controls. Recheck the exact inputs and
    // file versions when the completed read-only result is about to be admitted.
    // Saved/Checked are terminal transaction outcomes, not read-only previews.
    fn check_source(&self, v: &FileVersion) -> Result<(), Message> {
        if self.book.as_ref().is_none_or(|b| b.version() != v) {
            return Err(extract_issue(ex::Failure::Stale));
        }
        verify_source(v)
    }
    fn check_inspection(&self, i: &Arc<ex::Inspection>) -> Result<(), Message> {
        if !self
            .inspection
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, i))
            || self.input.as_ref().is_none_or(|input| input.area != i.area)
        {
            return Err(extract_issue(ex::Failure::Stale));
        }
        self.check_source(i.data.version())
    }
    fn check_update(&self, update: &Update) -> Result<(), Message> {
        let stale = || extract_issue(ex::Failure::Stale);
        match update {
            Update::Open(b, _) => verify_source(b.version()),
            Update::Inspect(i) => {
                if self.area().ok() != Some(i.area) {
                    return Err(stale());
                }
                self.check_source(i.data.version())
            }
            Update::Preview(r, _, _, b) => {
                if r.name != self.name
                    || !r
                        .inputs
                        .iter()
                        .eq(self.inputs.iter().chain(self.input.iter()))
                {
                    return Err(stale());
                }
                self.check_source(b.version())
            }
            Update::Finished(_, v) => self.check_source(v),
            Update::Template(_, v, _, i) | Update::Mapping(_, v, i) => {
                self.check_inspection(i)?;
                if matches!(update, Update::Mapping(..))
                    && self
                        .template
                        .as_ref()
                        .is_none_or(|(_, current, _)| current != v)
                {
                    return Err(template_changed());
                }
                verify_template(v)
            }
            Update::Gray(_, i) => self.check_inspection(i),
        }
    }
    fn picker(&mut self, ctx: &Context, kind: Picker) {
        let repaint = ctx.clone();
        match thread::Builder::new()
            .name("spreadsheet-template-picker".into())
            .spawn(move || {
                let p = rfd::FileDialog::new().add_filter("Option Table template", &["json"]);
                let result = match kind {
                    Picker::Template => p.pick_file(),
                    Picker::SaveTemplate => p.set_file_name("Table.bopt-template.json").save_file(),
                };
                repaint.request_repaint();
                result
            }) {
            Ok(h) => self.picker = Some((kind, h)),
            Err(e) => self.message = Some(issue(e)),
        }
    }
    fn busy(&self) -> bool {
        self.job.is_some() || self.picker.is_some() || self.waiting.is_some()
    }
    fn cancel(&mut self) {
        self.cancel_panel = true;
        self.waiting = None;
        if let Some(j) = &self.job {
            j.cancel();
        }
    }
    fn progress(&mut self, ui: &mut Ui, ws: &mut Workspace, l: Lang) {
        if let Some(j) = &self.job {
            if let Some(p) = j.prompt() {
                ui.label(l.text("確認覆寫模板？", "Overwrite template?"));
                ui.label(p.display().to_string());
                if let Some((before, after)) = j.template_changes() {
                    egui::ScrollArea::vertical()
                        .id_salt("template-overwrite-diff")
                        .max_height(220.)
                        .show(ui, |ui| {
                            ui.heading(l.text("舊模板", "Previous template"));
                            ui.monospace(before);
                            ui.heading(l.text("新模板", "Proposed template"));
                            ui.monospace(after);
                        });
                }
                if ui.button(l.text("確認覆寫", "Confirm overwrite")).clicked() {
                    j.answer(true)
                }
                if ui.button(l.text("拒絕", "Decline")).clicked() {
                    j.answer(false)
                }
            } else {
                ui.spinner();
                ui.label(l.text("處理中…", "Processing…"));
                if ui
                    .add_enabled(
                        j.cancellable(),
                        egui::Button::new(l.text("取消工作", "Cancel task")),
                    )
                    .clicked()
                {
                    j.cancel()
                }
            }
        } else if self.waiting.is_some() {
            ui.label(l.text("等候背景操作", "Waiting for background operation"));
            if let Some(id) = ws.incumbent()
                && ws.can_replace()
                && ui
                    .button(l.text("取消背景操作後繼續", "Cancel background task and continue"))
                    .clicked()
            {
                ws.cancel_for_table(id);
            }
            if ui.button(l.text("取消等候", "Stop waiting")).clicked() {
                self.waiting = None;
                self.cancel_panel = true
            }
        } else {
            ui.label(l.text("請完成檔案選擇", "Finish choosing a file"));
        }
    }
    fn draw(&mut self, ui: &mut Ui, ws: &mut Workspace, ctx: &Context, l: Lang) {
        if let Some(m) = &self.message {
            ui.label(m.get(l));
        }
        if let Some(f) = &self.template_file
            && !self.busy()
        {
            ui.label(l.text(
                "模板寫入結果未確認，請先核對",
                "Template output unconfirmed; verify first",
            ));
            if ui.button(l.text("核對結果", "Verify output")).clicked() {
                match ws.table_file(ctx, f, None, Request::Recheck) {
                    Ok(j) => self.job = Some(j),
                    Err(e) => self.message = Some(e),
                }
            }
            return;
        }
        if self.busy() {
            self.progress(ui, ws, l);
            return;
        }
        if self.finished.is_some() {
            return;
        }
        let Some(b) = self.book.clone() else { return };
        ui.label(b.version().path().display().to_string());
        ui.label(l.text(
            "只讀取儲存格；圖片與非儲存格物件不會提取。",
            "Cells only; pictures and non-cell objects are not extracted.",
        ));
        let before = (
            self.sheet,
            self.header,
            self.first_row,
            self.last_row,
            self.first_col,
            self.last_col,
        );
        ui.collapsing(l.text("建議資料區", "Suggested regions"), |ui| {
            let mut chosen = None;
            for s in &self.suggestions {
                let text = format!(
                    "{} {}:{}{} · {}:{}",
                    b.sheets()[s.area.sheet].name,
                    s.area.range.first.a1(),
                    s.area.range.last.a1(),
                    if s.truncated { " …" } else { "" },
                    s.sample.first.a1(),
                    s.sample.last.a1()
                );
                if ui.button(text).clicked() {
                    chosen = Some(s.area)
                }
            }
            if let Some(a) = chosen {
                self.set_area(a)
            }
        });
        egui::ComboBox::from_id_salt("sheet")
            .selected_text(b.sheets().get(self.sheet).map_or("", |s| s.name.as_str()))
            .show_ui(ui, |ui| {
                for (n, s) in b.sheets().iter().enumerate() {
                    ui.selectable_value(
                        &mut self.sheet,
                        n,
                        format!(
                            "{}{}",
                            s.name,
                            if s.hidden {
                                l.text("（隱藏）", " (hidden)")
                            } else {
                                ""
                            }
                        ),
                    );
                }
            });
        ui.horizontal_wrapped(|ui| {
            for (label, value, range) in [
                (
                    l.text("表頭（0 = 無）", "Header (0 = none)"),
                    &mut self.header,
                    0..=1048576,
                ),
                (
                    l.text("首列", "First row"),
                    &mut self.first_row,
                    1..=1048576,
                ),
                (l.text("末列", "Last row"), &mut self.last_row, 1..=1048576),
                (
                    l.text("首欄", "First column"),
                    &mut self.first_col,
                    1..=16384,
                ),
                (l.text("末欄", "Last column"), &mut self.last_col, 1..=16384),
            ] {
                ui.label(label);
                ui.add(egui::DragValue::new(value).range(range));
            }
        });
        if before
            != (
                self.sheet,
                self.header,
                self.first_row,
                self.last_row,
                self.first_col,
                self.last_col,
            )
        {
            self.reset_area()
        }
        if ui.button(l.text("核對選區", "Inspect range")).clicked() {
            self.analyze(ws, ctx);
            return;
        }
        if self.input.is_some() {
            self.mapping(ui, l);
            self.data_grid(ui, ws, ctx, l);
            if self.busy() || self.input.is_none() {
                return;
            }
            if ui
                .button(l.text("確認此區並選下一區", "Confirm region and select another"))
                .clicked()
            {
                if self.inputs.len() < 63 {
                    self.inputs.push(self.input.take().unwrap());
                    self.reset_area();
                    return;
                } else {
                    self.message = Some(issue("64 regions"))
                }
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(l.text("開啟模板…", "Open template…")).clicked() {
                    self.picker(ctx, Picker::Template)
                }
                if ui
                    .button(l.text("另存模板…", "Save template As…"))
                    .clicked()
                {
                    self.picker(ctx, Picker::SaveTemplate)
                }
            });
        }
        self.template_review(ui, ws, ctx, l);
        if self.busy() || self.template.is_some() {
            return;
        }
        ui.label(format!(
            "{} {}",
            self.inputs.len(),
            l.text("已確認資料區", "confirmed regions")
        ));
        let mut remove = None;
        for (n, item) in self.inputs.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "{} {}:{}",
                    b.sheets()[item.area.sheet].name,
                    item.area.range.first.a1(),
                    item.area.range.last.a1()
                ));
                if ui.button(l.text("移除", "Remove")).clicked() {
                    remove = Some(n);
                }
            });
        }
        if let Some(n) = remove {
            self.inputs.remove(n);
            self.invalidate();
        }
        ui.label(l.text("新 Table 名稱", "New Table name"));
        let changed = ui.text_edit_singleline(&mut self.name).changed();
        if changed {
            self.invalidate()
        }
        if ui
            .add_enabled(
                self.input.is_some() || !self.inputs.is_empty(),
                egui::Button::new(l.text("預覽提取", "Preview extraction")),
            )
            .clicked()
        {
            self.preview(ws, ctx);
            return;
        }
        self.preview_panel(ui, ws, ctx, l);
    }
    fn mapping(&mut self, ui: &mut Ui, l: Lang) {
        let Some(i) = self.inspection.as_ref() else {
            return;
        };
        let Some(input) = self.input.as_mut() else {
            return;
        };
        let before = input.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text("空間", "Space"));
            ui.text_edit_singleline(&mut input.space.id);
            ui.label(l.text("單位", "Unit"));
            ui.text_edit_singleline(&mut input.space.unit);
            ui.label(l.text("有效位數", "Valid bits"));
            ui.add(egui::DragValue::new(&mut input.space.valid_bits).range(1..=32));
            ui.label(l.text("合併資料欄", "Combined Data column"));
            if let Some(offset) = i.data_offset {
                ui.label(format!(
                    "{} {}",
                    l.text("可能的 Data 欄", "Possible Data column"),
                    offset + 1
                ));
            }
            egui::ComboBox::from_id_salt("combined-column")
                .selected_text(
                    input
                        .data_offset
                        .map_or(l.text("無", "None").into(), |n| format!("{}", n + 1)),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut input.data_offset, None, l.text("無", "None"));
                    for c in &i.columns {
                        ui.selectable_value(
                            &mut input.data_offset,
                            Some(c.offset),
                            format!("{} {}", c.offset + 1, c.header),
                        );
                    }
                });
            if input.data_offset.is_some() {
                radix(ui, "data-radix", &mut input.data_radix);
            }
        });
        egui::ScrollArea::both()
            .id_salt("spreadsheet-mapping")
            .max_height(235.)
            .show(ui, |ui| {
                egui::Grid::new("mapping").striped(true).show(ui, |ui| {
                    for c in &i.columns {
                        ui.label(format!(
                            "{} {}{}{}",
                            book::Position { row: 1, col: c.col }
                                .a1()
                                .trim_end_matches('1'),
                            c.header,
                            if c.hidden {
                                l.text("（隱藏）", " (hidden)")
                            } else {
                                ""
                            },
                            if c.sample_mismatch {
                                l.text("（樣本不符）", " (sample mismatch)")
                            } else {
                                ""
                            }
                        ));
                        let idx = input.columns.iter().position(|a| a.offset == c.offset);
                        let mut role = idx.map(|n| input.columns[n].role.clone());
                        let initial = role.clone();
                        egui::ComboBox::from_id_salt(("role", c.offset))
                            .selected_text(
                                role.as_ref()
                                    .map_or(l.text("略過", "Skip"), |r| role_label(l, r)),
                            )
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut role, None, l.text("略過", "Skip"));
                                for r in [
                                    opt::Role::Address,
                                    opt::Role::Bit,
                                    opt::Role::Name,
                                    opt::Role::Value,
                                    opt::Role::Option,
                                    opt::Role::Description,
                                    opt::Role::Custom(opt::Custom {
                                        title: c.header.clone(),
                                        level: opt::Level::Option,
                                        selected: true,
                                    }),
                                ] {
                                    let sel = role.as_ref().is_some_and(|old| {
                                        std::mem::discriminant(old) == std::mem::discriminant(&r)
                                    });
                                    if ui.selectable_label(sel, role_label(l, &r)).clicked() {
                                        role = Some(r);
                                    }
                                }
                            });
                        if role != initial {
                            input.columns.retain(|a| a.offset != c.offset);
                            if let Some(r) = role {
                                input.columns.push(opt::Assignment {
                                    role: r,
                                    header: c.header.clone(),
                                    offset: c.offset,
                                    radix: opt::Radix::Auto,
                                    source: opt::Source::Display,
                                    blank: opt::Blank::Empty,
                                });
                            }
                        }
                        if let Some(a) = input.columns.iter_mut().find(|a| a.offset == c.offset) {
                            radix(ui, ("radix", c.offset), &mut a.radix);
                            ui.selectable_value(
                                &mut a.source,
                                opt::Source::Display,
                                l.text("顯示", "Display"),
                            );
                            ui.selectable_value(
                                &mut a.source,
                                opt::Source::Stored,
                                l.text("儲存", "Stored"),
                            );
                            if a.role == opt::Role::Address {
                                let mut carry = a.blank == opt::Blank::CarryWithinBlock;
                                if ui
                                    .checkbox(&mut carry, l.text("區內延用", "Carry within block"))
                                    .changed()
                                {
                                    a.blank = if carry {
                                        opt::Blank::CarryWithinBlock
                                    } else {
                                        opt::Blank::Empty
                                    }
                                }
                            }
                            if let opt::Role::Custom(c) = &mut a.role {
                                ui.checkbox(&mut c.selected, l.text("選用", "Include"));
                                ui.text_edit_singleline(&mut c.title);
                                ui.selectable_value(
                                    &mut c.level,
                                    opt::Level::Feature,
                                    l.text("功能", "Feature"),
                                );
                                ui.selectable_value(
                                    &mut c.level,
                                    opt::Level::Option,
                                    l.text("選項", "Option"),
                                );
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        ui.collapsing(l.text("補正與組合", "Corrections and grouping"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(l.text("列", "Row"));
                ui.add(egui::DragValue::new(&mut self.correction_row).range(1..=1048576));
                ui.label(l.text("欄", "Column"));
                ui.add(egui::DragValue::new(&mut self.correction_col).range(1..=16384));
                ui.text_edit_singleline(&mut self.correction);
                let pos = book::Position {
                    row: self.correction_row,
                    col: self.correction_col,
                };
                if ui.button(l.text("使用補正", "Use correction")).clicked() {
                    input.corrections.insert(pos, self.correction.clone());
                }
                if ui.button(l.text("取消補正", "Remove correction")).clicked() {
                    input.corrections.remove(&pos);
                }
                if ui
                    .button(l.text("十六進位顯示", "Display hex address"))
                    .clicked()
                {
                    input
                        .address_choices
                        .insert(pos, (opt::Source::Display, opt::Radix::Hex));
                }
                if ui
                    .button(l.text("十進位儲存", "Stored decimal address"))
                    .clicked()
                {
                    input
                        .address_choices
                        .insert(pos, (opt::Source::Stored, opt::Radix::Decimal));
                }
                if ui
                    .button(l.text("十進位顯示", "Display decimal address"))
                    .clicked()
                {
                    input
                        .address_choices
                        .insert(pos, (opt::Source::Display, opt::Radix::Decimal));
                }
                if ui
                    .button(l.text("十六進位儲存", "Stored hex address"))
                    .clicked()
                {
                    input
                        .address_choices
                        .insert(pos, (opt::Source::Stored, opt::Radix::Hex));
                }
                if ui
                    .button(l.text("解除位址解讀", "Remove address interpretation"))
                    .clicked()
                {
                    input.address_choices.remove(&pos);
                }
                if ui.button(l.text("排除列", "Exclude row")).clicked() {
                    input.excluded_rows.insert(pos.row);
                }
                if ui.button(l.text("恢復列", "Restore row")).clicked() {
                    input.excluded_rows.remove(&pos.row);
                }
                ui.label(l.text("續列起點", "Continuation start"));
                ui.add(egui::DragValue::new(&mut self.continuation).range(1..=1048576));
                if ui
                    .button(l.text("確認續列", "Confirm continuation"))
                    .clicked()
                {
                    input.continuations.insert(pos.row, self.continuation);
                }
                if ui
                    .button(l.text("解除續列", "Remove continuation"))
                    .clicked()
                {
                    input.continuations.remove(&pos.row);
                }
                ui.label(l.text(
                    "段群組／目的位元（逗號分隔）",
                    "Segment group / target bits (comma-separated)",
                ));
                ui.text_edit_singleline(&mut self.pair_group);
                ui.text_edit_singleline(&mut self.pair_targets);
                if ui.button(l.text("確認配對", "Confirm pairing")).clicked() {
                    if let Some(targets) = self
                        .pair_targets
                        .split(',')
                        .map(|v| v.trim().parse::<u16>().ok())
                        .collect::<Option<Vec<_>>>()
                    {
                        input.pairings.insert(
                            pos.row,
                            ex::Pairing {
                                group: self.pair_group.clone(),
                                targets,
                            },
                        );
                    } else {
                        self.message = Some(msg!(
                            "請輸入以逗號分隔的位元編號",
                            "Enter comma-separated bit numbers"
                        ));
                    }
                }
                if ui.button(l.text("解除配對", "Remove pairing")).clicked() {
                    input.pairings.remove(&pos.row);
                }
                ui.label(format!(
                    "{} · {:?} · {:?} · {:?} · {}",
                    pos.a1(),
                    input.corrections.get(&pos),
                    input.address_choices.get(&pos),
                    input.continuations.get(&pos.row),
                    if input.excluded_rows.contains(&pos.row) {
                        l.text("已排除", "Excluded")
                    } else {
                        ""
                    }
                ));
                if let Some(pair) = input.pairings.get(&pos.row) {
                    ui.label(format!("{}: {:?}", pair.group, pair.targets));
                }
            });
        });
        // Settings change retires the previous preview and template comparison.
        if *input != before {
            self.invalidate();
            self.template = None;
        }
    }
    fn data_grid(&mut self, ui: &mut Ui, ws: &mut Workspace, ctx: &Context, l: Lang) {
        let Some(i) = self.inspection.clone() else {
            return;
        };
        let old = (self.gray_fill, self.gray_font);
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.gray_fill, l.text("灰底", "Gray background"));
            ui.checkbox(&mut self.gray_font, l.text("灰字", "Gray text"));
        });
        let data = &i.data;
        let area = data.area;
        let filter = match (self.gray_fill, self.gray_font) {
            (true, true) => Some(ex::Gray::Both),
            (true, false) => Some(ex::Gray::Background),
            (false, true) => Some(ex::Gray::Foreground),
            _ => None,
        };
        // Bounded viewport; style is only a visible filter.
        if old != (self.gray_fill, self.gray_font) {
            self.gray_positions = None;
            if let Some(f) = filter {
                let inspect = i.clone();
                self.launch(ws, ctx, move |cancel| {
                    Ok(Update::Gray(
                        inspect.gray(f, &|_| cancel()).map_err(extract_issue)?,
                        inspect,
                    ))
                });
                return;
            }
        }
        let matches = self.gray_positions.as_ref();
        egui::ScrollArea::both()
            .id_salt("sheet-preview")
            .max_height(210.)
            .show_rows(
                ui,
                24.,
                (area.last.row - area.first.row + 1) as usize,
                |ui, rows| {
                    for row in rows {
                        let row = area.first.row + row as u32;
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "{row}{}",
                                if data.hidden_rows.contains(&row) {
                                    "*"
                                } else {
                                    ""
                                }
                            ));
                            for col in area.first.col..=area.last.col {
                                let p = book::Position { row, col };
                                let cell = data.cell(p);
                                if matches.is_some_and(|v| !v.contains(&p)) {
                                    ui.add_sized([120., 22.], egui::Label::new(""));
                                    continue;
                                }
                                let value = |c: &book::Cell| match &c.display {
                                    book::Display::Original(v) | book::Display::Formatted(v) => {
                                        v.clone()
                                    }
                                    _ => match &c.value {
                                        book::Stored::Text(v)
                                        | book::Stored::Number(v)
                                        | book::Stored::Date(v)
                                        | book::Stored::Error(v) => v.clone(),
                                        book::Stored::Bool(v) => v.to_string(),
                                        book::Stored::Blank => String::new(),
                                    },
                                };
                                let content = cell.map(value).unwrap_or_default();
                                let mut tip = cell
                                    .map(|c| {
                                        format!(
                                            "{} · {:?} · {:?} · {:?}",
                                            content, c.value, c.style, c.fragments
                                        )
                                    })
                                    .unwrap_or_default();
                                if let Some(m) = data.merged(p) {
                                    tip.push_str(&format!(
                                        " · {}:{} · {:?}",
                                        m.first.a1(),
                                        m.last.a1(),
                                        data.anchor(p).map(value)
                                    ));
                                }
                                let resp = ui
                                    .add_sized(
                                        [120., 22.],
                                        egui::Button::new(format!("{} {content}", p.a1()))
                                            .truncate()
                                            .sense(egui::Sense::click_and_drag()),
                                    )
                                    .on_hover_text(tip);
                                if resp.clicked() {
                                    self.correction_row = row;
                                    self.correction_col = col;
                                    if ui.input(|i| i.modifiers.shift) {
                                        self.grid_end = Some(p)
                                    } else {
                                        self.grid_start = Some(p);
                                        self.grid_end = Some(p)
                                    }
                                }
                                if resp.drag_started() {
                                    self.grid_start = Some(p);
                                    self.grid_end = Some(p)
                                }
                                if ui.input(|i| i.pointer.primary_down())
                                    && resp.rect.contains(
                                        ui.input(|i| i.pointer.hover_pos().unwrap_or_default()),
                                    )
                                    && self.grid_start.is_some()
                                {
                                    self.grid_end = Some(p)
                                }
                            }
                        });
                    }
                },
            );
        if let (Some(a), Some(b)) = (self.grid_start, self.grid_end) {
            ui.label(format!("{}:{}", a.a1(), b.a1()));
            if ui
                .button(l.text("採用選取的新範圍", "Use selected range"))
                .clicked()
            {
                self.first_row = a.row.min(b.row);
                self.last_row = a.row.max(b.row);
                self.first_col = a.col.min(b.col);
                self.last_col = a.col.max(b.col);
                self.reset_area();
            }
        }
    }
    fn template_review(&mut self, ui: &mut Ui, ws: &mut Workspace, ctx: &Context, l: Lang) {
        let Some((t, v, changes)) = &self.template else {
            return;
        };
        ui.label(format!(
            "{}: {}",
            l.text("模板核對", "Template review"),
            t.name
        ));
        for (a, c) in t.columns.iter().zip(changes) {
            ui.horizontal_wrapped(|ui| {
                let candidates = self
                    .inspection
                    .as_ref()
                    .map(|i| {
                        c.candidates
                            .iter()
                            .filter_map(|n| {
                                i.columns.iter().find(|col| col.offset == *n).map(|col| {
                                    format!(
                                        "{} {}",
                                        book::Position {
                                            row: 1,
                                            col: col.col
                                        }
                                        .a1()
                                        .trim_end_matches('1'),
                                        col.header
                                    )
                                })
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let candidates = if candidates.is_empty() {
                    l.text("無", "None")
                } else {
                    &candidates
                };
                let status = match c.status {
                    ex::MatchStatus::Matched => l.text("符合", "Matched"),
                    ex::MatchStatus::Moved => l.text("位置移動", "Moved"),
                    ex::MatchStatus::Missing => l.text("缺少", "Missing"),
                    ex::MatchStatus::Ambiguous => l.text("不明確", "Ambiguous"),
                    ex::MatchStatus::SampleMismatch => l.text("樣本不符", "Sample mismatch"),
                };
                ui.label(format!(
                    "{} ({} {}) → {} · {}",
                    a.header,
                    l.text("模板欄位", "Template column"),
                    a.offset + 1,
                    candidates,
                    status
                ));
                if matches!(a.role, opt::Role::Custom(_) | opt::Role::Description) {
                    let mut skip = self.template_skip.contains(&a.offset);
                    if ui.checkbox(&mut skip, l.text("略過", "Skip")).changed() {
                        self.template_skip.retain(|x| *x != a.offset);
                        if skip {
                            self.template_skip.push(a.offset)
                        }
                    }
                }
            });
        }
        let apply = ui.button(l.text("確認映射", "Confirm mapping")).clicked();
        if ui.button(l.text("返回", "Back")).clicked() {
            self.template = None;
            return;
        }
        if apply && let Some(i) = self.inspection.clone() {
            let (t, v, skip) = (t.clone(), v.clone(), self.template_skip.clone());
            self.launch(ws, ctx, move |cancel| {
                verify_template(&v)?;
                let m = i
                    .review(&t, &skip, |_| true, &|_| cancel())
                    .map_err(extract_issue)?;
                verify_template(&v)?;
                Ok(Update::Mapping(m, v, i))
            });
        }
    }
    fn preview_panel(&mut self, ui: &mut Ui, ws: &mut Workspace, ctx: &Context, l: Lang) {
        let Some((_, p)) = self.preview.as_ref() else {
            return;
        };
        ui.separator();
        let summary = p.summary();
        ui.label(format!(
            "{} {} · {} {} · {} {}",
            summary.affected_features,
            l.text("受影響功能", "features affected"),
            summary.pending,
            l.text("待確認", "pending"),
            summary.incomplete_mappings,
            l.text("未配對", "incomplete mappings")
        ));
        ui.label(l.text(
            "更改設定將捨棄此預覽及決定，請重新核對。",
            "Changing settings discards this preview and its decisions; review again.",
        ));

        page(ui, l, &mut self.feature_page, p.table().features.len(), 8);
        for f in p
            .table()
            .features
            .iter()
            .skip(self.feature_page * 8)
            .take(8)
        {
            ui.collapsing(
                format!(
                    "{} · {} {}",
                    f.name,
                    f.options.len(),
                    l.text("選項", "options")
                ),
                |ui| {
                    ui.label(&f.description);
                    ui.label(format!("{:?}", f.segments));
                    for (name, value) in &f.extra {
                        ui.label(format!("{name}: {value}"));
                    }
                    egui::ScrollArea::vertical()
                        .id_salt(&f.id)
                        .max_height(180.)
                        .show_rows(ui, 28., f.options.len(), |ui, rows| {
                            for n in rows {
                                let o = &f.options[n];
                                ui.label(format!(
                                    "{} · {} ({}) · {}",
                                    o.name, o.rule.raw, o.rule.bits, o.description
                                ))
                                .on_hover_text(format!("{:?}", o.extra));
                            }
                        });
                },
            );
        }
        let mut resolve = None;
        let mut conflicts = None;
        page(ui, l, &mut self.review_page, p.table().reviews.len(), 8);
        for r in p.table().reviews.iter().skip(self.review_page * 8).take(8) {
            ui.group(|ui| {
                ui.label(format!("{:?} · {}", r.column, r.reason));
                if let Some(c) = &r.candidate {
                    ui.label(format!("{c:?}"));
                }
                for e in r
                    .evidence
                    .iter()
                    .filter_map(|id| p.table().evidence.iter().find(|e| e.id == *id))
                {
                    if let Some(b) = p.table().batches.iter().find(|b| b.id == e.batch) {
                        ui.label(format!(
                            "{} · {} · {} · {:?} · {}",
                            b.sheet, b.range, e.cell, e.stored, e.display
                        ));
                    } else {
                        ui.label(format!(
                            "{} · {} · {:?} · {}",
                            l.text("來源不明", "Unknown source"),
                            e.cell,
                            e.stored,
                            e.display
                        ));
                    }
                    if let Some(s) = p.revision(&e.id) {
                        ui.label(format!("{}: {s}", l.text("修訂建議", "Suggested revision")));
                    }
                }
                if r.status == opt::Status::Pending {
                    if matches!(r.candidate, Some(opt::Candidate::Option(_)))
                        && ui
                            .button(l.text("檢查規則衝突", "Check rule conflicts"))
                            .clicked()
                    {
                        conflicts = Some(r.id.clone());
                    }
                    if ui
                        .add_enabled(
                            r.candidate.is_some(),
                            egui::Button::new(l.text("採用候選", "Adopt candidate")),
                        )
                        .clicked()
                    {
                        resolve = Some((r.id.clone(), opt::Decision::Adopt))
                    }
                    if ui.button(l.text("僅留原文", "Keep source only")).clicked() {
                        resolve = Some((r.id.clone(), opt::Decision::SourceOnly))
                    }
                }
            });
        }
        ui.label(l.text(
            "公式快取可能過期，不重新計算。",
            "Formula caches may be stale; formulas are never recalculated.",
        ));
        page(ui, l, &mut self.formula_page, p.formulas().len(), 8);
        for f in p.formulas().iter().skip(self.formula_page * 8).take(8) {
            ui.label(format!(
                "{} · {}:{} · {} · {} {:?}",
                self.book
                    .as_ref()
                    .and_then(|b| b.sheets().get(f.area.sheet))
                    .map_or("", |s| &s.name),
                f.area.range.first.a1(),
                f.area.range.last.a1(),
                f.cell.a1(),
                if f.critical {
                    l.text("關鍵", "Critical")
                } else {
                    l.text("附加", "Optional")
                },
                f.cache
            ));
        }
        if self.replacing_dirty {
            ui.checkbox(
                &mut self.replacement_approved,
                l.text(
                    "捨棄未儲存的原 Table（返回可先儲存）",
                    "Discard previous unsaved Table (return to save first)",
                ),
            );
        }
        ui.checkbox(
            &mut self.permit,
            l.text(
                "核對本批與公式快取",
                "Confirm this batch and formula caches",
            ),
        );
        let finish = ui
            .add_enabled(
                self.permit && (!self.replacing_dirty || self.replacement_approved),
                egui::Button::new(l.text("完成新 Table", "Finish new Table")),
            )
            .clicked();
        if let Some(id) = conflicts {
            let Some(b) = self.book.clone() else {
                return;
            };
            let (r, p) = self.preview.take().unwrap();
            self.permit = false;
            self.launch(ws, ctx, move |cancel| {
                let notice = match p.conflicts(&id, &|_| cancel()) {
                    Ok(hits) => {
                        let hits = hits.join(", ");
                        msg!("規則衝突：{hits}", "Rule conflicts: {hits}")
                    }
                    Err(e) => extract_issue(e),
                };
                Ok(Update::Preview(r, p, Some(notice), b))
            });
        } else if let Some((id, d)) = resolve {
            self.resolve(ws, ctx, id, d)
        } else if finish {
            self.finish(ws, ctx)
        }
    }
}
fn page(ui: &mut Ui, l: Lang, page: &mut usize, count: usize, size: usize) {
    let last = count.saturating_sub(1) / size;
    *page = (*page).min(last);
    if last == 0 {
        return;
    }
    ui.horizontal(|ui| {
        if ui
            .add_enabled(*page > 0, egui::Button::new(l.text("上一頁", "Previous")))
            .clicked()
        {
            *page -= 1;
        }
        ui.label(format!("{} / {}", *page + 1, last + 1));
        if ui
            .add_enabled(*page < last, egui::Button::new(l.text("下一頁", "Next")))
            .clicked()
        {
            *page += 1;
        }
    });
}
impl Editor {
    pub(super) fn spreadsheet_window(
        &mut self,
        ws: &mut Workspace,
        ctx: &Context,
        keys: bool,
        exit: bool,
    ) {
        let l = ws.lang;
        let dirty = self.dirty();
        let mut p = self.spreadsheet.take().unwrap();
        p.replacing_dirty = dirty;
        p.exit_requested |= exit;
        let close_key = keys && ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Key{key:Key::W,pressed:true,repeat:false,modifiers,..} if modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd)));
        let text_focus = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some());
        let escape = keys && edit_dialog::fresh_key(ctx, Key::Escape) && !text_focus;
        if exit || close_key || escape {
            p.cancel();
        }
        let mut open = true;
        let size = ctx.content_rect().size();
        egui::Window::new(l.text("從試算表提取", "Extract from spreadsheet"))
            .id(Id::unique("spreadsheet-panel"))
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size(egui::vec2(910., 640.))
            .max_size(size - egui::vec2(30., 64.))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if ui
                        .button(l.text("返回原 Table", "Return to previous Table"))
                        .clicked()
                    {
                        p.cancel()
                    }
                    if !p.cancel_panel {
                        p.draw(ui, ws, ctx, l);
                    }
                });
            });
        p.text_focus = ctx
            .memory(|m| m.focused())
            .filter(|id| egui::TextEdit::load_state(ctx, *id).is_some());
        p.exit_requested |= exit;
        if exit || !open {
            p.cancel()
        }
        p.poll(ws, ctx);
        if !p.cancel_panel
            && let Some((t, v)) = p.finished.take()
        {
            self.install(Arc::new(t), File::extracted(v));
            return;
        }

        if p.busy() {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        if p.cancel_panel && !p.busy() {
            // Carry unconfirmed template output into the existing independent
            // copy-verification surface; do not discard its proof when returning.
            if let Some(file) = p.template_file.take() {
                self.copy_pending = Some(file);
            }
            if let Some(message) = p.message.take() {
                self.message = Some(message);
            }
            if p.exit_requested {
                self.dispatch(ws, ctx, Intent::Leave(Leave::Exit));
            }
            return;
        }
        self.spreadsheet = Some(p);
    }
}

#[cfg(test)]
impl Editor {
    pub(in crate::app) fn selected_spreadsheet(&mut self, path: Option<PathBuf>) {
        self.picker = Some((Pick::Spreadsheet, thread::spawn(move || path)));
    }
    pub(in crate::app) fn spreadsheet_idle(&self) -> bool {
        self.picker.is_none() && self.spreadsheet.as_ref().is_none_or(|p| !p.busy())
    }
    pub(in crate::app) fn spreadsheet_active(&self) -> bool {
        self.spreadsheet.is_some()
    }
    pub(in crate::app) fn spreadsheet_set_area(
        &mut self,
        sheet: usize,
        header: u32,
        first_row: u32,
        last_row: u32,
        first_col: u32,
        last_col: u32,
    ) {
        let p = self.spreadsheet.as_mut().unwrap();
        p.reset_area();
        p.set_area(ex::Area {
            sheet,
            header: Some(header),
            range: book::Rect::new(first_row, first_col, last_row, last_col).unwrap(),
        });
    }
    pub(in crate::app) fn spreadsheet_result(&self) -> Option<&Table> {
        self.spreadsheet
            .as_ref()?
            .preview
            .as_ref()
            .map(|(_, p)| p.table())
    }
}
#[cfg(test)]
mod admission_tests {
    use super::*;
    use crate::workspace::tests::Temp;
    use std::{fs, time::Instant};

    fn ready(p: &Panel) {
        let end = Instant::now() + Duration::from_secs(10);
        while !p.job.as_ref().unwrap().ready_for_test() {
            assert!(Instant::now() < end);
            thread::yield_now();
        }
    }

    fn poll_ready(p: &mut Panel, a: &mut App, c: &Context) {
        ready(p);
        p.poll(&mut a.ws, c);
    }

    fn inspected(a: &mut App, c: &Context, tmp: &Temp) -> Panel {
        let path = tmp.0.join("demo.xlsx");
        fs::write(
            &path,
            include_bytes!("../../../../../tests/fixtures/option-table/demo.xlsx"),
        )
        .unwrap();
        let mut p = Panel::default();
        p.open(&mut a.ws, c, path);
        poll_ready(&mut p, a, c);
        p.set_area(ex::Area {
            sheet: 0,
            header: Some(1),
            range: book::Rect::new(2, 1, 3, 6).unwrap(),
        });
        p.analyze(&mut a.ws, c);
        poll_ready(&mut p, a, c);
        assert!(p.input.is_some());
        p
    }

    #[test]
    fn template_completion_preserves_stale_mapping_and_actual_output_failure() {
        let ctx = Context::default();
        let mut a = App::empty(&ctx);
        let tmp = Temp::new();
        let mut p = inspected(&mut a, &ctx, &tmp);
        let old = p.input.clone().unwrap();
        let i = p.inspection.clone().unwrap();
        let mut t = old.template("Demo").unwrap();
        for col in &mut t.columns {
            if col.role == opt::Role::Value {
                col.radix = opt::Radix::Hex;
            }
        }
        let path = tmp.0.join("layout.bopt-template.json");
        let bytes = opt::Codec::default()
            .write(&opt::Document::Template(t.clone()), &|| false)
            .unwrap();
        for replace in [true, false] {
            fs::write(&path, &bytes).unwrap();
            let (_, v) = FileVersion::read(&path, opt::Codec::default().bytes, &|| false).unwrap();
            let changes = i.compare(&t, &|_| false).unwrap();
            p.template = Some((t.clone(), v.clone(), changes));
            let inspect = i.clone();
            let tpl = t.clone();
            let assignments = inspect.review(&tpl, &[], |_| true, &|_| false).unwrap();
            assert_ne!(assignments, old.columns);
            p.launch(&mut a.ws, &ctx, move |_| {
                Ok(Update::Mapping(assignments, v, inspect))
            });
            ready(&p);
            if replace {
                fs::write(&path, b"external change").unwrap();
            }
            p.poll(&mut a.ws, &ctx);
            if replace {
                assert_eq!(p.input.as_ref(), Some(&old));
                assert!(p.message.as_ref().unwrap().en.contains("Template changed"));
            } else {
                assert_ne!(p.input.as_ref(), Some(&old));
                assert!(p.message.is_none());
            }
        }
        // Real output reservation failure, after the worker has completed but
        // before the Return/exit path receives it.
        a.ws.state_root = Some(tmp.0.join("invalid\0root"));
        let target = tmp.0.join("out.json");
        p.job = Some(
            a.ws.table_file(
                &ctx,
                &File::extracted(p.book.as_ref().unwrap().version().clone()),
                None,
                Request::SaveTemplate(t, target.clone()),
            )
            .unwrap(),
        );
        ready(&p);
        let mut e = Editor::default();
        e.install(Arc::new(Table::new("Kept")), File::default());
        e.spreadsheet = Some(p);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
            e.spreadsheet_window(&mut a.ws, &ctx, true, true)
        });
        out.textures_delta.clear();
        assert!(!target.exists());
        assert_eq!(e.table.as_ref().unwrap().name, "Kept");
        assert!(e.spreadsheet.is_none() && e.closed.is_none() && e.leave.is_none());
        assert!(e.message.as_ref().unwrap().en.contains("reserve"));
    }

    #[test]
    fn source_completion_checks_version_and_ordinary_cancel_stays_silent() {
        let ctx = Context::default();
        let mut a = App::empty(&ctx);
        let tmp = Temp::new();
        let mut p = inspected(&mut a, &ctx, &tmp);
        p.preview(&mut a.ws, &ctx);
        ready(&p);
        fs::write(tmp.0.join("demo.xlsx"), b"external").unwrap();
        p.poll(&mut a.ws, &ctx);
        assert!(p.preview.is_none() && p.input.is_some() && p.message.is_some());

        let mut p = inspected(&mut a, &ctx, &tmp);
        p.preview(&mut a.ws, &ctx);
        ready(&p);
        p.exit_requested = true;
        p.cancel();
        p.poll(&mut a.ws, &ctx);
        assert!(p.preview.is_none() && p.message.is_none() && p.exit_requested);
    }

    #[test]
    fn review_and_formula_cells_include_sheet_and_range() {
        let ctx = Context::default();
        let mut a = App::empty(&ctx);
        let tmp = Temp::new();
        let path = tmp.0.join("sheet-caches.ods");
        fs::write(
            &path,
            include_bytes!("../../../../../tests/fixtures/option-table/sheet-caches.ods"),
        )
        .unwrap();
        let b = book::Workbook::open(
            &path,
            book::Limits::default(),
            &mut Reservations::default(),
            &|_| false,
        )
        .unwrap();
        let mut inputs = Vec::new();
        for sheet in 0..2 {
            let area = ex::Area {
                sheet,
                header: Some(1),
                range: book::Rect::new(2, 1, 3, 6).unwrap(),
            };
            let i = ex::inspect(&b, area, &|_| false).unwrap();
            let mut input = ex::Input::new(
                area,
                i.suggested,
                opt::Space {
                    id: "default".into(),
                    unit: "address".into(),
                    valid_bits: 8,
                },
            );
            for a in &mut input.columns {
                if let opt::Role::Custom(c) = &mut a.role
                    && c.title == "Code"
                {
                    c.selected = true;
                }
            }
            inputs.push(input);
        }
        let r = ex::Request::new("Example", inputs);
        let p = ex::preview(&b, &r, &|_| false).unwrap();
        let mut panel = Panel {
            book: Some(Arc::new(b)),
            preview: Some((r, p)),
            ..Default::default()
        };
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600., 3000.),
                )),
                ..Default::default()
            },
            |ui| panel.preview_panel(ui, &mut a.ws, &ctx, Lang::En),
        );
        out.textures_delta.clear();
        let labels = out
            .shapes
            .iter()
            .filter_map(|s| {
                if let egui::epaint::Shape::Text(t) = &s.shape {
                    Some(t.galley.text())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for sheet in ["Alpha", "Beta"] {
            for (cell, state) in [("F2", "Missing"), ("F3", "Error")] {
                let identity = format!("{sheet} · A2:F3 · {cell} · ");
                assert!(
                    labels.iter().any(|s| s.starts_with(&identity)
                        && s.contains(state)
                        && !s.contains("Optional")),
                    "missing review: {identity} {state}; {labels:?}"
                );
                assert!(
                    labels.iter().any(|s| s.starts_with(&identity)
                        && s.contains("Optional")
                        && s.contains(state)),
                    "missing formula: {identity} {state}; {labels:?}"
                );
            }
        }
    }
}
