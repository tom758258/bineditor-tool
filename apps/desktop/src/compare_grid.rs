//! Comparison viewport independent of the documents' editing viewports.
//!
//! The only coordinate used here is the aligned Byte address. The caller
//! maps bounded read requests and cell lookups back to the source documents.
use crate::grid::GridOptions;
use crate::i18n::Lang;
use crate::model::{Move, Position, Selection};
use crate::workspace::Cell;
use bineditor_tool_core::{AddressUnit, ByteRange, cells_differ};
use eframe::egui::{
    self, Align2, Color32, FontId, Id, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Vec2,
};

#[derive(Clone, Debug)]
pub(crate) struct CompareView {
    pub bounds: [ByteRange; 2],
    pub unit: AddressUnit,
    pub selection: [Option<Selection>; 2],
    pub cursor: Option<u64>,
    pub side: usize,
    pub top: u64,
    pub horizontal: f32,
    pub stacked: bool,
    pub visible_rows: u64,
    /// Changes for intentional side, selection and viewport operations, but
    /// not for resize, language, display unit or automatic positioning.
    pub manual_epoch: u64,
    /// Every actual side, cursor or selection transition (including automatic
    /// navigation) retires prior clipboard/delayed selection authority.
    pub selection_epoch: u64,
    /// Manual positioning, unlike scrolling and side selection, resets that
    /// side's independent search continuation.
    pub location_epoch: [u64; 2],
    pub hits: [Option<ByteRange>; 2],
    pub show_differences: bool,
    pub labels: [String; 2],
    reveal_column: bool,
}
impl CompareView {
    pub fn new(bounds: [ByteRange; 2]) -> Self {
        let mut view = Self {
            bounds,
            unit: AddressUnit::Byte,
            selection: bounds.map(|b| (!b.is_empty()).then(|| Selection::single(b.start()))),
            cursor: (!bounds[0].is_empty()).then(|| bounds[0].start()),
            side: 0,
            top: 0,
            horizontal: 0.,
            stacked: false,
            visible_rows: 1,
            manual_epoch: 0,
            selection_epoch: 0,
            location_epoch: [0; 2],
            hits: [None; 2],
            show_differences: true,
            labels: Default::default(),
            reveal_column: false,
        };
        let union = view.union_bounds();
        view.top = union.start() / 16;
        view.cursor = view
            .cursor
            .or_else(|| (!union.is_empty()).then(|| union.start()));
        if let Some(byte) = view.cursor {
            view.reveal(byte);
        }
        view
    }
    pub fn union_bounds(&self) -> ByteRange {
        match self.bounds.map(|b| b.is_empty()) {
            [true, true] => ByteRange::new(0, 0).unwrap(),
            [true, false] => self.bounds[1],
            [false, true] => self.bounds[0],
            [false, false] => ByteRange::new(
                self.bounds[0].start().min(self.bounds[1].start()),
                self.bounds[0].end().max(self.bounds[1].end()),
            )
            .unwrap(),
        }
    }
    pub fn contains(&self, side: usize, byte: u64) -> bool {
        self.bounds
            .get(side)
            .is_some_and(|b| byte >= b.start() && byte < b.end())
    }
    pub fn selection_for(&self, side: usize) -> Option<Selection> {
        let byte = self.cursor.filter(|&b| self.contains(side, b))?;
        Some(
            self.selection[side]
                .filter(|s| s.cursor == byte && self.contains(side, s.anchor))
                .unwrap_or_else(|| Selection::single(byte)),
        )
    }
    pub fn effective_selection(&self) -> Option<Selection> {
        self.selection_for(self.side)
    }
    fn first_row(&self) -> u64 {
        self.union_bounds().start() / 16
    }
    fn last_row(&self) -> u64 {
        let u = self.union_bounds();
        if u.is_empty() {
            self.first_row()
        } else {
            (u.end() - 1) / 16
        }
    }
    fn max_top(&self) -> u64 {
        self.last_row()
            .saturating_sub(self.visible_rows.saturating_sub(1))
            .max(self.first_row())
    }
    fn clamp_top(&mut self) {
        self.top = self.top.clamp(self.first_row(), self.max_top());
    }
    fn reveal(&mut self, byte: u64) {
        let row = byte / 16;
        if row < self.top {
            self.top = row;
        } else if row >= self.top.saturating_add(self.visible_rows) {
            self.top = row.saturating_sub(self.visible_rows.saturating_sub(1));
        }
        self.clamp_top();
        self.reveal_column = true;
    }
    fn manual(&mut self) {
        self.manual_epoch = self.manual_epoch.wrapping_add(1);
    }
    fn changed_selection(&mut self) {
        self.selection_epoch = self.selection_epoch.wrapping_add(1);
    }
    pub fn set_bounds(&mut self, bounds: [ByteRange; 2]) {
        let old = (self.bounds, self.selection, self.cursor);
        self.bounds = bounds;
        for (side, b) in bounds.into_iter().enumerate() {
            self.selection[side] = if b.is_empty() {
                None
            } else {
                let clamp = |v: u64| v.clamp(b.start(), b.end() - 1);
                self.selection[side].map(|s| Selection {
                    anchor: clamp(s.anchor),
                    cursor: clamp(s.cursor),
                })
            };
        }
        let u = self.union_bounds();
        self.cursor = if u.is_empty() {
            None
        } else {
            Some(
                self.cursor
                    .unwrap_or(u.start())
                    .clamp(u.start(), u.end() - 1),
            )
        };
        self.clamp_top();
        if old != (self.bounds, self.selection, self.cursor) {
            self.changed_selection();
        }
    }
    pub fn set_side(&mut self, side: usize) {
        if side < 2 && side != self.side {
            self.side = side;
            self.manual();
            self.changed_selection();
        }
    }
    fn set_selection(&mut self, selection: Selection, manual: bool) -> bool {
        if !self.contains(self.side, selection.anchor)
            || !self.contains(self.side, selection.cursor)
        {
            return false;
        }
        let before = (self.cursor, self.selection[self.side]);
        self.cursor = Some(selection.cursor);
        self.selection[self.side] = Some(selection);
        self.reveal(selection.cursor);
        if before != (self.cursor, self.selection[self.side]) {
            self.changed_selection();
        }
        if manual {
            self.manual();
            self.location_epoch[self.side] = self.location_epoch[self.side].wrapping_add(1);
        }
        true
    }
    pub fn choose(&mut self, byte: u64, extend: bool) -> bool {
        let anchor = if extend {
            self.effective_selection().map_or(byte, |s| s.anchor)
        } else {
            byte
        };
        self.set_selection(
            Selection {
                anchor,
                cursor: byte,
            },
            true,
        )
    }
    pub fn choose_selection(&mut self, selection: Selection) -> bool {
        self.set_selection(selection, true)
    }
    pub fn choose_range(&mut self, range: ByteRange) -> bool {
        !range.is_empty()
            && self.choose_selection(Selection {
                anchor: range.start(),
                cursor: range.end() - 1,
            })
    }
    pub fn position_at(&mut self, byte: u64) -> bool {
        let u = self.union_bounds();
        if byte < u.start() || byte >= u.end() {
            return false;
        }
        if self.contains(self.side, byte) {
            self.set_selection(Selection::single(byte), false)
        } else {
            if self.cursor != Some(byte) {
                self.changed_selection();
            }
            self.cursor = Some(byte);
            self.reveal(byte);
            true
        }
    }
    pub fn position_hit(&mut self, range: ByteRange) -> bool {
        !range.is_empty()
            && self.set_selection(
                Selection {
                    anchor: range.end() - 1,
                    cursor: range.start(),
                },
                false,
            )
    }
    pub fn key(&mut self, m: Move, extend: bool) -> bool {
        let b = self.bounds[self.side];
        if b.is_empty() {
            return false;
        }
        // Reuse the existing exact integer key/row movement semantics. An
        // out-of-side common cursor isn't a selection; First/Last and explicit
        // jumps remain valid, other movement clamps to the actual side.
        let mut p = Position::new(b);
        p.selection = self.effective_selection().or_else(|| {
            self.cursor
                .map(|v| Selection::single(v.clamp(b.start(), b.end() - 1)))
        });
        p.key(m, extend, self.visible_rows);
        p.selection.is_some_and(|s| self.choose_selection(s))
    }
    pub fn all(&mut self) -> bool {
        self.choose_range(self.bounds[self.side])
    }
    pub fn collapse(&mut self) -> bool {
        self.effective_selection()
            .is_some_and(|s| self.choose(s.cursor, false))
    }
    pub fn visible_range(&self, side: usize) -> ByteRange {
        let b = self.bounds[side];
        let start = self.top.saturating_mul(16).max(b.start()).min(b.end());
        let end = self
            .top
            .saturating_add(self.visible_rows)
            .saturating_mul(16)
            .min(b.end())
            .max(start);
        ByteRange::new(start, end).unwrap()
    }
    fn scroll(&mut self, delta: i64) {
        let old = self.top;
        self.top = self.top.saturating_add_signed(delta);
        self.clamp_top();
        if old != self.top {
            self.manual();
        }
    }
    fn choose_group(&mut self, byte: u64) {
        let g = self.unit.display_address(byte).address;
        if let Ok(r) = self.bounds[self.side].displayed_groups(self.unit, g, g) {
            self.choose_range(r);
        }
    }
    fn drag_to(&mut self, side: usize, anchor: u64, byte: u64) {
        if self.side == side && self.cursor != Some(byte) {
            self.choose_selection(Selection {
                anchor,
                cursor: byte,
            });
        }
    }
}

