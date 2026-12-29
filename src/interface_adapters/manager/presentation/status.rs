use super::{Locale, Manager, Page};
use domain::{RefreshResult, RuntimeHealth};
use eframe::egui::{self, Ui};
use interprocess_communication::{RefreshState, ViewState};

impl Manager {
    pub(super) fn connection_action(
        &mut self,
        ui: &mut Ui,
        state: Option<&ViewState>,
        refresh_label: &str,
    ) {
        let locale = self.locale;
        match state {
            Some(ViewState::Observing { refresh, .. }) => {
                self.refresh_action(ui, refresh_label, *refresh);
            }
            Some(ViewState::Connecting) => {
                ui.spinner();
            }
            _ if self.session.is_some()
                && ui.button(locale.text("Retry", "Повторить")).clicked() =>
            {
                self.connect(ui.ctx());
            }
            _ => {}
        }
    }
    fn refresh_action(&self, ui: &mut Ui, refresh_label: &str, refresh: RefreshState) {
        let ready = refresh != RefreshState::Pending;
        let locale = self.locale;
        let button = egui::Button::new(refresh_label);
        let requested = ui.add_enabled(ready, button).clicked()
            && self
                .observer
                .as_ref()
                .is_some_and(interprocess_communication::Observer::refresh);
        let (bounds, feedback) =
            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
        if !ready || requested {
            egui::Spinner::new().paint_at(ui, bounds.shrink(2.0));
        } else if matches!(self.page, Page::Overview | Page::Device)
            && let Some(controls) = &self.controls
        {
            controls.paint_feedback(ui, feedback, locale);
        }
    }
}

pub(crate) fn connection_label(locale: Locale, state: Option<&ViewState>) -> &'static str {
    match state {
        Some(ViewState::Connecting) => {
            locale.text("Connecting to session…", "Подключение к сеансу…")
        }
        Some(ViewState::Observing {
            health, snapshot, ..
        }) => observed_label(locale, *health, snapshot.firmware_issue()),
        Some(ViewState::Offline(health)) if *health != RuntimeHealth::Ready => {
            health_label(locale, *health)
        }
        Some(ViewState::Failed(_)) => {
            locale.text("Connection lost or invalid", "Ошибка подключения к сеансу")
        }
        _ => locale.text("Session unavailable", "Сеанс недоступен"),
    }
}

fn observed_label(
    locale: Locale,
    health: RuntimeHealth,
    issue: Option<domain::firmware::FirmwareIssue>,
) -> &'static str {
    if health == RuntimeHealth::Ready
        && let Some(issue) = issue
    {
        let (en, ru) = crate::firmware_status::labels(issue);
        return locale.text(en, ru);
    }
    health_label(locale, health)
}

fn health_label(locale: Locale, health: RuntimeHealth) -> &'static str {
    match health {
        RuntimeHealth::Ready => locale.text("Connected", "Подключено"),
        RuntimeHealth::CoreUnavailable => locale.text(
            "PC Manager service unavailable. Charge limit not monitored.",
            "Служба PC Manager недоступна. Порог заряда не контролируется.",
        ),
        RuntimeHealth::VersionMismatch => {
            locale.text("Incompatible components", "Несовместимые компоненты")
        }
        RuntimeHealth::SessionUnavailable => locale.text("Session unavailable", "Сеанс недоступен"),
    }
}

pub(super) fn render_device_status(ui: &mut Ui, locale: Locale, state: Option<&ViewState>) {
    let Some(ViewState::Observing {
        refresh,
        health,
        snapshot,
    }) = state
    else {
        ui.label(connection_label(locale, state));
        return;
    };
    if *health == RuntimeHealth::Ready && snapshot.firmware_issue().is_none() {
        refresh_status(ui, locale, *refresh);
        return;
    }
    ui.colored_label(ui.visuals().error_fg_color, connection_label(locale, state));
    if *health == RuntimeHealth::Ready {
        firmware_hint(ui, locale, snapshot.firmware_issue());
    }
}

