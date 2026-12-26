use super::{
    Locale,
    fields::row_icon,
    icon,
    reorder::{CollectionAction, RowOrder},
};
use crate::icons::performance_icon;
use domain::{
    PerformanceProfile,
    controls::{Control, FirmwareCommand, Percent},
    presets::{Action, Catalog},
};
use eframe::egui::{self, Ui};

pub(super) fn edit_action(
    ui: &mut Ui,
    locale: Locale,
    action: &mut Action,
    choices: &[(Action, String)],
    order: RowOrder,
) -> Option<CollectionAction> {
    order.row(ui, locale, |ui| {
        row_icon(ui, action_icon(action));
        if let Some(Control::Brightness(percent)) = action.control() {
            let mut value = percent.get();
            let ((), changed) = egui::Sides::new().shrink_left().show(
                ui,
                |ui| action_selector(ui, locale, action, choices),
                |ui| brightness(ui, locale, &mut value),
            );
            if changed {
                update_brightness(action, value);
            }
        } else {
            action_selector(ui, locale, action, choices);
        }
    })
}
fn brightness(ui: &mut Ui, locale: Locale, value: &mut u8) -> bool {
    ui.add_sized(
        [62.0, ui.spacing().interact_size.y],
        egui::DragValue::new(value).range(0..=100).suffix("%"),
    )
    .on_hover_text(locale.text("Brightness", "Яркость"))
    .changed()
}
fn action_selector(ui: &mut Ui, locale: Locale, action: &mut Action, choices: &[(Action, String)]) {
    let label = selection_label(choices, action, locale);
    egui::ComboBox::from_id_salt("preset-action")
        .width(ui.available_width())
        .truncate()
        .selected_text(&label)
        .show_ui(ui, |ui| {
            for (choice, label) in choices {
                let current = matches_choice(choice, action);
                let caption = (icon(action_icon(choice)), label.as_str());
                let option = egui::Button::selectable(current, caption).wrap();
                if ui.add(option).clicked() && !current {
                    *action = choice.clone();
                }
            }
        })
        .response
        .on_hover_text(label);
}

fn selection_label(choices: &[(Action, String)], action: &Action, locale: Locale) -> String {
    choices
        .iter()
        .find(|(value, _)| matches_choice(value, action))
        .map_or_else(
            || {
                format!(
                    "{} · {}",
                    locale.text("Unavailable", "Недоступно"),
                    action.value
                )
            },
            |(_, label)| label.clone(),
        )
}
fn action_icon(action: &Action) -> &'static str {
    match action.control() {
        Some(Control::Firmware(FirmwareCommand::Performance(profile))) => performance_icon(profile),
        Some(Control::DisplayRefresh(_)) => "display",
        Some(Control::PowerScheme(_)) => "power",
        Some(Control::EnergySaver(_)) => "battery",
        Some(Control::Brightness(_)) => "sun",
        _ => "balanced",
    }
}

fn matches_choice(choice: &Action, action: &Action) -> bool {
    choice == action
        || matches!(
            (choice.control(), action.control()),
            (Some(Control::Brightness(_)), Some(Control::Brightness(_)))
        )
}
pub(super) fn choices(catalog: &Catalog, locale: Locale) -> Vec<(Action, String)> {
    catalog
        .available_actions()
        .into_iter()
        .filter_map(|action| {
            let label = action_label(action.control()?, catalog, locale)?;
            Some((action, label))
        })
        .collect()
}
fn action_label(control: Control, catalog: &Catalog, locale: Locale) -> Option<String> {
    match control {
        Control::Firmware(FirmwareCommand::Performance(profile)) => {
            Some(profile_name(profile, locale).into())
        }
        Control::DisplayRefresh(rate) => {
            Some(format!("{} {}", rate.get(), locale.text("Hz", "Гц")))
        }
        Control::PowerScheme(id) => catalog
            .power_schemes
            .iter()
            .find(|(scheme, _)| *scheme == id)
            .map(|(_, name)| name.clone()),
        Control::EnergySaver(on) => Some(saver_name(on, locale).into()),
        Control::Brightness(_) => Some(locale.text("Brightness", "Яркость").into()),
        _ => None,
    }
}
fn saver_name(on: bool, locale: Locale) -> &'static str {
    if on {
        locale.text("Energy saver on", "Энергосбережение вкл.")
    } else {
        locale.text("Energy saver off", "Энергосбережение выкл.")
    }
}
fn profile_name(profile: PerformanceProfile, locale: Locale) -> &'static str {
    match profile {
        PerformanceProfile::Balanced => locale.text("Balanced", "Сбалансированный"),
        PerformanceProfile::Quiet => locale.text("Quiet", "Тихий"),
        PerformanceProfile::Performance => locale.text("Performance", "Производительный"),
        PerformanceProfile::FullSpeed => locale.text("Full speed", "Полная скорость"),
    }
}

#[cfg(test)]
#[test]
fn edited_brightness_keeps_the_brightness_choice_selected() {
    let default = Action {
        kind: 4,
        value: "50".into(),
    };
    let mut edited = default.clone();
    edited.value = "68".into();
    assert!(matches_choice(&default, &edited));
    edited.value = "101".into();
    assert!(!matches_choice(&default, &edited));
}
fn update_brightness(action: &mut Action, value: u8) {
    if matches!(action.control(), Some(Control::Brightness(_)))
        && let Some(percent) = Percent::new(value)
    {
        *action = Action::brightness(percent);
    }
}
