use std::collections::{BTreeMap, BTreeSet};

use crate::{
    PerformanceProfile,
    controls::{Control, FirmwareCommand, Outcome, Percent, RefreshRate},
};

pub const ICONS: [&str; 25] = [
    "balanced",
    "quiet",
    "turbo",
    "display",
    "battery-limit",
    "manager",
    "microphone-active",
    "microphone-muted",
    "battery",
    "plug",
    "power",
    "moon",
    "sun",
    "fan",
    "volume",
    "headphones",
    "keyboard",
    "wifi",
    "bluetooth",
    "lock",
    "gamepad",
    "video",
    "code",
    "briefcase",
    "coffee",
];

pub const STARTER_POWER_ID: &str = "starter-power";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: String,
    pub title: String,
    pub visible: bool,
    pub buttons: Vec<Button>,
    pub default_title: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub actions: Vec<Action>,
    pub default_title: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub kind: u8,
    pub value: String,
}

impl Action {
    #[must_use]
    pub fn brightness(value: Percent) -> Self {
        Self::new(4, value.get())
    }
    fn performance(value: &str) -> Option<PerformanceProfile> {
        match value {
            "1" => Some(PerformanceProfile::Balanced),
            "2" => Some(PerformanceProfile::Quiet),
            "3" => Some(PerformanceProfile::Performance),
            _ => None,
        }
    }
    pub fn control(&self) -> Option<Control> {
        let value = self.value.as_str();
        match (self.kind, value) {
            (0, _) => Self::performance(value)
                .map(|profile| Control::Firmware(FirmwareCommand::Performance(profile))),
            (1, _) => RefreshRate::new(value.parse().ok()?).map(Control::DisplayRefresh),
            (2, _) if valid_scheme(value) => Some(Control::PowerScheme(value.into())),
            (3, "0") => Some(Control::EnergySaver(false)),
            (3, "1") => Some(Control::EnergySaver(true)),
            (4, _) => Percent::new(value.parse().ok()?).map(Control::Brightness),
            _ => None,
        }
    }

    fn new(kind: u8, value: impl ToString + Copy) -> Self {
        Self {
            kind,
            value: value.to_string(),
        }
    }
}

#[must_use]
pub fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[must_use]
pub fn valid_scheme(value: &str) -> bool {
    value.len() == 38 && value.starts_with('{') && value.ends_with('}')
}

#[must_use]
pub fn find_button<'a>(
    presets: &'a [Preset],
    preset_id: &str,
    button_id: &str,
) -> Option<&'a Button> {
    presets
        .iter()
        .find(|preset| preset.id == preset_id)?
        .buttons
        .iter()
        .find(|button| button.id == button_id)
}

#[must_use]
pub fn valid(presets: &[Preset]) -> bool {
    if presets.len() > 16 {
        return false;
    }
    let mut ids = BTreeSet::new();
    presets.iter().all(|preset| {
        identifier(&preset.id)
            && ids.insert(preset.id.as_str())
            && title(&preset.title, preset.default_title)
            && (2..=8).contains(&preset.buttons.len())
            && valid_buttons(&preset.buttons)
    })
}

fn valid_buttons(buttons: &[Button]) -> bool {
    let mut ids = BTreeSet::new();
    buttons.iter().all(|button| {
        identifier(&button.id)
            && ids.insert(button.id.as_str())
            && title(&button.title, button.default_title)
            && ICONS.contains(&button.icon.as_str())
            && button.actions.len() <= 8
            && button
                .actions
                .iter()
                .all(|action| action.control().is_some())
    })
}

