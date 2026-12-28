//! Merge independent observations without erasing unobserved device state.
use crate::{BatteryTelemetry, DeviceSnapshot, Observation, firmware::FirmwareObservations};

pub struct LocalReadings {
    pub battery: Observation<BatteryTelemetry>,
    pub desktop: Option<DesktopReadings>,
}

pub struct DesktopReadings {
    pub refresh: Observation<u16>,
    pub modes: Vec<u16>,
    pub microphone: Observation<bool>,
    pub monitors: Vec<u8>,
    pub saver: Observation<bool>,
}

impl DesktopReadings {
    fn differs(&self, state: &DeviceSnapshot) -> bool {
        state.internal_display_hz != self.refresh
            || state.display_modes != self.modes
            || state.microphone_muted != self.microphone
            || state.monitors != self.monitors
            || state.energy_saver != self.saver
    }

    fn apply(self, state: &mut DeviceSnapshot) {
        state.internal_display_hz = self.refresh;
        state.display_modes = self.modes;
        state.microphone_muted = self.microphone;
        state.monitors = self.monitors;
        state.energy_saver = self.saver;
    }
}

impl LocalReadings {
    #[must_use]
    pub fn successful(&self) -> bool {
        !read_failed(&self.battery)
            && self.desktop.as_ref().is_none_or(|desktop| {
                !read_failed(&desktop.refresh) && !read_failed(&desktop.microphone)
            })
    }

    pub fn publish(self, state: &mut DeviceSnapshot) -> bool {
        if state.telemetry == self.battery
            && !self.desktop.as_ref().is_some_and(|d| d.differs(state))
        {
            return false;
        }
        state.telemetry = self.battery;
        if let Some(desktop) = self.desktop {
            desktop.apply(state);
        }
        state.revision += 1;
        true
    }
}

pub enum FirmwareRead {
    Observed(FirmwareObservations),
    Busy,
    Error(crate::firmware::FirmwareIssue),
    Unavailable,
}

impl FirmwareRead {
    #[must_use]
    pub fn successful(&self) -> bool {
        matches!(self, Self::Observed(value) if value.firmware_warning.is_none() && !read_failed(&value.charge_limit) && !read_failed(&value.performance))
    }

    pub fn publish(self, state: &mut DeviceSnapshot) -> bool {
        let (warning, charge, performance) = match self {
            Self::Busy => return false,
            Self::Observed(value) => (
                value.firmware_warning,
                value.charge_limit,
                value.performance,
            ),
            Self::Error(reason) => (
                None,
                Observation::FirmwareError(reason),
                Observation::FirmwareError(reason),
            ),
            Self::Unavailable => (None, Observation::Unavailable, Observation::Unavailable),
        };
        state.update_firmware(warning, charge, performance)
    }
}

impl DeviceSnapshot {
    fn update_firmware(
        &mut self,
        warning: Option<crate::firmware::FirmwareIssue>,
        charge: Observation<crate::ChargeLimit>,
        performance: Observation<crate::PerformanceProfile>,
    ) -> bool {
        if self.firmware_warning == warning
            && self.charge_limit == charge
            && self.performance == performance
        {
            return false;
        }
        self.firmware_warning = warning;
        self.charge_limit = charge;
        self.performance = performance;
        self.revision += 1;
        true
    }
}

fn read_failed<T>(sample: &Observation<T>) -> bool {
    matches!(
        sample,
        Observation::Denied | Observation::Failed | Observation::FirmwareError(_)
    )
}
