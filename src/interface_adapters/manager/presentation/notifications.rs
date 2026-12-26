use super::{
    Locale,
    settings::{Editor, choice, settings_row},
};
use domain::{
    DeviceSnapshot,
    preferences::{OsdChange, OsdMonitor, OsdPosition, PreferenceChange},
};
use eframe::egui::{self, Ui};

impl Editor<'_> {
    pub(super) fn notifications(
        &self,
        ui: &mut Ui,
        devices: Option<&DeviceSnapshot>,
        #[cfg(windows)] controls: Option<&mut crate::controls::Controls>,
    ) {
        self.notification_options(ui);
        if self.snapshot.osd.enabled
            && let Some(devices) = devices
        {
            self.display(
                ui,
                &devices.monitors,
                #[cfg(windows)]
                controls,
            );
        }
    }
    fn notification_options(&self, ui: &mut Ui) {
        let locale = self.locale;
        ui.separator();
        ui.strong(locale.text("On-screen display", "Экранные уведомления"));
        let title = locale.text("Show notifications", "Показывать уведомления");
        self.toggle(ui, title, self.snapshot.osd.enabled, |value| {
            PreferenceChange::Osd(OsdChange::Enabled(value))
        });
        if self.snapshot.osd.enabled {
            self.position(ui);
        }
        self.sound(ui);
    }
    fn sound(&self, ui: &mut Ui) {
        let locale = self.locale;
        let sound = locale.text("Play notification sound", "Звук уведомлений");
        self.toggle(ui, sound, self.snapshot.osd.sound, |value| {
            PreferenceChange::Osd(OsdChange::Sound(value))
        });
    }

    fn display(
        &self,
        ui: &mut Ui,
        monitors: &[u8],
        #[cfg(windows)] controls: Option<&mut crate::controls::Controls>,
    ) {
        if !monitors.is_empty() {
            let locale = self.locale;
            let title = locale.text("Notification display", "Экран уведомлений");
            let current = self.snapshot.osd.monitor;
            let next = settings_row(ui, title, |ui| monitor_combo(ui, locale, current, monitors));
            if next != current {
                self.submit(ui, PreferenceChange::Osd(OsdChange::Monitor(next)));
            }
        }
        #[cfg(windows)]
        if let Some(controls) = controls {
            render_osd_test(ui, self.locale, controls);
        }
    }

    fn position(&self, ui: &mut Ui) {
        let locale = self.locale;
        let current = self.snapshot.osd.position;
        let items = OsdPosition::ALL.map(|value| (value, position_label(locale, value)));
        let title = locale.text("Position", "Положение");
        let next = choice(ui, "osd-position", title, current, &items);
        if next != current {
            self.submit(ui, PreferenceChange::Osd(OsdChange::Position(next)));
        }
    }
}

fn monitor_combo(ui: &mut Ui, locale: Locale, current: OsdMonitor, monitors: &[u8]) -> OsdMonitor {
    let default = locale.text("Automatic", "Автоматически");
    let label = |index: u8| format!("{} {index}", locale.text("Display", "Экран"));
    let mut choice = current;
    egui::ComboBox::from_id_salt("osd-monitor")
        .selected_text(current.0.map_or_else(|| default.to_owned(), label))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, OsdMonitor(None), default);
            for &index in monitors {
                ui.selectable_value(&mut choice, OsdMonitor(Some(index)), label(index));
            }
        });
    choice
}

#[cfg(windows)]
fn render_osd_test(ui: &mut Ui, locale: Locale, controls: &mut crate::controls::Controls) {
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                controls.available(),
                egui::Button::new(locale.text(
                    "Test on-screen notification",
                    "Проверить экранное уведомление",
                )),
            )
            .clicked()
        {
            controls.apply(domain::controls::Control::PreviewOsd);
        }
        let (_, slot) = ui.allocate_exact_size(egui::vec2(18.0, 20.0), egui::Sense::hover());
        controls.paint_feedback(ui, slot, locale);
    });
}

fn position_label(locale: Locale, position: OsdPosition) -> &'static str {
    let (en, ru) = [
        ("Top left", "Сверху слева"),
        ("Top center", "Сверху по центру"),
        ("Top right", "Сверху справа"),
        ("Center left", "Слева"),
        ("Center", "По центру"),
        ("Center right", "Справа"),
        ("Bottom left", "Снизу слева"),
        ("Bottom center", "Снизу по центру"),
        ("Bottom right", "Снизу справа"),
    ][position as usize];
    locale.text(en, ru)
}
