use eframe::egui;
use raw_window_handle::HasWindowHandle;
use std::{
    num::NonZeroIsize,
    time::{Duration, Instant},
};

pub(crate) struct Reveal {
    window: NonZeroIsize,
    rendered: Option<(u64, egui::Theme)>,
    appearance_deadline: Instant,
}

impl Reveal {
    pub(crate) fn prepare(window: &impl HasWindowHandle) -> Option<Self> {
        let window = crate::window_windows::prepare_reveal(window)?;
        Some(Self {
            window,
            rendered: None,
            appearance_deadline: Instant::now() + Duration::from_millis(150),
        })
    }

    /// Glow presents the frame after `App::ui` returns. Uncloak on the following repaint.
    pub(crate) fn after_ui(&mut self, context: &egui::Context, appearance_ready: bool) -> bool {
        if !appearance_ready && self.wait_for_appearance(context) {
            return false;
        }
        let frame = context.cumulative_frame_nr();
        let theme = context.theme();
        if self
            .rendered
            .is_some_and(|(painted, painted_theme)| frame > painted && theme == painted_theme)
        {
            crate::window_windows::cloak(self.window, false);
            return true;
        }
        self.rendered = Some((frame, theme));
        context.request_repaint();
        false
    }

    fn wait_for_appearance(&self, context: &egui::Context) -> bool {
        let remaining = self
            .appearance_deadline
            .saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        context.request_repaint_after(remaining);
        true
    }
}
