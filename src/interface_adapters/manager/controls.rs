#[path = "controls/performance.rs"]
mod performance;
#[cfg(all(test, any(windows, target_os = "linux")))]
#[path = "controls/tests.rs"]
mod tests;
use performance::performance;
use std::sync::mpsc as desktop;

use domain::{
    ChargeLimit, DeviceSnapshot, Observation,
    controls::{Control, FirmwareCommand, Outcome, RefreshRate},
    preferences::PreferenceSnapshot,
    shortcuts::InputState,
};
use eframe::egui::{self, Ui};
use tokio::sync::mpsc;

use crate::{
    icons::icon,
    presentation::{Locale, compact_layout, device_card},
};

#[derive(Clone, Copy)]
pub(crate) struct DeviceView<'a> {
    pub(crate) snapshot: &'a DeviceSnapshot,
    pub(crate) health: domain::RuntimeHealth,
}

#[derive(Clone, Copy)]
pub(crate) enum Surface<'a> {
    Overview,
    Device,
    Dashboard(&'a PreferenceSnapshot),
}

pub struct Controls {
    requests: mpsc::Sender<Control>,
    completed: desktop::Receiver<Outcome>,
    pending: bool,
    outcome: Option<Outcome>,
}

impl Controls {
    pub(crate) fn for_session(
        session: &interprocess_communication::Session,
        context: egui::Context,
    ) -> Option<Self> {
        let client = session.controls().ok()?;
        let worker = crate::control_worker::ControlWorker::connect(client, move || {
            context.request_repaint();
        })
        .ok()?;
        Some(Self::connect(worker))
    }
    pub fn connect(worker: crate::control_worker::ControlWorker) -> Self {
        Self {
            requests: worker.requests,
            completed: worker.completed,
            pending: false,
            outcome: None,
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        locale: Locale,
        view: DeviceView<'_>,
        surface: Surface<'_>,
    ) {
        let snapshot = view.snapshot;
        let ready = view.health == domain::RuntimeHealth::Ready;
        if let Surface::Dashboard(settings) = surface {
            self.interactive(ui, ready, |ui| {
                dashboard_controls(ui, locale, snapshot, settings)
            });
            return;
        }
        let energy_saver = matches!(surface, Surface::Device);
        if !has_device_controls(snapshot, energy_saver) {
            return;
        }
        device_card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = if compact_layout(ui.ctx()) { 5.0 } else { 7.0 };
            self.interactive(ui, ready, |ui| {
                desktop_controls(ui, locale, snapshot, energy_saver)
            });
        });
    }
    fn interactive(
        &mut self,
        ui: &mut Ui,
        ready: bool,
        draw: impl FnOnce(&mut Ui) -> Option<Control>,
    ) {
        let command = ui
            .scope(|ui| {
                if ready && self.pending {
                    ui.visuals_mut().disabled_alpha = 1.0;
                }
                if !ready || self.pending {
                    ui.disable();
                }
                draw(ui)
            })
            .inner;
        if let Some(command) = command {
            self.apply(command);
            ui.request_repaint();
        }
    }

    pub(crate) fn receive(&mut self) {
        while let Ok(outcome) = self.completed.try_recv() {
            self.pending = false;
            self.outcome = Some(outcome);
        }
    }

    pub(crate) fn paint_feedback(&self, ui: &Ui, slot: egui::Response, locale: Locale) {
        let (role, label) = if self.pending {
            let area = egui::Rect::from_center_size(slot.rect.center(), egui::Vec2::splat(13.0));
            egui::Spinner::new().paint_at(ui, area);
            (
                egui::Role::ProgressIndicator,
                locale.text("Applying change", "Применяется изменение"),
            )
        } else if let Some(error) = self.error_text(locale) {
            paint_error(ui, &slot);
            (egui::Role::Label, error)
        } else {
            return;
        };
        slot.widget_info(|| egui::WidgetInfo::labeled(role, true, label));
        slot.on_hover_text(label);
    }

    fn error_text(&self, locale: Locale) -> Option<&'static str> {
        Some(match self.outcome? {
            Outcome::Accepted | Outcome::Confirmed => return None,
            Outcome::Denied => locale.text("Access denied", "Доступ запрещён"),
            Outcome::Incompatible => {
                locale.text("Incompatible components", "Несовместимые компоненты")
            }
            Outcome::Unknown | Outcome::Unconfirmed => {
                locale.text("Change not confirmed", "Изменение не подтверждено")
            }
            _ => locale.text(
                "Could not change the setting",
                "Не удалось изменить настройку",
            ),
        })
    }

    pub(crate) fn available(&self) -> bool {
        !self.pending
    }

    pub(crate) fn apply(&mut self, command: Control) {
        if self.pending {
            return;
        }
        self.pending = self.requests.try_send(command).is_ok();
        self.outcome = (!self.pending).then_some(Outcome::Busy);
    }
}

fn paint_error(ui: &Ui, slot: &egui::Response) {
    ui.painter().text(
        slot.rect.center(),
        egui::Align2::CENTER_CENTER,
        "!",
        egui::FontId::proportional(14.0),
        ui.visuals().warn_fg_color,
    );
}

