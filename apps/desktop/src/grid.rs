//! Integer-row viewport: only visible 16- or 32-byte rows are laid out or painted.
use crate::i18n::Lang;
use crate::workspace::{Cell, Tab};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Vec2,
};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GridOptions {
    pub lines: bool,
    pub grid_per_byte: bool,
    pub row_bytes: u64,
    pub data_size: u8,
    pub spacing: u8,
    pub ascii: bool,
    pub hover: bool,
    pub current_row: bool,
    pub columns: bool,
    pub sub_columns: bool,
}
impl GridOptions {
    pub(crate) fn font_metrics(&self, ui: &egui::Ui) -> (FontId, f32, f32) {
        let font = FontId::monospace(f32::from(self.data_size));
        let (width, height) =
            ui.fonts_mut(|f| (f.glyph_width(&font, '0').max(7.), f.row_height(&font)));
        (font, width, height)
    }
}
impl Default for GridOptions {
    fn default() -> Self {
        Self {
            lines: true,
            grid_per_byte: false,
            row_bytes: 16,
            data_size: 14,
            spacing: 1,
            ascii: true,
            hover: true,
            current_row: true,
            columns: true,
            sub_columns: true,
        }
    }
}
/// egui smooth wheel deltas can outlive the frame in which the actual
/// wheel event occurred. Do not adopt that tail when the pointer moves
/// from a menu or auxiliary panel onto a data grid.
pub(crate) fn wheel_owned(ui: &egui::Ui, retained: &mut bool, eligible: bool) -> bool {
    let (fresh, press) = ui.input(|i| {
        (
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::MouseWheel { .. })),
            i.pointer.any_pressed(),
        )
    });
    if !eligible || press && !fresh {
        *retained = false;
    } else if fresh {
        *retained = true;
    }
    *retained
}

#[derive(Default)]
pub(crate) struct GridState {
    dragging: bool,
    previous_geometry: Option<(Rect, u64, u64, f32, f32, f32, bool)>,
    pointer_held: bool,
    pointer_blocked: bool,
    wheel_owner: bool,
    last_scroll: f64,
    drag_col: u64,
    pub hover: Option<u64>,
    pub context_byte: Option<u64>,
    pub context_anchor: Option<Pos2>,
    secondary: Option<(u64, u64, u64, u64, u64)>,
    pub draft: Option<(u64, u64, u64, u8)>, // tab, byte, version, high nibble
    pub broke_edit: bool,
}
impl GridState {
    pub fn reset(&mut self) {
        self.dragging = false;
        self.wheel_owner = false;
        self.pointer_blocked |= self.pointer_held;
        self.hover = None;
        self.context_byte = None;
        self.context_anchor = None;
        self.secondary = None;
        self.draft = None;
        self.broke_edit = true;
    }
}
#[derive(Clone, Copy)]
struct Layout {
    rect: Rect,
    left: f32,
    cell: f32,
    ascii_cell: f32,
    group_gap: f32,
    unit: u64,
    cols: u64,
    header: f32,
    line: f32,
    row: f32,
    ascii: bool,
    below: bool,
    offset: f32,
}
impl Layout {
    fn hex_width(self) -> f32 {
        self.cols as f32 * self.cell + (self.cols / self.unit - 1) as f32 * self.group_gap
    }
    fn hex_x(self, col: u64) -> f32 {
        self.rect.left() + self.left - self.offset
            + col as f32 * self.cell
            + (col / self.unit) as f32 * self.group_gap
    }
    fn ascii_x(self, col: u64) -> f32 {
        self.rect.left() + self.left - self.offset
            + if self.below {
                0.0
            } else {
                self.hex_width() + 12.0
            }
            + col as f32 * self.ascii_cell
    }
    fn data_width(self) -> f32 {
        if self.ascii && !self.below {
            self.hex_width() + 12.0 + self.cols as f32 * self.ascii_cell
        } else {
            self.hex_width()
        }
    }
    fn needs_horizontal_scroll(self) -> bool {
        self.data_width() > self.rect.width() - self.left
    }
    fn footer_height(self, ui: &egui::Ui) -> f32 {
        if self.needs_horizontal_scroll() {
            // The slider hides its value field. Its actual thickness is
            // max(Body row height, interact_size.y), followed by the layout's
            // vertical item spacing; unlike a button, it has no padding.
            (ui.spacing()
                .interact_size
                .y
                .max(ui.text_style_height(&egui::TextStyle::Body))
                + ui.spacing().item_spacing.y)
                .ceil()
                .max(28.)
        } else {
            28.
        }
    }
    fn row_y(self, row: u64) -> f32 {
        self.rect.top() + self.header + row as f32 * self.row
    }
    fn on_hex(self, p: Pos2) -> bool {
        let y = p.y - self.rect.top() - self.header;
        let ascii_row = self.below && y.rem_euclid(self.row) >= self.line;
        !ascii_row
            && (0..self.cols).any(|col| p.x >= self.hex_x(col) && p.x < self.hex_x(col) + self.cell)
    }
    fn hit(self, p: Pos2, tab: &Tab, rows: u64) -> Option<u64> {
        if !self.rect.contains(p)
            || p.x < self.rect.left() + self.left
            || p.y < self.rect.top() + self.header
        {
            return None;
        }
        let y = p.y - self.rect.top() - self.header;
        let row = (y / self.row).floor() as u64;
        if row >= rows {
            return None;
        }
        let ascii_row = self.below && y - row as f32 * self.row >= self.line;
        for col in 0..self.cols {
            let hx = self.hex_x(col);
            let ax = self.ascii_x(col);
            if (!ascii_row && p.x >= hx && p.x < hx + self.cell)
                || (self.ascii
                    && (!self.below || ascii_row)
                    && p.x >= ax
                    && p.x < ax + self.ascii_cell)
            {
                let byte = tab
                    .position
                    .top
                    .checked_add(row)?
                    .checked_mul(self.cols)?
                    .checked_add(col)?;
                return tab.position.contains(byte).then_some(byte);
            }
        }
        None
    }
}
pub(crate) fn group_border(
    painter: &egui::Painter,
    rect: Rect,
    border: Stroke,
    column: u64,
    unit: u64,
    per_byte: bool,
) {
    let group = if per_byte { 1 } else { unit };
    if column.is_multiple_of(group) {
        painter.line_segment([rect.left_top(), rect.left_bottom()], border);
    }
    if column % group == group - 1 {
        painter.line_segment([rect.right_top(), rect.right_bottom()], border);
    }
    painter.line_segment([rect.left_top(), rect.right_top()], border);
    painter.line_segment([rect.left_bottom(), rect.right_bottom()], border);
}
pub(crate) fn data_text(visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode {
        Color32::WHITE
    } else {
        visuals.text_color()
    }
}
pub(crate) fn grid_id() -> Id {
    Id::unique("binary-data-grid")
}
fn glyph(cell: Cell, ascii: bool) -> String {
    match cell {
        Cell::Data(b) if ascii => {
            if (0x20..=0x7e).contains(&b) {
                char::from(b).into()
            } else {
                "·".into()
            }
        }
        Cell::Data(b) => format!("{b:02X}"),
        Cell::Gap => "—".into(),
        Cell::Outside => "".into(),
        Cell::Pending => "…".into(),
        Cell::Unavailable => "×".into(),
    }
}

