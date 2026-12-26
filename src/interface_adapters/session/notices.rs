//! Presentation model for device events. Rendering belongs to the platform host.
use domain::{
    DeviceSnapshot, Observation, PerformanceProfile,
    controls::{Control, FirmwareCommand},
    preferences::{LanguagePreference, OsdMonitor, OsdPosition, PreferenceSnapshot},
    presets::Button,
};
#[path = "../../../assets/preset_captions.rs"]
mod preset_captions;
#[path = "../../../assets/status_symbols.rs"]
mod status_symbols;
pub(crate) use status_symbols::StatusSymbol;
#[derive(Clone, Debug)]
pub struct Notice {
    pub items: Vec<NoticeItem>,
    pub position: OsdPosition,
    pub monitor: OsdMonitor,
    pub visible: bool,
    pub sound: bool,
}

#[derive(Clone, Debug)]
pub struct NoticeItem {
    pub text: String,
    pub symbol: StatusSymbol,
}

pub(crate) enum Feedback {
    Profile(PerformanceProfile),
    Refresh(u16),
    Microphone(bool),
    Preview,
    Preset(PresetNotice),
}

pub(crate) struct PresetNotice {
    primary: bool,
    title: String,
    default_title: u8,
    symbol: StatusSymbol,
    performance: Option<PerformanceProfile>,
    refresh: Option<u16>,
}

impl PresetNotice {
    pub fn new(primary: bool, button: &Button, plan: &[Control]) -> Self {
        let (performance, refresh) = observed_actions(plan);
        let symbol = match button.icon.as_str() {
            "quiet" => StatusSymbol::Quiet,
            "turbo" => StatusSymbol::Turbo,
            "display" => StatusSymbol::Display,
            _ => StatusSymbol::Balanced,
        };
        Self {
            primary,
            title: button.title.clone(),
            default_title: button.default_title,
            symbol,
            performance,
            refresh,
        }
    }

    fn caption(&self, russian: bool) -> &str {
        preset_captions::default_caption(self.primary, self.default_title).map_or(
            self.title.as_str(),
            |(en, ru)| if russian { ru } else { en },
        )
    }
}

fn observed_actions(plan: &[Control]) -> (Option<PerformanceProfile>, Option<u16>) {
    let mut performance = None;
    let mut refresh = None;
    for action in plan {
        match action {
            Control::Firmware(FirmwareCommand::Performance(profile)) => {
                performance = Some(*profile);
            }
            Control::DisplayRefresh(rate) => refresh = Some(rate.get()),
            _ => {}
        }
    }
    (performance, refresh)
}

#[derive(Default)]
pub(crate) struct Observed {
    performance: Option<PerformanceProfile>,
    refresh: Option<u16>,
    microphone: Option<bool>,
    preset_performance: Option<PerformanceProfile>,
    preset_refresh: Option<u16>,
}

impl Observed {
    pub(crate) fn applied_preset(&mut self, notice: &PresetNotice) {
        self.preset_performance = notice.performance.or(self.preset_performance);
        self.preset_refresh = notice.refresh.or(self.preset_refresh);
    }

    pub(crate) fn update(&mut self, snapshot: &DeviceSnapshot) -> Vec<Feedback> {
        let profile = changed(&mut self.performance, snapshot.performance)
            .filter(|value| self.preset_performance.take() != Some(*value))
            .map(Feedback::Profile);
        let refresh = changed(&mut self.refresh, snapshot.internal_display_hz)
            .filter(|value| self.preset_refresh.take() != Some(*value))
            .map(Feedback::Refresh);
        let microphone =
            changed(&mut self.microphone, snapshot.microphone_muted).map(Feedback::Microphone);
        [profile, refresh, microphone]
            .into_iter()
            .flatten()
            .collect()
    }
}

fn changed<T: Copy + PartialEq>(previous: &mut Option<T>, sample: Observation<T>) -> Option<T> {
    if let Observation::Ready(value) = sample {
        return previous
            .replace(value)
            .filter(|old| *old != value)
            .map(|_| value);
    }
    None
}

