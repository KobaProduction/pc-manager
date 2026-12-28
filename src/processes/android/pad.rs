use super::Language;
use egui::{Align2, Button, FontId, Sense, Ui, Vec2, vec2};
use phone_protocol::Command;

#[derive(Clone, Copy)]
pub(super) struct Sizes {
    height: f32,
    rail: f32,
}
impl Default for Sizes {
    fn default() -> Self {
        Self::new(56, 52)
    }
}
impl Sizes {
    pub fn new(height: i32, rail: i32) -> Self {
        Self {
            height: f32::from(u16::try_from(height.clamp(48, 88)).unwrap_or(56)),
            rail: f32::from(u16::try_from(rail.clamp(48, 88)).unwrap_or(52)),
        }
    }
}

#[derive(Default)]
pub(super) struct Pad {
    pub sizes: Sizes,
    pointer: Vec2,
    wheel: f32,
}

impl Pad {
    pub fn show(&mut self, ui: &mut Ui, l: Language) -> Option<Command> {
        let mut command = None;
        let height =
            (ui.available_height() - self.sizes.height - ui.spacing().item_spacing.y).max(60.);
        ui.horizontal(|ui| {
            let width =
                (ui.available_width() - self.sizes.rail - ui.spacing().item_spacing.x).max(64.);
            command = self.touch(ui, l, vec2(width, height));
            if let Some(scrolled) = self.rail(ui, height) {
                command = Some(scrolled);
            }
        });
        self.buttons(ui, l).or(command)
    }
    fn touch(&mut self, ui: &mut Ui, l: Language, size: Vec2) -> Option<Command> {
        let (area, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        ui.painter()
            .rect_filled(area, 16., ui.visuals().faint_bg_color);
        ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            l.pad_hint(),
            FontId::proportional(16.),
            ui.visuals().weak_text_color(),
        );
        if response.secondary_clicked() || response.long_touched() {
            Some(Command::SecondaryClick)
        } else if response.clicked() {
            Some(Command::Click)
        } else {
            self.motion(response.drag_delta())
        }
    }
    fn rail(&mut self, ui: &mut Ui, height: f32) -> Option<Command> {
        let (rail, scroll) = ui.allocate_exact_size(vec2(self.sizes.rail, height), Sense::drag());
        ui.painter()
            .rect_filled(rail, 16., ui.visuals().widgets.inactive.bg_fill);
        for sign in [-1., 1.] {
            let tip = rail.center() + vec2(0., sign * 13.);
            for side in [-1., 1.] {
                ui.painter().line_segment(
                    [tip, tip + vec2(side * 6., -sign * 6.)],
                    (2., ui.visuals().text_color()),
                );
            }
        }
        if scroll.dragged() {
            self.scroll(scroll.drag_delta().y)
        } else {
            None
        }
    }
    fn buttons(&self, ui: &mut Ui, l: Language) -> Option<Command> {
        let mut command = None;
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 48. - 2. * ui.spacing().item_spacing.x) / 2.;
            for (name, action, w) in [
                (l.left(), Command::Click, width),
                ("", Command::MiddleClick, 48.),
                (l.right(), Command::SecondaryClick, width),
            ] {
                let response = ui.add(Button::new(name).min_size(vec2(w, self.sizes.height)));
                if name.is_empty() {
                    middle_icon(&response, l);
                }
                if response.clicked() {
                    command = Some(action);
                }
            }
        });
        command
    }

    #[allow(clippy::cast_possible_truncation)]
    fn motion(&mut self, delta: Vec2) -> Option<Command> {
        self.pointer += delta * 2.;
        let whole = self
            .pointer
            .round()
            .clamp(Vec2::splat(-4096.), Vec2::splat(4096.));
        self.pointer -= whole;
        (whole != Vec2::ZERO).then_some(Command::Move(whole.x as i16, whole.y as i16))
    }

    #[allow(clippy::cast_possible_truncation)]
    fn scroll(&mut self, delta: f32) -> Option<Command> {
        self.wheel -= delta / 22.;
        let lines = self.wheel.trunc().clamp(-12., 12.);
        self.wheel -= lines;
        (lines != 0.).then_some(Command::Scroll(lines as i16))
    }
}

fn middle_icon(response: &egui::Response, l: Language) {
    let c = response.rect.center();
    let painter = response.ctx.layer_painter(response.layer_id);
    let color = egui::Color32::from_rgb(113, 229, 199);
    painter.rect_stroke(
        egui::Rect::from_center_size(c, vec2(12., 22.)),
        6.,
        (1.7, color),
        egui::StrokeKind::Inside,
    );
    painter.line_segment([c - vec2(0., 6.), c + vec2(0., 1.)], (2., color));
    response.clone().on_hover_text(l.middle());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn size_preferences_are_bounded() {
        let sizes = Sizes::new(-1, i32::MAX);
        assert_eq!((sizes.height, sizes.rail), (48., 88.));
    }
    #[test]
    fn subpixel_motion_accumulates_and_scrolling_stays_independent() {
        let mut pad = Pad::default();
        assert_eq!(pad.motion(vec2(0.2, 0.)), None);
        assert_eq!(pad.scroll(-11.), None);
        assert_eq!(pad.motion(vec2(0.2, 0.)), Some(Command::Move(1, 0)));
        assert_eq!(pad.scroll(-11.), Some(Command::Scroll(1)));
        assert_eq!(pad.motion(Vec2::ZERO), None);
    }
}
