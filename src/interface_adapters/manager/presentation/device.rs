use super::{
    Locale, Manager, PreviewDialog, detail_rows, device_card, page_header,
    status::render_device_status,
};
use crate::controls::{DeviceView, Surface};
use domain::{
    BatteryTelemetry, DeviceSnapshot, Observation, PerformanceProfile, shortcuts::InputState,
};
use eframe::egui::{RichText, Ui};
use interprocess_communication::{ViewState, preferences::PreferenceView};

impl Manager {
    fn device_header(&mut self, ui: &mut Ui, state: Option<&ViewState>, title: &str) {
        let refresh = self.locale.text("Refresh", "Обновить");
        page_header(ui, title, |ui| self.connection_action(ui, state, refresh));
        render_device_status(ui, self.locale, state);
        if let Some(ViewState::Observing {
            health: domain::RuntimeHealth::Ready,
            snapshot,
            ..
        }) = state
            && snapshot.firmware_issue().is_none()
            && let Some(controls) = &self.controls
        {
            controls.show_error(ui, self.locale);
        }
    }

    pub(super) fn overview(&mut self, ui: &mut Ui, state: Option<&ViewState>) {
        let locale = self.locale;
        let title = model(state).unwrap_or_else(|| locale.text("Overview", "Обзор"));
        self.device_header(ui, state, title);
        if let Some(ViewState::Observing {
            snapshot, health, ..
        }) = state
        {
            render_snapshot(ui, locale, snapshot, self.controls.is_some());
            if let Some(controls) = &mut self.controls {
                let view = DeviceView {
                    snapshot,
                    health: *health,
                };
                controls.show(ui, locale, view, Surface::Overview);
            }
        }
    }

    pub(super) fn device(
        &mut self,
        ui: &mut Ui,
        state: Option<&ViewState>,
        preferences: Option<&PreferenceView>,
    ) {
        let locale = self.locale;
        self.device_header(ui, state, locale.text("Device", "Устройство"));
        let Some(ViewState::Observing {
            snapshot, health, ..
        }) = state
        else {
            return;
        };
        let view = DeviceView {
            snapshot,
            health: *health,
        };
        self.device_controls(ui, view, preferences);
        self.nfc_panel(ui);
        if let Some(profile) = &snapshot.profile {
            crate::device_page::profile(ui, locale, profile);
        }
    }
    fn device_controls(
        &mut self,
        ui: &mut Ui,
        view: DeviceView<'_>,
        preferences: Option<&PreferenceView>,
    ) {
        let settings = self.preferences.as_ref().zip(preferences);
        crate::device_page::battery(ui, self.locale, &view.snapshot.telemetry, settings);
        if let Some(controls) = &mut self.controls {
            controls.show(ui, self.locale, view, Surface::Device);
        }
    }
    fn nfc_panel(&mut self, ui: &mut Ui) {
        let locale = self.locale;
        if let Some(nfc) = &mut self.nfc {
            if let Some(preview @ (PreviewDialog::NfcRecords | PreviewDialog::NfcEdit)) =
                self.preview_dialog
                && nfc.open_preview(matches!(preview, PreviewDialog::NfcEdit))
            {
                self.preview_dialog = None;
            }
            nfc.show(ui, locale);
        }
    }
}

fn model(state: Option<&ViewState>) -> Option<&str> {
    match state {
        Some(ViewState::Observing { snapshot, .. }) => snapshot
            .profile
            .as_ref()
            .map(|profile| profile.model.as_str())
            .filter(|model| !model.is_empty()),
        _ => None,
    }
}

fn render_snapshot(ui: &mut Ui, locale: Locale, snapshot: &DeviceSnapshot, interactive: bool) {
    let rows = observations(locale, snapshot, interactive);
    if !rows.is_empty() {
        device_card(ui, |ui| detail_rows(ui, "observed-devices", rows));
    }
}

