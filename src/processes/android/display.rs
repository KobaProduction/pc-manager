use super::{
    Language,
    controls::Action,
    tap,
    viewport::{Selection, Viewport},
};
use egui::{Color32, Context, Pos2, Rect, Response, Sense, TextureHandle, Ui, Vec2, pos2};
use phone_protocol::Command;

#[derive(Default)]
pub(super) struct Display {
    texture: Option<TextureHandle>,
    view: Viewport,
    selection: Selection,
    gesture: bool,
    bounds: Vec2,
}
impl Display {
    pub fn pending(&mut self) {
        *self = Self {
            selection: Selection::Pending(self.selection.serial().unwrap_or_default()),
            ..Self::default()
        };
    }
    pub fn selected(&mut self, index: u8, count: u8, serial: u32) {
        if self.selection.select(index, count, serial) {
            self.texture = None;
            self.view = Viewport::default();
        }
    }
    pub fn update(&mut self, ctx: &Context, serial: u32, image: egui::ColorImage) {
        if self.selection.serial() != Some(serial) {
            return;
        }
        if let Some(texture) = &mut self.texture {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.texture = Some(ctx.load_texture("desktop", image, egui::TextureOptions::LINEAR));
        }
    }
    pub fn tools(&mut self, ui: &mut Ui, l: Language) -> Option<Action> {
        if matches!(self.selection, Selection::Unavailable) {
            return ui
                .button(l.retry_screen())
                .clicked()
                .then_some(Action::Monitor(0));
        }
        if let Selection::Active(index, count, _) = self.selection
            && count > 1
        {
            let label = format!("{} / {count}", index + 1);
            if ui.button(label).on_hover_text(l.next_screen()).clicked() {
                return Some(Action::Monitor((index + 1) % count));
            }
        }
        self.zoom_button(ui, l);
        None
    }
    fn zoom_button(&mut self, ui: &mut Ui, l: Language) {
        let label = format!("{:.0}%", self.view.zoom * 100.);
        if ui
            .add_enabled(self.view.zoom > 1., egui::Button::new(label))
            .on_hover_text(l.fit_screen())
            .clicked()
        {
            self.view = Viewport::default();
        }
    }
    pub fn show(&mut self, ui: &mut Ui, l: Language) -> Option<Command> {
        if matches!(self.selection, Selection::Unavailable) {
            ui.label(l.screen_lost());
            return None;
        }
        let Some(texture) = &self.texture else {
            ui.spinner();
            return None;
        };
        let bounds = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        if !bounds.is_positive() {
            return None;
        }
        self.paint(ui, bounds, texture.id(), texture.size_vec2())
    }
    fn paint(
        &mut self,
        ui: &mut Ui,
        bounds: Rect,
        id: egui::TextureId,
        source: Vec2,
    ) -> Option<Command> {
        if self.bounds != bounds.size() {
            self.view = Viewport::default();
            self.bounds = bounds.size();
        }
        let response = ui.allocate_rect(bounds, Sense::click_and_drag());
        self.handle(&response, bounds);
        let rect = self.view.fit(bounds, source);
        let uv = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
        ui.painter()
            .with_clip_rect(bounds)
            .image(id, rect, uv, Color32::WHITE);
        if self.gesture || !response.clicked() {
            return None;
        }
        self.click(rect, response.interact_pointer_pos()?)
    }

    fn click(&self, rect: Rect, point: Pos2) -> Option<Command> {
        let serial = self.selection.serial()?;
        match tap(rect, point)? {
            Command::Tap(x, y) if serial != 0 => Some(Command::ViewTap(serial, x, y)),
            other => Some(other),
        }
    }

    fn handle(&mut self, response: &Response, bounds: Rect) {
        if response.ctx.input(|i| i.pointer.any_pressed()) {
            self.gesture = false;
        }
        if let Some(touch) = response.ctx.multi_touch() {
            self.gesture = true;
            if bounds.contains(touch.center_pos) {
                self.view.gesture(
                    touch.center_pos - bounds.center(),
                    touch.translation_delta,
                    touch.zoom_delta,
                );
            }
        } else if response.dragged() {
            self.gesture = true;
            self.view.gesture(Vec2::ZERO, response.drag_delta(), 1.);
        }
    }
}
