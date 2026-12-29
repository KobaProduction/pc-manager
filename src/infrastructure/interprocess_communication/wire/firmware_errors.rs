use domain::{Observation, firmware::FirmwareIssue};

const CODES: &[(FirmwareIssue, u8)] = &[
    (FirmwareIssue::WmiUnavailable, 11),
    (FirmwareIssue::WmiDenied, 12),
    (FirmwareIssue::WmiTimedOut, 13),
    (FirmwareIssue::ProviderUnavailable, 14),
    (FirmwareIssue::WmiReadFailed, 15),
    (FirmwareIssue::ServiceTimedOut, 16),
    (FirmwareIssue::ServiceDenied, 17),
    (FirmwareIssue::ReadFailed, 18),
    (FirmwareIssue::WriteDenied, 19),
    (FirmwareIssue::WritePending, 20),
    (FirmwareIssue::ChargePolicyMissing, 21),
    (FirmwareIssue::ChargePolicyUnreadable, 22),
    (FirmwareIssue::ChargePolicyMismatch, 23),
    (FirmwareIssue::ChargingPastLimit, 24),
];

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn encode(issue: FirmwareIssue) -> u8 {
    // Unknown failures must not become successful observations.
    CODES
        .iter()
        .find(|(kind, _)| *kind == issue)
        .map_or(6, |&(_, code)| code)
}

pub(super) fn decode<T>(code: u8) -> Observation<T> {
    issue(code).map_or(Observation::Unavailable, Observation::FirmwareError)
}

pub(crate) fn issue(code: u8) -> Option<FirmwareIssue> {
    CODES
        .iter()
        .find_map(|&(kind, value)| (value == code).then_some(kind))
}