fn measure(
    ui: &egui::Ui,
    tab: &Tab,
    options: &GridOptions,
    available_width: f32,
    allow_stacked_ascii: bool,
) -> (Layout, FontId, usize) {
    let cols = options.row_bytes;
    let (font, char_width, font_height) = options.font_metrics(ui);
    let unit = tab.position.unit.bytes();
    let digits = format!("{:X}", tab.position.bounds.end().saturating_sub(1) / unit)
        .len()
        .max(8);
    let left = (digits as f32 + 2.0) * char_width + 12.0;
    let mut cell = char_width * 2.0 + 6.0;
    if cols == 32 && options.columns && options.sub_columns {
        cell = cell.max(char_width * 3.0 + 2.0);
    }
    let mut ascii_cell = char_width + 3.0;
    let group_gap = 3.0;
    let line = (f32::from(options.data_size) + [6., 10., 15.][usize::from(options.spacing.min(2))])
        .max(font_height);
    let header = if options.columns {
        if unit > 1 && options.sub_columns {
            line * 1.75
        } else {
            line - 1.
        }
    } else {
        0.0
    };
    let width = (available_width - 34.0).max(100.0);
    let below = options.ascii
        && allow_stacked_ascii
        && left
            + cols as f32 * cell
            + (cols / unit - 1) as f32 * group_gap
            + 12.0
            + cols as f32 * ascii_cell
            > width;
    if !below {
        let usable = (width
            - left
            - (cols / unit - 1) as f32 * group_gap
            - if options.ascii { 12. } else { 0. })
        .max(0.);
        let baseline = cols as f32 * (cell + if options.ascii { ascii_cell } else { 0. });
        let factor = (usable / baseline).max(1.);
        cell *= factor;
        ascii_cell *= factor;
    }
    let row = line * if below { 2.0 } else { 1.0 };
    (
        Layout {
            rect: Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 0.0)),
            left,
            cell,
            ascii_cell,
            group_gap,
            unit,
            cols,
            header,
            line,
            row,
            ascii: options.ascii,
            below,
            offset: tab.position.horizontal,
        },
        font,
        digits,
    )
}

// The surrounding panel must reserve enough for a complete ordinary row,
// including both HEX/ASCII bands and the actual horizontal control. Use the
// same measure as rendering and hit testing; no progress-dependent sizing.
pub(crate) fn minimum_view_height(
    ui: &egui::Ui,
    tab: &Tab,
    options: &GridOptions,
    available_width: f32,
) -> f32 {
    let (layout, _, _) = measure(ui, tab, options, available_width, true);
    layout.header + layout.row + layout.footer_height(ui)
}

