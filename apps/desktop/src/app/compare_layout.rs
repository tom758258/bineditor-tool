use crate::compare_grid::{CompareGrid, CompareView};
use eframe::egui::{self, Pos2, Rect};

const GAP: f32 = 6.;
const PAD: f32 = 6.;
const INSPECTOR_MIN: f32 = 160.;
const LIST_SIDE_MIN: f32 = 220.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Aux {
    Inspector,
    #[default]
    Differences,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Plan {
    pub grid: Rect,
    pub inspector: Option<Rect>,
    pub list: Option<Rect>,
    pub shared: Option<Rect>,
    pub list_beside: bool,
    pub collapsed: bool,
}
impl Plan {
    fn new(space: Rect) -> Self {
        Self {
            grid: space,
            inspector: None,
            list: None,
            shared: None,
            list_beside: false,
            collapsed: false,
        }
    }
    fn right(&mut self, width: f32) -> Rect {
        let rect = Rect::from_min_max(
            Pos2::new(self.grid.right() - width, self.grid.top()),
            self.grid.max,
        );
        self.grid.max.x = rect.left() - GAP;
        rect
    }
    fn bottom(&mut self, height: f32) -> Rect {
        let rect = Rect::from_min_max(
            Pos2::new(self.grid.left(), self.grid.bottom() - height),
            self.grid.max,
        );
        self.grid.max.y = rect.top() - GAP;
        rect
    }
}
#[derive(Clone, Copy)]
pub(super) struct ListMeasure {
    pub row: f32,
    gap: f32,
    title: [f32; 2],
    pages: [f32; 2],
    header: f32,
    pub toggle: f32,
}
impl ListMeasure {
    pub fn new(
        ui: &egui::Ui,
        title: &str,
        count: &str,
        prev: &str,
        next: &str,
        toggles: [&str; 2],
    ) -> Self {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let label_font = egui::TextStyle::Body.resolve(ui.style());
        let pad = ui.spacing().button_padding;
        let gap = ui.spacing().item_spacing.y;
        let width = |s: &str, f: &egui::FontId| {
            ui.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(s.to_owned(), f.clone(), egui::Color32::WHITE)
                    .size()
                    .x
            })
        };
        let label_h = ui.fonts_mut(|f| f.row_height(&label_font));
        let row =
            (ui.fonts_mut(|f| f.row_height(&font)) + 2. * pad.y).max(ui.spacing().interact_size.y);
        let toggle_w = width(toggles[0], &font)
            + width(toggles[1], &font)
            + 4. * pad.x
            + ui.spacing().item_spacing.x;
        Self {
            row,
            gap,
            title: [
                width(title, &label_font) + ui.spacing().item_spacing.x,
                width(count, &label_font),
            ],
            pages: [
                width(prev, &font) + 2. * pad.x + ui.spacing().item_spacing.x,
                width(next, &font) + 2. * pad.x,
            ],
            header: label_h.max(row),
            // Shared column is at least LIST_SIDE_MIN; the toggle may wrap on a large font.
            toggle: if toggle_w <= LIST_SIDE_MIN - 2. * PAD {
                row + gap
            } else {
                2. * (row + gap)
            },
        }
    }
    fn wraps(self, width: f32, values: &[f32]) -> usize {
        let mut rows = 1;
        let mut used = 0.;
        for &w in values {
            if used > 0. && used + w > width {
                rows += 1;
                used = 0.;
            }
            used += w;
        }
        rows
    }
    fn height(self, width: f32, beside: bool) -> f32 {
        let width = (width - 2. * PAD).max(1.);
        let rows = if beside {
            self.wraps(width, &self.title) + self.wraps(width, &self.pages)
        } else {
            self.wraps(
                width,
                &[self.title[0], self.title[1], self.pages[0], self.pages[1]],
            )
        };
        2. * PAD + rows as f32 * (self.header + self.gap) + self.row + self.gap
    }
}
#[derive(Clone, Copy)]
pub(super) struct Requested {
    pub inspector: bool,
    pub list: bool,
    pub inspector_width: f32,
    pub list_height: Option<f32>,
}
pub(super) fn choose(
    ui: &egui::Ui,
    space: Rect,
    grid: &CompareGrid,
    view: &CompareView,
    request: Requested,
    m: ListMeasure,
) -> Plan {
    let Requested {
        inspector,
        list,
        inspector_width: remembered_width,
        list_height: remembered_height,
    } = request;
    let fits = |p: &Plan| grid.fits(ui, view, p.grid.size());
    let base = Plan::new(space);
    let mut best = base;
    if !fits(&base) {
        best.collapsed = inspector || list;
        return best;
    }
    let widths = [remembered_width.max(INSPECTOR_MIN), INSPECTOR_MIN];
    for w in widths {
        let mut p = base;
        if inspector {
            p.inspector = Some(p.right(w));
        }
        if list {
            let minimum = m.height(p.grid.width(), false).max(60.);
            let preferred = remembered_height
                .unwrap_or(if space.height() < 350. { 60. } else { 125. })
                .max(minimum);
            for h in [preferred, minimum] {
                let mut candidate = p;
                candidate.list = Some(candidate.bottom(h));
                if fits(&candidate) {
                    return candidate;
                }
            }
        } else if fits(&p) {
            return p;
        }
    }
    if list {
        let list_width = (space.width() * 0.36).clamp(LIST_SIDE_MIN, 260.);
        for w in widths {
            let mut p = base;
            if inspector {
                p.inspector = Some(p.right(w));
            }
            for side_width in [list_width, LIST_SIDE_MIN] {
                let mut candidate = p;
                candidate.list = Some(candidate.right(side_width));
                candidate.list_beside = true;
                if space.height() >= m.height(side_width, true) && fits(&candidate) {
                    return candidate;
                }
            }
        }
        if inspector {
            for width in [remembered_width.max(list_width).min(300.), LIST_SIDE_MIN] {
                let mut p = base;
                p.shared = Some(p.right(width));
                if space.height() >= m.height(width, true) + m.toggle && fits(&p) {
                    return p;
                }
            }
        }
    }
    best.collapsed = inspector || list;
    best
}
pub(super) fn body(
    ui: &mut egui::Ui,
    rect: Rect,
    salt: impl std::hash::Hash + std::fmt::Debug,
) -> egui::Ui {
    ui.painter().rect_filled(rect, 0., ui.visuals().panel_fill);
    let rect = rect.shrink(PAD);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.shrink_clip_rect(rect);
    child
}
/// A panel dimension changes only through its own separator's admitted drag.
pub(super) fn resize(
    ui: &egui::Ui,
    rect: Rect,
    width: bool,
    id: egui::Id,
    enabled: bool,
) -> Option<f32> {
    let divider = if width {
        Rect::from_min_max(
            Pos2::new(rect.left() - GAP, rect.top()),
            Pos2::new(rect.left(), rect.bottom()),
        )
    } else {
        Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() - GAP),
            Pos2::new(rect.right(), rect.top()),
        )
    };
    let response = ui.interact(
        divider,
        id,
        if enabled {
            egui::Sense::drag()
        } else {
            egui::Sense::hover()
        },
    );
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    let center = divider.center();
    let points = if width {
        [
            Pos2::new(center.x, divider.top()),
            Pos2::new(center.x, divider.bottom()),
        ]
    } else {
        [
            Pos2::new(divider.left(), center.y),
            Pos2::new(divider.right(), center.y),
        ]
    };
    ui.painter().line_segment(points, stroke);
    let cursor = if width {
        egui::CursorIcon::ResizeHorizontal
    } else {
        egui::CursorIcon::ResizeVertical
    };
    let response = response.on_hover_and_drag_cursor(cursor);
    // Eg UI starts a drag on the press-frame. Its pointer.delta also
    // contains travel that happened *before* the press. Capture the true
    // press position and visible extent; proposals are relative to that
    // origin, even when the divider moves after each accepted proposal.
    let anchor = id.with("drag-origin");
    let axis = |p: Pos2| if width { p.x } else { p.y };
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(press) = ui.input(|i| {
            i.events.iter().find_map(|event| {
                if let egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } = event
                {
                    Some(*pos)
                } else {
                    None
                }
            })
        })
    {
        let extent = if width { rect.width() } else { rect.height() };
        ui.ctx()
            .data_mut(|d| d.insert_temp(anchor, (axis(press), extent)));
    }
    let active = enabled
        && (response.dragged_by(egui::PointerButton::Primary)
            || response.drag_stopped_by(egui::PointerButton::Primary));
    let proposal = active
        .then(|| {
            let (origin, extent) = ui.ctx().data(|d| d.get_temp::<(f32, f32)>(anchor))?;
            let current = axis(ui.input(|i| i.pointer.interact_pos())?);
            Some(extent + origin - current)
        })
        .flatten();
    if !response.dragged_by(egui::PointerButton::Primary) {
        ui.ctx().data_mut(|d| d.remove::<(f32, f32)>(anchor));
    }
    proposal
}
