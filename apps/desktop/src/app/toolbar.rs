use eframe::egui::{self, Pos2, Stroke, Vec2};
#[derive(Clone, Copy)]
pub(super) enum Icon {
    New,
    Open,
    Save,
    Undo,
    Redo,
    Find,
    Go,
    Repeat,
    Compare,
    Back,
    Up,
    Down,
    Layout,
    List,
}
pub(super) enum Hint<'a> {
    Disabled(&'a str),
    Always(&'a str),
}
impl<'a> From<&'a str> for Hint<'a> {
    fn from(value: &'a str) -> Self {
        Self::Disabled(value)
    }
}
pub(super) fn button<'a>(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: Icon,
    label: &str,
    key: &str,
    details: impl Into<Hint<'a>>,
    selected: bool,
) -> egui::Response {
    let width = (egui::TextStyle::Button.resolve(ui.style()).size + 16.).max(30.);
    if ui.available_size_before_wrap().x < width
        && ui.next_widget_position().x > ui.max_rect().left() + 1.
    {
        ui.end_row();
    }
    let response = ui.add_enabled(
        enabled,
        egui::Button::new("")
            .selected(selected)
            .min_size(Vec2::splat(width)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let visual = ui.style().interact(&response);
    let stroke = Stroke::new(1.7, visual.fg_stroke.color);
    let center = response.rect.center();
    let p = |x: f32, y: f32| -> Pos2 { center + Vec2::new(x, y) };
    let painter = ui.painter();
    let path = |points: &[(f32, f32)]| {
        painter.add(egui::Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            stroke,
        ))
    };
    match icon {
        Icon::New => {
            path(&[
                (-7., 8.),
                (-7., -8.),
                (2., -8.),
                (7., -3.),
                (7., 8.),
                (-7., 8.),
            ]);
            path(&[(2., -8.), (2., -3.), (7., -3.)]);
            path(&[(-3., 2.), (3., 2.)]);
            path(&[(0., -1.), (0., 5.)]);
        }
        Icon::Open => {
            path(&[
                (-9., 6.),
                (-9., -6.),
                (-2., -6.),
                (0., -3.),
                (8., -3.),
                (8., 0.),
            ]);
            path(&[(-9., 6.), (-6., -1.), (10., -1.), (7., 6.), (-9., 6.)]);
        }
        Icon::Save => {
            path(&[
                (-8., 8.),
                (-8., -8.),
                (5., -8.),
                (8., -5.),
                (8., 8.),
                (-8., 8.),
            ]);
            path(&[(-4., -8.), (-4., -2.), (4., -2.), (4., -8.)]);
            path(&[(-4., 8.), (-4., 2.), (4., 2.), (4., 8.)]);
        }
        Icon::Undo | Icon::Redo => {
            let sign = if matches!(icon, Icon::Undo) { 1. } else { -1. };
            let line = [
                (-8., -1.),
                (-3., -6.),
                (-3., -2.),
                (3., -2.),
                (7., 1.),
                (7., 5.),
                (3., 8.),
            ];
            path(&line.map(|(x, y)| (x * sign, y)));
            path(&[(-8. * sign, -1.), (-3. * sign, 4.), (-3. * sign, -2.)]);
        }
        Icon::Find => {
            painter.circle_stroke(p(-2., -2.), 5.5, stroke);
            path(&[(2., 2.), (8., 8.)]);
        }
        Icon::Go => {
            path(&[(-8., 0.), (4., 0.), (0., -4.)]);
            path(&[(4., 0.), (0., 4.)]);
            path(&[(8., -8.), (8., 8.)]);
        }
        Icon::Repeat => {
            path(&[(-7., -2.), (-7., -6.), (7., -6.), (4., -9.)]);
            path(&[(7., -6.), (4., -3.)]);
            path(&[(7., 2.), (7., 6.), (-7., 6.), (-4., 3.)]);
            path(&[(-7., 6.), (-4., 9.)]);
        }
        Icon::Compare => {
            path(&[(-9., -7.), (-1., -7.), (-1., 7.), (-9., 7.), (-9., -7.)]);
            path(&[(1., -7.), (9., -7.), (9., 7.), (1., 7.), (1., -7.)]);
        }
        Icon::Back => {
            path(&[(-8., 0.), (8., 0.)]);
            path(&[(-3., -5.), (-8., 0.), (-3., 5.)]);
        }
        Icon::Up | Icon::Down => {
            let sign = if matches!(icon, Icon::Up) { 1. } else { -1. };
            path(&[(0., 8. * sign), (0., -8. * sign)]);
            path(&[(-5., -3. * sign), (0., -8. * sign), (5., -3. * sign)]);
        }
        Icon::Layout => {
            path(&[(-9., -7.), (9., -7.), (9., 7.), (-9., 7.), (-9., -7.)]);
            path(&[(-9., 0.), (9., 0.)]);
            path(&[(0., -7.), (0., 7.)]);
        }
        Icon::List => {
            for y in [-6., 0., 6.] {
                painter.circle_filled(p(-7., y), 1.2, stroke.color);
                path(&[(-3., y), (8., y)]);
            }
        }
    };
    #[cfg(test)]
    super::tests::toolbar_target(label, response.rect, ui.clip_rect());
    let hint = if key.is_empty() {
        label.to_owned()
    } else {
        format!("{label}   {key}")
    };
    match details.into() {
        Hint::Disabled(reason) => response
            .on_hover_text(&hint)
            .on_disabled_hover_text(format!("{hint}\n{reason}")),
        Hint::Always(details) => {
            let hint = format!("{hint}\n{details}");
            response.on_hover_text(&hint).on_disabled_hover_text(hint)
        }
    }
}