pub(crate) fn draw(
    lang: Lang,
    ui: &mut egui::Ui,
    tab: &mut Tab,
    state: &mut GridState,
    options: &GridOptions,
    (interactive, focus): (bool, bool),
    marks: Option<&crate::layout::bookmarks::Marks>,
) -> (Response, u64) {
    let cols = options.row_bytes;
    if tab.position.row_bytes != cols {
        tab.position.change_row_bytes(cols, tab.visible_rows);
        tab.layout_adjusted();
        state.reset();
    }
    let previous = (tab.position.selection, tab.position.top, state.hover);
    let (mut layout, font, digits) = measure(ui, tab, options, ui.available_width(), true);
    // Prefer ASCII below on narrow windows. If the fixed necessary status
    // region and the actual available height cannot fit both bands plus the
    // scrollbar, keep ASCII alongside HEX and let the same scrollbar reach
    // either region. Never sacrifice the ASCII glyphs or a control's height.
    if layout.below && ui.available_height() < layout.header + layout.row + layout.footer_height(ui)
    {
        layout = measure(ui, tab, options, ui.available_width(), false).0;
    }
    let Layout {
        left,
        cell,
        ascii_cell,
        group_gap,
        unit,
        header,
        line,
        row,
        below,
        ..
    } = layout;
    let width = layout.rect.width();
    let horizontal = layout.needs_horizontal_scroll();
    let height = if horizontal {
        (ui.available_height() - layout.footer_height(ui)).max(1.)
    } else {
        (ui.available_height() - layout.footer_height(ui)).max(48.)
    };

    let rows = ((height - header) / row).floor().max(1.0) as u64;
    // Normal size can be zero rows for empty input; no virtual cell is selectable.
    tab.observe_position();
    let previously_visible = tab.position.selection.is_some_and(|selection| {
        let row = selection.cursor / cols;
        row >= tab.position.top && row < tab.position.top.saturating_add(tab.visible_rows)
    });
    tab.position.top = tab
        .position
        .top
        .clamp(tab.position.first_row(), tab.position.max_top(rows));
    if previously_visible
        && rows != tab.visible_rows
        && let Some(selection) = tab.position.selection
    {
        tab.position.reveal(selection.cursor, rows);
    }
    tab.visible_rows = rows;
    let grid_height = header + rows as f32 * row;
    let grid_height = if horizontal {
        grid_height.min(height)
    } else {
        grid_height
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, grid_height), Sense::hover());
    layout.rect = rect;
    let max_x = (layout.data_width() - (width - left)).max(0.0);
    tab.position.horizontal = tab.position.horizontal.clamp(0.0, max_x);
    if std::mem::take(&mut tab.position.reveal_column)
        && let Some(selection) = tab.position.selection
    {
        // On very narrow windows an explicit navigation must reveal the
        // cursor's HEX column, while manual horizontal browsing stays intact.
        let col = selection.cursor % cols;
        let (x, cell_width) = if options.ascii && !below && !tab.hex_input && max_x > 0. {
            (
                layout.hex_width() + 12. + col as f32 * ascii_cell,
                ascii_cell,
            )
        } else {
            (col as f32 * cell + (col / unit) as f32 * group_gap, cell)
        };
        let available = width - left;
        if x < tab.position.horizontal {
            tab.position.horizontal = x;
        } else if x + cell_width > tab.position.horizontal + available {
            tab.position.horizontal = (x + cell_width - available).clamp(0.0, max_x);
        }
    }
    tab.layout_adjusted();
    layout.offset = tab.position.horizontal;
    state.context_anchor = None;
    let response = ui.interact(rect, grid_id(), Sense::click_and_drag());
    if focus {
        response.request_focus()
    }
    // Keep directional keys with the focused grid, but allow Tab traversal.
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            grid_id(),
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
                ..Default::default()
            },
        )
    });
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let focused = ui.input(|i| i.focused);
    let down = ui.input(|i| i.pointer.primary_down());
    let any_down = ui.input(|i| i.pointer.any_down());
    let geometry = (rect, tab.id, cols, cell, row, header, below);
    if state.pointer_held && state.previous_geometry.is_some_and(|g| g != geometry) {
        state.pointer_blocked = true;
        state.dragging = false;
        state.secondary = None;
    }
    state.previous_geometry = Some(geometry);
    state.pointer_held = any_down;
    let pointer_blocked = state.pointer_blocked;
    if !any_down {
        state.pointer_blocked = false;
    }
    // A held selection may outlive a committed shrinking edit. In an empty
    // document there is no Byte to extend to, even during edge auto-scroll.
    if !focused || !interactive || tab.position.bounds.is_empty() {
        state.dragging = false;
        state.secondary = None;
    }
    let wheel = wheel_owned(
        ui,
        &mut state.wheel_owner,
        interactive && focused && response.hovered() && !state.dragging,
    );
    if interactive && focused && !pointer_blocked {
        if wheel {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 {
                let amount = if scroll.abs() < line {
                    scroll.signum()
                } else {
                    (scroll / line).round()
                };
                tab.position.scroll(-amount as i64, rows);
            }
        }
        // An outside cell has no editable address. Keep the existing
        // selection for viewing, but never route subsequent typing into it.
        if ((response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()))
            || response.clicked())
            && pointer.and_then(|p| layout.hit(p, tab, rows)).is_none()
        {
            tab.outside_input_blocked = true;
            state.draft = None;
            state.broke_edit = true;
            state.dragging = false;
        }
        if response.is_pointer_button_down_on()
            && ui.input(|i| i.pointer.primary_pressed())
            && let Some(byte) = pointer.and_then(|p| layout.hit(p, tab, rows))
        {
            tab.outside_input_blocked = false;
            tab.hex_input = pointer.is_some_and(|p| layout.on_hex(p));
            tab.tail_stop = false;
            state.draft = None;
            state.broke_edit = true;
            tab.search.reset_step();
            tab.position
                .choose(byte, ui.input(|i| i.modifiers.shift), rows);
            response.request_focus();
            state.dragging = true;
            state.drag_col = byte % cols;
            state.last_scroll = ui.input(|i| i.time);
        }
        // A short press and release can be delivered in one frame.
        if response.clicked()
            && !response.double_clicked()
            && let Some(byte) = pointer.and_then(|p| layout.hit(p, tab, rows))
        {
            tab.outside_input_blocked = false;
            tab.hex_input = pointer.is_some_and(|p| layout.on_hex(p));
            tab.tail_stop = false;
            state.draft = None;
            state.broke_edit = true;
            tab.search.reset_step();
            tab.position
                .choose(byte, ui.input(|i| i.modifiers.shift), rows);
            response.request_focus();
        }
        if response.double_clicked()
            && let Some(byte) = pointer.and_then(|p| layout.hit(p, tab, rows))
        {
            tab.outside_input_blocked = false;
            tab.hex_input = pointer.is_some_and(|p| layout.on_hex(p));
            tab.search.reset_step();
            tab.position.choose_group(byte, rows);
            state.draft = None;
            state.broke_edit = true;
            tab.tail_stop = false;
        }
        if state.dragging && !down && ui.input(|i| i.pointer.primary_released()) {
            // A genuine double-click already selected the complete display group.
            if !response.double_clicked()
                && let Some(byte) = pointer.and_then(|p| layout.hit(p, tab, rows))
            {
                tab.position.choose(byte, true, rows);
            }
            state.dragging = false;
        }
        if state.dragging
            && down
            && let Some(p) = pointer
        {
            let now = ui.input(|i| i.time);
            let start = rect.top() + header;
            let bottom = rect.bottom();
            if (p.y < start || p.y >= bottom) && now - state.last_scroll >= 0.05 {
                tab.position.scroll(if p.y < start { -1 } else { 1 }, rows);
                state.last_scroll = now;
            }
            if p.y < start || p.y >= bottom {
                // The bottom screen row in the narrow layout is an ASCII row.
                // Preserve the last actual Byte column instead of reinterpreting
                // the pointer's HEX x coordinate using its ASCII geometry.
                let row = if p.y < start {
                    tab.position.top
                } else {
                    tab.position
                        .top
                        .saturating_add(rows - 1)
                        .min(tab.position.last_row())
                };
                let byte = row
                    .saturating_mul(cols)
                    .saturating_add(state.drag_col)
                    .clamp(tab.position.bounds.start(), tab.position.bounds.end() - 1);
                tab.position.choose(byte, true, rows);
            } else {
                let p = Pos2::new(
                    p.x.clamp(
                        (rect.left() + left).min(rect.right() - 0.01),
                        rect.right() - 0.01,
                    ),
                    p.y,
                );
                if let Some(b) = layout.hit(p, tab, rows) {
                    state.drag_col = b % cols;
                    tab.position.choose(b, true, rows)
                }
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        let mut released = None;
        let hit = |p| {
            layout
                .hit(p, tab, rows)
                .filter(|&b| matches!(tab.cell(b), Cell::Data(_) | Cell::Gap))
                .map(|b| {
                    (
                        tab.id,
                        tab.identity(),
                        tab.content_version(),
                        tab.position.selection_revision(),
                        b,
                    )
                })
        };
        // egui may assign a packed click to the final hover position.
        // Check both event positions on the actual grid layer instead.
        let buttons = ui.input(|i| {
            i.events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        ..
                    } => Some((*pos, *button, *pressed)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
        let owns = |pos| {
            response.enabled()
                && response.interact_rect.contains(pos)
                && ui.clip_rect().contains(pos)
                && ui.ctx().layer_id_at(pos) == Some(response.layer_id)
        };
        let secondary = egui::PointerButton::Secondary;
        let mut context_click = response.secondary_clicked();
        match buttons.as_slice() {
            [(pos, b, true)]
                if *b == secondary && owns(*pos) && response.is_pointer_button_down_on() =>
            {
                state.secondary = hit(*pos);
            }
            [(pos, b, false)] if *b == secondary && owns(*pos) && response.secondary_clicked() => {
                if let Some(start) = state.secondary.take()
                    && hit(*pos) == Some(start)
                {
                    released = Some((*pos, start.4))
                }
            }
            [(a, b, true), (p, c, false)]
                if *b == secondary
                    && *c == secondary
                    && owns(*a)
                    && owns(*p)
                    && ui.input(|i| i.pointer.button_clicked(secondary)) =>
            {
                context_click = true;
                state.secondary = None;
                if let Some(start) = hit(*a)
                    && hit(*p) == Some(start)
                {
                    released = Some((*p, start.4))
                }
            }
            [] => {}
            _ => state.secondary = None,
        }
        if context_click {
            state.context_anchor = released.map(|(pos, _)| pos);
            state.draft = None;
            state.broke_edit = true;
            let target = released.map(|(_, byte)| byte);
            state.context_byte = target;
            if target.is_none() {
                tab.outside_input_blocked = true;
            }
            if let Some(byte) = target {
                if !tab.position.selection.is_some_and(|s| {
                    let r = s.range();
                    byte >= r.start() && byte < r.end()
                }) {
                    // Relocation through a context click has the same input
                    // column and EOF consequences as other pointer selections.
                    // A context click inside the existing selection is not a
                    // reselect and keeps its mode/latch.
                    tab.outside_input_blocked = false;
                    tab.hex_input = released.is_some_and(|(p, _)| layout.on_hex(p));
                    tab.tail_stop = false;
                    tab.position.choose(byte, false, rows)
                }
                response.request_focus()
            }
        }
    }
    if !down {
        state.dragging = false;
    }
    let visuals = ui.visuals().clone();
    // Approximate drag scrollbar, but all stepping and the position itself are u64 rows.
    let top_min = tab.position.first_row();
    let top_max = tab.position.max_top(rows);
    let bar = Rect::from_min_max(
        Pos2::new(rect.right() + 4.0, (rect.top() + header).min(rect.bottom())),
        Pos2::new(rect.right() + 18.0, rect.bottom()),
    );
    let scrub = ui.interact(bar, grid_id().with("scroll"), Sense::click_and_drag());
    let thumb = if top_min == top_max {
        bar.height()
    } else {
        (bar.height() * rows as f32 / tab.position.row_count().max(1) as f32)
            .max(16.0)
            .min(bar.height())
    };
    let travel = bar.height() - thumb;
    if interactive
        && top_min < top_max
        && (scrub.dragged() || scrub.clicked())
        && let Some(pos) = scrub.interact_pointer_pos()
    {
        let f = ((pos.y - bar.top() - thumb / 2.0) / travel.max(1.0)).clamp(0.0, 1.0);
        tab.position.top = top_min + ((top_max - top_min) as f64 * f64::from(f)).round() as u64;
        tab.position.top = tab.position.top.min(top_max);
    }
    let fraction = if top_min == top_max {
        0.0
    } else {
        (tab.position.top - top_min) as f64 / (top_max - top_min) as f64
    };
    let thumb_y = bar.top() + travel * fraction as f32;
    ui.painter().rect_filled(bar, 2.0, visuals.faint_bg_color);
    ui.painter().rect_filled(
        Rect::from_min_size(
            Pos2::new(bar.left(), thumb_y),
            Vec2::new(bar.width(), thumb),
        ),
        2.0,
        visuals.widgets.inactive.fg_stroke.color,
    );
    state.hover = if options.hover && response.hovered() && interactive {
        pointer.and_then(|p| layout.hit(p, tab, rows))
    } else {
        None
    };
    if let Some(byte) = state.hover {
        let d = tab.position.unit.display_address(byte);
        let mark = marks
            .and_then(|m| m.get(&byte))
            .map(|n| {
                let name = if n.is_empty() {
                    lang.text("未命名書籤", "Unnamed bookmark")
                } else {
                    n
                };
                format!("\n{} · {name}", lang.text("書籤", "Bookmark"))
            })
            .unwrap_or_default();
        response.clone().on_hover_text(format!(
            "0x{:X} +{} / {} 0x{byte:X} · {}{mark}",
            d.address,
            d.offset,
            lang.text("位元組", "Byte"),
            tab.cell(byte).label(lang)
        ));
    }
    let painter = ui.painter_at(rect);
    let data_painter = painter.with_clip_rect(Rect::from_min_max(
        Pos2::new(rect.left() + left, rect.top()),
        rect.max,
    ));
    let text = data_text(&visuals);
    let weak = visuals.weak_text_color();
    let border = Stroke::new(0.5, visuals.widgets.noninteractive.bg_stroke.color);
    let selection = if visuals.dark_mode {
        Color32::from_rgb(24, 105, 105)
    } else {
        Color32::from_rgb(140, 225, 217)
    };
    // An underline (not just color) distinguishes modifications while high
    // contrast orange remains visible against the normal, current-row and
    // selected-cell backgrounds in both themes.
    let modified_underline = if visuals.dark_mode {
        Color32::from_rgb(255, 190, 105)
    } else {
        Color32::from_rgb(145, 62, 0)
    };
    let current = if visuals.dark_mode {
        Color32::from_rgb(45, 52, 60)
    } else {
        Color32::from_rgb(224, 233, 242)
    };
    painter.rect_filled(rect, 0.0, visuals.extreme_bg_color);
    if options.columns {
        painter.text(
            Pos2::new(
                rect.left() + 3.0,
                rect.top()
                    + if unit > 1 && options.sub_columns {
                        header * 0.25
                    } else {
                        header / 2.
                    },
            ),
            Align2::LEFT_CENTER,
            lang.text("位址", "Address"),
            font.clone(),
            text,
        );
        for col in 0..cols {
            let x = layout.hex_x(col);
            if col % unit == 0 {
                data_painter.text(
                    Pos2::new(
                        x + cell / 2.0,
                        rect.top()
                            + if unit > 1 && options.sub_columns {
                                header * 0.25
                            } else {
                                header / 2.
                            },
                    ),
                    Align2::CENTER_CENTER,
                    format!("+{:X}", col / unit),
                    font.clone(),
                    text,
                );
            }
            if unit > 1 && options.sub_columns {
                data_painter.text(
                    Pos2::new(x + cell / 2.0, rect.top() + header * 0.75),
                    Align2::CENTER_CENTER,
                    format!("{col:X}"),
                    font.clone(),
                    weak,
                );
            }
        }
        if options.ascii && !below {
            data_painter.text(
                Pos2::new(
                    layout.ascii_x(0),
                    rect.top()
                        + if unit > 1 && options.sub_columns {
                            header * 0.25
                        } else {
                            header / 2.
                        },
                ),
                Align2::LEFT_CENTER,
                "ASCII",
                font.clone(),
                text,
            );
        }
    }
    let selected = tab.position.selection.map(|s| s.range());
    let cursor = tab.position.selection.map(|s| s.cursor);
    for r in 0..rows.min(tab.position.row_count()) {
        let Some(base) = tab
            .position
            .top
            .checked_add(r)
            .and_then(|v| v.checked_mul(cols))
        else {
            break;
        };
        if base >= tab.position.bounds.end() {
            break;
        }
        let y = layout.row_y(r);
        if options.current_row && cursor.is_some_and(|b| b / cols == base / cols) {
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), row)),
                0.0,
                current,
            );
        }
        painter.text(
            Pos2::new(rect.left() + 3.0, y + line / 2.0),
            Align2::LEFT_CENTER,
            format!("0x{:0digits$X}", base / unit),
            font.clone(),
            text,
        );
        for col in 0..cols {
            let Some(byte) = base.checked_add(col) else {
                continue;
            };
            let value = tab.cell(byte);
            let selected = selected.is_some_and(|s| byte >= s.start() && byte < s.end());
            let hex_rect =
                Rect::from_min_size(Pos2::new(layout.hex_x(col), y), Vec2::new(cell, line));
            let ascii_rect = Rect::from_min_size(
                Pos2::new(layout.ascii_x(col), y + if below { line } else { 0.0 }),
                Vec2::new(ascii_cell, line),
            );
            for (area, ascii) in [(hex_rect, false), (ascii_rect, true)] {
                if ascii && !options.ascii {
                    continue;
                }
                if selected {
                    data_painter.rect_filled(area, 1.0, selection);
                }
                if options.lines {
                    group_border(
                        &data_painter,
                        area,
                        border,
                        col,
                        unit,
                        options.grid_per_byte,
                    );
                }
                if value == Cell::Gap {
                    let mut x = area.left() + 2.0;
                    while x < area.right() - 2.0 {
                        data_painter.line_segment(
                            [
                                Pos2::new(x, area.bottom() - 3.0),
                                Pos2::new((x + 3.0).min(area.right() - 2.0), area.bottom() - 3.0),
                            ],
                            Stroke::new(1.0, weak),
                        );
                        x += 5.0;
                    }
                }
                if matches!(value, Cell::Data(_) | Cell::Gap) && tab.modified_at(byte) {
                    data_painter.line_segment(
                        [
                            Pos2::new(area.left() + 2.0, area.bottom() - 3.0),
                            Pos2::new(area.right() - 2.0, area.bottom() - 3.0),
                        ],
                        Stroke::new(2.0, modified_underline),
                    );
                }
                let label = if !ascii
                    && state.draft.is_some_and(|(id, b, v, _)| {
                        id == tab.id && b == byte && v == tab.content_version()
                    }) {
                    format!("{:X}_", state.draft.unwrap().3)
                } else {
                    glyph(value, ascii)
                };
                let label_rect = data_painter.text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    label,
                    font.clone(),
                    if matches!(value, Cell::Data(_)) {
                        text
                    } else {
                        weak
                    },
                );
                if matches!(value, Cell::Data(_))
                    && tab
                        .search
                        .hit
                        .is_some_and(|h| byte >= h.start() && byte < h.end())
                {
                    let color = if visuals.dark_mode {
                        Color32::from_rgb(213, 159, 255)
                    } else {
                        Color32::from_rgb(112, 34, 189)
                    };
                    let r = area.shrink(2.5);
                    for (a, b) in [
                        (r.left_top(), r.right_top()),
                        (r.right_top(), r.right_bottom()),
                        (r.right_bottom(), r.left_bottom()),
                        (r.left_bottom(), r.left_top()),
                    ] {
                        let n = ((b - a).length() / 3.).ceil() as usize;
                        for i in 0..n {
                            data_painter.circle_filled(a.lerp(b, i as f32 / n as f32), 0.9, color);
                        }
                    }
                }
                if !ascii && marks.is_some_and(|m| m.contains_key(&byte)) {
                    // Fit entirely in the unused right margin, not across the digits.
                    let width = (area.right() - label_rect.right() - 1.5).clamp(1., 4.);
                    let r = Rect::from_min_size(
                        area.right_top() + egui::vec2(-width - 1.5, 1.5),
                        egui::vec2(width, 6.),
                    );
                    paint_bookmark(&data_painter, r, visuals.dark_mode);
                }
                if cursor == Some(byte) {
                    data_painter.rect_stroke(area, 0.0, Stroke::new(1.5, text), StrokeKind::Inside);
                }
            }
        }
    }
    painter.line_segment(
        [
            Pos2::new(rect.left() + left, rect.top()),
            Pos2::new(rect.left() + left, rect.bottom()),
        ],
        border,
    );
    if max_x > 0.0 {
        ui.add_enabled(
            interactive,
            egui::Slider::new(&mut tab.position.horizontal, 0.0..=max_x)
                .show_value(false)
                .text(lang.text("水平", "Horizontal")),
        );
    }
    if previous != (tab.position.selection, tab.position.top, state.hover) {
        ui.ctx().request_repaint();
    }
    (response, rows)
}

