use crate::wire::{
    charge_limit, firmware_observation, firmware_status, invalid, observed, performance,
    performance_code,
};
use domain::{Observation, firmware::FirmwareObservations};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Serialize, Deserialize)]
#[serde(tag = "status", content = "firmware", rename_all = "camelCase")]
pub(super) enum FirmwareResult {
    Ready(WireFirmware),
    Busy,
    TimedOut,
    Failed,
    Incompatible,
}

impl FirmwareResult {
    pub(super) fn sample(self, denied: bool) -> io::Result<FirmwareObservations> {
        let mut sample = self.observations()?;
        if denied
            && (matches!(sample.charge_limit, Observation::Ready(_))
                || matches!(sample.performance, Observation::Ready(_)))
        {
            sample.firmware_warning = Some(domain::firmware::FirmwareIssue::WriteDenied);
        }
        Ok(sample)
    }

    pub(super) fn observations(self) -> io::Result<FirmwareObservations> {
        match self {
            Self::Ready(firmware) => Ok(firmware.into()),
            Self::Busy => Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "firmware read already in progress",
            )),
            Self::TimedOut => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "firmware read did not return before the deadline",
            )),
            Self::Failed => Err(io::Error::other("firmware diagnostics failed")),
            Self::Incompatible => Err(invalid("incompatible firmware request")),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WireFirmware {
    firmware_warning: Option<u8>,
    charge_limit: WireReading<u16>,
    performance: WireReading<u8>,
    microphone_desired_muted: WireReading<bool>,
}

#[derive(Serialize, Deserialize)]
struct WireReading<T> {
    status: u8,
    value: Option<T>,
}

impl<T> WireReading<T> {
    fn from_observation<U: Copy>(state: Observation<U>, project: impl FnOnce(U) -> T) -> Self {
        Self {
            status: firmware_status(&state),
            value: observed(&state).map(project),
        }
    }
}

impl From<FirmwareObservations> for WireFirmware {
    fn from(sample: FirmwareObservations) -> Self {
        Self {
            firmware_warning: sample
                .firmware_warning
                .map(crate::wire::firmware_errors::encode),
            charge_limit: WireReading::from_observation(sample.charge_limit, |limit| {
                u16::from(limit.percent())
            }),
            performance: WireReading::from_observation(sample.performance, performance_code),
            microphone_desired_muted: WireReading::from_observation(
                sample.microphone_desired_muted,
                |value| value,
            ),
        }
    }
}

impl From<WireFirmware> for FirmwareObservations {
    fn from(wire: WireFirmware) -> Self {
        Self {
            firmware_warning: wire
                .firmware_warning
                .and_then(crate::wire::firmware_errors::issue),
            charge_limit: firmware_observation(
                wire.charge_limit.status,
                charge_limit(wire.charge_limit.value),
            ),
            performance: firmware_observation(
                wire.performance.status,
                performance(wire.performance.value),
            ),
            microphone_desired_muted: firmware_observation(
                wire.microphone_desired_muted.status,
                wire.microphone_desired_muted.value,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{PerformanceProfile, firmware::FirmwareIssue};

    #[test]
    fn firmware_preflight_reports_read_only_access_without_hiding_charge_limit() {
        let sample = FirmwareObservations {
            firmware_warning: None,
            charge_limit: Observation::Ready(domain::ChargeLimit::Full),
            performance: Observation::Ready(PerformanceProfile::Balanced),
            microphone_desired_muted: Observation::Unsupported,
        };
        let observed = FirmwareResult::Ready(sample.into()).sample(true).unwrap();
        assert_eq!(observed.firmware_warning, Some(FirmwareIssue::WriteDenied));
        assert_eq!(observed.charge_limit, sample.charge_limit);
        assert_eq!(
            FirmwareResult::Ready(sample.into()).sample(false).unwrap(),
            sample
        );
    }

    #[test]
    fn firmware_failure_survives_machine_transport_without_masking_valid_sensors() {
        let sample = FirmwareObservations {
            firmware_warning: Some(FirmwareIssue::WritePending),
            charge_limit: Observation::FirmwareError(FirmwareIssue::WmiTimedOut),
            performance: Observation::Ready(PerformanceProfile::Balanced),
            microphone_desired_muted: Observation::FirmwareError(FirmwareIssue::WmiDenied),
        };
        let frame = serde_json::to_vec(&FirmwareResult::Ready(sample.into())).unwrap();
        let reply: FirmwareResult = serde_json::from_slice(&frame).unwrap();
        assert_eq!(reply.observations().unwrap(), sample);
    }
}