pub(crate) fn notice(
    preferences: &PreferenceSnapshot,
    feedback: &[Feedback],
    russian: bool,
) -> Option<Notice> {
    let visible = preferences.osd.enabled
        || feedback
            .iter()
            .any(|item| matches!(item, Feedback::Preview));
    if feedback.is_empty() || !(visible || preferences.osd.sound) {
        return None;
    }
    Some(Notice {
        items: feedback.iter().map(|item| item.item(russian)).collect(),
        position: preferences.osd.position,
        monitor: preferences.osd.monitor,
        visible,
        sound: preferences.osd.sound,
    })
}

impl Feedback {
    fn item(&self, russian: bool) -> NoticeItem {
        NoticeItem {
            text: self.label(russian),
            symbol: self.symbol(),
        }
    }
    fn symbol(&self) -> StatusSymbol {
        match self {
            Self::Profile(PerformanceProfile::Quiet) => StatusSymbol::Quiet,
            Self::Profile(PerformanceProfile::Balanced) => StatusSymbol::Balanced,
            Self::Profile(PerformanceProfile::Performance | PerformanceProfile::FullSpeed) => {
                StatusSymbol::Turbo
            }
            Self::Microphone(true) => StatusSymbol::MicrophoneMuted,
            Self::Microphone(false) => StatusSymbol::Microphone,
            Self::Refresh(_) | Self::Preview => StatusSymbol::Display,
            Self::Preset(notice) => notice.symbol,
        }
    }

    fn label(&self, russian: bool) -> String {
        let labels = match self {
            Self::Profile(profile) => profile_label(*profile),
            Self::Microphone(true) => ("Microphone muted", "Микрофон отключён"),
            Self::Microphone(false) => ("Microphone on", "Микрофон включён"),
            Self::Preview => ("On-screen notification", "Экранное уведомление"),
            Self::Refresh(rate) => return format!("{rate} {}", if russian { "Гц" } else { "Hz" }),
            Self::Preset(notice) => return notice.caption(russian).into(),
        };
        if russian {
            labels.1.into()
        } else {
            labels.0.into()
        }
    }
}
fn profile_label(profile: PerformanceProfile) -> (&'static str, &'static str) {
    match profile {
        PerformanceProfile::Balanced => ("Balanced", "Сбалансированный"),
        PerformanceProfile::Quiet => ("Quiet", "Тихий"),
        PerformanceProfile::Performance => ("Performance", "Производительный"),
        PerformanceProfile::FullSpeed => ("Full speed", "Полная скорость"),
    }
}

pub(crate) fn use_russian(language: LanguagePreference, system: Option<&str>) -> bool {
    match language {
        LanguagePreference::Russian => true,
        LanguagePreference::English => false,
        LanguagePreference::System => system.is_some_and(|locale| {
            locale
                .split(['-', '_'])
                .next()
                .is_some_and(|tag| tag.eq_ignore_ascii_case("ru"))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_feedback_localizes_factory_captions_and_preserves_user_names() {
        let preset = domain::presets::Catalog::default().starter();
        let mut saved = preset.buttons[1].clone();
        saved.title = "Balanced".into();
        let feedback = Feedback::Preset(PresetNotice::new(true, &saved, &[]));
        assert_eq!(feedback.label(true), "Основной");
        assert_eq!(feedback.label(false), "Main");

        saved.title = "Работа".into();
        saved.default_title = 0;
        let feedback = Feedback::Preset(PresetNotice::new(true, &saved, &[]));
        assert_eq!(feedback.label(true), "Работа");
        assert_eq!(feedback.label(false), "Работа");
    }

    #[test]
    fn only_a_confirmed_transition_from_a_known_value_triggers_feedback() {
        let mut previous = None;
        assert_eq!(
            changed(
                &mut previous,
                Observation::Ready(PerformanceProfile::Balanced)
            ),
            None
        );
        assert_eq!(changed(&mut previous, Observation::Unavailable), None);
        assert_eq!(
            changed(&mut previous, Observation::Ready(PerformanceProfile::Quiet)),
            Some(PerformanceProfile::Quiet)
        );
        assert_eq!(
            changed(&mut previous, Observation::Ready(PerformanceProfile::Quiet)),
            None
        );
    }
}