pub(crate) fn paint_bookmark(painter: &egui::Painter, rect: Rect, dark: bool) {
    let color = if dark {
        Color32::from_rgb(120, 220, 255)
    } else {
        Color32::from_rgb(0, 83, 139)
    };
    let middle = rect.center().x;
    painter.add(egui::Shape::closed_line(
        vec![
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            egui::pos2(middle, rect.bottom() - rect.height() * 0.28),
            rect.left_bottom(),
        ],
        Stroke::new(1., color),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wide_cell(rect: Rect, char_width: f32, unit: u64) -> (f32, f32) {
        let hex = 2. * char_width + 6.;
        let ascii = char_width + 3.;
        let available = rect.width() - (10. * char_width + 12.) - (16 / unit - 1) as f32 * 3. - 12.;
        let factor = (available / (16. * (hex + ascii))).max(1.);
        (hex * factor, ascii * factor)
    }
    #[test]
    fn ascii_values_and_gap_not_zero() {
        for (byte, expected) in [
            (0, "·"),
            (31, "·"),
            (32, " "),
            (65, "A"),
            (126, "~"),
            (127, "·"),
            (255, "·"),
        ] {
            assert_eq!(glyph(Cell::Data(byte), true), expected)
        }
        assert_eq!(glyph(Cell::Gap, false), "—");
        assert_eq!(glyph(Cell::Data(255), false), "FF");
        assert_ne!(glyph(Cell::Pending, false), "00");
        assert_eq!(glyph(Cell::Outside, false), "");
    }
    #[test]
    fn same_frame_click_and_reverse_drag_use_real_egui_pointer_events() {
        use crate::{
            app::configure_fonts,
            workspace::{Close, OpenRequest, Workspace},
        };
        use bineditor_tool_core::OpenOptions;
        use eframe::egui::{Event, Modifiers, PointerButton, RawInput};
        let temp = crate::workspace::tests::Temp::new();
        let dir = &temp.0;
        let path = dir.join("fixture.bin");
        std::fs::write(&path, (0..42u8).collect::<Vec<_>>()).unwrap();
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut ws = Workspace::default();
        ws.launch_open(OpenRequest::new(path, OpenOptions::default()), &ctx);
        let max = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ws.opening() {
            ws.poll(&ctx);
            assert!(std::time::Instant::now() < max);
            std::thread::yield_now()
        }
        let tab = ws.active_tab_mut().unwrap();
        let mut state = GridState::default();
        let opts = GridOptions::default();
        let mut grid_rect = Rect::NOTHING;
        let mut width = 0.0;
        let mut tick = 0.0;
        let mut frame = |events: Vec<Event>, tab: &mut Tab, state: &mut GridState| {
            tick += 0.06;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0))),
                time: Some(tick),
                focused: !events
                    .iter()
                    .any(|event| matches!(event, Event::WindowFocused(false))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let (r, _) = draw(Lang::En, ui, tab, state, &opts, (true, false), None);
                grid_rect = r.rect;
                width = ui
                    .fonts_mut(|f| f.glyph_width(&FontId::monospace(14.0), '0'))
                    .max(7.0);
            });
            output.textures_delta.clear();
            (grid_rect, width)
        };
        let (rect, w) = frame(vec![], tab, &mut state);
        let left = 10.0 * w + 12.0;
        let (cell, _) = wide_cell(rect, w, 1);
        let at = |col: u32, row: u32| {
            Pos2::new(
                rect.left() + left + col as f32 * (cell + 3.0) + cell / 2.0,
                rect.top() + 23.0 + row as f32 * 24.0 + 12.0,
            )
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let p = at(3, 0);
        frame(
            vec![Event::PointerMoved(p), button(p, true), button(p, false)],
            tab,
            &mut state,
        );
        assert_eq!(tab.position.selection.unwrap().cursor, 3);
        let from = at(1, 1);
        let to = at(15, 0);
        frame(
            vec![Event::PointerMoved(from), button(from, true)],
            tab,
            &mut state,
        );
        frame(vec![Event::PointerMoved(to)], tab, &mut state);
        frame(vec![button(to, false)], tab, &mut state);
        let s = tab.position.selection.unwrap();
        assert_eq!((s.anchor, s.cursor), (17, 15));
        assert!(!state.dragging);
        let from = at(1, 0);
        let middle = at(3, 1);
        let last = at(4, 2);
        frame(
            vec![Event::PointerMoved(from), button(from, true)],
            tab,
            &mut state,
        );
        frame(vec![Event::PointerMoved(middle)], tab, &mut state);
        frame(
            vec![Event::PointerMoved(last), button(last, false)],
            tab,
            &mut state,
        );
        let s = tab.position.selection.unwrap();
        assert_eq!((s.anchor, s.cursor), (1, 36));
        assert!(!state.dragging);
        frame(
            vec![Event::PointerMoved(last), button(last, true)],
            tab,
            &mut state,
        );
        frame(vec![Event::PointerMoved(middle)], tab, &mut state);
        frame(
            vec![Event::PointerMoved(from), button(from, false)],
            tab,
            &mut state,
        );
        let s = tab.position.selection.unwrap();
        assert_eq!((s.anchor, s.cursor), (36, 1));
        assert!(!state.dragging);
        // Real press/release events, two clicks in separate frames.
        tab.position.unit = bineditor_tool_core::AddressUnit::FourBytes;
        for _ in 0..5 {
            frame(vec![], tab, &mut state);
        }
        let (rect, w) = frame(vec![], tab, &mut state);
        let (cell, ascii_cell) = wide_cell(rect, w, 4);
        let left = 10.0 * w + 12.0;
        let hex = |c: u32, r: u32| {
            Pos2::new(
                rect.left() + left + c as f32 * cell + (c / 4) as f32 * 3.0 + cell / 2.0,
                rect.top() + 42.0 + r as f32 * 24.0 + 12.0,
            )
        };
        let ascii = |c: u32, r: u32| {
            Pos2::new(
                rect.left() + left + 16.0 * cell + 9.0 + 12.0 + (c as f32 + 0.5) * ascii_cell,
                rect.top() + 42.0 + r as f32 * 24.0 + 12.0,
            )
        };
        for (p, start, end) in [
            (hex(0, 0), 0, 4),
            (hex(2, 0), 0, 4),
            (hex(3, 0), 0, 4),
            (ascii(5, 0), 4, 8),
            (hex(8, 2), 40, 42),
            (ascii(9, 2), 40, 42),
        ] {
            for _ in 0..10 {
                frame(vec![], tab, &mut state);
            }
            // Both presses and releases are distinct frames within detection time.
            frame(
                vec![Event::PointerMoved(p), button(p, true)],
                tab,
                &mut state,
            );
            frame(vec![button(p, false)], tab, &mut state);
            frame(vec![button(p, true)], tab, &mut state);
            frame(vec![button(p, false)], tab, &mut state);
            let r = tab.position.selection.unwrap().range();
            assert_eq!((r.start(), r.end()), (start, end), "group at {p:?}");
            assert!(!state.dragging);
        }
        // Release outside the data grid and focus loss must not extend
        // a selection from the invalid release position or retain dragging.
        for lost_focus in [false, true] {
            let start = hex(0, 0);
            let middle = hex(5, 1);
            frame(
                vec![Event::PointerMoved(start), button(start, true)],
                tab,
                &mut state,
            );
            frame(vec![Event::PointerMoved(middle)], tab, &mut state);
            let before = tab.position.selection;
            let outside = Pos2::new(rect.right() + 5.0, rect.bottom() + 5.0);
            let mut events = vec![Event::PointerMoved(outside), button(outside, false)];
            if lost_focus {
                events.push(Event::WindowFocused(false));
            }
            frame(events, tab, &mut state);
            assert_eq!(tab.position.selection, before);
            assert!(!state.dragging);
            frame(vec![Event::WindowFocused(true)], tab, &mut state);
        }
        // A committed length update can arrive during a held pointer.
        // The geometry layer receives new bounds independent of the data
        // operation; an empty grid must stop dragging before edge arithmetic.
        let old_bounds = tab.position.bounds;
        let held = hex(1, 0);
        frame(
            vec![Event::PointerMoved(held), button(held, true)],
            tab,
            &mut state,
        );
        assert!(state.dragging);
        tab.position.set_bounds(
            bineditor_tool_core::ByteRange::new(0, 0).unwrap(),
            tab.visible_rows,
        );
        let outside = Pos2::new(rect.right() + 5.0, rect.bottom() + 5.0);
        frame(vec![Event::PointerMoved(outside)], tab, &mut state);
        assert!(!state.dragging);
        assert_eq!(tab.position.selection, None);
        assert_eq!(state.hover, None);
        frame(vec![button(outside, false)], tab, &mut state);
        assert_eq!(tab.position.selection, None);
        tab.position.set_bounds(old_bounds, tab.visible_rows);
        frame(vec![], tab, &mut state);
        assert_eq!(tab.position.selection.unwrap().cursor, 0);
        ws.request_close(Close::All);
    }
    #[test]
    fn narrow_double_row_drag_preserves_byte_column_across_edges() {
        use crate::{
            app::configure_fonts,
            workspace::{OpenRequest, Workspace},
        };
        use bineditor_tool_core::{AddressUnit, OpenOptions};
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let temp = crate::workspace::tests::Temp::new();
        let path = temp.0.join("long.bin");
        std::fs::write(&path, vec![0u8; 16385]).unwrap();
        let ctx = egui::Context::default();
        configure_fonts(&ctx);
        let mut ws = Workspace::default();
        ws.launch_open(
            OpenRequest::selected(path, OpenOptions::default()).unwrap(),
            &ctx,
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ws.opening() {
            ws.poll(&ctx);
            assert!(std::time::Instant::now() < deadline);
        }
        let tab = ws.active_tab_mut().unwrap();
        let opts = GridOptions::default();
        let mut state = GridState::default();
        let mut tick = 0.;
        let mut frame = |events: Vec<egui::Event>, tab: &mut Tab, state: &mut GridState| {
            tick += 0.06;
            let mut rect = Rect::NOTHING;
            let mut rows = 0;
            let mut out = ctx.run_ui(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(680., 440.))),
                    focused: true,
                    time: Some(tick),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (r, n) = draw(Lang::En, ui, tab, state, &opts, (true, false), None);
                    rect = r.rect;
                    rows = n;
                },
            );
            out.textures_delta.clear();
            (rect, rows)
        };
        for unit in [
            AddressUnit::Byte,
            AddressUnit::TwoBytes,
            AddressUnit::FourBytes,
        ] {
            tab.position.unit = unit;
            tab.position.top = 10;
            tab.position.choose(10 * 16 + 12, false, 1);
            let (rect, rows) = frame(vec![], tab, &mut state);
            let width = ctx
                .fonts_mut(|f| f.glyph_width(&FontId::monospace(14.), '0'))
                .max(7.);
            let cell = width * 2. + 6.;
            let x = rect.left()
                + 10. * width
                + 12.
                + 12. * cell
                + (12 / unit.bytes()) as f32 * 3.
                + cell / 2.;
            let start = rect.top() + if unit.bytes() > 1 { 42. } else { 23. };
            let p = Pos2::new(x, start + 12.);
            let event = |pos, pressed| Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::NONE,
            };
            frame(
                vec![Event::PointerMoved(p), event(p, true)],
                tab,
                &mut state,
            );
            let anchor = tab.position.selection.unwrap().anchor;
            assert_eq!(anchor % 16, 12);
            let edge = Pos2::new(x, rect.bottom() + 3.);
            for _ in 0..4 {
                let before = tab.position.top;
                frame(vec![Event::PointerMoved(edge)], tab, &mut state);
                assert!(tab.position.top > before);
                assert_eq!(
                    tab.position.selection.unwrap().cursor,
                    (tab.position.top + rows - 1) * 16 + 12
                );
            }
            let upper = Pos2::new(x, start - 3.);
            frame(vec![Event::PointerMoved(upper)], tab, &mut state);
            assert_eq!(
                tab.position.selection.unwrap().cursor,
                tab.position.top * 16 + 12
            );
            frame(vec![event(upper, false)], tab, &mut state);
            let pos = tab.position.selection;
            frame(vec![Event::PointerMoved(edge)], tab, &mut state);
            assert_eq!(tab.position.selection, pos);
        }
    }
}

