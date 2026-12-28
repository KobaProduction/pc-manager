use crate::{ChargeLimit, Observation, PerformanceProfile};

/// Observations owned by the qualified firmware provider.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FirmwareObservations {
    pub firmware_warning: Option<FirmwareIssue>,
    pub charge_limit: Observation<ChargeLimit>,
    pub performance: Observation<PerformanceProfile>,
    pub microphone_desired_muted: Observation<bool>,
}

/// The failing boundary is independent of session and machine service liveness.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirmwareIssue {
    WmiUnavailable,
    WmiDenied,
    WmiTimedOut,
    ProviderUnavailable,
    WmiReadFailed,
    ServiceTimedOut,
    ServiceDenied,
    ReadFailed,
    WriteDenied,
    WritePending,
    ChargePolicyMissing,
    ChargePolicyUnreadable,
    ChargePolicyMismatch,
}

impl crate::DeviceSnapshot {
    #[must_use]
    pub fn firmware_write_blocked(&self) -> bool {
        matches!(
            self.firmware_warning,
            Some(
                FirmwareIssue::WriteDenied
                    | FirmwareIssue::WritePending
                    | FirmwareIssue::ChargePolicyUnreadable
            )
        )
    }

    #[must_use]
    pub fn firmware_issue(&self) -> Option<FirmwareIssue> {
        issue(&self.charge_limit)
            .or_else(|| issue(&self.performance))
            .or(self.firmware_warning)
    }
}

fn issue<T>(reading: &Observation<T>) -> Option<FirmwareIssue> {
    match reading {
        Observation::FirmwareError(reason) => Some(*reason),
        Observation::Failed => Some(FirmwareIssue::ReadFailed),
        Observation::Denied => Some(FirmwareIssue::ServiceDenied),
        _ => None,
    }
}
