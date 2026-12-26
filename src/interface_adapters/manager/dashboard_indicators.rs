use domain::{
    BatteryTelemetry, ChargeLimit, Observation, RuntimeHealth, preferences::TraySections,
};
use eframe::egui::{self, Painter, Pos2, Rect, Stroke, Ui, pos2, vec2};
use interprocess_communication::ViewState;
use std::fmt::Write as _;

use crate::presentation::{Locale, connection_label};

const STATUS_TEXT_SIZE: f32 = 11.0;

pub(crate) fn show(ui: &mut Ui, locale: Locale, state: Option<&ViewState>, sections: TraySections) {
    if sections.has(5) {
        connection(ui, locale, state);
    }
    let Some(ViewState::Observing { snapshot, .. }) = state else {
        return;
    };
    if sections.has(4)
        && let Observation::Ready(muted) = snapshot.microphone_muted
    {
        microphone(ui, locale, muted);
    }
    if let Observation::Ready(telemetry) = &snapshot.telemetry {
        battery_indicators(ui, locale, telemetry, snapshot.charge_limit, sections);
    }
}
fn battery_indicators(
    ui: &mut Ui,
    locale: Locale,
    telemetry: &BatteryTelemetry,
    limit: Observation<ChargeLimit>,
    sections: TraySections,
) {
    if sections.has(2) {
        let limit = match limit {
            Observation::Ready(limit) => Some(limit),
            _ => None,
        };
        battery(ui, locale, telemetry, limit);
    }
    if sections.has(3)
        && let Some(rate) = telemetry.rate_w.filter(|rate| rate.abs() >= 0.05)
    {
        let unit = locale.text("W", "Вт");
        ui.label(
            egui::RichText::new(format!("{rate:+.1} {unit}"))
                .size(STATUS_TEXT_SIZE)
                .strong(),
        );
    }
}

fn connection(ui: &mut Ui, locale: Locale, state: Option<&ViewState>) {
    let ready = matches!(
        state,
        Some(ViewState::Observing {
            health: RuntimeHealth::Ready,
            ..
        })
    );
    let label = if ready {
        locale.text("Background components ready", "Фоновые компоненты работают")
    } else {
        connection_label(locale, state)
    };
    let (area, hover) = ui.allocate_exact_size(vec2(18.0, 20.0), egui::Sense::hover());
    let color = connection_color(ui, state);
    let stroke = Stroke::new(1.6, color);
    draw_plug(ui, area.center(), stroke, ready);
    describe(ui, hover, label);
}
fn connection_color(ui: &Ui, state: Option<&ViewState>) -> egui::Color32 {
    if matches!(
        state,
        Some(ViewState::Offline(RuntimeHealth::VersionMismatch))
    ) {
        ui.visuals().warn_fg_color
    } else {
        ui.visuals().strong_text_color()
    }
}
fn draw_plug(ui: &Ui, center: Pos2, stroke: Stroke, ready: bool) {
    let painter = ui.painter();
    let plug = Rect::from_min_max(center + vec2(-4.3, -3.0), center + vec2(4.3, 3.5));
    painter.rect_stroke(plug, 1, stroke, egui::StrokeKind::Inside);
    for offset in [-2.4, 2.4] {
        let pin = center + vec2(offset, -3.0);
        painter.line_segment([pin, pin + vec2(0.0, -3.1)], stroke);
    }
    painter.line_segment([center + vec2(0.0, 3.5), center + vec2(0.0, 6.0)], stroke);
    if !ready {
        slash(painter, center, stroke, ui.visuals().panel_fill);
    }
}

fn microphone(ui: &mut Ui, locale: Locale, muted: bool) {
    let label = if muted {
        locale.text("Microphone muted", "Микрофон отключён")
    } else {
        locale.text("Microphone on", "Микрофон включён")
    };
    let (area, hover) = ui.allocate_exact_size(vec2(18.0, 20.0), egui::Sense::hover());
    let center = area.center();
    let painter = ui.painter();
    let color = ui.visuals().strong_text_color();
    let stroke = Stroke::new(1.6, color);
    let capsule = Rect::from_center_size(center - vec2(0.0, 2.2), vec2(4.7, 8.6));
    painter.rect_stroke(capsule, 2, stroke, egui::StrokeKind::Inside);
    draw_stand(painter, center, stroke);
    if muted {
        slash(painter, center, stroke, ui.visuals().panel_fill);
    }
    describe(ui, hover, label);
}

