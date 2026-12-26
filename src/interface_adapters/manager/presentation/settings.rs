use super::{Locale, Manager, PreviewDialog, dialog, page_header, widgets::dialog_footer};
use domain::{
    DeviceSnapshot,
    preferences::{LanguagePreference, PreferenceChange, PreferenceSnapshot, ThemePreference},
};
use eframe::egui::{self, Ui};
use interprocess_communication::preferences::{PreferenceObserver, PreferenceView};

pub(super) struct Editor<'a> {
    pub(super) locale: Locale,
    pub(super) observer: &'a PreferenceObserver,
    pub(super) snapshot: &'a PreferenceSnapshot,
}

impl Manager {
    pub(super) fn settings(
        &mut self,
        ui: &mut Ui,
        state: Option<&PreferenceView>,
        devices: Option<&DeviceSnapshot>,
    ) {
        let locale = self.locale;
        page_header(ui, locale.text("Settings", "Настройки"), |_| ());
        let Some(view) = state.filter(|view| view.connected) else {
            self.offline_settings(ui, state);
            return;
        };
        if let Some(snapshot) = &view.snapshot {
            self.open_settings_preview(view, snapshot.revision);
            self.connected_settings(ui, view, snapshot, devices);
        }
        save_error(ui, locale, view);
    }
    fn connected_settings(
        &mut self,
        ui: &mut Ui,
        view: &PreferenceView,
        snapshot: &PreferenceSnapshot,
        devices: Option<&DeviceSnapshot>,
    ) {
        let locale = self.locale;
        if let Some(observer) = &self.preferences {
            let editor = Editor {
                locale,
                observer,
                snapshot,
            };
            ui.add_enabled_ui(!view.pending, |ui| {
                editor.show(
                    ui,
                    devices,
                    #[cfg(windows)]
                    self.controls.as_mut(),
                );
            });
            self.presets.show(ui, locale, view, observer);
            editor.reset(ui, &mut self.reset_requested, view.pending);
        }
    }

    fn offline_settings(&mut self, ui: &mut Ui, state: Option<&PreferenceView>) {
        let locale = self.locale;
        ui.label(locale.text("Preferences unavailable", "Настройки недоступны"));
        if ui.button(locale.text("Retry", "Повторить")).clicked() {
            self.connect_preferences(ui.ctx());
        }
        if let Some((state, observer)) = state.zip(self.preferences.as_ref()) {
            self.presets.show_draft(ui, locale, state, observer);
        }
    }
    fn open_settings_preview(&mut self, state: &PreferenceView, revision: u64) {
        match self.preview_dialog {
            Some(PreviewDialog::Presets) => self.presets.open(state, revision),
            Some(PreviewDialog::ResetSettings) => self.reset_requested = true,
            _ => return,
        }
        self.preview_dialog = None;
    }
}

const SUBMISSION_FAILURE: &str = "preference-submission-failed";

pub(crate) fn submit_change(ui: &Ui, observer: &PreferenceObserver, change: PreferenceChange) {
    let rejected = !observer.change(change);
    ui.ctx()
        .data_mut(|data| data.insert_temp(egui::Id::unique(SUBMISSION_FAILURE), rejected));
    ui.request_repaint();
}

pub(crate) fn save_error(ui: &mut Ui, locale: Locale, state: &PreferenceView) {
    let rejected = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(egui::Id::unique(SUBMISSION_FAILURE)))
        .unwrap_or(false);
    if rejected {
        ui.weak(locale.text(
            "Could not send this setting. Try again.",
            "Не удалось отправить настройку. Повторите попытку.",
        ));
    } else if let Some(error) = &state.error {
        ui.weak(locale.text("Could not save settings", "Не удалось сохранить настройки"))
            .on_hover_text(error);
    }
}

