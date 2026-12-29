use super::{Locale, NfcPanel, Snapshot, Status, Ui};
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
