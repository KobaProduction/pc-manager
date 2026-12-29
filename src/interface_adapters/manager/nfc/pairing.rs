use super::{Locale, NfcPanel, Snapshot, Status, Ui, device_card, status_text};
use domain::nfc::pairing::{Change, Setup};
use eframe::egui;

pub(super) fn prepare(state: &Snapshot) -> Result<Setup, Status> {
    if state.status != Status::Ready {
        return Err(state.status);
    }
    let mut nonce = [0; 32];
    getrandom::fill(&mut nonce).map_err(|_| Status::Failed)?;
    Setup::prepare(state, &nonce)
}

impl NfcPanel {
    pub(crate) fn phone_card(&mut self, ui: &mut Ui, locale: Locale) {
        self.receive();
        if !self.state.present {
            return;
        }
        ui.add_space(12.);
        device_card(ui, |ui| {
            ui.strong(locale.text("Pair via NFC", "Подключение по NFC"));
            self.phone_content(ui, locale);
            if let Some(status) = self.status {
                ui.label(status_text(locale, status));
            }
        });
    }

    fn phone_content(&mut self, ui: &mut Ui, locale: Locale) {
        if self.recovery_required || self.state.status != Status::Ready {
            self.recheck(ui, locale);
            return;
        }
        let message = match &self.pairing {
            _ if self.draft.is_some() => locale.text(
                "Close the NFC editor first.",
                "Сначала закройте редактор NFC.",
            ),
            _ if self.state.field.is_none() => super::field_unknown(locale),
            Ok(Setup::Ready) => locale.text(
                "Ready. Hold your unlocked Android phone near the NFC tag.",
                "Всё готово. Поднесите разблокированный телефон Android к метке.",
            ),
            Err(status) => status_text(locale, *status),
            Ok(Setup::Pending(..)) => return self.offer_pairing(ui, locale),
        };
        ui.label(message);
    }

    fn recheck(&mut self, ui: &mut Ui, locale: Locale) {
        if self.state.status != Status::Ready {
            ui.label(status_text(locale, self.state.status));
            if self.state.status == Status::Busy {
                ui.weak(locale.text(
                    "Close other NFC apps. If the controller stays busy, restart NTAG5 in Device Manager.",
                    "Закройте другие NFC-приложения. Если ошибка останется, перезапустите NTAG5 в диспетчере устройств.",
                ));
            }
        }
        let button = egui::Button::new(locale.text("Read tag again", "Прочитать метку заново"));
        if ui.add_enabled(!self.busy(), button).clicked() {
            self.refresh();
        }
    }

    pub(super) fn offer_pairing(&mut self, ui: &mut Ui, locale: Locale) {
        let Ok(Setup::Pending(change, request)) = &self.pairing else {
            return;
        };
        ui.weak(description(locale, *change));
        let button = egui::Button::new(
            locale.text("Write PC Manager to tag", "Записать PC Manager на метку"),
        );
        let clear = self.state.field == Some(false);
        if ui.add_enabled(clear && !self.busy(), button).clicked() {
            let request = request.clone();
            self.status = None;
            self.submit(request);
        }
        self.write_hint(ui, locale);
    }

    fn write_hint(&self, ui: &mut Ui, locale: Locale) {
        if self.state.field != Some(false) {
            ui.label(locale.text(
                "Move the phone away to write.",
                "Для записи уберите телефон от метки.",
            ));
        } else if self.writing {
            ui.label(locale.text("Writing and verifying…", "Запись и проверка…"));
        }
    }
}

fn description(locale: Locale, change: Change) -> &'static str {
    match change {
        Change::Initialize => locale.text(
            "The tag is empty. Add PC Manager to open it on Android by touch.",
            "Метка пуста. Запишите PC Manager для запуска на Android касанием.",
        ),
        Change::ReplaceXiaomi => locale.text(
            "PC Manager will replace the Xiaomi record and open on Android by touch.",
            "Запись PC Manager заменит запись Xiaomi. Касание откроет приложение на Android.",
        ),
        Change::Prepend => locale.text(
            "PC Manager will open first. Your other records will stay on the tag.",
            "Первым откроется PC Manager. Остальные записи останутся на метке.",
        ),
        Change::MoveFirst => locale.text(
            "Move PC Manager to the first position so Android can open it by touch.",
            "Переместите PC Manager на первое место для запуска на Android касанием.",
        ),
    }
}
