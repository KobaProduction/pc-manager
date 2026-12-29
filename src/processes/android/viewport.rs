//! Touch geometry in logical points. The very same image rectangle drives painting and input.
use egui::{Rect, Vec2};

pub(super) struct Viewport {
    pub zoom: f32,
    offset: Vec2,
}
impl Default for Viewport {
    fn default() -> Self {
        Self {
            zoom: 1.,
            offset: Vec2::ZERO,
        }
    }
}
impl Viewport {
    pub fn gesture(&mut self, focus: Vec2, pan: Vec2, factor: f32) {
        if !factor.is_finite() || factor <= 0. {
            return;
        }
        let next = (self.zoom * factor).clamp(1., 8.);
        self.offset = focus - (focus - pan - self.offset) * (next / self.zoom);
        self.zoom = next;
    }
    pub fn fit(&mut self, bounds: Rect, source: Vec2) -> Rect {
        let scale = bounds.size() / source;
        let size = source * (scale.x.min(scale.y) * self.zoom);
        let limit = (size - bounds.size()).max(Vec2::ZERO) * 0.5;
        self.offset = self.offset.clamp(-limit, limit);
        Rect::from_center_size(bounds.center() + self.offset, size)
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Selection {
    #[default]
    Initial,
    Pending(u32),
    Unavailable,
    Active(u8, u8, u32),
}
impl Selection {
    pub fn serial(self) -> Option<u32> {
        match self {
            Self::Initial => Some(0), // Unmarked video is accepted only from a legacy host.
            Self::Active(_, _, id) => Some(id),
            Self::Pending(_) | Self::Unavailable => None,
        }
    }

    // True when the previous image and its transform must be discarded.
    pub fn select(&mut self, index: u8, count: u8, id: u32) -> bool {
        if count == 0 {
            *self = Self::Unavailable;
            return true;
        }
        if matches!(self,Self::Pending(old) if *old>=id) {
            return false;
        }
        let changed = self.serial() != Some(id);
        *self = Self::Active(index, count, id);
        changed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tap;
    use egui::{Pos2, pos2, vec2};
    use phone_protocol::Command;
    #[test]
    fn fits_both_orientations_and_rejects_margins() {
        let mut view = Viewport::default();
        let bounds = Rect::from_min_size(pos2(10., 70.), vec2(320., 480.));
        let wide = view.fit(bounds, vec2(1920., 1080.));
        assert_eq!(wide.size(), vec2(320., 180.));
        assert_eq!(wide.center(), bounds.center());
        assert_eq!(tap(wide, bounds.min), None);
        assert_eq!(tap(wide, wide.max), Some(Command::Tap(u16::MAX, u16::MAX)));
        let tall = view.fit(bounds, vec2(1080., 1920.));
        assert_eq!(tall.size(), vec2(270., 480.));
        assert_eq!(tall.center(), bounds.center());
    }
    #[test]
    fn pinch_keeps_the_pixel_under_the_fingers_and_pan_reaches_edges() {
        let mut view = Viewport::default();
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(320., 180.));
        let point = pos2(230., 70.);
        let before = tap(bounds, point);
        view.gesture(point - bounds.center(), Vec2::ZERO, 2.);
        let enlarged = view.fit(bounds, bounds.size());
        assert_eq!(tap(enlarged, point), before);
        view.gesture(Vec2::ZERO, Vec2::splat(-2000.), 1.);
        let edge = view.fit(bounds, bounds.size());
        assert_eq!(
            tap(edge, bounds.max),
            Some(Command::Tap(u16::MAX, u16::MAX))
        );
        view.gesture(Vec2::ZERO, Vec2::ZERO, 0.01);
        assert_eq!(view.fit(bounds, bounds.size()), bounds);
    }
}

#[cfg(test)]
mod selection_tests {
    use super::Selection;
    #[test]
    fn layout_notifications_do_not_unlock_a_switch_in_progress() {
        let mut current = Selection::default();
        assert_eq!(current.serial(), Some(0));
        assert!(current.select(0, 1, 1));
        assert!(!current.select(0, 2, 1));
        current = Selection::Pending(1);
        assert!(!current.select(0, 3, 1));
        assert_eq!(current.serial(), None);
        assert!(current.select(1, 3, 2));
        assert_eq!(current.serial(), Some(2));
        assert!(current.select(0, 0, 0));
        assert_eq!(current.serial(), None);
    }
}
