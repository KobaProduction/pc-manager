use super::{Integrations, Locale, RequestScope, Ui, Work, dialog};
use crate::presentation::device_card;
use interprocess_communication::integrations::{PhoneChange, PhoneDevice, PhoneGrants};

pub(super) enum Edit {
    Permissions(PhoneDevice),
    Revoke(PhoneDevice),
}

impl Integrations {
    pub(crate) fn phones(&mut self, ui: &mut Ui, l: Locale) {
        let Some(state) = &self.state else {
            return;
        };
        let devices = state.phones.clone();
        if devices.is_empty() {
            self.phone_edit = None;
            return;
        }
        ui.add_space(12.);
        device_card(ui, |ui| {
            ui.strong(l.text("Paired devices", "Подключённые устройства"));
            for device in &devices {
                ui.separator();
                self.phone_row(ui, l, device);
            }
            self.feedback(ui, l, RequestScope::Phone);
        });
        self.phone_dialog(ui, l);
    }

    fn phone_row(&mut self, ui: &mut Ui, l: Locale, device: &PhoneDevice) {
        ui.push_id(&device.id, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&device.name);
                ui.weak(device.id.get(..6).unwrap_or_default());
                ui.weak(if device.online {
                    l.text("Connected", "На связи")
                } else {
                    l.text("Offline", "Не в сети")
                });
                self.actions(ui, l, device);
            })
        });
    }
    fn actions(&mut self, ui: &mut Ui, l: Locale, device: &PhoneDevice) {
        if self.pending.is_some() {
            ui.disable();
        }
        if ui.button(l.text("Permissions", "Права")).clicked() {
            self.phone_edit = Some(Edit::Permissions(device.clone()));
        }
        if device.online && ui.button(l.text("Disconnect", "Отключить")).clicked() {
            self.submit(
                RequestScope::Phone,
                Work::Phone(PhoneChange::Disconnect(device.id.clone())),
            );
        }
        if ui.button(l.text("Revoke", "Отозвать")).clicked() {
            self.phone_edit = Some(Edit::Revoke(device.clone()));
        }
    }

    fn phone_dialog(&mut self, ui: &Ui, l: Locale) {
        let Some(edit) = self.phone_edit.as_mut() else {
            return;
        };
        let response = dialog(ui.ctx(), "paired-phone", 390., |ui| edit.show(ui, l));
        if response.inner == Some(true) {
            let change = edit.change();
            self.submit(RequestScope::Phone, Work::Phone(change));
        }
        if response.inner.is_some() || response.should_close() {
            self.phone_edit = None;
        }
    }
}

impl Edit {
    fn show(&mut self, ui: &mut Ui, l: Locale) -> Option<bool> {
        ui.heading(self.name());
        self.fields(ui, l);
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button(l.text("Cancel", "Отмена")).clicked() {
                return Some(false);
            }
            ui.button(self.action(l)).clicked().then_some(true)
        })
        .inner
    }
    fn name(&self) -> &str {
        match self {
            Self::Permissions(d) | Self::Revoke(d) => &d.name,
        }
    }
    fn action(&self, l: Locale) -> &'static str {
        match self {
            Self::Permissions(_) => l.text("Apply", "Применить"),
            Self::Revoke(_) => l.text("Revoke access", "Отозвать доступ"),
        }
    }
    fn change(&self) -> PhoneChange {
        match self {
            Self::Permissions(d) => PhoneChange::Edit(d.id.clone(), d.grants),
            Self::Revoke(d) => PhoneChange::Revoke(d.id.clone()),
        }
    }
    fn fields(&mut self, ui: &mut Ui, l: Locale) {
        match self {
            Self::Revoke(_) => {
                ui.label(l.text(
                    "Disconnect and require pairing again?",
                    "Отключить телефон и потребовать новое сопряжение?",
                ));
            }
            Self::Permissions(d) => {
                permissions(ui, l, &mut d.grants);
                if d.online {
                    ui.weak(l.text(
                        "Applying permissions ends the current session.",
                        "При изменении прав текущий сеанс завершится.",
                    ));
                }
            }
        }
    }
}

fn permissions(ui: &mut Ui, l: Locale, g: &mut PhoneGrants) {
    ui.checkbox(
        &mut g.controls.input,
        l.text("Mouse and keyboard", "Мышь и клавиатура"),
    );
    ui.checkbox(
        &mut g.controls.media,
        l.text("Media and volume", "Медиа и громкость"),
    );
    ui.checkbox(
        &mut g.controls.slides,
        l.text("Presentations", "Презентации"),
    );
    ui.checkbox(&mut g.screen, l.text("Screen sharing", "Трансляция экрана"));
    ui.checkbox(
        &mut g.power,
        l.text("Sleep and shutdown", "Сон и выключение"),
    );
}
