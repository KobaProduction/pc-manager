use crate::presentation::Locale;
use eframe::egui::{self, Ui, ViewportCommand};

pub(crate) fn caption(ui: &mut Ui, locale: Locale, navigation: impl FnOnce(&mut Ui)) {
    egui::Panel::top("window-caption")
        .frame(caption_frame(ui))
        .show(ui, |ui| {
            let maximized = ui.input(|input| input.viewport().maximized == Some(true));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                window_buttons(ui, locale, maximized);
                navigation(ui);
                title_bar(ui, maximized);
            });
        });
}

fn caption_frame(ui: &Ui) -> egui::Frame {
    egui::Frame::new()
        .fill(ui.visuals().panel_fill)
        .inner_margin(egui::Margin {
            left: 16,
            right: 4,
            top: 3,
            bottom: 3,
        })
}

fn window_buttons(ui: &mut Ui, locale: Locale, maximized: bool) {
    if caption_button(ui, CaptionButton::Close, locale) {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
    let button = if maximized {
        CaptionButton::Restore
    } else {
        CaptionButton::Maximize
    };
    if caption_button(ui, button, locale) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    if caption_button(ui, CaptionButton::Minimize, locale) {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }
}

fn title_bar(ui: &mut Ui, maximized: bool) {
    let (rect, drag) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 32.0),
        egui::Sense::click_and_drag(),
    );
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        "Koba PC Manager",
        egui::FontId::proportional(14.0),
        ui.visuals().strong_text_color(),
    );
    if drag.double_clicked() {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if drag.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

#[derive(Clone, Copy)]
enum CaptionButton {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl CaptionButton {
    fn label(self, locale: Locale) -> &'static str {
        match self {
            Self::Minimize => locale.text("Minimize", "Свернуть"),
            Self::Maximize => locale.text("Maximize", "Развернуть"),
            Self::Restore => locale.text("Restore", "Восстановить"),
            Self::Close => locale.text("Close", "Закрыть"),
        }
    }

    fn paint(self, painter: &egui::Painter, center: egui::Pos2, stroke: egui::Stroke) {
        let rect = egui::Rect::from_center_size(center, egui::vec2(9.0, 9.0));
        match self {
            CaptionButton::Minimize => {
                painter.hline(rect.x_range(), center.y + 3.0, stroke);
            }
            CaptionButton::Maximize => {
                painter.rect_stroke(rect, 0, stroke, egui::StrokeKind::Inside);
            }
            CaptionButton::Restore => {
                paint_restore(painter, rect, stroke);
            }
            CaptionButton::Close => {
                painter.line_segment([rect.left_top(), rect.right_bottom()], stroke);
                painter.line_segment([rect.right_top(), rect.left_bottom()], stroke);
            }
        }
    }
}

fn paint_restore(painter: &egui::Painter, rect: egui::Rect, stroke: egui::Stroke) {
    let front = rect.translate(egui::vec2(-1.5, 1.5));
    let back = rect.translate(egui::vec2(1.5, -1.5));
    painter.rect_stroke(front, 0, stroke, egui::StrokeKind::Inside);
    painter.line_segment([back.left_top(), back.right_top()], stroke);
    painter.line_segment([back.right_top(), back.right_bottom()], stroke);
}

fn caption_button(ui: &mut Ui, symbol: CaptionButton, locale: Locale) -> bool {
    let label = symbol.label(locale);
    let response = ui.add_sized(
        [38.0, 30.0],
        egui::Button::new("").frame_when_inactive(false),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let color = ui.style().interact(&response).fg_stroke.color;
    let stroke = egui::Stroke::new(1.15, color);
    symbol.paint(ui.painter(), response.rect.center(), stroke);
    response.on_hover_text(label).clicked()
}
