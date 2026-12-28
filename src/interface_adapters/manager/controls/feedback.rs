use super::{Controls, Locale, Outcome, Ui, egui};

impl Controls {
    pub(crate) fn paint_feedback(&self, ui: &Ui, slot: egui::Response, locale: Locale) {
        let (role, label) = if self.pending {
            let area = egui::Rect::from_center_size(slot.rect.center(), egui::Vec2::splat(13.0));
            egui::Spinner::new().paint_at(ui, area);
            (
                egui::Role::ProgressIndicator,
                locale.text("Applying change", "Применяется изменение"),
            )
        } else {
            return;
        };
        slot.widget_info(|| egui::WidgetInfo::labeled(role, true, label));
        slot.on_hover_text(label);
    }

    pub(crate) fn show_error(&self, ui: &mut Ui, locale: Locale) {
        let Some((_, since)) = self.outcome else {
            return;
        };
        let duration = std::time::Duration::from_secs(8);
        if let Some(remaining) = duration.checked_sub(since.elapsed())
            && let Some(message) = self.error_text(locale)
        {
            ui.colored_label(ui.visuals().error_fg_color, message);
            ui.ctx().request_repaint_after(remaining);
        }
    }

    fn error_text(&self, locale: Locale) -> Option<&'static str> {
        Some(match self.outcome?.0 {
            Outcome::Denied if self.charge_request => locale.text(
                "Charge limit unchanged. The service denied a BIOS write.",
                "Порог заряда не изменён. Служба отклонила запись в BIOS.",
            ),
            Outcome::Accepted | Outcome::Confirmed => return None,
            Outcome::Denied => locale.text("Access denied", "Доступ запрещён"),
            Outcome::Incompatible => {
                locale.text("Incompatible components", "Несовместимые компоненты")
            }
            Outcome::Unknown | Outcome::Unconfirmed => {
                locale.text("Change not confirmed", "Изменение не подтверждено")
            }
            _ => locale.text(
                "Could not change the setting",
                "Не удалось изменить настройку",
            ),
        })
    }
}
