use super::panel::{SessionAction, session_action};
use super::{Integrations, Locale, RequestScope, Ui, Work, dialog};
use crate::presentation::device_card;
use interprocess_communication::integrations::{PhoneChange, PhoneDevice, PhoneGrants};

pub(super) enum Edit {
    Permissions(PhoneDevice),
    Revoke(PhoneDevice),
}

fn labels(devices: &[PhoneDevice]) -> Vec<PhoneDevice> {
    let mut rows = devices.to_vec();
    for row in &mut rows {
        if devices.iter().any(|d| d.name == row.name && d.id != row.id) {
            let short = row.id.get(..8).unwrap_or(&row.id);
            let collision = devices
                .iter()
                .any(|d| d.id != row.id && d.id.starts_with(short));
            let suffix = if collision { &row.id } else { short };
            row.name = format!("{} · {suffix}", row.name);
        }
    }
    rows
}

impl Integrations {
    pub(crate) fn phones(&mut self, ui: &mut Ui, l: Locale) {
        let devices = self.state.as_ref().map(|state| labels(&state.phones));
        ui.add_space(12.);
        device_card(ui, |ui| {
            ui.strong(l.text("Sessions", "Сеансы"));
            self.phone_list_status(ui, l, devices.as_deref());
            for device in devices.iter().flatten() {
                self.phone_row(ui, l, device);
            }
            self.feedback(ui, l, RequestScope::Phone);
        });
        self.phone_dialog(ui, l);
    }

    fn phone_list_status(&mut self, ui: &mut Ui, l: Locale, devices: Option<&[PhoneDevice]>) {
        if devices.is_some_and(|items| !items.is_empty()) {
            return;
        }
        self.phone_edit = None;
        ui.weak(match devices {
            Some(_) => l.text(
                "Paired phones and their permissions will appear here.",
                "Здесь появятся подключённые телефоны и их права.",
            ),
            None if self.disconnected => {
                l.text("Session service unavailable", "Служба сеансов недоступна")
            }
            None => l.text("Loading sessions…", "Загружаем сеансы…"),
        });
    }

    fn phone_row(&mut self, ui: &mut Ui, l: Locale, device: &PhoneDevice) {
        super::panel::session_row(
            ui,
            ("phone", &device.id),
            &device.name,
            |ui| super::panel::connection_status(ui, l, device.online),
            |ui| self.actions(ui, l, device),
        );
    }
    fn actions(&mut self, ui: &mut Ui, l: Locale, device: &PhoneDevice) {
        if self.pending.is_some() {
            ui.disable();
        }
        let disconnect = device.online.then(|| l.text("Disconnect", "Отключить"));
        match session_action(ui, l, disconnect) {
            Some(SessionAction::Permissions) => {
                self.phone_edit = Some(Edit::Permissions(device.clone()));
            }
            Some(SessionAction::Extra) => self.submit(
                RequestScope::Phone,
                Work::Phone(PhoneChange::Disconnect(device.id.clone())),
            ),
            Some(SessionAction::Revoke) => self.phone_edit = Some(Edit::Revoke(device.clone())),
            None => {}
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

pub(crate) fn permissions(ui: &mut Ui, l: Locale, g: &mut PhoneGrants) {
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

#[test]
fn matching_models_get_distinct_labels_without_modifying_stored_names() {
    let phones = ["12345678aa", "12345678bb"].map(|id| PhoneDevice {
        name: "Android".into(),
        id: id.into(),
        online: false,
        grants: PhoneGrants::default(),
    });
    let display = labels(&phones);
    assert_ne!(display[0].name, display[1].name);
    assert_eq!(phones[0].name, "Android");
    assert_eq!(labels(&phones[..1]), phones[..1]);
}