fn firmware_hint(ui: &mut Ui, locale: Locale, issue: Option<domain::firmware::FirmwareIssue>) {
    if issue == Some(domain::firmware::FirmwareIssue::WmiUnavailable) {
        ui.label(locale.text(
            "Check the Windows Management Instrumentation service (Winmgmt).",
            "Проверьте службу «Инструментарий управления Windows» (Winmgmt).",
        ));
    }
}
fn refresh_status(ui: &mut Ui, locale: Locale, refresh: RefreshState) {
    match refresh {
        RefreshState::Finished(RefreshResult::Failed) => {
            ui.weak(locale.text("Refresh failed", "Не удалось обновить данные"));
        }
        RefreshState::Finished(RefreshResult::TimedOut) => {
            ui.weak(locale.text("Refresh timed out", "Истекло время ожидания обновления"));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{
        DeviceSnapshot, Observation, firmware::FirmwareIssue, preferences::LanguagePreference,
    };

    fn session(
        health: RuntimeHealth,
        performance: Observation<domain::PerformanceProfile>,
    ) -> ViewState {
        ViewState::Observing {
            snapshot: sample(performance),
            refresh: RefreshState::Finished(RefreshResult::Failed),
            health,
        }
    }

    fn sample(performance: Observation<domain::PerformanceProfile>) -> DeviceSnapshot {
        DeviceSnapshot {
            revision: 1,
            profile: None,
            telemetry: Observation::Unsupported,
            firmware_warning: None,
            charge_limit: Observation::Unsupported,
            performance,
            microphone_muted: Observation::Unsupported,
            internal_display_hz: Observation::Ready(60),
            display_modes: vec![60],
            monitors: Vec::new(),
            energy_saver: Observation::Unsupported,
            vendor_input: domain::shortcuts::InputState::Stopped,
        }
    }

    fn visible_text(shape: &egui::Shape, output: &mut String) {
        match shape {
            egui::Shape::Text(text) => output.push_str(text.galley.text()),
            egui::Shape::Vec(shapes) => {
                for child in shapes {
                    visible_text(child, output);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn wmi_outage_displays_one_actionable_warning_instead_of_refresh_failure() {
        let state = session(
            RuntimeHealth::Ready,
            Observation::FirmwareError(FirmwareIssue::WmiUnavailable),
        );
        let locale = Locale::default().with_preference(LanguagePreference::Russian);
        let output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
            egui::CentralPanel::default()
                .show(ui, |ui| render_device_status(ui, locale, Some(&state)));
        });
        let mut text = String::new();
        for entry in &output.shapes {
            visible_text(&entry.shape, &mut text);
        }
        output.drop_without_applying_deltas();
        assert!(text.contains("WMI") && text.contains("Winmgmt"));
        assert!(!text.contains("Не удалось обновить") && !text.contains("Подключено"));
    }

    #[test]
    fn service_status_wins_over_stale_firmware_errors() {
        let locale = Locale::default();
        let issue = Observation::FirmwareError(FirmwareIssue::WmiDenied);
        let down = session(RuntimeHealth::CoreUnavailable, issue);
        assert_eq!(
            connection_label(locale, Some(&down)),
            "PC Manager service unavailable. Charge limit not monitored."
        );
        let denied = session(RuntimeHealth::Ready, issue);
        assert_eq!(
            connection_label(locale, Some(&denied)),
            "WMI denied BIOS access"
        );
        let unsupported = session(RuntimeHealth::Ready, Observation::Unsupported);
        assert_eq!(connection_label(locale, Some(&unsupported)), "Connected");
    }

    #[test]
    fn offline_session_cannot_appear_connected() {
        let locale = Locale::default();
        for health in [RuntimeHealth::Ready, RuntimeHealth::SessionUnavailable] {
            assert_eq!(
                connection_label(locale, Some(&ViewState::Offline(health))),
                "Session unavailable"
            );
        }
        assert_eq!(
            connection_label(
                locale,
                Some(&ViewState::Offline(RuntimeHealth::VersionMismatch))
            ),
            "Incompatible components"
        );
    }
}