#[derive(Clone, Copy)]
struct Drag {
    side: usize,
    anchor: u64,
    col: u64,
    last_scroll: f64,
    selection_epoch: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum GridPress {
    Data(usize),
    Context(usize, ContextHit),
    Side(usize),
    Vertical(usize),
    Horizontal,
}
#[derive(Default)]
pub(crate) struct CompareGrid {
    drag: Option<Drag>,
    wheel_owner: bool,
    horizontal_grab: Option<f32>,
    press: Option<GridPress>,
    pub options: GridOptions,
    pub option_highlights: Option<(usize, Vec<u64>)>,
}
/// Spatial result of a secondary click, independently of the old selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContextHit {
    InUnion(u64),
    Outside(Option<u64>),
}
#[derive(Clone, Copy)]
pub(crate) struct GridContext {
    pub side: usize,
    pub hit: ContextHit,
    pub anchor: Pos2,
}
pub(crate) struct GridOutput {
    pub responses: [Response; 2],
    pub hover: Option<(usize, u64)>,
    pub clicked: Option<(usize, u64)>,
    pub context: Option<GridContext>,
    pub scroll_owned: [bool; 2],
}
pub(crate) fn grid_id(side: usize) -> Id {
    Id::unique(("comparison-data-grid", side))
}
impl CompareGrid {
    pub fn reset(&mut self) {
        self.drag = None;
        self.wheel_owner = false;
        self.press = None;
    }
    fn update_drag(
        &mut self,
        view: &mut CompareView,
        layout: Layout,
        p: Pos2,
        time: f64,
        held: bool,
    ) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        // A gesture belongs to the side where it started, even when the
        // pointer crosses the divider. Release uses its actual position and
        // must never auto-scroll beyond that terminal point.
        let top = layout.rect.top() + layout.header;
        let bottom = layout.rect.bottom();
        let outside = p.y < top || p.y >= bottom;
        if held && outside && time - drag.last_scroll >= 0.05 {
            view.scroll(if p.y < top { -1 } else { 1 });
            drag.last_scroll = time;
        }
        let target = if outside {
            let row = if p.y < top {
                view.top
            } else {
                view.top
                    .saturating_add(view.visible_rows.saturating_sub(1))
                    .min(view.last_row())
            };
            Some(row.saturating_mul(16).saturating_add(drag.col))
        } else {
            let x = p.x.clamp(
                (layout.rect.left() + layout.left).min(layout.rect.right() - 0.01),
                layout.rect.right() - 0.01,
            );
            layout.hit(Pos2::new(x, p.y), view).or_else(|| {
                let row = ((p.y - top) / layout.row).floor() as u64;
                Some(
                    view.top
                        .saturating_add(row)
                        .saturating_mul(16)
                        .saturating_add(drag.col),
                )
            })
        };
        if let Some(byte) = target {
            let b = view.bounds[drag.side];
            let byte = byte.clamp(b.start(), b.end() - 1);
            drag.col = byte % 16;
            view.drag_to(drag.side, drag.anchor, byte);
            // The pointer already addresses the displayed HEX or ASCII
            // cell. Re-revealing its HEX column before release would move
            // a different byte underneath the still-held pointer.
            view.reveal_column = false;
            drag.selection_epoch = view.selection_epoch;
        }
        if held {
            self.drag = Some(drag);
        }
    }
    /// Reserve one complete data row (HEX, ASCII when enabled, address,
    /// pane title and headers) on *both* sides before a sibling panel uses
    /// the remaining height. Uses exactly the drawing geometry below.
    #[cfg(test)]
    pub fn minimum_height(&self, ui: &egui::Ui, view: &CompareView) -> f32 {
        let g = GridGeometry::measure(ui, view, &self.options, ui.available_size());
        g.minimum_height(view.stacked)
    }
    pub fn fits(&self, ui: &egui::Ui, view: &CompareView, size: Vec2) -> bool {
        GridGeometry::measure(ui, view, &self.options, size).fits(size, view.stacked)
    }
    pub fn draw(
        &mut self,
        lang: Lang,
        ui: &mut egui::Ui,
        view: &mut CompareView,
        mut read: impl FnMut(usize, u64) -> Cell,
        interactive: bool,
    ) -> GridOutput {
        let before = (view.top, view.horizontal, view.selection_epoch);
        let (font, _, _) = self.options.font_metrics(ui);
        let geometry = GridGeometry::measure(ui, view, &self.options, ui.available_size());
        let GridGeometry {
            width,
            body_width,
            left,
            cell,
            ascii_cell,
            gap,
            unit,
            digits,
            line,
            header,
            title,
            title_in_header,
            row_height,
            below,
            spacing,
            ..
        } = geometry;
        let height = geometry.pane_height(ui.available_height(), view.stacked);
        // Read only whole visible rows. Do not claim a row that is clipped
        // by a sibling panel or by the window being smaller than supported.
        let visible_rows = if geometry.fits(ui.available_size(), view.stacked) {
            ((height - title - header) / row_height).floor().max(0.) as u64
        } else {
            0
        };
        if visible_rows == 0 {
            view.visible_rows = 0;
            self.reset();
            ui.label(lang.text(
                "視窗過小，請調整視窗大小",
                "Not enough space; enlarge the window",
            ));
            let responses = std::array::from_fn(|side| {
                ui.interact(
                    Rect::from_min_size(ui.next_widget_position(), Vec2::ZERO),
                    grid_id(side),
                    Sense::hover(),
                )
            });
            return GridOutput {
                responses,
                hover: None,
                clicked: None,
                context: None,
                scroll_owned: [false; 2],
            };
        }
        let was_visible = view.cursor.is_some_and(|b| {
            b / 16 >= view.top && b / 16 < view.top.saturating_add(view.visible_rows)
        });
        if view.visible_rows != visible_rows {
            view.visible_rows = visible_rows;
            view.clamp_top();
            if was_visible && let Some(b) = view.cursor {
                view.reveal(b);
            }
        }
        let pane_height = (title + header + row_height * visible_rows as f32).min(height.max(1.));
        let total = if view.stacked {
            Vec2::new(width, pane_height * 2. + spacing)
        } else {
            Vec2::new(width * 2. + spacing, pane_height)
        };
        let (area, _) = ui.allocate_exact_size(total, Sense::hover());
        let panes = [
            Rect::from_min_size(area.min, Vec2::new(width, pane_height)),
            Rect::from_min_size(
                area.min
                    + if view.stacked {
                        Vec2::new(0., pane_height + spacing)
                    } else {
                        Vec2::new(width + spacing, 0.)
                    },
                Vec2::new(width, pane_height),
            ),
        ];
        let layouts = panes.map(|pane| Layout {
            rect: Rect::from_min_max(
                Pos2::new(pane.left(), (pane.top() + title).min(pane.bottom())),
                Pos2::new((pane.right() - 18.).max(pane.left()), pane.bottom()),
            ),
            left,
            cell,
            ascii_cell,
            group_gap: gap,
            unit,
            header,
            title_in_header,
            line,
            row: row_height,
            ascii: self.options.ascii,
            below,
            offset: view.horizontal,
        });
        let max_x = crate::grid::horizontal_overflow(layouts[0].data_width(), body_width - left);
        view.horizontal = view.horizontal.clamp(0., max_x);
        if std::mem::take(&mut view.reveal_column)
            && let Some(byte) = view.cursor
        {
            let col = byte % 16;
            let x = col as f32 * cell + (col / unit) as f32 * gap;
            let avail = (body_width - left).max(1.);
            if x < view.horizontal {
                view.horizontal = x;
            } else if x + cell > view.horizontal + avail {
                view.horizontal = (x + cell - avail).clamp(0., max_x);
            }
        }
        let responses = std::array::from_fn(|side| {
            ui.interact(layouts[side].rect, grid_id(side), Sense::click_and_drag())
        });
        for side in 0..2 {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    grid_id(side),
                    egui::EventFilter {
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                        ..Default::default()
                    },
                )
            });
        }
        let (pointer, down, pressed, released, secondary_down, focused, time, delta, events) = ui
            .input(|i| {
                (
                    i.pointer.hover_pos(),
                    i.pointer.primary_down(),
                    i.pointer.primary_pressed(),
                    i.pointer.primary_released(),
                    i.pointer.secondary_down(),
                    i.focused,
                    i.time,
                    i.smooth_scroll_delta,
                    i.events
                        .iter()
                        .filter(|e| {
                            matches!(
                                e,
                                egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>(),
                )
            });
        let interactive = interactive && focused && visible_rows > 0;
        if !interactive
            || self.drag.is_some_and(|d| {
                d.side != view.side
                    || d.selection_epoch != view.selection_epoch
                    || view.bounds[d.side].is_empty()
            })
        {
            self.reset();
        }
        let mut context = None;
        let mut clicked = None;
        let mut scroll_owned = [false; 2];
        // Process both panes before painting either. Native Response owns
        // interaction/click classification; raw events supply the actual
        // position, modifiers and lifetime of the admitted gesture.
        let mut layouts = layouts.map(|mut l| {
            l.offset = view.horizontal;
            l
        });
        if crate::grid::wheel_owned(
            ui,
            &mut self.wheel_owner,
            interactive && self.drag.is_none() && responses.iter().any(Response::hovered),
        ) {
            if delta.y.abs() > 0.01 {
                scroll_owned[1] = true;
                let n = if delta.y.abs() < line {
                    delta.y.signum()
                } else {
                    (delta.y / line).round()
                };
                view.scroll(-(n as i64));
            }
            if delta.x.abs() > 0.01 {
                scroll_owned[0] = true;
                let old = view.horizontal;
                view.horizontal = (view.horizontal - delta.x).clamp(0., max_x);
                if old != view.horizontal {
                    view.manual();
                }
            }
        }
        if scroll_owned[0] || scroll_owned[1] {
            ui.input_mut(|i| {
                if scroll_owned[0] {
                    i.smooth_scroll_delta.x = 0.;
                }
                if scroll_owned[1] {
                    i.smooth_scroll_delta.y = 0.;
                }
            });
        }
        for l in &mut layouts {
            l.offset = view.horizontal;
        }
        let title_rects = std::array::from_fn::<_, 2, _>(|side| {
            let end = if title_in_header {
                Pos2::new(
                    (panes[side].left() + left).min(panes[side].right()),
                    panes[side].top() + header / 2.,
                )
            } else {
                Pos2::new(panes[side].right(), layouts[side].rect.top())
            };
            Rect::from_min_max(panes[side].min, end)
        });
        let titles: [Response; 2] = std::array::from_fn(|side| {
            ui.interact(
                title_rects[side],
                grid_id(side).with("side"),
                Sense::click(),
            )
        });
        // Both vertical bars write the shared u64 top row.
        let bars = layouts.map(|l| {
            Rect::from_min_max(
                Pos2::new(
                    l.rect.right() + 3.,
                    (l.rect.top() + l.header).min(l.rect.bottom()),
                ),
                Pos2::new(l.rect.right() + 15., l.rect.bottom()),
            )
        });
        let min = view.first_row();
        let max = view.max_top();
        let total_rows = (view.last_row() - min + 1) as f32;
        let thumb = |bar: Rect| {
            if min == max {
                bar.height()
            } else {
                (bar.height() * visible_rows as f32 / total_rows)
                    .max(12.)
                    .min(bar.height())
            }
        };
        let bar_responses: [Response; 2] = std::array::from_fn(|side| {
            ui.interact(
                bars[side],
                grid_id(side).with("scroll"),
                Sense::click_and_drag(),
            )
        });
        let set_vertical = |view: &mut CompareView, side: usize, p: Pos2| {
            if min < max {
                let bar = bars[side];
                let h = thumb(bar);
                let fraction =
                    ((p.y - bar.top() - h / 2.) / (bar.height() - h).max(1.)).clamp(0., 1.);
                let top = min
                    + (((max - min) as f64 * f64::from(fraction)).round() as u64).min(max - min);
                if top != view.top {
                    view.top = top;
                    view.manual();
                }
            }
        };
        // One proportional track, using the same offset and viewport for
        // both panes. Keep the existing ordered gesture admission below.
        let mut proposed = view.horizontal;
        let slider = if max_x > 0. {
            let (r, value) = crate::grid::horizontal_bar(
                ui,
                lang,
                grid_id(0).with("shared-horizontal-scroll"),
                (total.x - 18., left, (body_width - left).max(1.), max_x),
                proposed,
                interactive,
                &mut self.horizontal_grab,
            );
            proposed = value;
            Some(r)
        } else {
            self.horizontal_grab = None;
            if self.press == Some(GridPress::Horizontal) {
                self.reset();
            }
            None
        };
        let clip = ui.clip_rect();
        let owns_point = |r: &Response, p: Pos2| {
            r.enabled()
                && clip.contains(p)
                && r.interact_rect.contains(p)
                && ui.ctx().layer_id_at(p) == Some(r.layer_id)
        };
        let accepts_down = |r: &Response, p: Pos2, button| {
            owns_point(r, p)
                && (r.is_pointer_button_down_on()
                    || r.clicked_by(button)
                    || r.drag_started_by(button)
                    || r.drag_stopped_by(button))
        };
        // egui snapshots hit testing at its final interact_pos. It also
        // explicitly does not classify a press and release in one pass as
        // a drag. For the custom data grid only, recognize one complete raw
        // stream against its real clipped, enabled, top-layer Response.
        // This is NOT another click classifier: secondary context and
        // double-click still need genuine egui click classification.
        let completed = |button| {
            let mut start = None;
            let mut end = None;
            let mut moved = false;
            for event in &events {
                match event {
                    egui::Event::PointerButton {
                        pos,
                        button: b,
                        pressed,
                        ..
                    } if *b == button => {
                        if *pressed {
                            if start.is_some() || end.is_some() {
                                return None;
                            }
                            start = Some(*pos);
                        } else {
                            if start.is_none() || end.is_some() {
                                return None;
                            }
                            moved |= start != Some(*pos);
                            end = Some(*pos);
                        }
                    }
                    // An unrelated button would make the native frame's
                    // one click recipient ambiguous. Do not rebind it.
                    egui::Event::PointerButton { .. } => return None,
                    egui::Event::PointerMoved(p) if start.is_some() && end.is_none() => {
                        moved |= start != Some(*p);
                    }
                    _ => {}
                }
            }
            Some((start?, end?, moved))
        };
        let single_primary = completed(egui::PointerButton::Primary);
        let single_secondary = completed(egui::PointerButton::Secondary);
        // The comparison surface has one native click-classification
        // boundary. Egui can attribute a packed click to the final hover
        // response; only an unambiguous complete gesture with both actual
        // endpoints in the original enabled, clipped, top-layer response
        // can borrow classification from another member of this family.
        // Never borrow a global pointer flag, or another layer's response.
        // The horizontal bar retains its own native click/drag classification.
        let click_at = |r: &Response, pos, button, double| {
            let classified = |candidate: &Response| {
                if double {
                    candidate.double_clicked_by(button)
                } else {
                    candidate.clicked_by(button)
                }
            };
            let pair = match button {
                egui::PointerButton::Primary => single_primary,
                egui::PointerButton::Secondary => single_secondary,
                _ => None,
            };
            owns_point(r, pos)
                && (classified(r)
                    || (pair
                        .is_some_and(|(start, end, _)| owns_point(r, start) && owns_point(r, end))
                        && responses.iter().chain(&titles).chain(&bar_responses).any(
                            |candidate| {
                                candidate.enabled()
                                    && candidate.layer_id == r.layer_id
                                    && clip.intersects(candidate.interact_rect)
                                    && classified(candidate)
                            },
                        )))
        };
        let primary_click_at =
            |r: &Response, pos| click_at(r, pos, egui::PointerButton::Primary, false);
        let primary_down_at = |r: &Response, pos| {
            accepts_down(r, pos, egui::PointerButton::Primary) || primary_click_at(r, pos)
        };
        let mut horizontal_release = false;
        if interactive {
            for event in events {
                match event {
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers,
                    } => {
                        self.reset();
                        horizontal_release = false;
                        if slider
                            .as_ref()
                            .is_some_and(|r| accepts_down(r, pos, egui::PointerButton::Primary))
                        {
                            self.press = Some(GridPress::Horizontal);
                            continue;
                        }
                        for side in 0..2 {
                            if primary_down_at(&bar_responses[side], pos) {
                                self.press = Some(GridPress::Vertical(side));
                                break;
                            }
                            if primary_down_at(&titles[side], pos) {
                                self.press = Some(GridPress::Side(side));
                                break;
                            }
                            if (primary_down_at(&responses[side], pos)
                                || (single_primary.is_some_and(|(_, _, moved)| moved)
                                    && owns_point(&responses[side], pos)))
                                && let Some(byte) = layouts[side].hit(pos, view)
                            {
                                self.press = Some(GridPress::Data(side));
                                clicked = Some((side, byte));
                                view.set_side(side);
                                if view.choose(byte, modifiers.shift) {
                                    let selected = view.effective_selection().unwrap();
                                    self.drag = Some(Drag {
                                        side,
                                        anchor: selected.anchor,
                                        col: byte % 16,
                                        last_scroll: time,
                                        selection_epoch: view.selection_epoch,
                                    });
                                } else {
                                    view.position_at(byte);
                                    view.manual();
                                    view.location_epoch[side] =
                                        view.location_epoch[side].wrapping_add(1);
                                }
                                view.reveal_column = false;
                                responses[side].request_focus();
                                break;
                            }
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Secondary,
                        pressed: true,
                        ..
                    } => {
                        self.reset();
                        horizontal_release = false;
                        context = None;
                        for side in 0..2 {
                            if (accepts_down(&responses[side], pos, egui::PointerButton::Secondary)
                                || click_at(
                                    &responses[side],
                                    pos,
                                    egui::PointerButton::Secondary,
                                    false,
                                ))
                                && let Some(hit) = layouts[side].context_hit(pos, view)
                            {
                                self.press = Some(GridPress::Context(side, hit));
                                break;
                            }
                        }
                    }
                    egui::Event::PointerMoved(pos) => {
                        // Movement belongs only to a currently held owner.
                        // In particular a move after its release is hover.
                        match self.press {
                            Some(GridPress::Data(side)) => {
                                self.update_drag(view, layouts[side], pos, time, true);
                            }
                            Some(GridPress::Vertical(side))
                                if bar_responses[side].dragged_by(egui::PointerButton::Primary)
                                    || bar_responses[side]
                                        .drag_stopped_by(egui::PointerButton::Primary) =>
                            {
                                set_vertical(view, side, pos);
                            }
                            _ => {}
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        ..
                    } => {
                        match self.press {
                            Some(GridPress::Data(side)) => {
                                if click_at(
                                    &responses[side],
                                    pos,
                                    egui::PointerButton::Primary,
                                    true,
                                ) && self.drag.is_some_and(|d| d.side == side)
                                    && let Some(byte) = layouts[side].hit(pos, view)
                                {
                                    view.set_side(side);
                                    view.choose_group(byte);
                                    view.reveal_column = false;
                                } else {
                                    self.update_drag(view, layouts[side], pos, time, false);
                                }
                            }
                            Some(GridPress::Side(side)) if primary_click_at(&titles[side], pos) => {
                                view.set_side(side);
                                responses[side].request_focus();
                            }
                            Some(GridPress::Vertical(side))
                                if primary_click_at(&bar_responses[side], pos)
                                    || bar_responses[side]
                                        .drag_stopped_by(egui::PointerButton::Primary) =>
                            {
                                set_vertical(view, side, pos);
                            }
                            Some(GridPress::Horizontal) => horizontal_release = true,
                            _ => {}
                        }
                        if !matches!(self.press, Some(GridPress::Context(..))) {
                            self.reset();
                        }
                    }
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Secondary,
                        pressed: false,
                        ..
                    } => {
                        if let Some(GridPress::Context(side, hit)) = self.press {
                            // The clicked Response and both actual spatial
                            // endpoints must agree. Never use later hover.
                            if click_at(
                                &responses[side],
                                pos,
                                egui::PointerButton::Secondary,
                                false,
                            ) && layouts[side].context_hit(pos, view) == Some(hit)
                            {
                                view.set_side(side);
                                if let ContextHit::InUnion(byte) = hit {
                                    let keep = view.effective_selection().is_some_and(|s| {
                                        byte >= s.range().start() && byte < s.range().end()
                                    });
                                    if !keep && !view.choose(byte, false) {
                                        view.position_at(byte);
                                        view.manual();
                                        view.location_epoch[side] =
                                            view.location_epoch[side].wrapping_add(1);
                                    }
                                }
                                view.reveal_column = false;
                                context = Some(GridContext {
                                    side,
                                    hit,
                                    anchor: pos,
                                });
                                responses[side].request_focus();
                            }
                            self.reset();
                        }
                    }
                    _ => {}
                }
            }
            // A held stationary pointer at an edge continues auto-scrolling.
            // It cannot run after the ordered release consumed the token.
            if down
                && let Some(GridPress::Data(side)) = self.press
                && let Some(pos) = pointer
            {
                self.update_drag(view, layouts[side], pos, time, true);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(50));
            }
            if let Some(r) = &slider {
                let keyboard = !down && !pressed && !released && r.has_focus();
                if (self.press == Some(GridPress::Horizontal) || horizontal_release || keyboard)
                    && proposed != view.horizontal
                {
                    view.horizontal = proposed;
                    view.manual();
                }
            }
        }
        if let Some(r) = &slider {
            crate::grid::paint_horizontal_bar(
                ui,
                lang,
                r,
                (body_width - left).max(1.),
                max_x,
                view.horizontal,
                interactive,
            );
        }
        let held = match self.press {
            Some(GridPress::Context(..)) => secondary_down,
            Some(_) => down,
            None => false,
        };
        if !held {
            self.reset();
        }
        for l in &mut layouts {
            l.offset = view.horizontal;
        }
        let hover = if self.options.hover && interactive && focused {
            responses.iter().enumerate().find_map(|(side, r)| {
                r.hovered()
                    .then(|| {
                        pointer
                            .and_then(|p| layouts[side].hit(p, view))
                            .map(|byte| (side, byte))
                    })
                    .flatten()
            })
        } else {
            None
        };
        let visuals = ui.visuals().clone();
        for side in 0..2 {
            let bar = bars[side];
            let h = thumb(bar);
            let fraction = if min == max {
                0.
            } else {
                (view.top - min) as f64 / (max - min) as f64
            };
            ui.painter().rect_filled(bar, 2., visuals.faint_bg_color);
            ui.painter().rect_filled(
                Rect::from_min_size(
                    Pos2::new(bar.left(), bar.top() + (bar.height() - h) * fraction as f32),
                    Vec2::new(bar.width(), h),
                ),
                2.,
                visuals.widgets.inactive.fg_stroke.color,
            );
            if side == view.side {
                ui.painter().rect_stroke(
                    panes[side],
                    0.,
                    Stroke::new(1.5, visuals.selection.stroke.color),
                    StrokeKind::Inside,
                );
            }
        }
        // Read each aligned cell at most once per side and frame. Both HEX
        // and ASCII use this same snapshot, including difference marks.
        let mut values = Vec::with_capacity((visible_rows * 16) as usize);
        let union = view.union_bounds();
        for row in 0..visible_rows {
            let Some(base) = view.top.checked_add(row).and_then(|r| r.checked_mul(16)) else {
                break;
            };
            if union.is_empty() || base >= union.end() {
                break;
            }
            for col in 0..16 {
                let byte = base + col;
                let pair = std::array::from_fn(|side| {
                    if view.contains(side, byte) {
                        read(side, byte)
                    } else {
                        Cell::Outside
                    }
                });
                values.push((row, col, byte, pair));
            }
        }
        if let Some((side, b)) = hover {
            let d = view.unit.display_address(b);
            let val = values
                .iter()
                .find_map(|&(_, _, byte, pair)| (byte == b).then_some(pair[side]))
                .unwrap_or(Cell::Outside);
            responses[side].clone().on_hover_text(format!(
                "{} · 0x{:X} +{} / {} 0x{:X} · {}",
                if side == 0 { "A" } else { "B" },
                d.address,
                d.offset,
                lang.text("位元組", "Byte"),
                b,
                val.label(lang)
            ));
        }
        for (side, layout) in layouts.into_iter().enumerate() {
            paint(
                ui,
                lang,
                layout,
                view,
                side,
                &font,
                digits,
                &self.options,
                &values,
                self.option_highlights
                    .as_ref()
                    .filter(|(s, _)| *s == side && view.side == side)
                    .map_or(&[], |(_, bytes)| bytes.as_slice()),
            );
        }
        for side in 0..2 {
            let label = format!(
                "{}{}  {}",
                if side == 0 { "A" } else { "B" },
                if side == view.side {
                    lang.text(" · 作用側", " · Active")
                } else {
                    ""
                },
                view.labels[side]
            );
            let label_painter = ui.painter().with_clip_rect(title_rects[side]);
            label_painter.text(
                Pos2::new(title_rects[side].left() + 4., title_rects[side].center().y),
                Align2::LEFT_CENTER,
                &label,
                FontId::proportional(13.),
                visuals.text_color(),
            );
            titles[side].clone().on_hover_text(label);
        }
        if before != (view.top, view.horizontal, view.selection_epoch) {
            ui.ctx().request_repaint();
        }
        GridOutput {
            responses,
            hover,
            clicked: clicked
                .filter(|(side, byte)| *side == view.side && view.cursor == Some(*byte)),
            context,
            scroll_owned,
        }
    }
}

