use crate::shortcuts::Binding;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LanguagePreference {
    #[default]
    System,
    English,
    Russian,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OsdPreferences {
    pub enabled: bool,
    pub sound: bool,
    pub position: OsdPosition,
    pub monitor: OsdMonitor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreferenceSnapshot {
    pub revision: u64,
    pub language: LanguagePreference,
    pub theme: ThemePreference,
    pub osd: OsdPreferences,
    pub check_updates: bool,
    pub tray_autostart: bool,
    pub fn_s: Binding,
    pub mi_key: Binding,
    pub refresh_cycle: RefreshCycle,
    pub tray_sections: TraySections,
    pub battery_interval_ms: u16,
    pub classic_design: bool,
}

impl PreferenceSnapshot {
    #[must_use]
    pub fn contains(&self, change: PreferenceChange) -> bool {
        self.changes().contains(&change)
    }

    /// Display refresh choices survive a reset of the desktop controls.
    pub fn resettable_changes(&self) -> impl Iterator<Item = PreferenceChange> {
        self.changes().into_iter().filter(|change| {
            !matches!(
                change,
                PreferenceChange::Hotkey(HotkeyChange::RefreshCycle(_))
            )
        })
    }

    #[must_use]
    pub fn changes(&self) -> [PreferenceChange; 14] {
        use PreferenceChange as Change;
        [
            Change::Language(self.language),
            Change::Theme(self.theme),
            Change::Osd(OsdChange::Enabled(self.osd.enabled)),
            Change::Osd(OsdChange::Sound(self.osd.sound)),
            Change::Osd(OsdChange::Position(self.osd.position)),
            Change::Osd(OsdChange::Monitor(self.osd.monitor)),
            Change::CheckUpdates(self.check_updates),
            Change::TrayAutostart(self.tray_autostart),
            Change::Hotkey(HotkeyChange::FnS(self.fn_s)),
            Change::Hotkey(HotkeyChange::MiKey(self.mi_key)),
            Change::Hotkey(HotkeyChange::RefreshCycle(self.refresh_cycle)),
            Change::TraySections(self.tray_sections),
            Change::BatteryIntervalMs(self.battery_interval_ms),
            Change::ClassicDesign(self.classic_design),
        ]
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OsdMonitor(pub Option<u8>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraySections(u8);

impl TraySections {
    pub const IDS: [&str; 6] = [
        "performance",
        "refresh",
        "battery",
        "batteryPower",
        "microphone",
        "connection",
    ];

    pub fn from_ids(ids: &[impl AsRef<str>]) -> Option<Self> {
        let mut sections = Self(0);
        for id in ids {
            let index = Self::IDS.iter().position(|choice| *choice == id.as_ref())?;
            if sections.has(index) {
                return None;
            }
            sections = sections.with(index, true);
        }
        Some(sections)
    }

    pub fn ids(self) -> impl Iterator<Item = &'static str> {
        Self::IDS
            .into_iter()
            .enumerate()
            .filter_map(move |(index, id)| self.has(index).then_some(id))
    }

    #[must_use]
    pub fn has(self, index: usize) -> bool {
        self.0 & (1 << index) != 0
    }

    #[must_use]
    pub fn with(self, index: usize, active: bool) -> Self {
        let mask = 1 << index;
        if active {
            Self(self.0 | mask)
        } else {
            Self(self.0 & !mask)
        }
    }
}

impl Default for TraySections {
    fn default() -> Self {
        Self(0b11_1100)
    }
}

#[must_use]
pub fn battery_interval(value: u16) -> Option<u16> {
    match value {
        5 => Some(5000),
        100 | 1000 | 5000 => Some(value),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OsdPosition {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl OsdPosition {
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::CenterLeft,
        Self::Center,
        Self::CenterRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshCycle {
    values: [u16; 32],
    count: usize,
}

impl RefreshCycle {
    /// Selects the next advertised rate in the configured cycle, wrapping at the highest rate.
    #[must_use]
    pub fn next_rate(
        &self,
        current: u16,
        available: &[crate::controls::RefreshRate],
    ) -> Option<crate::controls::RefreshRate> {
        let configured = Self::preferred_rates(self.values());
        available
            .iter()
            .copied()
            .filter(|rate| configured.contains(&rate.get()))
            .min_by_key(|rate| (rate.get() <= current, rate.get()))
    }

    /// An empty selection uses the standard cycle. A custom cycle replaces it.
    #[must_use]
    pub fn preferred_rates(configured: &[u16]) -> &[u16] {
        if configured.is_empty() {
            &[60, 120, 165]
        } else {
            configured
        }
    }

    #[must_use]
    pub fn selected_rates(&self, available: &[u16]) -> Vec<u16> {
        if self.count > 0 {
            return self.values().to_vec();
        }
        let defaults = Self::preferred_rates(&[]);
        available
            .iter()
            .copied()
            .filter(|rate| defaults.contains(rate))
            .collect()
    }

    #[must_use]
    pub fn from_values(values: &[u16]) -> Option<Self> {
        let mut cycle = Self::default();
        if values.len() > cycle.values.len()
            || values.iter().any(|value| !(2..=1000).contains(value))
        {
            return None;
        }
        cycle.count = values.len();
        cycle.values[..cycle.count].copy_from_slice(values);
        cycle.values[..cycle.count].sort_unstable();
        if cycle.values[..cycle.count]
            .windows(2)
            .any(|pair| pair[0] == pair[1])
        {
            return None;
        }
        Some(cycle)
    }

    #[must_use]
    pub fn values(&self) -> &[u16] {
        &self.values[..self.count]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdChange {
    Enabled(bool),
    Sound(bool),
    Position(OsdPosition),
    Monitor(OsdMonitor),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyChange {
    FnS(Binding),
    MiKey(Binding),
    RefreshCycle(RefreshCycle),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreferenceChange {
    Language(LanguagePreference),
    Theme(ThemePreference),
    Osd(OsdChange),
    CheckUpdates(bool),
    TrayAutostart(bool),
    Hotkey(HotkeyChange),
    TraySections(TraySections),
    BatteryIntervalMs(u16),
    ClassicDesign(bool),
}
#[test]
fn refresh_cycle_uses_only_advertised_rates_and_wraps() {
    use crate::controls::RefreshRate;
    let rates = [144, 60, 90].map(|hz| RefreshRate::new(hz).unwrap());
    let cycle = RefreshCycle::from_values(&[60, 120, 144]).unwrap();
    assert_eq!(cycle.next_rate(60, &rates), RefreshRate::new(144));
    assert_eq!(cycle.next_rate(144, &rates), RefreshRate::new(60));
    assert_eq!(cycle.next_rate(60, &rates[2..]), None);
}
