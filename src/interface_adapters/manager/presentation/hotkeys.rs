use super::{
    Locale, Manager, page_header,
    settings::{Editor, save_error},
};
use domain::{
    DeviceSnapshot, Observation,
    preferences::{HotkeyChange, PreferenceChange, RefreshCycle},
    shortcuts::{Binding, InputState},
};
use eframe::egui::{self, Ui};
use interprocess_communication::preferences::PreferenceView;

impl Manager {
    pub(super) fn hotkeys(
        &self,
        ui: &mut Ui,
        state: Option<&PreferenceView>,
        devices: Option<&DeviceSnapshot>,
    ) {
        let locale = self.locale;
        hotkey_header(ui, locale, state);
        let Some((view, observer)) = state.zip(self.preferences.as_ref()) else {
            ui.label(locale.text("Preferences unavailable", "Настройки недоступны"));
            return;
        };
        let qualified = devices.is_some_and(|snapshot| snapshot.vendor_input == InputState::Ready);
        availability(ui, locale, view, qualified);
        if let Some(snapshot) = &view.snapshot {
            let editor = Editor {
                locale,
                observer,
                snapshot,
            };
            let enabled = view.connected && !view.pending && qualified;
            ui.add_enabled_ui(enabled, |ui| editor.bindings(ui, devices));
        }
        save_error(ui, locale, view);
    }
}

fn hotkey_header(ui: &mut Ui, locale: Locale, state: Option<&PreferenceView>) {
    page_header(ui, locale.text("Hotkeys", "Хоткеи"), |ui| {
        let (bounds, indicator) =
            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        if state.is_some_and(|view| view.connected && view.pending) {
            let message = locale.text("Saving settings…", "Сохранение настроек…");
            egui::Spinner::new().paint_at(ui, bounds.shrink(2.0));
            indicator.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, message)
            });
            indicator.on_hover_text(message);
        }
    });
}

fn availability(ui: &mut Ui, locale: Locale, view: &PreferenceView, qualified: bool) {
    if !view.connected || view.snapshot.is_none() {
        ui.label(locale.text("Preferences unavailable", "Настройки недоступны"));
    } else if !qualified {
        ui.label(locale.text(
            "Hotkeys temporarily unavailable",
            "Хоткеи временно недоступны",
        ));
    }
}

impl Editor<'_> {
    fn bindings(&self, ui: &mut Ui, devices: Option<&DeviceSnapshot>) {
        let locale = self.locale;
        egui::Grid::new("vendor-hotkey-actions")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                self.fn_s(ui);
                self.mi_key(ui);
                if devices
                    .is_some_and(|snapshot| matches!(snapshot.performance, Observation::Ready(_)))
                {
                    firmware_hint(ui, locale);
                }
            });
        if self.snapshot.fn_s == Binding::Default
            && let Some(devices) = devices
        {
            self.refresh_cycle(ui, &devices.display_modes);
        }
    }

    fn fn_s(&self, ui: &mut Ui) {
        let locale = self.locale;
        let mut fn_s = self.snapshot.fn_s;
        ui.label("Fn + S");
        binding_combo(
            ui,
            locale,
            "fn-s",
            &mut fn_s,
            locale.text("Cycle refresh rate", "Переключать частоту экрана"),
        );
        ui.end_row();
        if fn_s != self.snapshot.fn_s {
            self.submit(ui, PreferenceChange::Hotkey(HotkeyChange::FnS(fn_s)));
        }
    }

    fn mi_key(&self, ui: &mut Ui) {
        let locale = self.locale;
        let mut mi_key = self.snapshot.mi_key;
        ui.label(locale.text("Mi key", "Кнопка Mi"));
        binding_combo(
            ui,
            locale,
            "mi-key",
            &mut mi_key,
            locale.text("Open manager", "Открывать менеджер"),
        );
        ui.end_row();
        if mi_key != self.snapshot.mi_key {
            self.submit(ui, PreferenceChange::Hotkey(HotkeyChange::MiKey(mi_key)));
        }
    }

    fn refresh_cycle(&self, ui: &mut Ui, modes: &[u16]) {
        let locale = self.locale;
        if modes.is_empty() {
            return;
        }
        ui.strong(locale.text("Refresh rates in the cycle", "Частоты в цикле"));
        let mut rates = self.snapshot.refresh_cycle.selected_rates(modes);
        ui.horizontal_wrapped(|ui| {
            for &rate in modes {
                self.refresh_rate(ui, &mut rates, rate);
            }
        });
    }

    fn refresh_rate(&self, ui: &mut Ui, rates: &mut Vec<u16>, rate: u16) {
        let locale = self.locale;
        let mut selected = rates.contains(&rate);
        if ui
            .checkbox(&mut selected, format!("{rate} {}", locale.text("Hz", "Гц")))
            .changed()
        {
            if selected {
                rates.push(rate);
            } else {
                rates.retain(|chosen| *chosen != rate);
            }
            if let Some(selection) = RefreshCycle::from_values(rates) {
                let change = HotkeyChange::RefreshCycle(selection);
                self.submit(ui, PreferenceChange::Hotkey(change));
            }
        }
    }
}

fn firmware_hint(ui: &mut Ui, locale: Locale) {
    ui.label("Fn + K");
    ui.label(locale.text(
        "Switch performance mode",
        "Переключать режим производительности",
    ))
    .on_hover_text(locale.text(
        "Handled by the firmware",
        "Сочетание обрабатывается прошивкой",
    ));
    ui.end_row();
}

fn binding_options(locale: Locale, default: &str) -> [(Binding, &str); 4] {
    [
        (Binding::Default, default),
        (
            Binding::OpenManager,
            locale.text("Open manager", "Открывать менеджер"),
        ),
        (
            Binding::OpenTray,
            locale.text("Open tray", "Открывать трей"),
        ),
        (Binding::Disabled, locale.text("Disabled", "Отключено")),
    ]
}

fn binding_combo(ui: &mut Ui, locale: Locale, id: &str, action: &mut Binding, default: &str) {
    let options = binding_options(locale, default);
    let active = options
        .iter()
        .find(|(value, _)| value == action)
        .map_or(default, |(_, label)| *label);
    egui::ComboBox::from_id_salt(id)
        .selected_text(active)
        .show_ui(ui, |ui| {
            for (binding, text) in options {
                if binding != Binding::Default && text == default {
                    continue;
                }
                ui.selectable_value(action, binding, text);
            }
        });
}

#[cfg(test)]
mod tests {
    use domain::preferences::RefreshCycle;

    #[test]
    fn editor_only_offers_supported_defaults_but_preserves_custom_rates() {
        let modes = [60, 90, 120, 144];
        let defaults = RefreshCycle::default();
        assert_eq!(defaults.selected_rates(&modes), [60, 120]);
        let custom = RefreshCycle::from_values(&[90, 165]).unwrap();
        assert_eq!(custom.selected_rates(&modes), [90, 165]);
    }
}