/// Shared size calculation for actual drawing and the caller's panel budget.
#[derive(Clone, Copy)]
struct GridGeometry {
    width: f32,
    body_width: f32,
    left: f32,
    cell: f32,
    ascii_cell: f32,
    gap: f32,
    unit: u64,
    digits: usize,
    line: f32,
    header: f32,
    title: f32,
    title_in_header: bool,
    row_height: f32,
    below: bool,
    spacing: f32,
    controls: f32,
}
impl GridGeometry {
    fn measure(ui: &egui::Ui, view: &CompareView, options: &GridOptions, size: Vec2) -> Self {
        let (_, cw, font_height) = options.font_metrics(ui);
        let unit = view.unit.bytes();
        let digits = format!("{:X}", view.union_bounds().end().saturating_sub(1) / unit)
            .len()
            .max(8);
        let left = (digits as f32 + 2.) * cw + 6.;
        let available = size.x;
        let spacing = 6.;
        let width = if view.stacked {
            available
        } else {
            (available - spacing) * 0.5
        }
        .max(1.);
        // On a short window even a wide stacked pane needs compact padding
        // so the ASCII can remain beside HEX instead of using a second row.
        // Short windows retain the selected data font and use compact row metrics for readability.
        let compact = width < 500. || ui.ctx().content_rect().height() <= 500.;
        let cell = cw * 2. + if compact { 1. } else { 6. };
        let ascii_cell = cw + 1.;
        let gap = if compact { 1. } else { 3. };
        let hex_width = 16. * cell + (16 / unit - 1) as f32 * gap;
        let body_width = (width - 18.).max(1.);
        let below = options.ascii && left + hex_width + 8. + 16. * ascii_cell > body_width;
        let short = ui.ctx().content_rect().height() <= 500.;
        let line = (f32::from(options.data_size)
            + if short { 4. } else { 6. }
            + [-2., 0., 5.][usize::from(options.spacing.min(2))])
        .max(font_height);
        let header = if options.columns {
            if unit > 1 && options.sub_columns {
                line * 1.75
            } else {
                line
            }
        } else {
            0.
        };
        let title = line;
        let row_height = if below { line * 2. } else { line };
        let data_width = if options.ascii && !below {
            hex_width + 8. + 16. * ascii_cell
        } else {
            hex_width
        };
        let controls_height = crate::grid::HORIZONTAL_BAR_HEIGHT + ui.spacing().item_spacing.y;
        let controls_for = |data_width| {
            if crate::grid::horizontal_overflow(data_width, body_width - left) > 0. {
                controls_height
            } else {
                0.
            }
        };
        let controls = controls_for(data_width);
        let mut geometry = Self {
            width,
            body_width,
            left,
            cell,
            ascii_cell,
            gap,
            unit,
            digits,
            line,
            header,
            title,
            title_in_header: false,
            row_height,
            below,
            spacing,
            controls,
        };
        // A large-font comparison can be shorter than two full panes.
        // Reclaim title/header padding first, retaining the selected fonts
        // and data row spacing. Only if two complete rows still cannot fit
        // use the same synchronized horizontal scroll for ASCII and HEX.
        let available_height = size.y;
        if short
            && (options.data_size > 14
                || egui::TextStyle::Body.resolve(ui.style()).size > 14.
                || options.spacing > 1)
            && geometry.minimum_height(view.stacked) > available_height
        {
            let title_line = ui.fonts_mut(|f| f.row_height(&FontId::proportional(13.))) + 2.;
            geometry.title = geometry.title.min(title_line);
            if options.columns {
                geometry.header = if unit > 1 && options.sub_columns {
                    font_height * 2.
                } else {
                    font_height
                };
            }
            if geometry.below && geometry.minimum_height(view.stacked) > available_height {
                geometry.below = false;
                geometry.row_height = line;
                geometry.controls = controls_for(hex_width + 8. + 16. * ascii_cell);
            }
            if geometry.minimum_height(view.stacked) > available_height
                && options.columns
                && unit > 1
                && options.sub_columns
            {
                // Two header lines already exist. The left column can hold
                // the pane name on the first and Address on the second.
                geometry.title = 0.;
                geometry.title_in_header = true;
            }
            if view.stacked && geometry.minimum_height(view.stacked) > available_height {
                geometry.spacing = 2.;
            }
        }
        geometry
    }
    fn minimum_height(self, stacked: bool) -> f32 {
        let pane = self.title + self.header + self.row_height;
        self.controls
            + if stacked {
                pane * 2. + self.spacing
            } else {
                pane
            }
    }
    fn fits(self, size: Vec2, stacked: bool) -> bool {
        size.x > 0.
            && self.body_width - self.left >= self.cell
            && size.y >= self.minimum_height(stacked)
    }
    fn pane_height(self, available: f32, stacked: bool) -> f32 {
        if stacked {
            (available - self.controls - self.spacing) * 0.5
        } else {
            available - self.controls
        }
        .max(1.)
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
    header: f32,
    title_in_header: bool,
    line: f32,
    row: f32,
    ascii: bool,
    below: bool,
    offset: f32,
}
impl Layout {
    fn hex_width(self) -> f32 {
        16. * self.cell + (16 / self.unit - 1) as f32 * self.group_gap
    }
    fn hex_x(self, col: u64) -> f32 {
        self.rect.left() + self.left - self.offset
            + col as f32 * self.cell
            + (col / self.unit) as f32 * self.group_gap
    }
    fn ascii_x(self, col: u64) -> f32 {
        self.rect.left() + self.left - self.offset
            + if self.below {
                0.
            } else {
                self.hex_width() + 8.
            }
            + col as f32 * self.ascii_cell
    }
    fn data_width(self) -> f32 {
        if self.ascii && !self.below {
            self.hex_width() + 8. + 16. * self.ascii_cell
        } else {
            self.hex_width()
        }
    }
    fn row_y(self, row: u64) -> f32 {
        self.rect.top() + self.header + row as f32 * self.row
    }
    fn hit(self, p: Pos2, view: &CompareView) -> Option<u64> {
        match self.context_hit(p, view)? {
            ContextHit::InUnion(byte) => Some(byte),
            ContextHit::Outside(_) => None,
        }
    }
    fn context_hit(self, p: Pos2, view: &CompareView) -> Option<ContextHit> {
        if !self.rect.contains(p)
            || p.x < self.rect.left() + self.left
            || p.y < self.rect.top() + self.header
        {
            return None;
        }
        let y = p.y - self.rect.top() - self.header;
        let row = (y / self.row).floor() as u64;
        if row >= view.visible_rows {
            return None;
        }
        let ascii_row = self.below && y - row as f32 * self.row >= self.line;
        for col in 0..16 {
            let hx = self.hex_x(col);
            let ax = self.ascii_x(col);
            if (!ascii_row && p.x >= hx && p.x < hx + self.cell)
                || (self.ascii
                    && (!self.below || ascii_row)
                    && p.x >= ax
                    && p.x < ax + self.ascii_cell)
            {
                let byte = view
                    .top
                    .checked_add(row)
                    .and_then(|r| r.checked_mul(16))
                    .and_then(|start| start.checked_add(col));
                let u = view.union_bounds();
                return Some(match byte {
                    Some(byte) if byte >= u.start() && byte < u.end() => ContextHit::InUnion(byte),
                    _ => ContextHit::Outside(byte),
                });
            }
        }
        None
    }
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
/// None means the values are not yet known and must not be declared equal
/// or different. A definite nonexistent/outside value is the same as a gap.
fn different(a: Cell, b: Cell) -> Option<bool> {
    let known = |cell| match cell {
        Cell::Data(b) => Some(Some(b)),
        Cell::Gap | Cell::Outside => Some(None),
        Cell::Pending | Cell::Unavailable => None,
    };
    Some(cells_differ(known(a)?, known(b)?))
}
#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &egui::Ui,
    lang: Lang,
    l: Layout,
    view: &CompareView,
    side: usize,
    font: &FontId,
    digits: usize,
    options: &GridOptions,
    values: &[(u64, u64, u64, [Cell; 2])],
    option_highlights: &[u64],
) {
    let v = ui.visuals();
    let p = ui.painter_at(l.rect);
    let data = p.with_clip_rect(Rect::from_min_max(
        Pos2::new((l.rect.left() + l.left).min(l.rect.right()), l.rect.top()),
        l.rect.max,
    ));
    let text = crate::grid::data_text(v);
    let weak = v.weak_text_color();
    let border = Stroke::new(0.5, v.widgets.noninteractive.bg_stroke.color);
    let (sel, diff, hit, current) = if v.dark_mode {
        (
            Color32::from_rgb(24, 105, 105),
            Color32::from_rgb(255, 190, 105),
            Color32::from_rgb(213, 159, 255),
            Color32::from_rgb(45, 52, 60),
        )
    } else {
        (
            Color32::from_rgb(140, 225, 217),
            Color32::from_rgb(145, 62, 0),
            Color32::from_rgb(112, 34, 189),
            Color32::from_rgb(224, 233, 242),
        )
    };
    p.rect_filled(l.rect, 0., v.extreme_bg_color);
    if options.columns {
        p.text(
            Pos2::new(
                l.rect.left() + 3.,
                l.rect.top()
                    + if l.title_in_header {
                        l.header * 0.75
                    } else if l.unit > 1 && options.sub_columns {
                        l.header * 0.25
                    } else {
                        l.header / 2.
                    },
            ),
            Align2::LEFT_CENTER,
            lang.text("位址", "Address"),
            font.clone(),
            text,
        );
        for col in 0..16 {
            let x = l.hex_x(col);
            if col % l.unit == 0 {
                data.text(
                    Pos2::new(
                        x + l.cell / 2.,
                        l.rect.top()
                            + if l.unit > 1 && options.sub_columns {
                                l.header * 0.25
                            } else {
                                l.header / 2.
                            },
                    ),
                    Align2::CENTER_CENTER,
                    format!("+{:X}", col / l.unit),
                    font.clone(),
                    text,
                );
            }
            if l.unit > 1 && options.sub_columns {
                data.text(
                    Pos2::new(x + l.cell / 2., l.rect.top() + l.header * 0.75),
                    Align2::CENTER_CENTER,
                    format!("{col:X}"),
                    font.clone(),
                    weak,
                );
            }
        }
        if l.ascii && !l.below {
            data.text(
                Pos2::new(
                    l.ascii_x(0),
                    l.rect.top()
                        + if l.unit > 1 && options.sub_columns {
                            l.header * 0.25
                        } else {
                            l.header / 2.
                        },
                ),
                Align2::LEFT_CENTER,
                "ASCII",
                font.clone(),
                text,
            );
        }
    }
    let selection = view.selection_for(side).map(|s| s.range());
    for &(r, col, byte, pair) in values {
        let y = l.row_y(r);
        if col == 0 {
            if options.current_row && view.cursor.is_some_and(|b| b / 16 == byte / 16) {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(l.rect.left(), y),
                        Vec2::new(l.rect.width(), l.row),
                    ),
                    0.,
                    current,
                );
            }
            p.text(
                Pos2::new(l.rect.left() + 3., y + l.line / 2.),
                Align2::LEFT_CENTER,
                format!("0x{:0digits$X}", byte / l.unit),
                font.clone(),
                text,
            );
        }
        let value = pair[side];
        let selected = selection.is_some_and(|s| byte >= s.start() && byte < s.end());
        let marked = view.show_differences && different(pair[0], pair[1]) == Some(true);
        let hex = Rect::from_min_size(Pos2::new(l.hex_x(col), y), Vec2::new(l.cell, l.line));
        let ascii = Rect::from_min_size(
            Pos2::new(l.ascii_x(col), y + if l.below { l.line } else { 0. }),
            Vec2::new(l.ascii_cell, l.line),
        );
        for (area, is_ascii) in [(hex, false), (ascii, true)] {
            if is_ascii && !l.ascii {
                continue;
            }
            let (fill, ink) = if v.dark_mode {
                (Color32::from_rgb(123, 27, 48), Color32::WHITE)
            } else {
                (
                    Color32::from_rgb(255, 194, 209),
                    Color32::from_rgb(103, 0, 25),
                )
            };
            if marked {
                data.rect_filled(area, 0., fill);
                if selected {
                    data.rect_stroke(
                        area.shrink(1.),
                        0.,
                        Stroke::new(
                            1.5,
                            if v.dark_mode {
                                Color32::LIGHT_BLUE
                            } else {
                                Color32::DARK_BLUE
                            },
                        ),
                        StrokeKind::Inside,
                    );
                }
            } else if selected {
                data.rect_filled(area, 1., sel);
            }
            if options.lines {
                crate::grid::group_border(&data, area, border, col, l.unit, options.grid_per_byte);
            }
            if marked {
                data.line_segment(
                    [
                        Pos2::new(area.left() + 1., area.bottom() - 2.),
                        Pos2::new(area.right() - 1., area.bottom() - 2.),
                    ],
                    Stroke::new(2., diff),
                );
            }
            data.text(
                area.center(),
                Align2::CENTER_CENTER,
                glyph(value, is_ascii),
                font.clone(),
                if marked {
                    ink
                } else if matches!(value, Cell::Data(_)) {
                    text
                } else {
                    weak
                },
            );
            if view.show_differences
                && matches!(value, Cell::Data(_))
                && view.hits[side].is_some_and(|s| byte >= s.start() && byte < s.end())
            {
                let rect = area.shrink(3.);
                for (a, b) in [
                    (rect.left_top(), rect.right_top()),
                    (rect.right_top(), rect.right_bottom()),
                    (rect.right_bottom(), rect.left_bottom()),
                    (rect.left_bottom(), rect.left_top()),
                ] {
                    let n = ((b - a).length() / 3.).ceil() as usize;
                    for i in 0..n {
                        data.circle_filled(a.lerp(b, i as f32 / n as f32), 0.9, hit);
                    }
                }
            }
            if view.contains(side, byte) && option_highlights.contains(&byte) {
                let color = if v.dark_mode {
                    Color32::from_rgb(78, 217, 204)
                } else {
                    Color32::from_rgb(0, 120, 106)
                };
                let rect = area.shrink(4.);
                data.line_segment([rect.left_top(), rect.right_top()], Stroke::new(2., color));
            }
            if view.cursor == Some(byte) {
                data.rect_stroke(area, 0., Stroke::new(1.5, text), StrokeKind::Inside);
            }
        }
    }
    p.line_segment(
        [
            Pos2::new(l.rect.left() + l.left, l.rect.top()),
            Pos2::new(l.rect.left() + l.left, l.rect.bottom()),
        ],
        border,
    );
}

