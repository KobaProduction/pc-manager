//! Observed session capabilities shared by local presets and remote clients.
use domain::{
    DeviceSnapshot, Observation,
    controls::Playback,
    preset_context::PresetContext,
    presets::{Catalog, ObservedPresetControls},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Media {
    pub playback: Option<PlaybackStatus>,
    pub commands: Vec<Playback>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SystemMetrics {
    pub cpu_percent: Option<f64>,
    pub memory: Option<Memory>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Memory {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

impl Memory {
    #[must_use]
    pub fn from_available(total_bytes: u64, available_bytes: u64) -> Option<Self> {
        if total_bytes == 0 {
            return None;
        }
        Some(Self {
            total_bytes,
            used_bytes: total_bytes.checked_sub(available_bytes)?,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Projection {
    pub revision: u64,
    pub brightness: Option<u8>,
    pub output: Option<(u8, bool)>,
    pub scheme: Option<String>,
    pub schemes: Vec<(String, String)>,
    pub saver_control: bool,
    pub media: Media,
    pub lock: bool,
    pub shutdown: bool,
    pub system: SystemMetrics,
}

impl Projection {
    #[must_use]
    pub fn context(&self, devices: &DeviceSnapshot) -> PresetContext {
        PresetContext {
            catalog: Catalog {
                performance: matches!(devices.performance, Observation::Ready(_)),
                refresh_rates: devices.display_modes.clone(),
                power_schemes: self.schemes.clone(),
                energy_saver: self.saver_control,
                brightness: self.brightness.is_some(),
            },
            observed: self.observed_controls(devices),
        }
    }

    #[must_use]
    pub fn observed_controls(&self, devices: &DeviceSnapshot) -> ObservedPresetControls {
        ObservedPresetControls {
            performance: ready(devices.performance),
            refresh_rate: ready(devices.internal_display_hz),
            power_scheme: self.scheme.clone(),
            energy_saver: ready(devices.energy_saver),
            brightness: self.brightness,
        }
    }
}

fn ready<T>(observation: Observation<T>) -> Option<T> {
    match observation {
        Observation::Ready(value) => Some(value),
        _ => None,
    }
}

#[test]
fn memory_requires_consistent_counters() {
    assert_eq!(Memory::from_available(0, 0), None);
    assert_eq!(Memory::from_available(100, 101), None);
    assert_eq!(Memory::from_available(100, 25).unwrap().used_bytes, 75);
}
