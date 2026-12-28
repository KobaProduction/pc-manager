use super::{Fault, FirmwareIssue};
use windows::{
    Win32::{
        Foundation::{
            CO_E_SERVER_EXEC_FAILURE, E_ACCESSDENIED, ERROR_SERVICE_DISABLED,
            ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, ERROR_TIMEOUT,
            RPC_E_DISCONNECTED, RPC_E_SERVER_DIED,
        },
        System::{
            Rpc::{RPC_S_CALL_FAILED, RPC_S_CALL_FAILED_DNE, RPC_S_SERVER_UNAVAILABLE},
            Wmi::{
                WBEM_E_ACCESS_DENIED, WBEM_E_CONNECTION_FAILED, WBEM_E_INITIALIZATION_FAILURE,
                WBEM_E_INVALID_CLASS, WBEM_E_INVALID_NAMESPACE,
                WBEM_E_INVALID_PROVIDER_REGISTRATION, WBEM_E_NOT_FOUND, WBEM_E_PROVIDER_FAILURE,
                WBEM_E_PROVIDER_LOAD_FAILURE, WBEM_E_PROVIDER_NOT_FOUND, WBEM_E_PROVIDER_SUSPENDED,
                WBEM_E_SERVER_TOO_BUSY, WBEM_E_SHUTTING_DOWN, WBEM_E_TIMED_OUT,
                WBEM_E_TRANSPORT_FAILURE,
            },
        },
    },
    core::{Error, HRESULT},
};

impl From<Error> for Fault {
    fn from(error: Error) -> Self {
        Self::Access(classify(error.code().0))
    }
}

pub(super) fn connection_fault(fault: Fault) -> Fault {
    match fault {
        Fault::Access(FirmwareIssue::WmiReadFailed) => Fault::Access(FirmwareIssue::WmiUnavailable),
        other => other,
    }
}

fn classify(code: i32) -> FirmwareIssue {
    if [E_ACCESSDENIED.0, WBEM_E_ACCESS_DENIED.0].contains(&code) {
        return FirmwareIssue::WmiDenied;
    }
    if [WBEM_E_TIMED_OUT.0, HRESULT::from_win32(ERROR_TIMEOUT.0).0].contains(&code) {
        FirmwareIssue::WmiTimedOut
    } else if disconnected(code) {
        FirmwareIssue::WmiUnavailable
    } else if provider_missing(code) {
        FirmwareIssue::ProviderUnavailable
    } else {
        FirmwareIssue::WmiReadFailed
    }
}

fn disconnected(code: i32) -> bool {
    [
        HRESULT::from_win32(ERROR_SERVICE_DISABLED.0).0,
        HRESULT::from_win32(ERROR_SERVICE_DOES_NOT_EXIST.0).0,
        HRESULT::from_win32(ERROR_SERVICE_NOT_ACTIVE.0).0,
        HRESULT::from_win32(RPC_S_SERVER_UNAVAILABLE.0.cast_unsigned()).0,
        HRESULT::from_win32(RPC_S_CALL_FAILED.0.cast_unsigned()).0,
        HRESULT::from_win32(RPC_S_CALL_FAILED_DNE.0.cast_unsigned()).0,
        RPC_E_DISCONNECTED.0,
        RPC_E_SERVER_DIED.0,
        CO_E_SERVER_EXEC_FAILURE.0,
        WBEM_E_CONNECTION_FAILED.0,
        WBEM_E_TRANSPORT_FAILURE.0,
        WBEM_E_SHUTTING_DOWN.0,
        WBEM_E_SERVER_TOO_BUSY.0,
        WBEM_E_INITIALIZATION_FAILURE.0,
    ]
    .contains(&code)
}

fn provider_missing(code: i32) -> bool {
    [
        WBEM_E_INVALID_CLASS.0,
        WBEM_E_INVALID_NAMESPACE.0,
        WBEM_E_NOT_FOUND.0,
        WBEM_E_PROVIDER_NOT_FOUND.0,
        WBEM_E_PROVIDER_FAILURE.0,
        WBEM_E_PROVIDER_LOAD_FAILURE.0,
        WBEM_E_INVALID_PROVIDER_REGISTRATION.0,
        WBEM_E_PROVIDER_SUSPENDED.0,
    ]
    .contains(&code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firmware::{DeviceProfile, Outcome, read_with};
    use domain::Observation;

    fn qualified() -> DeviceProfile {
        DeviceProfile {
            manufacturer: "XIAOMI".into(),
            board_model: "TM2309".into(),
            bios_version: "RMAMT6B0P0A0A".into(),
            ..DeviceProfile::default()
        }
    }

    #[test]
    fn disabled_service_invalidates_each_qualified_sensor() {
        for code in [ERROR_SERVICE_DISABLED, ERROR_SERVICE_NOT_ACTIVE] {
            let error = Error::from_hresult(HRESULT::from_win32(code.0));
            let readings = read_with(&qualified(), || Err(error.into()));
            let issue = FirmwareIssue::WmiUnavailable;
            assert_eq!(readings.charge_limit, Observation::FirmwareError(issue));
            assert_eq!(readings.performance, Observation::FirmwareError(issue));
            assert_eq!(
                readings.microphone_desired_muted,
                Observation::FirmwareError(issue)
            );
            assert_eq!(Fault::Access(issue).outcome(), Outcome::Unavailable);
        }
    }

    #[test]
    fn access_denied_is_not_a_transport_failure() {
        assert_eq!(classify(WBEM_E_ACCESS_DENIED.0), FirmwareIssue::WmiDenied);
        assert_eq!(classify(E_ACCESSDENIED.0), FirmwareIssue::WmiDenied);
        assert_eq!(
            Fault::from(Error::from_hresult(E_ACCESSDENIED)).outcome(),
            Outcome::Denied
        );
    }

    #[test]
    fn transport_errors_differ_from_provider_and_read_failures() {
        assert_eq!(
            classify(WBEM_E_INVALID_CLASS.0),
            FirmwareIssue::ProviderUnavailable
        );
        assert_eq!(classify(WBEM_E_TIMED_OUT.0), FirmwareIssue::WmiTimedOut);
        assert_eq!(
            classify(WBEM_E_TRANSPORT_FAILURE.0),
            FirmwareIssue::WmiUnavailable
        );
        assert_eq!(
            classify(HRESULT::from_win32(1722).0),
            FirmwareIssue::WmiUnavailable
        );
        assert_eq!(
            classify(windows::Win32::Foundation::E_FAIL.0),
            FirmwareIssue::WmiReadFailed
        );
    }

    #[test]
    fn unqualified_machine_never_probes_wmi() {
        let readings = read_with(&DeviceProfile::default(), || unreachable!());
        assert_eq!(readings.performance, Observation::Unsupported);
        let mut profile = qualified();
        profile.bios_version.clear();
        let readings = read_with(&profile, || unreachable!());
        assert_eq!(readings.charge_limit, Observation::Unverified);
    }
}
