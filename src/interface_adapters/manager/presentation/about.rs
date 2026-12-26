use super::{
    Locale, Manager, PreviewDialog, connection_label, dialog, page_header, widgets::dialog_footer,
};
use eframe::egui::{self, Ui};
use interprocess_communication::ViewState;
use std::sync::LazyLock;

static LICENSE_TEXT: LazyLock<String> = LazyLock::new(|| {
    include_str!("../../../../LICENSE")
        .replace("\r\n", "\n")
        .trim_end()
        .split("\n\n")
        .map(|paragraph| paragraph.replace('\n', " "))
        .collect::<Vec<_>>()
        .join("\n\n")
});

impl Manager {
    pub(super) fn about(&mut self, ui: &mut Ui, state: Option<&ViewState>) {
        let locale = self.locale;
        if matches!(self.preview_dialog, Some(PreviewDialog::License)) {
            self.license_open = true;
            self.preview_dialog = None;
        }
        self.license_open |= page_header(ui, locale.text("About", "О программе"), |ui| {
            ui.button(locale.text("License", "Лицензия")).clicked()
        });
        credits(ui, locale);
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(updates) = &mut self.updates {
            updates.show(ui, locale);
        }
        self.diagnostics(ui, state);
        if self.license_open {
            self.license_open = license_dialog(ui, locale);
        }
    }

    fn diagnostics(&mut self, ui: &mut Ui, state: Option<&ViewState>) {
        let locale = self.locale;
        self.version(ui);
        let label = locale.text("Check connection", "Проверить связь");
        egui::Sides::new().shrink_left().wrap().show(
            ui,
            |ui| ui.label(connection_label(locale, state)),
            |ui| self.connection_action(ui, state, label),
        );
        if let Some(ViewState::Failed(error)) = state {
            ui.weak(error);
        }
        if let Some(error) = &self.connection_error {
            ui.weak(error);
        }
    }
    fn version(&self, ui: &mut Ui) {
        let locale = self.locale;
        if let Some(session) = &self.session {
            let identity = session.expected_identity();
            ui.label(format!(
                "{} {}",
                locale.text("Version", "Версия"),
                identity.version
            ));
        }
    }
}

fn credits(ui: &mut Ui, locale: Locale) {
    ui.horizontal_wrapped(|ui| {
        ui.label(locale.text(
            "Developed by Koba Production",
            "Разработчик Koba Production",
        ));
        ui.hyperlink_to(
            locale.text("GitHub repository", "Репозиторий GitHub"),
            "https://github.com/KobaProduction/pc-manager",
        );
    });
}

fn license_dialog(ui: &mut Ui, locale: Locale) -> bool {
    let modal = dialog(ui.ctx(), "koba-license", 560.0, |ui| {
        ui.heading(locale.text("MIT license", "Лицензия MIT"));
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 150.0).clamp(48.0, 380.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(LICENSE_TEXT.as_str())
                        .wrap()
                        .selectable(true),
                );
            });
        dialog_footer(ui, |ui| {
            ui.button(locale.text("Close", "Закрыть")).clicked()
        })
    });
    !modal.inner && !modal.should_close()
}