fn dashboard_controls(
    ui: &mut Ui,
    locale: Locale,
    snapshot: &DeviceSnapshot,
    settings: &PreferenceSnapshot,
) -> Option<Control> {
    let sections = settings.tray_sections;
    let mut command = dashboard_profile(ui, locale, snapshot, sections);
    if sections.has(1)
        && let Some((current, rates)) = display_state(snapshot)
    {
        let cycle = settings.refresh_cycle.values();
        command = dashboard_refresh(ui, locale, current, rates, cycle).or(command);
    }
    if sections.has(2)
        && let Observation::Ready(current) = snapshot.charge_limit
    {
        command = dashboard_charge(ui, locale, current).or(command);
    }
    command
}

fn dashboard_profile(
    ui: &mut Ui,
    locale: Locale,
    snapshot: &DeviceSnapshot,
    sections: domain::preferences::TraySections,
) -> Option<Control> {
    if sections.has(0)
        && let Observation::Ready(current) = snapshot.performance
    {
        return performance(ui, locale, current, true);
    }
    None
}
fn dashboard_charge(ui: &mut Ui, locale: Locale, current: ChargeLimit) -> Option<Control> {
    ui.horizontal_wrapped(|ui| {
        ui.strong(locale.text("Charge limit", "Порог заряда"));
        charge(ui, current)
    })
    .inner
}

fn has_device_controls(snapshot: &DeviceSnapshot, energy_saver: bool) -> bool {
    (energy_saver && matches!(snapshot.energy_saver, Observation::Ready(_)))
        || matches!(snapshot.charge_limit, Observation::Ready(_))
        || matches!(snapshot.performance, Observation::Ready(_))
        || display_state(snapshot).is_some()
        || microphone_state(snapshot).is_some()
}

fn display_state(snapshot: &DeviceSnapshot) -> Option<(u16, &[u16])> {
    match snapshot.internal_display_hz {
        Observation::Ready(rate) if !snapshot.display_modes.is_empty() => {
            Some((rate, &snapshot.display_modes))
        }
        _ => None,
    }
}

fn microphone_state(snapshot: &DeviceSnapshot) -> Option<bool> {
    match snapshot.microphone_muted {
        Observation::Ready(muted) if snapshot.vendor_input == InputState::Ready => Some(muted),
        _ => None,
    }
}

struct Rows {
    locale: Locale,
    width: f32,
    labels: [&'static str; 5],
}
impl Rows {
    fn new(ui: &Ui, locale: Locale) -> Self {
        let labels = [
            locale.text("Charge limit", "Порог заряда"),
            locale.text("Performance mode", "Производительность"),
            locale.text("Display refresh rate", "Частота экрана"),
            locale.text("Microphone", "Микрофон"),
            locale.text("Energy saver", "Энергосбережение"),
        ];
        let width = label_width(ui, &labels);
        Self {
            locale,
            width,
            labels,
        }
    }
    fn charge(&self, ui: &mut Ui, snapshot: &DeviceSnapshot) -> Option<Control> {
        let Observation::Ready(current) = snapshot.charge_limit else {
            return None;
        };
        setting_row(ui, self.labels[0], self.width, |ui| charge(ui, current))
    }
    fn performance(&self, ui: &mut Ui, snapshot: &DeviceSnapshot) -> Option<Control> {
        let Observation::Ready(current) = snapshot.performance else {
            return None;
        };
        setting_row(ui, self.labels[1], self.width, |ui| {
            performance(ui, self.locale, current, false)
        })
    }
    fn display(&self, ui: &mut Ui, snapshot: &DeviceSnapshot) -> Option<Control> {
        let (current, rates) = display_state(snapshot)?;
        setting_row(ui, self.labels[2], self.width, |ui| {
            refresh(ui, self.locale, current, rates)
        })
    }
    fn microphone(&self, ui: &mut Ui, snapshot: &DeviceSnapshot) -> Option<Control> {
        let muted = microphone_state(snapshot)?;
        let microphone_label = self.labels[3];
        let locale = self.locale;
        let changed = setting_row(ui, microphone_label, self.width, |ui| {
            toggle(
                ui,
                microphone_label,
                !muted,
                locale.text("On", "Включён"),
                locale.text("Off", "Отключён"),
            )
        });
        changed.map(|enabled| Control::Firmware(FirmwareCommand::MicrophoneMuted(!enabled)))
    }
    fn energy_saver(&self, ui: &mut Ui, snapshot: &DeviceSnapshot) -> Option<Control> {
        let Observation::Ready(enabled) = snapshot.energy_saver else {
            return None;
        };
        let saver_label = self.labels[4];
        let locale = self.locale;
        let changed = setting_row(ui, saver_label, self.width, |ui| {
            toggle(
                ui,
                saver_label,
                enabled,
                locale.text("On", "Включено"),
                locale.text("Off", "Отключено"),
            )
        });
        changed.map(Control::EnergySaver)
    }
}

fn label_width(ui: &Ui, labels: &[&str]) -> f32 {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let color = ui.visuals().text_color();
    ui.fonts_mut(|fonts| {
        labels.iter().fold(0.0_f32, |width, label| {
            width.max(
                fonts
                    .layout_no_wrap((*label).into(), font.clone(), color)
                    .size()
                    .x,
            )
        })
    })
    .ceil()
    .min(ui.available_width() * 0.45)
}

fn desktop_controls(
    ui: &mut Ui,
    locale: Locale,
    snapshot: &DeviceSnapshot,
    energy_saver: bool,
) -> Option<Control> {
    let rows = Rows::new(ui, locale);
    let charge = rows.charge(ui, snapshot);
    let profile = rows.performance(ui, snapshot);
    let display = rows.display(ui, snapshot);
    let microphone = rows.microphone(ui, snapshot);
    let saver = if energy_saver {
        rows.energy_saver(ui, snapshot)
    } else {
        None
    };
    saver.or(microphone).or(display).or(profile).or(charge)
}

fn setting_row<R>(ui: &mut Ui, label: &str, width: f32, actions: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal_top(|ui| {
        let size = egui::vec2(width + 8.0, ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_size(size);
                ui.add(egui::Label::new(label).wrap());
            },
        );
        ui.horizontal_wrapped(actions).inner
    })
    .inner
}

