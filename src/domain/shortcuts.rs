use std::time::Duration;

use crate::{PerformanceProfile, device_profile::DeviceProfile};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chord {
    pub letter: Option<u8>,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

#[must_use]
pub fn microphone_chord(value: &str) -> Option<Chord> {
    let mut chord = Chord::default();
    for key in value.split('+').map(str::to_ascii_uppercase) {
        chord.add_key(&key)?;
    }
    (chord.letter.is_some() && (chord.alt || chord.control)).then_some(chord)
}

impl Chord {
    fn add_key(&mut self, key: &str) -> Option<()> {
        match key {
            "CTRL" if !self.control => self.control = true,
            "ALT" if !self.alt => self.alt = true,
            "SHIFT" if !self.shift => self.shift = true,
            _ if self.letter.is_none() => {
                let [letter @ b'A'..=b'Z'] = key.as_bytes() else {
                    return None;
                };
                self.letter = Some(*letter);
            }
            _ => return None,
        }
        Some(())
    }

    fn modifiers(self) -> Modifiers {
        Modifiers {
            control: self.control,
            alt: self.alt,
            shift: self.shift,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeldKeys {
    pub letters: u32,
    pub modifiers: Modifiers,
    pub super_key: bool,
    pub other: bool,
}

#[must_use]
pub fn letter_bit(letter: u8) -> Option<u32> {
    letter.is_ascii_uppercase().then(|| 1 << (letter - b'A'))
}

pub fn exact_chord(chord: Chord, held: Option<HeldKeys>, reported: bool) -> bool {
    let Some(held) = held else { return false };
    let required = chord.letter.and_then(letter_bit).unwrap_or_default();
    !held.other
        && !held.super_key
        && chord.modifiers() == held.modifiers
        && held.letters & !required == 0
        && (reported || (required != 0 && held.letters == required))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Binding {
    #[default]
    Default,
    OpenManager,
    Disabled,
    OpenTray,
}

impl Binding {
    #[must_use]
    pub fn from_code(value: u64) -> Option<Self> {
        match value {
            0 => Some(Self::Default),
            1 => Some(Self::OpenManager),
            2 => Some(Self::Disabled),
            3 => Some(Self::OpenTray),
            _ => None,
        }
    }

    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Default => 0,
            Self::OpenManager => 1,
            Self::Disabled => 2,
            Self::OpenTray => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorEvent {
    MiButton,
    RefreshKey,
    FirmwarePerformance(PerformanceProfile),
    FirmwareMicrophoneMuted(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum InputState {
    Starting = 0,
    Ready = 1,
    Unsupported = 2,
    NotImplemented = 3,
    Denied = 4,
    Unavailable = 5,
    Overflow = 6,
    Failed = 7,
    #[default]
    Stopped = 8,
}

impl InputState {
    #[must_use]
    pub fn from_code(value: u8) -> Self {
        [
            Self::Starting,
            Self::Ready,
            Self::Unsupported,
            Self::NotImplemented,
            Self::Denied,
            Self::Unavailable,
            Self::Overflow,
            Self::Failed,
            Self::Stopped,
        ]
        .get(usize::from(value))
        .copied()
        .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VendorReport {
    Performance(PerformanceProfile),
    MicrophoneMuted(bool),
    Refresh,
    MiStart,
    MiEnd,
    MiRelease,
}

#[derive(Default)]
pub struct VendorSequence {
    leading: Option<Duration>,
    previous: Option<Duration>,
}

impl VendorSequence {
    #[must_use]
    pub fn supports(profile: &DeviceProfile) -> bool {
        profile.manufacturer == "XIAOMI"
            && profile.board_model == "TM2309"
            && profile.bios_version == "RMAMT6B0P0A0A"
    }

    pub fn consume(
        &mut self,
        report: Option<VendorReport>,
        at: Duration,
        held: Option<HeldKeys>,
    ) -> Option<VendorEvent> {
        if self.previous.is_some_and(|previous| at < previous) {
            *self = Self::default();
            return None;
        }
        self.previous = Some(at);
        match report? {
            VendorReport::Performance(profile) => Some(VendorEvent::FirmwarePerformance(profile)),
            VendorReport::MicrophoneMuted(muted) => {
                Some(VendorEvent::FirmwareMicrophoneMuted(muted))
            }
            VendorReport::Refresh => refresh(held),
            event => self.mi_pair(event, at, held),
        }
    }
    fn mi_pair(
        &mut self,
        event: VendorReport,
        at: Duration,
        held: Option<HeldKeys>,
    ) -> Option<VendorEvent> {
        const PAIR_WINDOW: Duration = Duration::from_secs(1);
        if !exact_chord(Chord::default(), held, true) {
            self.leading = None;
            return None;
        }
        let in_window = self
            .leading
            .and_then(|start| at.checked_sub(start))
            .is_some_and(|age| age <= PAIR_WINDOW);
        match event {
            VendorReport::MiStart if !in_window => self.leading = Some(at),
            VendorReport::MiEnd => {
                self.leading = None;
                return in_window.then_some(VendorEvent::MiButton);
            }
            _ => {}
        }
        None
    }
}
fn refresh(held: Option<HeldKeys>) -> Option<VendorEvent> {
    let chord = Chord {
        letter: Some(b'S'),
        ..Chord::default()
    };
    exact_chord(chord, held, true).then_some(VendorEvent::RefreshKey)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn microphone_requires_one_letter_and_an_explicit_modifier() {
        let chord = microphone_chord("Ctrl+Shift+m").unwrap();
        assert_eq!(chord.letter, Some(b'M'));
        assert!(chord.shift && chord.control);
        for invalid in ["M", "Shift+M", "CTRL+CTRL+M", "ALT+M+K", "Alt+Ä", "CTRL+1"] {
            assert!(microphone_chord(invalid).is_none());
        }
    }
    #[test]
    fn extra_keys_cancel_a_pending_mi_pair() {
        let mut sequence = VendorSequence::default();
        let held = Some(HeldKeys::default());
        let extra = Some(HeldKeys {
            other: true,
            ..HeldKeys::default()
        });
        let mut send = |report, keys| sequence.consume(Some(report), Duration::ZERO, keys);
        assert_eq!(send(VendorReport::MiStart, held), None);
        assert_eq!(send(VendorReport::MiRelease, extra), None);
        assert_eq!(send(VendorReport::MiEnd, held), None);
    }
}

/// Actions performed by the session after firmware reports a shortcut or state change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VendorAction {
    Launch(Binding),
    CycleRefresh,
    RefreshMicrophone,
    RefreshPerformance,
    Ignore,
}

impl VendorEvent {
    #[must_use]
    pub fn action(self, mi: Binding, refresh: Binding) -> VendorAction {
        use VendorAction as Action;
        match self {
            Self::MiButton => launch(mi, Action::Launch(Binding::OpenManager)),
            Self::RefreshKey => launch(refresh, Action::CycleRefresh),
            Self::FirmwarePerformance(_) => Action::RefreshPerformance,
            Self::FirmwareMicrophoneMuted(_) => Action::RefreshMicrophone,
        }
    }
}

fn launch(binding: Binding, default: VendorAction) -> VendorAction {
    match binding {
        Binding::Default => default,
        Binding::Disabled => VendorAction::Ignore,
        Binding::OpenManager | Binding::OpenTray => VendorAction::Launch(binding),
    }
}
#[test]
fn firmware_feedback_is_independent_of_shortcut_bindings() {
    let disabled = Binding::Disabled;
    let profile = VendorEvent::FirmwarePerformance(PerformanceProfile::Quiet);
    assert_eq!(
        profile.action(disabled, disabled),
        VendorAction::RefreshPerformance
    );
    let mi = VendorEvent::MiButton;
    assert_eq!(mi.action(disabled, disabled), VendorAction::Ignore);
    assert_eq!(
        mi.action(Binding::Default, disabled),
        VendorAction::Launch(Binding::OpenManager)
    );
}