fn title(text: &str, default: u8) -> bool {
    !text.is_empty() && text.len() <= 256 && default <= 4
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub performance: bool,
    pub refresh_rates: Vec<u16>,
    pub power_schemes: Vec<(String, String)>,
    pub energy_saver: bool,
    pub brightness: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObservedPresetControls {
    pub performance: Option<PerformanceProfile>,
    pub refresh_rate: Option<u16>,
    pub power_scheme: Option<String>,
    pub energy_saver: Option<bool>,
    pub brightness: Option<u8>,
}

impl ObservedPresetControls {
    #[must_use]
    pub fn matches(&self, control: &Control) -> bool {
        match control {
            Control::Firmware(FirmwareCommand::Performance(profile)) => {
                self.performance == Some(*profile)
            }
            Control::PowerScheme(scheme) => self
                .power_scheme
                .as_ref()
                .is_some_and(|active| active.eq_ignore_ascii_case(scheme)),
            Control::EnergySaver(enabled) => self.energy_saver == Some(*enabled),
            Control::Brightness(value) => self.brightness == Some(value.get()),
            Control::DisplayRefresh(rate) => self.refresh_rate == Some(rate.get()),
            _ => false,
        }
    }

    #[must_use]
    pub fn active_presets(
        &self,
        catalog: &Catalog,
        presets: &[Preset],
    ) -> BTreeMap<String, String> {
        presets
            .iter()
            .filter_map(|preset| {
                let button = preset.buttons.iter().find(|button| {
                    catalog
                        .plan(button)
                        .is_some_and(|actions| actions.iter().all(|action| self.matches(action)))
                })?;
                Some((preset.id.clone(), button.id.clone()))
            })
            .collect()
    }
}

impl Catalog {
    #[must_use]
    pub fn available_actions(&self) -> Vec<Action> {
        let mut actions = Vec::new();
        if self.performance {
            actions.extend([1, 2, 3].map(|profile| Action::new(0, profile)));
        }
        actions.extend(self.refresh_rates.iter().map(|rate| Action::new(1, rate)));
        actions.extend(self.power_schemes.iter().map(|(id, _)| Action::new(2, id)));
        if self.energy_saver {
            actions.extend([Action::new(3, 0), Action::new(3, 1)]);
        }
        if self.brightness {
            actions.push(Action::new(4, 50));
        }
        actions.retain(|action| action.control().is_some());
        actions
    }

    #[must_use]
    pub fn allows(&self, control: &Control) -> bool {
        match control {
            Control::Firmware(FirmwareCommand::Performance(_)) => self.performance,
            Control::DisplayRefresh(rate) => self.refresh_rates.contains(&rate.get()),
            Control::PowerScheme(value) => self
                .power_schemes
                .iter()
                .any(|(id, _)| id.eq_ignore_ascii_case(value)),
            Control::EnergySaver(_) => self.energy_saver,
            Control::Brightness(_) => self.brightness,
            _ => false,
        }
    }

    pub fn plan(&self, button: &Button) -> Option<Vec<Control>> {
        if button.actions.is_empty() {
            return None;
        }
        let plan: Vec<_> = button
            .actions
            .iter()
            .map(Action::control)
            .collect::<Option<_>>()?;
        plan.iter()
            .all(|command| self.allows(command))
            .then_some(plan)
    }

    /// # Errors
    /// Returns `Invalid` for an unknown button and `Unsupported` for an empty or unavailable plan.
    pub fn find_plan(
        &self,
        presets: &[Preset],
        preset_id: &str,
        button_id: &str,
    ) -> Result<Vec<Control>, Outcome> {
        let button = find_button(presets, preset_id, button_id).ok_or(Outcome::Invalid)?;
        self.plan(button).ok_or(Outcome::Unsupported)
    }

    fn maximum_scheme(&self) -> &str {
        const HIGH_PERFORMANCE: &str = "{8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c}";
        let canonical = self
            .power_schemes
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(HIGH_PERFORMANCE));
        let mut maximum = self.power_schemes.iter().filter(|(_, name)| {
            matches!(name.trim().to_lowercase().as_str(), "максимум" | "maximum")
        });
        let named = maximum.next().filter(|_| maximum.next().is_none());
        canonical
            .or(named)
            .map_or(HIGH_PERFORMANCE, |(id, _)| id.as_str())
    }

    fn supports_action(&self, action: &Action) -> bool {
        action
            .control()
            .is_some_and(|command| self.allows(&command))
    }
    fn starter_button(&self, spec: &StarterButton<'_>) -> Button {
        let actions = [
            Action::new(0, spec.profile),
            Action::new(2, spec.scheme),
            Action::new(3, u8::from(spec.saver)),
        ]
        .into_iter()
        .filter(|action| self.supports_action(action))
        .collect();
        Button {
            id: spec.id.into(),
            title: spec.title.into(),
            icon: spec.icon.into(),
            default_title: spec.default_title,
            actions,
        }
    }

    #[must_use]
    pub fn starter(&self) -> Preset {
        // Use the canonical schemes only if the OS actually enumerated them.
        const BALANCED: &str = "{381b4222-f694-41f0-9685-ff5bb260df2e}";
        let buttons =
            starter_buttons(BALANCED, self.maximum_scheme()).map(|spec| self.starter_button(&spec));
        Preset {
            id: STARTER_POWER_ID.into(),
            title: "Preset".into(),
            visible: true,
            default_title: 1,
            buttons: buttons.into(),
        }
    }
}

struct StarterButton<'a> {
    id: &'static str,
    title: &'static str,
    icon: &'static str,
    default_title: u8,
    profile: u8,
    scheme: &'a str,
    saver: bool,
}
fn starter_buttons<'a>(balanced: &'a str, maximum: &'a str) -> [StarterButton<'a>; 3] {
    [minimum(balanced), standard(balanced), fastest(maximum)]
}
fn minimum(scheme: &str) -> StarterButton<'_> {
    StarterButton {
        id: "economy",
        title: "Minimum",
        icon: "quiet",
        default_title: 2,
        profile: 2,
        scheme,
        saver: true,
    }
}
fn standard(scheme: &str) -> StarterButton<'_> {
    StarterButton {
        id: "balanced",
        title: "Main",
        icon: "balanced",
        default_title: 4,
        profile: 1,
        scheme,
        saver: false,
    }
}
fn fastest(scheme: &str) -> StarterButton<'_> {
    StarterButton {
        id: "maximum",
        title: "Maximum",
        icon: "turbo",
        default_title: 3,
        profile: 3,
        scheme,
        saver: false,
    }
}

mod migration;
pub use migration::STARTER_VERSION;
#[cfg(test)]
mod execution_tests;