fn draw_stand(painter: &Painter, center: Pos2, stroke: Stroke) {
    painter.add(egui::Shape::line(
        [
            (-4.5, 0.0),
            (-4.2, 2.8),
            (-2.3, 4.7),
            (2.3, 4.7),
            (4.2, 2.8),
            (4.5, 0.0),
        ]
        .into_iter()
        .map(|(x, y)| center + vec2(x, y))
        .collect(),
        stroke,
    ));
    painter.line_segment([center + vec2(0.0, 4.7), center + vec2(0.0, 7.0)], stroke);
}

fn battery_status(locale: Locale, reading: &BatteryTelemetry) -> String {
    let state = match (reading.charging, reading.discharging, reading.online) {
        (Some(true), _, _) => Some(locale.text("Charging", "Зарядка")),
        (_, Some(true), _) | (_, _, Some(false)) => Some(locale.text("On battery", "От батареи")),
        (_, _, Some(true)) => Some(locale.text("Plugged in", "От сети")),
        _ => None,
    };
    match (reading.percent, state) {
        (Some(percent), Some(state)) => format!("{percent}% · {state}"),
        (Some(percent), None) => format!("{percent}%"),
        (None, Some(state)) => state.to_owned(),
        (None, None) => String::new(),
    }
}
fn battery_label(locale: Locale, status: &str, limit: Option<ChargeLimit>) -> String {
    let mut label = locale.text("Battery", "Батарея").to_owned();
    if !status.is_empty() {
        let _ = write!(label, " · {status}");
    }
    if let Some(limit) = limit {
        let limit_name = locale.text("Charge limit", "Порог заряда");
        let _ = write!(label, " · {limit_name} {}%", limit.percent());
    }
    label
}

fn battery(ui: &mut Ui, locale: Locale, reading: &BatteryTelemetry, limit: Option<ChargeLimit>) {
    let status = battery_status(locale, reading);
    if !status.is_empty() {
        ui.add(
            egui::Label::new(egui::RichText::new(&status).size(STATUS_TEXT_SIZE).strong())
                .truncate(),
        );
    }
    let label = battery_label(locale, &status, limit);
    let (area, hover) = ui.allocate_exact_size(vec2(22.0, 20.0), egui::Sense::hover());
    draw_battery(ui, area.center(), reading);
    describe(ui, hover, label);
}

fn draw_battery(ui: &Ui, center: Pos2, reading: &BatteryTelemetry) {
    let painter = ui.painter();
    let color = ui.visuals().strong_text_color();
    let body = Rect::from_center_size(center - vec2(1.0, 0.0), vec2(16.0, 9.0));
    painter.rect_stroke(body, 2, Stroke::new(1.5, color), egui::StrokeKind::Inside);
    let tip = Rect::from_center_size(pos2(body.right() + 1.5, center.y), vec2(1.6, 4.0));
    painter.rect_filled(tip, 1, color);
    if reading.charging == Some(true) {
        draw_bolt(painter, center, color);
    } else if let Some(percent) = reading.percent {
        let fill = body.shrink(2.0);
        let width = fill.width() * f32::from(percent.min(100)) / 100.0;
        let rect = Rect::from_min_size(fill.min, vec2(width, fill.height()));
        painter.rect_filled(rect, 1, color);
    }
}

fn draw_bolt(painter: &Painter, center: Pos2, color: egui::Color32) {
    painter.add(egui::Shape::line(
        [
            vec2(0.4, -3.2),
            vec2(-2.2, 0.5),
            vec2(1.7, 0.5),
            vec2(-0.2, 3.2),
        ]
        .map(|offset| center + offset)
        .to_vec(),
        Stroke::new(1.5, color),
    ));
}

fn slash(painter: &Painter, center: Pos2, stroke: Stroke, background: egui::Color32) {
    let line = [center + vec2(6.6, 6.6), center - vec2(6.6, 6.6)];
    painter.line_segment(line, Stroke::new(stroke.width + 2.0, background));
    painter.line_segment(line, stroke);
}

fn describe(ui: &Ui, hover: egui::Response, label: impl Into<String>) {
    let label = label.into();
    hover.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), &label));
    hover.on_hover_text(label);
}
