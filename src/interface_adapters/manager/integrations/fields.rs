use super::{Locale, admin_error, error_label};
use eframe::egui::{self, Ui};
pub(super) enum PortAction {
    Idle,
    Edited,
    Apply(u16),
}

pub(super) fn authentication_label(locale: Locale) -> &'static str {
    locale.text("Authentication", "Аутентификация")
}

fn title_width(ui: &Ui, locale: Locale) -> f32 {
    let title_size = ui
        .painter()
        .layout_no_wrap(
            authentication_label(locale).into(),
            egui::TextStyle::Body.resolve(ui.style()),
            ui.visuals().text_color(),
        )
        .size()
        .x;
    title_size.min(ui.available_width() * 0.38)
}
pub(super) fn integration_row<R>(
    ui: &mut Ui,
    locale: Locale,
    label: &str,
    content: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    let width = title_width(ui, locale);
    ui.horizontal(|ui| {
        let response = ui.allocate_ui_with_layout(
            egui::vec2(width, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(width);
                ui.add(egui::Label::new(label).wrap())
            },
        );
        content(ui, response.inner.id)
    })
    .inner
}

pub(super) fn edit_port(
    ui: &mut Ui,
    locale: Locale,
    actual: u16,
    draft: &mut Option<String>,
) -> PortAction {
    let actual = actual.to_string();
    let mut value = draft.clone().unwrap_or_else(|| actual.clone());
    let caption = locale.text("Port", "Порт");
    let action = integration_row(ui, locale, caption, |ui, label| {
        ui.horizontal_wrapped(|ui| {
            let changed = port_input(ui, label, &mut value);
            if changed {
                *draft = (value != actual).then_some(value);
            }
            port_actions(ui, locale, draft, changed)
        })
        .inner
    });
    if draft.as_deref().is_some_and(invalid_port) {
        error_label(ui, admin_error(locale, "invalid-port"));
    }
    action
}

fn port_input(ui: &mut Ui, label: egui::Id, value: &mut String) -> bool {
    let field = ui
        .add(
            egui::TextEdit::singleline(value)
                .align(egui::Align2::LEFT_CENTER)
                .desired_width(76.0)
                .char_limit(5),
        )
        .labelled_by(label);
    field.changed()
}
fn port_actions(
    ui: &mut Ui,
    locale: Locale,
    draft: &mut Option<String>,
    changed: bool,
) -> PortAction {
    let Some(value) = draft else {
        return PortAction::input(changed);
    };
    let port = parse_port(value);
    let apply = ui.add_enabled(
        port.is_some(),
        egui::Button::new(locale.text("Apply", "Применить")),
    );
    if ui.button(locale.text("Cancel", "Отмена")).clicked() {
        *draft = None;
        return PortAction::Edited;
    }
    if let Some(port) = port.filter(|_| apply.clicked()) {
        return PortAction::Apply(port);
    }
    PortAction::input(changed)
}
impl PortAction {
    fn input(changed: bool) -> Self {
        if changed {
            PortAction::Edited
        } else {
            PortAction::Idle
        }
    }
}
fn invalid_port(value: &str) -> bool {
    parse_port(value).is_none()
}

fn parse_port(value: &str) -> Option<u16> {
    value.parse::<u16>().ok().filter(|port| *port >= 1024)
}
