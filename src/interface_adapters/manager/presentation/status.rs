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
        Some(ViewState::Observing { health, .. }) => health_label(locale, *health),
        Some(ViewState::Offline(health)) if *health != RuntimeHealth::Ready => {
            health_label(locale, *health)
        }
        Some(ViewState::Failed(_)) => {
            locale.text("Connection lost or invalid", "Ошибка подключения к сеансу")
        }
        _ => locale.text("Session unavailable", "Сеанс недоступен"),
    }
}

fn health_label(locale: Locale, health: RuntimeHealth) -> &'static str {
    match health {
        RuntimeHealth::Ready => locale.text("Connected", "Подключено"),
        RuntimeHealth::CoreUnavailable => {
            locale.text("Machine service unavailable", "Системная служба недоступна")
        }
        RuntimeHealth::VersionMismatch => {
            locale.text("Incompatible components", "Несовместимые компоненты")
        }
        RuntimeHealth::SessionUnavailable => locale.text("Session unavailable", "Сеанс недоступен"),
    }
}

pub(super) fn render_device_status(ui: &mut Ui, locale: Locale, state: Option<&ViewState>) {
    let Some(ViewState::Observing {
        refresh, health, ..
    }) = state
    else {
        ui.label(connection_label(locale, state));
        return;
    };
    if *health != RuntimeHealth::Ready {
        ui.weak(connection_label(locale, state));
    }
    refresh_status(ui, locale, *refresh);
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
