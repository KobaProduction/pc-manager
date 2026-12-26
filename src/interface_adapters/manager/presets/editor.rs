use super::actions::choices;
use super::fields::{Fields, new_preset};
use super::reorder::{List, collection, scroll_during_drag};
use super::{Draft, EditorAction, Locale, PreferenceView, SubmissionIssue, dialog};
use domain::presets;
use eframe::egui::{self, Ui};

impl SubmissionIssue {
    fn message(&self, locale: Locale) -> &'static str {
        match self {
            SubmissionIssue::Busy => locale.text(
                "Could not send the change. Try again.",
                "Не удалось отправить изменение. Попробуйте ещё раз.",
            ),
            SubmissionIssue::Rejected => locale.text(
                "The session rejected the change. Your draft is still open.",
                "Сеанс отклонил изменение. Черновик остаётся в редакторе.",
            ),
            SubmissionIssue::Unconfirmed => locale.text(
                "The session did not confirm the change. Your draft is still open.",
                "Сеанс не подтвердил изменение. Черновик остаётся в редакторе.",
            ),
        }
    }
}

impl Draft {
    fn heading(&self, ui: &mut Ui, title: &str) {
        egui::Sides::new().show(
            ui,
            |ui| ui.heading(title),
            |ui| {
                if self.submission.is_some() {
                    ui.spinner();
                }
            },
        );
    }

    fn feedback(&self, ui: &mut Ui, locale: Locale, state: &PreferenceView) {
        let message = if !state.connected {
            Some(locale.text(
                "The session is unavailable. Your draft is still open.",
                "Сеанс недоступен. Черновик остаётся в редакторе.",
            ))
        } else if state.presets != self.original {
            Some(locale.text(
                "Presets changed in another window. Reopen the editor before saving.",
                "Пресеты изменились в другом окне. Перед сохранением откройте редактор заново.",
            ))
        } else {
            self.issue.as_ref().map(|issue| issue.message(locale))
        };
        if let Some(message) = message {
            ui.colored_label(ui.visuals().warn_fg_color, message);
        }
    }

    pub(super) fn editor(
        &mut self,
        ui: &Ui,
        locale: Locale,
        state: &PreferenceView,
        ready: bool,
    ) -> EditorAction {
        let modal = dialog(ui.ctx(), "tray-preset-editor", 672.0, |ui| {
            self.heading(ui, locale.text("Tray presets", "Пресеты трея"));
            self.contents(ui, locale, state);
            self.feedback(ui, locale, state);
            ui.separator();
            self.footer(ui, locale, ready)
        });
        if self.dismissible() && modal.should_close() {
            EditorAction::Close
        } else {
            modal.inner
        }
    }

    fn contents(&mut self, ui: &mut Ui, locale: Locale, state: &PreferenceView) {
        let pending = self.submission.is_some();
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 150.0).max(64.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if pending || !state.connected {
                    ui.visuals_mut().disabled_alpha = 1.0;
                    ui.disable();
                }
                scroll_during_drag(ui);
                self.rows(ui, locale, state);
            });
    }
    fn rows(&mut self, ui: &mut Ui, locale: Locale, state: &PreferenceView) {
        let actions = choices(&state.catalog, locale);
        let fields = Fields {
            locale,
            actions: &actions,
        };
        let list = List {
            bounds: 0..=16,
            add: locale.text("Add preset", "Добавить пресет"),
        };
        collection(
            ui,
            &mut self.presets,
            list,
            || new_preset(locale),
            |ui, preset, order| fields.edit(ui, preset, order),
        );
    }
    fn footer(&self, ui: &mut Ui, locale: Locale, ready: bool) -> EditorAction {
        let save = ready && presets::valid(&self.presets);
        let reset =
            egui::Button::new(locale.text("Restore defaults", "Восстановить исходные")).wrap();
        let (restore, action) = egui::Sides::new().shrink_left().wrap().show(
            ui,
            |ui| ui.add_enabled(ready, reset).clicked(),
            |ui| self.buttons(ui, locale, save),
        );
        if restore {
            EditorAction::Restore
        } else {
            action
        }
    }

    pub(super) fn restore_dialog(
        &self,
        ui: &Ui,
        locale: Locale,
        state: &PreferenceView,
        ready: bool,
    ) -> EditorAction {
        let pending = self.submission.is_some();
        let response = dialog(ui.ctx(), "reset-tray-presets", 420.0, |ui| {
            self.restore_notice(ui, locale, state);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.buttons(ui, locale, ready)
            })
            .inner
        });
        if !pending && response.should_close() {
            EditorAction::Back
        } else {
            response.inner
        }
    }

    fn restore_notice(&self, ui: &mut Ui, locale: Locale, state: &PreferenceView) {
        self.heading(
            ui,
            locale.text("Restore default presets?", "Восстановить исходные пресеты?"),
        );
        ui.label(locale.text(
            "This will replace your custom presets.",
            "Пользовательские пресеты будут заменены.",
        ));
        self.feedback(ui, locale, state);
        ui.separator();
    }
    fn buttons(&self, ui: &mut Ui, locale: Locale, ready: bool) -> EditorAction {
        let (submit, cancel_action) = if self.restoring {
            (locale.text("Restore", "Восстановить"), EditorAction::Back)
        } else {
            (locale.text("Save", "Сохранить"), EditorAction::Close)
        };
        let pending = self.submission.is_some();
        let submit = ui.add_enabled(ready, egui::Button::new(submit));
        let cancel = ui.add_enabled(!pending, egui::Button::new(locale.text("Cancel", "Отмена")));
        if submit.clicked() {
            EditorAction::Submit
        } else if cancel.clicked() {
            cancel_action
        } else {
            EditorAction::Keep
        }
    }
}