type Rows = Vec<(&'static str, RichText)>;

fn observations(locale: Locale, snapshot: &DeviceSnapshot, interactive: bool) -> Rows {
    let mut rows = Vec::with_capacity(5);
    observation(
        &mut rows,
        locale.text("Battery", "Батарея"),
        &snapshot.telemetry,
        locale,
        |value| battery_summary(locale, value),
    );
    power_rows(&mut rows, locale, snapshot, interactive);
    peripheral_rows(&mut rows, locale, snapshot, interactive);
    rows
}

fn power_rows(rows: &mut Rows, locale: Locale, snapshot: &DeviceSnapshot, interactive: bool) {
    let charge = locale.text("Charge limit", "Порог заряда");
    let performance = locale.text("Performance mode", "Производительность");
    if !interactive || !matches!(snapshot.charge_limit, Observation::Ready(_)) {
        observation(rows, charge, &snapshot.charge_limit, locale, |limit| {
            format!("{}%", limit.percent())
        });
    }
    if !interactive || !matches!(snapshot.performance, Observation::Ready(_)) {
        observation(
            rows,
            performance,
            &snapshot.performance,
            locale,
            |profile| profile_text(locale, *profile).into(),
        );
    }
}

fn peripheral_rows(rows: &mut Rows, locale: Locale, snapshot: &DeviceSnapshot, interactive: bool) {
    let display = locale.text("Internal display", "Встроенный дисплей");
    if !interactive
        || snapshot.display_modes.is_empty()
        || !matches!(snapshot.internal_display_hz, Observation::Ready(_))
    {
        observation(rows, display, &snapshot.internal_display_hz, locale, |hz| {
            format!("{hz} {}", locale.text("Hz", "Гц"))
        });
    }
    microphone_row(rows, locale, snapshot, interactive);
}
fn microphone_row(rows: &mut Rows, locale: Locale, snapshot: &DeviceSnapshot, interactive: bool) {
    let microphone = locale.text("Microphone", "Микрофон");
    if !interactive
        || snapshot.vendor_input != InputState::Ready
        || !matches!(snapshot.microphone_muted, Observation::Ready(_))
    {
        observation(
            rows,
            microphone,
            &snapshot.microphone_muted,
            locale,
            |muted| microphone_label(locale, *muted).into(),
        );
    }
}
fn microphone_label(locale: Locale, muted: bool) -> &'static str {
    if muted {
        locale.text("Muted", "Отключён")
    } else {
        locale.text("On", "Включён")
    }
}

fn observation<T>(
    rows: &mut Rows,
    label: &'static str,
    observed: &Observation<T>,
    locale: Locale,
    format: impl FnOnce(&T) -> String,
) {
    let value = match observed {
        Observation::Ready(value) => format(value),
        Observation::Failed => locale.text("Read failed", "Ошибка чтения").into(),
        Observation::Denied => locale.text("Access denied", "Доступ запрещён").into(),
        Observation::Unconfirmed | Observation::OutcomeUnknown => {
            locale.text("Unconfirmed", "Не подтверждено").into()
        }
        _ => return,
    };
    rows.push((label, RichText::new(value).strong()));
}

pub(crate) fn profile_text(locale: Locale, profile: PerformanceProfile) -> &'static str {
    match profile {
        PerformanceProfile::Balanced => locale.text("Balanced", "Сбалансированный"),
        PerformanceProfile::Quiet => locale.text("Quiet", "Тихий"),
        PerformanceProfile::Performance => locale.text("Performance", "Производительный"),
        PerformanceProfile::FullSpeed => locale.text("Full speed", "Полная скорость"),
    }
}

fn battery_summary(locale: Locale, telemetry: &BatteryTelemetry) -> String {
    let mut parts = Vec::new();
    if let Some(value) = telemetry.percent {
        parts.push(format!("{value}%"));
    }
    if let Some(source) = power_source(locale, telemetry) {
        parts.push(source.into());
    }
    if let Some(watts) = telemetry.rate_w.filter(|watts| watts.abs() >= 0.05) {
        parts.push(format!("{watts:.1} {}", locale.text("W", "Вт")));
    }
    if parts.is_empty() {
        locale.text("Charge unknown", "Заряд неизвестен").into()
    } else {
        parts.join(" · ")
    }
}

fn power_source(locale: Locale, telemetry: &BatteryTelemetry) -> Option<&'static str> {
    if telemetry.charging == Some(true) {
        Some(locale.text("Charging", "Заряжается"))
    } else if telemetry.discharging == Some(true) {
        Some(locale.text("On battery", "Работа от батареи"))
    } else if telemetry.online == Some(true) {
        Some(locale.text("Plugged in", "Подключено к питанию"))
    } else {
        None
    }
}