#[cfg(test)]
mod grouped_paint_tests {
    use super::*;
    #[test]
    fn grouped_borders_and_data_colors_use_real_painter_output() {
        for (unit, per_byte, expected) in [
            (1, false, 32),
            (2, false, 16),
            (4, false, 8),
            (2, true, 32),
            (4, true, 32),
        ] {
            let ctx = egui::Context::default();
            let stroke = Stroke::new(1., Color32::from_rgb(11, 12, 13));
            let mut frame = ctx.run_ui(egui::RawInput::default(), |ui| {
                for column in 0..16 {
                    let r = Rect::from_min_size(
                        Pos2::new(column as f32 * 10., 20.),
                        Vec2::new(10., 10.),
                    );
                    group_border(ui.painter(), r, stroke, column, unit, per_byte);
                }
            });
            frame.textures_delta.clear();
            let mut vertical = Vec::new();
            for shape in frame.shapes {
                if let egui::Shape::LineSegment {
                    points,
                    stroke: painted,
                } = shape.shape
                    && painted == stroke
                    && points[0].x == points[1].x
                {
                    vertical.push(points[0].x);
                }
            }
            assert_eq!(vertical.len(), expected);
            if unit == 2 && !per_byte {
                assert!(!vertical.contains(&10.));
                assert!(vertical.contains(&20.));
            }
            if unit == 4 && !per_byte {
                assert!(!vertical.contains(&10.));
                assert!(!vertical.contains(&20.));
                assert!(!vertical.contains(&30.));
                assert!(vertical.contains(&40.));
            }
        }
        let dark = egui::Visuals::dark();
        let light = egui::Visuals::light();
        assert_eq!(data_text(&dark), Color32::WHITE);
        assert_eq!(data_text(&light), light.text_color());
    }
}