fn toggle(ui: &mut Ui, name: &str, mut enabled: bool, on: &str, off: &str) -> Option<bool> {
    let label = if enabled { on } else { off };
    let response = ui.checkbox(&mut enabled, label);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), enabled, name)
    });
    response.changed().then_some(enabled)
}

fn charge(ui: &mut Ui, current: ChargeLimit) -> Option<Control> {
    let mut value = current;
    for choice in [ChargeLimit::Protection80, ChargeLimit::Full] {
        ui.selectable_value(&mut value, choice, format!("{}%", choice.percent()));
    }
    (value != current).then_some(Control::Firmware(FirmwareCommand::ChargeLimit(value)))
}

fn dashboard_refresh(
    ui: &mut Ui,
    locale: Locale,
    current: u16,
    rates: &[u16],
    cycle: &[u16],
) -> Option<Control> {
    let choices = dashboard_rates(current, rates, cycle);
    ui.add(egui::WidgetAtom::new((
        icon("display"),
        egui::RichText::new(locale.text("Display refresh rate", "Частота обновления экрана"))
            .strong(),
    )));
    match choices.len() {
        0 => None,
        1..=3 => rate_buttons(ui, locale, current, choices),
        _ => refresh_picker(ui, locale, current, &choices, Some(ui.available_width())),
    }
}
fn rate_buttons(ui: &mut Ui, locale: Locale, current: u16, choices: Vec<u16>) -> Option<Control> {
    let unit = locale.text("Hz", "Гц");
    let mut value = current;
    ui.columns(choices.len(), |columns| {
        for (ui, rate) in columns.iter_mut().zip(choices) {
            let button = egui::Button::selectable(value == rate, format!("{rate} {unit}"))
                .frame_when_inactive(true)
                .truncate();
            if ui
                .add_sized([ui.available_width(), ui.spacing().interact_size.y], button)
                .clicked()
            {
                value = rate;
            }
        }
    });
    refresh_command(current, value)
}

fn refresh_command(current: u16, value: u16) -> Option<Control> {
    (value != current)
        .then(|| RefreshRate::new(value).map(Control::DisplayRefresh))
        .flatten()
}

fn dashboard_rates(current: u16, rates: &[u16], cycle: &[u16]) -> Vec<u16> {
    let preferred = domain::preferences::RefreshCycle::preferred_rates(cycle);
    let supported = |rate: &u16| RefreshRate::new(*rate).is_some();
    let mut choices: Vec<_> = preferred
        .iter()
        .copied()
        .filter(supported)
        .filter(|rate| rates.contains(rate))
        .collect();
    if choices.is_empty() {
        choices.extend(rates.iter().copied().filter(supported));
    }
    if supported(&current) {
        choices.push(current);
    }
    choices.sort_unstable();
    choices.dedup();
    choices
}

fn refresh(ui: &mut Ui, locale: Locale, current: u16, rates: &[u16]) -> Option<Control> {
    refresh_picker(ui, locale, current, rates, None)
}

fn refresh_picker(
    ui: &mut Ui,
    locale: Locale,
    current: u16,
    rates: &[u16],
    width: Option<f32>,
) -> Option<Control> {
    let unit = locale.text("Hz", "Гц");
    let mut value = current;
    let mut picker = egui::ComboBox::from_id_salt("refresh-rate-control");
    if let Some(width) = width {
        picker = picker.width(width).height(190.0).truncate();
    }
    picker
        .selected_text(format!("{current} {unit}"))
        .show_ui(ui, |ui| {
            for &rate in rates {
                ui.selectable_value(&mut value, rate, format!("{rate} {unit}"));
            }
        });
    refresh_command(current, value)
}
