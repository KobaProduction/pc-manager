use crate::{
    icons::{icon, performance_icon},
    presentation::{Locale, profile_text},
};
use domain::{
    PerformanceProfile,
    controls::{Control, FirmwareCommand},
};
use eframe::egui::{self, Ui};

const PROFILES: [PerformanceProfile; 3] = [
    PerformanceProfile::Quiet,
    PerformanceProfile::Balanced,
    PerformanceProfile::Performance,
];
struct Selector {
    labels: [&'static str; 3],
    widths: [f32; 3],
    gap: f32,
    spare: f32,
}

impl Selector {
    fn measure(ui: &Ui, locale: Locale, dashboard: bool) -> Self {
        let labels = PROFILES.map(|choice| profile_text(locale, choice));
        let widths = button_widths(ui, labels, dashboard);
        let gap = if dashboard {
            5.0
        } else {
            ui.spacing().item_spacing.x
        };
        let spare = ui.available_width() - widths.iter().sum::<f32>() - 2.0 * gap;
        Self {
            labels,
            widths,
            gap,
            spare,
        }
    }
    fn dashboard(
        &self,
        ui: &mut Ui,
        locale: Locale,
        mut value: PerformanceProfile,
    ) -> PerformanceProfile {
        ui.strong(locale.text("Performance mode", "Производительность"));
        let extra = (self.spare - 1.0) / 3.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = self.gap;
            ui.spacing_mut().button_padding.x = 4.0;
            ui.spacing_mut().icon_spacing = 4.0;
            for ((choice, label), width) in PROFILES.into_iter().zip(self.labels).zip(self.widths) {
                if profile_button(ui, choice, label, width + extra, value) {
                    value = choice;
                }
            }
        });
        value
    }

    fn desktop(
        &self,
        ui: &mut Ui,
        locale: Locale,
        current: PerformanceProfile,
    ) -> PerformanceProfile {
        let mut value = current;
        let mut options = |ui: &mut Ui| {
            for (choice, label) in PROFILES.into_iter().zip(self.labels) {
                ui.selectable_value(&mut value, choice, label);
            }
        };
        if self.spare >= 0.0 {
            options(ui);
        } else {
            let minimum = self.widths.into_iter().fold(0.0_f32, f32::max) + 22.0;
            egui::ComboBox::from_id_salt("performance-mode-control")
                .width(minimum.min(ui.available_width()))
                .truncate()
                .selected_text(profile_text(locale, current))
                .show_ui(ui, options);
        }
        value
    }
}
fn profile_button(
    ui: &mut Ui,
    choice: PerformanceProfile,
    label: &str,
    width: f32,
    value: PerformanceProfile,
) -> bool {
    let button = egui::Button::selectable(value == choice, (icon(performance_icon(choice)), label))
        .frame_when_inactive(true)
        .truncate();
    ui.add_sized([width.max(0.0), ui.spacing().interact_size.y], button)
        .on_hover_text(label)
        .clicked()
}

fn button_widths(ui: &Ui, labels: [&str; 3], dashboard: bool) -> [f32; 3] {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let color = ui.visuals().text_color();
    let padding = if dashboard {
        2.0 * 4.0 + 16.0 + 4.0 + 2.0
    } else {
        ui.spacing().button_padding.x * 2.0 + 2.0
    };
    ui.fonts_mut(|fonts| {
        labels.map(|label| {
            fonts
                .layout_no_wrap(label.into(), font.clone(), color)
                .size()
                .x
                + padding
        })
    })
}

pub(super) fn performance(
    ui: &mut Ui,
    locale: Locale,
    current: PerformanceProfile,
    dashboard: bool,
) -> Option<Control> {
    let selector = Selector::measure(ui, locale, dashboard);
    let value = if dashboard {
        selector.dashboard(ui, locale, current)
    } else {
        selector.desktop(ui, locale, current)
    };
    (value != current).then_some(Control::Firmware(FirmwareCommand::Performance(value)))
}
