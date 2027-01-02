use crate::i18n::{Lang, Message, Preference};
use crate::{
    TITLE,
    grid::{self, GridOptions, GridState},
    model::{self, AddressMode, Move, Radix, SpanMode},
    workspace::{Cell, Close, DocumentId, OpenRequest, Workspace, source_text},
};
use bineditor_tool_core::{
    AddressUnit, ByteRange, EditMode, EditOperation, Format, FormatChoice, HISTORY_BYTES,
    HISTORY_STEPS, OpenOptions, Permission, Stage,
};
mod bits;
mod checksum;
mod details;
mod edit_dialog;
mod external_notice;
mod help;
mod inspection;
mod option_table;
use inspection::array_label;
mod export;
use export::save::Mode as SaveMode;
mod size_dialog;
mod transfer_dialog;
use crate::workspace::EditTarget;
use transfer_dialog::TransferDialog;
// Keep the option palette local. Both icon types use the same spacing
// and a single keyboard and pointer target for the icon and label.
fn option_style(ui: &mut egui::Ui, checked_box: bool, widget: impl egui::Widget) -> egui::Response {
    let old = ui.style().clone();
    let dark = ui.visuals().dark_mode;
    let accent = egui::Color32::from_rgb(24, 101, 200);
    let border = egui::Color32::from_gray(if dark { 183 } else { 100 });
    let focus = if dark {
        egui::Color32::from_rgb(134, 196, 255)
    } else {
        egui::Color32::from_rgb(0, 56, 130)
    };
    let style = ui.style_mut();
    style.spacing.icon_width = 16.;
    style.spacing.icon_width_inner = 10.;
    let w = &mut style.visuals.widgets;
    for (state, active) in [
        (&mut w.inactive, false),
        (&mut w.hovered, true),
        (&mut w.active, true),
    ] {
        state.corner_radius = 3.into();
        state.bg_stroke = if active {
            egui::Stroke::new(2., focus)
        } else {
            egui::Stroke::new(1.5, if checked_box { accent } else { border })
        };
        if checked_box {
            state.bg_fill = accent;
            state.fg_stroke = egui::Stroke::new(2., egui::Color32::WHITE);
        }
    }
    let response = widget.ui(ui);
    ui.set_style(old);
    if response.enabled() && response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.expand(1.),
            3.,
            egui::Stroke::new(1.5, focus),
            egui::StrokeKind::Outside,
        );
    }
    response
}

fn check_box<'a>(value: &'a mut bool, label: impl Into<String>) -> impl egui::Widget + 'a {
    let label = label.into();
    move |ui: &mut egui::Ui| {
        let text = egui::RichText::new(label).color(ui.visuals().text_color());
        option_style(ui, *value, egui::Checkbox::new(value, text))
    }
}

fn radio<'a>(selected: bool, label: impl egui::IntoAtoms<'a> + 'a) -> impl egui::Widget + 'a {
    move |ui: &mut egui::Ui| {
        option_style(ui, false, |ui: &mut egui::Ui| {
            let icon = egui::IdSalt::new("radio_button_icon");
            let mut atoms = label.into_atoms();
            let height = ui.spacing().interact_size.y.max(ui.spacing().icon_width);
            atoms.push_left(egui::Atom::custom(
                icon,
                egui::vec2(ui.spacing().icon_width, height),
            ));
            let text = atoms.text().map(String::from).unwrap_or_default();
            let mut layout = egui::WidgetAtom::new(atoms)
                .sense(egui::Sense::click())
                .min_size(egui::Vec2::splat(height))
                .allocate(ui);
            layout.response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::RadioButton,
                    ui.is_enabled(),
                    selected,
                    &text,
                )
            });
            let style = *ui.style().interact(&layout.response);
            layout.fallback_text_color = style.text_color();
            let painted = layout.paint(ui);
            if let Some(rect) = painted.rect(icon) {
                let (inner, outer) = ui.spacing().icon_rectangles(rect);
                ui.painter().rect(
                    outer,
                    3.,
                    style.bg_fill,
                    style.bg_stroke,
                    egui::StrokeKind::Inside,
                );
                if selected {
                    ui.painter().rect_filled(
                        inner,
                        1.,
                        if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(118, 190, 255)
                        } else {
                            egui::Color32::from_rgb(24, 101, 200)
                        },
                    );
                }
            }
            painted.response
        })
    }
}

fn radio_value<'a, T: PartialEq>(
    ui: &mut egui::Ui,
    value: &mut T,
    choice: T,
    label: impl egui::IntoAtoms<'a> + 'a,
) -> egui::Response {
    let mut r = ui.add(radio(*value == choice, label));
    if r.clicked() && *value != choice {
        *value = choice;
        r.mark_changed();
    }
    r
}

fn segment(selected: bool, label: &str) -> impl egui::Widget + '_ {
    move |ui: &mut egui::Ui| mode_segment(ui, selected, label, false)
}

fn mode_segment(ui: &mut egui::Ui, selected: bool, label: &str, insert: bool) -> egui::Response {
    let mark = egui::IdSalt::new("selected");
    let mut atoms = egui::IntoAtoms::into_atoms(egui::RichText::new(label).color(if selected {
        egui::Color32::WHITE
    } else {
        ui.visuals().strong_text_color()
    }));
    atoms.push_left(egui::Atom::custom(mark, egui::vec2(11., 11.)));
    let mut button = egui::Button::new(atoms)
        .selected(selected)
        .corner_radius(3)
        .gap(3.);
    if selected {
        button = button.fill(if insert {
            egui::Color32::from_rgb(178, 75, 0)
        } else {
            egui::Color32::from_rgb(24, 101, 200)
        });
    }
    let out = button.atom_ui(ui);
    if selected && let Some(rect) = out.rect(mark) {
        let c = rect.center();
        ui.painter().line(
            vec![
                c + egui::vec2(-5., 0.),
                c + egui::vec2(-1., 4.),
                c + egui::vec2(5., -4.),
            ],
            egui::Stroke::new(2., egui::Color32::WHITE),
        );
    }
    let r = out.response;
    if r.has_focus() || r.hovered() {
        ui.painter().rect_stroke(
            r.rect,
            3.,
            egui::Stroke::new(
                if r.has_focus() { 2. } else { 1. },
                if selected {
                    egui::Color32::WHITE
                } else {
                    ui.visuals().strong_text_color()
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    r
}

fn segment_value<T: PartialEq>(
    ui: &mut egui::Ui,
    value: &mut T,
    choice: T,
    label: &str,
) -> egui::Response {
    let mut r = ui.add(segment(*value == choice, label));
    if r.clicked() && *value != choice {
        *value = choice;
        r.mark_changed();
    }
    r
}

// Menu shortcuts are presentation only; commands and keyboard routing remain unchanged.
fn menu_button(label: &str) -> egui::Button<'_> {
    let (name, shortcut) = menu_label_parts(label);
    let button = egui::Button::new(name).wrap();
    match shortcut {
        Some(keys) => button.shortcut_text(keys),
        None => button,
    }
}

fn menu_label_parts(label: &str) -> (&str, Option<&str>) {
    if let Some((name, keys)) = label.rsplit_once(" (")
        && let Some(keys) = keys.strip_suffix(')')
        && (keys.starts_with("Ctrl+")
            || keys.starts_with("Shift+F")
            || matches!(
                keys,
                "F1" | "F2" | "F3" | "F7" | "Insert" | "Enter" | "Delete"
            ))
    {
        return (name, Some(keys));
    }
    (label, None)
}

fn scroll_menu(contents: impl FnOnce(&mut egui::Ui)) -> impl FnOnce(&mut egui::Ui) {
    move |ui| {
        let height = (ui.ctx().content_rect().height() - 50.).max(60.);
        egui::ScrollArea::vertical()
            .id_salt("menu-scroll")
            .min_scrolled_height(0.)
            .max_height(height)
            .show(ui, |ui| {
                menu_rows(ui);
                contents(ui);
            });
    }
}
fn menu_rows(ui: &mut egui::Ui) {
    // Native menu widgets retain focus, selection and popup lifetime.
    ui.spacing_mut().button_padding = egui::vec2(8., 3.);
    ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Body) + 6.;
    ui.spacing_mut().item_spacing.y = 1.;
    let preferred = 320. * egui::TextStyle::Button.resolve(ui.style()).size / 14.;
    ui.set_max_width((ui.ctx().content_rect().width() - 36.).clamp(160., preferred));
}
// Modal forms use the same safe cancel result for the title-bar X.
fn dialog_heading(ui: &mut egui::Ui, title: &str) -> bool {
    title_band(ui, title, true)
}

pub(crate) fn title_band(ui: &mut egui::Ui, title: &str, close: bool) -> bool {
    let width = ui
        .available_width()
        .min(ui.ctx().content_rect().width() - 36.)
        .max(1.);
    let side = ui.spacing().interact_size.y.max(24.) + 8.;
    let inset = if close { side } else { 8. };
    let mut job = egui::text::LayoutJob::simple(
        title.to_owned(),
        egui::TextStyle::Heading.resolve(ui.style()),
        ui.visuals().strong_text_color(),
        (width - 2. * inset).max(1.),
    );
    job.halign = egui::Align::Center;
    let text = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, (text.size().y + 12.).max(side)),
        egui::Sense::hover(),
    );
    let (fill, line) = if ui.visuals().dark_mode {
        (48, 84)
    } else {
        (235, 194)
    };
    ui.painter()
        .rect_filled(rect, 3., egui::Color32::from_gray(fill));
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        (1., egui::Color32::from_gray(line)),
    );
    ui.painter().galley(
        rect.center() - text.rect.center().to_vec2(),
        text,
        ui.visuals().strong_text_color(),
    );
    ui.add_space(4.);
    close
        && ui
            .place(
                egui::Rect::from_center_size(
                    egui::pos2(rect.right() - side * 0.5, rect.center().y),
                    egui::Vec2::splat(side - 8.),
                ),
                egui::Button::new("×").frame(false),
            )
            .clicked()
}

fn dialog_actions(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(4.);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
        egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),
        add,
    );
}

fn form_height(ui: &egui::Ui) -> f32 {
    let row =
        ui.spacing().interact_size.y.max(
            ui.text_style_height(&egui::TextStyle::Button) + 2. * ui.spacing().button_padding.y,
        );
    // Reserve room for a second row when long actions wrap.
    let header = ui.min_rect().height();
    (ui.ctx().content_rect().height() - header - 2. * row - 52.).max(48.)
}
fn import(lang: Lang) -> &'static str {
    lang.text("匯入檔案 (Ctrl+I)", "Import file (Ctrl+I)")
}
fn copy(lang: Lang) -> &'static str {
    lang.text("複製 HEX (Ctrl+C)", "Copy HEX (Ctrl+C)")
}
fn paste(lang: Lang) -> &'static str {
    lang.text("貼上 HEX (Ctrl+V)", "Paste HEX (Ctrl+V)")
}
use edit_dialog::{DialogAction, EditKind, NewDialog, PatternDialog};
use eframe::egui::{
    self, FontData, FontDefinitions, FontFamily, Id, Key, Modifiers, ThemePreference,
};
use size_dialog::SizeDialog;
use std::{
    thread::{self, JoinHandle},
    time::Duration,
};

pub(crate) fn stage_label(lang: Lang, stage: Stage) -> &'static str {
    match stage {
        Stage::Open => lang.text("開啟", "Open"),
        Stage::ReadSource => lang.text("讀取來源", "Read source"),
        Stage::OrganizeHex => lang.text("整理 HEX", "Organize HEX"),
        Stage::VerifySource => lang.text("查驗來源", "Verify source"),
        Stage::ReadRange => lang.text("讀取範圍", "Read range"),
        Stage::PrepareEdit => lang.text("準備修改", "Preparing edit"),
        Stage::CreateDocument => lang.text("建立文件", "Creating document"),
        Stage::PreviewEdit => lang.text("準備預覽", "Preparing preview"),
        Stage::ValidateHexText => lang.text("查驗 HEX 文字", "Validate text bytes"),
        Stage::DecodeHexText => lang.text("讀取 HEX 文字", "Decode text bytes"),
        Stage::PrepareSearch => lang.text("準備搜尋", "Prepare search"),
        Stage::Search => lang.text("搜尋", "Search"),
        Stage::Checksum => lang.text("校驗", "Checksum"),
    }
}

fn progress_text(lang: Lang, r: &crate::workspace::ProgressReport) -> String {
    let mut text = format!(
        "{} · {} · {:.1}s",
        r.operation,
        r.source,
        r.elapsed.as_secs_f64()
    );
    if let Some(p) = r.value {
        // Sparse edits count index visits and chunks, not bytes.
        if p.total.is_none() && matches!(p.stage, Stage::PreviewEdit | Stage::PrepareEdit) {
            return format!(
                "{text} · {} · {}",
                stage_label(lang, p.stage),
                lang.text("進行中", "Working")
            );
        }
        let unit = match p.stage {
            Stage::OrganizeHex => lang.text("記錄", "records"),
            Stage::VerifySource | Stage::Open => "",
            _ => "Bytes",
        };
        text.push_str(&format!(
            " · {} · {}",
            stage_label(lang, p.stage),
            p.processed
        ));
        if let Some(total) = p.total.filter(|v| *v > 0) {
            text.push_str(&format!(
                " / {total} {unit} ({:.1}%)",
                100.0 * p.processed.min(total) as f64 / total as f64
            ));
        } else {
            text.push_str(&format!(" {unit}"))
        }
    } else {
        text.push_str(lang.text(" · 進行中", " · Working"))
    }
    text
}

// Each work label has its own detailed tooltip, including the full path.
fn work_label(text: impl Into<egui::WidgetText>) -> egui::Label {
    egui::Label::new(text)
        .truncate()
        .show_tooltip_when_elided(false)
}

fn progress_label(ui: &mut egui::Ui, lang: Lang, report: crate::workspace::ProgressReport) {
    let text = progress_text(lang, &report);
    let response = ui.add(work_label(&text));
    response.on_hover_ui(|ui| {
        ui.label(text);
        if let Some(path) = report.full_path {
            ui.label(path);
        }
    });
}

fn unit_options(lang: Lang) -> [(AddressUnit, &'static str); 3] {
    [
        (AddressUnit::Byte, lang.text("1 位元組", "1 Byte")),
        (AddressUnit::TwoBytes, lang.text("2 位元組", "2 Bytes")),
        (AddressUnit::FourBytes, lang.text("4 位元組", "4 Bytes")),
    ]
}
fn theme_options(lang: Lang) -> [(ThemePreference, &'static str); 3] {
    [
        (ThemePreference::System, lang.text("跟隨系統", "System")),
        (ThemePreference::Light, lang.text("淺色", "Light")),
        (ThemePreference::Dark, lang.text("深色", "Dark")),
    ]
}
fn formats(lang: Lang) -> [(FormatChoice, &'static str); 3] {
    [
        (FormatChoice::Auto, lang.text("自動", "Auto")),
        (
            FormatChoice::Explicit(Format::Binary),
            lang.text("BIN", "Binary"),
        ),
        (FormatChoice::Explicit(Format::IntelHex), "Intel HEX"),
    ]
}
fn grid_labels(lang: Lang) -> [&'static str; 6] {
    [
        lang.text("格線", "Grid lines"),
        "ASCII",
        lang.text("懸停提示", "Hover"),
        lang.text("目前列", "Current row"),
        lang.text("欄標", "Columns"),
        lang.text("位元組欄號", "Byte column numbers"),
    ]
}
fn edit_labels(lang: Lang) -> [&'static str; 2] {
    [
        lang.text("復原 (Ctrl+Z)", "Undo (Ctrl+Z)"),
        lang.text("重做 (Ctrl+Y, Ctrl+Shift+Z)", "Redo (Ctrl+Y, Ctrl+Shift+Z)"),
    ]
}
fn memory_notice(lang: Lang) -> &'static str {
    lang.text(
        "全部處理完成後再捨棄修改",
        "Discard takes effect only after all decisions.",
    )
}
fn command_labels(lang: Lang) -> [&'static str; 8] {
    [
        lang.text("開啟 (Ctrl+O)", "Open (Ctrl+O)"),
        lang.text("唯讀開啟", "Open read-only"),
        lang.text("關閉頁籤 (Ctrl+W)", "Close tab (Ctrl+W)"),
        lang.text("全部關閉", "Close all"),
        lang.text("跳至 (Ctrl+G)", "Go to (Ctrl+G)"),
        lang.text("選取範圍 (Ctrl+Shift+G)", "Select range (Ctrl+Shift+G)"),
        lang.text("全選 (Ctrl+A)", "Select all (Ctrl+A)"),
        lang.text("結束", "Exit"),
    ]
}

pub(crate) fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    fonts.font_data.insert(
        "ui".into(),
        FontData::from_static(include_bytes!("../assets/BinEditorDemoSansTC-Regular.ttf")).into(),
    );
    fonts.font_data.insert(
        "data".into(),
        FontData::from_static(include_bytes!("../assets/BinEditorDemoMono-Regular.ttf")).into(),
    );
    fonts
        .families
        .insert(FontFamily::Proportional, vec!["ui".into()]);
    fonts
        .families
        .insert(FontFamily::Monospace, vec!["data".into(), "ui".into()]);
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        for font in style.text_styles.values_mut() {
            font.size = 14.0
        }
    });
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Help,
    HelpShortcuts,
    About,
    HelpClose,
    Save(u64, SaveMode),
    RetrySave,
    Bookmark(bookmarks::Action, bookmarks::Target),
    OptionByte(option_table::binary_panel::ByteIntent),
    Export,
    Find,
    Replace,
    ComparePick,
    CompareReturn,
    CompareDifference(bool),
    CompareLayout,
    CompareList,
    Step(bool),
    Open(bool),
    Import,
    Copy,
    Array,
    Paste,
    Bits,
    Close(Close),
    Cycle(bool),
    Jump,
    Range,
    All,
    Collapse,
    Move(Move, bool),
    Context,
    Undo,
    Redo,
    New,
    ToggleMode,
    SetMode(EditMode),
    Sequence,
    Repeat(EditKind),
    Append,
    Delete,
    Resize,
}

#[derive(Debug)]
struct NumberDialog {
    id: DocumentId,
    core: Option<u64>,
    unit: AddressUnit,
    bounds: ByteRange,
    original: ByteRange,
    range: bool,
    radix: Radix,
    mode: AddressMode,
    span: SpanMode,
    start: String,
    end: String,
    confirm: Option<ByteRange>,
    expansion: Option<(ByteRange, ByteRange)>,
    compare_origin: Option<(usize, u64, u64)>,
}
impl NumberDialog {
    fn new(tab: &crate::workspace::Tab, range: bool) -> Option<Self> {
        let s = tab.position.selection?;
        let original = s.range();
        let unit = tab.position.unit;
        let mode = if range {
            AddressMode::Byte
        } else {
            AddressMode::Display
        };
        let start = if range {
            original.start()
        } else {
            unit.display_address(s.cursor).address
        };
        Some(Self {
            id: tab.id,
            core: Some(tab.identity()),
            unit,
            bounds: tab.position.bounds,
            original,
            range,
            radix: Radix::Hex,
            mode,
            span: SpanMode::End,
            start: format!("{start:X}"),
            end: format!("{:X}", original.end() - 1),
            confirm: None,
            expansion: None,
            compare_origin: None,
        })
    }
    fn calculate(&self) -> Result<ByteRange, Message> {
        let start = model::parse(&self.start, self.radix)
            .map_err(|e| msg!(lang, "起點：{}", "Start: {}", e.get(lang)))?;
        if self.range {
            let end = model::parse(&self.end, self.radix)
                .map_err(|e| msg!(lang, "終點或長度：{}", "End or length: {}", e.get(lang)))?;
            model::select(self.bounds, self.unit, self.mode, self.span, start, end)
                .map_err(|e| msg!(lang, "範圍無效：{}", "Invalid range: {}", lang.error(&e)))
        } else {
            let b = model::jump(self.bounds, self.unit, self.mode, start)
                .map_err(|e| msg!(lang, "位址無效：{}", "Invalid address: {}", lang.error(&e)))?;
            ByteRange::from_len(b, 1).map_err(|e| Message::error(&e))
        }
    }
    // Presentation changes preserve a valid Byte range. Only the implicit
    // conversion to whole groups can enlarge it and require consent.
    fn convert_fields(&mut self, old: Option<ByteRange>, previous_mode: AddressMode) {
        if let Some(r) = old {
            self.set_fields(r);
            if self.range
                && previous_mode == AddressMode::Byte
                && self.mode == AddressMode::Display
                && let Ok(converted) = self.calculate()
                && (converted.start() < r.start() || converted.end() > r.end())
            {
                self.expansion = Some((r, converted));
            }
        }
        self.reset_confirmation();
    }
    fn reset_confirmation(&mut self) {
        self.confirm = None;
        if self
            .expansion
            .is_some_and(|(_, after)| self.calculate() != Ok(after))
        {
            self.expansion = None;
        }
    }
    fn expansion_before(&self, result: ByteRange) -> Option<ByteRange> {
        self.expansion
            .filter(|(_, after)| *after == result)
            .map(|(before, _)| before)
    }
    fn set_fields(&mut self, r: ByteRange) {
        let a = if self.mode == AddressMode::Display {
            self.unit.display_address(r.start()).address
        } else {
            r.start()
        };
        let z = if self.mode == AddressMode::Display {
            self.unit.display_address(r.end() - 1).address
        } else {
            r.end() - 1
        };
        let format = |v| match self.radix {
            Radix::Hex => format!("{v:X}"),
            Radix::Dec => format!("{v}"),
        };
        self.start = format(a);
        self.end = format(if self.span == SpanMode::Length {
            z - a + 1
        } else {
            z
        });
    }
}
enum PendingDialog {
    New(NewDialog),
    Pattern(Box<PatternDialog>),
    Size(Box<SizeDialog>),
    Transfer(Box<TransferDialog>),
}
struct Picker {
    join: JoinHandle<Option<Result<OpenRequest, Message>>>,
    ignored: bool,
    native: bool,
}

mod bookmarks;
type ContextCommands = (
    Result<(), Message>,
    Option<crate::workspace::export::Key>,
    Option<(bookmarks::Target, [bool; 4])>,
    Option<option_table::binary_panel::ByteIntent>,
);

mod compare;
mod compare_layout;
mod recent;
mod settings;
mod toolbar;
use toolbar::Icon;
mod search;
pub(crate) struct App {
    table: Option<Box<option_table::Editor>>,
    parked_table: Option<Box<option_table::Editor>>,
    table_exit_requested: bool,
    option_panel: option_table::binary_panel::Panel,
    help: help::Help,
    external_prompt: Option<external_notice::Prompt>,
    layout: crate::layout::Layout,
    preferences: crate::layout::preferences::Settings,
    shown_preferences: crate::layout::preferences::Preferences,
    settings_close_requested: bool,
    settings_focus: Option<(Option<DocumentId>, Id)>,
    show_checksum: bool,
    pending_checksum: Option<crate::workspace::checksum::Request>,
    inspecting: bool,
    big_endian: bool,
    export: export::Panel,
    search: search::Panel,
    comparison_ui: compare::Panel,
    system_language: Lang,
    error_language: std::rc::Rc<std::cell::Cell<Lang>>,
    preference: Preference,
    recent_ui: recent::Panel,
    bookmarks_ui: bookmarks::Panel,
    menu_grid_owner: Option<DocumentId>,
    retry_error: Option<Message>,
    ws: Workspace,
    grid: GridState,
    view: GridOptions,
    theme: ThemePreference,
    #[cfg(target_os = "linux")]
    system_theme: crate::linux_theme::SystemTheme,
    open_options: Option<OpenOptions>,
    picker: Option<Picker>,
    import_target: Option<EditTarget>,
    transfer: Option<TransferDialog>,
    pending_open: Option<OpenRequest>,
    number: Option<NumberDialog>,
    new_dialog: Option<NewDialog>,
    pattern_dialog: Option<PatternDialog>,
    size_dialog: Option<SizeDialog>,
    pending_dialog: Option<PendingDialog>,
    pending_error: Option<Message>,
    paste_after_write: Option<(Id, usize)>,
    paste_selection: Option<(Id, Option<egui::text::CCursorRange>)>,
    focus_grid: bool,
    was_focused: bool,
    gesture_epoch: u64,
    ime: bool,
    keyboard_menu: bool,
    keyboard_anchor: Option<egui::Pos2>,
    context_select_all: Option<(DocumentId, u64)>,
    export_context: Option<crate::workspace::export::Key>,
    bits: Option<bits::Editor>,
    bit_hit: Option<bits::Hit>,
    array_context: Option<(DocumentId, u64, u64, u64)>,
    // A toolbar Undo press that already canceled a HEX draft through the
    // normal pointer/focus rules. Its eventual click must not undo history.
    undo_draft_press: Option<DocumentId>,
}
struct StatusRow {
    range: std::ops::Range<usize>,
    rect: egui::Rect,
    tab: Option<(u64, usize)>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        layout: crate::layout::Layout,
        error_language: std::rc::Rc<std::cell::Cell<Lang>>,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        configure_fonts(ctx);
        for (theme, bg, panel, accent, selected) in [
            (
                egui::Theme::Dark,
                [23, 25, 26],
                [33, 35, 37],
                [102, 170, 243],
                egui::Color32::BLACK,
            ),
            (
                egui::Theme::Light,
                [242, 243, 247],
                [255, 255, 255],
                [28, 112, 188],
                egui::Color32::WHITE,
            ),
        ] {
            let c = |[r, g, b]: [u8; 3]| egui::Color32::from_rgb(r, g, b);
            ctx.style_mut_of(theme, |style| {
                style.visuals.panel_fill = c(bg);
                style.visuals.widgets.inactive.bg_fill = c(panel);
                style.visuals.selection.bg_fill = c(accent);
                style.visuals.selection.stroke.color = selected;
            });
        }
        #[cfg(not(target_os = "linux"))]
        ctx.set_theme(ThemePreference::System);
        if let Some(render_state) = &cc.wgpu_render_state {
            let info = render_state.adapter.get_info();
            eprintln!(
                "{TITLE}: WGPU adapter: {} ({:?}, {:?})",
                info.name, info.backend, info.device_type
            )
        }
        let mut app = Self::empty(ctx);
        app.inspecting = layout.state.inspector;
        app.ws.dirs = layout.state.dirs.clone();
        app.ws.state_root = layout.root.clone();
        app.preferences = crate::layout::preferences::Settings::load(layout.root.clone());
        if let Some(err) = app.preferences.error.clone() {
            app.ws.record_failure(err);
        }
        app.ws.bookmarks = crate::layout::bookmarks::Bookmarks::load(layout.root.clone());
        app.layout = layout;
        app.system_language = error_language.get();
        app.error_language = error_language;
        let effective = app.preferences.applied.clone();
        app.preference = effective.language;
        app.ws
            .set_language(effective.language.resolve(app.system_language));
        app.error_language.set(app.ws.lang);
        app.theme = effective.theme;
        #[cfg(target_os = "linux")]
        app.system_theme
            .update(ctx, app.theme, app.theme != ThemePreference::System);
        #[cfg(not(target_os = "linux"))]
        ctx.set_theme(app.theme);
        ctx.all_styles_mut(|style| {
            for (kind, font) in &mut style.text_styles {
                if *kind != egui::TextStyle::Monospace {
                    font.size = f32::from(effective.interface_size);
                }
            }
        });
        app.shown_preferences.interface_size = 0;
        app
    }
    fn empty(_ctx: &egui::Context) -> Self {
        Self {
            table: None,
            parked_table: None,
            table_exit_requested: false,
            option_panel: Default::default(),
            help: Default::default(),
            external_prompt: None,
            layout: Default::default(),
            preferences: Default::default(),
            shown_preferences: Default::default(),
            settings_close_requested: false,
            settings_focus: None,
            show_checksum: false,
            pending_checksum: None,
            inspecting: false,
            big_endian: false,
            export: Default::default(),
            search: Default::default(),
            comparison_ui: Default::default(),
            ws: Workspace::default(),
            system_language: Lang::En,
            error_language: Default::default(),
            preference: Preference::System,
            recent_ui: Default::default(),
            bookmarks_ui: Default::default(),
            menu_grid_owner: None,
            retry_error: None,
            grid: GridState::default(),
            view: GridOptions::default(),
            theme: ThemePreference::System,
            #[cfg(target_os = "linux")]
            system_theme: crate::linux_theme::SystemTheme::new(_ctx),
            open_options: None,
            picker: None,
            import_target: None,
            transfer: None,
            pending_open: None,
            number: None,
            new_dialog: None,
            pattern_dialog: None,
            size_dialog: None,
            pending_dialog: None,
            pending_error: None,
            paste_after_write: None,
            paste_selection: None,
            focus_grid: false,
            was_focused: true,
            gesture_epoch: 0,
            ime: false,
            keyboard_menu: false,
            keyboard_anchor: None,
            context_select_all: None,
            export_context: None,
            bits: None,
            bit_hit: None,
            array_context: None,
            undo_draft_press: None,
        }
    }
    fn modal(&self) -> bool {
        self.table.is_some()
            || self.option_panel.modal()
            || self.bits.is_some()
            || self.help.front_open()
            || self.external_prompt.is_some()
            || self.preferences.draft.is_some()
            || self.bookmarks_ui.open()
            || self.recent_ui.managing
            || self.ws.recent_retry.is_some()
            || self.ws.array_modal()
            || self.output_modal()
            || self
                .comparison_ui
                .pair
                .as_ref()
                .is_some_and(|p| !p.suspended)
            || self.ws.comparison_pending().is_some()
            || self.pending_checksum.is_some()
            || self.search.pending.is_some()
            || self.open_options.is_some()
            || self.picker.is_some()
            || self.pending_open.is_some()
            || self.number.is_some()
            || self.new_dialog.is_some()
            || self.pattern_dialog.is_some()
            || self.transfer.is_some()
            || self.size_dialog.is_some()
            || self.ws.format_prompt.is_some()
            || self.ws.close_prompt.is_some()
            || self.ws.reload_prompt.is_some()
            || self.ws.discard_prompt.is_some()
            || self.ws.closing()
            || self.ws.picker_exit_pending()
    }
    fn cancel_edit(&mut self) {
        self.grid.draft = None;
        self.ws.break_group();
    }
    // A failed/cancelled operation owns its input until the user retries or
    // dismisses it. An unrelated new settings window must not overwrite it.
    // This does not block independent small typed edits in another tab.
    fn settings_available(&mut self) -> bool {
        if self.pending_dialog.is_some() {
            self.ws
                .success(msg!("請先處理原設定", "Resolve previous settings first"));
            return false;
        }
        true
    }
    fn open_size(&mut self, delete: bool) {
        if !self.settings_available() {
            return;
        }
        if let Some(target) = self.ws.edit_target() {
            if !delete && target.format == Format::IntelHex {
                self.ws.success(msg!(
                    "Intel HEX · 調整大小不可用",
                    "Intel HEX · Resize unavailable"
                ));
                return;
            }
            if delete && target.selection.is_none() {
                self.ws.success(msg!("無選區", "No selection"));
                return;
            }
            let name = self
                .ws
                .active_tab()
                .map(|t| t.source_label())
                .unwrap_or_default();
            self.ws.retain_edit_focus();
            self.size_dialog = Some(if delete {
                SizeDialog::delete(target, name)
            } else {
                SizeDialog::resize(target, name)
            });
            self.grid.reset();
        } else {
            self.ws.success(msg!("無法編輯", "Editing unavailable"));
        }
    }
    fn open_pattern(&mut self, kind: EditKind, inline: bool, append: bool, initial: String) {
        if !self.settings_available() {
            return;
        }
        if let Some(target) = self.ws.edit_target() {
            if target.selection.is_none()
                && (kind != EditKind::Insert || (target.format == Format::IntelHex && !append))
            {
                self.ws.success(msg!("無選區", "No selection"));
                return;
            }
            let name = self
                .ws
                .active_tab()
                .map(|t| t.source_label())
                .unwrap_or_default();
            self.ws.retain_edit_focus();
            self.pattern_dialog = Some(PatternDialog::new(
                target, name, kind, inline, append, initial,
            ));
            self.grid.reset();
        } else {
            self.ws.success(msg!("無法編輯", "Editing unavailable"));
        }
    }
    fn nibble(&mut self, n: u8, ctx: &egui::Context) {
        // If multiple physical digits arrive in the opening frame, hand
        // each directly to the newly focused sequence field, never write.
        if let Some(dialog) = &mut self.pattern_dialog {
            dialog.first_frame_digit(n);
            return;
        }
        let Some(tab) = self.ws.active_tab() else {
            return;
        };
        let Some(selection) = tab.position.selection else {
            return;
        };
        if !tab.editable() || !tab.hex_input || tab.outside_input_blocked {
            let reason = if tab.can_edit() && !tab.editable() {
                msg!("工作進行中", "Work in progress")
            } else {
                msg!("請選一個可編輯位元組", "Select one editable Byte")
            };
            self.ws.success(reason);
            self.cancel_edit();
            return;
        }
        if selection.range().len() != 1 {
            let mode = if tab.mode == EditMode::Insert {
                EditKind::Insert
            } else {
                EditKind::Overwrite
            };
            self.cancel_edit();
            self.open_pattern(mode, true, false, format!("{n:X}"));
            return;
        }
        if tab.tail_stop && tab.mode == EditMode::Overwrite {
            self.ws.success(msg!("檔尾", "End of file"));
            self.cancel_edit();
            return;
        }
        let (id, byte, version) = (tab.id, selection.cursor, tab.content_version());
        self.ws.retain_edit_focus();
        if let Some((d, b, v, high)) = self
            .grid
            .draft
            .take()
            .filter(|(d, b, v, _)| (*d, *b, *v) == (id, byte, version))
        {
            debug_assert_eq!((d, b, v), (id, byte, version));
            let ms = ctx.input(|i| (i.time * 1000.0).round() as u64);
            if !self.ws.type_byte(byte, (high << 4) | n, ms, ctx) {
                self.ws.break_group();
            }
        } else {
            self.grid.draft = Some((id, byte, version, n));
        }
        ctx.request_repaint();
    }
    fn execute(&mut self, command: Command, ctx: &egui::Context) {
        self.sync_replace_tab();
        if self.modal() {
            return;
        }
        match command {
            Command::Help => {
                self.open_manual(ctx, None);
                return;
            }
            Command::HelpShortcuts => {
                self.open_manual(ctx, Some("shortcuts"));
                return;
            }
            Command::About => {
                self.open_about(ctx);
                return;
            }
            Command::HelpClose => {
                self.close_manual(ctx);
                return;
            }
            Command::Cycle(back) if self.help.open => {
                self.cycle_help_pages(ctx, back);
                return;
            }
            Command::Close(Close::All) if self.help.open => {
                self.help.close_all = true;
            }
            _ => {}
        }
        if self.help.active
            && !matches!(command, Command::New | Command::Open(_) | Command::Close(_))
        {
            return;
        }
        if matches!(command, Command::Undo | Command::Collapse) && self.grid.draft.is_some() {
            self.cancel_edit();
            self.focus_grid = true;
            ctx.request_repaint();
            return;
        }
        self.cancel_edit();
        if self.compare_execute(command, ctx) {
            ctx.request_repaint();
            return;
        }
        match command {
            Command::Help | Command::HelpShortcuts | Command::About | Command::HelpClose => {}
            Command::ComparePick
            | Command::CompareReturn
            | Command::CompareDifference(_)
            | Command::CompareLayout
            | Command::CompareList => {}
            Command::RetrySave => self.ws.retry_save(ctx),
            Command::Bookmark(action, target) => self.bookmark_command(action, target, ctx),
            Command::OptionByte(intent) => {
                if !self.ime && self.option_panel.reverse_byte(&self.ws, intent) {
                    self.inspecting = true;
                    self.option_panel.tab = true;
                    self.option_panel.shown = true;
                    ctx.request_repaint();
                }
            }
            Command::Save(id, mode) => {
                if let Some(k) = self.ws.save_key(id) {
                    self.begin_save(k, mode, ctx)
                }
            }
            Command::Export => self.begin_export(),
            Command::Find => self.open_search(),
            Command::Replace => self.open_replace(),
            Command::Step(back) => self.step(back),
            Command::Undo | Command::Redo => {
                self.ws
                    .history_move_with_context(command == Command::Redo, ctx);
                self.grid.reset();
                self.focus_grid = true;
            }
            Command::New => {
                if !self.settings_available() {
                    return;
                }
                let mut dialog = NewDialog::default();
                dialog.unit = self.preferences.applied.unit;
                dialog.set_pattern(&self.preferences.applied.new_fill);
                self.new_dialog = Some(dialog);
                self.grid.reset();
            }
            Command::SetMode(target) if self.ws.active_tab().is_none_or(|t| t.mode == target) => {}
            Command::SetMode(_) | Command::ToggleMode => {
                self.ws.toggle_mode();
                self.focus_grid = true;
                self.grid.reset();
            }
            Command::Sequence => {
                let kind = if self
                    .ws
                    .active_tab()
                    .is_some_and(|t| t.mode == EditMode::Insert)
                {
                    EditKind::Insert
                } else {
                    EditKind::Overwrite
                };
                self.open_pattern(kind, true, false, String::new());
            }
            Command::Repeat(kind) => self.open_pattern(kind, false, false, String::new()),
            Command::Append => self.open_pattern(EditKind::Insert, false, true, String::new()),
            Command::Delete => self.open_size(true),
            Command::Resize => self.open_size(false),
            Command::Bits => self.open_bits(),
            Command::Array => self.ws.prepare_array(ctx),
            Command::Copy => {
                self.ws.copy(ctx);
                self.focus_grid = true;
            }
            Command::Import | Command::Paste => {
                if let Some(target) = self.transfer_target() {
                    if command == Command::Import {
                        self.import_target = Some(target);
                        self.open_picker(
                            OpenOptions {
                                read_only: true,
                                ..Default::default()
                            },
                            ctx,
                        );
                    } else {
                        self.open_paste(target, None, ctx);
                    }
                }
            }
            Command::Open(read_only) => {
                if self.ws.waiting_full() {
                    return;
                }
                self.open_options = Some(OpenOptions {
                    format: FormatChoice::Auto,
                    read_only,
                });
                self.grid.reset();
            }
            Command::Close(c) => {
                if c == Close::Exit && self.parked_table.is_some() {
                    self.table = self.parked_table.take();
                    self.table_exit_requested = true;
                    ctx.request_repaint();
                    return;
                }
                self.grid.reset();
                self.ws.request_close(c);
                self.focus_grid = true
            }
            Command::Cycle(back) => {
                self.ws.cycle(back);
                self.grid.reset();
                self.focus_grid = true
            }
            Command::Jump | Command::Range => {
                self.number = self
                    .ws
                    .active_tab()
                    .and_then(|t| NumberDialog::new(t, command == Command::Range));
                self.grid.reset()
            }
            Command::All => {
                if let Some(t) = self.ws.active_tab_mut() {
                    let before = t.position.selection;
                    t.search.reset_step();
                    t.position.all(t.visible_rows);
                    if t.outside_input_blocked && t.position.selection.is_some() {
                        t.outside_input_blocked = false;
                        t.hex_input = true;
                    }
                    if t.position.selection != before {
                        t.tail_stop = false;
                    }
                    t.position.reveal_column = true;
                }
            }
            Command::Collapse => {
                if let Some(t) = self.ws.active_tab_mut() {
                    // Escape merely collapses a range; a no-op must not
                    // unlock the last Byte after completing an overwrite.
                    let before = t.position.selection;
                    t.position.collapse();
                    if t.position.selection != before {
                        t.search.reset_step();
                        t.tail_stop = false;
                    }
                }
                self.focus_grid = true;
            }
            Command::Move(m, shift) => {
                if let Some(t) = self.ws.active_tab_mut() {
                    let before = t.position.selection;
                    t.search.reset_step();
                    t.position.key(m, shift, t.visible_rows);
                    if t.position.selection != before {
                        if t.outside_input_blocked {
                            t.outside_input_blocked = false;
                            t.hex_input = true;
                        }
                        t.tail_stop = false;
                    }
                }
            }
            Command::Context => {
                self.grid.context_byte = self
                    .ws
                    .active_tab()
                    .filter(|t| !t.outside_input_blocked)
                    .and_then(|t| t.position.selection.map(|s| s.cursor));
                self.keyboard_menu = true
            }
        }
        ctx.request_repaint();
    }
    fn keys(&mut self, ctx: &egui::Context) {
        // A paste can contain millions of characters. Move it only when the
        // grid owns the command, leaving text widgets' events untouched.
        let events = ctx.input(|i| {
            i.events
                .iter()
                .filter(|e| !matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_)))
                .cloned()
                .collect::<Vec<_>>()
        });
        for event in &events {
            if let egui::Event::Ime(e) = event {
                match e {
                    egui::ImeEvent::Preedit { text, .. } => self.ime = !text.is_empty(),
                    egui::ImeEvent::Commit(_) => self.ime = false,
                    _ => {}
                }
            }
        }
        if self.preferences.draft.is_some() {
            if !self.ime
                && !egui::Popup::is_any_open(ctx)
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                if self.preferences.reset_confirm {
                    self.preferences.reset_confirm = false;
                } else {
                    self.preferences.cancel();
                }
            }
            return;
        }
        if !self.modal()
            && !self.ime
            && !egui::Popup::is_any_open(ctx)
            && ctx.input(|i| {
                i.focused
                    && i.events.iter().any(|e| {
                        matches!(e,
                egui::Event::Key { key: Key::Comma, modifiers, pressed: true, repeat:false, .. }
                if modifiers.ctrl && !modifiers.shift && !modifiers.alt && !modifiers.mac_cmd)
                    })
            })
            && !events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
            && ctx.memory(|m| {
                m.focused().is_none_or(|id| {
                    id == grid::grid_id()
                        || id == crate::compare_grid::grid_id(0)
                        || id == crate::compare_grid::grid_id(1)
                })
            })
        {
            self.open_preferences(ctx);
            return;
        }
        if self.ws.comparison_active()
            && (self.ime
                || self.modal()
                || egui::Popup::is_any_open(ctx)
                || !ctx.input(|i| i.focused)
                || events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
        {
            // A composition-commit frame still belongs to the IME even if
            // its final state is no longer composing.
            self.comparison_ui.grid.reset();
        }
        if self.comparison_context_escape(ctx) {
            // Escape belongs only to the comparison menu this frame.
            return;
        }
        if self.keyboard_anchor.is_some()
            && (self.modal()
                || (!self.ime && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))))
        {
            egui::Popup::close_all(ctx);
            self.keyboard_anchor = None;
            self.focus_grid = true;
            // This frame belonged to the open menu. Do not replay the
            // consumed Escape (or other captured menu keys) against the grid.
            return;
        }
        if self.modal() && ctx.input(|i| i.focused) && !self.ime && !egui::Popup::is_any_open(ctx) {
            if self.transfer.is_some()
                && self.ws.tabs.len() > 1
                && !events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
                && let Some(back) = events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key: Key::Tab,
                        modifiers,
                        pressed: true,
                        repeat: false,
                        ..
                    } if modifiers.ctrl => Some(modifiers.shift),
                    _ => None,
                })
            {
                self.transfer.take().unwrap().cancel(&mut self.ws);
                self.execute(Command::Cycle(back), ctx);
                return;
            }
            if self.number.is_some()
                || self.new_dialog.is_some()
                || self.pattern_dialog.is_some()
                || self.size_dialog.is_some()
                || self.transfer.is_some()
                || self.bookmarks_ui.open()
                || self.option_panel.bookmark_open()
            {
                self.route_text_clipboard(ctx);
            }
        }
        if self.modal() || self.ime || egui::Popup::is_any_open(ctx) || !ctx.input(|i| i.focused) {
            self.cancel_edit();
            return;
        }
        if self.show_checksum
            && self.ws.active_tab().is_some()
            && !(self.search.open
                && (self.owns_search(ctx)
                    || ctx.memory(|m| {
                        m.had_focus_last_frame(self.search_id())
                            || m.had_focus_last_frame(self.replacement_id())
                    })))
            && self.fresh_escape(ctx)
        {
            self.show_checksum = false;
            return;
        }
        let (grid, grid_escape) = ctx.memory(|m| {
            let grid = m.has_focus(grid::grid_id());
            // egui clears focus for plain Escape before this function runs.
            // Only recover Escape when the grid owned focus at frame start.
            (
                grid,
                grid || (m.focused().is_none() && m.had_focus_last_frame(grid::grid_id())),
            )
        });
        let has_plain_tab = events.iter().any(|e| {
            matches!(e,
            egui::Event::Key { key: Key::Tab, pressed: true, modifiers, .. }
                if !modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd)
        });
        let pointer_pressed = ctx.input(|i| i.pointer.any_pressed());
        let ime_frame = events.iter().any(|e| matches!(e, egui::Event::Ime(_)));
        if ime_frame {
            self.cancel_edit();
            return;
        }
        if self.ws.comparison_active() {
            self.compare_keys(ctx, &events);
            return;
        }
        if events.iter().any(|e|matches!(e,egui::Event::Key{key:Key::M,pressed:true,repeat:false,modifiers,..} if modifiers.ctrl&&!modifiers.shift&&!modifiers.alt&&!modifiers.mac_cmd)) && (grid||!ctx.egui_wants_keyboard_input()){
            self.execute(Command::ComparePick,ctx);return
        }
        if self.search_keys(ctx, &events) {
            return;
        }
        let tab_command = events.iter().any(|event| {
            matches!(event,
                egui::Event::Key { key: Key::Tab | Key::W, pressed: true, modifiers, .. }
                    if modifiers.ctrl
            )
        });
        let shortcut = !pointer_pressed && !has_plain_tab && !tab_command;
        if grid && shortcut {
            let clipboard = ctx.input_mut(|i| {
                let at = i.events.iter().position(|e| {
                    matches!(
                        e,
                        egui::Event::Paste(_) | egui::Event::PasteImage(_) | egui::Event::Copy
                    )
                })?;
                // A supplied paste can predate a Copy earlier in this batch.
                // Let the keyboard path handle those commands in order.
                if matches!(i.events[at], egui::Event::Paste(_)) {
                    let first = i.events[..at].iter().find_map(|e| match e {
                        egui::Event::Key {
                            key: key @ (Key::C | Key::V),
                            pressed: true,
                            repeat: false,
                            modifiers: m,
                            ..
                        } if m.ctrl && !m.shift && !m.alt && !m.mac_cmd => Some(*key),
                        _ => None,
                    });
                    if first == Some(Key::C) {
                        return None;
                    }
                }
                let event = i.events.remove(at);
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Copy
                            | egui::Event::Paste(_)
                            | egui::Event::PasteImage(_)
                            | egui::Event::Key {
                                key: Key::C | Key::V,
                                pressed: true,
                                ..
                            }
                    )
                });
                Some(event)
            });
            if let Some(event) = clipboard {
                self.cancel_edit();
                match event {
                    egui::Event::Copy => self.execute(Command::Copy, ctx),
                    egui::Event::Paste(text) => {
                        if let Some(target) = self.transfer_target() {
                            self.open_paste(target, Some(text), ctx);
                        }
                    }
                    _ => self
                        .ws
                        .record_failure(msg!("請貼上 HEX 文字", "Paste HEX text only")),
                }
                return;
            }
        }
        let non_typing_text = events
            .iter()
            .any(|e| matches!(e, egui::Event::Text(text) if text.len() != 1));
        if pointer_pressed || ime_frame || (!grid && !grid_escape) {
            self.cancel_edit();
        }
        let mut consumed = Vec::new();
        for (index, event) in events.iter().cloned().enumerate() {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat,
                modifiers,
                ..
            } = event
            {
                // eframe also reports physical modifier key presses. They
                // precede the actual shortcut or shifted HEX digit and are
                // not standalone editor commands.
                if matches!(
                    key,
                    Key::ShiftLeft
                        | Key::ShiftRight
                        | Key::ControlLeft
                        | Key::ControlRight
                        | Key::AltLeft
                        | Key::AltRight
                        | Key::SuperLeft
                        | Key::SuperRight
                ) {
                    continue;
                }
                let ctrl = modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd;
                let plain = !modifiers.ctrl && !modifiers.alt && !modifiers.mac_cmd;
                let shift = modifiers.shift;
                // egui also releases focus for repeated plain Escape. Ignore
                // the repeated action, but restore the owning grid's focus.
                if repeat && plain && !shift && key == Key::Escape && grid_escape {
                    self.focus_grid = true;
                    consumed.push((key, modifiers));
                    continue;
                }
                let cmd = if ctrl && !repeat {
                    match (key, shift) {
                        (Key::F2, false) if grid && shortcut => self
                            .bookmark_target()
                            .map(|t| Command::Bookmark(bookmarks::Action::Toggle, t)),
                        (Key::O, false) => Some(Command::Open(false)),
                        (Key::E, false)
                            if shortcut && (grid || !ctx.egui_wants_keyboard_input()) =>
                        {
                            Some(Command::Export)
                        }
                        (Key::I, false) if shortcut => Some(Command::Import),
                        (Key::C, false) if grid && shortcut => Some(Command::Copy),
                        (Key::V, false) if grid && shortcut => Some(Command::Paste),
                        (Key::N, false) => Some(Command::New),
                        (Key::R, false) => Some(Command::Repeat(EditKind::Overwrite)),
                        (Key::S, _) if shortcut && (grid || !ctx.egui_wants_keyboard_input()) => {
                            self.ws.active_tab().map(|t| {
                                Command::Save(
                                    t.id,
                                    if shift {
                                        SaveMode::Copy
                                    } else {
                                        SaveMode::Normal
                                    },
                                )
                            })
                        }
                        (Key::W, false) => self.ws.active.map(|id| Command::Close(Close::Page(id))),
                        (Key::Tab, _) => Some(Command::Cycle(shift)),
                        (Key::G, false) => Some(Command::Jump),
                        (Key::G, true) => Some(Command::Range),
                        (Key::A, false) if grid => Some(Command::All),
                        (Key::Z, false) if grid => Some(Command::Undo),
                        (Key::Y, false) | (Key::Z, true) if grid => Some(Command::Redo),
                        _ => None,
                    }
                } else {
                    None
                };
                let movement = if grid && (plain || ctrl) {
                    match (key, ctrl) {
                        (Key::ArrowLeft, false) => Some(Move::Left),
                        (Key::ArrowRight, false) => Some(Move::Right),
                        (Key::ArrowUp, false) => Some(Move::Up),
                        (Key::ArrowDown, false) => Some(Move::Down),
                        (Key::Home, false) => Some(Move::Home),
                        (Key::End, false) => Some(Move::End),
                        (Key::Home, true) => Some(Move::First),
                        (Key::End, true) => Some(Move::Last),
                        (Key::PageUp, false) => Some(Move::PageUp),
                        (Key::PageDown, false) => Some(Move::PageDown),
                        _ => None,
                    }
                } else {
                    None
                };
                let cmd = cmd.or(movement.map(|m| Command::Move(m, shift))).or({
                    if plain && !repeat {
                        match (key, shift) {
                            (Key::F2, back) if grid && shortcut => self
                                .bookmark_target()
                                .map(|t| Command::Bookmark(bookmarks::Action::Next(back), t)),
                            (Key::Escape, false) if grid_escape => Some(Command::Collapse),
                            (Key::Insert, false) if grid => Some(Command::ToggleMode),
                            (Key::Enter, false) if grid => Some(Command::Sequence),
                            (Key::Delete, false) if grid => Some(Command::Delete),
                            (Key::Backspace, false) if grid => {
                                self.cancel_edit();
                                None
                            }
                            (Key::F10, true) | (Key::Menu, false) if grid && shortcut => {
                                Some(Command::Context)
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                });
                if let Some(c) = cmd {
                    // First frame after a click can precede egui's focus-lock
                    // application. Cancel only the cardinal navigation caused
                    // by a grid-owned arrow; never cancel Tab traversal.
                    if matches!(c, Command::Move(_, _))
                        && matches!(
                            key,
                            Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
                        )
                        && !has_plain_tab
                    {
                        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    }
                    consumed.push((key, modifiers));
                    self.execute(c, ctx);
                    if self.modal()
                        || matches!(c, Command::Bookmark(..))
                        || self.keyboard_menu
                        || matches!(c, Command::Cycle(_) | Command::Close(_))
                    {
                        break;
                    }
                } else if grid && !matches!(key, Key::Tab) {
                    consumed.push((key, modifiers));
                    let digit = match key {
                        Key::Num0 => Some(0),
                        Key::Num1 => Some(1),
                        Key::Num2 => Some(2),
                        Key::Num3 => Some(3),
                        Key::Num4 => Some(4),
                        Key::Num5 => Some(5),
                        Key::Num6 => Some(6),
                        Key::Num7 => Some(7),
                        Key::Num8 => Some(8),
                        Key::Num9 => Some(9),
                        Key::A => Some(10),
                        Key::B => Some(11),
                        Key::C => Some(12),
                        Key::D => Some(13),
                        Key::E => Some(14),
                        Key::F => Some(15),
                        _ => None,
                    };
                    if let Some(n) = digit.filter(|n| {
                        plain
                            && !repeat
                            && (!shift || *n >= 10)
                            && !pointer_pressed
                            && !has_plain_tab
                            && !non_typing_text
                    }) {
                        // A Key and its Text event describe one physical press.
                        // If text accompanies the press it must be one matching
                        // ASCII nibble, never multi-character input.
                        let mut texts = events[index + 1..]
                            .iter()
                            .take_while(|e| !matches!(e, egui::Event::Key { .. }))
                            .filter_map(|e| {
                                if let egui::Event::Text(t) = e {
                                    Some(t)
                                } else {
                                    None
                                }
                            });
                        let valid = texts.next().is_none_or(|t| {
                            t.len() == 1
                                && t.as_bytes()[0].is_ascii_hexdigit()
                                && t.chars().next().and_then(|c| c.to_digit(16))
                                    == Some(u32::from(n))
                        }) && texts.next().is_none();
                        if valid {
                            self.nibble(n, ctx);
                        } else {
                            self.cancel_edit();
                        }
                    } else if !repeat {
                        self.cancel_edit();
                    }
                }
            }
        }
        // Explicitly consume routed keys so a focused egui widget cannot also act.
        ctx.input_mut(|i| {
            for (key, mods) in consumed {
                i.consume_key(mods, key);
            }
            if grid {
                i.events.retain(|e| {
                    !matches!(
                        e,
                        egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::Paste(_)
                            | egui::Event::PasteImage(_)
                            | egui::Event::Text(_)
                    )
                });
            }
        });
    }
    fn show_context_menu(
        lang: Lang,
        response: &egui::Response,
        requested: Option<egui::Pos2>,
        keyboard_anchor: &mut Option<egui::Pos2>,
        cell: Cell,
        editable: bool,
        (array, origin, bookmark, option_byte): ContextCommands,
    ) -> (Option<Command>, bool) {
        let has_value = matches!(cell, Cell::Data(_));
        let navigable = has_value || cell == Cell::Gap;
        let popup = egui::Popup::context_menu(response);
        let popup = if let Some(pos) = requested {
            *keyboard_anchor = Some(pos);
            popup.open_memory(Some(egui::SetOpenCommand::Bool(true)))
        } else {
            if response.secondary_clicked() {
                // Track the grid-owned mouse menu just like the keyboard menu,
                // so Escape and focus restoration share one route.
                *keyboard_anchor = response.interact_pointer_pos();
            }
            popup
        };
        let popup = if let Some(anchor) = *keyboard_anchor {
            popup.anchor(anchor)
        } else {
            popup
        };
        let popup_id = popup.get_id();
        let mut command = None;
        let shown = popup
            .show(scroll_menu(|ui| {
                if !has_value {
                    ui.label(cell.label(lang));
                    ui.separator();
                }
                if ui
                    .add_enabled(navigable, menu_button(search::commands(lang)[0].0))
                    .clicked()
                {
                    command = Some(Command::Find);
                    ui.close()
                }
                if ui
                    .add_enabled(navigable, menu_button(command_labels(lang)[4]))
                    .clicked()
                {
                    command = Some(Command::Jump);
                    ui.close();
                }
                if let Some(intent) = option_byte
                    && ui
                        .push_id(intent, |ui| {
                            ui.add(menu_button(
                                lang.text("查看此 Byte 的 Option", "View this Byte’s Option"),
                            ))
                        })
                        .inner
                        .clicked()
                {
                    command = Some(Command::OptionByte(intent));
                    ui.close();
                }
                if let Some((target, enabled)) = bookmark {
                    ui.menu_button(lang.text("書籤", "Bookmarks"), |ui| {
                        menu_rows(ui);
                        for ((label, action), enabled) in
                            bookmarks::commands(lang).into_iter().zip(enabled)
                        {
                            if ui
                                .push_id((target, label), |ui| {
                                    ui.add_enabled(enabled, menu_button(label))
                                })
                                .inner
                                .clicked()
                            {
                                command = Some(Command::Bookmark(action, target));
                                ui.close();
                            }
                        }
                    });
                }
                ui.separator();
                for (i, c) in [(5, Command::Range), (6, Command::All)] {
                    if ui
                        .add_enabled(navigable, menu_button(command_labels(lang)[i]))
                        .clicked()
                    {
                        command = Some(c);
                        ui.close()
                    }
                }
                ui.separator();
                if ui.add_enabled(has_value, menu_button(copy(lang))).clicked() {
                    command = Some(Command::Copy);
                    ui.close();
                }
                if ui
                    .push_id(("context-export", origin), |ui| {
                        ui.add_enabled(
                            has_value && origin.is_some(),
                            menu_button(export::label(lang)),
                        )
                    })
                    .inner
                    .clicked()
                {
                    command = Some(Command::Export);
                    ui.close()
                }
                let button = ui
                    .push_id(("array", origin), |ui| {
                        ui.add_enabled(has_value && array.is_ok(), menu_button(array_label(lang)))
                    })
                    .inner;
                if let Err(reason) = array {
                    button.on_disabled_hover_text(reason.get(lang));
                } else if button.clicked() {
                    command = Some(Command::Array);
                    ui.close();
                }
                if editable && has_value {
                    ui.separator();
                    for (label, c) in [
                        (paste(lang), Command::Paste),
                        (lang.text("位元編輯…", "Edit bits…"), Command::Bits),
                        (
                            lang.text("重複寫入 (Ctrl+R)", "Repeat write (Ctrl+R)"),
                            Command::Repeat(EditKind::Overwrite),
                        ),
                        (
                            lang.text("填滿選區", "Fill selection"),
                            Command::Repeat(EditKind::Fill),
                        ),
                        (
                            lang.text("範圍刪除 (Delete)", "Delete range (Delete)"),
                            Command::Delete,
                        ),
                    ] {
                        if ui.add(menu_button(label)).clicked() {
                            command = Some(c);
                            ui.close();
                        }
                    }
                }
            }))
            .is_some();
        if !egui::Popup::is_id_open(&response.ctx, popup_id)
            && keyboard_anchor.take().is_some()
            && response
                .ctx
                .memory(|m| m.focused().is_none() || m.has_focus(grid::grid_id()))
        {
            response.request_focus();
        }
        (command, shown)
    }
    fn open_picker(&mut self, options: OpenOptions, ctx: &egui::Context) {
        let lang = self.ws.lang;
        let import = self.import_target.is_some();
        let dir = self.ws.dirs[if import { 2 } else { 0 }].clone();
        let title = if import {
            lang.text("匯入 BIN 或 Intel HEX", "Import BIN or Intel HEX")
        } else {
            lang.text("開啟 BIN 或 Intel HEX", "Open BIN or Intel HEX")
        };
        let repaint = ctx.clone();
        match thread::Builder::new()
            .name("native-file-picker".into())
            .spawn(move || {
                let selected = crate::layout::picker([dir])
                    .set_title(title)
                    .pick_file()
                    .map(|path| {
                        OpenRequest::selected(path.clone(), options).map_err(|e| {
                            if import {
                                return crate::workspace::transfer_failure(Some(&path), &e);
                            }
                            let name = source_text(&path);
                            msg!(
                                lang,
                                "{name} · 開啟失敗：{}",
                                "{name} · Open failed: {}",
                                lang.error(&e)
                            )
                        })
                    });
                repaint.request_repaint();
                selected
            }) {
            Ok(join) => {
                self.picker = Some(Picker {
                    join,
                    ignored: false,
                    native: true,
                })
            }
            Err(e) => {
                self.import_target = None;
                self.ws.unseen_transfer_failure(msg!(
                    "無法啟動選檔：{e}",
                    "Cannot start file picker: {e}"
                ));
            }
        }
    }
    fn poll_picker(&mut self, ctx: &egui::Context) {
        if self.picker.as_ref().is_some_and(|p| p.join.is_finished()) {
            let picker = self.picker.take().unwrap();
            let result = picker.join.join();
            let worker_failure = || {
                if picker.native {
                    msg!("選檔工作異常結束", "File picker failed")
                } else {
                    msg!("來源查驗工作異常結束", "File source check failed")
                }
            };
            let import = self.import_target.take();
            self.focus_grid = true;
            if self.ws.picker_exit_pending() {
                let failure = match result {
                    Ok(Some(Err(e))) => Some(e),
                    Err(_) => Some(worker_failure()),
                    _ => None,
                };
                if let Some(error) = failure {
                    self.ws.unseen_transfer_failure(error);
                }
            } else if !picker.ignored {
                match result {
                    Ok(Some(Ok(r))) if import.is_some() => {
                        let target = import.unwrap();
                        if self.ws.target_valid(target) {
                            let mut dialog = TransferDialog::file(target, r);
                            dialog.set_default_fill(&self.preferences.applied.gap_fill);
                            self.transfer = Some(dialog);
                            ctx.request_repaint();
                        } else {
                            self.ws
                                .unseen_transfer_failure(msg!("目標已變更", "Target changed"));
                        }
                    }
                    Ok(Some(Ok(r))) => {
                        if self.ws.waiting_full() {
                            ctx.request_repaint();
                        } else if self.pending_open.is_some() || self.ws.closing() {
                            self.ws.unseen_transfer_failure(msg!(
                                "已有等候開啟或正在關閉",
                                "A request is waiting or closing"
                            ));
                        } else if self.ws.open_incumbent() {
                            self.pending_open = Some(r)
                        } else {
                            self.ws.launch_open(r, ctx)
                        }
                    }
                    Ok(Some(Err(e))) => self.ws.unseen_transfer_failure(e),
                    Ok(None) => self.ws.success(msg!(
                        "未選取檔案，可再試",
                        "No file selected. Retry available."
                    )),
                    Err(_) => self.ws.unseen_transfer_failure(worker_failure()),
                }
            }
            if self.ws.picker_exit_pending() {
                // Picker source verification or worker failure is still a
                // genuine error during shutdown; ordinary cancel is silent.
                self.ws.finish_picker_exit();
            }
        }
        if self.picker.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100))
        }
    }
    fn history_action(&self, redo: bool) -> (bool, String) {
        let lang = self.ws.lang;
        let s = self.ws.history_summary();
        let next = if redo { s.next_redo } else { s.next_undo };
        let edit_operation = if redo {
            s.next_redo_operation
        } else {
            s.next_undo_operation
        };
        let operation = if redo {
            lang.text("重做", "Redo")
        } else {
            lang.text("復原", "Undo")
        };
        let draft = !redo && self.grid.draft.is_some();
        let (available, details) = match self.ws.active_tab() {
            None => (false, lang.text("無文件", "No document").into()),
            Some(t) if t.invalid => (false, lang.text("失效", "Invalid").into()),
            Some(t) if t.error.is_some() => (false, lang.text("讀取失敗", "Read failed").into()),
            Some(t) if t.can_edit() && !t.editable() => {
                (false, lang.text("工作進行中", "Work in progress").into())
            }
            Some(t) if !t.editable() => (false, t.state_label(lang).into()),
            Some(_) if draft => (
                true,
                lang.text(
                    "取消尚未輸入完整的 HEX 位元組",
                    "Cancel incomplete HEX byte",
                )
                .into(),
            ),
            Some(_) => match next {
                Some(r) => (
                    true,
                    format!(
                        "{} · 0x{:X}–0x{:X} · {} {}",
                        match edit_operation {
                            Some(EditOperation::Insert) => lang.text("插入", "Insert"),
                            Some(EditOperation::Delete) => lang.text("刪除", "Delete"),
                            Some(EditOperation::Expand) => lang.text("擴充", "Expand"),
                            Some(EditOperation::Crop) => lang.text("裁切", "Crop"),
                            _ => lang.text("覆寫", "Overwrite"),
                        },
                        r.start(),
                        r.end() - 1,
                        r.len(),
                        lang.bytes(r.len())
                    ),
                ),
                None => (false, lang.text("無歷史", "No history").into()),
            },
        };
        let details = if available
            && !draft
            && let Some(r) = if redo {
                s.next_redo_replacement
            } else {
                s.next_undo_replacement
            } {
            tr!(
                lang,
                "取代 · {} {} · {} {} · {details}",
                "Replace · {} {} · {} {} · {details}",
                r.hits,
                lang.match_unit(r.hits),
                r.written,
                lang.bytes(r.written)
            )
        } else {
            details
        };
        let details = if available && !draft {
            if let Some((from, to)) = if redo {
                s.next_redo_defined
            } else {
                s.next_undo_defined
            } {
                tr!(
                    lang,
                    "{details}（位址跨度）· 有效資料：{from} → {to} {}",
                    "{details} (Address span) · Defined: {from} → {to} {}",
                    lang.bytes(to)
                )
            } else {
                details
            }
        } else {
            details
        };
        let hint = tr!(
            lang,
            "{operation}：{details}\n復原 {} · 重做 {} · 合計 {}/{} · {} / {} 位元組",
            "{operation}: {details}\nUndo {} · Redo {} · Total {}/{} · {} / {} Bytes",
            s.undo,
            s.redo,
            s.steps,
            HISTORY_STEPS,
            s.bytes,
            HISTORY_BYTES
        );
        (available, hint)
    }
    fn edit_disabled_hint(&self, require_selection: bool) -> &str {
        let lang = self.ws.lang;
        match self.ws.active_tab() {
            None => lang.text("無文件", "No document"),
            Some(t) if t.invalid => lang.text("失效", "Invalid"),
            Some(t) if t.error.is_some() => lang.text("讀取失敗", "Read failed"),
            Some(t) if t.can_edit() && !t.editable() => lang.text("工作進行中", "Work in progress"),
            Some(t) if !t.editable() => t.state_label(lang),
            Some(t) if require_selection && t.position.selection.is_none() => {
                lang.text("無選區", "No selection")
            }
            _ => "",
        }
    }
    fn edit_menu_disabled_hint(&self, command: Command, insert_mode: bool) -> &str {
        let lang = self.ws.lang;
        let sparse = self
            .ws
            .active_tab()
            .is_some_and(|t| t.format == Format::IntelHex);
        let reason = self.edit_disabled_hint(
            matches!(command, Command::Repeat(_) | Command::Delete)
                || command == Command::Sequence && (!insert_mode || sparse),
        );
        if reason.is_empty() && sparse && command == Command::Resize {
            lang.text(
                "Intel HEX · 調整大小不可用",
                "Intel HEX · Resize unavailable",
            )
        } else {
            reason
        }
    }
    // Starting a comparison from an ordinary document is also a
    // target-bound gesture. The tab revision prevents a previous press
    // from gaining a new target even after an A → B → A transition.
    fn command_scope(&self) -> (Option<DocumentId>, u64, u64, Option<compare::Gesture>) {
        (
            self.ws.active,
            self.ws.tab_revision(),
            self.gesture_epoch,
            self.compare_gesture(),
        )
    }
    fn scrollable_menu_button(
        ui: &mut egui::Ui,
        title: &str,
        contents: impl FnOnce(&mut egui::Ui),
    ) -> egui::InnerResponse<Option<()>> {
        ui.menu_button(title, scroll_menu(contents))
    }
    fn menu(&mut self, ui: &mut egui::Ui, draft_at_press: Option<DocumentId>) {
        let lang = self.ws.lang;
        let mut command = None;
        let any = self.ws.active.is_some() || self.help.open;
        let comparing = self.ws.comparison_active();
        let command_scope = self.command_scope();
        let searchable = self.ws.active_tab().is_some_and(|t| !t.invalid) || comparing;
        let no_source = lang.text("請先開啟有效文件", "Open a valid document first");
        let selection = self
            .ws
            .active_tab()
            .is_some_and(|t| t.position.selection.is_some())
            || comparing
                && self
                    .ws
                    .comparison()
                    .is_some_and(|c| !c.view.bounds[c.view.side].is_empty());
        let enabled = !self.modal();
        let editable = self.ws.active_tab().is_some_and(|t| t.editable());
        let settings = self.pending_dialog.is_none();
        let insert_mode = self
            .ws
            .active_tab()
            .is_some_and(|t| t.mode == EditMode::Insert);
        let settings_hint = lang.text("請先處理原設定", "Resolve previous settings first");
        // The menu bar itself is a global interaction owner (language,
        // theme and menu navigation survive a document change). Bind only
        // comparison commands that use the current target to the press scope.
        let difference_step = self.compare_command_semantic(Command::CompareDifference(false));
        let search_step = self.compare_command_semantic(Command::Step(false));
        let target_item = |ui: &mut egui::Ui, scoped: bool, available, label: &str, command| {
            if scoped {
                let semantic = match command {
                    Command::CompareDifference(_) => difference_step,
                    Command::Step(_) => search_step,
                    _ => None,
                };
                ui.push_id(("command-target", command_scope, semantic, label), |ui| {
                    ui.add_enabled(available, menu_button(label))
                })
                .inner
            } else {
                ui.add_enabled(available, menu_button(label))
            }
        };
        ui.add_enabled_ui(enabled, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                let popup_was_open = egui::Popup::is_any_open(ui.ctx());
                let file = Self::scrollable_menu_button(ui, lang.text("檔案", "File"), |ui| {
                    if ui
                        .add_enabled(
                            settings,
                            menu_button(lang.text("新增 (Ctrl+N)", "New (Ctrl+N)")),
                        )
                        .on_disabled_hover_text(settings_hint)
                        .clicked()
                    {
                        command = Some(Command::New);
                        ui.close();
                    }
                    for (i, c, available) in [
                        (0, Command::Open(false), true),
                        (1, Command::Open(true), true),
                    ] {
                        if target_item(
                            ui,
                            comparing && matches!(c, Command::Close(Close::Page(_))),
                            available,
                            command_labels(lang)[i],
                            c,
                        )
                        .clicked()
                        {
                            command = Some(c);
                            ui.close()
                        }
                        if i == 1 {
                            ui.menu_button(lang.text("最近開啟", "Recent files"), |ui| {
                                menu_rows(ui);
                                self.recent_list(ui, true);
                            });
                        }
                    }
                    ui.separator();
                    let save = self.ws.active.and_then(|id| self.ws.save_key(id));
                    for (mode, label) in [
                        (
                            SaveMode::Normal,
                            lang.text("儲存 (Ctrl+S)", "Save (Ctrl+S)"),
                        ),
                        (
                            SaveMode::Copy,
                            lang.text("另存新檔 (Ctrl+Shift+S)", "Save As (Ctrl+Shift+S)"),
                        ),
                        (
                            SaveMode::Copy,
                            lang.text("變更格式另存", "Save in another format"),
                        ),
                        (
                            SaveMode::Options,
                            lang.text("本次儲存選項", "Save options for this file"),
                        ),
                    ] {
                        if ui
                            .push_id((command_scope, save, mode, label), |ui| {
                                let response = ui.add_enabled(save.is_some(), menu_button(label));
                                if mode == SaveMode::Normal && save.is_some_and(|k| k.backup) {
                                    response.on_hover_text(lang.text(
                                        "覆寫原檔時保留一代 .bak",
                                        "Keep one .bak when replacing the original",
                                    ))
                                } else {
                                    response
                                }
                            })
                            .inner
                            .clicked()
                            && let Some(k) = save
                        {
                            command = Some(Command::Save(k.id, mode));
                            ui.close()
                        }
                    }
                    if let Some((k, r, ..)) =
                        self.ws.active_tab().and_then(|t| t.pending_save.as_ref())
                        && ui
                            .push_id(("retry-save", command_scope, k), |ui| {
                                ui.add_enabled(
                                    !self.ws.open_incumbent()
                                        && self.ws.queued.is_none()
                                        && self.ws.active_tab().is_some_and(|t| k.matches(t)),
                                    egui::Button::new(format!(
                                        "{} · {}",
                                        lang.text(
                                            "重新核對並更新分頁",
                                            "Recheck file and update tab"
                                        ),
                                        source_text(&r.destination)
                                    ))
                                    .wrap(),
                                )
                                .on_hover_text(source_text(&r.destination))
                            })
                            .inner
                            .clicked()
                    {
                        command = Some(Command::RetrySave);
                        ui.close()
                    }
                    ui.separator();
                    if target_item(
                        ui,
                        comparing,
                        editable && settings && !self.ws.open_incumbent(),
                        import(lang),
                        Command::Import,
                    )
                    .clicked()
                    {
                        command = Some(Command::Import);
                        ui.close();
                    }
                    let key = self.ws.export_key();
                    if ui
                        .push_id(("export", key), |ui| {
                            ui.add_enabled(key.is_some(), menu_button(export::label(lang)))
                        })
                        .inner
                        .on_disabled_hover_text(lang.text(
                            "請在目前分頁或比較作用側選取有效資料",
                            "Select available data on this tab or the active comparison side",
                        ))
                        .clicked()
                    {
                        command = Some(Command::Export);
                        ui.close()
                    }
                    ui.separator();
                    if ui
                        .add_enabled(
                            !self.ws.open_incumbent() && self.ws.queued.is_none(),
                            egui::Button::new(
                                lang.text("檢查殘留暫存檔…", "Check for leftover temporary files…"),
                            ),
                        )
                        .clicked()
                    {
                        self.inspect_destination();
                        ui.close()
                    }
                    for path in self.ws.output.frozen.clone() {
                        if ui
                            .button(format!(
                                "{} · {}",
                                lang.text("只重新檢查檔案", "Recheck file only"),
                                source_text(&path)
                            ))
                            .on_hover_text(source_text(&path))
                            .clicked()
                        {
                            self.ws.inspect_output(path, true, ui.ctx());
                            ui.close()
                        }
                    }
                    ui.separator();
                    for (i, c, available) in [
                        (
                            2,
                            if self.help.active {
                                Command::HelpClose
                            } else {
                                Command::Close(Close::Page(self.ws.active.unwrap_or(0)))
                            },
                            any,
                        ),
                        (3, Command::Close(Close::All), any),
                        (7, Command::Close(Close::Exit), true),
                    ] {
                        if target_item(
                            ui,
                            comparing && matches!(c, Command::Close(Close::Page(_))),
                            available,
                            command_labels(lang)[i],
                            c,
                        )
                        .clicked()
                        {
                            command = Some(c);
                            ui.close()
                        }
                        if i == 3 {
                            ui.separator();
                        }
                    }
                });
                let edit = Self::scrollable_menu_button(ui, lang.text("編輯", "Edit"), |ui| {
                    for (i, c) in [(0, Command::Undo), (1, Command::Redo)] {
                        let (available, hint) = self.history_action(c == Command::Redo);
                        if target_item(ui, comparing, available, edit_labels(lang)[i], c)
                            .on_hover_text(&hint)
                            .on_disabled_hover_text(&hint)
                            .clicked()
                        {
                            command = Some(c);
                            ui.close();
                        }
                    }
                    ui.separator();
                    for (i, c) in [(5, Command::Range), (6, Command::All)] {
                        if target_item(ui, comparing, selection, command_labels(lang)[i], c)
                            .clicked()
                        {
                            command = Some(c);
                            ui.close()
                        }
                    }
                    ui.separator();
                    for (label, c, allowed) in [
                        (
                            copy(lang),
                            Command::Copy,
                            if comparing {
                                self.ws
                                    .comparison()
                                    .is_some_and(|c| self.ws.compare_copy_available(&c.view))
                            } else {
                                self.ws.copy_target().is_some() && !self.ws.open_incumbent()
                            },
                        ),
                        (
                            paste(lang),
                            Command::Paste,
                            editable && settings && !self.ws.open_incumbent(),
                        ),
                        (
                            lang.text("覆寫／插入 (Insert)", "Toggle mode (Insert)"),
                            Command::ToggleMode,
                            editable,
                        ),
                        (
                            lang.text("序列寫入 (Enter)", "Sequence write (Enter)"),
                            Command::Sequence,
                            editable
                                && settings
                                && (selection
                                    || (insert_mode
                                        && self
                                            .ws
                                            .active_tab()
                                            .is_some_and(|t| t.format == Format::Binary))),
                        ),
                        (
                            lang.text("重複寫入 (Ctrl+R)", "Repeat write (Ctrl+R)"),
                            Command::Repeat(EditKind::Overwrite),
                            editable && settings && selection,
                        ),
                        (
                            lang.text("填滿選區", "Fill selection"),
                            Command::Repeat(EditKind::Fill),
                            editable && settings && selection,
                        ),
                        (
                            lang.text("檔尾追加", "Append at EOF"),
                            Command::Append,
                            editable && settings,
                        ),
                        (
                            lang.text("範圍刪除 (Delete)", "Delete range (Delete)"),
                            Command::Delete,
                            editable && settings && selection,
                        ),
                        (
                            lang.text("調整檔案大小", "Resize file"),
                            Command::Resize,
                            editable
                                && settings
                                && self
                                    .ws
                                    .active_tab()
                                    .is_some_and(|t| t.format == Format::Binary),
                        ),
                    ] {
                        if matches!(c, Command::ToggleMode | Command::Delete) {
                            ui.separator();
                        }
                        if target_item(ui, comparing, allowed, label, c)
                            .on_disabled_hover_text(if !settings && c != Command::ToggleMode {
                                settings_hint
                            } else {
                                self.edit_menu_disabled_hint(c, insert_mode)
                            })
                            .clicked()
                        {
                            command = Some(c);
                            ui.close();
                        }
                    }
                });
                let search_menu =
                    Self::scrollable_menu_button(ui, lang.text("搜尋", "Search"), |ui| {
                        if comparing && let Some(c) = self.ws.comparison() {
                            ui.label(format!(
                                "{} · {}",
                                if c.view.side == 0 { "A" } else { "B" },
                                c.view.labels[c.view.side]
                            ));
                        }
                        for (label, c) in search::commands(lang) {
                            if target_item(
                                ui,
                                comparing,
                                searchable
                                    && (c != Command::Replace || self.ws.edit_target().is_some()),
                                label,
                                c,
                            )
                            .on_disabled_hover_text(no_source)
                            .clicked()
                            {
                                command = Some(c);
                                ui.close()
                            }
                        }
                        ui.separator();
                        if target_item(
                            ui,
                            comparing,
                            selection,
                            command_labels(lang)[4],
                            Command::Jump,
                        )
                        .clicked()
                        {
                            command = Some(Command::Jump);
                            ui.close()
                        }
                        ui.add_enabled_ui(!comparing && self.bookmark_target().is_some(), |ui| {
                            ui.menu_button(lang.text("書籤", "Bookmarks"), |ui| {
                                menu_rows(ui);
                                if let Some(target) = self.bookmark_target() {
                                    for (label, action) in bookmarks::commands(lang) {
                                        if ui
                                            .push_id((target, label), |ui| {
                                                ui.add_enabled(
                                                    self.bookmark_enabled(target, action),
                                                    menu_button(label),
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            command = Some(Command::Bookmark(action, target));
                                            ui.close();
                                        }
                                    }
                                }
                            });
                        });
                    });
                let compare_menu =
                    Self::scrollable_menu_button(ui, lang.text("比較", "Compare"), |ui| {
                        for (label, c, enabled) in self.compare_commands(lang) {
                            if matches!(
                                c,
                                Command::CompareDifference(true) | Command::CompareLayout
                            ) {
                                ui.separator();
                            }
                            let response = if c == Command::CompareList {
                                let open = self.ws.comparison().is_some_and(|c| c.list_open);
                                let r = ui
                                    .push_id(("difference-list-menu", command_scope), |ui| {
                                        ui.add_enabled(enabled, menu_button(label).selected(open))
                                    })
                                    .inner;
                                if open
                                    && self
                                        .comparison_ui
                                        .dock_plan
                                        .is_some_and(|p| p.shared.is_some())
                                {
                                    r.on_hover_text(
                                        lang.text("可在右欄切換", "Switch in the right panel"),
                                    )
                                } else {
                                    r
                                }
                            } else {
                                target_item(ui, true, enabled, label, c)
                            };
                            if response.clicked() {
                                command = Some(c);
                                ui.close();
                            }
                        }
                    });
                let tools = Self::scrollable_menu_button(ui, lang.text("工具", "Tools"), |ui| {
                    let target = self
                        .ws
                        .active_tab()
                        .map(|t| (t.id, t.identity(), t.content_version()));
                    if ui
                        .push_id((target, self.ws.tab_revision()), |ui| {
                            ui.add_enabled(
                                target.is_some() && !self.ime,
                                menu_button(checksum::title(lang)),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        self.show_checksum = true;
                        self.help.claim_surface(
                            help::Surface::Checksum,
                            self.ws.active,
                            self.ws.tab_revision(),
                        );
                        ui.close();
                    }
                    if self.ws.comparison_active() {
                        ui.label(
                            lang.text("請回來源分頁校驗", "Return to a source tab to calculate"),
                        );
                    }
                    if ui.add_enabled(!self.ime, menu_button("Option Table…")).clicked() {
                        self.start_table(ui.ctx());
                        ui.close();
                    }
                    let permission = self.ws.array_permission();
                    let button = ui
                        .push_id(
                            self.ws.active_tab().map(|t| {
                                (
                                    t.identity(),
                                    t.content_version(),
                                    t.position.selection_revision(),
                                )
                            }),
                            |ui| {
                                target_item(
                                    ui,
                                    true,
                                    permission.is_ok() && !self.ime,
                                    array_label(lang),
                                    Command::Array,
                                )
                            },
                        )
                        .inner;
                    if let Err(reason) = permission {
                        button.on_disabled_hover_text(reason.get(lang));
                        ui.label(reason.get(lang));
                    } else if button.clicked() {
                        command = Some(Command::Array);
                        ui.close();
                    }
                });
                let view = Self::scrollable_menu_button(ui, lang.text("檢視", "View"), |ui| {
                    ui.menu_button(lang.text("設定", "Settings"), |ui| {
                        menu_rows(ui);
                        for (index, label) in settings::categories(lang).into_iter().enumerate() {
                            if ui.add(menu_button(label)).clicked() {
                                self.open_preferences(ui.ctx());
                                self.layout.state.settings_category = index as u8;
                                egui::Popup::close_all(ui.ctx());
                            }
                        }
                    });
                    if ui
                        .button(lang.text("重設視窗配置", "Reset window layout"))
                        .clicked()
                    {
                        self.inspecting = false;
                        self.layout.reset(ui.ctx());
                        ui.close();
                    }
                    ui.separator();
                    let inspector = ui.add_enabled(
                        !self.help.active,
                        check_box(&mut self.inspecting, inspection::title(lang)),
                    );
                    if inspector.changed() && self.inspecting {
                        self.option_panel.tab = false;
                        self.help.claim_surface(
                            help::Surface::Inspector,
                            self.ws.active,
                            self.ws.tab_revision(),
                        );
                    }
                    let inspector = if self.inspecting
                        && comparing
                        && self
                            .comparison_ui
                            .dock_plan
                            .is_some_and(|p| p.shared.is_some())
                    {
                        inspector
                            .on_hover_text(lang.text("可在右欄切換", "Switch in the right panel"))
                    } else {
                        inspector
                    };
                    if inspector.clicked() {
                        ui.close();
                    }
                    if ui.add_enabled(!self.help.active, check_box(&mut self.option_panel.shown, lang.text("Option 面板", "Option panel"))).changed() {
                        if self.option_panel.shown {
                            self.inspecting = true;
                            self.option_panel.tab = true;
                            if comparing { self.comparison_ui.dock_choice = compare_layout::Aux::Inspector; }
                            self.help.claim_surface(help::Surface::OptionPanel,self.ws.active,self.ws.tab_revision());
                        } else if self.option_panel.tab {
                            self.inspecting = false;
                        }
                        ui.close();
                    }
                    ui.separator();
                    if ui.add(check_box(
                            &mut self.layout.state.toolbar,
                            lang.text("工具列", "Toolbar"),
                        ))
                        .clicked()
                    {
                        ui.close();
                    }
                    ui.separator();
                    if let Some(t) = self.ws.active_tab_mut() {
                        ui.menu_button(lang.text("位址單位", "Address unit"), |ui| {
                            menu_rows(ui);
                            for (unit, label) in unit_options(lang) {
                                if ui
                                    .selectable_label(t.position.unit == unit, label)
                                    .clicked()
                                {
                                    t.set_address_unit(unit);
                                    self.focus_grid = true;
                                    self.grid.draft = None;
                                    self.grid.broke_edit = true;
                                    ui.close();
                                }
                            }
                        });
                    }
                    for (index, (value, label)) in [
                        self.view.lines,
                        self.view.ascii,
                        self.view.hover,
                        self.view.current_row,
                        self.view.columns,
                        self.view.sub_columns,
                    ]
                    .into_iter()
                    .zip(grid_labels(lang))
                    .enumerate()
                    {
                        let mut chosen = value;
                        if ui.add(check_box(&mut chosen, label)).clicked() {
                            let p = self.open_preferences(ui.ctx());
                            match index {
                                0 => p.grid.lines = chosen,
                                1 => p.grid.ascii = chosen,
                                2 => p.grid.hover = chosen,
                                3 => p.grid.current_row = chosen,
                                4 => p.grid.columns = chosen,
                                _ => p.grid.sub_columns = chosen,
                            }
                            self.layout.state.settings_category = 1;
                            ui.close();
                        }
                    }
                });
                let help_menu =
                    Self::scrollable_menu_button(ui, lang.text("說明", "Help"), |ui| {
                        for (label, c) in [
                            (
                                lang.text("使用手冊 (F1)", "User manual (F1)"),
                                Command::Help,
                            ),
                            (
                                lang.text("快捷鍵", "Keyboard shortcuts"),
                                Command::HelpShortcuts,
                            ),
                            (
                                lang.text("關於 BinEditor Tool", "About BinEditor Tool"),
                                Command::About,
                            ),
                        ] {
                            if ui.add(menu_button(label)).clicked() {
                                command = Some(c);
                                ui.close();
                            }
                        }
                    });
                // Let all seven menus claim their space before adding the
                // read-only indicator. It never changes mode or wraps the bar.
                if self.layout.is_local_settings() {
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let color = ui.visuals().text_color();
                    let remaining = ui.available_width();
                    for label in [
                        lang.text("獨立設定", "Local settings"),
                        lang.text("獨立", "Local"),
                    ] {
                        let text = ui.painter().layout_no_wrap(label.into(), font.clone(), color);
                        let size = text.size() + egui::vec2(10., 0.);
                        if remaining < size.x {
                            continue;
                        }
                        let right = ui.available_rect_before_wrap().right();
                        let (_, space) = ui.allocate_space(egui::vec2(remaining, size.y));
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(right - size.x, space.center().y - size.y / 2.),
                            size,
                        );
                        ui.painter().rect_filled(rect, 3., ui.visuals().faint_bg_color);
                        ui.painter().galley(rect.center() - text.size() / 2., text, color);
                        ui.interact(rect, ui.scope_id().with("local-settings-label"), egui::Sense::hover())
                            .on_hover_text(lang.text(
                                "設定、最近開啟紀錄與書籤存放在程式旁的 config 資料夾。",
                                "Settings, recent files and bookmarks are stored in the config folder next to the application.",
                            ));
                        break;
                    }
                }
                // Clicking any title releases grid focus later in this frame.
                // Moving between titles opens a sibling by hover, so keep the
                // original owner for the entire menu bar interaction.
                let menu_visible = [
                    file,
                    edit,
                    search_menu,
                    compare_menu,
                    tools,
                    view,
                    help_menu,
                ]
                .iter()
                .any(|menu| menu.inner.is_some());
                if !menu_visible
                    || !enabled
                    || self.ime
                    || ui.input(|i| {
                        !i.focused || i.events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
                    })
                {
                    self.menu_grid_owner = None;
                    self.search.menu_owner = None;
                } else if !popup_was_open {
                    self.search.menu_owner = self
                        .owns_search(ui.ctx())
                        .then(|| ui.ctx().memory(|m| m.focused()).unwrap());
                    self.menu_grid_owner = self
                        .ws
                        .active
                        .filter(|_| ui.memory(|m| m.has_focus(grid::grid_id())));
                } else if self.menu_grid_owner != self.ws.active {
                    self.menu_grid_owner = None;
                }
            })
        });
        if self.layout.state.toolbar {
            ui.add_enabled_ui(enabled, |ui| {
                if !comparing && ui.max_rect().width()<800. {
                    ui.spacing_mut().item_spacing.x=2.;
                    ui.spacing_mut().button_padding.x=2.;
                    ui.spacing_mut().combo_width=70.;
                }
                if comparing
                    && ui.ctx().content_rect().height() <= 500.
                    && ui.max_rect().width() < 800.
                {
                    ui.style_mut()
                        .text_styles
                        .insert(egui::TextStyle::Button, egui::FontId::proportional(12.));
                    ui.spacing_mut().button_padding = egui::vec2(2., 1.);
                    ui.spacing_mut().item_spacing = egui::vec2(4., 2.);
                    ui.spacing_mut().interact_size.y = 18.;
                }
                ui.horizontal_wrapped(|ui| {
                    if comparing {
                        if let Some(c) = self.compare_toolbar(ui) {
                            command = Some(c);
                        }
                        return;
                    }
                    if toolbar::button(
                        ui,
                        settings,
                        Icon::New,
                        lang.text("新增", "New"),
                        "Ctrl+N",
                        settings_hint,
                        false,
                    )
                    .clicked()
                    {
                        command = Some(Command::New);
                    }
                    if toolbar::button(
                        ui,
                        true,
                        Icon::Open,
                        lang.text("開啟", "Open"),
                        "Ctrl+O",
                        "",
                        false,
                    )
                    .clicked()
                    {
                        command = Some(Command::Open(false));
                    }
                    let save = self.ws.active.and_then(|id| self.ws.save_key(id));
                    if ui
                        .push_id(("save", command_scope, save), |ui| {
                            toolbar::button(
                                ui,
                                save.is_some(),
                                Icon::Save,
                                lang.text("儲存", "Save"),
                                "Ctrl+S",
                                if save.is_some_and(|k| k.backup) {
                                    toolbar::Hint::Always(lang.text(
                                        "覆寫原檔時保留一代 .bak",
                                        "Keep one .bak when replacing the original",
                                    ))
                                } else {
                                    toolbar::Hint::Disabled(
                                        lang.text(
                                            "目前沒有可儲存的文件",
                                            "No document can be saved",
                                        ),
                                    )
                                },
                                false,
                            )
                        })
                        .inner
                        .clicked()
                        && let Some(k) = save
                    {
                        command = Some(Command::Save(k.id, SaveMode::Normal));
                    }
                    ui.separator();
                    for (label, c) in [
                        (lang.text("復原", "Undo"), Command::Undo),
                        (lang.text("重做", "Redo"), Command::Redo),
                    ] {
                        let (available, hint) = self.history_action(c == Command::Redo);
                        let undo = c == Command::Undo;
                        let draft_press =
                            undo && draft_at_press.is_some_and(|id| Some(id) == self.ws.active);
                        // A draft-only Undo stays enabled for this gesture even
                        // after the generic pointer cancellation clears the draft.
                        let draft_gesture = undo
                            && self
                                .undo_draft_press
                                .is_some_and(|id| Some(id) == self.ws.active);
                        let response = ui
                            .push_id((command_scope, label), |ui| {
                                toolbar::button(
                                    ui,
                                    available || draft_press || draft_gesture,
                                    if undo { Icon::Undo } else { Icon::Redo },
                                    label,
                                    if undo {
                                        "Ctrl+Z"
                                    } else {
                                        "Ctrl+Y / Ctrl+Shift+Z"
                                    },
                                    toolbar::Hint::Always(&hint),
                                    false,
                                )
                            })
                            .inner;
                        let pointer_click = response.clicked_by(egui::PointerButton::Primary);
                        if draft_press && (response.is_pointer_button_down_on() || pointer_click) {
                            self.undo_draft_press = draft_at_press;
                        }
                        if response.clicked() {
                            // Keyboard/accessibility activation is not the pending
                            // pointer gesture and must not consume its intent.
                            if undo && pointer_click && self.undo_draft_press.take().is_some() {
                                self.cancel_edit();
                                self.focus_grid = true;
                                ui.ctx().request_repaint();
                            } else {
                                command = Some(c);
                            }
                        }
                    }
                    ui.separator();
                    if ui
                        .push_id((command_scope, "find"), |ui| {
                            toolbar::button(
                                ui,
                                searchable,
                                Icon::Find,
                                lang.text("搜尋 HEX", "Find HEX"),
                                "Ctrl+F",
                                no_source,
                                false,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        command = Some(Command::Find);
                    }
                    if ui
                        .push_id((command_scope, "go"), |ui| {
                            toolbar::button(
                                ui,
                                selection,
                                Icon::Go,
                                lang.text("跳至", "Go to"),
                                "Ctrl+G",
                                no_source,
                                false,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        command = Some(Command::Jump);
                    }
                    ui.separator();
                    if ui
                        .push_id((command_scope, "repeat"), |ui| {
                            toolbar::button(
                                ui,
                                editable && settings && selection,
                                Icon::Repeat,
                                lang.text("重複寫入", "Repeat write"),
                                "Ctrl+R",
                                if !settings {
                                    settings_hint
                                } else {
                                    self.edit_disabled_hint(true)
                                },
                                false,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        command = Some(Command::Repeat(EditKind::Overwrite));
                    }
                    if ui
                        .push_id(("ordinary-comparison", command_scope), |ui| {
                            toolbar::button(
                                ui,
                                !self.help.active,
                                Icon::Compare,
                                lang.text("比較", "Compare"),
                                "Ctrl+M",
                                "",
                                false,
                            )
                        })
                        .inner
                        .clicked()
                    {
                        command = Some(Command::ComparePick);
                    }
                    ui.separator();
                    if let Some(t) = self.ws.active_tab() {
                        if t.permission != Permission::Editable {
                            ui.strong(lang.text("唯讀","Read-only")).on_hover_text(t.state_label(lang));
                        } else {
                            ui.push_id((command_scope, "mode"), |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 1.;
                                    for (target, label, tip) in [
                                      (EditMode::Overwrite,lang.text("覆寫","Overwrite"),lang.text("覆寫原有資料，長度不變。","Overwrite without changing length.")),
                                      (EditMode::Insert,lang.text("插入","Insert"),lang.text("插入後，後續資料向後移動。","Insert and shift following bytes forward."))
                                    ]{
                                        let r = ui.add_enabled(editable, |ui: &mut egui::Ui| {
                                            mode_segment(ui, t.mode == target, label, target == EditMode::Insert)
                                        });
                                        if r.on_hover_text(format!("{tip} (Insert)"))
                                            .on_disabled_hover_text(self.edit_disabled_hint(false))
                                            .clicked() && t.mode != target
                                        {
                                            command = Some(Command::SetMode(target));
                                        }
                                    }
                                });
                            });
                        }
                    }
                    ui.separator();
                    if let Some(t) = self.ws.active_tab_mut() {
                        details::hint(ui, lang.text(
                            "顯示位址 × 每位址位元組數 = 該組起始 Byte 位址。",
                            "Multiply the display address by the unit size to get the first byte address.",
                        ));
                        egui::ComboBox::from_id_salt(("address-unit", command_scope))
                            .selected_text(
                                unit_options(lang)
                                    .iter()
                                    .find(|(u, _)| *u == t.position.unit)
                                    .unwrap()
                                    .1,
                            )
                            .show_ui(ui, |ui| {
                                for (unit, label) in unit_options(lang) {
                                    if ui
                                        .selectable_label(t.position.unit == unit, label)
                                        .clicked()
                                    {
                                        t.set_address_unit(unit);
                                        ui.close();
                                        self.focus_grid = true;
                                        self.grid.draft = None;
                                        self.grid.broke_edit = true;
                                    }
                                }
                            });
                    }
                })
            });
        }
        if let Some(c) = command
            && self.compare_pointer_allowed()
        {
            self.execute(c, ui.ctx())
        }
    }
    fn tabs(&mut self, ui: &mut egui::Ui) {
        let lang = self.ws.lang;
        let mut select = None;
        let mut close = None;
        let mut choose_pair = None;
        let mut save = None;
        let mut compare_return = false;
        let mut manual_select = false;
        let mut manual_close = false;
        let enabled = (!self.modal() || self.transfer.is_some() && !self.ime)
            && self.compare_pointer_allowed();
        let command_scope = self.command_scope();
        ui.add_enabled_ui(enabled, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("tab-strip")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for t in &self.ws.tabs {
                            ui.push_id(t.id, |ui| {
                                let r = ui
                                    .selectable_label(
                                        self.ws.active == Some(t.id),
                                        if t.modified() {
                                            format!("● {}", t.name().get(lang))
                                        } else {
                                            t.name().get(lang).to_owned()
                                        },
                                    )
                                    .on_hover_text(format!(
                                        "{}\n{} · {} / {}",
                                        t.source_label().get(lang),
                                        t.state_label(lang),
                                        if t.format == Format::IntelHex {
                                            "Intel HEX"
                                        } else {
                                            "BIN"
                                        },
                                        match t.storage {
                                            bineditor_tool_core::StorageKind::Paged =>
                                                lang.text("分頁讀取", "Paged"),
                                            bineditor_tool_core::StorageKind::Sparse =>
                                                lang.text("稀疏", "Sparse"),
                                            bineditor_tool_core::StorageKind::Contiguous =>
                                                lang.text("連續", "Contiguous"),
                                        }
                                    ));
                                if r.clicked() {
                                    select = Some(t.id)
                                }
                                if r.middle_clicked() {
                                    close = Some(t.id)
                                }
                                r.context_menu(scroll_menu(|ui| {
                                    ui.set_max_width(420.);
                                    ui.label(t.source_label().get(lang));
                                    let key = self.ws.save_key(t.id);
                                    for (mode, label) in [
                                        (SaveMode::Normal, lang.text("儲存此頁", "Save this tab")),
                                        (
                                            SaveMode::Copy,
                                            lang.text("此頁另存新檔", "Save this tab as"),
                                        ),
                                    ] {
                                        if ui
                                            .push_id((command_scope, key, mode), |ui| {
                                                ui.add_enabled(
                                                    key.is_some() && !self.help.active,
                                                    menu_button(label),
                                                )
                                            })
                                            .inner
                                            .clicked()
                                        {
                                            save = key.map(|k| (k, mode));
                                            ui.close()
                                        }
                                    }

                                    ui.separator();
                                    if ui
                                        .push_id(("comparison-pair", command_scope), |ui| {
                                            ui.add_enabled(
                                                !self.help.active,
                                                egui::Button::new(lang.text(
                                                    "選擇比較檔案",
                                                    "Choose comparison files",
                                                )),
                                            )
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        choose_pair = Some(t.id);
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui
                                        .add(menu_button(
                                            if self.ws.active == Some(t.id) && !self.help.active {
                                                command_labels(lang)[2]
                                            } else {
                                                lang.text("關閉頁籤", "Close tab")
                                            },
                                        ))
                                        .clicked()
                                    {
                                        close = Some(t.id);
                                        ui.close()
                                    }
                                }));
                                if ui
                                    .small_button("×")
                                    .on_hover_text(command_labels(lang)[2])
                                    .clicked()
                                {
                                    close = Some(t.id)
                                }
                            });
                        }
                        if let Some(c) = self.ws.comparison() {
                            let id = c.page_id;
                            let tab_action_scope = (command_scope, c.revision());
                            ui.push_id(("comparison-tab", id), |ui| {
                                let r = ui.selectable_label(
                                    self.ws.comparison_active(),
                                    lang.text("比較 A / B", "Compare A / B"),
                                );
                                if r.clicked() {
                                    select = Some(id)
                                }
                                if r.middle_clicked() {
                                    close = Some(id)
                                }
                                r.context_menu(scroll_menu(|ui| {
                                    if ui
                                        .push_id(("return", tab_action_scope), |ui| {
                                            ui.button(lang.text("返回編輯", "Return to editing"))
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        compare_return = true;
                                        ui.close();
                                    }
                                    if ui
                                        .push_id(("close", tab_action_scope), |ui| {
                                            ui.button(lang.text("關閉", "Close"))
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        close = Some(id);
                                        ui.close();
                                    }
                                }));
                                if ui
                                    .push_id(("close-button", tab_action_scope), |ui| {
                                        ui.small_button("×")
                                    })
                                    .inner
                                    .clicked()
                                {
                                    close = Some(id)
                                }
                            });
                        }
                        if self.help.open {
                            ui.push_id("manual-tab", |ui| {
                                let r = ui.selectable_label(
                                    self.help.active,
                                    lang.text("使用手冊", "User manual"),
                                );
                                manual_select |= r.clicked();
                                manual_close |= r.middle_clicked();
                                r.context_menu(scroll_menu(|ui| {
                                    if ui.button(lang.text("關閉", "Close")).clicked() {
                                        manual_close = true;
                                        ui.close();
                                    }
                                }));
                                manual_close |= ui.small_button("×").clicked();
                            });
                        }
                    })
                })
        });
        if !self.compare_pointer_allowed() {
            return;
        }
        if (select.is_some() && select != self.ws.active || close.is_some())
            && let Some(mut dialog) = self.transfer.take()
        {
            dialog.cancel(&mut self.ws);
        }
        if let Some((k, mode)) = save {
            self.cancel_edit();
            self.begin_save(k, mode, ui.ctx())
        }
        if let Some(id) = choose_pair {
            self.open_pair(Some(id));
        }
        if compare_return {
            self.help.active = false;
            self.ws.leave_comparison();
            self.focus_grid = true;
        }
        if manual_close {
            self.close_manual(ui.ctx());
        } else if manual_select {
            self.open_manual(ui.ctx(), None);
        }
        if let Some(id) = select {
            self.select_help_page(id);
            if self.ws.active == Some(id) {
                self.remember_click(id);
            }
        }
        if let Some(id) = close {
            self.execute(Command::Close(Close::Page(id)), ui.ctx())
        }
    }
    // Keep actions outside the scrollable message text, so even a very
    // long accumulated failure cannot bury Dismiss, Retry or Withdraw.
    fn work_status_actions(&mut self, ui: &mut egui::Ui) {
        self.output_status(ui, false);
        let lang = self.ws.lang;
        if self.ws.failure.is_some()
            && ui
                .push_id(
                    (
                        "status-dismiss",
                        self.gesture_epoch,
                        self.ws.failure_revision,
                    ),
                    |ui| ui.small_button(lang.text("清除訊息", "Dismiss message")),
                )
                .inner
                .clicked()
        {
            self.ws.dismiss_failures();
        }
        if let Some(key) = self.ws.retry_key()
            && ui
                .push_id(("status-retry", self.gesture_epoch, key), |ui| {
                    ui.small_button(lang.text("重試讀取", "Retry read"))
                })
                .inner
                .clicked()
        {
            self.ws.retry_read(key);
        }
        if let Some(queued) = &self.ws.queued
            && ui
                .push_id(
                    ("status-withdraw", self.gesture_epoch, queued.serial),
                    |ui| {
                        ui.small_button(lang.text("取消等候", "Cancel queued request"))
                            .on_hover_text(self.ws.waiting_label(queued, true))
                    },
                )
                .inner
                .clicked()
        {
            self.ws.withdraw(queued.serial);
        }
    }
    fn failure_rows(ui: &mut egui::Ui, error: &str) -> Vec<(std::ops::Range<usize>, egui::Rect)> {
        let mut rows = Vec::new();
        let mut offset = 0;
        for line in error.split_inclusive('\n') {
            let text =
                egui::RichText::new(line.trim_end_matches('\n')).color(ui.visuals().error_fg_color);
            let galley = egui::WidgetText::from(text).into_galley(
                ui,
                None,
                ui.available_width(),
                egui::FontSelection::Default,
            );
            let origin = ui.label(galley.clone()).rect.min;
            let end = offset + line.len();
            for (i, row) in galley.rows.iter().enumerate() {
                let next = if i + 1 == galley.rows.len() {
                    end
                } else {
                    offset + row.glyphs.iter().map(|g| g.chr.len_utf8()).sum::<usize>()
                };
                let rect = row.rect().translate(origin.to_vec2());
                if ui.is_visible() && ui.clip_rect().contains_rect(rect) {
                    rows.push((offset..next, rect));
                }
                offset = next;
            }
        }
        rows
    }
    fn work_status(&self, ui: &mut egui::Ui) -> Vec<StatusRow> {
        let lang = self.ws.lang;
        let mut rows = Vec::new();
        if let Some(error) = &self.ws.failure {
            if let Some(result) = &self.ws.output.completed {
                ui.label(format!(
                    "{} · {}",
                    lang.text("最近一次輸出", "Latest output"),
                    result.get(lang)
                ));
            }
            rows.extend(Self::failure_rows(ui, error.get(lang)).into_iter().map(
                |(range, rect)| StatusRow {
                    range,
                    rect,
                    tab: None,
                },
            ));
        } else {
            // A settings-store conflict is a low-priority notice, never
            // a document error or an acknowledgement of one. Keep it ahead
            // of routine success messages so a short viewport still shows it.
            if self.ws.active_tab().is_none_or(|t| t.error.is_none())
                && let Some(notice) = self.layout.status_notice(lang)
            {
                ui.label(notice);
            }
            if let Some(notice) = &self.ws.notice {
                ui.label(notice.get(lang));
            }
        }
        if let Some(t) = self.ws.active_tab()
            && let Some(e) = &t.error
        {
            let text = e.get(lang);
            let tab = t.read_event().map(|id| (id, text.len()));
            let visible = Self::failure_rows(ui, text);
            if tab.is_some() {
                rows.extend(
                    visible
                        .into_iter()
                        .map(|(range, rect)| StatusRow { range, rect, tab }),
                )
            }
        }
        if let Some(queued) = &self.ws.queued {
            let name = self.ws.waiting_label(queued, false);
            ui.add(work_label(tr!(
                lang,
                "一件等候 · {name}",
                "One waiting · {name}"
            )))
            .on_hover_text(self.ws.waiting_label(queued, true));
        }
        rows
    }
    fn acknowledge_status(&mut self, ctx: &egui::Context, mut rows: Vec<StatusRow>) {
        if rows.is_empty() || ctx.will_discard() {
            return;
        }
        // Use the current layout and paint list. Area memory also contains
        // windows that closed since the previous frame.
        let windows = ctx.memory(|m| {
            m.layer_ids()
                .filter(|layer| {
                    layer.order > egui::Order::Background && m.areas().is_visible(layer)
                })
                .filter_map(|layer| m.area_rect(layer.id).map(|rect| (layer, rect)))
                .collect::<Vec<_>>()
        });
        ctx.graphics(|g| {
            for (layer, rect) in windows {
                if g.get(layer).is_some_and(|paint| !paint.is_empty()) {
                    rows.retain(|row| !rect.intersects(row.rect));
                }
            }
        });
        for row in rows {
            if let Some((id, len)) = row.tab {
                self.ws.tab_presented(id, len, row.range)
            } else {
                self.ws.status_presented(row.range)
            }
        }
    }
    fn progress_status(&mut self, ui: &mut egui::Ui) {
        let lang = self.ws.lang;
        // Stable, non-scrolling row: long filenames and accumulated errors
        // cannot push the cancel control out of the visible status area.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 24.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_height(24.0);
                let report = self.ws.progress().filter(|r| {
                    let Some(serial) = r.serial else { return true };
                    !(self.pending_dialog.is_some()
                        && self.pending_error.is_none()
                        && !self.modal()
                        && self.ws.dialog_work_serial() == Some(serial)
                        || self.transfer.as_ref().and_then(TransferDialog::work) == Some(serial)
                        || self.size_dialog.as_ref().and_then(SizeDialog::work) == Some(serial)
                        || self.pattern_dialog.as_ref().and_then(PatternDialog::work)
                            == Some(serial))
                });
                if let Some(r) = &report
                    && r.cancellable
                    && ui
                        .push_id(("status-cancel", self.gesture_epoch, r.id), |ui| {
                            ui.add_enabled(
                                !r.cancelling,
                                egui::Button::new(if r.cancelling {
                                    lang.text("正在取消", "Cancelling")
                                } else {
                                    lang.text("取消", "Cancel")
                                }),
                            )
                            .clicked()
                        })
                        .inner
                {
                    self.ws.cancel_progress(r.id);
                }
                self.work_status_actions(ui);
                if let Some(r) = report {
                    progress_label(ui, lang, r);
                } else if !self.modal() {
                    self.external_panel(ui);
                }
            },
        );
    }
    // Two logical summary rows occupy the full status width. Wrapping on
    // narrow windows is preferable to hiding any selection or cursor value.
    // Only work messages scroll; the document summary never does.
    fn status(&self, ui: &mut egui::Ui) {
        let lang = self.ws.lang;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(t) = self.ws.active_tab() {
                let unit = t.position.unit;
                let display = |b| unit.display_address(b);
                let dual = |n| format!("0x{n:X} ({n})");
                let mut selection = if let Some(s) = t.position.selection {
                    let r = s.range();
                    let a = display(r.start()).address;
                    let z = display(r.end() - 1).address;
                    let span = if a == z {
                        dual(a)
                    } else {
                        format!("{}～{}", dual(a), dual(z))
                    };
                    let addresses = if a == z { "address" } else { "addresses" };
                    let mut text = tr!(
                        lang,
                        "選取 {span} · {} 個位址 · {} {}",
                        "Selection {span} · {} {addresses} · {} {}",
                        dual(z - a + 1),
                        dual(r.len()),
                        lang.bytes(r.len())
                    );
                    if t.format == Format::IntelHex {
                        text.push_str(&tr!(
                            lang,
                            " · 已定義：{}",
                            " · Defined: {}",
                            t.selection_defined().map_or_else(
                                || if t.invalid || t.error.is_some() {
                                    lang.text("無法取得", "Unavailable").into()
                                } else {
                                    lang.text("計算中", "Calculating").into()
                                },
                                dual
                            )
                        ));
                    }
                    text
                } else {
                    lang.text("空檔 · 0 位元組", "Empty file · 0 Bytes").into()
                };
                selection.push_str(&tr!(
                    lang,
                    " · 長度：{} {}",
                    " · Length: {} {}",
                    dual(t.position.bounds.len()),
                    lang.bytes(t.position.bounds.len())
                ));
                if t.format == Format::IntelHex {
                    selection.push_str(&tr!(
                        lang,
                        " · 全檔定義：{} {}",
                        " · File defined: {} {}",
                        dual(t.defined_count()),
                        lang.bytes(t.defined_count())
                    ));
                }
                ui.label(selection);
                let format = if t.format == Format::IntelHex {
                    "HEX"
                } else {
                    "BIN"
                };
                let pointed = self
                    .grid
                    .hover
                    .filter(|&b| self.view.hover && t.position.contains(b))
                    .or(t
                        .position
                        .selection
                        .map(|s| s.cursor)
                        .filter(|&b| t.position.contains(b)));
                let mut position = if let Some(byte) = pointed {
                    let d = display(byte);
                    let value = match t.status_cell(byte) {
                        Cell::Unavailable if t.invalid => lang.text("失效", "Invalid").into(),
                        value => value.label(lang),
                    };
                    format!(
                        "0x{:X} +{} · {} {} · {value} · {format}",
                        d.address,
                        d.offset,
                        lang.text("位元組", "Byte"),
                        dual(byte)
                    )
                } else {
                    format.to_owned()
                };
                if t.permission == Permission::Editable {
                    position.push_str(match t.mode {
                        EditMode::Overwrite => lang.text(" · 覆寫", " · Overwrite"),
                        EditMode::Insert => lang.text(" · 插入", " · Insert"),
                    });
                    position.push_str(if t.modified() {
                        lang.text(" · 已修改", " · Modified")
                    } else {
                        lang.text(" · 未修改", " · Unmodified")
                    });
                    position.push_str(" · Ctrl+S");
                } else {
                    position.push_str(" · ");
                    position.push_str(t.state_label(lang));
                }
                let mark = pointed.and_then(|byte| {
                    self.ws
                        .bookmarks
                        .marks(t.id, t.path.as_deref())
                        .and_then(|marks| marks.get(&byte))
                });
                // The required summary owns the row; an optional mark only uses spare width.
                let width = ui.available_width();
                let required = ui
                    .painter()
                    .layout_no_wrap(
                        position.clone(),
                        egui::TextStyle::Body.resolve(ui.style()),
                        ui.visuals().text_color(),
                    )
                    .size()
                    .x;
                if let Some(name) = mark
                    && required + 28. <= width
                {
                    let name = if name.is_empty() {
                        lang.text("未命名書籤", "Unnamed bookmark")
                    } else {
                        name
                    };
                    let reserve = (width - required - 12.).min(220.);
                    ui.horizontal(|ui| {
                        ui.allocate_ui_with_layout(
                            egui::vec2(width - reserve - 8., 0.),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_max_width(width - reserve - 8.);
                                ui.label(position);
                            },
                        );
                        let (rect, response) =
                            ui.allocate_exact_size(egui::vec2(9., 13.), egui::Sense::hover());
                        grid::paint_bookmark(ui.painter(), rect, ui.visuals().dark_mode);
                        response.on_hover_text(name);
                        if reserve >= 35. {
                            ui.add(egui::Label::new(name).truncate())
                                .on_hover_text(name);
                        }
                    });
                } else {
                    ui.label(position);
                }
            } else {
                ui.label(lang.text("無文件", "No document"));
                ui.label(lang.text("工作區", "Workspace"));
            }
        });
    }
    fn fresh_escape(&self, ctx: &egui::Context) -> bool {
        !self.ime
            && ctx.input(|i| {
                // An IME ending in this frame still owns Escape.
                !i.events.iter().any(|e| matches!(e, egui::Event::Ime(_)))
                    && i.events.iter().any(|event| {
                        matches!(
                            event,
                            egui::Event::Key {
                                key: Key::Escape,
                                pressed: true,
                                repeat: false,
                                modifiers: Modifiers::NONE,
                                ..
                            }
                        )
                    })
            })
    }
    fn dialogs(&mut self, ctx: &egui::Context, comparison_escape: &mut bool) {
        let lang = self.ws.lang;
        // consume_key includes auto-repeat. Only a new Escape press may close
        // a modal; drain repeats too so lower controls cannot see them.
        let escape_pressed = self.fresh_escape(ctx);
        if !self.ime && !ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_)))) {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        }
        // Esc belongs first to the uppermost dropdown, not its owning dialog.
        let popup_escape = escape_pressed && egui::Popup::is_any_open(ctx);
        if popup_escape {
            egui::Popup::close_all(ctx);
        }
        let escape = escape_pressed && !popup_escape;
        if self.bits.is_some() {
            self.bit_dialog(ctx, escape);
            return;
        }
        if self.option_navigation_dialog(ctx, escape) {
            return;
        }
        if self.bookmark_dialog(ctx, escape) {
            return;
        }
        if self.ws.array_modal() {
            self.array_dialog(ctx, escape);
            return;
        }
        if self.output_dialog(ctx, escape) {
            return;
        }
        if self.ws.comparison_pending().is_some() {
            self.compare_prompt_dialog(ctx, escape);
            return;
        }
        if self.external_prompt.is_some() {
            self.external_notice_dialog(ctx, escape);
            return;
        }
        if let Some(request) = &self.ws.reload_prompt {
            let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            let mut answer = (escape || enter).then_some(false);
            egui::Modal::new(Id::unique("reload-edits")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 32.).clamp(1., 480.));
                if dialog_heading(ui, lang.text("重新載入？", "Reload file?")) {
                    answer = Some(false);
                }
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() * 0.50).max(50.))
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(source_text(&request.path)).wrap());
                        ui.label(lang.text(
                            "重新載入會捨棄此頁未儲存的修改與復原、重做歷史。",
                            "Reloading discards this tab’s unsaved edits and Undo/Redo history.",
                        ));
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui.button(lang.text("返回", "Back")).clicked() {
                        answer = Some(false)
                    }
                    if ui
                        .button(lang.text("捨棄修改並重載", "Discard and reload"))
                        .clicked()
                        && answer.is_none()
                    {
                        answer = Some(true)
                    }
                });
            });
            if let Some(yes) = answer {
                self.ws.answer_reload(yes, ctx)
            }
            return;
        }
        if let Some(which) = self.ws.discard_prompt {
            let mut answer = None;
            if let Some(warning) = self.ws.output.saves.batch.warning.clone() {
                let mut proceed = false;
                let mut back = escape;
                egui::Modal::new(Id::unique("saved-warning")).show(ctx, |ui| {
                    ui.set_max_width(520.);
                    egui::ScrollArea::vertical()
                        .max_height(ctx.content_rect().height() * 0.55)
                        .show(ui, |ui| {
                            ui.label(warning.get(lang));
                        });
                    back |= ui
                        .button(lang.text("返回編輯", "Return to editing"))
                        .clicked();
                    proceed = ui.button(lang.text("繼續", "Continue")).clicked();
                });
                if back {
                    self.ws.stop_batch()
                } else if proceed {
                    self.ws.next_file(false)
                }
                return;
            }
            let Some(mut k) = self.ws.output.saves.batch.current else {
                self.ws.stop_batch();
                return;
            };
            let Some(t) = self.ws.tabs.iter().find(|t| k.matches(t)) else {
                self.ws.stop_batch();
                return;
            };
            let named = t.path.is_some();
            let source = t.source_label();
            let mut save = false;
            egui::Modal::new(Id::unique(("discard-edits", k.id, self.gesture_epoch))).show(
                ctx,
                |ui| {
                    let screen = ctx.content_rect();
                    ui.set_width((screen.width() - 32.0).clamp(1.0, 560.0));
                    title_band(ui, lang.text("未儲存的修改", "Unsaved changes"), false);
                    ui.label(memory_notice(lang));
                    // Keep decisions visible even with many dirty files or a
                    // long background failure. All details remain scrollable.
                    egui::ScrollArea::vertical()
                        .max_height((screen.height() * 0.45).clamp(1.0, 220.0))
                        .show(ui, |ui| {
                            ui.strong(source.get(lang));
                            for name in self.ws.dirty_names(which) {
                                ui.label(name.get(lang));
                            }
                            if let Some(error) = &self.ws.exit_failure {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                let rows = Self::failure_rows(ui, error.get(lang));
                                if which == Close::Exit && !ctx.will_discard() {
                                    for run in rows.chunk_by(|a, b| a.0.end == b.0.start) {
                                        self.ws.exit_errors_presented(
                                            run[0].0.start..run.last().unwrap().0.end,
                                        );
                                    }
                                }
                            }
                        });
                    export::save::options(ui, lang, &mut k, named);
                    ui.horizontal(|ui| {
                        if ui.button(lang.text("取消", "Cancel")).clicked() {
                            answer = Some(false)
                        }
                        save = ui
                            .add_enabled(
                                self.ws.save_key(k.id).is_some(),
                                egui::Button::new(lang.text("儲存此檔", "Save file")),
                            )
                            .clicked();
                        if ui.button(lang.text("捨棄", "Discard")).clicked() {
                            answer = Some(true)
                        }
                    });
                },
            );
            self.ws.output.saves.batch.current = Some(k);
            if !escape && !self.ime && !edit_dialog::repeated_confirmation(ctx) && save {
                self.ws.output.saves.batch.saving = true;
                self.begin_save(k, SaveMode::Normal, ctx);
                ctx.request_repaint();
                return;
            }
            if escape || self.ime || edit_dialog::repeated_confirmation(ctx) {
                answer = escape.then_some(false)
            }
            if let Some(v) = answer.or(escape.then_some(false)) {
                self.ws.answer_discard(v);
                self.focus_grid = true;
                ctx.request_repaint();
            }
            return;
        }
        if let Some(which) = self.ws.close_prompt {
            let mut answer = None;
            let (labels, cancellable) = self.ws.work_labels(Some(which));
            let ids: Vec<_> = labels.iter().map(|(id, _)| *id).collect();
            egui::Modal::new(Id::unique(("close-work", self.gesture_epoch, which, &ids))).show(
                ctx,
                |ui| {
                    title_band(ui, if labels.is_empty() {
                        lang.text("目前工作已完成", "Current work finished")
                    } else {
                        lang.text("工作進行中", "Work in progress")
                    }, false);
                    match which {
                        Close::Page(id) => {
                            if let Some(tab) = self.ws.tabs.iter().find(|tab| tab.id == id) {
                                ui.add(egui::Label::new(tab.name().get(lang)).truncate())
                                    .on_hover_text(tab.source_label().get(lang));
                            }
                        }
                        Close::All => {
                            ui.label(lang.text("全部關閉", "Close all"));
                        }
                        Close::Exit => {
                            ui.label(lang.text("結束", "Exit"));
                        }
                    }
                    if matches!(which,Close::Page(id) if self.ws.comparison().is_some_and(|c|c.pair.ids.contains(&id))){ui.label(lang.text("關閉來源也會關閉比較","Closing this source also closes its comparison"));}
                    ui.set_max_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                    for (_, label) in &labels {
                        ui.add(work_label(label)).on_hover_text(label);
                    }
                    if ui.button(lang.text("返回", "Return")).clicked() {
                        answer = Some(None)
                    }
                    if ui
                        .button(if labels.is_empty() {
                            lang.text("關閉", "Close")
                        } else {
                            lang.text("等待後關閉", "Wait then close")
                        })
                        .clicked()
                    {
                        answer = Some(Some(false))
                    }
                    if cancellable
                        && ui
                            .button(lang.text("取消工作並關閉", "Cancel work then close"))
                            .clicked()
                    {
                        answer = Some(Some(true))
                    }
                },
            );
            if let Some(v) = answer.or(escape.then_some(None)) {
                if v.is_some() && matches!(which, Close::All | Close::Exit) {
                    self.pending_open = None;
                }
                self.ws.answer_close(v);
                self.focus_grid = true
            }
            return;
        }
        if self.ws.closing() && !self.ws.exit_ready {
            egui::Modal::new(Id::unique("closing")).show(ctx, |ui| {
                ui.spinner();
                ui.label(lang.text("等待工作收尾", "Waiting for work to finish"));
                ui.set_max_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                for (_, label) in self.ws.closing_labels() {
                    ui.add(work_label(&label)).on_hover_text(label);
                }
            });
            return;
        }
        if let Some(mut d) = self.new_dialog.take() {
            let mut action = DialogAction::Keep;
            let mut open = true;
            egui::Window::new(lang.text("新增 BIN", "New BIN"))
                .id(Id::unique("new-bin"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width((ctx.content_rect().width() - 56.).clamp(240., 720.))
                .show(ctx, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.).clamp(240., 720.));
                    action = d.draw(
                        ui,
                        &mut self.ws,
                        self.ime,
                        !escape_pressed
                            && !ui.input(|i| i.pointer.any_released() && i.key_pressed(Key::Enter)),
                    );
                });
            if (escape || !open) && matches!(action, DialogAction::Keep) {
                action = DialogAction::Close;
            }
            match action {
                DialogAction::Keep => self.new_dialog = Some(d),
                DialogAction::Close => self.focus_grid = true,
                DialogAction::Pending => {
                    self.pending_dialog = Some(PendingDialog::New(d));
                    self.pending_error = None;
                    self.retry_error = None;
                    self.focus_grid = true;
                }
            }
            return;
        }
        if let Some(mut d) = self.transfer.take() {
            let mut action = DialogAction::Keep;
            let mut open = true;
            let title = if d.path.is_some() {
                import(lang)
            } else {
                paste(lang)
            };
            let width = (ctx.content_rect().width() - 56.).clamp(240., 1000.);
            egui::Window::new(title)
                .id(Id::unique("transfer-dialog"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(width)
                .show(ctx, |ui| {
                    ui.set_width(width);
                    action = d.draw(
                        ui,
                        &mut self.ws,
                        self.ime,
                        !escape_pressed
                            && !ui.input(|i| i.pointer.any_released() && i.key_pressed(Key::Enter)),
                    );
                });
            if (escape || !open) && matches!(action, DialogAction::Keep) {
                action = DialogAction::Close;
            }
            match action {
                DialogAction::Keep => self.transfer = Some(d),
                DialogAction::Close => {
                    d.cancel(&mut self.ws);
                    self.focus_grid = true;
                }
                DialogAction::Pending => {
                    self.pending_dialog = Some(PendingDialog::Transfer(Box::new(d)));
                    self.pending_error = None;
                    self.retry_error = None;
                    self.focus_grid = true;
                }
            }
            return;
        }
        if let Some(mut d) = self.size_dialog.take() {
            let mut action = DialogAction::Keep;
            let mut open = true;
            let title = if d.is_delete() {
                lang.text("範圍刪除", "Delete range")
            } else {
                lang.text("調整檔案大小", "Resize file")
            };
            egui::Window::new(title)
                .id(Id::unique("size-dialog"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width((ctx.content_rect().width() - 56.).clamp(240., 1000.))
                .show(ctx, |ui| {
                    ui.set_width((ctx.content_rect().width() - 56.).clamp(240., 1000.));
                    action = d.draw(
                        ui,
                        &mut self.ws,
                        self.ime,
                        !escape_pressed
                            && !ui.input(|i| i.pointer.any_released() && i.key_pressed(Key::Enter)),
                    );
                });
            if (escape || !open) && matches!(action, DialogAction::Keep) {
                d.cancel_work(&mut self.ws);
                action = DialogAction::Close;
            }
            match action {
                DialogAction::Keep => self.size_dialog = Some(d),
                DialogAction::Close => {
                    self.grid.reset();
                    self.focus_grid = true;
                }
                DialogAction::Pending => {
                    self.pending_dialog = Some(PendingDialog::Size(Box::new(d)));
                    self.pending_error = None;
                    self.retry_error = None;
                    self.focus_grid = true;
                }
            }
            return;
        }
        if self.pattern_dialog.as_ref().is_some_and(|d| !d.inline) {
            let mut d = self.pattern_dialog.take().unwrap();
            let mut action = DialogAction::Keep;
            let mut open = true;
            egui::Window::new(if d.sequence {
                lang.text("序列寫入", "Sequence write")
            } else {
                lang.text("重複寫入", "Repeat write")
            })
            .id(Id::unique("pattern-dialog"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width((ctx.content_rect().width() - 56.).clamp(240., 1000.))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 56.).clamp(240., 1000.));
                action = d.draw(
                    ui,
                    &mut self.ws,
                    self.ime,
                    !escape_pressed
                        && !ui.input(|i| i.pointer.any_released() && i.key_pressed(Key::Enter)),
                );
            });
            if (escape || !open) && matches!(action, DialogAction::Keep) {
                d.cancel(&mut self.ws);
                action = DialogAction::Close;
            }
            match action {
                DialogAction::Keep => self.pattern_dialog = Some(d),
                DialogAction::Close => self.focus_grid = true,
                DialogAction::Pending => {
                    self.pending_dialog = Some(PendingDialog::Pattern(Box::new(d)));
                    self.pending_error = None;
                    self.retry_error = None;
                    self.focus_grid = true;
                }
            }
            return;
        }
        if self.pattern_dialog.as_ref().is_some_and(|d| d.inline) {
            if escape && let Some(mut d) = self.pattern_dialog.take() {
                d.cancel(&mut self.ws);
                self.focus_grid = true;
            }
            return;
        }
        if let Some(mut opts) = self.open_options.take() {
            let mut action = None;
            egui::Modal::new(Id::unique("open-options")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 480.));
                if dialog_heading(ui, lang.text("開啟選項", "Open options")) {
                    action = Some(false);
                    return;
                }
                ui.horizontal(|ui| {
                    details::format_hint(ui, lang);
                    for (format, label) in formats(lang) {
                        radio_value(ui, &mut opts.format, format, label);
                    }
                });
                ui.add(check_box(
                    &mut opts.read_only,
                    lang.text("指定唯讀", "Read-only"),
                ));
                dialog_actions(ui, |ui| {
                    if ui.button(lang.text("選擇檔案", "Choose file")).clicked() {
                        action = Some(true)
                    }
                    if ui.button(lang.text("取消", "Cancel")).clicked() {
                        action = Some(false)
                    }
                });
            });
            match action.or(escape.then_some(false)) {
                Some(true) => self.open_picker(opts, ctx),
                Some(false) => self.focus_grid = true,
                None => self.open_options = Some(opts),
            }
            return;
        }
        if let Some(picker) = &mut self.picker {
            egui::Modal::new(Id::unique("file-picker-pending")).show(ctx, |ui| {
                ui.label(if picker.native {
                    lang.text("等待原生選檔", "Waiting for native file dialog")
                } else {
                    lang.text("正在查驗來源", "Checking file source")
                });
                if ui
                    .button(lang.text("忽略這次選檔結果", "Ignore this file selection"))
                    .clicked()
                {
                    picker.ignored = true;
                }
                if picker.native {
                    ui.label(lang.text("請關閉原生視窗", "Close the native dialog to continue"));
                }
            });
            return;
        }
        if let Some(q) = self.pending_checksum {
            self.checksum_conflict(ctx, q, escape);
            return;
        }
        if let Some(q) = self.search.pending {
            self.busy_search(ctx, q, escape);
            return;
        }
        if let Some(r) = self.pending_open.take() {
            let mut selected = None;
            let incumbent = self.ws.incumbent();
            egui::Modal::new(Id::unique(("pending-open", r.serial))).show(ctx, |ui| {
                ui.set_max_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                for (_, label) in self.ws.work_labels(None).0 {
                    ui.add(work_label(&label)).on_hover_text(label);
                }
                title_band(
                    ui,
                    if self.ws.searching() {
                        lang.text("搜尋進行中", "Search in progress")
                    } else if self.ws.tabs.iter().any(|t| self.ws.calculating(t.id)) {
                        "CRC / Checksum"
                    } else if self.ws.editing() || self.ws.grid_copy_pending() {
                        lang.text("目前工作進行中", "Current edit in progress")
                    } else if self.ws.open_incumbent() {
                        lang.text("另一份正在開啟", "Another file is opening")
                    } else {
                        lang.text("目前工作已完成", "Current work finished")
                    },
                    false,
                );
                ui.add(work_label(self.ws.work_path(&r.path)))
                    .on_hover_text(source_text(&r.path));
                ui.push_id((incumbent, self.gesture_epoch), |ui| {
                    if ui
                        .button(if incumbent.is_some() {
                            lang.text("等待後開啟", "Wait then open")
                        } else {
                            lang.text("開啟檔案", "Open now")
                        })
                        .clicked()
                    {
                        selected = Some(1)
                    }
                    if self.ws.can_replace()
                        && ui
                            .button(lang.text("取消目前，再開啟", "Cancel current then open"))
                            .clicked()
                    {
                        selected = Some(2)
                    }
                    if ui.button(lang.text("返回", "Return")).clicked() {
                        selected = Some(0)
                    }
                });
            });
            match selected.or(escape.then_some(0)) {
                Some(1) => self.ws.launch_open(r, ctx),
                Some(2) => {
                    self.pending_open = self.ws.replace_and_open(incumbent.unwrap(), r, ctx);
                }
                Some(_) => self.focus_grid = true,
                None => self.pending_open = Some(r),
            }
            return;
        }
        if self.preferences.draft.is_none()
            && (self.recent_ui.managing || self.ws.recent_retry.is_some())
        {
            self.recent_dialogs(ctx, escape);
            return;
        }
        if let Some(request) = &self.ws.format_prompt {
            let mut result = None;
            egui::Modal::new(Id::unique((
                "unknown-format",
                self.gesture_epoch,
                request.serial,
            )))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.).clamp(180., 480.));
                if dialog_heading(ui, lang.text("請選擇格式", "Choose source format")) {
                    result = Some(None);
                    return;
                }
                details::source(
                    ui,
                    lang,
                    lang.text("來源檔案", "Source file"),
                    &request.path,
                );
                details::format_hint(ui, lang);
                if ui.button(lang.text("BIN", "Binary")).clicked() {
                    result = Some(Some(Format::Binary))
                }
                if ui.button("Intel HEX").clicked() {
                    result = Some(Some(Format::IntelHex))
                }
                if ui.button(lang.text("取消", "Cancel")).clicked() {
                    result = Some(None)
                }
            });
            if let Some(f) = result.or(escape.then_some(None)) {
                self.ws.answer_format(f, ctx);
                self.focus_grid = true
            }
            return;
        }
        if let Some(mut d) = self.number.take() {
            let mut action = None;
            let original = d.calculate().ok();
            let mut changed = false;
            egui::Modal::new(Id::unique("number-dialog")).show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 48.).clamp(120., 480.));
                if dialog_heading(
                    ui,
                    if d.range {
                        lang.text("選取範圍", "Select range")
                    } else {
                        lang.text("跳至", "Go to")
                    },
                ) {
                    action = Some(None);
                    return;
                }
                let before = (d.radix, d.mode, d.span);
                ui.horizontal(|ui| {
                    segment_value(ui, &mut d.radix, Radix::Hex, "HEX");
                    segment_value(ui, &mut d.radix, Radix::Dec, "DEC");
                    details::hint(ui, lang.text(
                        "顯示位址 2 在每位址 4 Bytes 時從 Byte 8 開始。終點包含在範圍內，長度則計算單位數。",
                        "With 4 bytes per address, display address 2 starts at byte 8. End includes the last address. Length counts units.",
                    ));
                });
                ui.horizontal(|ui| {
                    radio_value(
                        ui,
                        &mut d.mode,
                        AddressMode::Display,
                        lang.text("顯示位址", "Display address"),
                    );
                    radio_value(
                        ui,
                        &mut d.mode,
                        AddressMode::Byte,
                        lang.text("位元組位址", "Byte address"),
                    );
                });
                if d.range {
                    ui.horizontal(|ui| {
                        radio_value(
                            ui,
                            &mut d.span,
                            SpanMode::End,
                            lang.text("結束位址（含）", "End address (inclusive)"),
                        );
                        radio_value(
                            ui,
                            &mut d.span,
                            SpanMode::Length,
                            lang.text("長度", "Length"),
                        );
                    });
                }
                if before != (d.radix, d.mode, d.span) {
                    d.convert_fields(original, before.1);
                    changed = true;
                }
                ui.label(lang.text("起點", "Start"));
                let field = edit_dialog::singleline(ui, &mut d.start);
                if !ui.memory(|m| m.focused().is_some()) {
                    field.request_focus();
                }
                changed |= field.changed();
                if d.range {
                    ui.label(if d.span == SpanMode::End {
                        lang.text("終點", "End")
                    } else if d.mode == AddressMode::Byte {
                        lang.text("長度（位元組）", "Length (Bytes)")
                    } else {
                        lang.text("長度（位址數）", "Length (addresses)")
                    });
                    changed |= edit_dialog::singleline(ui, &mut d.end).changed();
                }
                if changed || self.ws.field_submit_blocked {
                    d.reset_confirmation();
                }
                let calculated = d.calculate();
                if let Ok(r) = calculated {
                    ui.label(format!(
                        "{} 0x{:X}～0x{:X}, {} {}",
                        lang.text("位元組", "Byte"),
                        r.start(),
                        r.end() - 1,
                        r.len(),
                        lang.bytes(r.len())
                    ));
                    if let Some(before) = d.expansion_before(r) {
                        ui.label(tr!(
                            lang,
                            "原範圍：0x{:X}～0x{:X}，{} {}",
                            "Before conversion: 0x{:X}～0x{:X}, {} {}",
                            before.start(),
                            before.end() - 1,
                            before.len(),
                            lang.bytes(before.len())
                        ));
                    }
                } else if let Err(e) = &calculated {
                    ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
                }
                dialog_actions(ui, |ui| {
                    if ui
                        .add_enabled(
                            calculated.is_ok() && !self.ime && !self.ws.field_submit_blocked,
                            egui::Button::new(if d.confirm.is_some() {
                                lang.text("確認擴大", "Confirm expansion")
                            } else {
                                lang.text("確定", "Apply")
                            }),
                        )
                        .clicked()
                        && let Ok(r) = calculated
                    {
                        if d.expansion_before(r).is_some() && d.confirm != Some(r) {
                            d.confirm = Some(r)
                        } else {
                            action = Some(Some(r))
                        }
                    }
                    if ui.button(lang.text("取消", "Cancel")).clicked() {
                        action = Some(None)
                    }
                });
            });
            if let Some(r) = action.or(escape.then_some(None)) {
                if let Some(r) = r {
                    if let Some((side, revision, selection)) = d.compare_origin {
                        let prior = self.ws.comparison().map(|c| {
                            (
                                c.view.selection_epoch,
                                c.view.manual_epoch,
                                c.view.location_epoch,
                            )
                        });
                        if self.ws.comparison_active()
                            && let Some(c) = &mut self.ws.comparison
                            && c.page_id == d.id
                            && c.revision() == revision
                            && c.view.side == side
                            && c.view.selection_epoch == selection
                            && c.view.bounds[side] == d.bounds
                            && c.view.unit == d.unit
                        {
                            c.view.choose_range(r);
                            if let Some((a, b, l)) = prior {
                                self.ws.compare_changed_manually(a, b, l);
                            }
                        } else {
                            self.ws.record_failure(msg!("目標已變更", "Target changed"))
                        }
                    } else if let Some(t) = self.ws.active_tab_mut().filter(|t| {
                        t.id == d.id
                            && Some(t.identity()) == d.core
                            && t.position.unit == d.unit
                            && t.position.bounds == d.bounds
                            && t.position.selection.map(|s| s.range()) == Some(d.original)
                    }) {
                        t.tail_stop = false;
                        t.search.reset_step();
                        t.position.choose_range(r, t.visible_rows);
                        if t.outside_input_blocked {
                            t.outside_input_blocked = false;
                            t.hex_input = true;
                        }
                        t.position.reveal_column = true;
                    } else {
                        self.ws.record_failure(msg!("目標已變更", "Target changed"))
                    }
                }
                self.focus_grid = true
            } else {
                self.number = Some(d)
            }
            return;
        }
        // All higher-priority dialog owners returned above. Settings handles
        // its own keys separately; do not forward its Escape.
        *comparison_escape = escape && self.preferences.draft.is_none();
    }
    fn collect_edit_completion(&mut self) {
        // A report belongs to the operation, not the visibility of its window.
        // Drain it exactly once even if a close removed that UI; Workspace
        // has already recorded any genuine failure/cancellation.
        if let Some(result) = self.ws.take_edit_completion()
            && self.pending_dialog.is_some()
        {
            match result {
                Ok(()) => {
                    self.pending_dialog = None;
                    self.pending_error = None;
                    self.retry_error = None;
                }
                Err(e) => self.pending_error = Some(e),
            }
        }
        // A retry is owned by the exact document ID, not its path or the
        // active tab. Retire only after closure actually removes that owner.
        // Genuine failures remain in Workspace's visible failure report.
        if self.pending_error.is_some()
            && (match self.pending_dialog.as_ref() {
                Some(PendingDialog::Pattern(d)) => Some(d.target.id),
                Some(PendingDialog::Transfer(d)) => Some(d.target.id),
                Some(PendingDialog::Size(d)) => Some(d.target.id),
                _ => None,
            })
            .is_some_and(|id| self.ws.tabs.iter().all(|t| t.id != id))
        {
            self.pending_dialog = None;
            self.pending_error = None;
            self.retry_error = None;
        }
    }
    fn pending_edit_window(&mut self, ctx: &egui::Context) {
        let lang = self.ws.lang;
        if self.pending_dialog.is_none() {
            return;
        }
        if self.modal() {
            return;
        }
        let serial = self.ws.dialog_work_serial();
        let report = self
            .ws
            .progress()
            .filter(|r| serial.is_some() && r.serial == serial);
        if report.is_none() && self.pending_error.is_none() {
            return;
        }
        let mut retry = false;
        let mut dismiss = false;
        let mut shown = false;
        egui::Window::new(lang.text("編輯工作", "Edit work"))
            .id(Id::unique((
                "pending-edit-dialog",
                self.gesture_epoch,
                serial,
            )))
            .collapsible(false)
            .default_width(360.)
            .default_pos(egui::pos2(
                (ctx.content_rect().right() - 580.).max(12.),
                (ctx.content_rect().bottom() - 240.).max(60.),
            ))
            .show(ctx, |ui| {
                if let Some(e) = &self.pending_error {
                    let target = match self.pending_dialog.as_ref() {
                        Some(PendingDialog::Pattern(d)) => Some((d.target, d.name.get(lang))),
                        Some(PendingDialog::Transfer(d)) => Some((d.target, "")),
                        Some(PendingDialog::Size(d)) => Some((d.target, d.name.get(lang))),
                        _ => None,
                    };
                    ui.set_width((ctx.content_rect().width() - 48.).clamp(1., 560.));
                    egui::ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() * 0.45).clamp(1., 220.))
                        .show(ui, |ui| {
                            let row = ui.colored_label(ui.visuals().error_fg_color, e.get(lang));
                            if let Some(retry) = &self.retry_error {
                                ui.colored_label(ui.visuals().error_fg_color, retry.get(lang));
                            }
                            shown = ui.is_visible() && ui.clip_rect().contains_rect(row.rect);
                            if let Some((target, name)) = target {
                                ui.label(tr!(
                                    lang,
                                    "目標：{}",
                                    "Target: {}",
                                    self.ws
                                        .retry_target_name(target)
                                        .as_ref()
                                        .map_or(name, |s| s.get(lang))
                                ));
                            }
                        });
                    let label = if target.is_some() {
                        lang.text("返回原文件設定", "Return to original settings")
                    } else {
                        lang.text("返回設定", "Return to settings")
                    };
                    if ui.button(label).clicked() {
                        retry = true;
                    }
                    if ui
                        .button(lang.text("清除訊息", "Dismiss message"))
                        .clicked()
                    {
                        dismiss = true;
                    }
                } else if let Some(r) = report {
                    // Keep the button above changing progress data so a
                    // completion update cannot move it during a press/release.
                    if ui
                        .add_enabled(
                            !r.cancelling,
                            egui::Button::new(if r.cancelling {
                                lang.text("正在取消", "Cancelling")
                            } else {
                                lang.text("取消", "Cancel")
                            }),
                        )
                        .clicked()
                        && let Some(serial) = serial
                    {
                        self.ws.cancel_dialog_work(serial);
                    }
                    progress_label(ui, lang, r);
                }
            });
        if matches!(self.pending_dialog, Some(PendingDialog::Transfer(_)))
            && (dismiss || retry || shown && !ctx.will_discard() && !egui::Popup::is_any_open(ctx))
        {
            self.ws.transfer_error_presented();
        }
        if retry {
            let target = match self.pending_dialog.as_ref() {
                Some(PendingDialog::Pattern(d)) => Some(d.target),
                Some(PendingDialog::Transfer(d)) => Some(d.target),
                Some(PendingDialog::Size(d)) => Some(d.target),
                _ => None,
            };
            if let Some(target) = target
                && let Err(e) = self.ws.retry_target(target)
            {
                // Keep the original settings/error available for Dismiss or
                // another attempt; never redirect this document's edit to B.
                self.retry_error = Some(msg!(
                    lang,
                    "無法返回設定：{}",
                    "Cannot return to settings: {}",
                    lang.error(&e)
                ));
                ctx.request_repaint();
                return;
            }
            self.retry_error = None;
            let error = self.pending_error.take().unwrap_or_default();
            match self.pending_dialog.take() {
                Some(PendingDialog::New(mut d)) => {
                    d.retry(error);
                    self.new_dialog = Some(d);
                }
                Some(PendingDialog::Pattern(mut d)) => {
                    d.retry(&mut self.ws, error);
                    self.pattern_dialog = Some(*d);
                    self.grid.reset();
                    self.focus_grid = true;
                }
                Some(PendingDialog::Transfer(mut d)) => {
                    d.retry(&mut self.ws);
                    self.transfer = Some(*d);
                }
                Some(PendingDialog::Size(mut d)) => {
                    d.retry(error);
                    self.size_dialog = Some(*d);
                    self.grid.reset();
                    self.focus_grid = true;
                }
                None => {}
            }
        } else if dismiss {
            self.pending_error = None;
            self.retry_error = None;
            self.pending_dialog = None;
        }
    }
    fn external_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.ws.lang;
        let compare = self.ws.comparison_active();
        let mut rows = vec![];
        for (side, id) in self.ws.visible_sources().into_iter().enumerate() {
            if let Some(t) = self.ws.tabs.iter().find(|t| t.id == id)
                && let Some(text) = t.external_notice(lang)
                && let Some(path) = &t.path
            {
                rows.push((id, side, text, source_text(path), t.can_reload()));
            }
        }
        if rows.is_empty() {
            return;
        }
        let mut details = Vec::new();
        ui.push_id("external-files", |ui| {
            for (id, side, text, path, ready) in rows {
                ui.push_id(id, |ui| {
                    if compare {
                        ui.strong(["A", "B"][side]);
                        if ui
                            .small_button(lang.text("回到文件", "Show document"))
                            .clicked()
                        {
                            self.select_help_page(id);
                            ui.ctx().request_repaint();
                        }
                    }
                    if self.ws.reload_active() {
                        if ui
                            .small_button(lang.text("取消重載", "Cancel reload"))
                            .clicked()
                        {
                            self.ws.cancel_open()
                        }
                    } else {
                        if ui
                            .small_button(lang.text("重新檢查", "Check again"))
                            .clicked()
                        {
                            self.ws.recheck(id, ui.ctx())
                        }
                        if !compare
                            && ready
                            && ui.small_button(lang.text("重新載入", "Reload")).clicked()
                        {
                            self.cancel_edit();
                            self.ws.request_reload(id, ui.ctx());
                        }
                    }
                    details.push(if compare {
                        format!("{} · {text} · {path}", ["A", "B"][side])
                    } else {
                        format!("{text} · {path}")
                    });
                });
            }
            let details = details.join("\n");
            ui.add(egui::Label::new(details.as_str()).truncate())
                .on_hover_text(details);
        });
    }
    fn reconcile_polled_page(
        &mut self,
        active_before: Option<DocumentId>,
        version_before: Option<(u64, u64)>,
        ctx: &egui::Context,
    ) {
        self.collect_edit_completion();
        if self.help.close_all
            && !self.ws.closing()
            && self.ws.close_prompt.is_none()
            && self.ws.discard_prompt.is_none()
        {
            if self.ws.tabs.is_empty() && self.ws.comparison().is_none() {
                self.close_manual(ctx);
            }
            self.help.close_all = false;
        }
        if active_before != self.ws.active {
            self.help.clear_surface();
            if self.ws.active.is_some() {
                self.help.active = false;
            }
            if self.preferences.draft.is_some() {
                self.settings_focus = None;
            }
            self.focus_grid = self.preferences.draft.is_none();
            self.grid.reset();
        } else if version_before
            != self
                .ws
                .active_tab()
                .map(|t| (t.identity(), t.content_version()))
        {
            // Retire stale hit/drag state without breaking a legitimate
            // typing group that Workspace just committed asynchronously.
            self.grid.reset();
            self.grid.broke_edit = false;
        }
    }
    fn foreground_help_frame(&mut self, ui: &egui::Ui, ctx: &egui::Context) {
        self.help.paint_backdrop(ui);
        self.dropped_files(ctx, true);
        self.draw_help_front(ctx);
        let active_before = self.ws.active;
        let version_before = self
            .ws
            .active_tab()
            .map(|t| (t.identity(), t.content_version()));
        self.ws.poll(ctx);
        self.poll_picker(ctx);
        self.collect_recent(ctx);
        self.sync_replace_tab();
        self.reconcile_polled_page(active_before, version_before, ctx);
    }
    fn frame(&mut self, ui: &mut egui::Ui) {
        let had_front = self.help.front_open();
        self.frame_body(ui);
        if !had_front
            && !self.help.front_open()
            && self.table.is_none()
            && !egui::Popup::is_any_open(ui.ctx())
        {
            self.help.remember_backdrop(ui.ctx());
        }
    }
    fn frame_body(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.refresh_option_protection();
        if !self.ws.comparison_active() {
            self.option_panel.shown = self.inspecting && self.option_panel.tab;
        }
        // A drop received while an earlier interaction owns this frame is
        // rejected even if polling or keys close that interaction in this pass.
        let drop_blocked = self.modal()
            || self.ws.queued.is_some()
            || self.ws.exit_ready
            || ctx.input(|i| i.viewport().close_requested());
        if ctx.input(|i| i.viewport().close_requested())
            && self.table.is_none()
            && self.parked_table.is_some()
        {
            self.table = self.parked_table.take();
        }
        if self.table.is_some() {
            self.table_frame(ui, &ctx);
            return;
        }
        let settings_was_busy = self.preferences.busy();
        self.preferences.poll(&ctx);
        if !self.help.front_open() {
            self.restore_settings_focus(&ctx);
        }
        let mut effective = self.preferences.preview().clone();
        if !matches!(effective.interface_size, 12 | 14 | 16 | 18) {
            effective.interface_size = self.preferences.applied.interface_size;
        }
        if !matches!(effective.manual_size, 14 | 16 | 18 | 20) {
            effective.manual_size = self.preferences.applied.manual_size;
        }
        if !matches!(effective.data_size, 12 | 14 | 16 | 18 | 20) {
            effective.data_size = self.preferences.applied.data_size;
        }
        if !matches!(effective.grid.row_bytes, 16 | 32) {
            effective.grid.row_bytes = self.preferences.applied.grid.row_bytes;
        }
        if effective.spacing > 2 {
            effective.spacing = self.preferences.applied.spacing;
        }

        if self.preferences.draft.is_some() {
            self.keep_help_settings_location();
        }
        if self.shown_preferences != effective {
            let old_theme = self.theme;
            self.preference = effective.language;
            self.ws
                .set_language(effective.language.resolve(self.system_language));
            self.error_language.set(self.ws.lang);
            self.theme = effective.theme;
            self.view = effective.grid.clone();
            self.view.data_size = effective.data_size;
            self.view.spacing = effective.spacing;
            #[cfg(target_os = "linux")]
            self.system_theme
                .update(&ctx, self.theme, old_theme != self.theme);
            #[cfg(not(target_os = "linux"))]
            if self.theme != old_theme {
                ctx.set_theme(self.theme);
            }
            ctx.all_styles_mut(|style| {
                for (kind, font) in &mut style.text_styles {
                    if *kind != egui::TextStyle::Monospace {
                        font.size = f32::from(effective.interface_size);
                    }
                }
            });
            self.shown_preferences = effective.clone();
        }
        if self.preferences.draft.is_none() {
            self.keep_help_settings_location();
        }
        if matches!(self.view.row_bytes, 16 | 32) {
            self.ws.row_bytes = self.view.row_bytes;
            for tab in &mut self.ws.tabs {
                if tab.position.row_bytes != self.view.row_bytes {
                    tab.position
                        .change_row_bytes(self.view.row_bytes, tab.visible_rows);
                    tab.layout_adjusted();
                }
            }
        }
        self.ws.default_unit = self.preferences.applied.unit;
        self.ws.default_backup = self.preferences.applied.backup;
        self.ws.default_verify = self.preferences.applied.verify;
        self.ws.default_stacked = self.preferences.applied.stacked;
        self.ws.default_list = Some(self.preferences.applied.list);
        let lang = self.ws.lang;
        self.begin_comparison_frame();
        self.layout.state.dirs.clone_from(&self.ws.dirs);
        self.layout.state.inspector = self.inspecting;
        if self.ws.exit_ready
            && !self.layout.closing
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested && self.preferences.draft.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if settings_was_busy {
                // A completed worker is still the owner of this close request.
                // Decide from its collected result, not from the post-poll busy flag.
                self.settings_close_requested = true;
            } else if !self.preferences.apply_failed
                && !self.preferences.sync_pending
                && !self.preferences.uncertain
            {
                self.preferences.cancel();
                self.settings_close_requested = true;
            }
        }
        if self.settings_close_requested
            && !self.preferences.busy()
            && self.preferences.draft.is_some()
        {
            if self.preferences.apply_failed
                || self.preferences.sync_pending
                || self.preferences.uncertain
            {
                self.settings_close_requested = false;
            } else {
                self.preferences.cancel();
            }
        }
        if (close_requested || self.settings_close_requested)
            && self.preferences.draft.is_none()
            && (!self.ws.exit_ready || self.ws.exit_failure.is_some())
        {
            self.settings_close_requested = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.ws.array_modal() {
                self.ws.cancel_array();
            }
            self.cancel_edit();
            if self.ws.discard_prompt.is_some()
                || self.ws.close_prompt.is_some()
                || self.ws.closing()
            { /* Keep the current decision. */
            } else if self.leave_output() {
                self.ws.begin_picker_exit()
            } else if let Some(picker) = &mut self.picker {
                picker.ignored = true;
                self.ws.begin_picker_exit();
            } else if !self.ws.closing() {
                self.external_prompt = None;
                self.ws.reload_prompt = None;
                self.bookmarks_ui.close();
                self.recent_ui.managing = false;
                self.recent_ui.confirm = None;
                self.ws.recent_retry = None;
                self.open_options = None;
                self.comparison_ui.pair = None;
                self.ws.answer_compare(None, &ctx);
                if let Some(mut d) = self.transfer.take() {
                    d.cancel(&mut self.ws);
                }
                if let Some(work) = self.bits.take().and_then(|d| d.pending) {
                    self.ws.cancel_preview(work)
                }
                self.number = None;
                self.new_dialog = None;
                if let Some(mut d) = self.pattern_dialog.take() {
                    d.cancel(&mut self.ws);
                }
                if let Some(mut d) = self.size_dialog.take() {
                    d.cancel_work(&mut self.ws);
                }
                self.ws.request_close(Close::Exit);
                if self.ws.close_prompt.is_none() {
                    self.pending_open = None;
                }
            }
        }
        self.poll_folder(&ctx);
        if self.ws.exit_ready {
            self.layout.flush_before_exit(&ctx);
            self.dropped_files(&ctx, true);
            if self.ws.exit_failure.is_some() {
                egui::Modal::new(Id::unique("exit-error")).show(&ctx, |ui| {
                    let screen = ctx.content_rect();
                    ui.set_width((screen.width() - 32.0).clamp(1.0, 560.0));
                    title_band(ui, lang.text("工作錯誤", "Work error"), false);
                    egui::ScrollArea::vertical()
                        .max_height((screen.height() * 0.45).clamp(1.0, 220.0))
                        .show(ui, |ui| {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                self.ws
                                    .exit_failure
                                    .as_ref()
                                    .map(|e| e.get(lang))
                                    .unwrap_or(""),
                            );
                        });
                    if ui.button(lang.text("結束", "Exit")).clicked() {
                        self.ws.exit_failure = None;
                        if self.ws.bookmarks.finish(&ctx, lang) {
                            self.layout.finish(&ctx, lang);
                        }
                    }
                });
                return;
            }
            if self.ws.bookmarks.finish(&ctx, lang) {
                self.layout.finish(&ctx, lang);
            }
            return;
        }
        self.layout.update(
            &ctx,
            lang,
            std::mem::take(&mut self.ws.bad_dir),
            self.recent_ui.managing,
        );
        self.ws.bookmarks.update(&ctx, lang);
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused {
            self.ws.refresh_active();
            self.ws.check_visible(true, &ctx);
            ctx.request_repaint();
        }
        if !focused {
            if self.was_focused && self.ws.comparison_active() {
                self.ws.compare_interrupt();
                self.comparison_ui.grid.reset();
            }
            if let Some(t) = self.ws.active_tab_mut() {
                t.search.lose_focus()
            }
            self.gesture_epoch = self.gesture_epoch.wrapping_add(1);
            self.cancel_edit();
            self.grid.reset();
            self.ime = false;
            self.keyboard_menu = false;
            self.keyboard_anchor = None;
            egui::Popup::close_all(&ctx);
        }
        self.was_focused = focused;
        if close_requested {
            self.help.dismiss_for_exit(&ctx);
        } else {
            self.restore_help_focus(&ctx);
            self.help_f1(&ctx);
            if self.help.front_open() {
                self.foreground_help_frame(ui, &ctx);
                return;
            }
        }
        if !close_requested {
            self.consider_external_notice(&ctx);
        }
        // Actual input elsewhere retires the previous auxiliary owner.
        // Idle frames preserve the visible owner, even across work completion.
        let document_key = (ctx.memory(|m| {
            m.focused().is_some_and(|id| {
                id == grid::grid_id()
                    || id == crate::compare_grid::grid_id(0)
                    || id == crate::compare_grid::grid_id(1)
            })
        }) || self.owns_search(&ctx)
            || self.compare_search_has_focus(&ctx))
            && ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e,egui::Event::Key{key,pressed:true,..} if *key!=Key::F1))
            });
        self.help
            .start_surface_frame(ctx.input(|i| i.pointer.any_pressed()) || document_key);
        // The context popup is rendered beside an already-painted grid.
        // Commit its selection command before drawing the following frame,
        // keeping the selection highlights and status on the same snapshot.
        let position = |ws: &Workspace| {
            ws.active_tab()
                .map(|t| (t.id, t.position.selection, t.position.top))
        };
        let before_input = position(&self.ws);
        if let Some(target) = self.context_select_all.take()
            && self.ws.active_tab().map(|t| (t.id, t.identity())) == Some(target)
        {
            self.execute(Command::All, &ctx);
        }
        if std::mem::take(&mut self.grid.broke_edit) {
            self.ws.break_group();
        }
        let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());
        // Keyboard routing cancels the draft before the toolbar sees a
        // pointer press. Know whether that gesture started with a draft;
        // only the actual Undo response may claim it.
        let draft_at_press = if primary_pressed {
            self.undo_draft_press = None;
            self.grid.draft.map(|(id, _, _, _)| id)
        } else {
            None
        };
        self.sync_replace_tab();
        self.check_field_focus(&ctx);
        if self.help.active && !self.modal() {
            self.manual_keys(&ctx);
        } else {
            self.keys(&ctx);
        }
        self.dropped_files(&ctx, drop_blocked || self.external_prompt.is_some());
        let previous = self.theme;
        egui::Panel::top("menu-and-tabs").show(ui, |ui| {
            self.menu(ui, draft_at_press);
            if self.table.is_none() {
                self.tabs(ui);
            }
        });
        if self.help.front_open() {
            self.foreground_help_frame(ui, &ctx);
            return;
        }
        if self.table.is_some() {
            ctx.request_repaint();
            return;
        }
        self.sync_replace_tab();
        self.prune_comparison_context(&ctx);
        // A released/canceled press cannot suppress a later, unrelated Undo.
        if !ctx.input(|i| i.pointer.primary_down()) {
            self.undo_draft_press = None;
        }
        #[cfg(target_os = "linux")]
        self.system_theme
            .update(&ctx, self.theme, previous != self.theme);
        #[cfg(not(target_os = "linux"))]
        if previous != self.theme {
            ctx.set_theme(self.theme)
        }
        self.ws.check_visible(false, &ctx);
        let narrow = ui.available_width() < 900.0;
        // Reserve a stable status region before drawing the grid. Render it
        // after input so coordinates and values come from the same frame.
        // Progress visibility cannot alter the range of the read that produced it.
        let height = if self.ws.comparison_active() && ctx.content_rect().height() <= 500. {
            90.
        } else if narrow {
            168.
        } else {
            128.
        };
        let mut height = height + f32::from(effective.interface_size.saturating_sub(14)) * 3.;
        // Share the ordinary grid's actual width and minimum height with the
        // surrounding layout, including the inspector and central margins.
        // Only reclaim unused status capacity if a complete data row and
        // horizontal control otherwise cannot fit. The result depends on
        // geometry/appearance, never on progress or error visibility.
        let inspector_width =
            (self.inspecting && !self.help.active && !self.ws.comparison_active()).then(|| {
                self.layout
                    .state
                    .inspector_width
                    .clamp(160., (ui.available_width() - 180.).max(160.))
            });
        let ordinary_grid_min = if !self.ws.comparison_active() {
            self.ws.active_tab().map(|tab| {
                let margins = egui::Frame::central_panel(ui.style()).total_margin().sum();
                grid::minimum_view_height(
                    ui,
                    tab,
                    &self.view,
                    (ui.available_width() - inspector_width.unwrap_or(0.) - margins.x).max(0.),
                ) + margins.y
                    + ui.spacing().item_spacing.y
            })
        } else {
            None
        };
        if let Some(grid_min) = ordinary_grid_min {
            let summary_font =
                egui::FontId::proportional(f32::from(effective.interface_size.saturating_sub(2)));
            let summary_line = ui.fonts_mut(|f| f.row_height(&summary_font));
            // Fixed action row, primary summary with room to wrap, and a
            // scrollable message row. HEX has an additional defined-count
            // and fixed shift warning (Insert), so retain their necessary rows.
            let summary_rows = self.ws.active_tab().map_or(4., |t| {
                if t.format == Format::IntelHex {
                    if t.mode == EditMode::Insert { 6. } else { 5. }
                } else {
                    4.
                }
            });
            let status_min =
                24. + summary_line * summary_rows + ui.spacing().item_spacing.y * 3. + 8.;
            height = height.min((ui.available_height() - grid_min).max(status_min).floor());
        }
        let mut status_ui = egui::Panel::bottom("status")
            .exact_size(height)
            .resizable(false)
            .show(ui, |ui| {
                let rect = ui.available_rect_before_wrap();
                ui.allocate_space(rect.size());
                let mut status = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("status-content")
                        .max_rect(rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                status.set_clip_rect(rect);
                status
            })
            .inner;
        let minimum_sequence = PatternDialog::minimum_docked_height(ui);
        let minimum_grid = ordinary_grid_min.unwrap_or(f32::from(self.view.data_size) * 3. + 55.);
        let sequence_max = (ui.available_height() - minimum_grid).max(0.);
        if sequence_max < minimum_sequence
            && let Some(d) = &mut self.pattern_dialog
            && d.inline
        {
            d.float(&ctx);
            ctx.request_repaint();
        }
        if self.pattern_dialog.as_ref().is_some_and(|d| d.inline)
            && let Some(mut d) = self.pattern_dialog.take()
        {
            let mut action = DialogAction::Keep;
            let allow_submit = !self.fresh_escape(&ctx);
            egui::Panel::bottom("sequence-panel")
                .resizable(true)
                .default_size(
                    (ctx.content_rect().height() * 0.40)
                        .max(minimum_sequence)
                        .min(sequence_max),
                )
                .min_size(minimum_sequence)
                .max_size(sequence_max)
                .show(ui, |ui| {
                    action = d.draw(ui, &mut self.ws, self.ime, allow_submit);
                });
            match action {
                DialogAction::Keep => self.pattern_dialog = Some(d),
                DialogAction::Close => self.focus_grid = true,
                DialogAction::Pending => {
                    self.pending_dialog = Some(PendingDialog::Pattern(Box::new(d)));
                    self.pending_error = None;
                    self.retry_error = None;
                    self.focus_grid = true;
                }
            }
        }
        if self.ws.comparison_active()
            && !ctx.input(|i| {
                i.pointer.any_down() || i.pointer.any_released() || i.pointer.any_pressed()
            })
        {
            self.compare_dispatch_key(&ctx);
        }
        let interactive = !self.modal();
        let settings_available = self.pending_dialog.is_none();
        let mut command = None;
        let mut rows = 1;
        // Reserve the panel first, then paint from the selection accepted by this frame.
        let panel = inspector_width.map(|actual| {
            let max = (ui.available_width() - 180.).max(160.);
            let panel = egui::Panel::right(("inspector", self.layout.epoch))
                .exact_size(actual)
                .resizable(false)
                .show(ui, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    ui.allocate_space(rect.size());
                    let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                    panel.set_clip_rect(rect);
                    panel
                });
            if let Some(width) = compare_layout::resize(
                ui,
                panel.response.rect,
                true,
                ui.scope_id().with((
                    "ordinary-inspector-resize",
                    self.layout.epoch,
                    panel.response.rect.right().to_bits(),
                    panel.response.rect.bottom().to_bits(),
                )),
                interactive,
            ) {
                let width = width.clamp(160., max);
                if (width - actual).abs() > 0.01 {
                    self.layout.state.inspector_width = width;
                }
            }
            panel.inner
        });
        let option_highlights = self.option_panel.highlighted_bytes(&self.ws);
        egui::CentralPanel::default_margins().show(ui, |ui| {
            if self.help.active {
                self.draw_manual(ui);
            } else if self.ws.comparison_active() {
                self.compare_central(ui, interactive);
            } else if let Some(t) = self
                .ws
                .tabs
                .iter_mut()
                .find(|t| Some(t.id) == self.ws.active)
            {
                let marks = self.ws.bookmarks.marks(t.id, t.path.as_deref());
                let (response, n) = grid::draw(
                    lang,
                    ui,
                    t,
                    &mut self.grid,
                    &self.view,
                    (
                        interactive,
                        interactive && std::mem::take(&mut self.focus_grid),
                    ),
                    (marks, &option_highlights),
                );
                rows = n;
                let editable = t.editable();
                let cell = self
                    .grid
                    .context_byte
                    .filter(|_| interactive)
                    .map_or(Cell::Outside, |byte| t.status_cell(byte));
                let context = (
                    t.id,
                    t.identity(),
                    t.content_version(),
                    t.position.selection_revision(),
                );
                let key = self.ws.export_key();
                let requested = std::mem::take(&mut self.keyboard_menu)
                    .then_some(response.rect.center())
                    .or(self.grid.context_anchor);
                if requested.is_some() || response.secondary_clicked() {
                    self.bit_hit = self.capture_hit();
                    self.export_context = key;
                    self.array_context = Some(context);
                    self.bookmarks_ui.context = self.bookmark_target();
                    let byte = self.grid.context_byte;
                    self.option_panel.capture_context(&self.ws, byte);
                }
                let bookmark = self
                    .bookmarks_ui
                    .context
                    .filter(|target| Some(*target) == self.bookmark_target())
                    .map(|target| {
                        (
                            target,
                            bookmarks::commands(lang)
                                .map(|(_, action)| self.bookmark_enabled(target, action)),
                        )
                    });
                command = Self::show_context_menu(
                    lang,
                    &response,
                    requested,
                    &mut self.keyboard_anchor,
                    cell,
                    interactive && editable && settings_available,
                    (
                        if self.array_context == Some(context) && !self.ime {
                            self.ws.array_permission().map(|_| ())
                        } else {
                            Err(msg!("請重新選取", "Select again"))
                        },
                        key.filter(|_| key == self.export_context),
                        bookmark,
                        self.option_panel.context(&self.ws).filter(|_| !self.ime),
                    ),
                )
                .0;
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(24.);
                    if ui
                        .add_enabled(
                            interactive,
                            egui::Button::new(lang.text("新增 BIN", "New BIN")),
                        )
                        .clicked()
                    {
                        command = Some(Command::New);
                    }
                    if ui
                        .add_enabled(
                            interactive,
                            egui::Button::new(
                                lang.text("開啟 BIN 或 Intel HEX", "Open BIN or Intel HEX"),
                            ),
                        )
                        .clicked()
                    {
                        command = Some(Command::Open(false));
                    }
                    ui.add_enabled_ui(interactive, |ui| self.recent_list(ui, false));
                });
            }
        });
        if !self.ws.comparison_active() {
            self.option_panel
                .observe_cursor(&self.ws, self.grid.clicked_byte.take());
        }
        if let Some(c) = command {
            if c == Command::All {
                self.context_select_all = self.ws.active_tab().map(|t| (t.id, t.identity()));
                ctx.request_repaint();
            } else {
                self.execute(c, &ctx);
            }
        }
        if std::mem::take(&mut self.grid.broke_edit) {
            self.ws.break_group();
        }
        if !ctx.memory(|m| m.has_focus(grid::grid_id())) {
            self.cancel_edit();
        }
        self.ws
            .set_inspecting(self.inspecting && !self.option_panel.tab);
        if self.help.active {
        } else if self.ws.comparison_active() {
            self.compare_search_window(&ctx);
            if focused {
                self.ws.demand_comparison_view(&ctx);
            }
        } else {
            self.search_window(&ctx);
            self.checksum_window(&ctx);
            self.ws.demand_view(rows, &ctx);
        }
        self.compare_dispatch_key(&ctx);
        if let Some(mut panel) = panel {
            panel.add_enabled_ui(!self.modal(), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(
                        &mut self.option_panel.tab,
                        false,
                        inspection::title(self.ws.lang),
                    );
                    ui.selectable_value(
                        &mut self.option_panel.tab,
                        true,
                        self.ws.lang.text("Option", "Option"),
                    );
                    if self.option_panel.tab && ui.button("×").clicked() {
                        self.inspecting = false;
                        self.option_panel.shown = false;
                    }
                });
                if self.option_panel.tab {
                    self.option_panel.shown = true;
                    self.draw_option_panel(ui);
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui));
                }
            });
        }
        status_ui.spacing_mut().item_spacing.y = 1.0;
        status_ui.add_enabled_ui(
            self.preferences.draft.is_none() && self.external_prompt.is_none(),
            |ui| self.progress_status(ui),
        );
        // Compact readable text throughout the status body; actions retain
        // their normal control size.
        status_ui.style_mut().override_font_id = Some(egui::FontId::proportional(f32::from(
            effective.interface_size.saturating_sub(2),
        )));
        if !self.ws.comparison_active()
            && self.ws.active_tab().is_some_and(|t| {
                t.editable() && t.format == Format::IntelHex && t.mode == EditMode::Insert
            })
        {
            status_ui.label(tr!(
                lang,
                "格線插入：後段位址 +1 · {}",
                "Grid insertion: Following addresses +1 · {}",
                edit_dialog::hex_shift_warning(lang)
            ));
        }
        if self.help.active {
            status_ui.label(lang.text("使用手冊", "User manual"));
        } else if self.ws.comparison_active() {
            self.compare_status(&mut status_ui)
        } else {
            self.status(&mut status_ui)
        }
        // Summary, warning and actions are outside the message viewport.
        // A full-width message can wrap and scroll without obscuring them.
        let body_height = status_ui.available_height().max(1.0);
        let status_rows = egui::ScrollArea::vertical()
            .id_salt("status-messages")
            // A short pane must not inherit egui's 64-point minimum
            // scrolling viewport: its hidden tail would be unreachable.
            .min_scrolled_height(0.0)
            .max_height(body_height)
            .auto_shrink([false, false])
            .show(&mut status_ui, |ui| self.work_status(ui))
            .inner;
        let mut comparison_escape = false;
        if self.modal()
            && !self
                .comparison_ui
                .pair
                .as_ref()
                .is_some_and(|p| !p.suspended)
        {
            self.dialogs(&ctx, &mut comparison_escape)
        }
        self.pair_window(&ctx);
        if before_input != position(&self.ws) {
            self.ws.retain_edit_focus();
        }
        self.check_paste_selection(&ctx);
        // First route current input and retire stale demands, then collect
        // workers. This avoids a late count/error taking precedence over a
        // selection change delivered in the same frame. Both grid and status
        // are rendered from the same already-adopted snapshot.
        let active_before = self.ws.active;
        let version_before = self
            .ws
            .active_tab()
            .map(|t| (t.identity(), t.content_version()));
        let work_before = self.ws.busy() || self.picker.is_some();
        // The status bar owns cancellation even if the details window is collapsed.
        if let Some(w) = &self.ws.output.running
            && w.show_progress()
            && !self.modal()
        {
            egui::Window::new(if w.save.is_some() {
                lang.text("儲存檔案", "Saving file")
            } else {
                lang.text("匯出或恢復", "Export or recovery")
            })
            .id(Id::unique(("output-progress", w.id())))
            .show(&ctx, |ui| self.output_status(ui, true));
        }
        self.pending_edit_window(&ctx);
        self.settings_window(&ctx);
        self.restore_settings_focus(&ctx);
        self.acknowledge_status(&ctx, status_rows);
        let view_selected = self.theme != previous;
        if ctx.output(|o| {
            o.commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(_)))
        }) {
            self.ws.supersede_copy();
        } else if let Some((id, count)) = self.paste_after_write.take() {
            // No selection produced a write. Queue the paste before polling
            // so a failed earlier write can still cancel its dependent read.
            self.read_field_pastes(id, count, &ctx);
        }
        let correct_search = self.ws.poll(&ctx);
        self.option_panel_frame_with_escape(&ctx, comparison_escape);
        self.poll_picker(&ctx);
        self.collect_recent(&ctx);
        self.sync_replace_tab();
        if correct_search.is_some_and(|id| self.ws.active == Some(id))
            && !self.modal()
            && focused
            && !egui::Popup::is_any_open(&ctx)
        {
            if !self.owns_replacement(&ctx) {
                self.open_search();
                ctx.memory_mut(|m| m.request_focus(self.search_id()));
            }
            ctx.request_repaint();
        }
        self.reconcile_polled_page(active_before, version_before, &ctx);
        self.help.finish_surface_frame();
        // Keys run before the next grid draw. Return focus now, after routing
        // menu input and adopting any worker result, without displacing a widget.
        if view_selected
            && let Some(id) = self.search.menu_owner.take()
            && (id == self.search_id() || id == self.replacement_id())
            && self.search.open
            && !self.modal()
        {
            ctx.memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(id)
                }
            });
        }
        // A save action can release focus after the grid has been drawn.
        // Consume the request this frame, never when a worker completes.
        let save_return = std::mem::take(&mut self.export.return_focus)
            && active_before == self.ws.active
            && self.ws.active_tab().is_some()
            && !self.ws.comparison_active()
            && focused;
        if (save_return
            || (view_selected
                && self
                    .menu_grid_owner
                    .take()
                    .is_some_and(|owner| self.ws.active == Some(owner))))
            && !self.modal()
            && !egui::Popup::is_any_open(&ctx)
        {
            ctx.memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(grid::grid_id());
                    // The previous modal layer still suppresses the grid on
                    // its first draw. Restore it there too, before the next key.
                    self.focus_grid |= save_return && !interactive;
                }
            });
        }
        // A completed worker's repaint may have produced this very frame.
        // Give the newly adopted result a rendering pass without a busy idle loop.
        if work_before && !self.ws.busy() && self.picker.is_none() {
            ctx.request_repaint();
        }
    }
}
impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if !input.dropped_files.is_empty() {
            // A native drop gesture must not also click a control beneath it.
            input
                .events
                .retain(|event| !matches!(event, egui::Event::PointerButton { .. }));
        }
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.layout.window(frame, ui.ctx());
        self.frame(ui);
        self.send_text_output(ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    thread_local! { static TOOLBAR_TARGETS: std::cell::RefCell<Vec<(String, egui::Rect, egui::Rect)>> = const { std::cell::RefCell::new(Vec::new()) }; }
    pub(super) fn toolbar_target(label: &str, rect: egui::Rect, clip: egui::Rect) {
        TOOLBAR_TARGETS.with(|targets| targets.borrow_mut().push((label.to_owned(), rect, clip)));
    }
    #[test]
    fn window_state_exit_retry_or_leave() {
        for retry in [true, false] {
            let mut h = EditUi::new();
            let root = h.temp.0.join("state");
            h.app.layout = crate::layout::Layout::isolated(root.clone());
            std::fs::write(&root, b"KEEP").unwrap();
            h.app.inspecting = true;
            h.app.ws.exit_ready = true;
            h.app.ws.exit_failure = Some("Earlier error".into());
            h.frame(vec![]);
            h.click("Exit");
            wait_reload_button(&mut h, "Retry");
            assert!(!h.app.layout.closing);
            assert_eq!(std::fs::read(&root).unwrap(), b"KEEP");
            if retry {
                std::fs::remove_file(&root).unwrap();
                h.click("Retry");
                let until = std::time::Instant::now() + Duration::from_secs(10);
                while !h.app.layout.closing {
                    h.frame(vec![]);
                    assert!(std::time::Instant::now() < until);
                }
                assert!(crate::layout::Layout::isolated(root).state.inspector);
            } else {
                h.click("Exit without saving window state and recent files");
                assert!(h.app.layout.closing);
                assert_eq!(std::fs::read(&root).unwrap(), b"KEEP");
            }
        }
    }
    #[test]
    fn reset_window_layout_keeps_document_and_directories() {
        let mut h = EditUi::new();
        h.open("example.bin", &[1, 2], false);
        assert_eq!(h.app.ws.dirs[0].as_ref(), Some(&h.temp.0));
        assert!(h.app.ws.overwrite(0, 3, 0));
        h.app.big_endian = true;
        h.app.inspecting = true;
        h.app.layout.state.inspector_width = 280.;
        h.app.layout.state.list = Some(100.);
        h.frame(vec![]);
        h.click("View");
        h.click("Reset window layout");
        assert!(!h.app.inspecting && h.app.big_endian && h.tab().modified());
        assert_eq!(h.app.layout.state.inspector_width, 230.);
        assert_eq!(h.app.layout.state.list, None);
        assert_eq!(h.app.ws.dirs[0].as_ref(), Some(&h.temp.0));
    }
    #[test]
    fn polished_menu_columns_and_safe_form_close() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1060., 640.);
        h.open("practice.bin", b"123456789", false);
        for (lang, theme, size) in [
            (Lang::Zh, ThemePreference::Dark, egui::vec2(1060., 640.)),
            (Lang::En, ThemePreference::Light, egui::vec2(680., 440.)),
        ] {
            h.app.preferences.applied.language = Preference::Fixed(lang);
            h.app.preferences.applied.theme = theme;
            h.screen = size;
            h.frame(vec![]);
            h.click(lang.text("檔案", "File"));
            let out = h.frame(vec![]);
            let rect = |text: &str| {
                status_texts(&out)
                    .into_iter()
                    .rev()
                    .find(|(s, r, clip)| {
                        s == text
                            && clip.contains_rect(*r)
                            && h.ctx
                                .layer_id_at(r.center())
                                .is_some_and(|l| l.order == egui::Order::Foreground)
                    })
                    .unwrap_or_else(|| panic!("menu row missing {text}"))
                    .1
            };
            let new = rect(lang.text("新增", "New"));
            let open = rect(lang.text("開啟", "Open"));
            let save = rect(lang.text("儲存", "Save"));
            let k_new = rect("Ctrl+N");
            let k_open = rect("Ctrl+O");
            let k_save = rect("Ctrl+S");
            assert!(
                (new.left() - open.left()).abs() < 1. && (open.left() - save.left()).abs() < 1.
            );
            assert!(
                (k_new.right() - k_open.right()).abs() < 1.
                    && (k_open.right() - k_save.right()).abs() < 1.
            );
            assert!(save.right() < k_save.left());
            assert!(new.top() < open.top() && open.top() < save.top());
            h.key(Key::Escape, Modifiers::NONE, None);
        }
        h.screen = egui::vec2(1060., 640.);
        h.frame(vec![]);
        h.click("View");
        assert!(
            !status_texts(&h.frame(vec![]))
                .iter()
                .any(|(text, _, _)| text == "Standard mode" || text == "Local settings mode")
        );
        h.key(Key::Escape, Modifiers::NONE, None);
        h.key(Key::N, EditUi::ctrl(), None);
        h.frame(vec![]);
        assert!(h.app.new_dialog.is_some());
        let rect = h
            .ctx
            .memory(|m| m.area_rect(Id::unique("new-bin")))
            .unwrap();
        status_click(&mut h, egui::pos2(rect.right() - 16., rect.top() + 14.));
        assert!(
            h.app.new_dialog.is_none(),
            "title-bar X must cancel New BIN"
        );
        assert_eq!(h.app.ws.tabs.len(), 1);
        h.key(Key::G, EditUi::ctrl(), None);
        h.frame(vec![]);
        let before = h.tab().position.selection;
        // Actual modal X, not the tab close glyph underneath.
        let x = status_texts(&h.frame(vec![]))
            .into_iter()
            .rev()
            .find(|(s, r, clip)| s == "×" && clip.contains_rect(*r) && r.top() > 100.)
            .unwrap()
            .1;
        let title = status_texts(&h.frame(vec![]))
            .into_iter()
            .rev()
            .find(|(s, r, clip)| s == "Go to" && clip.contains_rect(*r) && r.top() > 100.)
            .unwrap()
            .1;
        assert!(x.left() > title.right() + 8.);
        status_click(&mut h, x.center());
        assert!(h.app.number.is_none());
        assert_eq!(before, h.tab().position.selection);
        assert_eq!(
            std::fs::read(h.temp.0.join("practice.bin")).unwrap(),
            b"123456789"
        );
        h.click("Tools");
        h.click("CRC / Checksum");
        h.click("Calculate");
        wait_for_source_data(&mut h, |h| h.tab().calculator.result.is_some());
        assert!(find_text(&h.frame(vec![]), "0xCBF43926").is_some());
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert_eq!(
            std::fs::read(h.temp.0.join("practice.bin")).unwrap(),
            b"123456789"
        );
    }

    #[test]
    fn checksum_tools_fixed_range_and_copy() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1120., 820.);
        h.open("sample.bin", &[0xaa, 0x12, 0x34, 0xbb], true);
        h.app.ws.test_clipboard(Some("KEEP"), false);
        wait_for_source_data(&mut h, |h| h.app.ws.array_permission().is_ok());
        h.click("View");
        h.click("Data inspector");
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .choose_selection(
                crate::model::Selection {
                    anchor: 2,
                    cursor: 1,
                },
                1,
            );
        h.frame(vec![]);
        assert!(find_text(&h.frame(vec![]), "13330   0x3412").is_some());
        h.click("Big Endian");
        assert!(find_text(&h.frame(vec![]), "4660   0x1234").is_some());
        h.click("Tools");
        h.click("Copy as C array");
        wait_for_source_data(&mut h, |h| h.app.ws.array_preview().is_some());
        h.frame(vec![]);
        h.click("Copy");
        wait_for_source_data(&mut h, |h| !h.app.ws.grid_copy_pending());
        assert_eq!(
            h.app.ws.clipboard_text().as_deref(),
            Some("const unsigned char data[] = {0x12, 0x34};")
        );
        h.click("Tools");
        h.click("CRC / Checksum");
        h.frame(vec![]);
        assert_eq!(
            h.tab().calculator.method,
            bineditor_tool_core::Checksum::IsoHdlc
        );
        assert!(h.tab().calculator.result.is_none());
        h.click("Fixed selection");
        h.click("Checksum8");
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .choose_selection(crate::model::Selection::single(3), 1);
        for (action, text) in [
            ("Calculate", "0x46"),
            ("Capture again", "0xBB"),
            ("Whole file", "0xAB"),
        ] {
            if action != "Calculate" {
                h.click(action);
            }
            assert!(h.tab().calculator.result.is_none());
            h.click("Calculate");
            wait_for_source_data(&mut h, |h| h.tab().calculator.result.is_some());
            assert!(find_text(&h.frame(vec![]), text).is_some());
            let n = h.app.ws.clipboard_writes_for_test();
            h.click("Copy result");
            wait_for_source_data(&mut h, |h| !h.app.ws.field_clipboard_busy());
            assert_eq!(h.app.ws.clipboard_text().as_deref(), Some(text));
            assert_eq!(h.app.ws.clipboard_writes_for_test(), n + 1);
        }
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.show_checksum);
    }

    #[test]
    fn inspector_and_array_use_cursor_and_ordered_selection() {
        let mut h = EditUi::new();
        h.open("sample.bin", &[0x12, 0x34, 0x56, 0x78], true);
        h.app.ws.test_clipboard(Some("KEEP"), false);
        wait_for_source_data(&mut h, |h| h.app.ws.array_permission().is_ok());
        assert!(!h.app.inspecting);
        h.click("View");
        h.click("Data inspector");
        assert!(h.app.inspecting);
        for (anchor, cursor, word) in [(0, 1, "22068   0x5634"), (1, 0, "13330   0x3412")] {
            h.app
                .ws
                .active_tab_mut()
                .unwrap()
                .position
                .choose_selection(crate::model::Selection { anchor, cursor }, 1);
            h.app.focus_grid = true;
            h.frame(vec![]);
            assert!(find_text(&h.frame(vec![]), word).is_some());
            if cursor == 1 {
                h.click("Tools");
            } else {
                h.key(Key::F10, Modifiers::SHIFT, None);
            }
            h.frame(vec![]);
            h.click("Copy as C array");
            wait_for_source_data(&mut h, |h| h.app.ws.array_preview().is_some());
            h.frame(vec![]);
            assert_eq!(h.app.ws.array_preview().unwrap().1, &[0x12, 0x34]);
            assert_eq!(h.app.ws.clipboard_writes_for_test(), 1 - cursor);
            h.click("Copy");
            wait_for_source_data(&mut h, |h| !h.app.ws.grid_copy_pending());
            assert_eq!(
                h.app.ws.clipboard_text().as_deref(),
                Some("const unsigned char data[] = {0x12, 0x34};")
            );
        }
        h.click("Big Endian");
        assert!(find_text(&h.frame(vec![]), "305419896   0x12345678").is_some());
    }

    #[test]
    fn comparison_array_uses_active_side_and_resident_edits() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1350., 820.);
        for dir in ["a", "b"] {
            std::fs::create_dir(h.temp.0.join(dir)).unwrap();
        }
        let a = h.open("a/sample.bin", &[0x10, 0x11, 0x12, 0x13], false);
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .choose(1, false, 1);
        assert!(h.app.ws.overwrite(1, 0xa1, 0));
        let b = h.open("b/sample.bin", &[0x20, 0x21, 0xb2, 0xb3, 0x24], true);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0x1003, 0x1002],
                },
                &h.ctx,
            )
            .unwrap();
        comparison_gesture_idle(&mut h);
        h.app.inspecting = true;
        h.app.ws.test_clipboard(Some("KEEP"), false);
        for (side, word, body) in [
            (0, "4769   0x12A1", "0xA1, 0x12"),
            (1, "46002   0xB3B2", "0xB2, 0xB3"),
        ] {
            let view = &mut h.app.ws.comparison.as_mut().unwrap().view;
            view.stacked = side == 1;
            view.set_side(side);
            view.choose_selection(crate::model::Selection {
                anchor: 0x1005,
                cursor: 0x1004,
            });
            h.app.focus_grid = true;
            h.frame(vec![]);
            wait_for_source_data(&mut h, |h| h.app.ws.array_permission().is_ok());
            assert!(find_text(&h.frame(vec![]), word).is_some());
            if side == 0 {
                h.click("Tools");
            } else {
                h.key(Key::F10, Modifiers::SHIFT, None);
            }
            h.frame(vec![]);
            h.click("Copy as C array");
            wait_for_source_data(&mut h, |h| h.app.ws.array_preview().is_some());
            h.frame(vec![]);
            h.click("Copy");
            wait_for_source_data(&mut h, |h| !h.app.ws.grid_copy_pending());
            assert_eq!(
                h.app.ws.clipboard_text().unwrap(),
                format!("const unsigned char data[] = {{{body}}};")
            );
        }
    }
    #[test]
    fn selection_export_file_and_grid_routes() {
        for i in 0..7 {
            let mut h = EditUi::new();
            h.open("test.bin", &[0xa1, 0xb2, 0xc3], false);
            h.app
                .ws
                .active_tab_mut()
                .unwrap()
                .position
                .set_selection(Some(crate::model::Selection {
                    anchor: 1,
                    cursor: 0,
                }));
            h.frame(vec![]);
            match i {
                0 => h.click("File"),
                1 => h.key(Key::F10, Modifiers::SHIFT, None),
                2 => h.key(Key::Menu, Modifiers::NONE, None),
                _ => {
                    let out = h.frame(vec![]);
                    let p = find_text(&out, if i % 2 == 1 { "B2" } else { "C3" }).unwrap();
                    let button = |pressed| egui::Event::PointerButton {
                        pos: p,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    };
                    let mut events = vec![egui::Event::PointerMoved(p), button(true)];
                    if i < 5 {
                        h.frame(std::mem::take(&mut events));
                    }
                    events.extend([button(false), egui::Event::PointerMoved(Pos2::new(3., 3.))]);
                    h.frame(events);
                }
            }
            h.frame(vec![]);
            h.frame(vec![]);
            h.click(export::label(Lang::En));
            assert!(h.app.output_modal(), "route {i}");
            let s = h.tab().position.selection.unwrap();
            assert_eq!(
                (s.anchor, s.cursor),
                if i >= 4 && i % 2 == 0 { (2, 2) } else { (1, 0) }
            );
            h.key(Key::Escape, Modifiers::NONE, None);
            assert!(!h.app.output_modal());
            assert_eq!(std::fs::read_dir(&h.temp.0).unwrap().count(), 1);
        }
    }
    #[test]
    fn selection_export_keyboard_preview_and_write() {
        for read_only in [false, true] {
            let mut h = EditUi::new();
            h.open("input.bin", &[0x81, 0x12, 0x23], read_only);
            h.app
                .ws
                .active_tab_mut()
                .unwrap()
                .position
                .set_selection(Some(crate::model::Selection {
                    anchor: 2,
                    cursor: 1,
                }));
            h.key(Key::E, EditUi::ctrl(), None);
            h.app.export.choose(h.temp.0.clone());
            let dest = h.temp.0.join("selection.bin");
            h.frame(vec![]);
            h.frame(vec![]);
            if read_only {
                h.click("Preview");
            } else {
                h.click("selection.bin");
                h.key(Key::Enter, Modifiers::NONE, None);
                assert!(h.app.ws.output.running.is_none() && h.app.ws.output.ready.is_none());
                h.key(Key::Enter, Modifiers::NONE, None);
            }
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while h.app.ws.busy() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < deadline)
            }
            assert!(!dest.exists());
            h.frame(vec![]);
            h.frame(vec![]);
            assert!(
                h.app.ws.output.ready.is_some(),
                "readonly={read_only} failure={:?} modal={}",
                h.app.ws.failure,
                h.app.modal()
            );
            h.click("Confirm export");
            while h.app.ws.busy() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < deadline)
            }
            assert_eq!(std::fs::read(dest).unwrap(), [0x12, 0x23]);
            assert_eq!(
                std::fs::read(h.temp.0.join("input.bin")).unwrap(),
                [0x81, 0x12, 0x23]
            );
            assert_eq!(h.tab().position.selection.unwrap().anchor, 2);
            assert_eq!(h.tab().editable(), !read_only);
        }
    }
    // All fixtures synthetic. These tests derive values from the fixture,
    // not from product hit or clipboard permission code.
    // Source probes can outlive the last visible read. Wait for the
    // operation's actual precondition before sending the first gesture.
    fn wait_for_source_data(h: &mut EditUi, ready: impl Fn(&EditUi) -> bool) {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !ready(h) {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end, "source not ready");
        }
    }
    #[test]
    fn comparison_export_side_uses_original_offsets_and_current_bytes() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1120., 820.);
        for dir in ["a", "b"] {
            std::fs::create_dir(h.temp.0.join(dir)).unwrap();
        }
        let a = h.open("a/source.bin", &[0x11, 0x4C, 0x51, 0x22], false);
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .choose(2, false, 1);
        assert!(h.app.ws.overwrite(2, 0x50, 0));
        let b = h.open("b/source.bin", &[0x88, 0x99, 0x4E, 0x4F, 0x66], true);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0x1003, 0x1002],
                },
                &h.ctx,
            )
            .unwrap();
        comparison_gesture_idle(&mut h);
        let v = &mut h.app.ws.comparison.as_mut().unwrap().view;
        v.unit = AddressUnit::FourBytes;
        for side in [1, 0] {
            v.set_side(side);
            v.choose_range(ByteRange::new(0x1004, 0x1006).unwrap());
        }
        let original = v.selection;
        h.app.focus_grid = true;
        h.frame(vec![]);
        wait_for_source_data(&mut h, |h| h.app.ws.export_side(1).is_some());
        for (side, start, name, record) in [
            (0, "", "from-a", ":020001004C5061"),
            (1, "", "from-b", ":020002004E4F5F"),
            (1, "0", "zero", ":020000004E4F61"),
        ] {
            h.key(Key::E, EditUi::ctrl(), None);
            assert!(h.app.output_modal());
            h.app.export.choose(h.temp.0.clone());
            h.frame(vec![]);
            h.frame(vec![]);
            if side == 1 {
                h.click("Export B");
            }
            h.click("Intel HEX");
            h.app.export.filename(name);
            h.app.export.mapping(start, "FF");
            h.click("Preview");
            wait_reload_button(&mut h, "Confirm export");
            let dest = h.temp.0.join(name);
            assert!(!dest.exists());
            assert_eq!(
                h.app.ws.output.ready.as_ref().unwrap().0.key.tab,
                [a, b][side]
            );
            h.click("Confirm export");
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.dirs[3].as_ref(), Some(&h.temp.0));
            let text = std::fs::read_to_string(dest).unwrap();
            let lines: Vec<_> = text.lines().collect();
            assert!(lines.contains(&record), "{text}");
            assert_eq!(lines.last(), Some(&":00000001FF"));
            let view = &h.app.ws.comparison().unwrap().view;
            assert_eq!((view.side, view.selection), (0, original));
            assert!(h.app.ws.tabs[0].modified());
            assert!(
                h.ctx
                    .memory(|m| m.has_focus(crate::compare_grid::grid_id(0)))
            );
        }
        assert_eq!(
            std::fs::read(h.temp.0.join("a/source.bin")).unwrap(),
            [0x11, 0x4C, 0x51, 0x22]
        );
    }

    #[test]
    fn comparison_export_context_and_file_use_grid_selection() {
        for route in 0..5 {
            let mut h = ordered_bytes_pair();
            wait_for_source_data(&mut h, |h| h.app.ws.export_side(1).is_some());
            let side = usize::from(route < 2);
            let out = h.frame(vec![]);
            if side == 1 {
                let from = find_text(&out, "4F").unwrap();
                let to = find_text(&out, "4B").unwrap();
                let primary = |p, down| {
                    ordered_button(p, down, egui::PointerButton::Primary, Modifiers::NONE)
                };
                h.frame(vec![egui::Event::PointerMoved(from), primary(from, true)]);
                h.frame(vec![egui::Event::PointerMoved(
                    find_text(&out, "4D").unwrap(),
                )]);
                h.frame(vec![egui::Event::PointerMoved(to)]);
                h.frame(vec![primary(to, false)]);
                assert_eq!(
                    h.app.ws.export_key().unwrap().range,
                    ByteRange::new(0, 3).unwrap(),
                    "drag route {route}"
                );
                let p = find_text(&out, "4E").unwrap();
                let secondary =
                    |down| ordered_button(p, down, egui::PointerButton::Secondary, Modifiers::NONE);
                let mut events = vec![egui::Event::PointerMoved(p), secondary(true)];
                if route == 1 {
                    h.frame(std::mem::take(&mut events));
                }
                events.extend([secondary(false), egui::Event::PointerMoved(to)]);
                h.frame(events);
            } else {
                h.app.ws.comparison.as_mut().unwrap().view.stacked = true;
                h.frame(vec![]);
                h.key(Key::A, EditUi::ctrl(), None);
                match route {
                    2 => h.key(Key::Menu, Modifiers::NONE, None),
                    3 => h.key(Key::F10, Modifiers::SHIFT, None),
                    _ => h.click("File"),
                }
            }
            h.frame(vec![]);
            h.frame(vec![]);
            h.click(export::label(Lang::En));
            assert!(h.app.output_modal(), "route {route}");
            let k = h.app.ws.export_key().unwrap();
            assert_eq!(k.comparison.unwrap().side, side);
            assert_eq!(k.range, ByteRange::new(0, 3).unwrap());
            h.key(Key::Escape, Modifiers::NONE, None);
            assert!(h.app.ws.comparison_active() && !h.app.output_modal());
        }
    }

    fn ordered_bytes_pair() -> EditUi {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1060., 640.);
        let a = h.open("ordered-left.bin", b"KLP", false);
        let b = h.open("ordered-right.bin", b"MNO", false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0x1003; 2],
                },
                &h.ctx,
            )
            .unwrap();
        comparison_gesture_idle(&mut h);
        h.app.ws.comparison.as_mut().unwrap().list_open = false;
        h.app.focus_grid = true;
        h.frame(vec![]);
        h
    }
    // Independent sample: address 0x1003..=0x1005, incomplete second
    // 4-byte group. Values differ from the planner's fixture.
    fn family_bytes_pair() -> EditUi {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1060., 640.);
        let a = h.open("family-left.bin", &[0xA1, 0xB2, 0xC3], false);
        let b = h.open("family-right.bin", &[0xD4, 0xE5, 0xF6], false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0x1003; 2],
                },
                &h.ctx,
            )
            .unwrap();
        comparison_gesture_idle(&mut h);
        let c = h.app.ws.comparison.as_mut().unwrap();
        c.list_open = false;
        c.view.unit = AddressUnit::FourBytes;
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.frame(vec![]);
        h
    }

    fn family_click(h: &mut EditUi, p: Pos2, q: Pos2, button: egui::PointerButton, part: usize) {
        let d = ordered_button(p, true, button, Modifiers::NONE);
        let u = ordered_button(p, false, button, Modifiers::NONE);
        let m = egui::Event::PointerMoved(q);
        match part {
            0 => {
                h.frame(vec![d]);
                h.frame(vec![u]);
                h.frame(vec![m]);
            }
            1 => {
                h.frame(vec![d]);
                h.frame(vec![u, m]);
            }
            2 => {
                h.frame(vec![d, u, m]);
            }
            _ => {
                h.frame(vec![d, u]);
                h.frame(vec![m]);
            }
        }
        h.frame(vec![]);
        h.frame(vec![]);
    }

    #[test]
    fn comparison_click_family_preserves_actual_context_and_double_tail() {
        use egui::PointerButton::{Primary, Secondary};
        for kind in 0..2 {
            for side in 0..2 {
                for target in 0..2 {
                    for part in 0..4 {
                        let mut h = family_bytes_pair();
                        let out = h.frame(vec![]);
                        let tail = find_text(&out, ["C3", "F6"][side]).unwrap();
                        let base = find_text(&out, ["A1", "D4"][side]).unwrap();
                        let penultimate = find_text(&out, ["B2", "E5"][side]).unwrap();
                        // True first click: A context can be outside the
                        // previous selection. B context lies inside a
                        // two-byte selection produced by genuine dragging.
                        h.time += 1.;
                        let initial = if kind == 1 {
                            tail
                        } else if side == 1 {
                            penultimate
                        } else {
                            base
                        };
                        h.frame(vec![egui::Event::PointerMoved(initial)]);
                        h.frame(vec![comparison_gesture_button(initial, true)]);
                        if kind == 0 && side == 1 {
                            h.frame(vec![egui::Event::PointerMoved(tail)]);
                            h.frame(vec![comparison_gesture_button(tail, false)]);
                        } else {
                            h.frame(vec![comparison_gesture_button(initial, false)]);
                        }
                        let expected_range = if kind == 0 && side == 0 {
                            (0x1005, 0x1005)
                        } else {
                            (0x1004, 0x1005)
                        };
                        if kind == 0 {
                            let prior = h
                                .app
                                .ws
                                .comparison()
                                .unwrap()
                                .view
                                .effective_selection()
                                .unwrap();
                            assert_eq!(
                                (prior.anchor, prior.cursor),
                                if side == 0 {
                                    (0x1003, 0x1003)
                                } else {
                                    expected_range
                                }
                            );
                            h.time += 1.;
                        }
                        // Opposite-pane title/bar after release; q must
                        // not steal side, nor reduce the selected group.
                        let native_q = h
                            .ctx
                            .read_response(
                                crate::compare_grid::grid_id(1 - side).with(if target == 0 {
                                    "side"
                                } else {
                                    "scroll"
                                }),
                            )
                            .unwrap();
                        let q = native_q.interact_rect.center();
                        let r = h
                            .ctx
                            .read_response(crate::compare_grid::grid_id(side))
                            .unwrap();
                        assert!(
                            r.interact_rect.contains(tail) && native_q.interact_rect.contains(q)
                        );
                        assert_eq!(r.layer_id, native_q.layer_id);
                        let versions = h
                            .app
                            .ws
                            .tabs
                            .iter()
                            .map(|t| (t.id, t.content_version()))
                            .collect::<Vec<_>>();
                        let history = h.app.ws.history_summary();
                        h.app.ws.test_clipboard(Some("CD"), false);
                        let counts = (
                            h.app.ws.clipboard_dispatches_for_test(),
                            h.app.ws.clipboard_writes_for_test(),
                        );
                        h.frame(vec![egui::Event::PointerMoved(tail)]);
                        family_click(
                            &mut h,
                            tail,
                            q,
                            if kind == 0 { Secondary } else { Primary },
                            part,
                        );
                        let c = h.app.ws.comparison().unwrap();
                        let sel = c.view.effective_selection().unwrap();
                        assert_eq!(
                            (c.view.side, sel.anchor, sel.cursor),
                            (side, expected_range.0, expected_range.1),
                            "kind={kind} side={side} target={target} part={part}"
                        );
                        let menu = egui::Popup::is_any_open(&h.ctx);
                        assert_eq!(menu, kind == 0);
                        if menu {
                            h.click("Copy HEX");
                        } else {
                            h.key(Key::C, EditUi::ctrl(), None);
                        }
                        comparison_gesture_idle(&mut h);
                        h.frame(vec![]);
                        let value = if kind == 0 && side == 0 {
                            "C3"
                        } else {
                            ["B2 C3", "E5 F6"][side]
                        };
                        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some(value));
                        assert_eq!(
                            (
                                h.app.ws.clipboard_dispatches_for_test(),
                                h.app.ws.clipboard_writes_for_test()
                            ),
                            (counts.0 + 1, counts.1 + 1)
                        );
                        assert_eq!(h.app.ws.history_summary(), history);
                        assert_eq!(
                            h.app
                                .ws
                                .tabs
                                .iter()
                                .map(|t| (t.id, t.content_version()))
                                .collect::<Vec<_>>(),
                            versions
                        );
                        assert_eq!(
                            std::fs::read(h.temp.0.join("family-left.bin")).unwrap(),
                            [0xA1, 0xB2, 0xC3]
                        );
                        assert_eq!(
                            std::fs::read(h.temp.0.join("family-right.bin")).unwrap(),
                            [0xD4, 0xE5, 0xF6]
                        );
                        eprintln!(
                            "family kind={kind} side={side} q_type={target} chunk={part} copied={value} once"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn comparison_click_family_reverse_does_not_create_data_action() {
        use egui::PointerButton::{Primary, Secondary};
        for target in 0..2 {
            for side in 0..2 {
                // Right click on title / vertical bar owns no context.
                // Genuine second primary click on title/bar can perform
                // that control only, not select an inferred data group.
                for kind in 0..3 {
                    for part in [0, 2] {
                        let mut h = family_bytes_pair();
                        let out = h.frame(vec![]);
                        let q = find_text(&out, ["C3", "F6"][1 - side]).unwrap();
                        let ctrl = h
                            .ctx
                            .read_response(
                                crate::compare_grid::grid_id(side).with(if target == 0 {
                                    "side"
                                } else {
                                    "scroll"
                                }),
                            )
                            .unwrap();
                        let p = ctrl.interact_rect.center();
                        h.time += 1.;
                        if kind == 2 {
                            h.frame(vec![egui::Event::PointerMoved(p)]);
                            h.frame(vec![comparison_gesture_button(p, true)]);
                            h.frame(vec![comparison_gesture_button(p, false)]);
                        }
                        let view = &h.app.ws.comparison().unwrap().view;
                        let before = (view.side, view.cursor, view.selection);
                        h.app.ws.test_clipboard(Some("CD"), false);
                        let counts = (
                            h.app.ws.clipboard_dispatches_for_test(),
                            h.app.ws.clipboard_writes_for_test(),
                        );
                        h.frame(vec![egui::Event::PointerMoved(p)]);
                        family_click(
                            &mut h,
                            p,
                            q,
                            if kind == 1 { Secondary } else { Primary },
                            part,
                        );
                        let view = &h.app.ws.comparison().unwrap().view;
                        let after = (view.side, view.cursor, view.selection);
                        assert_eq!((after.1, after.2), (before.1, before.2));
                        assert_eq!(
                            after.0,
                            if kind != 1 && target == 0 {
                                side
                            } else {
                                before.0
                            }
                        );
                        assert!(!egui::Popup::is_any_open(&h.ctx));
                        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("CD"));
                        assert_eq!(
                            (
                                h.app.ws.clipboard_dispatches_for_test(),
                                h.app.ws.clipboard_writes_for_test()
                            ),
                            counts
                        );
                        eprintln!(
                            "reverse kind={kind} side={side} control={target} chunk={part} no data action"
                        );
                    }
                }
            }
        }
    }

    fn ordered_button(
        pos: Pos2,
        pressed: bool,
        button: egui::PointerButton,
        modifiers: Modifiers,
    ) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            pressed,
            button,
            modifiers,
        }
    }
    #[test]
    fn comparison_ordered_release_uses_event_position_not_post_release_hover() {
        for side in 0..2 {
            for secondary in [false, true] {
                for chunk in 0..5 {
                    let mut h = ordered_bytes_pair();
                    let out = h.frame(vec![]);
                    let p = find_text(&out, ["4C", "4E"][side]).unwrap();
                    let q = find_text(&out, ["4B", "4D"][if chunk == 4 { 1 - side } else { side }])
                        .unwrap();
                    let button = if secondary {
                        egui::PointerButton::Secondary
                    } else {
                        egui::PointerButton::Primary
                    };
                    let down = ordered_button(p, true, button, Modifiers::NONE);
                    let up = ordered_button(p, false, button, Modifiers::NONE);
                    let hover = egui::Event::PointerMoved(q);
                    h.app.ws.test_clipboard(Some("CD"), false);
                    h.time += 1.;
                    h.frame(vec![egui::Event::PointerMoved(p)]);
                    match chunk {
                        0 => {
                            h.frame(vec![down]);
                            h.frame(vec![up]);
                            h.frame(vec![hover]);
                        }
                        1 => {
                            h.frame(vec![down]);
                            h.frame(vec![up, hover]);
                        }
                        2 | 4 => {
                            h.frame(vec![down, up, hover]);
                        }
                        _ => {
                            h.frame(vec![down, up]);
                            h.frame(vec![hover]);
                        }
                    }
                    h.frame(vec![]);
                    let expected = ["4C", "4E"][side];
                    let v = &h.app.ws.comparison().unwrap().view;
                    let s = v.effective_selection().expect("actual selected Byte");
                    assert_eq!(
                        (v.side, s.anchor, s.cursor),
                        (side, 0x1004, 0x1004),
                        "side={side} secondary={secondary} chunk={chunk}"
                    );
                    if secondary {
                        assert!(egui::Popup::is_any_open(&h.ctx));
                        h.click("Copy HEX");
                    } else {
                        h.key(Key::C, EditUi::ctrl(), None);
                    }
                    comparison_gesture_idle(&mut h);
                    assert_eq!(h.app.ws.clipboard_text().as_deref(), Some(expected));
                    assert_eq!(
                        (
                            h.app.ws.clipboard_dispatches_for_test(),
                            h.app.ws.clipboard_writes_for_test()
                        ),
                        (1, 1)
                    );
                    eprintln!(
                        "C01 side={side} secondary={secondary} chunk={chunk}: {expected} once, original actual release Byte"
                    );
                }
            }
        }
    }
    #[test]
    fn comparison_ordered_shift_extends_from_press_modifiers_and_drag_ends_on_release() {
        // Shift-up in the same vs later frame is the same accepted click.
        let mut failures = vec![];
        for mode in 0..3 {
            let mut h = ordered_bytes_pair();
            let out = h.frame(vec![]);
            let anchor = find_text(&out, "4D").unwrap();
            let p = find_text(&out, "4F").unwrap();
            h.frame(vec![
                egui::Event::PointerMoved(anchor),
                comparison_gesture_button(anchor, true),
            ]);
            h.frame(vec![comparison_gesture_button(anchor, false)]);
            h.time += 1.;
            let mods = if mode == 2 {
                Modifiers::NONE
            } else {
                Modifiers::SHIFT
            };
            let d = ordered_button(p, true, egui::PointerButton::Primary, mods);
            let u = ordered_button(p, false, egui::PointerButton::Primary, mods);
            let shift = egui::Event::ModifiersChanged(mods);
            let release = egui::Event::ModifiersChanged(Modifiers::NONE);
            if mode == 0 {
                h.frame(vec![shift, egui::Event::PointerMoved(p), d, u, release]);
            } else {
                h.frame(vec![shift, egui::Event::PointerMoved(p), d, u]);
                if mode == 1 {
                    h.frame(vec![release]);
                }
            }
            h.frame(vec![]);
            let v = &h.app.ws.comparison().unwrap().view;
            let s = v.effective_selection().unwrap();
            let expected = if mode == 2 {
                (0x1005, 0x1005, "4F")
            } else {
                (0x1003, 0x1005, "4D 4E 4F")
            };
            let actual_selection = (v.side, s.anchor, s.cursor);
            h.app.ws.test_clipboard(Some("CD"), false);
            h.key(Key::C, EditUi::ctrl(), None);
            comparison_gesture_idle(&mut h);
            let actual = h.app.ws.clipboard_text().unwrap();
            let counts = (
                h.app.ws.clipboard_dispatches_for_test(),
                h.app.ws.clipboard_writes_for_test(),
            );
            eprintln!(
                "C03 Shift mode {mode}: expected {}, actual {actual}; selection {actual_selection:?}, counts={counts:?}",
                expected.2
            );
            if actual_selection != (1, expected.0, expected.1)
                || actual != expected.2
                || counts != (1, 1)
            {
                failures.push(mode);
            }
        }
        assert!(failures.is_empty(), "Shift failed modes: {failures:?}");
        for split in [false, true] {
            let mut h = ordered_bytes_pair();
            let out = h.frame(vec![]);
            let first = find_text(&out, "4D").unwrap();
            let last = find_text(&out, "4F").unwrap();
            let hover = find_text(&out, "4E").unwrap();
            h.time += 1.;
            h.frame(vec![egui::Event::PointerMoved(last)]);
            let d = comparison_gesture_button(last, true);
            let held = egui::Event::PointerMoved(first);
            let u = comparison_gesture_button(first, false);
            let post = egui::Event::PointerMoved(hover);
            if split {
                h.frame(vec![d]);
                h.frame(vec![held]);
                h.frame(vec![u, post]);
            } else {
                h.frame(vec![d, held, u, post]);
            }
            h.frame(vec![]);
            let sel = h
                .app
                .ws
                .comparison()
                .unwrap()
                .view
                .effective_selection()
                .unwrap();
            assert_eq!(
                (sel.anchor, sel.cursor),
                (0x1005, 0x1003),
                "drag split={split}"
            );
            h.app.ws.test_clipboard(Some("CD"), false);
            h.key(Key::C, EditUi::ctrl(), None);
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("4D 4E 4F"));
            assert_eq!(
                (
                    h.app.ws.clipboard_dispatches_for_test(),
                    h.app.ws.clipboard_writes_for_test()
                ),
                (1, 1)
            );
            eprintln!(
                "C03 reverse held drag split={split}: 4D 4E 4F once; post-release hover inert"
            );
        }
    }

    // C03: a shared comparison control is selected by its original
    // coordinates, not the final hover. The divider owns no gesture.
    #[test]
    fn comparison_ordered_header_vertical_and_divider() {
        for target in 0..5 {
            let mut observed = Vec::new();
            for packed in [false, true] {
                let (mut h, _, _) = comparison_gesture_pair(401);
                h.app.ws.comparison.as_mut().unwrap().view.stacked = false;
                if target == 1 {
                    h.app.ws.comparison.as_mut().unwrap().view.set_side(1);
                }
                h.app.focus_grid = true;
                h.frame(vec![]);
                let title = |side| {
                    h.ctx
                        .read_response(crate::compare_grid::grid_id(side).with("side"))
                        .unwrap()
                        .rect
                };
                let bar = |side| {
                    h.ctx
                        .read_response(crate::compare_grid::grid_id(side).with("scroll"))
                        .unwrap()
                        .rect
                };
                let (p, q) = match target {
                    0 => (title(1).center(), title(0).center()),
                    1 => (title(0).center(), title(1).center()),
                    2 | 3 => {
                        let r = bar(target - 2);
                        (
                            Pos2::new(r.center().x, r.bottom() - 3.),
                            Pos2::new(r.center().x, r.top() + 3.),
                        )
                    }
                    _ => {
                        let a = bar(0);
                        let b = h
                            .ctx
                            .read_response(crate::compare_grid::grid_id(1))
                            .unwrap()
                            .rect;
                        let point = Pos2::new((a.right() + b.left()) * 0.5, a.center().y);
                        assert!(!a.contains(point) && !b.contains(point));
                        (point, b.center())
                    }
                };
                let before = {
                    let c = h.app.ws.comparison().unwrap();
                    (c.view.side, c.view.top, c.view.cursor, c.view.selection)
                };
                let d = comparison_gesture_button(p, true);
                let u = comparison_gesture_button(p, false);
                h.frame(vec![egui::Event::PointerMoved(p)]);
                if packed {
                    h.frame(vec![d, u, egui::Event::PointerMoved(q)]);
                } else {
                    h.frame(vec![d]);
                    h.frame(vec![u]);
                    h.frame(vec![egui::Event::PointerMoved(q)]);
                }
                h.frame(vec![]);
                let c = h.app.ws.comparison().unwrap();
                let state = (c.view.side, c.view.top, c.view.cursor, c.view.selection);
                match target {
                    0 => assert_eq!(state.0, 1),
                    1 => assert_eq!(state.0, 0),
                    2 | 3 => assert!(state.1 > 0),
                    _ => assert_eq!(state, before),
                }
                eprintln!("C03 header/vertical/divider {target} packed={packed}: {state:?}");
                observed.push(state);
            }
            assert_eq!(observed[0], observed[1]);
        }
    }

    // C05 independent, hand-computed caret positions. Real click, real
    // nonempty input and next text after an empty frame; no product predicate.
    #[test]
    fn comparison_field_caret_survives_focus_transition_and_next_text() {
        for (key, start_at_right, expected) in [
            (Key::Home, true, "A512"),
            (Key::ArrowLeft, true, "1A52"),
            (Key::ArrowRight, false, "1A52"),
            (Key::End, false, "12A5"),
        ] {
            for sequence in 0..3 {
                let key_first = sequence == 1;
                let (mut h, _, _) = comparison_gesture_pair(3);
                h.key(Key::F, EditUi::ctrl(), None);
                h.frame(vec![]);
                h.frame(vec![egui::Event::Text("12".into())]);
                let c = h.app.ws.comparison().unwrap();
                assert_eq!(c.searches[0].text, "12");
                let field =
                    egui::Id::unique(("compare-pattern", c.page_id, c.view.side, c.revision()));
                h.app.focus_grid = true;
                h.frame(vec![]);
                assert!(
                    h.ctx
                        .memory(|m| m.has_focus(crate::compare_grid::grid_id(0)))
                );
                let rect = h.ctx.read_response(field).unwrap().interact_rect;
                // The short two-character input occupies only the far
                // left of the field. A click in its empty right space
                // gives caret 2; a click at the left edge gives caret 0.
                let pos = Pos2::new(
                    if start_at_right {
                        rect.right() - 5.
                    } else {
                        rect.left() + 1.
                    },
                    rect.center().y,
                );
                let old = {
                    let c = h.app.ws.comparison().unwrap();
                    (c.view.cursor, c.view.selection, c.last_rank())
                };
                let counts = (
                    h.app.ws.clipboard_dispatches_for_test(),
                    h.app.ws.clipboard_writes_for_test(),
                );
                let click = [
                    comparison_gesture_button(pos, true),
                    comparison_gesture_button(pos, false),
                ];
                let arrows = [
                    comparison_gesture_key(key, Modifiers::NONE, true),
                    comparison_gesture_key(key, Modifiers::NONE, false),
                ];
                let mut events = vec![egui::Event::PointerMoved(pos)];
                if key_first {
                    events.extend(arrows.clone());
                    events.extend(click.clone());
                } else {
                    events.extend(click.clone());
                    events.extend(arrows.clone());
                }
                if sequence == 2 {
                    // Real caret navigation after the mouse has placed it.
                    h.frame(vec![
                        egui::Event::PointerMoved(pos),
                        click[0].clone(),
                        click[1].clone(),
                    ]);
                    h.frame(arrows.to_vec());
                } else {
                    h.frame(events);
                }
                assert!(
                    h.ctx.memory(|m| m.has_focus(field)),
                    "{key:?}/{key_first}: end-pass"
                );
                h.frame(vec![]);
                assert!(
                    h.ctx.memory(|m| m.has_focus(field)),
                    "{key:?}/{key_first}: next frame"
                );
                h.frame(vec![egui::Event::Text("A5".into())]);
                let c = h.app.ws.comparison().unwrap();
                // Egui TextEdit handles key events before its pointer
                // caret interaction in a single pass (builder.rs). The
                // standalone native-widget control below establishes that
                // same-pass click placement wins regardless of raw ordering.
                // Separate frames verify genuine arrow/Home/End semantics.
                let wanted = if sequence == 2 {
                    expected
                } else if start_at_right {
                    "12A5"
                } else {
                    "A512"
                };
                assert_eq!(c.searches[0].text, wanted, "{key:?}/{sequence}");
                assert_eq!((c.view.cursor, c.view.selection, c.last_rank()), old);
                assert_eq!(
                    (
                        h.app.ws.clipboard_dispatches_for_test(),
                        h.app.ws.clipboard_writes_for_test()
                    ),
                    counts
                );
                assert!(!egui::Popup::is_any_open(&h.ctx));
                eprintln!(
                    "caret key={key:?} sequence={sequence} expected={wanted} actual={}",
                    c.searches[0].text
                );
            }
        }
    }

    #[test]
    fn comparison_field_native_textedit_click_and_key_order_control() {
        for (key, right) in [
            (Key::Home, true),
            (Key::ArrowLeft, true),
            (Key::ArrowRight, false),
            (Key::End, false),
        ] {
            for key_first in [false, true] {
                let ctx = egui::Context::default();
                let id = egui::Id::unique("native-order-control");
                let mut value = "12".to_owned();
                let mut rect = egui::Rect::ZERO;
                let mut time = 0.;
                let mut run =
                    |events: Vec<egui::Event>, rect: &mut egui::Rect, value: &mut String| {
                        time += 0.04;
                        let mut output = ctx.run_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    Pos2::ZERO,
                                    egui::vec2(500., 300.),
                                )),
                                time: Some(time),
                                focused: true,
                                events,
                                ..Default::default()
                            },
                            |ui| {
                                let field = ui.add(egui::TextEdit::singleline(value).id(id));
                                *rect = field.rect;
                                field.request_focus(); // standalone widget already owns the keys
                            },
                        );
                        output.textures_delta.clear();
                    };
                run(vec![], &mut rect, &mut value);
                run(vec![], &mut rect, &mut value);
                let pos = Pos2::new(
                    if right {
                        rect.right() - 5.
                    } else {
                        rect.left() + 1.
                    },
                    rect.center().y,
                );
                let click = [
                    comparison_gesture_button(pos, true),
                    comparison_gesture_button(pos, false),
                ];
                let key_events = [
                    comparison_gesture_key(key, Modifiers::NONE, true),
                    comparison_gesture_key(key, Modifiers::NONE, false),
                ];
                let mut events = vec![egui::Event::PointerMoved(pos)];
                if key_first {
                    events.extend(key_events);
                    events.extend(click);
                } else {
                    events.extend(click);
                    events.extend(key_events);
                }
                run(events, &mut rect, &mut value);
                run(vec![], &mut rect, &mut value);
                run(vec![egui::Event::Text("A5".into())], &mut rect, &mut value);
                let expected = if right { "12A5" } else { "A512" };
                assert_eq!(value, expected, "native {key:?}/{key_first}");
                eprintln!("standalone native TextEdit {key:?}/{key_first}: {value}");
            }
        }
    }

    use super::*;
    use crate::model::Selection;
    use egui::{FontId, Pos2};
    fn find_texts(out: &egui::FullOutput, label: &str) -> Vec<Pos2> {
        fn collect(shape: &egui::Shape, label: &str, matches: &mut Vec<Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    matches.push(t.pos + t.galley.rect.center().to_vec2());
                }
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, label, matches);
                    }
                }
                _ => {}
            }
        }
        let mut matches = Vec::new();
        for shape in &out.shapes {
            collect(&shape.shape, label, &mut matches);
        }
        TOOLBAR_TARGETS.with(|targets| {
            for (_, rect, _) in targets
                .borrow()
                .iter()
                .filter(|(name, rect, clip)| name == label && clip.contains_rect(*rect))
            {
                let pos = rect.center();
                let index = matches
                    .iter()
                    .position(|p| p.y > pos.y)
                    .unwrap_or(matches.len());
                matches.insert(index, pos);
            }
        });
        matches
    }
    fn find_text(out: &egui::FullOutput, label: &str) -> Option<Pos2> {
        find_texts(out, label).first().copied().or_else(|| {
            let (name, keys) = menu_label_parts(label);
            keys.and_then(|_| find_texts(out, name).first().copied())
        })
    }
    struct EditUi {
        ctx: egui::Context,
        app: App,
        time: f64,
        screen: egui::Vec2,
        temp: crate::workspace::tests::Temp,
    }
    impl EditUi {
        fn new() -> Self {
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            let temp = crate::workspace::tests::Temp::new();
            let mut app = App::empty(&ctx);
            app.preferences =
                crate::layout::preferences::Settings::load(Some(temp.0.join("preferences")));
            Self {
                ctx,
                app,
                time: 0.,
                screen: egui::vec2(1000., 700.),
                temp,
            }
        }
        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            TOOLBAR_TARGETS.with(|targets| targets.borrow_mut().clear());
            self.frame_with_focus(events, true)
        }
        fn frame_with_focus(
            &mut self,
            events: Vec<egui::Event>,
            focused: bool,
        ) -> egui::FullOutput {
            TOOLBAR_TARGETS.with(|targets| targets.borrow_mut().clear());
            self.time += 0.04;
            let mut out = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, self.screen)),
                    time: Some(self.time),
                    focused,
                    events,
                    ..Default::default()
                },
                |ui| self.app.frame(ui),
            );
            out.textures_delta.clear();
            out
        }
        fn open(&mut self, name: &str, data: &[u8], read_only: bool) -> DocumentId {
            let path = self.temp.0.join(name);
            std::fs::write(&path, data).unwrap();
            self.app.ws.launch_open(
                OpenRequest::new(
                    path,
                    OpenOptions {
                        read_only,
                        ..Default::default()
                    },
                ),
                &self.ctx,
            );
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while self.app.ws.opening() {
                self.frame(vec![]);
                assert!(std::time::Instant::now() < deadline);
            }
            self.app.focus_grid = true;
            self.frame(vec![]);
            while self.app.ws.busy() {
                self.frame(vec![]);
                assert!(std::time::Instant::now() < deadline);
            }
            self.frame(vec![]);
            self.app.ws.active.unwrap()
        }
        fn key(&mut self, key: Key, mods: Modifiers, text: Option<&str>) {
            let mut events = vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: mods,
            }];
            if let Some(text) = text {
                events.push(egui::Event::Text(text.into()));
            }
            events.push(egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: false,
                repeat: false,
                modifiers: mods,
            });
            self.frame(events);
        }
        fn click(&mut self, label: &str) {
            let out = self.frame(vec![]);
            let (name, shortcut) = menu_label_parts(label);
            let pos = if egui::Popup::is_any_open(&self.ctx) {
                status_texts(&out)
                    .into_iter()
                    .rev()
                    .filter(|(text, rect, clip)| {
                        (text == label || shortcut.is_some() && text == name)
                            && clip.contains_rect(*rect)
                    })
                    .map(|(_, rect, _)| rect.center())
                    .find(|p| {
                        self.ctx
                            .layer_id_at(*p)
                            .is_some_and(|layer| layer.order == egui::Order::Foreground)
                    })
                    .or_else(|| find_text(&out, label))
            } else if (self.app.export.save.is_some() && matches!(label, "Save" | "?"))
                || (self.app.pattern_dialog.is_some() && matches!(label, "Insert" | "Overwrite"))
            {
                find_texts(&out, label).last().copied()
            } else {
                find_text(&out, label)
            }
            .unwrap_or_else(|| panic!("label not found: {label}"));
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ]);
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }]);
        }
        // A preview label may be below the fold (especially with longer source
        // paths or different platform font metrics). Verify the painted,
        // clipped output by scrolling the actual dialog rather than assuming
        // every label fits into its first frame.
        fn scroll_pattern_labels(&mut self, labels: &[&str]) {
            fn visible_text(out: &egui::FullOutput, label: &str) -> bool {
                fn contains(shape: &egui::Shape, clip: egui::Rect, label: &str) -> bool {
                    match shape {
                        egui::Shape::Text(t) => {
                            t.galley.text() == label
                                && clip.contains(t.pos + t.galley.rect.center().to_vec2())
                        }
                        egui::Shape::Vec(shapes) => shapes.iter().any(|s| contains(s, clip, label)),
                        _ => false,
                    }
                }
                out.shapes
                    .iter()
                    .any(|s| contains(&s.shape, s.clip_rect, label))
            }
            let out = self.frame(vec![]);
            let mut remaining: Vec<_> = labels
                .iter()
                .copied()
                .filter(|label| !visible_text(&out, label))
                .collect();
            if remaining.is_empty() {
                return;
            }
            // At normal width the preview scrolls independently of the inputs.
            let pos = status_texts(&out)
                .into_iter()
                .find_map(|(label, rect, clip)| {
                    (label.starts_with("Target: ") && clip.intersects(rect))
                        .then_some(clip.intersect(rect).center())
                })
                .or_else(|| find_text(&out, "HEX pattern"))
                .unwrap_or_else(|| panic!("pattern scroll anchor not found: {remaining:?}"));
            for _ in 0..24 {
                self.frame(vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0., -48.),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: Modifiers::NONE,
                    },
                ]);
                for _ in 0..4 {
                    let out = self.frame(vec![]);
                    remaining.retain(|label| !visible_text(&out, label));
                    if remaining.is_empty() {
                        return;
                    }
                }
            }
            panic!("preview labels not reachable by scrolling: {remaining:?}");
        }
        fn open_context(&mut self, label: &str) {
            let out = self.frame(vec![]);
            let pos = find_text(&out, label).unwrap_or_else(|| panic!("label not found: {label}"));
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ]);
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: Modifiers::NONE,
            }]);
            assert!(egui::Popup::is_any_open(&self.ctx));
        }
        fn right_click(&mut self, label: &str) {
            self.open_context(label);
            self.key(Key::Escape, Modifiers::NONE, None);
            self.frame(vec![]);
            assert!(!egui::Popup::is_any_open(&self.ctx));
        }
        fn tab(&self) -> &crate::workspace::Tab {
            self.app.ws.active_tab().unwrap()
        }
        fn ctrl() -> Modifiers {
            Modifiers {
                ctrl: true,
                command: true,
                ..Default::default()
            }
        }
        fn typing(&mut self, key: Key, text: &str) {
            self.key(key, Modifiers::NONE, Some(text));
        }
    }
    include!("app/bit_tests.rs");
    include!("app/save_tests.rs");
    include!("app/phase3b_tests.rs");
    include!("app/phase3c_tests.rs");
    include!("app/sparse_edit_tests.rs");
    include!("app/status_review_tests.rs");
    include!("app/transfer_tests.rs");
    include!("app/language_tests.rs");
    include!("app/settings_tests.rs");
    include!("app/option_table_tests.rs");
    #[test]
    fn comparison_defaults_exclude_invalid_second_document() {
        let mut h = EditUi::new();
        let a = h.open("first.bin", &[1], true);
        let b = h.open("second.bin", &[2], false);
        h.click("first.bin");
        h.click("second.bin");
        h.app
            .ws
            .tabs
            .iter_mut()
            .find(|t| t.id == a)
            .unwrap()
            .invalid = true;
        h.key(Key::M, EditUi::ctrl(), None);
        h.frame(vec![]);
        assert_eq!(h.app.comparison_ui.chosen(), [Some(b), None]);
        h.app.open_pair(Some(b));
        assert_eq!(h.app.comparison_ui.chosen(), [Some(b), None]);
        h.frame(vec![]);
        assert_eq!(h.app.comparison_ui.chosen(), [Some(b), None]);
        h.app
            .ws
            .tabs
            .iter_mut()
            .find(|t| t.id == a)
            .unwrap()
            .invalid = false;
        h.frame(vec![]);
        assert_eq!(h.app.comparison_ui.chosen(), [Some(b), Some(a)]);
    }
    #[test]
    fn comparison_defaults_follow_distinct_tab_clicks() {
        let mut h = EditUi::new();
        let a = h.open("first.bin", &[1], false);
        let b = h.open("second.bin", &[2], true);
        let c = h.open("third.bin", &[3], false);
        for name in ["first.bin", "third.bin", "third.bin"] {
            h.click(name);
        }
        h.key(Key::M, EditUi::ctrl(), None);
        assert_eq!(h.app.comparison_ui.chosen(), [Some(a), Some(c)]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.app.open_pair(Some(b));
        assert_eq!(h.app.comparison_ui.chosen(), [Some(b), None]);
        h.app.open_pair(Some(c));
        assert_eq!(h.app.comparison_ui.chosen(), [Some(c), Some(a)]);
        h.app.ws.switch(b);
        h.app.open_pair(None);
        assert_eq!(h.app.comparison_ui.chosen(), [Some(b), None]);
    }
    #[test]
    fn actual_comparison_pair_readonly_keys_and_return() {
        let mut h = EditUi::new();
        let a = h.open("left.bin", &[0x10, 0x20, 0x30, 0x40, 0x50, 0x60], false);
        let b = h.open("right.bin", &[0x10, 0xAA, 0xBB, 0x40, 0xFF, 0x60], false);
        let versions = h
            .app
            .ws
            .tabs
            .iter()
            .map(|t| (t.id, t.content_version(), t.position.selection))
            .collect::<Vec<_>>();
        h.key(Key::M, EditUi::ctrl(), None);
        let out = h.frame(vec![]);
        assert!(find_text(&out, "Choose comparison files").is_some());
        h.click("Start comparison");
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert!(h.app.ws.comparison_active());
        assert_eq!(h.app.ws.comparison().unwrap().pair.ids, [b, a]);
        h.key(Key::F7, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        h.key(Key::F7, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(4));
        h.key(Key::F7, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(4));
        let initial_history = h.app.ws.history_summary();
        wait_for_source_data(&mut h, |h| h.app.ws.export_key().is_some());
        let initial_clipboard = "91";
        h.app.ws.test_clipboard(Some(initial_clipboard), false);
        for side in ["A", "B"] {
            h.click(side);
            h.key(Key::E, EditUi::ctrl(), None);
            assert!(h.app.output_modal());
            assert_eq!(
                h.app.ws.export_key().unwrap().tab,
                if side == "A" { b } else { a }
            );
            h.key(Key::Escape, Modifiers::NONE, None);
            assert!(h.app.ws.comparison_active() && !h.app.modal());
            for key in [
                Key::V,
                Key::H,
                Key::I,
                Key::R,
                Key::Z,
                Key::Y,
                Key::X,
                Key::S,
                Key::F2,
            ] {
                h.key(key, EditUi::ctrl(), None);
                assert!(!h.app.modal(), "unexpected edit modal {side} {key:?}");
            }
            for key in [Key::Z, Key::S, Key::F2] {
                h.key(key, EditUi::ctrl() | Modifiers::SHIFT, None);
                assert!(
                    !h.app.modal(),
                    "unexpected modified shortcut {side} {key:?}"
                );
            }
            for key in [
                Key::Insert,
                Key::Delete,
                Key::Enter,
                Key::A,
                Key::F,
                Key::Backspace,
                Key::F2,
            ] {
                h.key(key, Modifiers::NONE, None);
                assert!(!h.app.modal());
            }
            h.key(Key::F2, Modifiers::SHIFT, None);
            h.frame(vec![
                egui::Event::Cut,
                egui::Event::Paste("80".into()),
                egui::Event::Text("AA".into()),
            ]);
            assert_eq!(h.app.ws.history_summary(), initial_history);
            assert_eq!(
                h.app.ws.clipboard_text().as_deref(),
                Some(initial_clipboard)
            );
        }
        assert_eq!(
            h.app
                .ws
                .tabs
                .iter()
                .map(|t| (t.id, t.content_version(), t.position.selection))
                .collect::<Vec<_>>(),
            versions
        );
        h.key(Key::Escape, Modifiers::NONE, None);
        assert_eq!(h.app.ws.active, Some(b));
        assert!(h.app.ws.comparison().is_some());
        h.click("Compare A / B");
        assert!(h.app.ws.comparison_active());
        h.key(Key::W, EditUi::ctrl(), None);
        h.frame(vec![]);
        assert!(h.app.ws.comparison().is_none());
        assert_eq!(h.app.ws.tabs.len(), 2);
    }

    #[test]
    fn actual_comparison_pair_open_cancel_format_and_duplicate() {
        let mut h = EditUi::new();
        let a = h.open("first.bin", &[0x11, 0x22], false);
        assert!(h.app.ws.type_byte(0, 0x33, 0, &h.ctx));
        let version = h.app.ws.active_tab().unwrap().content_version();
        h.key(Key::M, EditUi::ctrl(), None);
        h.click("Open other file");
        assert!(h.app.open_options.is_some());
        h.frame(vec![]);
        h.click("Cancel");
        h.frame(vec![]);
        assert!(h.app.comparison_ui.pair.is_some());
        assert!(h.app.ws.comparison().is_none());
        assert_eq!(h.app.ws.tabs.len(), 1);
        assert_eq!(h.app.ws.active_tab().unwrap().content_version(), version);

        // Real open workflow, controlled result of the unavailable native
        // picker. Preserve the pair form through a format prompt and cancel.
        for (name, bytes, choice) in [
            ("cancel.otp", &b"data"[..], None),
            (
                "bad.fpga",
                &b":01000000AA54\n:00000001FF\n"[..],
                Some(Format::IntelHex),
            ),
            ("open.otp", &b"data"[..], Some(Format::Binary)),
            ("first.bin", &b"unused"[..], Some(Format::Binary)),
        ] {
            let path = h.temp.0.join(name);
            if name != "first.bin" {
                std::fs::write(&path, bytes).unwrap();
            }
            h.click("Open other file");
            let opts = h.app.open_options.take().unwrap();
            h.app.picker = Some(Picker {
                join: thread::spawn(move || {
                    Some(OpenRequest::selected(path, opts).map_err(|e| Message::error(&e)))
                }),
                ignored: false,
                native: true,
            });
            let end = std::time::Instant::now() + Duration::from_secs(5);
            while h.app.picker.is_some() || h.app.ws.opening() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < end);
            }
            if name != "first.bin" {
                assert!(h.app.ws.format_prompt.is_some());
                // Newly created modal may need an egui layout frame before
                // the text is painted; inspect concrete shapes, never sleep.
                let mut visible = false;
                for _ in 0..8 {
                    let out = h.frame(vec![]);
                    assert!(h.app.comparison_ui.pair.as_ref().unwrap().suspended);
                    if find_text(&out, "Intel HEX").is_some() {
                        visible = true;
                        break;
                    }
                }
                assert!(visible, "format modal is not painted: {name}");
                match choice {
                    None => h.key(Key::Escape, Modifiers::NONE, None),
                    Some(Format::IntelHex) => h.click("Intel HEX"),
                    Some(Format::Binary) => h.click("Binary"),
                }
                while h.app.ws.opening() {
                    h.frame(vec![]);
                    assert!(std::time::Instant::now() < end);
                }
            }
            h.frame(vec![]);
            assert!(h.app.comparison_ui.pair.is_some(), "{name}");
            assert!(h.app.ws.comparison().is_none());
            let left = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
            assert_eq!(left.cell(0), Cell::Data(0x33));
            assert_eq!(left.content_version(), version);
            assert_eq!(
                h.app.ws.tabs.len(),
                if matches!(name, "open.otp" | "first.bin") {
                    2
                } else {
                    1
                }
            );
        }
        // The real native-picker response is simulated while its thread is
        // held; the UI discard action revokes any late selected file.
        let late = h.temp.0.join("late.bin");
        std::fs::write(&late, [7]).unwrap();
        h.click("Open other file");
        let opts = h.app.open_options.take().unwrap();
        let (release, held) = std::sync::mpsc::channel();
        h.app.picker = Some(Picker {
            join: thread::spawn(move || {
                held.recv().unwrap();
                Some(OpenRequest::selected(late, opts).map_err(|e| Message::error(&e)))
            }),
            ignored: false,
            native: true,
        });
        h.frame(vec![]);
        h.click("Ignore this file selection");
        assert!(h.app.picker.as_ref().unwrap().ignored);
        release.send(()).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while h.app.picker.is_some() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.tabs.len(), 2);
        let out = h.frame(vec![]);
        assert!(find_text(&out, "Choose comparison files").is_some());
        h.click("Start comparison");
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert!(h.app.ws.comparison_active());
        assert!(h.app.ws.comparison().unwrap().pair.ids.contains(&a));
        assert_eq!(
            h.app
                .ws
                .tabs
                .iter()
                .find(|t| t.id == a)
                .unwrap()
                .content_version(),
            version
        );
    }

    #[test]
    fn help_backdrop_is_visible_but_cannot_accept_underlying_input() {
        let mut h = EditUi::new();
        let id = h.open("backdrop.bin", &[0x12, 0x34], false);
        h.ctx.set_theme(ThemePreference::Light);
        h.frame(vec![]);
        h.app.open_about(&h.ctx);
        assert!(find_text(&h.frame(vec![]), "12").is_some());
        h.click("View licenses");
        assert!(find_text(&h.frame(vec![]), "12").is_some());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.help.front_open());
        h.ctx.set_theme(ThemePreference::Dark);
        h.click("12");
        h.typing(Key::A, "A");
        h.typing(Key::B, "B");
        h.key(Key::W, EditUi::ctrl(), None);
        let underneath = h.frame(vec![]);
        let discard = find_text(&underneath, "Discard").expect("underlying confirmation");
        h.key(Key::F1, Modifiers::NONE, None);
        let shown = h.frame(vec![]);
        assert!(h.app.help.front_open());
        assert!(
            find_text(&shown, "Discard").is_some(),
            "covered confirmation remains painted"
        );
        h.frame(vec![
            egui::Event::PointerMoved(discard),
            egui::Event::PointerButton {
                pos: discard,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ]);
        h.frame(vec![egui::Event::PointerButton {
            pos: discard,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }]);
        assert!(h.app.ws.discard_prompt.is_some());
        assert_eq!(h.app.ws.active, Some(id));
        assert_eq!(h.tab().cell(0), Cell::Data(0xAB));
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(!h.app.help.front_open());
        assert!(h.app.ws.discard_prompt.is_some());
        h.click("Cancel");
        assert_eq!(
            std::fs::read(h.temp.0.join("backdrop.bin")).unwrap(),
            [0x12, 0x34]
        );
    }

    #[test]
    fn manual_font_size_is_independent_and_preserves_reading_target() {
        let mut h = EditUi::new();
        h.app.open_manual(&h.ctx, None);
        h.app.preferences.applied.manual_size = 20;
        let out = h.frame(vec![]);
        fn shape_size(shape: &egui::Shape, text: &str, size: f32) -> bool {
            match shape {
                egui::Shape::Text(t) => {
                    t.galley.text().contains(text)
                        && t.galley
                            .job
                            .sections
                            .iter()
                            .any(|s| s.format.font_id.size == size)
                }
                egui::Shape::Vec(parts) => parts.iter().any(|part| shape_size(part, text, size)),
                _ => false,
            }
        }
        let read_size = |out: &egui::FullOutput, text: &str, size: f32| {
            out.shapes
                .iter()
                .any(|shape| shape_size(&shape.shape, text, size))
        };
        assert!(read_size(&out, "Use a disposable sample", 20.));
        assert!(read_size(&out, "File", 14.));
        assert_eq!(h.app.help.reading_for_test().0, "quick-start");
        h.app.preferences.applied.manual_size = 14;
        let out = h.frame(vec![]);
        assert!(read_size(&out, "Use a disposable sample", 14.));
        assert_eq!(h.app.help.reading_for_test().0, "quick-start");
        assert_eq!(h.app.shown_preferences.data_size, 14);
    }

    #[test]
    fn help_manual_tab_has_no_document_command_target() {
        let mut h = EditUi::new();
        let a = h.open("manual-a.bin", &[0x12, 0x34], false);
        let b = h.open("manual-b.bin", &[0xAB, 0xCD], true);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.active && h.app.help.open);
        assert_eq!(h.app.ws.active, None);
        for key in [Key::S, Key::H, Key::Z, Key::F2, Key::F7] {
            h.key(key, EditUi::ctrl(), None);
        }
        h.frame(vec![
            egui::Event::Text("FF".into()),
            egui::Event::Paste("AA".into()),
        ]);
        assert!(h.app.help.active);
        assert_eq!(h.app.ws.tabs.len(), 2);
        assert!(h.app.ws.tabs.iter().all(|t| !t.modified()));
        assert_eq!(
            std::fs::read(h.temp.0.join("manual-a.bin")).unwrap(),
            [0x12, 0x34]
        );
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(a));
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(b));
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert!(h.app.help.active);
        h.key(Key::W, EditUi::ctrl(), None);
        assert!(!h.app.help.open);
        assert_eq!(h.app.ws.active, Some(b));
    }
    #[test]
    fn help_comparison_search_b_preserves_text_and_three_escape_layers() {
        let (mut h, _, _) = comparison_gesture_pair(3);
        h.click("B");
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("35 4".into())]);
        let c = h.app.ws.comparison().unwrap();
        assert_eq!(c.view.side, 1);
        assert_eq!(c.searches[1].text, "35 4");
        let owner = Id::unique(("compare-pattern", c.page_id, c.view.side, c.revision()));
        let prior = (c.view.cursor, c.view.selection, c.view.side);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        assert!(h.app.ws.comparison_active());
        h.frame(vec![egui::Event::Text("FF".into())]);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.help.front_open());
        assert!(h.app.comparison_ui.search_open);
        h.frame(vec![]);
        assert!(h.ctx.memory(|m| m.has_focus(owner)));
        let c = h.app.ws.comparison().unwrap();
        assert_eq!(c.searches[1].text, "35 4");
        assert_eq!((c.view.cursor, c.view.selection, c.view.side), prior);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.comparison_ui.search_open);
        assert!(h.app.ws.comparison_active());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.ws.comparison_active());
        assert_eq!(h.app.ws.tabs.len(), 2);
    }
    #[test]
    fn local_settings_roots_isolate_recent_preferences_and_bookmarks() {
        use crate::layout::{Layout, bookmarks::Bookmarks, preferences::Settings};
        let temp = crate::workspace::tests::Temp::new();
        let exe = temp.0.join("BinEditor Tool.exe");
        let flag = temp.0.join("local-config.flag");
        let shared = temp.0.join("shared.bin");
        let standard_only = temp.0.join("standard.bin");
        let local_only = temp.0.join("local.bin");
        for p in [&shared, &standard_only, &local_only] {
            std::fs::write(p, [0x12, 0x34]).unwrap();
        }
        let fresh = || {
            let mut h = EditUi::new();
            let layout = Layout::load_from(Some(exe.clone()), |k| {
                matches!(k, "APPDATA" | "XDG_CONFIG_HOME").then(|| temp.0.join("user"))
            });
            h.app.ws.state_root = layout.root.clone();
            h.app.preferences = Settings::load(layout.root.clone());
            h.app.ws.bookmarks = Bookmarks::load(layout.root.clone());
            h.app.layout = layout;
            h
        };
        let open = |h: &mut EditUi, path: &std::path::Path| {
            h.app.open_path(path.to_owned(), None, &h.ctx);
            let until = std::time::Instant::now() + Duration::from_secs(8);
            loop {
                h.frame(vec![]);
                if h.app
                    .ws
                    .active_tab()
                    .is_some_and(|t| t.path.as_deref() == Some(path))
                    && h.app
                        .layout
                        .state
                        .recent
                        .first()
                        .is_some_and(|e| e.path == path)
                {
                    return;
                }
                assert!(std::time::Instant::now() < until, "open not accepted");
                std::thread::yield_now();
            }
        };
        let finish = |h: &mut EditUi| {
            h.app.ws.exit_ready = true;
            let until = std::time::Instant::now() + Duration::from_secs(8);
            while !h.app.layout.closing {
                h.frame(vec![]);
                assert!(
                    std::time::Instant::now() < until,
                    "configuration did not finish"
                );
                std::thread::yield_now();
            }
            h.app.layout.assert_test_save_ok();
        };
        let mut standard_snapshot = None;
        for (local, size, name, extra) in [
            (false, 14, "standard mark", &standard_only),
            (true, 20, "local mark", &local_only),
        ] {
            if local {
                std::fs::write(&flag, []).unwrap();
            }
            let mut h = fresh();
            assert_eq!(h.app.layout.is_local_settings(), local);
            assert!(h.app.ws.tabs.is_empty());
            assert!(h.app.layout.state.recent.is_empty());
            h.app.preferences.open().manual_size = size;
            h.app.preferences.apply(true, &h.ctx);
            settings_wait(&mut h);
            assert_eq!(h.app.preferences.applied.manual_size, size);
            open(&mut h, extra);
            open(&mut h, &shared);
            let id = h.app.ws.active.unwrap();
            h.app
                .ws
                .bookmarks
                .set(id, Some(&shared), 1, Some(name.into()));
            assert_eq!(h.tab().cell(1), Cell::Data(0x34));
            finish(&mut h);
            let root = h.app.layout.root.clone().unwrap();
            let files = ["settings.json", "state.json", "bookmarks.json"];
            let read = files.map(|f| std::fs::read(root.join(f)).unwrap());
            assert!(
                read.iter()
                    .all(|v| serde_json::from_slice::<serde_json::Value>(v).is_ok())
            );
            if !local {
                standard_snapshot = Some(read);
            } else {
                let other = temp.0.join("user/bineditor-tool");
                assert_eq!(
                    standard_snapshot.as_ref().unwrap(),
                    &files.map(|f| std::fs::read(other.join(f)).unwrap())
                );
            }
            let mut reopened = fresh();
            assert!(reopened.app.ws.tabs.is_empty());
            assert_eq!(reopened.app.preferences.applied.manual_size, size);
            assert_eq!(
                reopened
                    .app
                    .layout
                    .state
                    .recent
                    .iter()
                    .map(|e| e.path.clone())
                    .collect::<Vec<_>>(),
                [shared.clone(), extra.clone()]
            );
            open(&mut reopened, &shared);
            let id = reopened.app.ws.active.unwrap();
            assert_eq!(
                reopened
                    .app
                    .ws
                    .bookmarks
                    .marks(id, Some(&shared))
                    .unwrap()
                    .get(&1)
                    .unwrap(),
                name
            );
            finish(&mut reopened);
        }
        std::fs::remove_file(&flag).unwrap();
        let standard = fresh();
        assert_eq!(standard.app.preferences.applied.manual_size, 14);
        assert_eq!(standard.app.layout.state.recent[1].path, standard_only);
        assert_eq!(
            standard
                .app
                .ws
                .bookmarks
                .marks(0, Some(&shared))
                .unwrap()
                .get(&1)
                .unwrap(),
            "standard mark"
        );
        assert_eq!(std::fs::read(&shared).unwrap(), [0x12, 0x34]);
    }

    #[test]
    fn local_settings_badge_is_noninteractive_and_keeps_all_menus() {
        let mut h = EditUi::new();
        let base = h.temp.0.join("program");
        std::fs::create_dir(&base).unwrap();
        let flag = base.join("local-config.flag");
        let install = |h: &mut EditUi| {
            h.app.layout =
                crate::layout::Layout::load_from(Some(base.join("BinEditor Tool.exe")), |k| {
                    matches!(k, "APPDATA" | "XDG_CONFIG_HOME").then(|| base.join("user"))
                });
        };
        for (lang, theme, width, size) in [
            (Lang::Zh, ThemePreference::Light, 1060., 14),
            (Lang::En, ThemePreference::Dark, 680., 18),
        ] {
            h.screen = egui::vec2(width, 440.);
            h.app.preferences.applied.language = Preference::Fixed(lang);
            h.app.preferences.applied.theme = theme;
            h.app.preferences.applied.interface_size = size;
            let labels = [
                lang.text("檔案", "File"),
                lang.text("編輯", "Edit"),
                lang.text("搜尋", "Search"),
                lang.text("比較", "Compare"),
                lang.text("工具", "Tools"),
                lang.text("檢視", "View"),
                lang.text("說明", "Help"),
            ];
            let menu_rects = |out: &egui::FullOutput| {
                let texts = status_texts(out);
                labels.map(|label| {
                    texts
                        .iter()
                        .find(|(text, r, clip)| {
                            text == label && r.top() < 40. && clip.contains_rect(*r)
                        })
                        .unwrap_or_else(|| panic!("missing menu {label}"))
                        .1
                })
            };
            install(&mut h);
            h.frame(vec![]);
            let standard = h.frame(vec![]);
            let before = menu_rects(&standard);
            let badge = lang.text("獨立設定", "Local settings");
            assert!(find_text(&standard, badge).is_none());
            assert!(!h.app.layout.is_local_settings());
            assert_eq!(
                h.app.layout.mode(lang),
                lang.text("一般模式", "Standard mode")
            );
            h.click(lang.text("說明", "Help"));
            h.click(lang.text("關於 BinEditor Tool", "About BinEditor Tool"));
            assert!(find_text(&h.frame(vec![]), lang.text("一般模式", "Standard mode")).is_some());
            h.key(Key::Escape, Modifiers::NONE, None);
            h.frame(vec![]);

            std::fs::write(&flag, []).unwrap();
            install(&mut h);
            h.frame(vec![]);
            let local = h.frame(vec![]);
            let menus = menu_rects(&local);
            assert_eq!(before, menus, "badge must not move any menu");
            let full_badge =
                find_text(&local, badge).or_else(|| find_text(&local, lang.text("獨立", "Local")));
            if let Some(pos) = full_badge {
                assert!(pos.x > menus.last().unwrap().right());
                assert!(pos.x > width * 0.75);
                h.frame(vec![egui::Event::PointerMoved(pos)]);
                let tooltip = lang.text(
                    "設定、最近開啟紀錄與書籤存放在程式旁的 config 資料夾。",
                    "Settings, recent files and bookmarks are stored in the config folder next to the application.",
                );
                let mut shown = false;
                for _ in 0..50 {
                    let out = h.frame(vec![]);
                    let text = status_texts(&out)
                        .into_iter()
                        .map(|(s, _, _)| s)
                        .collect::<Vec<_>>()
                        .join(" ");
                    if text.contains(tooltip) {
                        shown = true;
                        break;
                    }
                }
                assert!(shown, "badge tooltip missing");
                status_click(&mut h, pos);
                assert!(h.app.layout.is_local_settings());
                assert!(!h.app.modal());
            } else {
                assert_eq!(width, 680., "normal window must show full badge");
            }
            h.app.layout.state.toolbar = false;
            let hidden = h.frame(vec![]);
            assert_eq!(menu_rects(&hidden), menus);
            assert_eq!(
                find_text(&hidden, badge).is_some(),
                find_text(&local, badge).is_some()
            );
            h.app.ws.test_clipboard(None, false);
            h.click(lang.text("說明", "Help"));
            h.click(lang.text("關於 BinEditor Tool", "About BinEditor Tool"));
            h.frame(vec![]);
            let expected = lang.text("獨立設定模式", "Local settings mode");
            let about = h.frame(vec![]);
            assert!(find_text(&about, expected).is_some());
            let copy = lang.text("複製版本資訊", "Copy version information");
            let pos = find_text(&about, copy).unwrap();
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                comparison_gesture_button(pos, true),
            ]);
            h.time += 0.04;
            let mut out = h.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
                    time: Some(h.time),
                    focused: true,
                    events: vec![comparison_gesture_button(pos, false)],
                    ..Default::default()
                },
                |ui| {
                    h.app.frame(ui);
                    h.app.send_text_output(ui.ctx());
                },
            );
            out.textures_delta.clear();
            comparison_gesture_idle(&mut h);
            let text = h.app.ws.clipboard_text().unwrap();
            assert!(text.contains(expected));
            assert!(!text.contains(base.to_string_lossy().as_ref()));
            h.key(Key::Escape, Modifiers::NONE, None);
            h.frame(vec![]);
            h.app.ws.exit_ready = true;
            let until = std::time::Instant::now() + Duration::from_secs(6);
            while !h.app.layout.closing {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < until);
                std::thread::yield_now();
            }
            h.app.ws.exit_ready = false;
            std::fs::remove_file(&flag).unwrap();
        }
    }

    #[test]
    fn help_context_returns_to_actual_comparison_caret_and_about_copy_is_private() {
        let (mut h, _, _) = comparison_gesture_pair(3);
        h.click("B");
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("35 4".into())]);
        h.key(Key::Home, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.click("Read full chapter");
        h.frame(vec![]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("A".into())]);
        assert_eq!(h.app.ws.comparison().unwrap().searches[1].text, "3A5 4");
        h.key(Key::Escape, Modifiers::NONE, None);
        h.app.ws.test_clipboard(Some("clipboard-secret"), false);
        let count = h.app.ws.clipboard_writes_for_test();
        h.screen = egui::vec2(680., 440.);
        h.click("Help");
        h.click("About BinEditor Tool");
        assert!(h.app.help.front_open());
        assert_eq!(h.app.ws.clipboard_writes_for_test(), count);
        let pos = find_text(&h.frame(vec![]), "Copy version information").unwrap();
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            comparison_gesture_button(pos, true),
        ]);
        // Normal application ui() sends egui's text output through the
        // existing native clipboard queue. The common test frame helper
        // intentionally leaves output commands in FullOutput instead.
        h.time += 0.04;
        let _ = h.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
                time: Some(h.time),
                focused: true,
                events: vec![comparison_gesture_button(pos, false)],
                ..Default::default()
            },
            |ui| {
                h.app.frame(ui);
                h.app.send_text_output(ui.ctx());
            },
        );
        comparison_gesture_idle(&mut h);
        let text = h.app.ws.clipboard_text().unwrap();
        assert!(
            text.starts_with(concat!("BinEditor Tool ", env!("CARGO_PKG_VERSION"), "\n")),
            "actual clipboard: {text:?}"
        );
        assert_eq!(h.app.ws.clipboard_writes_for_test(), count + 1);
        assert_eq!(text.lines().count(), 8);
        assert!(!text.contains("Build commit") && !text.contains("(modified)"));
        let screen = h.frame(vec![]);
        assert!(find_text(&screen, "BinEditor Tool").is_some());
        assert!(find_text(&screen, &format!("Version {}", env!("CARGO_PKG_VERSION"))).is_some());
        for line in text.lines().skip(1) {
            let (label, value) = line.split_once(": ").unwrap();
            assert!(find_text(&screen, label).is_some(), "Missing label {label}");
            assert!(find_text(&screen, value).is_some(), "Missing value {value}");
        }
        for private in [
            "clipboard-secret",
            "gesture-a.bin",
            "gesture-b.bin",
            "3A5 4",
        ] {
            assert!(!text.contains(private));
        }
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.ws.comparison_active());
    }
    #[test]
    fn help_manual_search_routes_keys_and_wraps_visible_count() {
        let mut h = EditUi::new();
        let a = h.open("query-isolation.bin", &[0x12, 0x34], false);
        let before = h.app.ws.active_tab().unwrap().content_version();
        h.frame(vec![
            comparison_gesture_key(Key::F1, Modifiers::NONE, true),
            egui::Event::Text("AA".into()),
            egui::Event::Paste("FF".into()),
            comparison_gesture_key(Key::F1, Modifiers::NONE, false),
        ]);
        assert!(h.app.help.active);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("crc".into())]);
        let count = include_str!("../../../docs/desktop/USER_GUIDE.md")
            .to_ascii_lowercase()
            .matches("crc")
            .count();
        assert!(count > 1);
        let out = h.frame(vec![]);
        assert!(find_text(&out, &format!("1 / {count}")).is_some());
        h.key(Key::F3, Modifiers::SHIFT, None);
        let out = h.frame(vec![]);
        assert!(find_text(&out, &format!("{count} / {count}")).is_some());
        assert!(find_text(&out, "Wrapped").is_some());
        h.key(Key::F3, Modifiers::NONE, None);
        let out = h.frame(vec![]);
        assert!(find_text(&out, &format!("1 / {count}")).is_some());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.help.active);
        h.key(Key::W, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(a));
        assert_eq!(h.app.ws.active_tab().unwrap().content_version(), before);
        assert!(!h.app.ws.active_tab().unwrap().modified());
    }
    #[test]
    fn help_new_dialog_same_frame_enter_escape_and_return() {
        let mut h = EditUi::new();
        let a = h.open("new-dialog-source.bin", &[0x12, 0x34], false);
        let before = h.tab().content_version();
        h.key(Key::N, EditUi::ctrl(), None);
        assert!(h.app.new_dialog.is_some());
        h.frame(vec![
            comparison_gesture_key(Key::F1, Modifiers::NONE, true),
            comparison_gesture_key(Key::Enter, Modifiers::NONE, true),
            comparison_gesture_key(Key::F1, Modifiers::NONE, false),
            comparison_gesture_key(Key::Enter, Modifiers::NONE, false),
        ]);
        assert!(h.app.help.front_open());
        assert!(h.app.new_dialog.is_some());
        assert_eq!(h.app.ws.tabs.len(), 1);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.frame(vec![
            comparison_gesture_key(Key::Escape, Modifiers::NONE, true),
            comparison_gesture_key(Key::Enter, Modifiers::NONE, true),
            comparison_gesture_key(Key::Escape, Modifiers::NONE, false),
            comparison_gesture_key(Key::Enter, Modifiers::NONE, false),
        ]);
        assert!(!h.app.help.front_open());
        assert!(h.app.new_dialog.is_some());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.new_dialog.is_none());
        assert_eq!(h.app.ws.active, Some(a));
        assert_eq!(h.tab().content_version(), before);
        assert_eq!(
            std::fs::read(h.temp.0.join("new-dialog-source.bin")).unwrap(),
            [0x12, 0x34]
        );
    }
    #[test]
    fn help_checksum_fixed_range_and_result_round_trip() {
        let mut h = EditUi::new();
        h.open("crc-source.bin", b"123456789", false);
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .choose_selection(
                Selection {
                    anchor: 0,
                    cursor: 8,
                },
                1,
            );
        h.frame(vec![]);
        h.click("Tools");
        h.click("CRC / Checksum");
        h.click("Fixed selection");
        h.click("CRC-16/MODBUS");
        h.click("Calculate");
        wait_for_source_data(&mut h, |h| h.tab().calculator.result.is_some());
        assert_eq!(h.tab().calculator.text().as_deref(), Some("0x4B37"));
        let before = h.tab().checksum_range();
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open(), "calculator owns F1");
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(h.app.show_checksum);
        assert_eq!(h.tab().checksum_range(), before);
        assert_eq!(h.tab().calculator.text().as_deref(), Some("0x4B37"));
        h.click("Copy result");
        wait_for_source_data(&mut h, |h| !h.app.ws.field_clipboard_busy());
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("0x4B37"));
        assert_eq!(
            std::fs::read(h.temp.0.join("crc-source.bin")).unwrap(),
            b"123456789"
        );
    }
    #[test]
    fn help_error_collected_while_open_and_original_owner_changed() {
        let (mut h, _, _) = comparison_gesture_pair(3);
        h.click("B");
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("35 4".into())]);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.app.ws.record_failure("synthetic late failure".into());
        let out = h.frame(vec![]);
        assert!(find_text(&out, "synthetic late failure").is_some());
        assert!(h.app.ws.failure.is_some());
        let a = h.app.ws.tabs[0].id;
        h.app.ws.switch(a);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert_eq!(h.app.ws.active, Some(a));
        assert!(h.app.ws.failure.is_some());
        assert!(!h.app.ws.comparison_active());
        assert!(!h.app.help.front_open());
    }
    #[test]
    fn help_manual_f1_ignores_prior_checksum_tool() {
        let mut h = EditUi::new();
        h.open("crc.bin", b"123456789", false);
        h.click("Tools");
        h.click("CRC / Checksum");
        h.frame(vec![]);
        assert!(h.app.show_checksum);
        h.click("Help");
        h.click("User manual (F1)");
        assert!(h.app.help.active && !h.app.help.front_open());
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![egui::Event::Text("crc".into())]);
        assert!(h.ctx.memory(|m| m.has_focus(Id::unique("manual-query"))));
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(
            h.app.help.active && !h.app.help.front_open(),
            "F1 in manual must stay at its position, not open hidden checksum context"
        );
    }

    #[test]
    fn help_open_finishes_behind_about_without_mixed_active_page() {
        let mut h = EditUi::new();
        h.open("original.bin", &[1, 2], false);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.active && h.app.ws.active.is_none());
        let p = h.temp.0.join("incoming.bin");
        std::fs::write(&p, [3, 4]).unwrap();
        h.app
            .ws
            .launch_open(OpenRequest::new(p, OpenOptions::default()), &h.ctx);
        h.app.open_about(&h.ctx);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while h.app.ws.opening() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < deadline);
        }
        assert!(h.app.help.front_open());
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(!h.app.help.front_open());
        assert!(!h.app.help.active && h.app.help.open);
        assert_eq!(h.tab().name().get(Lang::En), "incoming.bin");
        assert_eq!(h.tab().cell(0), Cell::Data(3));
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert!(h.app.help.active && h.app.ws.active.is_none());
    }

    #[test]
    fn help_manual_close_after_prior_source_closed_and_dirty_cancel() {
        let mut h = EditUi::new();
        let a = h.open("dirty.bin", &[0, 1], false);
        h.click("00");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        assert!(h.tab().modified());
        let b = h.open("clean.bin", &[2, 3], false);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.active && h.app.ws.active.is_none());
        h.app.execute(Command::Close(Close::Page(b)), &h.ctx);
        h.frame(vec![]);
        assert!(h.app.help.open && h.app.help.active);
        assert!(h.app.ws.tabs.iter().all(|t| t.id != b));
        h.app.execute(Command::Close(Close::All), &h.ctx);
        h.frame(vec![]);
        h.click("Cancel");
        assert!(h.app.help.active && h.app.help.open);
        assert!(h.app.ws.tabs.iter().any(|t| t.id == a && t.modified()));
        h.key(Key::W, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(a));
        assert!(!h.app.help.open);
        assert_eq!(h.tab().cell(0), Cell::Data(0xab));
        assert_eq!(std::fs::read(h.temp.0.join("dirty.bin")).unwrap(), [0, 1]);
    }

    #[test]
    fn help_ordinary_search_caret_and_foreground_write_guard() {
        let mut h = EditUi::new();
        let a = h.open("search.bin", &[0x12, 0x34, 0x56], false);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("12 3".into())]);
        assert_eq!(h.tab().search.text, "12 3");
        h.key(Key::Home, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.click("Read full chapter");
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("FF".into())]);
        h.key(Key::S, EditUi::ctrl(), None);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("A".into())]);
        assert_eq!(h.tab().search.text, "1A2 3");
        h.key(Key::Home, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.key(Key::ArrowLeft, Modifiers::SHIFT, None);
        let id = h.app.search_id();
        let old = egui::TextEdit::load_state(&h.ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        assert_ne!(old.primary.index, old.secondary.index);
        h.key(Key::F1, Modifiers::NONE, None);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        let resumed = egui::TextEdit::load_state(&h.ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        assert_eq!(resumed, old);
        h.frame(vec![egui::Event::Text("B".into())]);
        assert_eq!(h.tab().search.text, "1B2 3");
        assert_eq!(h.app.ws.active, Some(a));
        assert!(!h.tab().modified());
        assert_eq!(
            std::fs::read(h.temp.0.join("search.bin")).unwrap(),
            [0x12, 0x34, 0x56]
        );
    }

    #[test]
    fn help_readonly_inspector_context() {
        let mut h = EditUi::new();
        h.open("read-only.bin", &[0x12, 0x34, 0x56, 0x78], true);
        h.click("View");
        h.click("Data inspector");
        h.click("Big Endian");
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(
            h.app.help.front_open(),
            "read-only inspector should be contextual"
        );
        assert!(find_text(&h.frame(vec![]), "Data inspector and C arrays").is_some());
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        h.click("12");
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(
            h.app.help.active && !h.app.help.front_open(),
            "grid selection supersedes auxiliary owner"
        );
    }
    #[test]
    fn help_difference_list_context_and_return() {
        let (mut h, _, _) = comparison_gesture_pair(3);
        if !h.app.ws.comparison().unwrap().list_open {
            h.click("Difference list");
        }
        h.frame(vec![]);
        h.click("1   0x0 – 0x0   1 B");
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(
            h.app.help.front_open(),
            "difference list interaction should retain contextual comparison owner"
        );
        assert!(h.app.ws.comparison_active());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.ws.comparison_active());
    }
    #[test]
    fn help_replacement_caret_and_return() {
        let mut h = EditUi::new();
        h.open("replace.bin", &[0x12, 0x34], false);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("12".into())]);
        h.key(Key::H, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("A0".into())]);
        assert!(h.app.owns_replacement(&h.ctx));
        h.key(Key::Home, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.key(Key::F1, Modifiers::NONE, None);
        assert!(h.app.help.front_open());
        h.click("Read full chapter");
        h.frame(vec![]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(
            h.app.owns_replacement(&h.ctx),
            "replacement actual focus wasn't restored"
        );
        h.frame(vec![egui::Event::Text("B".into())]);
        assert_eq!(h.app.search.replacement, "AB0");
        assert!(!h.tab().modified());
    }
    #[test]
    fn help_settings_draft_survives_context() {
        let mut h = EditUi::new();
        h.open("settings.bin", &[1, 2], false);
        h.key(Key::Comma, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.click("File defaults");
        let prior = h.app.preferences.draft.clone();
        assert!(prior.is_some());
        assert_eq!(h.app.layout.state.settings_category, 3);
        h.key(Key::F1, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(h.app.help.front_open());
        assert!(find_text(&h.frame(vec![]), "File defaults").is_some());
        h.click("Read full chapter");
        h.frame(vec![]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(!h.app.help.front_open());
        assert_eq!(h.app.layout.state.settings_category, 3);
        assert_eq!(h.app.preferences.draft, prior);
        assert!(!h.tab().modified());
    }
    fn help_visible_text(out: &egui::FullOutput, fragment: &str, highlight: bool) -> bool {
        fn matches(shape: &egui::Shape, clip: egui::Rect, fragment: &str, highlight: bool) -> bool {
            match shape {
                egui::Shape::Text(t) => {
                    clip.intersects(t.galley.rect.translate(t.pos.to_vec2()))
                        && t.galley
                            .text()
                            .to_ascii_lowercase()
                            .contains(&fragment.to_ascii_lowercase())
                        && (!highlight
                            || t.galley.job.sections.iter().any(|s| {
                                matches!(s.format.background, c if c == egui::Color32::from_rgb(255, 194, 65) || c == egui::Color32::from_rgb(126, 78, 4))
                            }))
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().any(|s| matches(s, clip, fragment, highlight))
                }
                _ => false,
            }
        }
        out.shapes
            .iter()
            .any(|s| matches(&s.shape, s.clip_rect, fragment, highlight))
    }
    #[test]
    fn help_unsaved_close_summary_and_expand_return_to_confirmation() {
        let mut h = EditUi::new();
        let a = h.open("unsaved-context.bin", &[0x12, 0x34], false);
        h.click("12");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        assert!(h.tab().modified());
        h.key(Key::W, EditUi::ctrl(), None);
        assert!(h.app.ws.discard_prompt.is_some());
        h.key(Key::F1, Modifiers::NONE, None);
        let out = h.frame(vec![]);
        assert!(h.app.help.front_open() && h.app.ws.discard_prompt.is_some());
        assert!(help_visible_text(&out, "Save, discard or cancel", false));
        h.click("Read full chapter");
        let mut visible = false;
        for _ in 0..8 {
            visible |= help_visible_text(&h.frame(vec![]), "Save, discard or cancel", false);
        }
        assert!(visible, "expanded operation anchor is visible");
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(!h.app.help.front_open() && h.app.ws.discard_prompt.is_some());
        h.click("Cancel");
        assert_eq!(h.app.ws.active, Some(a));
        assert_eq!(h.tab().cell(0), Cell::Data(0xAB));
        assert_eq!(
            std::fs::read(h.temp.0.join("unsaved-context.bin")).unwrap(),
            [0x12, 0x34]
        );
    }
    #[test]
    fn help_sequence_half_byte_context_preserves_draft_caret_and_no_commit() {
        let mut h = EditUi::new();
        let a = h.open("sequence-context.bin", &[0x12, 0x34], false);
        let before = h.tab().content_version();
        h.key(Key::Enter, Modifiers::NONE, None);
        h.frame(vec![]);
        h.frame(vec![egui::Event::Text("A".into())]);
        assert_eq!(
            h.app.pattern_dialog.as_ref().unwrap().pattern_for_test(),
            "A"
        );
        h.key(Key::Home, Modifiers::NONE, None);
        let id = Id::unique("sequence-pattern-input");
        let cursor = egui::TextEdit::load_state(&h.ctx, id)
            .unwrap()
            .cursor
            .char_range()
            .unwrap();
        h.key(Key::F1, Modifiers::NONE, None);
        let out = h.frame(vec![]);
        assert!(h.app.help.front_open());
        assert!(help_visible_text(&out, "complete HEX Bytes", false));
        assert!(help_visible_text(&out, "preview", false));
        h.click("Read full chapter");
        let mut visible = false;
        for _ in 0..8 {
            visible |= help_visible_text(&h.frame(vec![]), "complete HEX Bytes", false);
        }
        assert!(visible);
        h.frame(vec![egui::Event::Text("F".into())]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.frame(vec![]);
        assert!(!h.app.help.front_open());
        assert_eq!(
            h.app.pattern_dialog.as_ref().unwrap().pattern_for_test(),
            "A"
        );
        assert!(h.ctx.memory(|m| m.has_focus(id)));
        assert_eq!(
            egui::TextEdit::load_state(&h.ctx, id)
                .unwrap()
                .cursor
                .char_range()
                .unwrap(),
            cursor
        );
        h.frame(vec![egui::Event::Text("B".into())]);
        assert_eq!(
            h.app.pattern_dialog.as_ref().unwrap().pattern_for_test(),
            "BA"
        );
        h.key(Key::Escape, Modifiers::NONE, None);
        assert_eq!(h.app.ws.active, Some(a));
        assert_eq!(h.tab().content_version(), before);
        assert!(!h.tab().modified());
        assert_eq!(
            std::fs::read(h.temp.0.join("sequence-context.bin")).unwrap(),
            [0x12, 0x34]
        );
    }
    #[test]
    fn help_manual_narrow_search_shows_highlight_and_same_chapter_preserves_position() {
        for width in [620., 1100.] {
            let mut h = EditUi::new();
            h.screen = egui::vec2(width, 640.);
            h.frame(vec![]);
            h.key(Key::F1, Modifiers::NONE, None);
            h.frame(vec![]);
            if width < 680. {
                h.click("Contents");
                assert!(h.app.help.reading_for_test().3);
            }
            h.key(Key::F, EditUi::ctrl(), None);
            h.frame(vec![egui::Event::Text("CRC-16/MODBUS".into())]);
            let mut highlighted = false;
            for _ in 0..15 {
                highlighted |= help_visible_text(&h.frame(vec![]), "CRC-16/MODBUS", true);
            }
            assert!(
                highlighted,
                "search should display selected highlight at width {width}"
            );
            assert!(!h.app.help.reading_for_test().3);
            if width < 680. {
                h.click("Contents");
                assert!(h.app.help.reading_for_test().3);
            }
            h.key(Key::F3, Modifiers::NONE, None);
            let mut next = false;
            for _ in 0..15 {
                next |= help_visible_text(&h.frame(vec![]), "CRC-16/MODBUS", true);
            }
            assert!(next);
            h.key(Key::F3, Modifiers::SHIFT, None);
            let mut previous = false;
            for _ in 0..15 {
                previous |= help_visible_text(&h.frame(vec![]), "CRC-16/MODBUS", true);
            }
            assert!(previous);
            h.key(Key::Escape, Modifiers::NONE, None);
            for _ in 0..8 {
                h.frame(vec![]);
            }
            let before = h.app.help.reading_for_test();
            assert_eq!(before.0, "checksum");
            assert!(before.1 > 0);
            for _ in 0..2 {
                if width < 680. {
                    h.click("Contents");
                }
                h.click("Whole-file and selection checksums");
                for _ in 0..8 {
                    h.frame(vec![]);
                }
                assert_eq!(
                    h.app.help.reading_for_test(),
                    before,
                    "same chapter must retain reading location/history"
                );
            }
            h.click("Home");
            for _ in 0..12 {
                h.frame(vec![]);
            }
            assert_eq!(h.app.help.reading_for_test().0, "quick-start");
        }
    }
    #[test]
    fn actual_comparison_side_copy_and_search_priority() {
        let mut h = EditUi::new();
        let a = h.open("left.bin", &[0x10, 0x20, 0x30, 0x40, 0x50, 0x60], false);
        let b = h.open("right.bin", &[0x10, 0xAA, 0xBB, 0x40, 0xFF, 0x60], false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &h.ctx,
            )
            .unwrap();
        h.app.focus_grid = true;
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        h.frame(vec![]);
        h.click("B");
        h.key(Key::F7, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.side, 1);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        h.key(Key::ArrowRight, Modifiers::SHIFT, None);
        h.app.ws.test_clipboard(Some("CD"), false);
        h.key(Key::C, EditUi::ctrl(), None);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("AA BB"));
        h.key(Key::F, EditUi::ctrl(), None);
        assert!(h.app.comparison_ui.search_open);
        let mut found = false;
        for _ in 0..6 {
            let out = h.frame(vec![]);
            found |= find_text(&out, "List all").is_some();
        }
        assert!(found, "comparison search field rendered");
        h.app.ws.comparison.as_mut().unwrap().searches[1].text = "BB".into();
        h.key(Key::F3, Modifiers::NONE, None);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(2));
        let event = |key, shift| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: if shift {
                Modifiers::SHIFT
            } else {
                Modifiers::NONE
            },
        };
        h.frame(vec![event(Key::F3, false), event(Key::F7, false)]);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(4));
        h.frame(vec![
            event(Key::F7, true),
            event(Key::F7, false),
            event(Key::F3, true),
        ]);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(4));
    }

    #[test]
    fn actual_comparison_requires_explicit_pair_and_held_navigation() {
        let mut h = EditUi::new();
        h.key(Key::M, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.click("Start comparison");
        assert!(h.app.ws.comparison().is_none());
        h.click("Cancel");
        let a = h.open("one.bin", &[0, 0, 0, 0, 0, 0], false);
        h.key(Key::M, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.click("Start comparison");
        assert!(h.app.ws.comparison().is_none());
        h.click("Cancel");
        let b = h.open("two.bin", &[1, 0, 2, 0, 3, 0], false);
        let c = h.open("three.bin", &[0], false);
        h.key(Key::M, EditUi::ctrl(), None);
        h.frame(vec![]);
        h.click("Start comparison");
        assert!(h.app.ws.comparison().is_none());
        h.click("Cancel");
        // A known pair from a retained page, then keyboard vs release of an
        // older previous-difference control in either event order.
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &h.ctx,
            )
            .unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::F7, Modifiers::NONE, None);
        h.key(Key::F7, Modifiers::NONE, None);
        for release_first in [false, true] {
            h.app.ws.compare_locate(1);
            let pos = find_text(&h.frame(vec![]), "Previous difference").unwrap();
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
            ]);
            let release = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Modifiers::NONE,
            };
            let key = egui::Event::Key {
                key: Key::F7,
                physical_key: Some(Key::F7),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            h.frame(if release_first {
                vec![release, key]
            } else {
                vec![key, release]
            });
            assert_eq!(
                h.app.ws.comparison().unwrap().view.cursor,
                Some(4),
                "release_first={release_first}"
            );
            h.frame(vec![egui::Event::Key {
                key: Key::F7,
                physical_key: Some(Key::F7),
                pressed: false,
                repeat: false,
                modifiers: Modifiers::NONE,
            }]);
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(4));
            h.click("Previous difference");
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(2));
        }
        h.key(Key::Escape, Modifiers::NONE, None);
        assert_eq!(h.app.ws.active, Some(c));
    }
    fn comparison_context_right(h: &mut EditUi, pos: Pos2) -> egui::FullOutput {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Secondary,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
        h.frame(vec![button(false)]);
        let mut out = h.frame(vec![]);
        for _ in 0..4 {
            if find_text(&out, "Copy HEX").is_some() {
                break;
            }
            out = h.frame(vec![]);
        }
        out
    }
    fn comparison_context_pair(screen: egui::Vec2, stacked: bool) -> EditUi {
        let mut h = EditUi::new();
        h.screen = screen;
        let a = h.open("context-left.bin", b"KL", false);
        let b = h.open("context-right.bin", b"MN", false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0x1003; 2],
                },
                &h.ctx,
            )
            .unwrap();
        comparison_gesture_idle(&mut h);
        h.app.ws.comparison.as_mut().unwrap().view.stacked = stacked;
        h.app.ws.comparison.as_mut().unwrap().list_open = false;
        h.app.focus_grid = true;
        h.frame(vec![]);
        h
    }
    #[test]
    fn comparison_context_spatial_target_in_both_layouts_and_representations() {
        for (screen, stacked) in [
            (egui::vec2(1060., 640.), false),
            (egui::vec2(680., 440.), true),
        ] {
            let mut h = comparison_context_pair(screen, stacked);
            for side in 0..2 {
                for ascii in [false, true] {
                    for col in [-1, 0, 1, 2] {
                        h.app.ws.comparison.as_mut().unwrap().view.set_side(side);
                        h.app
                            .ws
                            .comparison
                            .as_mut()
                            .unwrap()
                            .view
                            .choose(0x1003, false);
                        h.app.focus_grid = true;
                        let out = h.frame(vec![]);
                        let labels = if ascii {
                            [["K", "L"], ["M", "N"]]
                        } else {
                            [["4B", "4C"], ["4D", "4E"]]
                        };
                        let p = find_text(&out, labels[side][0]).unwrap();
                        let n = find_text(&out, labels[side][1]).unwrap();
                        assert!((p.y - n.y).abs() < 1. && n.x > p.x);
                        let pos = Pos2::new(p.x + (n.x - p.x) * col as f32, p.y);
                        h.app.ws.test_clipboard(Some("CD"), false);
                        let start = (
                            h.app.ws.clipboard_dispatches_for_test(),
                            h.app.ws.clipboard_writes_for_test(),
                        );
                        let out = comparison_context_right(&mut h, pos);
                        assert!(
                            egui::Popup::is_any_open(&h.ctx),
                            "stacked={stacked} side={side} ascii={ascii} col={col}"
                        );
                        assert_eq!(h.app.ws.comparison().unwrap().view.side, side);
                        let outside = ![0, 1].contains(&col);
                        if outside {
                            let label = format!("0x{:X} · Outside", 0x1003i32 + col);
                            assert!(find_text(&out, &label).is_some(), "missing {label}");
                        }
                        h.click("Copy HEX");
                        comparison_gesture_idle(&mut h);
                        let n = u64::from(!outside);
                        assert_eq!(h.app.ws.clipboard_dispatches_for_test(), start.0 + n);
                        assert_eq!(h.app.ws.clipboard_writes_for_test(), start.1 + n);
                        assert_eq!(
                            h.app.ws.clipboard_text().as_deref(),
                            Some(if outside {
                                "CD"
                            } else {
                                [["4B", "4C"], ["4D", "4E"]][side][col as usize]
                            })
                        );
                        if egui::Popup::is_any_open(&h.ctx) {
                            h.key(Key::Escape, Modifiers::NONE, None);
                        }
                        assert!(h.app.ws.comparison_active());
                        eprintln!(
                            "context spatial stacked={stacked} side={side} ascii={ascii} col={col} dispatch={n} writes={n}"
                        );
                    }
                }
            }
            assert_eq!(
                std::fs::read(h.temp.0.join("context-left.bin")).unwrap(),
                b"KL"
            );
            assert_eq!(
                std::fs::read(h.temp.0.join("context-right.bin")).unwrap(),
                b"MN"
            );
        }
    }
    #[test]
    fn comparison_context_keyboard_uses_focused_side_without_pointer_and_restores() {
        for side in 0..2 {
            for (key, mods) in [(Key::F10, Modifiers::SHIFT), (Key::Menu, Modifiers::NONE)] {
                for pointer in [0, 1, 2] {
                    let mut h = comparison_context_pair(egui::vec2(1060., 640.), false);
                    h.app.ws.comparison.as_mut().unwrap().view.set_side(side);
                    h.app.focus_grid = true;
                    let out = h.frame(vec![]);
                    if pointer != 0 {
                        let other = find_text(&out, ["4D", "4B"][side]).unwrap();
                        h.frame(vec![egui::Event::PointerMoved(other)]);
                        if pointer == 2 {
                            h.frame(vec![egui::Event::PointerGone]);
                        }
                    }
                    h.app.ws.test_clipboard(Some("CD"), false);
                    let start = (
                        h.app.ws.clipboard_dispatches_for_test(),
                        h.app.ws.clipboard_writes_for_test(),
                    );
                    h.key(key, mods, None);
                    let mut shown = false;
                    for _ in 0..8 {
                        shown |= find_text(&h.frame(vec![]), "Copy HEX").is_some();
                    }
                    assert!(
                        shown && egui::Popup::is_any_open(&h.ctx),
                        "side={side} key={key:?} pointer={pointer}"
                    );
                    assert_eq!(h.app.ws.comparison().unwrap().view.side, side);
                    // First enabled menu item is Find; four Down moves reach Copy.
                    for _ in 0..4 {
                        h.key(Key::ArrowDown, Modifiers::NONE, None);
                        h.frame(vec![]);
                    }
                    h.key(Key::Enter, Modifiers::NONE, None);
                    comparison_gesture_idle(&mut h);
                    assert_eq!(h.app.ws.clipboard_dispatches_for_test(), start.0 + 1);
                    assert_eq!(h.app.ws.clipboard_writes_for_test(), start.1 + 1);
                    assert_eq!(
                        h.app.ws.clipboard_text().as_deref(),
                        Some(["4B", "4D"][side])
                    );
                    assert!(!egui::Popup::is_any_open(&h.ctx));
                    h.app.focus_grid = true;
                    h.frame(vec![]);
                    h.key(key, mods, None);
                    h.frame(vec![]);
                    h.key(Key::Escape, Modifiers::NONE, None);
                    h.frame(vec![]);
                    assert!(!egui::Popup::is_any_open(&h.ctx));
                    assert!(h.app.ws.comparison_active());
                    assert!(
                        h.ctx
                            .memory(|m| m.has_focus(crate::compare_grid::grid_id(side)))
                    );
                    h.key(Key::F7, Modifiers::NONE, None);
                    comparison_gesture_idle(&mut h);
                    assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(0));
                    h.key(Key::Escape, Modifiers::NONE, None);
                    h.frame(vec![]);
                    assert!(!h.app.ws.comparison_active());
                    eprintln!(
                        "context keyboard side={side} key={key:?} pointer={pointer} one write, Esc/F7/return"
                    );
                }
            }
        }
    }
    #[test]
    fn comparison_context_revoked_popup_cannot_dispatch_after_scope_change() {
        for change in 0..3 {
            let mut h = comparison_context_pair(egui::vec2(1060., 640.), false);
            h.app.ws.test_clipboard(Some("CD"), false);
            let start = (
                h.app.ws.clipboard_dispatches_for_test(),
                h.app.ws.clipboard_writes_for_test(),
            );
            h.key(Key::Menu, Modifiers::NONE, None);
            h.frame(vec![]);
            let p = find_text(&h.frame(vec![]), "Copy HEX").unwrap();
            h.frame(vec![
                egui::Event::PointerMoved(p),
                comparison_gesture_button(p, true),
            ]);
            // Controlled intervening authority transitions while press is
            // held; actual button release then must not inherit the new target.
            match change {
                0 => {
                    h.app.ws.comparison.as_mut().unwrap().view.set_side(1);
                    h.frame(vec![]);
                }
                1 => {
                    h.app
                        .ws
                        .comparison
                        .as_mut()
                        .unwrap()
                        .view
                        .choose(0x1004, false);
                    h.frame(vec![]);
                }
                _ => {
                    h.frame_with_focus(vec![], false);
                }
            }
            h.frame(vec![comparison_gesture_button(p, false)]);
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.clipboard_dispatches_for_test(), start.0);
            assert_eq!(h.app.ws.clipboard_writes_for_test(), start.1);
            assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("CD"));
            assert!(!egui::Popup::is_any_open(&h.ctx));
            h.app.focus_grid = true;
            h.frame(vec![]);
            h.key(Key::F10, Modifiers::SHIFT, None);
            h.frame(vec![]);
            h.click("Copy HEX");
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.clipboard_dispatches_for_test(), start.0 + 1);
            assert_eq!(h.app.ws.clipboard_writes_for_test(), start.1 + 1);
        }
    }

    #[test]
    fn comparison_owner_secondary_release_never_reconstructs_retired_target() {
        for mode in 0..4 {
            let (mut h, _, _) = comparison_gesture_pair(3);
            h.app.focus_grid = true;
            h.frame(vec![]);
            h.key(Key::F7, Modifiers::NONE, None);
            assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(0));
            let out = h.frame(vec![]);
            let p = find_texts(&out, "FF")
                .into_iter()
                .filter(|p| p.x < 470.)
                .min_by(|a, b| a.x.total_cmp(&b.x))
                .unwrap();
            let button = |pressed| egui::Event::PointerButton {
                pos: p,
                pressed,
                button: egui::PointerButton::Secondary,
                modifiers: Modifiers::NONE,
            };
            h.app.ws.test_clipboard(Some("CD"), false);
            let counts = (
                h.app.ws.clipboard_dispatches_for_test(),
                h.app.ws.clipboard_writes_for_test(),
            );
            h.frame(vec![egui::Event::PointerMoved(p), button(true)]);
            assert!(!egui::Popup::is_any_open(&h.ctx));
            match mode {
                0 => h.key(Key::F7, Modifiers::NONE, None),
                1 => h.key(Key::F7, Modifiers::SHIFT, None), // first rank boundary
                2 => {
                    h.frame(vec![
                        comparison_gesture_key(Key::F7, Modifiers::NONE, true),
                        comparison_gesture_key(Key::F7, Modifiers::SHIFT, true),
                    ]);
                }
                _ => {
                    h.app.ws.comparison.as_mut().unwrap().searches[0].text = "FF".into();
                    h.key(Key::F3, Modifiers::NONE, None);
                    comparison_gesture_idle(&mut h);
                }
            }
            let state = |h: &EditUi| {
                let c = h.app.ws.comparison().unwrap();
                (
                    c.view.cursor,
                    c.view.side,
                    c.view.selection,
                    c.last_rank(),
                    c.searches[0].hit,
                )
            };
            let after = state(&h);
            h.frame(vec![button(false)]);
            h.frame(vec![]);
            assert!(!egui::Popup::is_any_open(&h.ctx), "mode {mode}");
            assert_eq!(state(&h), after, "mode {mode}");
            assert_eq!(
                (
                    h.app.ws.clipboard_dispatches_for_test(),
                    h.app.ws.clipboard_writes_for_test()
                ),
                counts
            );
            let out = comparison_context_right(&mut h, p);
            assert!(find_text(&out, "Copy HEX").is_some());
            h.click("Copy HEX");
            comparison_gesture_idle(&mut h);
            assert_eq!(
                (
                    h.app.ws.clipboard_dispatches_for_test(),
                    h.app.ws.clipboard_writes_for_test()
                ),
                (counts.0 + 1, counts.1 + 1)
            );
            assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("FF"));
        }
    }
    #[test]
    fn comparison_owner_primary_header_and_scroll_release_require_original_authority() {
        for target in 0..3 {
            let (mut h, _, _) = comparison_gesture_pair(401);
            h.app.focus_grid = true;
            h.frame(vec![]);
            h.key(Key::F7, Modifiers::NONE, None);
            let out = h.frame(vec![]);
            let c = h.app.ws.comparison().unwrap();
            let p = match target {
                0 => find_texts(&out, "FF")
                    .into_iter()
                    .filter(|p| p.x < 470.)
                    .min_by(|a, b| a.x.total_cmp(&b.x))
                    .unwrap(),
                1 => find_text(&out, &format!("B  {}", c.view.labels[1])).unwrap(),
                _ => {
                    let r = h
                        .ctx
                        .read_response(crate::compare_grid::grid_id(0).with("scroll"))
                        .unwrap()
                        .rect;
                    Pos2::new(r.center().x, r.bottom() - 3.)
                }
            };
            h.frame(vec![
                egui::Event::PointerMoved(p),
                comparison_gesture_button(p, true),
            ]);
            h.key(Key::F7, Modifiers::NONE, None);
            let state = |h: &EditUi| {
                let c = h.app.ws.comparison().unwrap();
                (
                    c.view.cursor,
                    c.view.side,
                    c.view.selection,
                    c.view.top,
                    c.last_rank(),
                )
            };
            let after = state(&h);
            h.frame(vec![comparison_gesture_button(p, false)]);
            h.frame(vec![]);
            assert_eq!(state(&h), after, "target {target}");
            // New click is valid and uses original geometry/ownership.
            h.frame(vec![
                egui::Event::PointerMoved(p),
                comparison_gesture_button(p, true),
            ]);
            h.frame(vec![comparison_gesture_button(p, false)]);
            h.frame(vec![]);
            let recovered = state(&h);
            match target {
                0 => assert_eq!(recovered.0, Some(0)),
                1 => assert_eq!(recovered.1, 1),
                _ => assert!(recovered.3 > after.3),
            }
        }
    }
    #[test]
    fn comparison_owner_same_frame_text_click_beats_grid_keys_and_preserves_navigation() {
        for (key, mods) in [
            (Key::Menu, Modifiers::NONE),
            (Key::F10, Modifiers::SHIFT),
            (Key::A, EditUi::ctrl()),
            (Key::F7, Modifiers::NONE),
        ] {
            for key_first in [false, true] {
                let (mut h, _, _) = comparison_gesture_pair(3);
                h.key(Key::F7, Modifiers::NONE, None);
                h.key(Key::F, EditUi::ctrl(), None);
                h.frame(vec![]);
                let c = h.app.ws.comparison().unwrap();
                let field =
                    egui::Id::unique(("compare-pattern", c.page_id, c.view.side, c.revision()));
                h.app.focus_grid = true;
                let out = h.frame(vec![]);
                assert!(
                    h.ctx
                        .memory(|m| m.has_focus(crate::compare_grid::grid_id(0)))
                );
                let p = find_text(&out, "AA 55").unwrap();
                let counts = (
                    h.app.ws.clipboard_dispatches_for_test(),
                    h.app.ws.clipboard_writes_for_test(),
                );
                let down = comparison_gesture_button(p, true);
                let key_down = comparison_gesture_key(key, mods, true);
                let mut events = vec![egui::Event::PointerMoved(p)];
                events.extend(if key_first {
                    [key_down, down]
                } else {
                    [down, key_down]
                });
                events.push(egui::Event::Text("AB".into()));
                h.frame(events);
                h.frame(vec![
                    comparison_gesture_button(p, false),
                    comparison_gesture_key(key, mods, false),
                ]);
                h.frame(vec![]);
                assert!(h.ctx.memory(|m| m.has_focus(field)), "{key:?}/{key_first}");
                assert!(!egui::Popup::is_any_open(&h.ctx));
                let c = h.app.ws.comparison().unwrap();
                assert_eq!(c.searches[0].text, "AB");
                assert_eq!(c.last_rank(), Some(u64::from(key == Key::F7)));
                assert_eq!(
                    (
                        h.app.ws.clipboard_dispatches_for_test(),
                        h.app.ws.clipboard_writes_for_test()
                    ),
                    counts
                );
                assert_eq!(c.view.cursor, Some(if key == Key::F7 { 2 } else { 0 }));
            }
        }
    }
    #[test]
    fn comparison_owner_new_text_focus_preserves_native_paste_not_grid_clipboard() {
        for paste_first in [false, true] {
            let (mut h, _, _) = comparison_gesture_pair(3);
            h.key(Key::F, EditUi::ctrl(), None);
            h.frame(vec![]);
            let c = h.app.ws.comparison().unwrap();
            let field = egui::Id::unique(("compare-pattern", c.page_id, c.view.side, c.revision()));
            h.app.focus_grid = true;
            let out = h.frame(vec![]);
            let p = find_text(&out, "AA 55").unwrap();
            let counts = (
                h.app.ws.clipboard_dispatches_for_test(),
                h.app.ws.clipboard_writes_for_test(),
            );
            let mut events = vec![egui::Event::PointerMoved(p)];
            let paste = egui::Event::Paste("EE".into());
            let down = comparison_gesture_button(p, true);
            events.extend(if paste_first {
                [paste, down]
            } else {
                [down, paste]
            });
            h.frame(events);
            h.frame(vec![comparison_gesture_button(p, false)]);
            for _ in 0..5 {
                h.frame(vec![]);
            }
            comparison_gesture_idle(&mut h);
            assert!(h.ctx.memory(|m| m.has_focus(field)));
            assert_eq!(
                h.app.ws.comparison().unwrap().searches[0].text,
                "EE",
                "paste_first={paste_first}"
            );
            assert_eq!(
                (
                    h.app.ws.clipboard_dispatches_for_test(),
                    h.app.ws.clipboard_writes_for_test()
                ),
                counts
            );
            assert!(!egui::Popup::is_any_open(&h.ctx));
        }
    }

    fn comparison_gesture_pair(n: usize) -> (EditUi, DocumentId, DocumentId) {
        let mut h = EditUi::new();
        let a = h.open("gesture-a.bin", &vec![0; n * 2], false);
        let alternating = (0..n * 2)
            .map(|i| if i % 2 == 0 { 255 } else { 0 })
            .collect::<Vec<_>>();
        let b = h.open("gesture-b.bin", &alternating, false);
        h.key(Key::M, EditUi::ctrl(), None);
        h.click("Start comparison");
        comparison_gesture_idle(&mut h);
        assert!(h.app.ws.compare_valid());
        assert_eq!(h.app.ws.comparison().unwrap().pair.ids, [b, a]);
        (h, a, b)
    }

    fn comparison_gesture_idle(h: &mut EditUi) {
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < deadline);
        }
        h.frame(vec![]);
    }

    fn comparison_gesture_button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn comparison_gesture_press(h: &mut EditUi, label: &str) -> Pos2 {
        let pos = find_text(&h.frame(vec![]), label)
            .unwrap_or_else(|| panic!("comparison action missing: {label}"));
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            comparison_gesture_button(pos, true),
        ]);
        pos
    }

    fn comparison_gesture_key(key: Key, modifiers: Modifiers, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn comparison_gesture_completed_difference_rank_is_semantic_target_in_both_directions() {
        for back in [false, true] {
            let (mut h, _, _) = comparison_gesture_pair(401);
            if back {
                h.click("Next page");
                comparison_gesture_idle(&mut h);
            }
            h.app.ws.compare_locate(if back { 200 } else { 199 });
            h.app.focus_grid = true;
            h.frame(vec![]);
            for _ in 0..2 {
                h.key(
                    if back {
                        Key::ArrowLeft
                    } else {
                        Key::ArrowRight
                    },
                    Modifiers::NONE,
                    None,
                );
            }
            let expected = if back { (199, 398) } else { (200, 400) };
            let command = Command::CompareDifference(back);
            let button = if back {
                "Previous difference"
            } else {
                "Next difference"
            };
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(expected.1));
            let pos = find_text(&h.frame(vec![]), button).unwrap();
            let ctx = h.ctx.clone();
            // Normal navigation, collection held until real pointer-down;
            // the old rank is still valid when the gesture begins.
            h.app.execute(command, &ctx);
            let pending_origin = h.app.compare_command_semantic(command);
            assert!(pending_origin.is_some());
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                comparison_gesture_button(pos, true),
            ]);
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(expected.0));
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(expected.1));
            assert_ne!(
                h.app.compare_command_semantic(command),
                pending_origin,
                "completed rank is a different semantic origin at the same cursor"
            );
            h.frame(vec![comparison_gesture_button(pos, false)]);
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(expected.0));
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(expected.1));
            h.click(button);
            comparison_gesture_idle(&mut h);
            let next = if back { (198, 396) } else { (201, 402) };
            assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(next.0));
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(next.1));
        }
    }

    #[test]
    fn comparison_gesture_edit_query_then_immediate_fresh_click() {
        let (mut h, _, _) = comparison_gesture_pair(3);
        h.key(Key::F, EditUi::ctrl(), None);
        h.frame(vec![]);
        // Use the actual focused field, then press directly against the
        // newly rendered result without a spare layout/observation frame.
        let edited = h.frame(vec![egui::Event::Text("FF".into())]);
        assert_eq!(h.app.ws.comparison().unwrap().searches[0].text, "FF");
        let pos = find_text(&edited, "List all").unwrap();
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            comparison_gesture_button(pos, true),
        ]);
        h.frame(vec![comparison_gesture_button(pos, false)]);
        comparison_gesture_idle(&mut h);
        let c = h.app.ws.comparison().unwrap();
        assert_eq!(c.searches[0].list.as_ref().unwrap().total, 3);
    }

    #[test]
    fn comparison_gesture_completed_search_hit_is_semantic_target_in_both_directions() {
        for back in [false, true] {
            let (mut h, _, _) = comparison_gesture_pair(401);
            h.app.ws.compare_locate(u64::from(back));
            h.key(Key::F, EditUi::ctrl(), None);
            let search = &mut h.app.ws.comparison.as_mut().unwrap().searches[0];
            search.text = "FF".into();
            search.changed();
            let cursor = if back { 2 } else { 0 };
            let next = if back { 0 } else { 2 };
            let command = Command::Step(back);
            let button = if back { "Previous" } else { "Next" };
            let pos = find_text(&h.frame(vec![]), button).unwrap();
            let ctx = h.ctx.clone();
            assert!(h.app.ws.comparison().unwrap().searches[0].hit.is_none());
            h.app.execute(command, &ctx);
            let pending_origin = h.app.compare_command_semantic(command);
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                comparison_gesture_button(pos, true),
            ]);
            comparison_gesture_idle(&mut h);
            let c = h.app.ws.comparison().unwrap();
            assert_eq!(c.view.cursor, Some(cursor));
            assert_eq!(c.searches[0].hit.unwrap().start(), cursor);
            assert_ne!(h.app.compare_command_semantic(command), pending_origin);
            h.frame(vec![comparison_gesture_button(pos, false)]);
            comparison_gesture_idle(&mut h);
            let c = h.app.ws.comparison().unwrap();
            assert_eq!(c.view.cursor, Some(cursor));
            assert_eq!(c.searches[0].hit.unwrap().start(), cursor);
            h.click(button);
            comparison_gesture_idle(&mut h);
            let c = h.app.ws.comparison().unwrap();
            assert_eq!(c.view.cursor, Some(next));
            assert_eq!(c.searches[0].hit.unwrap().start(), next);
        }
    }

    #[test]
    fn comparison_gesture_completed_display_and_search_pages_keep_independent_origins() {
        let (mut h, _, _) = comparison_gesture_pair(401);
        let pos = find_text(&h.frame(vec![]), "Next page").unwrap();
        let ctx = h.ctx.clone();
        let original_cursor = h.app.ws.comparison().unwrap().view.cursor;
        h.app.ws.compare_flip(false, &ctx);
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            comparison_gesture_button(pos, true),
        ]);
        comparison_gesture_idle(&mut h);
        assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 200);
        h.frame(vec![comparison_gesture_button(pos, false)]);
        comparison_gesture_idle(&mut h);
        assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 200);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, original_cursor);
        h.click("Next page");
        comparison_gesture_idle(&mut h);
        assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 400);

        h.key(Key::F, EditUi::ctrl(), None);
        let search = &mut h.app.ws.comparison.as_mut().unwrap().searches[0];
        search.text = "FF".into();
        search.changed();
        h.click("List all");
        comparison_gesture_idle(&mut h);
        let pos = find_text(&h.frame(vec![]), "Last").unwrap();
        h.app
            .ws
            .compare_search_page(crate::workspace::PageAction::More, &ctx);
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            comparison_gesture_button(pos, true),
        ]);
        comparison_gesture_idle(&mut h);
        assert_eq!(
            h.app.ws.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .offset,
            128
        );
        h.frame(vec![comparison_gesture_button(pos, false)]);
        comparison_gesture_idle(&mut h);
        let c = h.app.ws.comparison().unwrap();
        assert_eq!(c.searches[0].list.as_ref().unwrap().offset, 128);
        assert_eq!(c.shown_page().unwrap().0, 400);
        assert_eq!(c.view.cursor, original_cursor);
        h.click("Last");
        comparison_gesture_idle(&mut h);
        assert_eq!(
            h.app.ws.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .offset,
            384
        );
    }

    #[test]
    fn comparison_gesture_transition_owns_frame_and_allows_fresh_click() {
        // Both original Re counterexamples, in both same-frame orders.
        for release_first in [false, true] {
            for (label, key) in [("Return to editing", Key::Tab), ("Choose files", Key::W)] {
                let (mut h, a, _b) = comparison_gesture_pair(3);
                let pos = comparison_gesture_press(&mut h, label);
                let release = comparison_gesture_button(pos, false);
                let key_down = comparison_gesture_key(key, EditUi::ctrl(), true);
                h.frame(if release_first {
                    vec![release, key_down]
                } else {
                    vec![key_down, release]
                });
                h.frame(vec![comparison_gesture_key(key, EditUi::ctrl(), false)]);
                assert!(
                    h.app.comparison_ui.pair.is_none(),
                    "{label}, release_first={release_first}"
                );
                assert_eq!(h.app.ws.tabs.len(), 2);
                if key == Key::Tab {
                    assert_eq!(h.app.ws.active, Some(a), "release_first={release_first}");
                    h.click("Compare A / B");
                    h.click("Return to editing");
                    assert_eq!(h.app.ws.active, Some(a));
                } else {
                    assert!(
                        h.app.ws.comparison().is_none(),
                        "release_first={release_first}"
                    );
                    h.key(Key::M, EditUi::ctrl(), None);
                    h.click("Start comparison");
                    comparison_gesture_idle(&mut h);
                    assert!(h.app.ws.comparison_active());
                    h.click("Choose files");
                    assert!(h.app.comparison_ui.pair.is_some());
                    h.click("Cancel");
                    h.key(Key::W, EditUi::ctrl(), None);
                    assert!(h.app.ws.comparison().is_none());
                }
            }
        }
    }

    #[test]
    fn comparison_gesture_page_and_search_controls_cannot_retarget_on_release() {
        // Re's cross-page scenario: the originating page (rank 200) has
        // already been replaced by the keyboard request when the pointer is
        // released. New pointer activation still works afterwards.
        for release_first in [None, Some(false), Some(true)] {
            let (mut h, _, _) = comparison_gesture_pair(401);
            h.app.ws.compare_locate(199);
            let pos = comparison_gesture_press(&mut h, "Next page");
            let release = comparison_gesture_button(pos, false);
            if let Some(release_first) = release_first {
                let down = comparison_gesture_key(Key::F7, Modifiers::NONE, true);
                h.frame(if release_first {
                    vec![release, down]
                } else {
                    vec![down, release]
                });
                h.frame(vec![comparison_gesture_key(
                    Key::F7,
                    Modifiers::NONE,
                    false,
                )]);
            } else {
                h.key(Key::F7, Modifiers::NONE, None);
                comparison_gesture_idle(&mut h);
                assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 200);
                h.frame(vec![release]);
            }
            comparison_gesture_idle(&mut h);
            let c = h.app.ws.comparison().unwrap();
            assert_eq!(c.view.cursor, Some(400), "release_first={release_first:?}");
            assert_eq!(
                c.shown_page().unwrap().0,
                200,
                "release_first={release_first:?}"
            );
            h.click("Next page");
            comparison_gesture_idle(&mut h);
            assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 400);
            assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(400));
        }

        // Search uses the same keyboard authority even though the page and
        // query are independent. A held Last/Next must not append an older
        // search operation after F7. Verify both release and fresh recovery.
        let (mut h, _, _) = comparison_gesture_pair(401);
        h.key(Key::F, EditUi::ctrl(), None);
        h.app.ws.comparison.as_mut().unwrap().searches[0].text = "FF".into();
        h.click("List all");
        comparison_gesture_idle(&mut h);
        assert_eq!(
            h.app.ws.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .offset,
            0
        );
        let pos = comparison_gesture_press(&mut h, "Last");
        h.key(Key::F7, Modifiers::NONE, None);
        h.frame(vec![comparison_gesture_button(pos, false)]);
        comparison_gesture_idle(&mut h);
        assert_eq!(
            h.app.ws.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .offset,
            0
        );
        h.click("Last");
        comparison_gesture_idle(&mut h);
        assert_eq!(
            h.app.ws.comparison().unwrap().searches[0]
                .list
                .as_ref()
                .unwrap()
                .offset,
            384
        );
        let pos = comparison_gesture_press(&mut h, "Next");
        h.key(Key::F7, Modifiers::NONE, None);
        h.frame(vec![comparison_gesture_button(pos, false)]);
        comparison_gesture_idle(&mut h);
        assert!(h.app.ws.comparison().unwrap().searches[0].hit.is_none());
        h.click("Next");
        comparison_gesture_idle(&mut h);
        assert!(h.app.ws.comparison().unwrap().searches[0].hit.is_some());
    }

    #[test]
    fn comparison_gesture_ordinary_entry_does_not_retarget_after_tab_command() {
        // The ordinary toolbar and menu both enter the comparison picker.
        // The keyboard command on the release frame is processed first by
        // the regular editor. Neither a close nor A→B→A can revive the old
        // press on the ordinary Compare button.
        let press = |h: &mut EditUi| {
            h.frame(vec![]);
            let pos = TOOLBAR_TARGETS
                .with(|targets| {
                    targets
                        .borrow()
                        .iter()
                        .find(|(name, r, clip)| name == "Compare" && clip.contains_rect(*r))
                        .map(|(_, r, _)| r.center())
                })
                .expect("ordinary Compare toolbar");
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                comparison_gesture_button(pos, true),
            ]);
            pos
        };
        for release_first in [false, true] {
            for key in [Key::Tab, Key::W] {
                let mut h = EditUi::new();
                let a = h.open("ordinary-a.bin", &[0], false);
                h.open("ordinary-b.bin", &[255], false);
                let pos = press(&mut h);
                let release = comparison_gesture_button(pos, false);
                let down = comparison_gesture_key(key, EditUi::ctrl(), true);
                h.frame(if release_first {
                    vec![release, down]
                } else {
                    vec![down, release]
                });
                h.frame(vec![comparison_gesture_key(key, EditUi::ctrl(), false)]);
                assert_eq!(h.app.ws.active, Some(a));
                assert!(h.app.comparison_ui.pair.is_none());
                let pos = press(&mut h);
                h.frame(vec![comparison_gesture_button(pos, false)]);
                assert!(h.app.comparison_ui.pair.is_some());
                h.click("Cancel");
            }
        }
        let mut h = EditUi::new();
        let a = h.open("roundtrip-a.bin", &[0], false);
        let b = h.open("roundtrip-b.bin", &[255], false);
        let held = press(&mut h);
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(a));
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(b));
        h.frame(vec![comparison_gesture_button(held, false)]);
        assert!(h.app.comparison_ui.pair.is_none());
        let pos = press(&mut h);
        h.frame(vec![comparison_gesture_button(pos, false)]);
        assert!(h.app.comparison_ui.pair.is_some());
    }

    #[test]
    fn comparison_gesture_menu_scope_keeps_global_menu_but_retires_target_item() {
        let mut h = EditUi::new();
        let a = h.open("menu-scope-a.bin", &[0], false);
        let b = h.open("menu-scope-b.bin", &[255], false);
        let open_menu = |h: &mut EditUi| {
            let pos = find_texts(&h.frame(vec![]), "Compare")
                .into_iter()
                .min_by(|a, b| a.y.total_cmp(&b.y))
                .expect("Compare menu title");
            h.frame(vec![
                egui::Event::PointerMoved(pos),
                comparison_gesture_button(pos, true),
            ]);
            h.frame(vec![comparison_gesture_button(pos, false)]);
        };
        open_menu(&mut h);
        let held = comparison_gesture_press(&mut h, "Choose comparison files (Ctrl+M)");
        // Model an external document switch while a menu owns the keyboard
        // (normal Ctrl+Tab is intentionally blocked by the popup).
        h.app.ws.switch(a);
        h.frame(vec![]);
        h.app.ws.switch(b);
        h.frame(vec![]);
        h.frame(vec![comparison_gesture_button(held, false)]);
        assert!(h.app.comparison_ui.pair.is_none());
        let out = h.frame(vec![]);
        if find_text(&out, "Choose comparison files (Ctrl+M)").is_none() {
            open_menu(&mut h);
        }
        h.click("Choose comparison files (Ctrl+M)");
        assert!(h.app.comparison_ui.pair.is_some());
    }

    #[test]
    fn comparison_pair_confirmation_reuses_exact_queued_owner_through_modal() {
        use crate::workspace::tests::hold_checked_open;
        let mut h = EditUi::new();
        let a = h.open("reuse-a.bin", &[0x11], false);
        let b = h.open("reuse-b.bin", &[0x22], false);
        let blocked = h.temp.0.join("reuse-incumbent.bin");
        std::fs::write(&blocked, [0x33]).unwrap();
        let release = hold_checked_open(&mut h.app.ws, &h.ctx, blocked, false);
        let incumbent = h.app.ws.incumbent().unwrap();
        h.key(Key::M, EditUi::ctrl(), None);
        h.click("Wait then compare");
        assert!(h.app.ws.comparison_active());
        let pair = h.app.ws.comparison().unwrap().pair;
        assert_eq!(pair.ids, [b, a]);
        let rev = h.app.ws.comparison().unwrap().revision();
        let queued = h.app.ws.queued.as_ref().unwrap().serial;
        h.key(Key::M, EditUi::ctrl(), None);
        let out = h.frame(vec![]);
        assert!(find_text(&out, "Use current comparison").is_some());
        assert!(find_text(&out, "Cancel current then compare").is_none());
        h.click("Use current comparison");
        assert!(h.app.comparison_ui.pair.is_none());
        assert_eq!(h.app.ws.incumbent(), Some(incumbent));
        assert_eq!(h.app.ws.queued.as_ref().map(|q| q.serial), Some(queued));
        assert_eq!(h.app.ws.comparison().unwrap().revision(), rev);
        h.key(Key::M, EditUi::ctrl(), None);
        h.click("Swap A / B");
        let out = h.frame(vec![]);
        assert!(find_text(&out, "Use current comparison").is_none());
        assert_eq!(h.app.ws.queued.as_ref().map(|q| q.serial), Some(queued));
        h.key(Key::Escape, Modifiers::NONE, None);
        release.send(()).unwrap();
        comparison_gesture_idle(&mut h);
        assert!(h.app.ws.compare_valid());
        assert_eq!(h.app.ws.comparison().unwrap().pair, pair);
        assert_eq!(h.app.ws.comparison().unwrap().result_total(), Some(1));
        eprintln!(
            "P2 UI actual incumbent={incumbent}, same reservation={queued}, revision={rev}; changed order leaves original reservation, result one difference"
        );
    }
    #[test]
    fn comparison_pair_confirmation_reuses_initial_worker_before_result() {
        let mut h = EditUi::new();
        let a = h.open("reuse-active-a.bin", &[0x11], false);
        let b = h.open("reuse-active-b.bin", &[0x22], false);
        let pair = crate::workspace::Pair {
            ids: [b, a],
            bases: [0, 0],
        };
        let started = h.app.ws.accept_pair(pair, &h.ctx).unwrap();
        let crate::workspace::CompareAcceptance::Started(job) = started else {
            panic!("initial scan must start")
        };
        let release = h.app.ws.hold_initial_comparison_for_test(&h.ctx);
        let rev = h.app.ws.comparison().unwrap().revision();
        h.key(Key::M, EditUi::ctrl(), None);
        let out = h.frame(vec![]);
        assert!(find_text(&out, "Use current comparison").is_some());
        assert!(find_text(&out, "Wait then compare").is_none());
        assert!(find_text(&out, "Cancel current then compare").is_none());
        h.click("Use current comparison");
        assert!(h.app.comparison_ui.pair.is_none());
        assert_eq!(h.app.ws.incumbent(), Some(job));
        assert!(h.app.ws.queued.is_none());
        assert_eq!(h.app.ws.comparison().unwrap().revision(), rev);
        assert!(h.app.ws.comparison().unwrap().result_total().is_none());
        release.send(()).unwrap();
        comparison_gesture_idle(&mut h);
        assert!(h.app.ws.compare_valid());
        assert_eq!(h.app.ws.comparison().unwrap().result_total(), Some(1));
        eprintln!(
            "P1 UI uses current initial worker {job}, revision {rev}; no reservation or extra scan"
        );
    }

    #[test]
    fn comparison_gesture_busy_pair_cancel_targets_original_incumbent() {
        use crate::workspace::tests::{hold_checked_open, wait_for_checked_open};

        let mut h = EditUi::new();
        h.open("gesture-source-a.bin", &[0], false);
        h.open("gesture-source-b.bin", &[255], false);
        let old_path = h.temp.0.join("gesture-old-open.bin");
        std::fs::write(&old_path, [1]).unwrap();
        let old_release = hold_checked_open(&mut h.app.ws, &h.ctx, old_path, false);
        h.key(Key::M, EditUi::ctrl(), None);
        let held = comparison_gesture_press(&mut h, "Cancel current then compare");
        let old_id = h.app.ws.incumbent().unwrap();
        old_release.send(()).unwrap();
        wait_for_checked_open(&h.app.ws);
        h.frame(vec![]);
        assert!(h.app.ws.incumbent().is_none());

        let new_path = h.temp.0.join("gesture-new-open.bin");
        std::fs::write(&new_path, [2]).unwrap();
        let new_release = hold_checked_open(&mut h.app.ws, &h.ctx, new_path, false);
        let new_id = h.app.ws.incumbent().unwrap();
        assert_ne!(old_id, new_id);
        h.frame(vec![]);
        h.frame(vec![comparison_gesture_button(held, false)]);
        assert_eq!(h.app.ws.incumbent(), Some(new_id));
        assert!(h.app.ws.queued.is_none());
        assert!(h.app.ws.comparison().is_none());
        assert!(h.app.comparison_ui.pair.is_some());

        h.click("Cancel current then compare");
        assert!(h.app.ws.queued.is_some());
        new_release.send(()).unwrap();
        comparison_gesture_idle(&mut h);
        assert!(h.app.ws.compare_valid());
        assert!(h.app.ws.comparison_active());
    }

    #[test]
    fn toolbar_undo_click_cancels_draft_before_committed_history() {
        let mut h = EditUi::new();
        let id = h.open("toolbar-draft.bin", &[0, 1, 2], false);
        h.click("00");
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        h.typing(Key::A, "a");
        assert!(h.app.grid.draft.is_some());
        let summary = h.app.ws.history_summary();
        let version = h.tab().content_version();
        assert_eq!(summary.undo, 1);
        assert!(
            h.app
                .history_action(false)
                .1
                .contains("Cancel incomplete HEX byte")
        );
        let out = h.frame(vec![]);
        let pos = find_text(&out, "Undo").unwrap();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(pos), press(true)]);
        assert_eq!(h.app.ws.history_summary(), summary);
        assert_eq!(h.tab().content_version(), version);
        // Real mouse clicks span two frames; leave one held frame between.
        h.frame(vec![]);
        h.frame(vec![press(false)]);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().id, id);
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        assert_eq!(h.tab().cell(1), Cell::Data(1));
        assert_eq!(h.tab().content_version(), version);
        assert_eq!(h.app.ws.history_summary(), summary);
        h.click("Undo");
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        assert_eq!(h.tab().content_version(), version + 1);
        assert_eq!(h.app.ws.history_summary().redo, 1);
        assert!(!h.tab().modified());
        assert_eq!(
            std::fs::read(h.temp.0.join("toolbar-draft.bin")).unwrap(),
            [0, 1, 2]
        );
    }

    #[test]
    fn toolbar_draft_cancel_has_no_stale_gesture_and_preserves_redo() {
        let mut h = EditUi::new();
        h.open("toolbar-boundaries.bin", &[0, 1, 2, 3], false);
        let press = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        // No history: Undo is enabled only because of the half-byte.
        h.click("00");
        h.typing(Key::A, "a");
        assert!(h.app.history_action(false).0);
        h.click("Undo");
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().content_version(), 0);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert!(!h.app.history_action(false).0);
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        h.click("02");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        h.key(Key::Z, EditUi::ctrl(), None);
        h.click("01");
        h.typing(Key::A, "a");
        let summary = h.app.ws.history_summary();
        assert_eq!((summary.undo, summary.redo), (1, 1));
        let version = h.tab().content_version();
        // A short physical click can be delivered in a single frame.
        let pos = find_text(&h.frame(vec![]), "Undo").unwrap();
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            press(pos, true),
            press(pos, false),
        ]);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        assert_eq!(h.tab().content_version(), version);
        assert_eq!(h.app.ws.history_summary(), summary);
        // The canceled draft has no stale nibble and a drag-off gesture
        // cannot swallow the next legitimate Undo click.
        h.typing(Key::C, "c");
        assert!(h.app.grid.draft.is_some());
        let pos = find_text(&h.frame(vec![]), "Undo").unwrap();
        h.frame(vec![egui::Event::PointerMoved(pos), press(pos, true)]);
        let outside = egui::pos2(pos.x, pos.y - 30.0);
        h.frame(vec![egui::Event::PointerMoved(outside)]);
        h.frame(vec![press(outside, false)]);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.app.ws.history_summary(), summary);
        assert_eq!(h.tab().content_version(), version);
        h.click("Undo");
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        assert_eq!(h.app.ws.history_summary().redo, 2);
        // Redo is still a normal history move.
        h.click("Redo");
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        assert_eq!(h.app.ws.history_summary().redo, 1);
        assert_eq!(
            std::fs::read(h.temp.0.join("toolbar-boundaries.bin")).unwrap(),
            [0, 1, 2, 3]
        );
    }

    #[test]
    fn held_toolbar_draft_gesture_does_not_undo_different_tab_or_survive_focus_loss() {
        let mut h = EditUi::new();
        let a = h.open("held-a.bin", &[0, 1], false);
        h.click("00");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        let b = h.open("held-b.bin", &[2, 3], false);
        h.click("02");
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        h.app.ws.switch(a);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.click("01");
        h.typing(Key::F, "f");
        let pos = find_text(&h.frame(vec![]), "Undo").unwrap();
        let press = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(pos), press(true)]);
        h.key(Key::Tab, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.active, Some(b));
        h.frame(vec![press(false)]);
        assert_eq!(h.tab().cell(0), Cell::Data(0xcd));
        assert_eq!(h.app.ws.history_summary().undo, 1);
        h.click("Undo");
        assert_eq!(h.tab().cell(0), Cell::Data(2));
        h.app.ws.switch(a);
        h.app.focus_grid = true;
        h.frame(vec![]);
        assert_eq!(h.tab().cell(0), Cell::Data(0xab));
        h.click("01");
        h.typing(Key::F, "f");
        h.frame(vec![egui::Event::PointerMoved(pos), press(true)]);
        h.frame_with_focus(vec![], false);
        h.frame(vec![press(false)]);
        assert_eq!(h.tab().cell(0), Cell::Data(0xab));
        assert_eq!(h.app.ws.history_summary().undo, 1);
        h.click("Undo");
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        assert_eq!(h.app.ws.history_summary().redo, 1);
    }

    #[test]
    fn ordinary_focus_and_menu_paths_do_not_create_toolbar_draft_intent() {
        let mut h = EditUi::new();
        h.open("toolbar-focus.bin", &[0, 1, 2], false);
        h.click("00");
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        h.typing(Key::A, "a");
        let summary = h.app.ws.history_summary();
        h.click("02"); // ordinary pointer reselection
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.app.ws.history_summary(), summary);
        h.typing(Key::B, "b");
        h.frame_with_focus(vec![], false);
        h.frame(vec![]);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.app.ws.history_summary(), summary);
        h.click("01");
        h.typing(Key::C, "c");
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.app.ws.history_summary(), summary);
        h.typing(Key::D, "d");
        // Opening the Edit menu is an ordinary focus change. Its eventual
        // Undo command (now with no draft) still moves committed history.
        h.click("Edit");
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.app.ws.history_summary(), summary);
        h.click(edit_labels(Lang::En)[0]);
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        assert_eq!(h.app.ws.history_summary().redo, 1);
        assert_eq!(
            std::fs::read(h.temp.0.join("toolbar-focus.bin")).unwrap(),
            [0, 1, 2]
        );
    }

    #[test]
    fn history_action_reasons_are_shared_and_match_current_document() {
        let mut h = EditUi::new();
        fn check(h: &EditUi, redo: bool, enabled: bool, reason: &str) {
            let (available, hint) = h.app.history_action(redo);
            assert_eq!(available, enabled);
            assert!(hint.contains(reason), "{hint}");
            assert!(hint.contains(&format!("/{}", HISTORY_STEPS)));
            assert!(hint.contains(&format!("/ {} Bytes", HISTORY_BYTES)));
            let font = FontId::proportional(14.);
            h.ctx
                .fonts_mut(|f| assert!(f.has_glyphs(&font, &hint.replace('\n', " ")), "{hint}"));
        }
        h.frame(vec![]);
        for redo in [false, true] {
            check(&h, redo, false, "No document");
        }
        let a = h.open("history.bin", &[0], false);
        for redo in [false, true] {
            check(&h, redo, false, "No history");
        }
        h.click("00");
        h.typing(Key::A, "a");
        check(&h, false, true, "Cancel incomplete HEX byte");
        h.typing(Key::B, "b");
        check(&h, false, true, "Overwrite · 0x0–0x0 · 1 Byte");
        check(&h, true, false, "No history");
        h.key(Key::Z, EditUi::ctrl(), None);
        check(&h, true, true, "Overwrite · 0x0–0x0 · 1 Byte");
        let readonly = h.open("readonly.bin", &[0], true);
        for redo in [false, true] {
            check(&h, redo, false, "Requested read-only");
        }
        h.open("valid.hex", b":01000000FF00\n:00000001FF\n", false);
        for redo in [false, true] {
            check(&h, redo, false, "No history");
        }
        h.open("readonly.hex", b":01000000FF00\n:00000001FF\n", true);
        for redo in [false, true] {
            check(&h, redo, false, "Requested read-only");
        }
        h.app.ws.switch(readonly);
        h.app.ws.active_tab_mut().unwrap().permission =
            bineditor_tool_core::Permission::CapacityReadOnly;
        for redo in [false, true] {
            check(&h, redo, false, "Over 256 MiB, read-only");
        }
        // A disabled button must show its tooltip, not just compute a reason.
        fn has_text(out: &egui::FullOutput, needle: &str) -> bool {
            fn find(shape: &egui::Shape, needle: &str) -> bool {
                match shape {
                    egui::Shape::Text(t) => t.galley.text().contains(needle),
                    egui::Shape::Vec(v) => v.iter().any(|s| find(s, needle)),
                    _ => false,
                }
            }
            out.shapes.iter().any(|s| find(&s.shape, needle))
        }
        let out = h.frame(vec![]);
        let pos = find_text(&out, "Undo").unwrap();
        h.frame(vec![egui::Event::PointerMoved(pos)]);
        assert!((0..60).any(|_| has_text(&h.frame(vec![]), "Undo: Over 256 MiB, read-only")));
        h.click("Edit");
        let out = h.frame(vec![]);
        let pos = find_text(&out, edit_labels(Lang::En)[0]).unwrap();
        h.frame(vec![egui::Event::PointerMoved(pos)]);
        assert!((0..60).any(|_| has_text(&h.frame(vec![]), "Undo: Over 256 MiB, read-only")));
        h.key(Key::Escape, Modifiers::NONE, None);
        h.app.ws.switch(a);
        check(&h, true, true, "Overwrite");
    }

    #[test]
    fn right_click_relocation_uses_actual_hex_or_ascii_column() {
        let mut h = EditUi::new();
        h.open("right-click.bin", b"qwxy", false);
        h.click("q");
        assert!(!h.tab().hex_input);
        h.right_click("71"); // context click inside the same selected Byte
        assert!(!h.tab().hex_input);
        h.right_click("77");
        assert!(h.tab().hex_input);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 1);
        h.typing(Key::A, "a");
        h.typing(Key::A, "a");
        assert_eq!(h.tab().cell(1), Cell::Data(0xaa));
        h.right_click("y");
        assert!(!h.tab().hex_input);
        h.typing(Key::B, "b");
        h.typing(Key::B, "b");
        assert_eq!(h.tab().cell(3), Cell::Data(b'y'));
        h.click("79");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        assert!(h.tab().tail_stop);
        // Context invocation at the existing selection is not a reselect.
        h.right_click("AB");
        assert!(h.tab().tail_stop);
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        assert_eq!(h.tab().cell(3), Cell::Data(0xab));
        h.right_click("71");
        assert!(!h.tab().tail_stop);
        assert!(h.tab().hex_input);
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        assert_eq!(h.tab().cell(0), Cell::Data(0xcd));
        assert_eq!(
            std::fs::read(h.temp.0.join("right-click.bin")).unwrap(),
            b"qwxy"
        );
    }

    fn check_open_completion_during_edit(committed: bool) {
        use crate::workspace::tests::{hold_checked_open, wait_for_checked_open};
        let mut h = EditUi::new();
        let a = h.open("a.bin", &[0, 1, 2], false);
        let path = h.temp.0.join("b.bin");
        std::fs::write(&path, [9, 8, 7]).unwrap();
        h.click("00");
        let release = hold_checked_open(&mut h.app.ws, &h.ctx, path, false);
        h.typing(Key::A, "a");
        if committed {
            h.typing(Key::B, "b");
            assert_eq!(h.tab().cell(0), Cell::Data(0xab));
        } else {
            assert!(h.app.grid.draft.is_some());
        }
        release.send(()).unwrap();
        wait_for_checked_open(&h.app.ws);
        h.frame(vec![]);
        assert_eq!(h.app.ws.active, Some(a), "committed={committed}");
        assert_eq!(h.app.ws.tabs.len(), 2);
        if committed {
            h.typing(Key::C, "c");
            h.typing(Key::D, "d");
            assert_eq!(h.tab().cell(1), Cell::Data(0xcd));
        } else {
            assert!(h.app.grid.draft.is_some());
            h.typing(Key::B, "b");
        }
        assert_eq!(h.tab().cell(0), Cell::Data(0xab));
        assert_eq!(h.app.ws.history_summary().undo, 1);
        assert_eq!(
            h.app.ws.tabs.iter().find(|t| t.id != a).unwrap().cell(0),
            Cell::Data(9)
        );
        assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), [0, 1, 2]);
        assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), [9, 8, 7]);
    }
    #[test]
    fn open_completion_after_draft_or_byte_does_not_steal_edit_focus_draft() {
        check_open_completion_during_edit(false);
    }
    #[test]
    fn open_completion_after_draft_or_byte_does_not_steal_edit_focus_byte() {
        check_open_completion_during_edit(true);
    }
    #[test]
    fn existing_tab_open_completion_preserves_active_hex_edit_and_existing_data() {
        use crate::workspace::tests::{hold_checked_open, wait_for_checked_open};
        for repeat in [false, true] {
            let mut h = EditUi::new();
            let a = h.open("active.bin", &[0, 1, 2], false);
            let b = h.open("existing.bin", &[9, 8, 7], false);
            h.click("09");
            h.typing(Key::E, "e");
            h.typing(Key::F, "f");
            h.app.ws.switch(a);
            h.app.focus_grid = true;
            h.frame(vec![]);
            h.click("00");
            let path = h.temp.0.join("existing.bin");
            let release = hold_checked_open(&mut h.app.ws, &h.ctx, path, repeat);
            // Exercise one path with A_ and the other after a confirmed Byte.
            h.typing(Key::A, "a");
            if repeat {
                h.typing(Key::B, "b");
            }
            release.send(()).unwrap();
            wait_for_checked_open(&h.app.ws);
            h.frame(vec![]);
            assert_eq!(h.app.ws.active, Some(a), "repeat={repeat}");
            assert_eq!(h.app.ws.tabs.len(), 2);
            if repeat {
                h.typing(Key::C, "c");
                h.typing(Key::D, "d");
                assert_eq!(h.tab().cell(1), Cell::Data(0xcd));
            } else {
                assert!(h.app.grid.draft.is_some());
                h.typing(Key::B, "b");
            }
            assert_eq!(h.tab().cell(0), Cell::Data(0xab));
            assert_eq!(h.app.ws.history_summary().undo, 1);
            h.app.ws.switch(b);
            assert_eq!(h.tab().cell(0), Cell::Data(0xef));
            assert_eq!(h.app.ws.history_summary().undo, 1);
            assert_eq!(
                std::fs::read(h.temp.0.join("existing.bin")).unwrap(),
                [9, 8, 7]
            );
        }
    }

    #[test]
    fn open_completion_while_idle_still_activates_new_tab() {
        use crate::workspace::tests::{hold_checked_open, wait_for_checked_open};
        let mut h = EditUi::new();
        let a = h.open("idle-a.bin", &[1], false);
        let path = h.temp.0.join("idle-b.bin");
        std::fs::write(&path, [2]).unwrap();
        h.click("01");
        let release = hold_checked_open(&mut h.app.ws, &h.ctx, path, false);
        release.send(()).unwrap();
        wait_for_checked_open(&h.app.ws);
        h.frame(vec![]);
        assert_ne!(h.app.ws.active, Some(a));
        assert_eq!(h.tab().cell(0), Cell::Data(2));
    }

    #[test]
    fn physical_modifiers_preserve_draft_and_completed_group() {
        let mut h = EditUi::new();
        h.open("physical.bin", &[0, 1, 2, 3], false);
        h.click("00");
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        h.typing(Key::A, "a");
        // Distinct modifier events precede the native shortcut key.
        h.key(Key::ControlLeft, EditUi::ctrl(), None);
        assert!(h.app.grid.draft.is_some());
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        assert_eq!(h.tab().content_version(), 1);
        h.key(Key::ControlRight, EditUi::ctrl(), None);
        h.key(Key::Z, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        h.key(Key::Y, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));

        // Explicitly reselect the next Byte, then mixed-case adjacent typing.
        h.click("01");
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        for (first, second, expected) in [
            (Key::ShiftLeft, Key::B, 0xab),
            (Key::ShiftRight, Key::C, 0xac),
        ] {
            h.typing(Key::A, "a");
            h.key(first, shift, None);
            assert!(h.app.grid.draft.is_some());
            h.key(
                second,
                shift,
                Some(if second == Key::B { "B" } else { "C" }),
            );
            assert_eq!(
                h.tab().cell(if expected == 0xab { 1 } else { 2 }),
                Cell::Data(expected)
            );
        }
        assert_eq!(h.app.ws.history_summary().undo, 2);
        // Modifier-only presses preserve draft, unsupported chords still cancel.
        h.typing(Key::A, "a");
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        for key in [Key::AltLeft, Key::AltRight, Key::SuperLeft, Key::SuperRight] {
            h.key(key, alt, None);
            assert!(h.app.grid.draft.is_some());
        }
        h.key(Key::F, alt, Some("f"));
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().cell(3), Cell::Data(3));
        h.key(Key::Z, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(1), Cell::Data(1));
        assert_eq!(h.tab().cell(2), Cell::Data(2));
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
    }

    #[test]
    fn eof_latch_survives_noop_navigation_and_view_commands() {
        let mut h = EditUi::new();
        h.open("tail.bin", &[0x12, 0x34], false);
        h.click("34");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        for (key, mods) in [
            (Key::Escape, Modifiers::NONE),
            (Key::ArrowRight, Modifiers::NONE),
            (Key::ArrowDown, Modifiers::NONE),
            (Key::End, Modifiers::NONE),
            (Key::End, EditUi::ctrl()),
            (Key::PageDown, Modifiers::NONE),
            (Key::Backspace, Modifiers::NONE),
        ] {
            h.key(key, mods, None);
            h.typing(Key::C, "c");
            h.typing(Key::D, "d");
            assert_eq!(h.tab().cell(1), Cell::Data(0xab), "{key:?}");
            assert_eq!(h.tab().content_version(), 1);
        }
        h.click("1 Byte");
        h.click("4 Bytes");
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        assert_eq!(h.tab().cell(1), Cell::Data(0xab));
        h.click("AB"); // explicit reselect, same address intentionally permitted
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        assert_eq!(h.tab().cell(1), Cell::Data(0xcd));
        h.key(Key::ArrowLeft, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.typing(Key::E, "e");
        h.typing(Key::F, "f");
        assert_eq!(h.tab().cell(1), Cell::Data(0xef));
        assert_eq!(
            std::fs::read(h.temp.0.join("tail.bin")).unwrap(),
            [0x12, 0x34]
        );
        // Ctrl+A in an already-single-Byte file is another no-op.
        h.open("one.bin", &[0x12], false);
        h.click("12");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        h.key(Key::A, EditUi::ctrl(), None);
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        assert_eq!(h.tab().cell(0), Cell::Data(0xab));
    }

    #[test]
    fn many_dirty_tabs_and_long_errors_keep_close_actions_accessible() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 440.);
        for n in 0..25 {
            let name = format!("{n}-{}.bin", "long-filename-".repeat(12));
            h.open(&name, &[0], false);
            assert!(h.app.ws.overwrite(0, 0xff, 0));
        }
        for screen in [egui::vec2(680., 440.), egui::vec2(1000., 700.)] {
            h.screen = screen;
            h.app.ws.request_close(Close::Exit);
            let failure = "Long failure: ".repeat(150);
            h.app.ws.exit_failure = Some(failure.clone().into());
            h.app.ws.failure = Some(failure.clone().into());
            h.app.ws.request_close(Close::Exit);
            for _ in 0..3 {
                h.frame(vec![]);
            }
            let out = h.frame(vec![]);
            for label in ["Cancel", "Discard"] {
                let pos = find_text(&out, label).unwrap_or_else(|| panic!("missing {label}"));
                assert!(pos.x >= 0. && pos.x <= screen.x && pos.y >= 0. && pos.y <= screen.y);
            }
            h.click("Cancel");
            assert!(h.app.ws.discard_prompt.is_none());
            assert_eq!(h.app.ws.tabs.len(), 25);
            // The ordinary error remains available after cancelling exit.
            assert_eq!(
                h.app.ws.failure.as_ref().map(|m| m.get(Lang::En)),
                Some(failure.as_str())
            );
            assert_eq!(h.app.ws.history_summary().steps, 25);
        }
        h.screen = egui::vec2(680., 440.);
        h.app.ws.request_close(Close::All);
        h.app.ws.request_close(Close::All);
        for _ in 0..3 {
            h.frame(vec![]);
        }
        for _ in 0..25 {
            h.frame(vec![]);
            h.click("Discard");
        }
        assert!(h.app.ws.tabs.is_empty());
        assert_eq!(h.app.ws.history_summary().steps, 0);
        for file in std::fs::read_dir(&h.temp.0).unwrap() {
            assert_eq!(std::fs::read(file.unwrap().path()).unwrap(), [0]);
        }

        // Confirmation to discard is not an acknowledgement of work errors:
        // the separate Exit action must still be reachable in this viewport.
        h.open("exit-error.bin", &[0], false);
        assert!(h.app.ws.overwrite(0, 0xff, 0));
        h.app.ws.request_close(Close::Exit);
        let failure = "Long unbroken error: ".repeat(150);
        h.app.ws.exit_failure = Some(failure.clone().into());
        for _ in 0..3 {
            h.frame(vec![]);
        }
        h.click("Discard");
        assert!(h.app.ws.exit_ready);
        assert_eq!(
            h.app.ws.exit_failure.as_ref().map(|m| m.get(Lang::En)),
            Some(failure.as_str())
        );
        for _ in 0..3 {
            h.frame(vec![]);
        }
        let out = h.frame(vec![]);
        let pos = find_text(&out, "Exit").expect("visible error acknowledgement");
        assert!(pos.x >= 0. && pos.x <= h.screen.x && pos.y >= 0. && pos.y <= h.screen.y);
        h.click("Exit");
        assert!(h.app.ws.exit_failure.is_none());
        assert_eq!(std::fs::read(h.temp.0.join("exit-error.bin")).unwrap(), [0]);
    }
    #[test]
    fn actual_frames_f18_g02_g11_and_read_only_focus() {
        let mut h = EditUi::new();
        let data = (0..10u8).collect::<Vec<_>>();
        let id = h.open("a.bin", &data, false);
        let t = h.app.ws.active_tab_mut().unwrap();
        t.position.unit = AddressUnit::FourBytes;
        t.position
            .choose_range(ByteRange::new(4, 10).unwrap(), t.visible_rows);
        h.click("09");
        assert_eq!(
            h.tab().position.selection.unwrap().range(),
            ByteRange::new(9, 10).unwrap()
        );
        h.typing(Key::A, "a");
        assert!(h.app.grid.draft.is_some());
        assert_eq!(h.tab().cell(9), Cell::Data(9));
        assert_eq!(h.tab().content_version(), 0);
        h.typing(Key::A, "A");
        assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
        assert!(h.tab().modified_at(9));
        assert_eq!(h.tab().content_version(), 1);
        assert!(h.tab().tail_stop);
        h.typing(Key::B, "b");
        h.typing(Key::B, "b");
        assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
        assert_eq!(h.app.ws.history_summary().undo, 1);
        h.key(Key::Z, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(9), Cell::Data(9));
        assert!(!h.tab().modified());
        h.key(Key::Y, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
        assert_eq!(h.tab().content_version(), 3);
        assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), data);
        // New file, independent history. Undo first removes draft, then edit.
        let other = h.open("b.bin", &data, false);
        h.click("00");
        h.typing(Key::F, "F");
        h.typing(Key::F, "f");
        h.typing(Key::A, "A");
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        assert_eq!(h.tab().cell(1), Cell::Data(1));
        assert_eq!(h.app.ws.history_summary().undo, 1);
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        h.key(Key::Z, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        assert_eq!(h.app.ws.history_summary().redo, 1);
        h.key(
            Key::Z,
            Modifiers {
                shift: true,
                ..EditUi::ctrl()
            },
            None,
        );
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        let read = h.open("readonly.bin", &data, true);
        h.click("00");
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        h.key(Key::Z, EditUi::ctrl(), None);
        h.key(Key::Y, EditUi::ctrl(), None);
        h.frame(vec![
            egui::Event::Paste("AA".into()),
            egui::Event::Text("FF".into()),
        ]);
        h.key(Key::Delete, Modifiers::NONE, None);
        assert_eq!(h.tab().id, read);
        assert!(!h.tab().editable());
        assert!(!h.tab().modified());
        assert_eq!(h.tab().cell(0), Cell::Data(0));
        assert_eq!(h.app.ws.history_summary().undo, 0);
        h.app.ws.switch(other);
        assert_eq!(h.tab().cell(0), Cell::Data(0xff));
        h.app.ws.switch(id);
        assert_eq!(h.tab().cell(9), Cell::Data(0xaa));
        assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), data);
        assert_eq!(std::fs::read(h.temp.0.join("readonly.bin")).unwrap(), data);
    }
    #[test]
    fn actual_frames_draft_cancellation_and_rapid_grouping() {
        let mut h = EditUi::new();
        let data = vec![0x41; 33];
        h.open("rapid.bin", &data, false);
        // Direct selection is setup; edits/commands route through actual frames.
        let t = h.app.ws.active_tab_mut().unwrap();
        t.position.choose(15, false, t.visible_rows);
        h.frame(vec![]);
        h.typing(Key::A, "a");
        h.typing(Key::Num5, "5");
        assert_eq!(h.tab().cell(15), Cell::Data(0xa5));
        h.typing(Key::B, "B");
        h.typing(Key::Num2, "2");
        assert_eq!(h.tab().cell(16), Cell::Data(0xb2));
        assert_eq!(h.app.ws.history_summary().undo, 1);
        assert_eq!(h.tab().content_version(), 2);
        h.key(Key::Z, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(15), Cell::Data(0x41));
        assert_eq!(h.tab().cell(16), Cell::Data(0x41));
        h.key(Key::Y, EditUi::ctrl(), None);
        assert_eq!(h.tab().cell(15), Cell::Data(0xa5));
        assert_eq!(h.tab().cell(16), Cell::Data(0xb2));
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        for cancel in [Key::Escape, Key::Backspace, Key::ArrowRight] {
            h.typing(Key::A, "a");
            assert!(h.app.grid.draft.is_some());
            h.key(cancel, Modifiers::NONE, None);
            assert!(h.app.grid.draft.is_none());
            assert_eq!(h.tab().content_version(), 4);
        }
        for _ in 0..2 {
            h.frame(vec![
                egui::Event::Key {
                    key: Key::F,
                    physical_key: Some(Key::F),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                egui::Event::Text("f".into()),
            ]);
        }
        assert!(h.app.grid.draft.is_some());
        assert_eq!(h.tab().content_version(), 4);
        h.frame(vec![egui::Event::Key {
            key: Key::F,
            physical_key: Some(Key::F),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]);
        h.key(Key::Escape, Modifiers::NONE, None);
        h.key(Key::A, EditUi::ctrl(), None);
        let sel = h.tab().position.selection;
        h.typing(Key::F, "f");
        h.typing(Key::F, "f");
        assert!(h.app.pattern_dialog.is_some());
        assert_eq!(h.tab().position.selection, sel);
        assert_eq!(h.tab().content_version(), 4);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.pattern_dialog.is_none());
        h.typing(Key::A, "AA");
        assert!(h.app.grid.draft.is_none());
        h.key(
            Key::B,
            Modifiers {
                alt: true,
                ..Default::default()
            },
            Some("b"),
        );
        assert!(h.app.grid.draft.is_none());
        h.frame(vec![
            egui::Event::Text("FF".into()),
            egui::Event::Paste("FF".into()),
        ]);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().content_version(), 4);
        assert_eq!(std::fs::read(h.temp.0.join("rapid.bin")).unwrap(), data);
    }
    #[test]
    fn bookmark_display_uses_exact_byte_in_grouped_units_and_status() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(1200., 740.);
        let data: Vec<u8> = (0..80).collect();
        let id = h.open("grouped.bin", &data, false);
        let path = h.tab().path.clone().unwrap();
        h.app
            .ws
            .bookmarks
            .set(id, Some(&path), 0x44, Some("Voltage".into()));
        h.app
            .ws
            .bookmarks
            .set(id, Some(&path), 0x45, Some("Current".into()));
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .set_selection(Some(Selection {
                anchor: 0x44,
                cursor: 0x44,
            }));
        h.app.focus_grid = true;
        h.frame(vec![]);
        assert!(help_visible_text(&h.frame(vec![]), "Voltage", false));
        for (unit, a, b) in [
            (AddressUnit::TwoBytes, "0x22 +0", "0x22 +1"),
            (AddressUnit::FourBytes, "0x11 +0", "0x11 +1"),
            (AddressUnit::Byte, "0x44", "0x45"),
        ] {
            h.app.ws.active_tab_mut().unwrap().position.unit = unit;
            let target = h.app.bookmark_target().unwrap();
            h.app
                .execute(Command::Bookmark(bookmarks::Action::Manage, target), &h.ctx);
            h.frame(vec![]);
            let out = h.frame(vec![]);
            assert!(find_text(&out, a).is_some(), "missing {a}");
            assert!(find_text(&out, b).is_some(), "missing {b}");
            h.key(Key::Escape, Modifiers::NONE, None);
            h.frame(vec![]);
        }
        assert_eq!(h.app.ws.bookmarks.marks(id, Some(&path)).unwrap().len(), 2);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 0x44);
        assert!(!h.tab().modified());
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert_eq!(std::fs::read(path).unwrap(), data);
    }

    #[test]
    fn bookmark_keyboard_and_manager_keep_exact_byte_and_history() {
        let mut h = EditUi::new();
        let id = h.open("marks.bin", &[0x10, 0x20, 0x30, 0x40], false);
        let path = h.tab().path.clone().unwrap();
        h.click("20");
        h.key(Key::F2, EditUi::ctrl(), None);
        assert_eq!(
            h.app.ws.bookmarks.marks(id, Some(&path)).unwrap().get(&1),
            Some(&String::new())
        );
        h.click("40");
        h.key(Key::F2, EditUi::ctrl(), None);
        h.key(Key::F2, Modifiers::NONE, None);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 1);
        h.key(Key::F2, Modifiers::SHIFT, None);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 3);
        h.app
            .ws
            .bookmarks
            .set(id, Some(&path), 3, Some("version".into()));
        h.key(Key::F2, EditUi::ctrl(), None);
        assert!(h.app.bookmarks_ui.open());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.bookmarks_ui.open());
        assert_eq!(
            h.app
                .ws
                .bookmarks
                .marks(id, Some(&path))
                .unwrap()
                .get(&3)
                .unwrap(),
            "version"
        );
        h.click("40");
        h.key(Key::F2, EditUi::ctrl(), None);
        assert!(h.app.bookmarks_ui.open());
        for _ in 0..3 {
            h.frame(vec![]);
        }
        h.click("Confirm removal");
        assert!(!h.app.bookmarks_ui.open());
        assert!(
            !h.app
                .ws
                .bookmarks
                .marks(id, Some(&path))
                .unwrap()
                .contains_key(&3)
        );
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert_eq!(std::fs::read(path).unwrap(), [0x10, 0x20, 0x30, 0x40]);
        assert!(!h.tab().modified());
    }
    #[test]
    fn bookmarks_preserve_selection_without_target_and_cancel_half_byte() {
        let mut h = EditUi::new();
        let id = h.open("selection.bin", &[0x10, 0x20, 0x30, 0x40], false);
        let path = h.tab().path.clone().unwrap();
        h.app
            .ws
            .bookmarks
            .set(id, Some(&path), 1, Some(String::new()));
        h.app
            .ws
            .bookmarks
            .set(id, Some(&path), 99, Some("outside".into()));
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .set_selection(Some(Selection {
                anchor: 3,
                cursor: 1,
            }));
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::F2, Modifiers::NONE, None);
        assert_eq!(
            h.tab().position.selection.unwrap(),
            Selection {
                anchor: 3,
                cursor: 1
            }
        );
        h.key(Key::F2, EditUi::ctrl(), None);
        assert!(
            !h.app
                .ws
                .bookmarks
                .marks(id, Some(&path))
                .unwrap()
                .contains_key(&1)
        );
        assert!(
            h.app
                .ws
                .bookmarks
                .marks(id, Some(&path))
                .unwrap()
                .contains_key(&99)
        );
        h.click("10");
        h.typing(Key::A, "A");
        assert!(h.app.grid.draft.is_some());
        h.app
            .ws
            .bookmarks
            .set(id, Some(&path), 3, Some("destination".into()));
        h.key(Key::F2, Modifiers::NONE, None);
        assert!(h.app.grid.draft.is_none());
        assert_eq!(h.tab().position.selection.unwrap().cursor, 3);
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert_eq!(std::fs::read(path).unwrap(), [0x10, 0x20, 0x30, 0x40]);
    }

    #[test]
    fn bookmarks_keep_sparse_gap_and_fixed_byte() {
        let mut h = EditUi::new();
        let id = h.open(
            "gap.hex",
            b":01100000AA45\n:01100300FFED\n:00000001FF\n",
            false,
        );
        let path = h.tab().path.clone().unwrap();
        h.app
            .ws
            .active_tab_mut()
            .unwrap()
            .position
            .choose(0x1001, false, 2);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::F2, EditUi::ctrl(), None);
        assert!(
            h.app
                .ws
                .bookmarks
                .marks(id, Some(&path))
                .unwrap()
                .contains_key(&0x1001)
        );
        assert_eq!(h.tab().cell(0x1001), Cell::Gap);
        assert_eq!(h.tab().cell(0x1003), Cell::Data(0xFF));
        assert_eq!(h.tab().defined_count(), 2);
        let t = h.app.ws.active_tab_mut().unwrap();
        t.position.choose(0x1003, false, 2);
        h.frame(vec![]);
        h.key(Key::F2, Modifiers::NONE, None);
        assert_eq!(h.tab().position.selection.unwrap().cursor, 0x1001);
        assert_eq!(h.tab().defined_count(), 2);
        assert_eq!(h.app.ws.history_summary().steps, 0);
    }
    #[test]
    fn bookmark_menu_cannot_retarget_after_tab_switch() {
        let mut h = EditUi::new();
        let a = h.open("one.bin", &[1, 2], false);
        let a_path = h.tab().path.clone().unwrap();
        let target = h.app.bookmark_target().unwrap();
        let b = h.open("two.bin", &[3, 4], true);
        let b_path = h.tab().path.clone().unwrap();
        h.app
            .execute(Command::Bookmark(bookmarks::Action::Toggle, target), &h.ctx);
        assert!(h.app.ws.bookmarks.marks(a, Some(&a_path)).is_none());
        assert!(h.app.ws.bookmarks.marks(b, Some(&b_path)).is_none());
        h.key(Key::F2, EditUi::ctrl(), None);
        assert!(
            h.app
                .ws
                .bookmarks
                .marks(b, Some(&b_path))
                .unwrap()
                .contains_key(&0)
        );
        assert!(!h.tab().editable());
    }

    fn settle_save(h: &mut EditUi) {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end)
        }
        h.frame(vec![]);
    }
    #[test]
    fn bookmark_first_save_unknown_collection_shows_limit_and_keeps_original_store() {
        for (lang, backup_only) in [(Lang::En, false), (Lang::Zh, true)] {
            let mut h = EditUi::new();
            h.app.preferences.applied.language = Preference::Fixed(lang);
            let root = h.temp.0.join("configuration");
            std::fs::create_dir(&root).unwrap();
            let main = root.join("bookmarks.json");
            let backup = root.join("bookmarks.json.bak");
            let damaged = if backup_only { &backup } else { &main };
            std::fs::write(damaged, b"BROKEN").unwrap();
            h.app.ws.bookmarks = crate::layout::bookmarks::Bookmarks::load(Some(root));
            h.app
                .ws
                .new_bin(4, vec![0xA5], AddressUnit::Byte, &h.ctx)
                .unwrap();
            let id = h.app.ws.active.unwrap();
            h.app.ws.bookmarks.set(id, None, 1, Some("session".into()));
            h.frame(vec![]);
            let destination = h.temp.0.join("first.bin");
            let key = h.app.ws.save_key(id).unwrap();
            h.app.ws.plan_save(key, Some(destination.clone()), &h.ctx);
            settle_save(&mut h);
            assert!(h.app.ws.output.saves.ready.is_some());
            assert!(h.tab().path.is_none());
            let note = lang.text(
                "無法確認或保存目的書籤，變更僅本次有效",
                "Cannot confirm or save destination bookmarks; changes are session only",
            );
            let frame = h.frame(vec![]);
            assert!(
                find_text(&frame, note).is_some(),
                "{lang:?}: preview must display {note}"
            );
            h.click(lang.text("確認儲存", "Confirm save"));
            settle_save(&mut h);
            assert_eq!(h.tab().path.as_deref(), Some(destination.as_path()));
            assert_eq!(std::fs::read(&destination).unwrap(), [0xA5; 4]);
            assert!(!h.tab().modified());
            assert_eq!(
                h.app.ws.bookmarks.marks(id, Some(&destination)).unwrap()[&1],
                "session"
            );
            assert!(h.app.ws.bookmarks.marks(id, None).is_none());
            let mut ready = true;
            h.ctx
                .run_ui(Default::default(), |ui| {
                    ready = h.app.ws.bookmarks.finish(ui.ctx(), lang);
                })
                .textures_delta
                .clear();
            assert!(!ready);
            assert_eq!(std::fs::read(damaged).unwrap(), b"BROKEN");
            assert!(!(if backup_only { &main } else { &backup }).exists());
        }
    }

    #[test]
    fn save_frames_named_history() {
        let mut h = EditUi::new();
        h.open("named.bin", &[0x10, 0x20], false);
        h.click("10");
        h.typing(Key::Num1, "1");
        h.typing(Key::Num1, "1");
        assert!(h.tab().modified());
        h.key(Key::S, EditUi::ctrl(), None);
        settle_save(&mut h);
        assert_eq!(
            std::fs::read(h.temp.0.join("named.bin")).unwrap(),
            [0x11, 0x20]
        );
        assert!(!h.tab().modified());
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(h.tab().modified());
        h.key(Key::Y, EditUi::ctrl(), None);
        assert!(!h.tab().modified());
    }
    #[test]
    fn actual_frames_dirty_close_cancel_discard_and_clean_undo() {
        let mut h = EditUi::new();
        let a = h.open("a.bin", &[0, 1], false);
        h.click("00");
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        assert!(h.tab().modified());
        let b = h.open("b.bin", &[2, 3], false);
        h.click("02");
        h.typing(Key::C, "c");
        h.typing(Key::D, "d");
        assert!(h.tab().modified());
        h.app.ws.request_close(Close::Page(a));
        assert_eq!(h.app.ws.discard_prompt, Some(Close::Page(a)));
        h.frame(vec![]);
        h.click("Cancel");
        assert!(h.app.ws.discard_prompt.is_none());
        assert_eq!(h.app.ws.tabs.len(), 2);
        assert_eq!(h.tab().id, b);
        h.app.ws.request_close(Close::All);
        h.frame(vec![]);
        h.click("Cancel");
        assert_eq!(h.app.ws.tabs.len(), 2);
        h.app.ws.request_close(Close::Page(a));
        h.frame(vec![]);
        h.click("Discard");
        assert_eq!(h.app.ws.tabs.len(), 1);
        assert_eq!(h.tab().id, b);
        assert_eq!(h.app.ws.history_summary().steps, 1);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::Z, EditUi::ctrl(), None);
        assert!(!h.tab().modified());
        h.app.ws.request_close(Close::All);
        assert!(h.app.ws.discard_prompt.is_none());
        assert!(h.app.ws.tabs.is_empty());
        assert_eq!(h.app.ws.history_summary().steps, 0);
        assert_eq!(std::fs::read(h.temp.0.join("a.bin")).unwrap(), [0, 1]);
        assert_eq!(std::fs::read(h.temp.0.join("b.bin")).unwrap(), [2, 3]);
    }
    #[test]
    fn font_coverage_and_equal_data_width() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        ctx.fonts_mut(|f| {
            let ui=FontId::proportional(14.0);
            for lang in [Lang::En,Lang::Zh]{ for label in command_labels(lang).into_iter()
                .chain([stage_label(lang,Stage::ValidateHexText), stage_label(lang,Stage::DecodeHexText)])
                .chain(grid_labels(lang))
                .chain(bookmarks::commands(lang).map(|(label, _)| label))
                .chain(["書籤尚未保存 重新啟動可能恢復舊紀錄 確定移除 新增或改名游標處的書籤 清空本檔 本次工作階段 循環跳轉 轉換或改址 本次書籤不移植 已從備份恢復書籤 可能是較早一代 無法確認或保存目的書籤 超界"])
                .chain([checksum::title(lang),"校驗 計算中 複製結果 無可計算資料 逐 Byte 加總取低 位 實算 略過 來源未就緒 重新取得選區"])
                .chain([array_label(lang),inspection::title(lang),"工具 大端 小端 資料不足 含空缺 空文件 來源失效 讀取中 總量 省略 請重新選取 選區已變更 工作中 正在確認有效資料量 請改用匯出"])
                .chain(edit_labels(lang))
                .chain([memory_notice(lang),"未儲存 捨棄 取消 已移除較早的操作紀錄 覆寫失敗 ● 記憶體修改 請先擴大檔案，再覆寫 目前工作進行中 目前工作已完成 要求 還差 空檔 修改前 修改後 無原值 檔尾起點 游標起點 無法配置記憶體 無法返回設定 範圍刪除 調整檔案大小 裁切 擴充 請先處理原設定"])
                .chain(["比較 選擇比較檔案 選擇文件 開始比較 交換 返回編輯 上一段差異 下一段差異 差異清單 切換排列 比較僅供唯讀 來源失效，請關閉再開 重新比較 可見資料與比較結果矛盾 關閉來源也會關閉比較 開啟其他檔案 等待後比較 取消目前，再比較 比較搜尋 未定位差異 絕對位址 基址 有效資料 跨度 讀取比較側"])
                .chain([edit_dialog::hex_shift_warning(lang), "後段位址 +1 / Following addresses +1", "Operation length", "No movement", "Shifted last address"])
                .chain(unit_options(lang).map(|(_, text)|text))
                .chain(theme_options(lang).map(|(_, text)|text))
                .chain(["一般模式 獨立設定模式 獨立設定 無法確認獨立設定旗標 設定、最近開啟紀錄與書籤存放在程式旁的 config 資料夾。 最近開啟紀錄未能保存，本次仍可正常使用。 視窗配置與使用紀錄的變更僅本次有效。 只更新本次清單，重新啟動後可能再次顯示舊紀錄。"])
                .chain(["取代 HEX 收起取代 搜尋格式 取代格式 搜尋與取代的位元組數必須相同 請先定位一筆 預覽全部取代 全部取代 段數 內容相同 省略 目前記憶體內容 首尾跨度 取代失敗 固定選區 全檔 格線插入 本次等長覆寫，後段位址不移動 位址範圍、空缺與起始記錄不變", "結果已更新，請重新選頁 搜尋已變更，請重新搜尋 找到，未定位 記錄 大量修改 寫入剪貼簿 復原或重做 匯入或貼上 語言 跟隨系統 繁體中文 僅本次使用，重新啟動後跟隨系統 開啟選項 選擇檔案 測試 甲目錄 乙目錄 讀取範圍 錯誤 無效 終點 長度 等候 核對 撤回 無法取得 ／—·…×～"]) {
                assert!(f.has_glyphs(&ui,label),"{label}");
            }
            }
let mono=FontId::monospace(14.0);
            let width=f.glyph_width(&mono,'0');
            for byte in b' '..=b'~' {
                let ch=char::from(byte);
                assert!(f.has_glyph(&mono,ch));
                assert!((f.glyph_width(&mono,ch)-width).abs()<0.001);
            }
        });
    }
    #[test]
    fn actual_key_events_respect_modal_and_repeat_routing() {
        let temp = crate::workspace::tests::Temp::new();
        let dir = &temp.0;
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        for (name, data) in [("a.bin", vec![1; 18]), ("b.bin", vec![2; 18])] {
            let path = dir.join(name);
            std::fs::write(&path, data).unwrap();
            app.ws
                .launch_open(OpenRequest::new(path, OpenOptions::default()), &ctx);
            let max = std::time::Instant::now() + Duration::from_secs(5);
            while app.ws.opening() {
                app.ws.poll(&ctx);
                assert!(std::time::Instant::now() < max);
                thread::yield_now()
            }
        }
        let original = app.ws.active.unwrap();
        let key = |key, modifiers, repeat| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat,
            modifiers,
        };
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let run = |app: &mut App, mut events: Vec<egui::Event>| {
            let releases: Vec<_> = events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        physical_key,
                        modifiers,
                        ..
                    } => Some(egui::Event::Key {
                        key: *key,
                        physical_key: *physical_key,
                        pressed: false,
                        repeat: false,
                        modifiers: *modifiers,
                    }),
                    _ => None,
                })
                .collect();
            events.extend(releases);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.memory_mut(|m| m.request_focus(grid::grid_id()));
                    app.keys(ui.ctx())
                },
            );
            output.textures_delta.clear();
        };
        run(&mut app, vec![key(Key::G, ctrl, false)]);
        assert!(app.number.is_some());
        run(
            &mut app,
            vec![
                key(Key::W, ctrl, false),
                key(Key::Tab, ctrl, false),
                key(Key::A, ctrl, false),
            ],
        );
        assert_eq!(app.ws.tabs.len(), 2);
        assert_eq!(app.ws.active, Some(original));
        app.number = None;
        run(&mut app, vec![key(Key::Tab, ctrl, false)]);
        assert_ne!(app.ws.active, Some(original));
        run(
            &mut app,
            vec![key(Key::W, ctrl, false), key(Key::W, ctrl, true)],
        );
        assert_eq!(app.ws.tabs.len(), 1);
        assert_eq!(app.ws.active, Some(original));
        let before = app.ws.active_tab().unwrap().position.selection;
        run(
            &mut app,
            vec![
                egui::Event::Paste("AA".into()),
                egui::Event::Text("FF".into()),
                key(Key::Delete, Modifiers::NONE, false),
            ],
        );
        assert_eq!(app.ws.active_tab().unwrap().position.selection, before);
        assert_eq!(std::fs::read(dir.join("b.bin")).unwrap(), vec![2; 18]);
        app.ws.request_close(Close::All);
    }

    #[test]
    fn keyboard_context_survives_frames_and_escape_releases_shortcuts() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        let temp = crate::workspace::tests::Temp::new();
        let path = temp.0.join("data.bin");
        std::fs::write(&path, b"abcd").unwrap();
        app.ws
            .launch_open(OpenRequest::new(path, OpenOptions::default()), &ctx);
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while app.ws.opening() {
            app.ws.poll(&ctx);
            assert!(std::time::Instant::now() < end);
        }
        let key = |key, modifiers, repeat| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat,
            modifiers,
        };
        let frame = |app: &mut App, input: Vec<egui::Event>| {
            let force_grid_focus = input.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: Key::ArrowLeft,
                        ..
                    }
                )
            });
            let mut events = Vec::new();
            for event in input {
                let egui::Event::Key {
                    key,
                    modifiers,
                    repeat,
                    ..
                } = event
                else {
                    events.push(event);
                    continue;
                };
                events.push(egui::Event::Key {
                    key,
                    modifiers,
                    repeat,
                    pressed: true,
                    physical_key: Some(key),
                });
                events.push(egui::Event::Key {
                    key,
                    modifiers,
                    repeat: false,
                    pressed: false,
                    physical_key: Some(key),
                });
            }
            let mut shown = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000., 600.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    // Independent focus re-acquisition reproduces the exact
                    // captured-Escape regression. The ordinary path below
                    // instead lets egui manage focus naturally.
                    if force_grid_focus {
                        ui.memory_mut(|m| m.request_focus(grid::grid_id()));
                    }
                    app.keys(ui.ctx());
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(600., 350.), egui::Sense::hover());
                    let response =
                        ui.interact(rect, grid::grid_id(), egui::Sense::click_and_drag());
                    if std::mem::take(&mut app.focus_grid) {
                        response.request_focus();
                    }
                    shown = App::show_context_menu(
                        Lang::En,
                        &response,
                        std::mem::take(&mut app.keyboard_menu).then_some(response.rect.center()),
                        &mut app.keyboard_anchor,
                        Cell::Data(0),
                        false,
                        (Ok(()), None, None, None),
                    )
                    .1;
                },
            );
            output.textures_delta.clear();
            shown
        };
        app.focus_grid = true;
        frame(&mut app, vec![]);
        frame(&mut app, vec![]);
        for (k, mods) in [
            (
                Key::F10,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            (Key::Menu, Modifiers::NONE),
        ] {
            app.ws.active_tab_mut().unwrap().position.all(1);
            let original = app.ws.active_tab().unwrap().position.selection;
            assert!(frame(&mut app, vec![key(k, mods, false)]));
            assert!(frame(&mut app, vec![]));
            assert!(frame(&mut app, vec![]));
            let mut dismiss = vec![key(Key::Escape, Modifiers::NONE, false)];
            if k == Key::F10 {
                dismiss.push(key(Key::ArrowLeft, Modifiers::NONE, false));
            }
            assert!(!frame(&mut app, dismiss));
            assert!(!egui::Popup::is_any_open(&ctx));
            assert_eq!(app.ws.active_tab().unwrap().position.selection, original);
            assert!(!frame(
                &mut app,
                vec![key(Key::Escape, Modifiers::NONE, false)]
            ));
            assert_eq!(
                app.ws
                    .active_tab()
                    .unwrap()
                    .position
                    .selection
                    .unwrap()
                    .range()
                    .len(),
                1
            );
        }
        app.ws.active_tab_mut().unwrap().position.all(1);
        let before = app.ws.active_tab().unwrap().position.selection;
        let pos = egui::pos2(30.0, 30.0);
        let secondary = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Secondary,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut app,
            vec![egui::Event::PointerMoved(pos), secondary(true)],
        );
        assert!(frame(&mut app, vec![secondary(false)]));
        frame(&mut app, vec![key(Key::Escape, Modifiers::NONE, false)]);
        assert!(!egui::Popup::is_any_open(&ctx));
        assert_eq!(app.ws.active_tab().unwrap().position.selection, before);
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        frame(&mut app, vec![key(Key::O, ctrl, false)]);
        assert!(app.open_options.is_some());
    }

    #[test]
    fn picker_return_preserves_unanswered_format_and_waiting_request() {
        let dir = crate::workspace::tests::Temp::new();
        let a = dir.0.join("A.otp");
        let b = dir.0.join("B.fpga");
        std::fs::write(&a, b"A").unwrap();
        std::fs::write(&b, b"B").unwrap();
        let ctx = egui::Context::default();
        let mut app = App::empty(&ctx);
        let (send, recv) = std::sync::mpsc::channel();
        app.ws
            .launch_open(OpenRequest::new(a.clone(), OpenOptions::default()), &ctx);
        let chosen = b.clone();
        app.picker = Some(Picker {
            join: thread::spawn(move || {
                recv.recv().unwrap();
                Some(
                    OpenRequest::selected(chosen, OpenOptions::default())
                        .map_err(|e| Message::error(&e)),
                )
            }),
            ignored: false,
            native: true,
        });
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while app.ws.opening() {
            app.ws.poll(&ctx);
            assert!(std::time::Instant::now() < end);
        }
        send.send(()).unwrap();
        while app.picker.is_some() {
            app.poll_picker(&ctx);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(app.ws.format_prompt.as_ref().unwrap().path, a);
        assert_eq!(app.pending_open.as_ref().unwrap().path, b);
        app.ws.launch_open(app.pending_open.take().unwrap(), &ctx);
        assert_eq!(app.ws.queued.as_ref().unwrap().path, b);
        app.ws.answer_format(Some(Format::Binary), &ctx);
        while app.ws.opening() || app.ws.queued.is_some() {
            app.ws.poll(&ctx);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(app.ws.active_tab().unwrap().path, Some(a));
        assert_eq!(app.ws.format_prompt.as_ref().unwrap().path, b);
    }

    #[test]
    fn held_escape_keeps_grid_focus_without_replaying_selection_action() {
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        let d = crate::workspace::tests::Temp::new();
        let p = d.0.join("data.bin");
        std::fs::write(&p, b"abcdefgh").unwrap();
        app.ws
            .launch_open(OpenRequest::new(p, OpenOptions::default()), &ctx);
        let end = std::time::Instant::now() + Duration::from_secs(5);
        while app.ws.opening() {
            app.ws.poll(&ctx);
            assert!(std::time::Instant::now() < end)
        }
        let event = |key, pressed, repeat, modifiers| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat,
            modifiers,
        };
        let frame = |app: &mut App, events, focus_text: bool| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.keys(ui.ctx());
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(600., 350.), egui::Sense::hover());
                    let response = ui.interact(r, grid::grid_id(), egui::Sense::click_and_drag());
                    if std::mem::take(&mut app.focus_grid) {
                        response.request_focus();
                    }
                    App::show_context_menu(
                        Lang::En,
                        &response,
                        std::mem::take(&mut app.keyboard_menu).then_some(response.rect.center()),
                        &mut app.keyboard_anchor,
                        Cell::Data(0),
                        false,
                        (Ok(()), None, None, None),
                    );
                    if focus_text {
                        ui.memory_mut(|m| m.request_focus(Id::unique("test-text")));
                    }
                },
            );
            out.textures_delta.clear();
        };
        let plain = Modifiers::NONE;
        let press = |k, mods| vec![event(k, true, false, mods), event(k, false, false, mods)];
        let hold = |app: &mut App| {
            frame(app, vec![event(Key::Escape, true, false, plain)], false);
            for _ in 0..5 {
                frame(app, vec![event(Key::Escape, true, true, plain)], false);
            }
            frame(app, vec![event(Key::Escape, false, false, plain)], false);
        };
        app.focus_grid = true;
        frame(&mut app, vec![], false);
        frame(&mut app, vec![], false);
        for (k, mods) in [
            (Key::Menu, plain),
            (
                Key::F10,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
        ] {
            app.ws.active_tab_mut().unwrap().position.all(1);
            let original = app.ws.active_tab().unwrap().position.selection;
            frame(&mut app, press(k, mods), false);
            frame(&mut app, vec![], false);
            assert!(egui::Popup::is_any_open(&ctx));
            hold(&mut app);
            assert!(!egui::Popup::is_any_open(&ctx));
            assert_eq!(app.ws.active_tab().unwrap().position.selection, original);
            assert!(ctx.memory(|m| m.has_focus(grid::grid_id())));
            frame(&mut app, press(Key::Escape, plain), false);
            assert_eq!(
                app.ws
                    .active_tab()
                    .unwrap()
                    .position
                    .selection
                    .unwrap()
                    .range()
                    .len(),
                1
            );
            frame(&mut app, press(Key::ArrowLeft, plain), false);
            assert_eq!(
                app.ws
                    .active_tab()
                    .unwrap()
                    .position
                    .selection
                    .unwrap()
                    .cursor,
                6
            );
        }
        app.ws.active_tab_mut().unwrap().position.all(1);
        hold(&mut app);
        assert_eq!(
            app.ws
                .active_tab()
                .unwrap()
                .position
                .selection
                .unwrap()
                .range()
                .len(),
            1
        );
        frame(&mut app, press(Key::ArrowLeft, plain), false);
        assert_eq!(
            app.ws
                .active_tab()
                .unwrap()
                .position
                .selection
                .unwrap()
                .cursor,
            6
        );
        app.ws.active_tab_mut().unwrap().position.all(1);
        let original = app.ws.active_tab().unwrap().position.selection;
        // Repeated Escape during an IME composition or a modal remains local.
        frame(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "編".into(),
                active_range_chars: None,
            })],
            false,
        );
        hold(&mut app);
        assert_eq!(app.ws.active_tab().unwrap().position.selection, original);
        frame(
            &mut app,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: String::new(),
                active_range_chars: None,
            })],
            false,
        );
        app.open_options = Some(OpenOptions::default());
        app.focus_grid = false;
        hold(&mut app);
        assert_eq!(app.ws.active_tab().unwrap().position.selection, original);
        assert!(!app.focus_grid);
        app.open_options = None;
        frame(&mut app, vec![], true);
        hold(&mut app);
        assert_eq!(app.ws.active_tab().unwrap().position.selection, original);
        assert!(!ctx.memory(|m| m.has_focus(grid::grid_id())));
    }
    #[test]
    fn complete_frame_grid_focus_modal_repeat_and_slow_read_layout() {
        let temp = crate::workspace::tests::Temp::new();
        let path = temp.0.join("grid.bin");
        std::fs::write(&path, (0..=255u8).cycle().take(16384).collect::<Vec<_>>()).unwrap();
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        app.ws.launch_open(
            OpenRequest::selected(path, OpenOptions::default()).unwrap(),
            &ctx,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut tick = 0.;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            tick += 0.06;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000., 650.),
                    )),
                    time: Some(tick),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| app.frame(ui),
            );
            fn collect(shape: &egui::Shape, result: &mut Vec<String>) {
                match shape {
                    egui::Shape::Text(t) => result.push(t.galley.text().to_owned()),
                    egui::Shape::Vec(shapes) => {
                        for shape in shapes {
                            collect(shape, result)
                        }
                    }
                    _ => {}
                }
            }
            let mut text = Vec::new();
            for shape in &out.shapes {
                collect(&shape.shape, &mut text);
            }
            out.textures_delta.clear();
            text.join("\n")
        };
        while app.ws.opening() || app.ws.busy() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        frame(&mut app, vec![]);
        let rect = ctx.read_response(grid::grid_id()).unwrap().rect;
        let width = ctx
            .fonts_mut(|f| f.glyph_width(&FontId::monospace(14.), '0'))
            .max(7.);
        let p = egui::pos2(
            rect.left() + 10. * width + 12. + (2. * width + 6.) / 2.,
            rect.top() + 23. + 12.,
        );
        let click = |button, pressed| egui::Event::PointerButton {
            pos: p,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut app,
            vec![
                egui::Event::PointerMoved(p),
                click(egui::PointerButton::Primary, true),
            ],
        );
        frame(&mut app, vec![click(egui::PointerButton::Primary, false)]);
        let event = |key, pressed, repeat, modifiers| egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat,
            modifiers,
        };
        let press = |key, modifiers| {
            vec![
                event(key, true, false, modifiers),
                event(key, false, false, modifiers),
            ]
        };
        for expected in [1, 2, 3] {
            frame(&mut app, press(Key::ArrowRight, Modifiers::NONE));
            assert_eq!(
                app.ws
                    .active_tab()
                    .unwrap()
                    .position
                    .selection
                    .unwrap()
                    .cursor,
                expected
            );
            assert!(ctx.memory(|m| m.has_focus(grid::grid_id())));
        }
        let ctrl = Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        frame(&mut app, press(Key::A, ctrl));
        let selection = app.ws.active_tab().unwrap().position.selection.unwrap();
        // Reposition view to beginning with the same selection; right-click in it.
        app.ws.active_tab_mut().unwrap().position.top = 0;
        frame(&mut app, vec![egui::Event::PointerMoved(p)]);
        frame(&mut app, vec![click(egui::PointerButton::Secondary, true)]);
        frame(&mut app, vec![click(egui::PointerButton::Secondary, false)]);
        assert!(egui::Popup::is_any_open(&ctx));
        frame(&mut app, press(Key::Escape, Modifiers::NONE));
        assert!(!egui::Popup::is_any_open(&ctx));
        assert_eq!(
            app.ws.active_tab().unwrap().position.selection,
            Some(selection)
        );
        frame(&mut app, press(Key::Escape, Modifiers::NONE));
        assert_eq!(
            app.ws
                .active_tab()
                .unwrap()
                .position
                .selection
                .unwrap()
                .range()
                .len(),
            1
        );
        frame(&mut app, press(Key::ArrowLeft, Modifiers::NONE));
        assert_eq!(
            app.ws
                .active_tab()
                .unwrap()
                .position
                .selection
                .unwrap()
                .cursor,
            selection.cursor - 1
        );
        // A held Escape cannot dismiss lower format prompt.
        let unknown = temp.0.join("B.otp");
        std::fs::write(&unknown, b"xyz").unwrap();
        app.ws.launch_open(
            OpenRequest::selected(unknown, OpenOptions::default()).unwrap(),
            &ctx,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.ws.opening() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
        }
        assert!(app.ws.format_prompt.is_some());
        app.ws.request_close(Close::Exit);
        frame(&mut app, vec![]);
        assert!(app.ws.close_prompt.is_some());
        frame(
            &mut app,
            vec![event(Key::Escape, true, false, Modifiers::NONE)],
        );
        assert!(app.ws.close_prompt.is_none());
        for _ in 0..5 {
            frame(
                &mut app,
                vec![event(Key::Escape, true, true, Modifiers::NONE)],
            );
        }
        assert!(app.ws.format_prompt.is_some());
        frame(
            &mut app,
            vec![event(Key::Escape, false, false, Modifiers::NONE)],
        );
        frame(&mut app, press(Key::Escape, Modifiers::NONE));
        assert!(app.ws.format_prompt.is_none());
        // Controlled read after the delayed-progress threshold. Grid height
        // and request remain stable when progress/notice/error rows appear.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.ws.busy() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
        }
        let rows = app.ws.active_tab().unwrap().visible_rows;
        app.ws.notice = None;
        let (release, cancelled) = app.ws.hold_visible_read_for_test(&ctx);
        let mut saw_progress = false;
        for _ in 0..6 {
            let text = frame(&mut app, vec![]);
            saw_progress |= text.contains("Reading");
            assert_eq!(app.ws.active_tab().unwrap().visible_rows, rows);
        }
        let was_cancelled = cancelled();
        release.send(()).unwrap();
        assert!(saw_progress);
        assert!(!was_cancelled);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.ws.busy() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
        }
        frame(&mut app, vec![]);
        assert_eq!(app.ws.active_tab().unwrap().visible_rows, rows);
        assert!(!app.ws.busy());
    }
    #[test]
    fn same_frame_open_failure_is_visible_and_exit_waits_for_acknowledgement() {
        let temp = crate::workspace::tests::Temp::new();
        let bad = temp.0.join("bad.hex");
        let good = temp.0.join("next.bin");
        std::fs::write(&bad, b":bad\n").unwrap();
        std::fs::write(&good, b"ABC").unwrap();
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        app.ws.launch_open(
            OpenRequest::selected(bad, OpenOptions::default()).unwrap(),
            &ctx,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !app.ws.opening_finished_for_test() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        app.picker = Some(Picker {
            join: thread::spawn(move || {
                Some(
                    OpenRequest::selected(good, OpenOptions::default())
                        .map_err(|e| Message::error(&e)),
                )
            }),
            ignored: false,
            native: true,
        });
        while !app.picker.as_ref().unwrap().join.is_finished() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        let run = |app: &mut App, close: bool| {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 650.),
                )),
                ..Default::default()
            };
            if close {
                raw.viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .events
                    .push(egui::ViewportEvent::Close);
            }
            let mut out = ctx.run_ui(raw, |ui| app.frame(ui));
            out.textures_delta.clear();
            out
        };
        run(&mut app, false);
        assert!(app.picker.is_none());
        assert!(
            app.ws
                .failure
                .as_ref()
                .unwrap()
                .get(Lang::En)
                .contains("bad.hex")
        );
        while app.ws.opening() {
            run(&mut app, false);
            assert!(std::time::Instant::now() < deadline);
        }
        assert_eq!(
            app.ws.active_tab().unwrap().name().get(Lang::En),
            "next.bin"
        );
        let out = run(&mut app, false);
        assert!(out.shapes.iter().any(
            |s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().contains("bad.hex"))
        ));
        // Genuine error at the end of shutdown cannot be dismissed by a
        // repeated OS close event before the acknowledgement is rendered.
        app.ws.exit_ready = true;
        app.ws.exit_failure = app.ws.failure.clone();
        let out = run(&mut app, true);
        let commands = &out.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!commands.contains(&egui::ViewportCommand::Close));
        let out = run(&mut app, false);
        assert!(
            !out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::Close)
        );
        fn contains_error(shape: &egui::Shape) -> bool {
            match shape {
                egui::Shape::Text(t) => t.galley.text().contains("Work error"),
                egui::Shape::Vec(shapes) => shapes.iter().any(contains_error),
                _ => false,
            }
        }
        assert!(out.shapes.iter().any(|s| contains_error(&s.shape)));
        assert!(app.ws.exit_failure.is_some());
    }
    #[test]
    fn numeric_dialog_same_frame_collects_only_current_read_results() {
        use bineditor_tool_core::Error;
        use egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2};
        // (range mode, Apply vs Cancel, changed selection, response)
        let cases = [
            (true, true, true, Err(Error::Allocation { requested: 32 })),
            (true, true, true, Ok(Some(0xee))),
            (false, true, true, Err(Error::Allocation { requested: 32 })),
            (false, true, true, Ok(Some(0xee))),
            (true, true, true, Err(Error::Cancelled)),
            (true, true, true, Err(Error::SourceChanged)),
            (
                false,
                true,
                true,
                Err(Error::SourceCheck(
                    std::io::ErrorKind::PermissionDenied.into(),
                )),
            ),
            (true, true, false, Err(Error::Allocation { requested: 32 })),
            (true, false, true, Err(Error::Allocation { requested: 32 })),
            (true, true, false, Ok(None)),
            (true, false, true, Ok(None)),
        ];
        for (range, apply, changed, result) in cases {
            let invalid = matches!(result, Err(Error::SourceChanged | Error::SourceCheck(_)));
            let current_error = (!apply || !changed) && result.is_err();
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            let mut a = App::empty(&ctx);
            let temp = crate::workspace::tests::Temp::new();
            let path = temp.0.join("sparse.hex");
            std::fs::write(&path, b":01000100AB53\n:01000400CD2E\n:00000001FF\n").unwrap();
            a.ws.launch_open(
                OpenRequest::selected(
                    path,
                    OpenOptions {
                        read_only: true,
                        ..Default::default()
                    },
                )
                .unwrap(),
                &ctx,
            );
            let mut time = 0.;
            let mut frame = |a: &mut App, events: Vec<Event>| {
                time += 0.1;
                let mut out = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 650.))),
                        time: Some(time),
                        focused: true,
                        events,
                        ..Default::default()
                    },
                    |ui| a.frame(ui),
                );
                out.textures_delta.clear();
                out
            };
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            frame(&mut a, vec![]);
            while a.ws.busy()
                || a.ws
                    .active_tab()
                    .is_none_or(|t| t.cell(1) != Cell::Data(0xab))
            {
                frame(&mut a, vec![]);
                assert!(std::time::Instant::now() < deadline);
                thread::yield_now();
            }
            let old = ByteRange::inclusive(2, 3).unwrap();
            let rows = a.ws.active_tab().unwrap().visible_rows;
            a.ws.active_tab_mut()
                .unwrap()
                .position
                .choose_range(old, rows);
            let release = a.ws.hold_count_result_for_test(&ctx, result, !apply);
            a.number = NumberDialog::new(a.ws.active_tab().unwrap(), range);
            let dialog = a.number.as_mut().unwrap();
            if changed {
                dialog.start = "1".into();
                if range {
                    dialog.end = "4".into();
                }
            }
            let mut out = frame(&mut a, vec![]);
            for _ in 0..3 {
                out = frame(&mut a, vec![]);
            }
            let label = if apply { "Apply" } else { "Cancel" };
            let matches = find_texts(&out, label);
            if !apply {
                // Force the progress Cancel and modal Cancel to coexist,
                // independent of scheduler speed. Last-painted is the modal
                // foreground action, not the blocked progress control.
                assert_eq!(matches.len(), 2);
            }
            let pos = matches.last().copied().expect("numeric dialog action");
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(&mut a, vec![Event::PointerMoved(pos), button(true)]);
            release.send(()).unwrap();
            while !a.ws.reading_finished_for_test() {
                assert!(std::time::Instant::now() < deadline);
                thread::yield_now();
            }
            frame(&mut a, vec![button(false)]);
            assert!(a.number.is_none());
            let expected = if apply && changed {
                ByteRange::inclusive(1, if range { 4 } else { 1 }).unwrap()
            } else {
                old
            };
            let t = a.ws.active_tab().unwrap();
            assert_eq!(t.position.selection.unwrap().range(), expected);
            assert_eq!(t.invalid, invalid);
            assert_eq!(t.error.is_some(), current_error || invalid);
            if invalid || current_error {
                assert_eq!(t.cell(1), Cell::Unavailable);
            } else {
                assert_eq!(t.cell(1), Cell::Data(0xab));
                assert_eq!(t.cell(4), Cell::Data(0xcd));
                let expected_count = if apply && changed {
                    if range { 2 } else { 1 }
                } else {
                    0
                };
                while a.ws.busy() || a.ws.active_tab().unwrap().selection_defined().is_none() {
                    frame(&mut a, vec![]);
                    assert!(std::time::Instant::now() < deadline);
                    thread::yield_now();
                }
                assert_eq!(
                    a.ws.active_tab().unwrap().selection_defined(),
                    Some(expected_count)
                );
            }
        }
    }
    #[test]
    fn range_widening_uses_dialog_input_and_confirms_only_implicit_expansion() {
        use egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2};
        let cases = [
            (0, 9, 3, 6, 2, 7, AddressUnit::TwoBytes, true, false),
            (0, 0, 2, 5, 2, 5, AddressUnit::TwoBytes, false, false),
            (3, 6, 3, 6, 2, 7, AddressUnit::TwoBytes, true, true),
            (0, 9, 9, 9, 8, 9, AddressUnit::FourBytes, true, false),
            (0, 9, 0, 9, 0, 9, AddressUnit::FourBytes, false, false),
        ];
        for (a, z, start, end, want_a, want_z, unit, confirm, cancel) in cases {
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            let mut app = App::empty(&ctx);
            let temp = crate::workspace::tests::Temp::new();
            let path = temp.0.join("range.bin");
            std::fs::write(&path, b"0123456789").unwrap();
            app.ws.launch_open(
                OpenRequest::selected(path, OpenOptions::default()).unwrap(),
                &ctx,
            );
            let frame = |app: &mut App, events: Vec<Event>| {
                let mut out = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 650.))),
                        focused: true,
                        events,
                        ..Default::default()
                    },
                    |ui| app.frame(ui),
                );
                out.textures_delta.clear();
                out
            };
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            frame(&mut app, vec![]);
            while app.ws.busy() || app.ws.active_tab().is_none() {
                frame(&mut app, vec![]);
                assert!(std::time::Instant::now() < deadline);
                thread::yield_now();
            }
            let original = ByteRange::inclusive(a, z).unwrap();
            let expected = ByteRange::inclusive(want_a, want_z).unwrap();
            let t = app.ws.active_tab_mut().unwrap();
            t.position.unit = unit;
            t.position.choose_range(original, t.visible_rows);
            app.number = NumberDialog::new(t, true);
            let d = app.number.as_mut().unwrap();
            d.start = format!("{start:X}");
            d.end = format!("{end:X}");
            let click = |app: &mut App, label: &str| {
                let mut out = frame(app, vec![]);
                for _ in 0..3 {
                    out = frame(app, vec![]);
                }
                let pos = find_text(&out, label).unwrap_or_else(|| panic!("missing {label}"));
                let event = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                frame(app, vec![Event::PointerMoved(pos), event(true)]);
                frame(app, vec![event(false)])
            };
            click(&mut app, "Display address");
            let d = app.number.as_ref().unwrap();
            assert_eq!(d.calculate().unwrap(), expected);
            assert_eq!(
                d.expansion_before(expected),
                confirm.then(|| ByteRange::inclusive(start, end).unwrap())
            );
            click(&mut app, "Apply");
            if confirm {
                assert_eq!(
                    app.ws
                        .active_tab()
                        .unwrap()
                        .position
                        .selection
                        .unwrap()
                        .range(),
                    original
                );
                assert_eq!(app.number.as_ref().unwrap().confirm, Some(expected));
                // Changing numeric formatting must not bypass pending consent.
                click(&mut app, "DEC");
                assert!(app.number.as_ref().unwrap().confirm.is_none());
                assert_eq!(app.number.as_ref().unwrap().calculate().unwrap(), expected);
                click(&mut app, "Apply");
                click(
                    &mut app,
                    if cancel {
                        "Cancel"
                    } else {
                        "Confirm expansion"
                    },
                );
            }
            assert!(app.number.is_none());
            assert_eq!(
                app.ws
                    .active_tab()
                    .unwrap()
                    .position
                    .selection
                    .unwrap()
                    .range(),
                if cancel { original } else { expected }
            );
        }

        // A meaningful edit of display-group input establishes a new explicit
        // range; a text-only equivalent edit clears consent but not the preview.
        let mut d = NumberDialog {
            id: 1,
            core: None,
            unit: AddressUnit::TwoBytes,
            bounds: ByteRange::new(0, 10).unwrap(),
            original: ByteRange::inclusive(0, 9).unwrap(),
            range: true,
            radix: Radix::Hex,
            mode: AddressMode::Display,
            span: SpanMode::End,
            start: "1".into(),
            end: "3".into(),
            confirm: Some(ByteRange::inclusive(2, 7).unwrap()),
            expansion: Some((
                ByteRange::inclusive(3, 6).unwrap(),
                ByteRange::inclusive(2, 7).unwrap(),
            )),
            compare_origin: None,
        };
        d.start = "01".into();
        d.reset_confirmation();
        assert!(d.confirm.is_none());
        assert_eq!(
            d.expansion_before(d.calculate().unwrap()),
            Some(ByteRange::inclusive(3, 6).unwrap())
        );
        d.start = "2".into();
        d.reset_confirmation();
        assert!(d.expansion.is_none());
        assert_eq!(d.calculate().unwrap(), ByteRange::inclusive(4, 7).unwrap());
    }

    #[test]
    fn close_while_picker_pending_presents_only_new_errors_before_exit() {
        use bineditor_tool_core::Error;
        use egui::{Event, PointerButton, Pos2, RawInput, Rect, Vec2, ViewportCommand};
        for (read_error, picker_result) in [
            (None, 0), // bad HEX + picker success
            (None, 1), // bad HEX + picker cancelled
            (Some(Error::SourceChanged), 0),
            (
                Some(Error::SourceCheck(
                    std::io::ErrorKind::PermissionDenied.into(),
                )),
                1,
            ),
            (Some(Error::Allocation { requested: 32 }), 2),
            (Some(Error::Cancelled), 1),
        ] {
            let ctx = egui::Context::default();
            configure_fonts(&ctx);
            let mut app = App::empty(&ctx);
            let temp = crate::workspace::tests::Temp::new();
            let good = temp.0.join("next.bin");
            std::fs::write(&good, b"ABC").unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let frame = |app: &mut App, close, events: Vec<Event>| {
                let mut raw = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 650.))),
                    focused: true,
                    events,
                    ..Default::default()
                };
                if close {
                    raw.viewports
                        .get_mut(&egui::ViewportId::ROOT)
                        .unwrap()
                        .events
                        .push(egui::ViewportEvent::Close);
                }
                let mut out = ctx.run_ui(raw, |ui| app.frame(ui));
                out.textures_delta.clear();
                out
            };
            let read = read_error.is_some();
            let genuine = !matches!(read_error, Some(Error::Cancelled));
            if let Some(error) = read_error {
                let path = temp.0.join("sparse.hex");
                std::fs::write(&path, b":01000100AB53\n:01000400CD2E\n:00000001FF\n").unwrap();
                app.ws.launch_open(
                    OpenRequest::selected(
                        path,
                        OpenOptions {
                            read_only: true,
                            ..Default::default()
                        },
                    )
                    .unwrap(),
                    &ctx,
                );
                frame(&mut app, false, vec![]);
                while app.ws.busy()
                    || app
                        .ws
                        .active_tab()
                        .is_none_or(|t| t.cell(1) != Cell::Data(0xab))
                {
                    frame(&mut app, false, vec![]);
                    assert!(std::time::Instant::now() < deadline);
                    thread::yield_now();
                }
                let t = app.ws.active_tab_mut().unwrap();
                t.position
                    .choose_range(ByteRange::inclusive(2, 3).unwrap(), t.visible_rows);
                let release = app.ws.hold_count_result_for_test(&ctx, Err(error), false);
                release.send(()).unwrap();
                while !app.ws.reading_finished_for_test() {
                    assert!(std::time::Instant::now() < deadline);
                    thread::yield_now();
                }
            } else {
                let bad = temp.0.join("bad.hex");
                std::fs::write(&bad, b":bad\n").unwrap();
                app.ws.launch_open(
                    OpenRequest::selected(bad, OpenOptions::default()).unwrap(),
                    &ctx,
                );
                while !app.ws.opening_finished_for_test() {
                    assert!(std::time::Instant::now() < deadline);
                    thread::yield_now();
                }
            }
            app.ws.record_failure("historical message".into());
            app.picker = Some(Picker {
                join: thread::spawn(move || match picker_result {
                    0 => Some(
                        OpenRequest::selected(good, OpenOptions::default())
                            .map_err(|e| Message::error(&e)),
                    ),
                    1 => None,
                    _ => Some(Err("picker failure".into())),
                }),
                ignored: false,
                native: true,
            });
            while !app.picker.as_ref().unwrap().join.is_finished() {
                assert!(std::time::Instant::now() < deadline);
                thread::yield_now();
            }
            let first = frame(&mut app, true, vec![]);
            assert!(
                first.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::CancelClose)
            );
            assert!(app.picker.is_none());
            assert!(app.ws.exit_ready && app.ws.tabs.is_empty());
            let second = frame(&mut app, true, vec![]);
            let should_ack = genuine || picker_result == 2;
            assert_eq!(
                !second.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&ViewportCommand::Close),
                should_ack
            );
            if should_ack {
                let errors = app
                    .ws
                    .exit_failure
                    .as_ref()
                    .map(|m| m.get(Lang::En))
                    .unwrap();
                assert!(errors.contains(if read { "Read failed" } else { "bad.hex" }));
                assert!(!errors.contains("historical message"));
                assert_eq!(errors.contains("picker failure"), picker_result == 2);
                let mut out = frame(&mut app, false, vec![]);
                for _ in 0..3 {
                    out = frame(&mut app, false, vec![]);
                }
                let pos = find_text(&out, "Exit").unwrap();
                let event = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                frame(&mut app, false, vec![Event::PointerMoved(pos), event(true)]);
                let last = frame(&mut app, false, vec![event(false)]);
                assert!(
                    last.viewport_output[&egui::ViewportId::ROOT]
                        .commands
                        .contains(&ViewportCommand::Close)
                );
                assert!(app.ws.exit_failure.is_none());
            } else {
                assert!(app.ws.exit_failure.is_none());
                assert_eq!(
                    app.ws.failure.as_ref().map(|m| m.get(Lang::En)),
                    Some("historical message")
                );
            }
        }
    }
    #[test]
    fn context_select_all_keeps_grid_and_status_in_the_same_presented_frame() {
        use egui::{Color32, Event, PointerButton, RawInput, Rect, Vec2};
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut app = App::empty(&ctx);
        let temp = crate::workspace::tests::Temp::new();
        let path = temp.0.join("context.bin");
        std::fs::write(&path, vec![0xAA; 512]).unwrap();
        app.ws.launch_open(
            OpenRequest::selected(path, OpenOptions::default()).unwrap(),
            &ctx,
        );
        let mut tick = 0.;
        let mut frame = |app: &mut App, events: Vec<Event>| {
            tick += 0.08;
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(680., 440.))),
                    time: Some(tick),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| app.frame(ui),
            );
            out.textures_delta.clear();
            out
        };
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        frame(&mut app, vec![]);
        while app.ws.busy() || app.ws.active_tab().is_none() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        frame(&mut app, vec![]);
        let rect = ctx.read_response(grid::grid_id()).unwrap().rect;
        let width = ctx
            .fonts_mut(|f| f.glyph_width(&FontId::monospace(14.), '0'))
            .max(7.);
        let p = egui::pos2(
            rect.left() + 10. * width + 12. + (2. * width + 6.) / 2.,
            rect.top() + 35.,
        );
        let button = |pos, button, pressed| Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &mut app,
            vec![
                Event::PointerMoved(p),
                button(p, PointerButton::Secondary, true),
            ],
        );
        let out = frame(&mut app, vec![button(p, PointerButton::Secondary, false)]);
        assert!(egui::Popup::is_any_open(&ctx));
        let menu = find_text(&out, command_labels(Lang::En)[6])
            .or_else(|| find_text(&frame(&mut app, vec![]), command_labels(Lang::En)[6]))
            .unwrap();
        frame(
            &mut app,
            vec![
                Event::PointerMoved(menu),
                button(menu, PointerButton::Primary, true),
            ],
        );
        let release = frame(&mut app, vec![button(menu, PointerButton::Primary, false)]);
        // Count actual painted selection cells and compare the status of every
        // presented frame, not only the model after clicking.
        fn highlights(shape: &egui::Shape) -> usize {
            match shape {
                egui::Shape::Rect(r)
                    if [
                        Color32::from_rgb(24, 105, 105),
                        Color32::from_rgb(140, 225, 217),
                    ]
                    .contains(&r.fill) =>
                {
                    1
                }
                egui::Shape::Vec(v) => v.iter().map(highlights).sum(),
                _ => 0,
            }
        }
        fn check(out: &egui::FullOutput) -> bool {
            let selected: usize = out.shapes.iter().map(|s| highlights(&s.shape)).sum();
            // 3B also displays total document length. Only the actual selection
            // status must match the painted selection cells.
            let all=out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().contains("Selection") && t.galley.text().contains("0x200 (512) addresses · 0x200 (512) Bytes")));
            assert_eq!(all, selected > 2, "grid/status mismatch: {selected}");
            all
        }
        check(&release);
        let next = frame(&mut app, vec![]);
        assert!(check(&next));
        assert_eq!(
            app.ws
                .active_tab()
                .unwrap()
                .position
                .selection
                .unwrap()
                .range()
                .len(),
            512
        );
        assert!(ctx.memory(|m| m.has_focus(grid::grid_id())));

        // An already parsed second file can be adopted at the end of the
        // click-release frame. The delayed context command belongs to the
        // old active document, and must never select the newly opened tab.
        let old_id = app.ws.active.unwrap();
        let t = app.ws.active_tab_mut().unwrap();
        t.position.choose(0, false, t.visible_rows);
        frame(&mut app, vec![]);
        while app.ws.busy() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        frame(
            &mut app,
            vec![
                Event::PointerMoved(p),
                button(p, PointerButton::Secondary, true),
            ],
        );
        let out = frame(&mut app, vec![button(p, PointerButton::Secondary, false)]);
        let menu = find_text(&out, command_labels(Lang::En)[6])
            .or_else(|| find_text(&frame(&mut app, vec![]), command_labels(Lang::En)[6]))
            .unwrap();
        frame(
            &mut app,
            vec![
                Event::PointerMoved(menu),
                button(menu, PointerButton::Primary, true),
            ],
        );
        let second = temp.0.join("second.bin");
        std::fs::write(&second, b"new document").unwrap();
        app.ws.launch_open(
            OpenRequest::selected(second, OpenOptions::default()).unwrap(),
            &ctx,
        );
        while !app.ws.opening_finished_for_test() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        app.ws.poll(&ctx); // authorize actual source acceptance worker
        while !app.ws.opening_finished_for_test() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        frame(&mut app, vec![button(menu, PointerButton::Primary, false)]);
        frame(&mut app, vec![]);
        assert_ne!(app.ws.active, Some(old_id));
        assert_eq!(
            app.ws
                .active_tab()
                .unwrap()
                .position
                .selection
                .unwrap()
                .range()
                .len(),
            1
        );
        assert_eq!(
            app.ws
                .tabs
                .iter()
                .find(|t| t.id == old_id)
                .unwrap()
                .position
                .selection
                .unwrap()
                .range()
                .len(),
            1
        );
        app.ws.switch(old_id);
        frame(&mut app, vec![]);
        while app.ws.busy() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }

        // A long failure history must not hide the Cancel button. Its painted
        // position is above the status row at wide and narrow widths.
        app.ws.failure = Some("synthetic error history\n".repeat(25).into());
        let rows = app.ws.active_tab().unwrap().visible_rows;
        let (release_read, cancelled) = app.ws.hold_visible_read_for_test(&ctx);
        // Keep the current layout so no genuine demand change occurs.
        let mut out = frame(&mut app, vec![]);
        for _ in 0..3 {
            out = frame(&mut app, vec![]);
        }
        let cancel = find_text(&out, "Cancel").unwrap();
        let selection = out
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains("Selection") => Some(t.pos),
                _ => None,
            })
            .unwrap();
        assert!(cancel.y < selection.y);
        assert_eq!(app.ws.active_tab().unwrap().visible_rows, rows);
        assert!(!cancelled());
        frame(
            &mut app,
            vec![
                Event::PointerMoved(cancel),
                button(cancel, PointerButton::Primary, true),
            ],
        );
        frame(
            &mut app,
            vec![button(cancel, PointerButton::Primary, false)],
        );
        assert!(cancelled());
        release_read.send(()).unwrap();
        while app.ws.busy() {
            frame(&mut app, vec![]);
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        assert_eq!(app.ws.active_tab().unwrap().visible_rows, rows);
    }
    // Independent disposable comparison-UI review. All files synthetic.
    fn re_ui_pair(n: usize) -> (EditUi, DocumentId, DocumentId) {
        let mut h = EditUi::new();
        let a = h.open("re-ui-a.bin", &vec![0; n * 2], false);
        let b_data = (0..n * 2)
            .map(|i| if i % 2 == 0 { 255 } else { 0 })
            .collect::<Vec<_>>();
        let b = h.open("re-ui-b.bin", &b_data, false);
        h.key(Key::M, EditUi::ctrl(), None);
        h.click("Start comparison");
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.comparison().unwrap().pair.ids, [b, a]);
        (h, a, b)
    }
    fn wait_reload_button(h: &mut EditUi, label: &str) {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while find_text(&h.frame(vec![]), label).is_none() {
            assert!(
                std::time::Instant::now() < end,
                "missing {label}: {:?}",
                h.app.ws.failure
            );
        }
        h.frame(vec![]);
    }
    #[test]
    fn search_results_during_source_check() {
        for capacity in [true, false] {
            let mut h = EditUi::new();
            let id = h.open("matches.bin", &[0x5a; 140], true);
            if capacity {
                h.app.ws.active_tab_mut().unwrap().permission = Permission::CapacityReadOnly;
            }
            wait_for_source_data(&mut h, |h| h.tab().cell(0) == Cell::Data(0x5a));
            h.key(Key::F, EditUi::ctrl(), None);
            h.frame(vec![egui::Event::Text("5A".into())]);
            h.frame(vec![]);
            h.click("List all");
            phase3b_wait(&mut h, |h| !h.app.ws.busy());
            h.frame(vec![]);
            let row = "0x3   (";
            let pos = status_readable_line(&h.frame(vec![]), row).unwrap();
            let more = find_text(&h.frame(vec![]), "More").unwrap();
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            h.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
            h.app.ws.hold_source_checks = true;
            h.frame_with_focus(vec![], false);
            h.frame(vec![button(false)]);
            assert!(h.tab().search.hit.is_none());
            let visible = status_readable_line(&h.frame(vec![]), row).is_some();
            status_click(&mut h, pos);
            eprintln!(
                "capacity={capacity} waiting visible={visible} hit={:?}",
                h.tab().search.hit
            );
            assert_eq!(h.tab().search.hit.is_none(), capacity);
            assert_ne!(visible, capacity);
            if capacity {
                let t = h.app.ws.active_tab_mut().unwrap();
                t.locate(ByteRange::from_len(3, 1).unwrap());
                assert!(t.search.hit.is_none());
                h.key(Key::F3, Modifiers::NONE, None);
                assert!(!h.app.ws.searching());
                status_click(&mut h, more);
                assert!(!h.app.ws.searching());
                assert_eq!(h.tab().search.list.as_ref().unwrap().offset, 0);
            }
            h.app.ws.hold_source_checks = false;
            phase3b_wait(&mut h, |h| h.tab().cell(0) == Cell::Data(0x5a));
            let pos = status_readable_line(&h.frame(vec![]), row).unwrap();
            status_click(&mut h, pos);
            assert_eq!(h.tab().search.hit.unwrap().start(), 3);
            h.click("More");
            phase3b_wait(&mut h, |h| !h.app.ws.busy());
            assert_eq!(h.tab().search.list.as_ref().unwrap().offset, 128);
            let old_row = status_readable_line(&h.frame(vec![]), "0x81   (").unwrap();
            let prior = h.tab().position.selection.map(|s| s.cursor);
            h.frame_with_focus(vec![], false);
            h.app.ws.hold_source_checks = true;
            std::fs::write(h.tab().path.as_ref().unwrap(), [0x91]).unwrap();
            h.frame(vec![]);
            status_click(&mut h, old_row);
            if capacity {
                assert_eq!(h.tab().position.selection.map(|s| s.cursor), prior);
            }
            h.app.ws.hold_source_checks = false;
            wait_reload_button(&mut h, "Reload");
            assert_eq!(h.tab().search.list.is_none(), capacity);
            h.click("Reload");
            phase3b_wait(&mut h, |h| h.tab().cell(0) == Cell::Data(0x91));
            assert_eq!(h.tab().id, id);
            assert_eq!(h.tab().cell(0), Cell::Data(0x91));
            assert!(h.tab().search.list.is_none() && h.tab().search.hit.is_none());
        }
    }
    #[test]
    fn external_focus_reload_back_and_retry() {
        for lang in [Lang::En, Lang::Zh] {
            let mut h = EditUi::new();
            let id = h.open("external.bin", &[0x10, 0x20], false);
            let old = h.tab().identity();
            h.click("10");
            h.typing(Key::A, "a");
            h.typing(Key::B, "b");
            assert!(h.tab().modified());
            h.app.preference = Preference::Fixed(lang);
            h.app.ws.set_language(lang);
            h.frame_with_focus(vec![], false);
            let p = h.temp.0.join("external.bin");
            std::fs::write(&p, [1, 2, 3]).unwrap();
            let button = lang.text("重新載入", "Reload");
            let keep = lang.text("保留目前內容", "Keep current content");
            wait_reload_button(&mut h, keep);
            assert!(h.app.external_prompt.is_some());
            assert_eq!(h.tab().cell(0), Cell::Data(0xab));
            h.key(Key::Enter, Modifiers::NONE, None);
            assert!(h.tab().modified());
            assert_eq!(std::fs::read(&p).unwrap(), [1, 2, 3]);
            assert!(
                h.app.external_prompt.is_none(),
                "Enter keeps unsaved content"
            );
            h.frame_with_focus(vec![], false);
            h.frame(vec![]);
            wait_reload_button(&mut h, button);
            assert!(
                h.app.external_prompt.is_none(),
                "same observation should not reopen"
            );
            eprintln!("before {lang:?} {:?}", h.tab().external_notice(lang));
            h.click(button);
            h.frame(vec![]);
            assert!(h.app.ws.reload_prompt.is_some());
            h.click(lang.text("返回", "Back"));
            assert_eq!(h.app.ws.history_summary().undo, 1);
            assert!(h.tab().modified());
            h.click(button);
            h.frame(vec![]);
            h.click(lang.text("捨棄修改並重載", "Discard and reload"));
            let end = std::time::Instant::now() + Duration::from_secs(10);
            while h.app.ws.opening() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < end)
            }
            assert_eq!(h.tab().id, id);
            assert_ne!(h.tab().identity(), old);
            assert_eq!(h.tab().cell(0), Cell::Data(1));
            assert!(!h.tab().modified());
            assert_eq!(h.app.ws.history_summary().steps, 0);
            eprintln!("after {lang:?} same tab {id} new bytes 01 02 03");
        }
    }
    #[test]
    fn external_notice_clean_narrow_new_revision_and_input_exclusion() {
        let mut h = EditUi::new();
        h.screen = egui::vec2(680., 440.);
        let id = h.open("changed.bin", &[0x12, 0x34], false);
        h.frame(vec![]);
        let pos = find_text(&h.frame(vec![]), "12").expect("visible original byte");
        let key = h.tab().external_notice_key();
        let path = h.tab().path.clone().unwrap();
        h.frame_with_focus(vec![], false);
        std::fs::write(&path, [0x51, 0x52, 0x53]).unwrap();
        wait_reload_button(&mut h, "Keep current content");
        let frame = h.frame(vec![]);
        assert!(h.app.external_prompt.is_some());
        assert!(
            status_texts(&frame)
                .iter()
                .any(|(text, rect, clip)| text == "12" && clip.expand(0.5).contains_rect(*rect)),
            "central grid remains painted"
        );
        status_click(&mut h, pos);
        h.typing(Key::A, "a");
        h.typing(Key::B, "b");
        assert_eq!(h.tab().cell(0), Cell::Data(0x12));
        assert!(!h.tab().modified());
        assert_eq!(h.app.ws.history_summary().undo, 0);
        #[derive(Debug)]
        struct Drop(std::path::PathBuf);
        impl egui::DroppedFile for Drop {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                panic!("foreground modal must not read dropped content")
            }
        }
        let dropped = h.temp.0.join("dropped.bin");
        std::fs::write(&dropped, [0x99]).unwrap();
        h.time += 0.04;
        let mut out = h.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, h.screen)),
                time: Some(h.time),
                focused: true,
                dropped_files: vec![std::sync::Arc::new(Drop(dropped))],
                ..Default::default()
            },
            |ui| h.app.frame(ui),
        );
        // Like EditUi::frame, the headless harness does not have a GPU
        // texture renderer; explicitly discard the collected texture deltas.
        out.textures_delta.clear();
        assert_eq!(h.app.ws.tabs.len(), 1);
        assert!(!h.app.ws.opening());
        assert!(h.app.external_prompt.is_some());
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(h.app.external_prompt.is_none());
        assert_ne!(h.tab().external_notice_key(), key);
        h.frame_with_focus(vec![], false);
        h.frame(vec![]);
        wait_reload_button(&mut h, "Reload");
        for _ in 0..5 {
            h.frame(vec![]);
            assert!(h.app.external_prompt.is_none(), "same observed source");
        }
        // A genuinely new disk observation must become a new decision.
        std::fs::write(&path, [0x61]).unwrap();
        h.app.ws.recheck(id, &h.ctx);
        wait_reload_button(&mut h, "Keep current content");
        h.click("Reload");
        phase3b_wait(&mut h, |h| h.tab().cell(0) == Cell::Data(0x61));
        assert_eq!(h.tab().id, id);
        assert_eq!(std::fs::read(path).unwrap(), [0x61]);
    }
    #[test]
    fn external_notice_waits_for_existing_modal_and_reports_missing() {
        let mut h = EditUi::new();
        let id = h.open("removed.bin", &[0x12, 0x34], false);
        h.key(Key::Comma, EditUi::ctrl(), None);
        assert!(h.app.preferences.draft.is_some());
        let path = h.tab().path.clone().unwrap();
        std::fs::remove_file(&path).unwrap();
        h.app.ws.recheck(id, &h.ctx);
        phase3b_wait(&mut h, |h| h.tab().external_notice(Lang::En).is_some());
        assert!(h.app.preferences.draft.is_some());
        assert!(h.app.external_prompt.is_none());
        h.key(Key::Escape, Modifiers::NONE, None);
        wait_reload_button(&mut h, "Keep current content");
        assert!(h.app.external_prompt.is_some());
        assert!(find_text(&h.frame(vec![]), "Reload").is_none());
        let x = find_texts(&h.frame(vec![]), "×")
            .last()
            .copied()
            .expect("notice close control");
        status_click(&mut h, x);
        assert!(h.app.external_prompt.is_none());
        assert_eq!(h.tab().cell(0), Cell::Data(0x12));
        assert!(!path.exists());
    }
    #[test]
    fn external_comparison_checks_both_sources() {
        let (mut h, a, b) = re_ui_pair(4);
        h.app.ws.leave_comparison();
        h.frame(vec![]);
        let p = h.temp.0.join("re-ui-a.bin");
        std::fs::rename(&p, h.temp.0.join("previous")).unwrap();
        std::fs::write(&p, [77]).unwrap();
        h.app.ws.enter_comparison();
        wait_reload_button(&mut h, "Show document");
        let t = h.app.ws.tabs.iter().find(|t| t.id == a).unwrap();
        assert!(t.external_notice(Lang::En).unwrap().contains("replaced"));
        assert_eq!(t.cell(0), Cell::Data(0));
        h.click("Show document");
        assert_eq!(h.app.ws.active, Some(a));
        h.app.ws.enter_comparison();
        h.frame_with_focus(vec![], false);
        std::fs::remove_file(h.temp.0.join("re-ui-b.bin")).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while h
            .app
            .ws
            .tabs
            .iter()
            .find(|t| t.id == b)
            .unwrap()
            .external_notice(Lang::En)
            .is_none()
        {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(find_texts(&h.frame(vec![]), "Show document").len(), 2);
        h.click("Show document");
        assert_eq!(h.app.ws.active, Some(b));
        eprintln!("comparison reentry B replaced, refocus A deleted");
    }
    #[test]
    fn external_comparison_narrow_scroll_and_recovery_sides() {
        let (mut h, a, b) = re_ui_pair(8);
        h.screen = egui::vec2(680., 440.);
        phase3b_wait(&mut h, |h| {
            h.app.ws.tabs.iter().all(|t| !t.external_notice_checking())
        });
        let names = ["re-ui-b.bin", "re-ui-a.bin"]; // comparison A, B
        assert_eq!(h.app.ws.visible_sources(), [b, a]);
        let path_a = h.temp.0.join(names[1]);
        let path_b = h.temp.0.join(names[0]);
        std::fs::write(&path_a, [1, 2, 3]).unwrap();
        std::fs::write(&path_b, [4, 5, 6]).unwrap();
        h.app.ws.recheck(a, &h.ctx);
        h.app.ws.recheck(b, &h.ctx);
        wait_reload_button(&mut h, "Keep current content");
        let out = h.frame(vec![]);
        assert!(h.app.external_prompt.is_some());

        // Take the actual scroll viewport from a fully visible button.
        // The second entry need not already be painted in a short window.
        let viewport = status_texts(&out)
            .iter()
            .find_map(|(text, r, clip)| {
                (text == "Show document" && clip.expand(0.5).contains_rect(*r)).then_some(*clip)
            })
            .expect("first comparison recovery action");
        let row_button = |out: &egui::FullOutput, name: &str| {
            let texts = status_texts(out);
            let row = texts
                .iter()
                .find(|(text, r, clip)| {
                    text == name
                        && viewport.expand(0.5).contains_rect(*r)
                        && clip.expand(0.5).contains_rect(*r)
                })?
                .1;
            let next = texts
                .iter()
                .filter(|(text, r, clip)| {
                    names.contains(&text.as_str())
                        && text != name
                        && r.top() > row.bottom()
                        && viewport.intersects(*r)
                        && clip.intersects(*r)
                })
                .map(|(_, r, _)| r.top())
                .fold(f32::INFINITY, f32::min);
            texts.iter().find_map(|(text, r, clip)| {
                (text == "Show document"
                    && r.top() > row.bottom()
                    && r.bottom() < next
                    && viewport.expand(0.5).contains_rect(*r)
                    && clip.expand(0.5).contains_rect(*r))
                .then_some(r.center())
            })
        };
        assert!(
            row_button(&out, names[0]).is_some(),
            "comparison A's own action"
        );
        let mut found_second = false;
        for _ in 0..8 {
            if row_button(&h.frame(vec![]), names[1]).is_some() {
                found_second = true;
                break;
            }
            h.frame(vec![
                egui::Event::PointerMoved(viewport.center()),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -75.),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        assert!(
            found_second,
            "comparison B's own action must be reachable by scrolling"
        );
        h.click("Keep current content");
        phase3b_wait(&mut h, |h| !h.app.ws.busy());
        assert!(h.app.ws.comparison_active());
        assert!(h.app.external_prompt.is_none());

        // Both side-specific return/check controls remain in the single
        // action row after Keep, and still target their own document.
        for side in [0, 1] {
            let out = h.frame(vec![]);
            let buttons: Vec<_> = status_texts(&out)
                .into_iter()
                .filter(|(s, _, _)| s == "Show document" || s == "Check again")
                .collect();
            assert_eq!(buttons.len(), 4, "two distinct sets of bottom controls");
            assert!(
                buttons
                    .iter()
                    .all(|(_, r, c)| c.expand(0.5).contains_rect(*r)),
                "fully visible recovery controls: {buttons:?}"
            );
            let mut points: Vec<_> = buttons
                .iter()
                .filter(|(s, _, _)| s == "Show document")
                .map(|(_, r, _)| r.center())
                .collect();
            points.sort_by(|a, b| a.x.total_cmp(&b.x));
            status_click(&mut h, points[side]);
            assert_eq!(h.app.ws.active, Some([b, a][side]));
            assert_eq!(h.tab().cell(0), Cell::Data([255, 0][side]));
            assert_eq!(std::fs::read(&path_a).unwrap(), [1, 2, 3]);
            assert_eq!(std::fs::read(&path_b).unwrap(), [4, 5, 6]);
            if side == 0 {
                h.app.ws.enter_comparison();
                phase3b_wait(&mut h, |h| {
                    !h.app.ws.busy() && h.app.ws.tabs.iter().all(|t| !t.external_notice_checking())
                });
                assert!(h.app.ws.comparison_active());
                assert!(h.app.external_prompt.is_none());
            }
        }
    }

    fn re_ui_press(h: &mut EditUi, label: &str) -> Pos2 {
        let pos = find_text(&h.frame(vec![]), label).unwrap_or_else(|| panic!("missing {label}"));
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            re_ui_button(pos, true),
        ]);
        pos
    }
    fn re_ui_button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }
    fn re_ui_key(key: Key, modifiers: Modifiers, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }
    #[test]
    fn re_ui_old_return_must_not_override_same_frame_cycle() {
        for reverse_order in [false, true] {
            let (mut h, a, b) = re_ui_pair(3);
            // Comparator last in tab strip, opened from b. Ctrl+Tab must cycle to a,
            // rather than processing a Return activation that began on an old frame.
            let pos = re_ui_press(&mut h, "Return to editing");
            let r = re_ui_button(pos, false);
            let k = re_ui_key(Key::Tab, EditUi::ctrl(), true);
            h.frame(if reverse_order {
                vec![r, k]
            } else {
                vec![k, r]
            });
            h.frame(vec![re_ui_key(Key::Tab, EditUi::ctrl(), false)]);
            eprintln!(
                "cycle reverse_order={reverse_order}: actual={:?} expected first={a} unexpected return={b}",
                h.app.ws.active
            );
            assert_eq!(h.app.ws.active, Some(a));
        }
    }
    #[test]
    fn re_ui_old_pick_must_not_override_same_frame_close() {
        for reverse_order in [false, true] {
            let (mut h, _, _) = re_ui_pair(3);
            let pos = re_ui_press(&mut h, "Choose files");
            let r = re_ui_button(pos, false);
            let k = re_ui_key(Key::W, EditUi::ctrl(), true);
            h.frame(if reverse_order {
                vec![r, k]
            } else {
                vec![k, r]
            });
            h.frame(vec![re_ui_key(Key::W, EditUi::ctrl(), false)]);
            eprintln!(
                "close reverse_order={reverse_order}: comparison={} pair_modal={}",
                h.app.ws.comparison().is_some(),
                h.app.comparison_ui.pair.is_some()
            );
            assert!(h.app.ws.comparison().is_none());
            assert!(h.app.comparison_ui.pair.is_none());
            assert_eq!(h.app.ws.tabs.len(), 2);
        }
    }
    #[test]
    fn re_ui_old_page_button_after_new_cross_page_navigation() {
        let (mut h, _, _) = re_ui_pair(401);
        h.app.ws.compare_locate(199); // ordinary row-selected rank at page boundary
        let id = h.app.ws.comparison().unwrap().page_id;
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(398));
        let pos = re_ui_press(&mut h, "Next page");
        // Press survives, keyboard navigation completes before releasing mouse.
        h.key(Key::F7, Modifiers::NONE, None);
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 200);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(400));
        h.frame(vec![re_ui_button(pos, false)]);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.active, Some(id));
        eprintln!(
            "old Next page release: shown page offset {}, cursor {:?}",
            h.app.ws.comparison().unwrap().shown_page().unwrap().0,
            h.app.ws.comparison().unwrap().view.cursor
        );
        assert_eq!(h.app.ws.comparison().unwrap().shown_page().unwrap().0, 200);
    }
    #[test]
    fn re_ui_stacked_narrow_both_grids_visible_with_list_open() {
        fn visible(out: &egui::FullOutput, label: &str) -> usize {
            fn inner(shape: &egui::Shape, clip: egui::Rect, label: &str) -> usize {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        usize::from(clip.contains(t.pos + t.galley.rect.center().to_vec2()))
                    }
                    egui::Shape::Vec(xs) => xs.iter().map(|s| inner(s, clip, label)).sum(),
                    _ => 0,
                }
            }
            out.shapes
                .iter()
                .map(|s| inner(&s.shape, s.clip_rect, label))
                .sum()
        }
        let (mut h, _, _) = re_ui_pair(3);
        h.screen = egui::vec2(680., 440.);
        h.frame(vec![]);
        let out = h.frame(vec![]);
        eprintln!(
            "narrow left/right grid FF={} 00={}",
            visible(&out, "FF"),
            visible(&out, "00")
        );
        h.click("Toggle layout");
        h.frame(vec![]);
        let out = h.frame(vec![]);
        assert!(h.app.ws.comparison().unwrap().view.stacked);
        let c = (visible(&out, "FF"), visible(&out, "00"));
        eprintln!(
            "narrow stacked FF={} 00={} Address={}",
            c.0,
            c.1,
            visible(&out, "00000000")
        );
        assert!(
            c.0 > 0 && c.1 > 0,
            "both comparison grids must display actual bytes when stacked in the supported narrow window"
        );
    }

    #[test]
    fn comparison_short_difference_list_can_scroll_to_last_row() {
        fn fully_visible(out: &egui::FullOutput, label: &str) -> bool {
            fn painted(shape: &egui::Shape, clip: egui::Rect, label: &str) -> bool {
                match shape {
                    egui::Shape::Text(t) => {
                        t.galley.text() == label
                            && clip.contains_rect(t.galley.rect.translate(t.pos.to_vec2()))
                    }
                    egui::Shape::Vec(xs) => xs.iter().any(|s| painted(s, clip, label)),
                    _ => false,
                }
            }
            out.shapes
                .iter()
                .any(|s| painted(&s.shape, s.clip_rect, label))
        }
        let mut h = EditUi::new();
        let a = h.open("list-a.bin", &[0; 40], false);
        let b = h.open(
            "list-b.bin",
            &(0..40)
                .map(|i| if i % 2 == 0 { 1 } else { 0 })
                .collect::<Vec<u8>>(),
            false,
        );
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &h.ctx,
            )
            .unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        h.screen = egui::vec2(680., 440.);
        h.app.ws.comparison.as_mut().unwrap().view.stacked = true;
        h.app.ws.comparison.as_mut().unwrap().view.unit = AddressUnit::FourBytes;
        assert!(h.app.ws.comparison().unwrap().list_open);
        h.frame(vec![]);
        let first = "1   0x0 – 0x0   1 B";
        let last = "20   0x26 – 0x26   1 B";
        let out = h.frame(vec![]);
        assert!(fully_visible(&out, first));
        let hover = find_text(&out, first).unwrap();
        for _ in 0..20 {
            let out = h.frame(vec![
                egui::Event::PointerMoved(hover),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -100.),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Unknown,
                },
            ]);
            if fully_visible(&out, last) {
                eprintln!("short list last segment fully visible");
                return;
            }
        }
        panic!("short difference list cannot scroll to complete last row");
    }

    #[test]
    fn comparison_high_addresses_leave_complete_error_rows_and_controls() {
        // Actual App frames: check complete painted text rows against clip,
        // not just label existence or a visible center pixel.
        fn rows(out: &egui::FullOutput, screen: egui::Rect, needle: &str, exact: bool) -> usize {
            fn count(shape: &egui::Shape, clip: egui::Rect, needle: &str, exact: bool) -> usize {
                match shape {
                    egui::Shape::Text(t) => t
                        .galley
                        .rows
                        .iter()
                        .filter(|row| {
                            let text: String = row.glyphs.iter().map(|g| g.chr).collect();
                            (if exact {
                                text == needle
                            } else {
                                text.contains(needle)
                            }) && clip.contains_rect(row.rect().translate(t.pos.to_vec2()))
                        })
                        .count(),
                    egui::Shape::Vec(xs) => xs.iter().map(|s| count(s, clip, needle, exact)).sum(),
                    _ => 0,
                }
            }
            out.shapes
                .iter()
                .map(|s| count(&s.shape, s.clip_rect.intersect(screen), needle, exact))
                .sum()
        }
        let mut h = EditUi::new();
        let a = h.open("high-A.bin", &[0x11, 0x22, 0x33], false);
        let b = h.open("high-B.bin", &[0x44, 0x55, 0x66], false);
        let base = u64::MAX - 3;
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [base, base],
                },
                &h.ctx,
            )
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < deadline);
        }
        let os = std::fs::File::open(h.temp.0.join("no-such-high.bin")).unwrap_err();
        let error = format!("Missing file: {os}");
        let cases = [
            (680., 440., Lang::En, true, AddressUnit::Byte),
            (680., 440., Lang::En, true, AddressUnit::TwoBytes),
            (680., 440., Lang::Zh, true, AddressUnit::FourBytes),
            (680., 440., Lang::Zh, false, AddressUnit::Byte),
            (1060., 640., Lang::En, false, AddressUnit::FourBytes),
            (1440., 900., Lang::Zh, true, AddressUnit::TwoBytes),
        ];
        for (width, height, lang, stacked, unit) in cases {
            h.screen = egui::vec2(width, height);
            h.app.preference = Preference::Fixed(lang);
            h.app.ws.set_language(lang);
            let c = h.app.ws.comparison.as_mut().unwrap();
            c.view.stacked = stacked;
            c.view.unit = unit;
            assert!(c.list_open);
            c.view.choose_range(ByteRange::new(base, u64::MAX).unwrap());
            h.app.ws.record_failure(error.clone().into());
            h.frame(vec![]);
            let out = h.frame(vec![]);
            let screen = egui::Rect::from_min_size(Pos2::ZERO, h.screen);
            let addr = format!("0x{:08X}", (base / 16 * 16) / unit.bytes());
            assert!(rows(&out, screen, &addr, true) >= 2);
            assert!(rows(&out, screen, "11", true) > 0);
            assert!(rows(&out, screen, "44", true) > 0);
            assert!(
                rows(&out, screen, &error, true) > 0,
                "error line clipped: {width} {height} {lang:?} {stacked} {unit:?}"
            );
            let dismiss = lang.text("清除訊息", "Dismiss message");
            assert!(rows(&out, screen, dismiss, true) > 0);
            let visible = h.app.ws.comparison().unwrap().view.visible_rows;
            h.click(dismiss);
            assert!(h.app.ws.failure.is_none());
            h.frame(vec![]);
            assert_eq!(h.app.ws.comparison().unwrap().view.visible_rows, visible);
            eprintln!(
                "N4 {width}x{height} {lang:?} stacked={stacked} {unit:?}: complete rows, true OS diagnosis and clear PASS"
            );
        }

        // Long diagnostics may wrap and scroll, but no line should be
        // permanently unreadable. Retain both independently recorded errors.
        h.screen = egui::vec2(680., 440.);
        h.app.preference = Preference::Fixed(Lang::En);
        h.app.ws.set_language(Lang::En);
        h.app.ws.comparison.as_mut().unwrap().view.stacked = true;
        h.app
            .ws
            .record_failure(format!("First: {os}\n{}", "Long diagnostic data ".repeat(120)).into());
        h.app.ws.record_failure(format!("Last: {os}").into());
        h.frame(vec![]);
        let screen = egui::Rect::from_min_size(Pos2::ZERO, h.screen);
        let initial = h.frame(vec![]);
        assert!(rows(&initial, screen, "First:", false) > 0);
        let mut last = false;
        for _ in 0..35 {
            let out = h.frame(vec![
                egui::Event::PointerMoved(Pos2::new(300., h.screen.y - 12.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -100.),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Unknown,
                },
            ]);
            if rows(&out, screen, "Last:", false) > 0 {
                last = true;
                break;
            }
        }
        assert!(last, "long diagnostics cannot be fully scrolled");
        h.click("Dismiss message");
        assert!(h.app.ws.failure.is_none());

        // A real held comparison worker with elapsed progress and a second
        // unrelated true OS diagnostic must retain both actions simultaneously.
        for lang in [Lang::En, Lang::Zh] {
            h.app.preference = Preference::Fixed(lang);
            h.app.ws.set_language(lang);
            h.app.ws.record_failure(error.clone().into());
            let release = h.app.ws.hold_comparison_progress_for_test(&h.ctx);
            h.frame(vec![]);
            let out = h.frame(vec![]);
            let cancel = lang.text("取消", "Cancel");
            let dismiss = lang.text("清除訊息", "Dismiss message");
            assert!(rows(&out, screen, cancel, true) > 0);
            assert!(rows(&out, screen, dismiss, true) > 0);
            assert!(rows(&out, screen, &error, true) > 0);
            h.click(cancel);
            assert!(h.app.ws.progress().is_some_and(|p| p.cancelling));
            assert!(h.app.ws.failure.is_some());
            release.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(8);
            while h.app.ws.busy() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < deadline);
            }
            assert!(h.app.ws.failure.is_some());
            h.click(dismiss);
            assert!(h.app.ws.failure.is_none());
            // Restore a successful comparison for the next independent test.
            h.app.ws.compare_retry(&h.ctx);
            while h.app.ws.busy() || !h.app.ws.compare_valid() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < deadline);
            }
        }
    }

    // R04: actual product frames, not a comparison-grid-only fixture. Check
    // complete text geometry against clip rectangles on both actual sides.
    #[test]
    fn comparison_both_panes_keep_readable_rows_in_supported_windows() {
        fn visible_rects(
            out: &egui::FullOutput,
            label: &str,
            screen: egui::Rect,
        ) -> Vec<egui::Rect> {
            fn inner(
                shape: &egui::Shape,
                clip: egui::Rect,
                label: &str,
                found: &mut Vec<egui::Rect>,
            ) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        let rect = t.galley.rect.translate(t.pos.to_vec2());
                        if clip.contains_rect(rect) {
                            found.push(rect);
                        }
                    }
                    egui::Shape::Vec(xs) => {
                        for s in xs {
                            inner(s, clip, label, found);
                        }
                    }
                    _ => {}
                }
            }
            let mut found = Vec::new();
            for s in &out.shapes {
                inner(&s.shape, s.clip_rect.intersect(screen), label, &mut found);
            }
            TOOLBAR_TARGETS.with(|targets| {
                found.extend(
                    targets
                        .borrow()
                        .iter()
                        .filter(|(name, r, clip)| {
                            name == label && clip.intersect(screen).contains_rect(*r)
                        })
                        .map(|(_, r, _)| *r),
                )
            });
            found
        }
        let mut h = EditUi::new();
        let a = h.open("r04-a.bin", &[0x41; 6], false);
        let b = h.open("r04-b.bin", &[0x42, 0x41, 0x42, 0x41, 0x42, 0x41], false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &h.ctx,
            )
            .unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        for size in [egui::vec2(680., 440.), egui::vec2(1060., 640.)] {
            h.screen = size;
            for stacked in [false, true] {
                if h.app.ws.comparison().unwrap().view.stacked != stacked {
                    h.click("Toggle layout");
                }
                assert_eq!(h.app.ws.comparison().unwrap().view.stacked, stacked);
                for list in [true, false] {
                    if h.app.ws.comparison().unwrap().list_open != list {
                        h.click("Difference list");
                    }
                    assert_eq!(h.app.ws.comparison().unwrap().list_open, list);
                    // Dispatch each layout/width after buttons and size have
                    // settled. The public unit control's geometry is shared;
                    // use direct display preference only to avoid searching
                    // ambiguous menu labels, not to bypass rendering.
                    for unit in [
                        AddressUnit::Byte,
                        AddressUnit::TwoBytes,
                        AddressUnit::FourBytes,
                    ] {
                        h.app.ws.comparison.as_mut().unwrap().view.unit = unit;
                        h.frame(vec![]);
                        let out = h.frame(vec![]);
                        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                        for label in [
                            "Return to editing",
                            "Choose files",
                            "Previous difference",
                            "Next difference",
                            "Toggle layout",
                            "Difference list",
                            "Find HEX",
                        ] {
                            assert!(
                                !visible_rects(&out, label, screen).is_empty(),
                                "clipped toolbar {label}, {size:?} {stacked} {list} {unit:?}"
                            );
                        }
                        if list {
                            assert!(
                                !visible_rects(&out, "Difference ranges", screen).is_empty(),
                                "clipped list header {size:?} {stacked} {unit:?}"
                            );
                            assert!(
                                !visible_rects(&out, "1   0x0 – 0x0   1 B", screen).is_empty(),
                                "clipped first list row {size:?} {stacked} {unit:?}"
                            );
                        }
                        let addr = visible_rects(&out, "0x00000000", screen);
                        let data_a = visible_rects(&out, "41", screen);
                        let data_b = visible_rects(&out, "42", screen);
                        // Actual pane discrimination: grid address origins must
                        // occupy two distinct columns or rows, and a unique right
                        // data byte must occupy the B pane's region.
                        assert!(
                            addr.len() >= 2,
                            "missing pane address: size={size:?} stacked={stacked} list={list} unit={unit:?} {addr:?}"
                        );
                        let first = &addr[0];
                        let second = addr
                            .iter()
                            .find(|rect| {
                                if stacked {
                                    (rect.min.y - first.min.y).abs() > 20.
                                } else {
                                    (rect.min.x - first.min.x).abs() > 20.
                                }
                            })
                            .expect("distinct aligned address row on both panes");
                        let split = if stacked {
                            (first.center().y + second.center().y) / 2.
                        } else {
                            (first.center().x + second.center().x) / 2.
                        };
                        let on_a = |r: &egui::Rect| {
                            if stacked {
                                r.center().y < split
                            } else {
                                r.center().x < split
                            }
                        };
                        // In left/right mode address origins are not the pane
                        // boundary: use the actual midpoint of the screen.
                        let on_a = |r: &egui::Rect| {
                            if stacked {
                                on_a(r)
                            } else {
                                r.center().x < size.x / 2.
                            }
                        };
                        assert!(
                            data_a.iter().any(on_a),
                            "A bytes clipped: {size:?} {stacked} {list} {unit:?}"
                        );
                        assert!(
                            data_b.iter().any(|r| !on_a(r)),
                            "B bytes clipped: {size:?} {stacked} {list} {unit:?}"
                        );
                        assert!(h.app.ws.comparison().unwrap().view.visible_rows > 0);
                        eprintln!(
                            "R04 size={size:?} stacked={stacked} list={list} unit={unit:?} full_addr={} full_A={} full_B={}",
                            addr.len(),
                            data_a.len(),
                            data_b.len()
                        );
                    }
                }
            }
        }
        // Narrow stacked control and status regression: real toolbar Find,
        // both summary rows, an OS diagnostic, and the visible clear control.
        h.screen = egui::vec2(680., 440.);
        h.app.ws.comparison.as_mut().unwrap().view.unit = AddressUnit::Byte;
        if !h.app.ws.comparison().unwrap().list_open {
            h.click("Difference list");
        }
        h.frame(vec![]);
        h.click("Find HEX");
        assert!(h.app.comparison_ui.search_open);
        h.key(Key::Escape, Modifiers::NONE, None);
        assert!(!h.app.comparison_ui.search_open);
        let error = format!(
            "Missing file: {}",
            std::fs::File::open(h.temp.0.join("no-such-r04.bin")).unwrap_err()
        );
        h.app.ws.record_failure(error.clone().into());
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.screen);
        for label in [
            "A · 0x0–0x0 · 1 B · Addresses 1 · Defined 1",
            "A · Read-only · 0x0+0 · Byte 0x0 (0) · A: 41 · B: 42 · No difference located",
            "Dismiss message",
            &error,
        ] {
            assert!(
                !visible_rects(&out, label, screen).is_empty(),
                "status clipped: {label}"
            );
        }
        h.click("Dismiss message");
        assert!(h.app.ws.failure.is_none());
        eprintln!("R04 narrow stacked Find activation and status/error dismissal PASS");
    }
    #[test]
    #[ignore = "two real capacity-sized paged inputs and disposable truncate; manual regression"]
    fn comparison_actual_focus_regain_verifies_offscreen_side_before_delivery() {
        for (changed_side, mutate) in [(0, true), (1, true), (1, false)] {
            let mut h = EditUi::new();
            let mut ids = [0; 2];
            let mut paths = [std::path::PathBuf::new(), std::path::PathBuf::new()];
            for side in 0..2 {
                let p = h.temp.0.join(format!("focus{side}.bin"));
                std::fs::File::create(&p)
                    .unwrap()
                    .set_len(bineditor_tool_core::EDIT_LIMIT + 1)
                    .unwrap();
                h.app
                    .ws
                    .launch_open(OpenRequest::new(p.clone(), OpenOptions::default()), &h.ctx);
                let end = std::time::Instant::now() + Duration::from_secs(10);
                while h.app.ws.opening() {
                    h.frame(vec![]);
                    assert!(std::time::Instant::now() < end);
                }
                ids[side] = h.app.ws.active.unwrap();
                paths[side] = p;
            }
            // One source is wholly outside the viewport of the other; verify
            // both sources after the real App's focus transition.
            let mut bases = [0; 2];
            bases[changed_side] = 0x2_0000_0000;
            h.app
                .ws
                .accept_pair(crate::workspace::Pair { ids, bases }, &h.ctx)
                .unwrap();
            let end = std::time::Instant::now() + Duration::from_secs(20);
            while h.app.ws.busy() || !h.app.ws.compare_valid() {
                h.frame(vec![]);
                assert!(std::time::Instant::now() < end);
            }
            h.app
                .ws
                .comparison
                .as_mut()
                .unwrap()
                .view
                .set_side(1 - changed_side);
            h.app.ws.comparison.as_mut().unwrap().view.position_at(0);
            h.frame(vec![]);
            h.frame_with_focus(vec![], false);
            for _ in 0..8 {
                h.frame_with_focus(vec![], false);
                assert!(
                    !h.app.ws.compare_valid(),
                    "read while unfocused prematurely authorized copy"
                );
                assert!(h.app.ws.copy_target().is_none());
            }
            if mutate {
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&paths[changed_side])
                    .unwrap()
                    .set_len(1)
                    .unwrap();
            }
            h.frame_with_focus(vec![], true);
            if mutate {
                assert!(
                    !h.app.ws.compare_valid(),
                    "old proof authorized result after actual focus regain"
                );
            }
            let end = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                h.frame_with_focus(vec![], true);
                if mutate {
                    assert!(!h.app.ws.compare_valid());
                    if h.app
                        .ws
                        .tabs
                        .iter()
                        .find(|t| t.id == ids[changed_side])
                        .unwrap()
                        .invalid
                    {
                        break;
                    }
                } else if h.app.ws.compare_valid() {
                    break;
                }
                assert!(
                    std::time::Instant::now() < end,
                    "fresh verification did not settle"
                );
            }
            assert!(
                !h.app
                    .ws
                    .tabs
                    .iter()
                    .find(|t| t.id == ids[1 - changed_side])
                    .unwrap()
                    .invalid
            );
            assert_eq!(
                h.app
                    .ws
                    .tabs
                    .iter()
                    .find(|t| t.id == ids[changed_side])
                    .unwrap()
                    .invalid,
                mutate
            );
        }
    }
    // Disposable Re tests for adjacent explicit UI requirements after R01–04.
    fn re_r2_ui_wait(h: &mut EditUi) {
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() || !h.app.ws.compare_valid() {
            h.frame(vec![]);
            assert!(
                std::time::Instant::now() < end,
                "comparison did not become valid"
            );
        }
        h.frame(vec![]);
    }
    fn re_r2_ui_full_labels(
        out: &egui::FullOutput,
        label: &str,
        screen: egui::Rect,
    ) -> Vec<egui::Rect> {
        fn inner(shape: &egui::Shape, clip: egui::Rect, label: &str, found: &mut Vec<egui::Rect>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    if clip.contains_rect(rect) {
                        found.push(rect);
                    }
                }
                egui::Shape::Vec(xs) => {
                    for s in xs {
                        inner(s, clip, label, found);
                    }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        for s in &out.shapes {
            inner(&s.shape, s.clip_rect.intersect(screen), label, &mut found);
        }
        found
    }
    #[test]
    fn re_r2_ui_narrow_high_u64_both_panes_and_error_reachable() {
        // U fixture, extended with both sides distinct so each pane is identifiable.
        let mut h = EditUi::new();
        let a = h.open("re-u-A.bin", &[0x11, 0x22, 0x33], false);
        let b = h.open("re-u-B.bin", &[0x44, 0x55, 0x66], false);
        let base = u64::MAX - 3;
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [base, base],
                },
                &h.ctx,
            )
            .unwrap();
        re_r2_ui_wait(&mut h);
        h.screen = egui::vec2(680., 440.);
        h.frame(vec![]);
        h.click("Toggle layout");
        assert!(h.app.ws.comparison().unwrap().view.stacked);
        assert!(h.app.ws.comparison().unwrap().list_open);
        for unit in [
            AddressUnit::Byte,
            AddressUnit::TwoBytes,
            AddressUnit::FourBytes,
        ] {
            h.app.ws.comparison.as_mut().unwrap().view.unit = unit;
            h.app
                .ws
                .comparison
                .as_mut()
                .unwrap()
                .view
                .choose_range(ByteRange::new(base, u64::MAX).unwrap());
            h.frame(vec![]);
            let out = h.frame(vec![]);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.screen);
            let label = format!("0x{:08X}", (base / 16 * 16) / unit.bytes());
            let rows = re_r2_ui_full_labels(&out, &label, screen);
            let actual_a = ["11", "22", "33"]
                .iter()
                .map(|x| re_r2_ui_full_labels(&out, x, screen).len())
                .sum::<usize>();
            let actual_b = ["44", "55", "66"]
                .iter()
                .map(|x| re_r2_ui_full_labels(&out, x, screen).len())
                .sum::<usize>();
            eprintln!(
                "high U narrow {unit:?}: rows={} data_a={actual_a} data_b={actual_b}",
                rows.len()
            );
            assert!(
                rows.len() >= 2 && actual_a > 0 && actual_b > 0,
                "at least one actual row and source byte on each side"
            );
        }
        let error = format!(
            "Missing file: {}",
            std::fs::File::open(h.temp.0.join("re-u-missing.bin")).unwrap_err()
        );
        h.app.ws.record_failure(error.clone().into());
        h.frame(vec![]);
        let out = h.frame(vec![]);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, h.screen);
        assert!(
            !re_r2_ui_full_labels(&out, "Dismiss message", screen).is_empty(),
            "dismiss clipped"
        );
        // Diagnostic: status rows can legitimately wrap and scroll. Measure actual
        // error text rectangle intersections, not just the entire galley.
        fn trace_error(out: &egui::FullOutput, err: &str) -> (usize, f32) {
            fn rec(shape: &egui::Shape, clip: egui::Rect, err: &str, n: &mut usize, h: &mut f32) {
                match shape {
                    egui::Shape::Text(t) if t.galley.text().contains(err) => {
                        let r = t.galley.rect.translate(t.pos.to_vec2());
                        eprintln!(
                            "error galley {:?}; clip {:?}; intersection {:?}",
                            r,
                            clip,
                            r.intersect(clip)
                        );
                        *n += 1;
                        *h = (*h).max(r.intersect(clip).height().max(0.));
                    }
                    egui::Shape::Vec(xs) => {
                        for s in xs {
                            rec(s, clip, err, n, h);
                        }
                    }
                    _ => {}
                }
            }
            let (mut n, mut h) = (0, 0.);
            for s in &out.shapes {
                rec(&s.shape, s.clip_rect, err, &mut n, &mut h);
            }
            (n, h)
        }
        let before = trace_error(&out, "Missing file:");
        let mut max_visible = before.1;
        for _ in 0..3 {
            let out = h.frame(vec![
                egui::Event::PointerMoved(Pos2::new(300., h.screen.y - 8.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0., -35.),
                    phase: egui::TouchPhase::Move,
                    modifiers: Modifiers::NONE,
                    source: egui::MouseWheelSource::Unknown,
                },
            ]);
            max_visible = max_visible.max(trace_error(&out, "Missing file:").1);
        }
        eprintln!("error viewport first={before:?}, max_visible={max_visible}");
        assert!(
            max_visible >= 10.,
            "even scrolling cannot expose readable error row"
        );
        h.click("Dismiss message");
        assert!(h.app.ws.failure.is_none());
    }
    #[test]
    fn re_r2_ui_sparse_gap_context_must_disable_real_value_copy() {
        let mut h = EditUi::new();
        // Sparse 0=AA,2=BB; undefined 1 distinct from actual FF in the BIN.
        let a = h.open(
            "re-gap.hex",
            b":01000000AA55\n:01000200BB42\n:00000001FF\n",
            false,
        );
        let b = h.open("re-ff.bin", &[0xaa, 0xff, 0xbb], false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &h.ctx,
            )
            .unwrap();
        re_r2_ui_wait(&mut h);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        assert_eq!(h.app.ws.compare_cell(0, 1), Cell::Gap);
        assert_eq!(h.app.ws.compare_cell(1, 1), Cell::Data(0xff));
        h.app.ws.test_clipboard(Some("CD"), false);
        // Actual keyboard context menu, without simulating disabled widget.
        let out = h.frame(vec![]);
        let positions = find_texts(&out, "—");
        eprintln!("gap text positions: {positions:?}");
        let pos = positions
            .into_iter()
            .find(|p| p.x < h.screen.x / 2. && p.y > 90. && p.y < 420.)
            .expect("A-side visible gap text");
        let sec = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        h.frame(vec![egui::Event::PointerMoved(pos), sec(true)]);
        let mut out = h.frame(vec![sec(false)]);
        let mut copy = find_text(&out, "Copy HEX");
        for _ in 0..4 {
            if copy.is_some() {
                break;
            }
            out = h.frame(vec![]);
            copy = find_text(&out, "Copy HEX");
        }
        eprintln!(
            "gap popup opened={} copy={copy:?} cursor={:?}",
            egui::Popup::is_any_open(&h.ctx),
            h.app.ws.comparison().unwrap().view.cursor
        );
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        let copy = copy.expect("actual mouse context-menu Copy HEX label");
        h.frame(vec![
            egui::Event::PointerMoved(copy),
            re_ui_button(copy, true),
        ]);
        h.frame(vec![re_ui_button(copy, false)]);
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        let error = h
            .app
            .ws
            .failure
            .as_ref()
            .map(|e| e.get(h.app.ws.lang).to_owned());
        eprintln!(
            "gap context click clipboard={:?} failure={error:?}",
            h.app.ws.clipboard_text()
        );
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("CD"));
        // §4.3 right-click on a gap must disable operations requiring real data.
        // Merely failing later inside Core is not equivalent to a disabled entry.
        assert!(
            error.is_none(),
            "the gap action was enabled and started an invalid operation"
        );
    }
    #[test]
    fn re_r2_ui_held_next_difference_cannot_adopt_completed_new_rank_at_same_cursor() {
        let (mut h, _, _) = re_ui_pair(401);
        h.app.ws.compare_locate(199);
        h.app.focus_grid = true;
        h.frame(vec![]);
        // Two real keyboard movements produce the next page's first
        // address BEFORE accepting the F7 action, without changing
        // the remembered difference rank (independent continuations).
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(400));
        assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(199));
        let pos = find_text(&h.frame(vec![]), "Next difference").unwrap();
        let ctx = h.ctx.clone();
        // Controlled delivery boundary: invoke the actual accepted F7
        // command now, but do not run App::frame/poll until after the
        // subsequent real mouse press. A worker finishing very quickly
        // still cannot be adopted before the press. No mutation of
        // comparison state, result, rank or versions by the test.
        h.app.execute(Command::CompareDifference(false), &ctx);
        assert!(h.app.ws.busy(), "cross-page work slot not retained");
        assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(199));
        h.frame(vec![
            egui::Event::PointerMoved(pos),
            re_ui_button(pos, true),
        ]);
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        // Completion really accepted, same common cursor on the new rank.
        assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(200));
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(400));
        h.frame(vec![re_ui_button(pos, false)]);
        eprintln!(
            "held next across accepted background completion: actual rank {:?}, cursor {:?}",
            h.app.ws.comparison().unwrap().last_rank(),
            h.app.ws.comparison().unwrap().view.cursor
        );
        assert_eq!(h.app.ws.comparison().unwrap().last_rank(), Some(200));
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(400));
    }
    #[test]
    fn comparison_copy_entries_share_gap_permission_and_recover_on_other_side() {
        let mut h = EditUi::new();
        let a = h.open(
            "permission-a.hex",
            b":01000000AA55\n:01000200BB42\n:00000001FF\n",
            false,
        );
        let b = h.open("permission-b.bin", &[0xaa, 0xff, 0xbb], false);
        h.app
            .ws
            .accept_pair(
                crate::workspace::Pair {
                    ids: [a, b],
                    bases: [0, 0],
                },
                &h.ctx,
            )
            .unwrap();
        re_r2_ui_wait(&mut h);
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::ArrowRight, Modifiers::NONE, None);
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        h.app.ws.test_clipboard(Some("CD"), false);
        h.click("Edit");
        h.click("Copy HEX (Ctrl+C)");
        assert!(
            h.app.ws.failure.is_none(),
            "disabled menu must not dispatch a rejected copy"
        );
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("CD"));
        let popup_still_open = egui::Popup::is_any_open(&h.ctx);
        eprintln!(
            "disabled menu activation: popup={popup_still_open}, compare={}",
            h.app.ws.comparison_active()
        );
        // A click on a disabled item can close its popup without
        // dispatching Copy. Do not send an extra Escape to the page.
        if popup_still_open {
            h.key(Key::Escape, Modifiers::NONE, None);
        }
        assert!(
            h.app.ws.comparison_active(),
            "closing the menu must not leave comparison"
        );
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.key(Key::C, EditUi::ctrl(), None);
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("CD"));
        assert!(
            h.app.ws.failure.is_some(),
            "direct shortcut refuses rather than copying gap"
        );
        h.app.ws.dismiss_failures();
        h.click("B");
        assert_eq!(h.app.ws.comparison().unwrap().view.cursor, Some(1));
        h.app.focus_grid = true;
        h.frame(vec![]);
        h.frame(vec![egui::Event::Copy]);
        let end = std::time::Instant::now() + Duration::from_secs(8);
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("FF"));
        h.app.ws.test_clipboard(Some("CD"), false);
        h.click("Edit");
        h.click("Copy HEX (Ctrl+C)");
        while h.app.ws.busy() {
            h.frame(vec![]);
            assert!(std::time::Instant::now() < end);
        }
        assert_eq!(h.app.ws.clipboard_text().as_deref(), Some("FF"));
    }
}
