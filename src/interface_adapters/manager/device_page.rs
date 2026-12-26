use domain::{
    BatteryTelemetry, Observation, device_profile::DeviceProfile, preferences::PreferenceChange,
};
use eframe::egui::{self, Ui};
use interprocess_communication::preferences::{PreferenceObserver, PreferenceView};

use crate::presentation::{Locale, detail_rows, device_card};

pub fn battery(
    ui: &mut Ui,
    locale: Locale,
    observed: &Observation<BatteryTelemetry>,
    settings: Option<(&PreferenceObserver, &PreferenceView)>,
) {
    let Observation::Ready(battery) = observed else {
        return;
    };
    device_card(ui, |ui| {
        egui::Sides::new().shrink_left().truncate().show(
            ui,
            |ui| battery_title(ui, locale, battery.percent),
            |ui| refresh_interval(ui, locale, settings),
        );
        if let Some((_, view)) = settings {
            crate::presentation::save_error(ui, locale, view);
        }
        battery_details(ui, locale, battery);
    });
}

fn battery_title(ui: &mut Ui, locale: Locale, percent: Option<u8>) {
    ui.heading(locale.text("Battery", "Батарея"));
    if let Some(value) = percent {
        ui.strong(format!("{value}%"));
    }
}
fn refresh_interval(
    ui: &mut Ui,
    locale: Locale,
    settings: Option<(&PreferenceObserver, &PreferenceView)>,
) {
    let Some((observer, view)) = settings else {
        return;
    };
    let Some(settings) = view.snapshot else {
        return;
    };
    ui.add_enabled_ui(view.connected && !view.pending, |ui| {
        let selected = interval_picker(ui, locale, settings.battery_interval_ms);
        if selected != settings.battery_interval_ms {
            crate::presentation::submit_change(
                ui,
                observer,
                PreferenceChange::BatteryIntervalMs(selected),
            );
        }
    });
}

fn interval_picker(ui: &mut Ui, locale: Locale, mut selected: u16) -> u16 {
    let label = |period| match period {
        100 => locale.text("100 ms", "100 мс"),
        5000 => locale.text("5 s", "5 с"),
        _ => locale.text("1 s", "1 с"),
    };
    egui::ComboBox::from_id_salt("device-battery-interval")
        .width(88.0)
        .selected_text(label(selected))
        .show_ui(ui, |ui| {
            for period in [100, 1000, 5000] {
                ui.selectable_value(&mut selected, period, label(period));
            }
        });
    ui.label(locale.text("Auto-refresh", "Автообновление"));
    selected
}

fn battery_details(ui: &mut Ui, locale: Locale, battery: &BatteryTelemetry) {
    let readings = capacity(locale, battery)
        .into_iter()
        .chain(electrical(locale, battery));
    let rows = readings.filter_map(|(label, value, unit)| {
        let value = value?;
        let text = egui::RichText::new(format!("{value:.1} {unit}")).strong();
        Some((label, text))
    });
    detail_rows(ui, "battery-telemetry", rows);
}

type Reading = (&'static str, Option<f64>, &'static str);
fn capacity(locale: Locale, battery: &BatteryTelemetry) -> [Reading; 4] {
    let unit = locale.text("Wh", "Вт·ч");
    let remaining = locale.text("Remaining capacity", "Остаточная ёмкость");
    let full = locale.text("Full charge capacity", "Ёмкость полного заряда");
    let design = locale.text("Design capacity", "Расчётная ёмкость");
    [
        (remaining, battery.remaining_wh, unit),
        (full, battery.full_wh, unit),
        (design, battery.design_wh, unit),
        (
            locale.text("Estimated wear", "Износ"),
            battery.wear_percent(),
            "%",
        ),
    ]
}

fn electrical(locale: Locale, battery: &BatteryTelemetry) -> [Reading; 2] {
    let rate = if battery.discharging == Some(true) {
        locale.text("Discharge", "Разряд")
    } else if battery.charging == Some(true) {
        locale.text("Charging", "Зарядка")
    } else {
        locale.text("Power", "Мощность")
    };
    [
        (
            locale.text("Voltage", "Напряжение"),
            battery.voltage,
            locale.text("V", "В"),
        ),
        (rate, battery.rate_w.map(f64::abs), locale.text("W", "Вт")),
    ]
}

pub fn profile(ui: &mut Ui, locale: Locale, profile: &DeviceProfile) {
    let mut rows = hardware(locale, profile)
        .into_iter()
        .chain(firmware(locale, profile))
        .filter(|(_, value)| !value.is_empty())
        .map(|(label, value)| (label, egui::RichText::new(value).strong()))
        .peekable();
    if rows.peek().is_some() {
        device_card(ui, |ui| {
            ui.heading(locale.text("Hardware", "Оборудование"));
            detail_rows(ui, "device-profile", rows);
        });
    }
}

type Detail<'a> = (&'static str, &'a str);
fn hardware(locale: Locale, profile: &DeviceProfile) -> [Detail<'_>; 3] {
    [
        (locale.text("Model", "Модель"), &profile.model),
        (
            locale.text("Manufacturer", "Производитель"),
            &profile.manufacturer,
        ),
        (
            locale.text("Baseboard", "Системная плата"),
            &profile.board_model,
        ),
    ]
}

fn firmware(locale: Locale, profile: &DeviceProfile) -> [Detail<'_>; 4] {
    [
        (
            locale.text("BIOS vendor", "Производитель BIOS"),
            &profile.bios_vendor,
        ),
        (
            locale.text("BIOS version", "Версия BIOS"),
            &profile.bios_version,
        ),
        (
            locale.text("BIOS release date", "Дата BIOS"),
            &profile.bios_date,
        ),
        (
            locale.text("Embedded controller", "Контроллер EC"),
            &profile.controller_version,
        ),
    ]
}