impl Editor<'_> {
    pub(super) fn submit(&self, ui: &Ui, change: PreferenceChange) {
        submit_change(ui, self.observer, change);
    }

    fn show(
        &self,
        ui: &mut Ui,
        devices: Option<&DeviceSnapshot>,
        #[cfg(windows)] controls: Option<&mut crate::controls::Controls>,
    ) {
        self.appearance(ui);
        self.notifications(
            ui,
            devices,
            #[cfg(windows)]
            controls,
        );
        self.runtime(ui);
        self.tray(ui);
    }

    fn appearance(&self, ui: &mut Ui) {
        let locale = self.locale;
        let snapshot = self.snapshot;
        let choices = [
            (
                LanguagePreference::System,
                locale.text("System", "Системный"),
            ),
            (LanguagePreference::English, "English"),
            (LanguagePreference::Russian, "Русский"),
        ];
        let title = locale.text("Language", "Язык");
        let language = choice(ui, "language-choice", title, snapshot.language, &choices);
        if language != snapshot.language {
            self.submit(ui, PreferenceChange::Language(language));
        }
        self.theme(ui);
        self.style(ui);
    }
    fn theme(&self, ui: &mut Ui) {
        let locale = self.locale;
        let current = self.snapshot.theme;
        let choices = [
            (ThemePreference::System, locale.text("System", "Системное")),
            (ThemePreference::Light, locale.text("Light", "Светлое")),
            (ThemePreference::Dark, locale.text("Dark", "Тёмное")),
        ];
        let title = locale.text("Appearance", "Оформление");
        let theme = choice(ui, "theme-choice", title, current, &choices);
        if theme != current {
            self.submit(ui, PreferenceChange::Theme(theme));
        }
    }

    fn style(&self, ui: &mut Ui) {
        let locale = self.locale;
        let current = self.snapshot.classic_design;
        let choices = [
            (false, locale.text("Modern", "Современный")),
            (true, locale.text("Classic", "Классический")),
        ];
        let title = locale.text("Visual style", "Стиль интерфейса");
        let classic = choice(ui, "visual-style", title, current, &choices);
        if classic != current {
            self.submit(ui, PreferenceChange::ClassicDesign(classic));
        }
    }

    pub(super) fn toggle(
        &self,
        ui: &mut Ui,
        title: &str,
        mut value: bool,
        change: fn(bool) -> PreferenceChange,
    ) {
        if ui.checkbox(&mut value, title).changed() {
            self.submit(ui, change(value));
        }
    }

    fn runtime(&self, ui: &mut Ui) {
        let locale = self.locale;
        ui.separator();
        self.toggle(
            ui,
            locale.text("Start tray at sign-in", "Показывать трей при входе"),
            self.snapshot.tray_autostart,
            PreferenceChange::TrayAutostart,
        );
        self.toggle(
            ui,
            locale.text("Check for updates daily", "Проверять обновления ежедневно"),
            self.snapshot.check_updates,
            PreferenceChange::CheckUpdates,
        );
    }

    const TRAY_LABELS: [(&'static str, &'static str); 6] = [
        ("Performance mode", "Производительность"),
        ("Internal display", "Встроенный дисплей"),
        ("Charge limit", "Порог заряда"),
        ("Battery power", "Мощность батареи"),
        ("Microphone", "Микрофон"),
        ("Connection status", "Состояние подключения"),
    ];
    fn tray(&self, ui: &mut Ui) {
        let locale = self.locale;
        ui.separator();
        ui.strong(locale.text("Tray sections", "Разделы трея"));
        egui::Grid::new("tray-sections").show(ui, |ui| {
            for (index, (en, ru)) in Self::TRAY_LABELS.into_iter().enumerate() {
                self.tray_section(ui, index, locale.text(en, ru));
                if index % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    }

    fn tray_section(&self, ui: &mut Ui, index: usize, title: &str) {
        let sections = self.snapshot.tray_sections;
        let mut active = sections.has(index);
        if ui.checkbox(&mut active, title).changed() {
            self.submit(
                ui,
                PreferenceChange::TraySections(sections.with(index, active)),
            );
        }
    }

    fn reset(&self, ui: &mut Ui, open: &mut bool, busy: bool) {
        let locale = self.locale;
        ui.separator();
        let requested = ui
            .add_enabled(
                !busy,
                egui::Button::new(
                    locale.text("Restore default settings", "Восстановить настройки"),
                ),
            )
            .clicked();
        if *open || requested {
            let modal = dialog(ui.ctx(), "reset-preferences", 420.0, |ui| {
                self.reset_dialog(ui, busy)
            });
            *open = modal.inner && !modal.should_close();
        }
    }

    fn reset_dialog(&self, ui: &mut Ui, busy: bool) -> bool {
        let locale = self.locale;
        ui.heading(locale.text("Restore default settings?", "Восстановить настройки?"));
        ui.add(egui::Label::new(locale.text(
            "Restores appearance, shortcuts, tray settings and presets. On supported hardware, the current charge limit returns to 100% first.",
            "Сбрасывает оформление, действия клавиш, настройки трея и пресеты. Если ноутбук поддерживает ограничение заряда, сначала нужно подтвердить предел 100%.",
        )).wrap());
        dialog_footer(ui, |ui| {
            let restore = ui
                .add_enabled(
                    !busy,
                    egui::Button::new(locale.text("Restore", "Восстановить")),
                )
                .clicked();
            let cancel = ui.button(locale.text("Cancel", "Отмена")).clicked();
            !(cancel || restore && self.observer.reset_preferences(self.snapshot.revision))
        })
    }
}

pub(super) fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    label: &str,
    current: T,
    items: &[(T, &str)],
) -> T {
    let mut selected = current;
    let title = items
        .iter()
        .find(|(value, _)| *value == current)
        .map_or("", |(_, title)| *title);
    settings_row(ui, label, |ui| {
        egui::ComboBox::from_id_salt(id)
            .selected_text(title)
            .show_ui(ui, |ui| {
                for &(value, text) in items {
                    ui.selectable_value(&mut selected, value, text);
                }
            });
    });
    selected
}

pub(super) fn settings_row<R>(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    let label_width = (ui.available_width() * 0.43).min(160.0);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, ui.spacing().interact_size.y),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_width(label_width);
                ui.add(egui::Label::new(label).wrap());
            },
        );
        control(ui)
    })
    .inner
}
