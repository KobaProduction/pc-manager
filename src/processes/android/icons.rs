use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Keyboard,
    Power,
    Disconnect,
    Rotate,
    Expand,
    Shrink,
    PlayPause,
    Previous,
    Next,
    Mute,
    Left,
    Right,
}

struct Glyph<'a> {
    painter: &'a Painter,
    at: Pos2,
    stroke: Stroke,
}

pub(super) fn draw(painter: &Painter, at: Pos2, icon: Icon, color: Color32) {
    let g = Glyph {
        painter,
        at,
        stroke: Stroke::new(1.9, color),
    };
    match icon {
        Icon::Keyboard => g.keyboard(),
        Icon::Power => g.power(),
        Icon::Disconnect => g.disconnect(),
        Icon::Rotate => g.rotate(),
        Icon::Expand | Icon::Shrink => g.corners(matches!(icon, Icon::Shrink)),
        other => draw_controls(&g, other),
    }
}
fn draw_controls(g: &Glyph<'_>, icon: Icon) {
    match icon {
        Icon::PlayPause => g.play_pause(),
        Icon::Previous | Icon::Next => g.track(if matches!(icon, Icon::Next) { 1. } else { -1. }),
        Icon::Mute => g.mute(),
        Icon::Left => g.arrow(-1.),
        Icon::Right => g.arrow(1.),
        _ => unreachable!(),
    }
}
impl Glyph<'_> {
    fn line(&self, x: f32, y: f32, a: f32, b: f32) {
        self.painter
            .line_segment([self.at + vec2(x, y), self.at + vec2(a, b)], self.stroke);
    }
    fn outline(&self, w: f32, h: f32) {
        self.painter.rect_stroke(
            Rect::from_center_size(self.at, vec2(w, h)),
            3.,
            self.stroke,
            StrokeKind::Middle,
        );
    }
    fn keyboard(&self) {
        self.outline(24., 17.);
        for x in [-8., -4., 0., 4., 8.] {
            for y in [-4., 0.] {
                self.painter
                    .circle_filled(self.at + vec2(x, y), 1., self.stroke.color);
            }
        }
        self.line(-5., 4., 5., 4.);
    }
    fn disconnect(&self) {
        self.line(-9., -9., -9., 9.);
        for s in [-1., 1.] {
            self.line(-9., 9. * s, 0., 9. * s);
            self.line(5., 5. * s, 10., 0.);
        }
        self.line(-4., 0., 10., 0.);
    }
    fn power(&self) {
        let arc = (0_u8..=32)
            .map(|i| {
                let angle = 0.58 + f32::from(i) * 0.16;
                self.at + vec2(angle.sin(), -angle.cos()) * 9.
            })
            .collect();
        self.painter.add(Shape::line(arc, self.stroke));
        self.line(0., -11., 0., 0.);
    }
    fn corners(&self, inset: bool) {
        let end = if inset { 3. } else { 10. };
        for x in [-1., 1.] {
            for y in [-1., 1.] {
                self.line(end * x, end * y, (13. - end) * x, end * y);
                self.line(end * x, end * y, end * x, (13. - end) * y);
            }
        }
    }
    fn rotate(&self) {
        self.outline(10., 16.);
        for s in [-1., 1.] {
            self.line(-10. * s, 3. * s, -10. * s, -7. * s);
            self.line(-10. * s, -7. * s, -6. * s, -11. * s);
            self.line(-10. * s, 3. * s, -13. * s, 0.);
            self.line(-10. * s, 3. * s, -7. * s, 0.);
        }
    }
    fn triangle(&self, x: f32, d: f32) {
        let points = [vec2(x, -8.), vec2(x, 8.), vec2(x + 11. * d, 0.)];
        self.painter.add(Shape::convex_polygon(
            points.into_iter().map(|p| self.at + p).collect(),
            self.stroke.color,
            Stroke::NONE,
        ));
    }
    fn play_pause(&self) {
        self.triangle(-11., 1.);
        for x in [5., 10.] {
            self.line(x, -8., x, 8.);
        }
    }
    fn track(&self, s: f32) {
        self.triangle(-7. * s, s);
        self.line(7. * s, -8., 7. * s, 8.);
    }
    fn mute(&self) {
        self.line(-10., -3., -10., 3.);
        self.line(0., -8., 0., 8.);
        for s in [-1., 1.] {
            self.line(-10., 3. * s, -6., 3. * s);
            self.line(-6., 3. * s, 0., 8. * s);
            self.line(4., 4. * s, 11., -4. * s);
        }
    }
    fn arrow(&self, s: f32) {
        self.line(-10., 0., 10., 0.);
        for y in [-7., 7.] {
            self.line(3. * s, y, 10. * s, 0.);
        }
    }
}
