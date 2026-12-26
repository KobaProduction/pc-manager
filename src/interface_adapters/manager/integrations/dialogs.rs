use super::{
    AdminState, Change, Dialog, Integrations, Locale, RequestScope, Section, Work, admin_error,
    dialog, error_label, lock_pending, progress_slot,
};
use eframe::egui::{self, Context, Ui};
#[path = "credentials.rs"]
mod credentials;
#[path = "permissions.rs"]
mod permissions;
use credentials::{addresses, copy_credential, pairing_dialog};
use permissions::{change_token, confirm_authentication, create_connection, permissions};

impl Integrations {
    pub(super) fn show_dialog(
        &mut self,
        ctx: &Context,
        locale: Locale,
        section: Section,
        state: Option<&AdminState>,
    ) {
        let Some(mut active) = self.dialog.take() else {
            return;
        };
        let scope = RequestScope::Dialog(section);
        let controls = DialogControls {
            locale,
            ready: state.is_some() && self.pending.is_none(),
            busy: self.pending == Some(scope),
            error: self.request_error(scope),
        };
        let result = dialog(ctx, "integration-dialog", active.width(), |ui| {
            lock_pending(ui, controls.busy);
            active.render(ui, controls, state)
        });
        let keep = controls.busy || !result.should_close();
        self.dialog_result(scope, active, result.inner, keep);
    }

    fn dialog_result(
        &mut self,
        scope: RequestScope,
        active: Dialog,
        action: DialogAction,
        keep: bool,
    ) {
        match action {
            DialogAction::Stay if keep => self.dialog = Some(active),
            DialogAction::Commit(change) => {
                self.dialog = Some(active);
                self.submit(scope, Work::Change(change));
            }
            DialogAction::GeneratePairing => {
                self.dialog = Some(active);
                self.submit(scope, Work::PairingCode);
            }
            _ => self.clear_error(scope),
        }
    }
}

impl Dialog {
    fn width(&self) -> f32 {
        if matches!(self, Self::Addresses(_)) {
            510.0
        } else {
            420.0
        }
    }

    fn render(
        &mut self,
        ui: &mut Ui,
        controls: DialogControls<'_>,
        state: Option<&AdminState>,
    ) -> DialogAction {
        let locale = controls.locale;
        let ready = state.is_some_and(|state| state.home_assistant_ready);
        match self {
            Dialog::Addresses(section) => addresses(ui, locale, state, *section),
            Dialog::Credential(credential) => copy_credential(ui, locale, credential),
            Dialog::Pairing(code) => pairing_dialog(ui, code.as_deref(), ready, controls),
            Dialog::Permissions(edit) => permissions(ui, locale, edit, controls),
            Dialog::Create(name) => create_connection(ui, locale, name, controls),
            Dialog::ConfirmMode(mode) => confirm_authentication(ui, locale, *mode, controls),
            Dialog::ChangeToken(connection, action) => {
                change_token(ui, locale, connection, *action, controls)
            }
        }
    }
}

enum DialogAction {
    Stay,
    Close,
    Commit(Change),
    GeneratePairing,
}

#[derive(Clone, Copy)]
struct DialogControls<'a> {
    locale: Locale,
    ready: bool,
    busy: bool,
    error: Option<&'a str>,
}
fn close(ui: &mut Ui, locale: Locale) -> DialogAction {
    if ui.button(locale.text("Close", "Закрыть")).clicked() {
        DialogAction::Close
    } else {
        DialogAction::Stay
    }
}

impl DialogControls<'_> {
    fn confirm(self, ui: &mut Ui, label: &str, change: Change, enabled: bool) -> DialogAction {
        self.actions(ui, label, enabled, DialogAction::Commit(change))
    }
    fn actions(
        self,
        ui: &mut Ui,
        action: &str,
        enabled: bool,
        outcome: DialogAction,
    ) -> DialogAction {
        if let Some(error) = self.error {
            error_label(ui, admin_error(self.locale, error));
        }
        footer(ui, |_| {}, |ui| self.buttons(ui, action, enabled, outcome))
    }
    fn buttons(
        self,
        ui: &mut Ui,
        action: &str,
        enabled: bool,
        outcome: DialogAction,
    ) -> DialogAction {
        let cancel = match outcome {
            DialogAction::GeneratePairing => self.locale.text("Close", "Закрыть"),
            _ => self.locale.text("Cancel", "Отмена"),
        };

        let apply = ui.add_enabled(self.ready && enabled, egui::Button::new(action));
        let cancel = ui.button(cancel);
        progress_slot(ui, self.busy);
        if apply.clicked() {
            outcome
        } else if cancel.clicked() {
            DialogAction::Close
        } else {
            DialogAction::Stay
        }
    }
}
fn footer<R>(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui) -> R) -> R {
    ui.separator();
    egui::Sides::new()
        .shrink_left()
        .wrap()
        .show(ui, left, right)
        .1
}