impl Default for CompareView {
    fn default() -> Self {
        Self::new([ByteRange::new(0, 0).unwrap(); 2])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(a: u64, b: u64) -> ByteRange {
        ByteRange::new(a, b).unwrap()
    }
    #[test]
    fn independent_side_selection_never_reuses_misaligned_range() {
        let mut v = CompareView::new([r(0x1003, 0x1006), r(0x1003, 0x1007)]);
        v.choose_selection(Selection {
            anchor: 0x1005,
            cursor: 0x1004,
        });
        let a = v.effective_selection();
        v.set_side(1);
        assert_eq!(v.effective_selection(), Some(Selection::single(0x1004)));
        v.set_side(0);
        assert_eq!(v.effective_selection(), a);
        v.set_side(1);
        v.choose(0x1006, false);
        v.set_side(0);
        assert_eq!(v.effective_selection(), None);
        assert!(v.key(Move::Last, false));
        assert_eq!(v.effective_selection(), Some(Selection::single(0x1005)));
        assert!(v.all());
        assert_eq!(v.effective_selection().unwrap().range(), r(0x1003, 0x1006));
    }
    #[test]
    fn automatic_navigation_never_claims_manual_authority() {
        let mut v = CompareView::new([r(0, 3), r(0, 4)]);
        v.hits[0] = Some(r(1, 2));
        let before = v.selection_epoch;
        assert!(v.position_at(3));
        assert_eq!(v.effective_selection(), None);
        assert_ne!(v.selection_epoch, before);
        assert_eq!(v.manual_epoch, 0);
        assert_eq!(v.location_epoch, [0, 0]);
        assert_eq!(v.hits[0], Some(r(1, 2)));
        assert!(v.position_hit(r(1, 3)));
        assert_eq!(v.effective_selection().unwrap().range(), r(1, 3));
        assert_eq!(v.manual_epoch, 0);
        v.choose(0, false);
        v.choose(1, false);
        assert_eq!(v.location_epoch, [2, 0]);
        assert_ne!(v.manual_epoch, 0);
    }
    #[test]
    fn empty_and_high_end_viewport_requests_are_bounded() {
        let mut v = CompareView::new([r(123, 123), r(u64::MAX - 3, u64::MAX)]);
        assert_eq!(v.union_bounds(), r(u64::MAX - 3, u64::MAX));
        assert_eq!(v.visible_range(0), r(123, 123));
        assert_eq!(v.visible_range(1), r(u64::MAX - 3, u64::MAX));
        assert!(!v.all());
        v.set_side(1);
        assert!(v.key(Move::Last, false));
        assert_eq!(v.cursor, Some(u64::MAX - 1));
        v.unit = AddressUnit::FourBytes;
        v.choose_group(u64::MAX - 1);
        assert_eq!(
            v.effective_selection().unwrap().range(),
            r(u64::MAX - 3, u64::MAX)
        );
        v.set_bounds([r(0, 0), r(0, 0)]);
        assert!(v.union_bounds().is_empty());
        assert_eq!(v.cursor, None);
    }
    #[test]
    fn difference_fills_cover_hex_and_ascii_on_both_sides() {
        for dark in [false, true] {
            let ctx = egui::Context::default();
            let mut view = CompareView::new([r(0, 80); 2]);
            view.cursor = Some(0x25);
            view.hits[0] = Some(r(0x25, 0x26));
            let mut grid = CompareGrid::default();
            ctx.set_visuals(if dark {
                egui::Visuals::dark()
            } else {
                egui::Visuals::light()
            });
            view.choose_selection(Selection::single(0x25));
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1700., 700.))),
                    ..Default::default()
                },
                |ui| {
                    grid.draw(
                        Lang::En,
                        ui,
                        &mut view,
                        |side, b| {
                            Cell::Data(if side == 1 && matches!(b, 0x25 | 0x28 | 0x29) {
                                0xbf
                            } else {
                                0xb7
                            })
                        },
                        true,
                    );
                },
            );
            out.textures_delta.clear();
            let fill = if dark {
                Color32::from_rgb(123, 27, 48)
            } else {
                Color32::from_rgb(255, 194, 209)
            };
            assert_eq!(out.shapes.iter().filter(|s|matches!(&s.shape,egui::Shape::Rect(rect) if rect.fill==fill && s.clip_rect.contains(rect.rect.center()))).count(),12);
        }
    }
    #[test]
    fn compare_marks_only_definite_values() {
        use Cell::*;
        for (a, b, expected) in [
            (Data(0xff), Gap, Some(true)),
            (Data(0xff), Outside, Some(true)),
            (Gap, Outside, Some(false)),
            (Data(1), Data(1), Some(false)),
            (Data(1), Data(2), Some(true)),
            (Pending, Data(1), None),
            (Gap, Unavailable, None),
        ] {
            assert_eq!(different(a, b), expected);
            assert_eq!(different(b, a), expected);
        }
    }
    #[test]
    fn actual_frames_share_rows_and_keep_drag_and_side_ownership() {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for (stacked, size) in [
            (false, Vec2::new(1060., 640.)),
            (true, Vec2::new(680., 440.)),
        ] {
            let ctx = egui::Context::default();
            crate::app::configure_fonts(&ctx);
            let mut v = CompareView::new([r(0, 16_384); 2]);
            v.stacked = stacked;
            let mut grid = CompareGrid::default();
            let mut tick = 0.;
            let mut frame = |events: Vec<Event>, v: &mut CompareView, grid: &mut CompareGrid| {
                tick += 0.06;
                let mut rects = [Rect::NOTHING; 2];
                let mut read = [Vec::new(), Vec::new()];
                let mut char_width = 0.;
                let mut output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        time: Some(tick),
                        focused: !events
                            .iter()
                            .any(|e| matches!(e, Event::WindowFocused(false))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let o = grid.draw(
                            Lang::En,
                            ui,
                            v,
                            |side, byte| {
                                read[side].push(byte);
                                Cell::Data((byte % 256) as u8)
                            },
                            true,
                        );
                        for (rect, response) in rects.iter_mut().zip(o.responses) {
                            *rect = response.rect;
                        }
                        char_width = ui
                            .fonts_mut(|f| f.glyph_width(&FontId::monospace(14.), '0'))
                            .max(7.);
                    },
                );
                output.textures_delta.clear();
                assert_eq!(read[0], read[1], "both panes read the same aligned rows");
                assert_eq!(
                    read[0].len(),
                    read[0]
                        .iter()
                        .copied()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len(),
                    "each cell read once"
                );
                (rects, char_width)
            };
            let (rects, cw) = frame(vec![], &mut v, &mut grid);
            let at = |s: usize, col: u32, row: u32| {
                let pane = rects[s];
                let width = pane.width() + 18.;
                let compact = width < 500. || size.y <= 500.;
                let cell = cw * 2. + if compact { 1. } else { 6. };
                let gap = if compact { 1. } else { 3. };
                let below =
                    10. * cw + 6. + 16. * cell + 15. * gap + 8. + 16. * (cw + 1.) > pane.width();
                Pos2::new(
                    pane.left() + 10. * cw + 6. + col as f32 * (cell + gap) + cell / 2.,
                    pane.top()
                        + if size.y <= 500. {
                            18. + row as f32 * if below { 36. } else { 18. } + 9.
                        } else {
                            20. + row as f32 * if below { 40. } else { 20. } + 10.
                        },
                )
            };
            let b = at(1, 2, 0);
            frame(
                vec![Event::PointerMoved(b), button(b, true), button(b, false)],
                &mut v,
                &mut grid,
            );
            assert_eq!((v.side, v.cursor), (1, Some(2)));
            let a = at(0, 1, 0);
            let a2 = at(0, 3, 1);
            frame(
                vec![Event::PointerMoved(a), button(a, true)],
                &mut v,
                &mut grid,
            );
            frame(vec![Event::PointerMoved(a2)], &mut v, &mut grid);
            assert_eq!(
                v.effective_selection(),
                Some(Selection {
                    anchor: 1,
                    cursor: 19
                })
            );
            frame(vec![Event::PointerMoved(b)], &mut v, &mut grid);
            assert_eq!(v.side, 0);
            assert_eq!(v.effective_selection().unwrap().anchor, 1);
            frame(vec![button(b, false)], &mut v, &mut grid);
            let after = (v.top, v.selection_epoch);
            frame(vec![], &mut v, &mut grid);
            assert_eq!((v.top, v.selection_epoch), after);
            assert!(grid.drag.is_none());
            // A held pointer from a prior side/epoch may not dispatch on release.
            v.top = 0;
            v.horizontal = 0.;
            frame(
                vec![Event::PointerMoved(a), button(a, true)],
                &mut v,
                &mut grid,
            );
            v.set_side(1);
            let before = v.selection_epoch;
            frame(vec![button(a, false)], &mut v, &mut grid);
            assert_eq!(v.side, 1);
            assert_eq!(v.selection_epoch, before);
            v.top = 0;
            v.horizontal = 0.;
            let b = at(1, 2, 0);
            frame(
                vec![
                    Event::PointerMoved(b),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: Vec2::new(0., -160.),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: Modifiers::NONE,
                    },
                ],
                &mut v,
                &mut grid,
            );
            assert!(v.top > 0, "scrolling second pane advances both panes");
        }
    }
    #[test]
    fn horizontal_scrollbar_comparison_is_shared_without_retargeting() {
        use egui::{Event, Modifiers, PointerButton, RawInput};
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for stacked in [false, true] {
            let ctx = egui::Context::default();
            crate::app::configure_fonts(&ctx);
            let mut v = CompareView::new([r(0, 64); 2]);
            v.stacked = stacked;
            v.unit = AddressUnit::TwoBytes;
            v.set_side(1);
            let mut grid = CompareGrid {
                options: GridOptions {
                    data_size: 20,
                    spacing: 2,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut tick = 0.;
            let mut frame = |size, events, v: &mut CompareView, grid: &mut CompareGrid| {
                tick += 0.1;
                let mut geometry = None;
                let mut rects = [Rect::NOTHING; 2];
                let mut bar = Rect::NOTHING;
                let mut output = ctx.run_ui(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        time: Some(tick),
                        focused: true,
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        // The common right panel reduces the stacked
                        // comparison's available width on a narrow window.
                        if stacked && size.x <= 680. {
                            ui.set_max_width(460.);
                        }
                        let g = GridGeometry::measure(ui, v, &grid.options, ui.available_size());
                        let o = grid.draw(Lang::En, ui, v, |_, byte| Cell::Data(byte as u8), true);
                        rects = o.responses.map(|r| r.rect);
                        let bottom =
                            rects[0].bottom().max(rects[1].bottom()) + ui.spacing().item_spacing.y;
                        bar = Rect::from_min_max(
                            Pos2::new(rects[0].left() + g.left, bottom),
                            Pos2::new(
                                rects[1].right(),
                                bottom + crate::grid::HORIZONTAL_BAR_HEIGHT,
                            ),
                        );
                        geometry = Some(g);
                    },
                );
                output.textures_delta.clear();
                (geometry.unwrap(), rects, bar)
            };
            // Both layouts overflow on this supported-size viewport.
            let narrow = Vec2::new(680., 440.);
            let (g, _, bar) = frame(narrow, vec![], &mut v, &mut grid);
            assert!(g.controls > 0.);
            assert!(v.visible_rows > 0);
            let before = (
                v.side,
                v.cursor,
                v.selection,
                v.selection_epoch,
                v.location_epoch,
            );
            let point = Pos2::new(bar.right() - 2., bar.center().y);
            for _ in 0..5 {
                frame(
                    narrow,
                    vec![Event::PointerMoved(point), button(point, true)],
                    &mut v,
                    &mut grid,
                );
                frame(narrow, vec![button(point, false)], &mut v, &mut grid);
                for _ in 0..5 {
                    frame(narrow, vec![], &mut v, &mut grid);
                }
            }
            assert!(v.horizontal > 0.);
            assert_eq!(
                (
                    v.side,
                    v.cursor,
                    v.selection,
                    v.selection_epoch,
                    v.location_epoch
                ),
                before
            );
            // Reaching the tail places the same HEX position on each pane.
            let (g, rects, _) = frame(narrow, vec![], &mut v, &mut grid);
            let col = 15;
            for side in [0, 1] {
                let x = rects[side].left()
                    + g.left
                    + col as f32 * g.cell
                    + (col / g.unit) as f32 * g.gap
                    + g.cell / 2.
                    - v.horizontal;
                let point = Pos2::new(x, rects[side].top() + g.header + g.line / 2.);
                assert!(rects[side].contains(point));
                frame(
                    narrow,
                    vec![Event::PointerMoved(point), button(point, true)],
                    &mut v,
                    &mut grid,
                );
                frame(narrow, vec![button(point, false)], &mut v, &mut grid);
                assert_eq!((v.side, v.cursor), (side, Some(15)));
                for _ in 0..6 {
                    frame(narrow, vec![], &mut v, &mut grid);
                }
            }
            let (wide, _, _) = frame(Vec2::new(2400., 600.), vec![], &mut v, &mut grid);
            assert_eq!(wide.controls, 0.);
            assert_eq!(v.horizontal, 0.);
        }
    }

    #[test]
    fn geometry_fit_rejects_one_point_less_than_complete_cell_or_row() {
        let ctx = egui::Context::default();
        crate::app::configure_fonts(&ctx);
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(680., 440.))),
                ..Default::default()
            },
            |ui| {
                let mut view = CompareView::new([r(0, 64); 2]);
                view.stacked = true;
                view.unit = AddressUnit::FourBytes;
                let grid = CompareGrid::default();
                let size = Vec2::new(200., 400.);
                let g = GridGeometry::measure(ui, &view, &grid.options, size);
                let width = g.left + g.cell + 18.;
                let exact = GridGeometry::measure(ui, &view, &grid.options, Vec2::new(width, 400.));
                let height = exact.minimum_height(true);
                assert!(grid.fits(ui, &view, Vec2::new(width, height)));
                assert!(!grid.fits(ui, &view, Vec2::new(width - 1., height)));
                assert!(!grid.fits(ui, &view, Vec2::new(width, height - 1.)));
            },
        );
        out.textures_delta.clear();
    }

    #[test]
    fn viewport_budget_matches_actual_complete_rows_and_recovers() {
        use egui::RawInput;
        let ctx = egui::Context::default();
        crate::app::configure_fonts(&ctx);
        let mut v = CompareView::new([r(0, 16_384); 2]);
        let mut grid = CompareGrid::default();
        let mut tick = 0.;
        for stacked in [false, true] {
            v.stacked = stacked;
            for unit in [
                AddressUnit::Byte,
                AddressUnit::TwoBytes,
                AddressUnit::FourBytes,
            ] {
                v.unit = unit;
                for fits in [false, true] {
                    tick += 0.06;
                    let mut read = 0usize;
                    let mut out = ctx.run_ui(
                        RawInput {
                            screen_rect: Some(Rect::from_min_size(
                                Pos2::ZERO,
                                Vec2::new(680., 440.),
                            )),
                            time: Some(tick),
                            ..Default::default()
                        },
                        |ui| {
                            let need = grid.minimum_height(ui, &v);
                            // The surrounding panel leaves either exactly the
                            // promised height, or too little for a full data row.
                            let mut rect = ui.available_rect_before_wrap();
                            rect.max.y = rect.min.y + if fits { need } else { need - 3. };
                            let mut child = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(rect)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            child.shrink_clip_rect(rect);
                            let measured = grid.minimum_height(&child, &v);
                            assert_eq!(measured, need);
                            grid.draw(
                                Lang::En,
                                &mut child,
                                &mut v,
                                |_, _| {
                                    read += 1;
                                    Cell::Data(0)
                                },
                                true,
                            );
                        },
                    );
                    out.textures_delta.clear();
                    assert_eq!(v.visible_rows, u64::from(fits));
                    assert_eq!(read, if fits { 32 } else { 0 });
                    if fits {
                        fn address_full(shape: &egui::Shape, clip: Rect) -> usize {
                            match shape {
                                egui::Shape::Text(t) if t.galley.text() == "0x00000000" => {
                                    usize::from(
                                        clip.contains_rect(
                                            t.galley.rect.translate(t.pos.to_vec2()),
                                        ),
                                    )
                                }
                                egui::Shape::Vec(xs) => {
                                    xs.iter().map(|s| address_full(s, clip)).sum()
                                }
                                _ => 0,
                            }
                        }
                        assert_eq!(
                            out.shapes
                                .iter()
                                .map(|s| address_full(&s.shape, s.clip_rect))
                                .sum::<usize>(),
                            2
                        );
                    }
                }
            }
        }
    }
}
