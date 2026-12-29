use crate::policy_store::PolicyFiles;
#[cfg(test)]
use application::core::FirmwareConnection;
use application::core::{BatteryPort, FirmwarePort, MaintainChargePolicy, PolicyStore};
#[cfg(test)]
use domain::BatteryTelemetry;
use domain::{ChargeLimit, Observation, firmware::FirmwareIssue};
use domain::{
    controls::{FirmwareCommand, Outcome},
    firmware::FirmwareObservations,
};
use std::{fs, io, path::PathBuf};

pub struct Authority<F, B> {
    files: PolicyFiles,
    firmware: F,
    battery: B,
    missed_check: Option<application::core::ChargeEvent>,
}

impl<F: FirmwarePort, B: BatteryPort> Authority<F, B> {
    pub fn open(root: PathBuf, firmware: F, battery: B) -> io::Result<Self> {
        let metadata = fs::symlink_metadata(&root)?;

        if !metadata.is_dir() {
            return Err(io::Error::other(
                "expected the installer-owned machine policy directory",
            ));
        }

        Ok(Self {
            files: PolicyFiles { root },
            firmware,
            battery,
            missed_check: None,
        })
    }

    pub fn read(&self) -> io::Result<FirmwareObservations> {
        let mut sample = self.firmware.read()?;
        if let Observation::Ready(limit) = sample.charge_limit {
            sample.firmware_warning = policy_warning(&self.files, limit)
                .unwrap_or(Some(FirmwareIssue::ChargePolicyUnreadable));
        }
        Ok(sample)
    }

    pub fn apply(&self, command: FirmwareCommand) -> Outcome {
        MaintainChargePolicy::new(&self.firmware, &self.files).apply(command)
    }

    pub fn maintain(&mut self, reconcile: bool) {
        let missed = MaintainChargePolicy::new(&self.firmware, &self.files)
            .maintain(&mut self.battery, reconcile);
        if missed != self.missed_check {
            if let Some(event) = missed {
                self.files.record(event);
            }
            self.missed_check = missed;
        }
    }
}

fn policy_warning(files: &PolicyFiles, observed: ChargeLimit) -> io::Result<Option<FirmwareIssue>> {
    if files.unsettled()? {
        return Ok(Some(FirmwareIssue::WritePending));
    }
    Ok(match files.load()? {
        Some(limit) if limit != observed => Some(FirmwareIssue::ChargePolicyMismatch),
        None if files.has_charge_history()? => Some(FirmwareIssue::ChargePolicyMissing),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use super::*;

    const FULL: FirmwareCommand = FirmwareCommand::ChargeLimit(ChargeLimit::Full);
    const LIMITED: FirmwareCommand = FirmwareCommand::ChargeLimit(ChargeLimit::Protection80);

    #[derive(Clone)]
    struct FirmwareFixture {
        files: PathBuf,
        writes: Rc<RefCell<Vec<FirmwareCommand>>>,
        result: Outcome,
        connection_error: Option<Outcome>,
    }

    impl FirmwarePort for FirmwareFixture {
        type Connection = Self;

        fn read(&self) -> io::Result<FirmwareObservations> {
            unreachable!("these tests exercise control and maintenance")
        }

        fn connect(&self) -> Result<Self, Outcome> {
            self.connection_error.map_or_else(|| Ok(self.clone()), Err)
        }
    }

    impl FirmwareConnection for FirmwareFixture {
        fn charge(&self) -> Result<ChargeLimit, Outcome> {
            Ok(ChargeLimit::Protection80)
        }

        fn verify(&self, _: FirmwareCommand) -> Result<bool, Outcome> {
            Ok(false)
        }

        fn set(&self, command: FirmwareCommand) -> Outcome {
            self.assert_journaled();
            self.writes.borrow_mut().push(command);
            self.result
        }
    }

    struct BatteryFixture;

    impl BatteryPort for BatteryFixture {
        fn read(&mut self) -> Observation<BatteryTelemetry> {
            Observation::Ready(eligible_battery())
        }
    }

    impl FirmwareFixture {
        fn new(root: &std::path::Path, result: Outcome) -> Self {
            Self {
                files: root.to_owned(),
                writes: Rc::default(),
                result,
                connection_error: None,
            }
        }

        fn authority(&self) -> io::Result<Authority<Self, BatteryFixture>> {
            Authority::open(self.files.clone(), self.clone(), BatteryFixture)
        }

        fn assert_journaled(&self) {
            let store = PolicyFiles {
                root: self.files.clone(),
            };
            assert!(store.unsettled().unwrap());
            assert!(
                matches!(store.pending().unwrap(), Some(application::core::PendingWrite::Known(commands)) if !commands.is_empty())
            );
            assert_eq!(store.load().unwrap(), Some(ChargeLimit::Protection80));
        }
    }

    #[test]
    fn charge_warning_distinguishes_initial_setup_from_policy_drift() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let files = PolicyFiles {
            root: directory.path().into(),
        };
        let observed = ChargeLimit::Full;
        assert_eq!(policy_warning(&files, observed)?, None);
        files.save(ChargeLimit::Protection80)?;
        assert_eq!(
            policy_warning(&files, observed)?,
            Some(FirmwareIssue::ChargePolicyMismatch)
        );
        assert_eq!(policy_warning(&files, ChargeLimit::Protection80)?, None);
        Ok(())
    }

    #[test]
    fn charge_warning_for_missing_policy_never_clears_an_unsettled_write() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let files = PolicyFiles {
            root: directory.path().into(),
        };
        let observed = ChargeLimit::Full;
        fs::write(directory.path().join("charge-events.jsonl"), "{}")?;
        assert_eq!(
            policy_warning(&files, observed)?,
            Some(FirmwareIssue::ChargePolicyMissing)
        );
        assert_eq!(files.load()?, None);
        files.begin(&[LIMITED])?;
        assert_eq!(
            policy_warning(&files, observed)?,
            Some(FirmwareIssue::WritePending)
        );
        assert!(files.unsettled()?);
        Ok(())
    }

    #[test]
    fn inaccessible_firmware_never_changes_policy_or_starts_a_write() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let mut firmware = FirmwareFixture::new(directory.path(), Outcome::Confirmed);
        for failure in [Outcome::Denied, Outcome::Unavailable] {
            firmware.connection_error = Some(failure);
            let mut authority = firmware.authority()?;
            authority.files.save(ChargeLimit::Protection80)?;
            assert_eq!(authority.apply(FULL), failure);
            authority.maintain(false);
            assert!(firmware.writes.borrow().is_empty());
            assert!(!authority.files.unsettled()?);
            assert_eq!(authority.files.load()?, Some(ChargeLimit::Protection80));
        }
        Ok(())
    }

    #[test]
    fn charge_rearm_keeps_the_selected_limit_and_journals_both_confirmed_writes() -> io::Result<()>
    {
        let directory = tempfile::tempdir()?;
        let firmware = FirmwareFixture::new(directory.path(), Outcome::Confirmed);
        let mut authority = firmware.authority()?;
        assert_eq!(authority.apply(LIMITED), Outcome::Confirmed);
        authority.maintain(false);
        assert_eq!(*firmware.writes.borrow(), [LIMITED, FULL, LIMITED]);
        assert!(!authority.files.unsettled()?);
        assert_eq!(authority.files.load()?, Some(ChargeLimit::Protection80));
        Ok(())
    }

    #[test]
    fn unconfirmed_charge_write_stops_the_sequence_and_blocks_writes_after_reopening()
    -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let firmware = FirmwareFixture::new(directory.path(), Outcome::Unconfirmed);
        let mut authority = firmware.authority()?;
        authority.files.save(ChargeLimit::Protection80)?;
        authority.maintain(false);
        assert_eq!(*firmware.writes.borrow(), [FULL]);
        drop(authority);
        let mut reopened = firmware.authority()?;
        assert!(reopened.files.unsettled()?);
        assert_eq!(reopened.apply(LIMITED), Outcome::Unknown);
        reopened.maintain(true);
        assert_eq!(*firmware.writes.borrow(), [FULL]);
        assert_eq!(reopened.files.load()?, Some(ChargeLimit::Protection80));
        Ok(())
    }
    #[test]
    fn charge_guard_audits_each_outage_once_and_recovers_without_restarting() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let firmware = FirmwareFixture::new(directory.path(), Outcome::Confirmed);
        let mut authority = firmware.authority()?;
        authority.files.save(ChargeLimit::Protection80)?;
        authority.firmware.connection_error = Some(Outcome::TimedOut);
        authority.maintain(true);
        authority.maintain(true);
        assert!(firmware.writes.borrow().is_empty());
        authority.firmware.connection_error = None;
        authority.maintain(true);
        let log = fs::read_to_string(directory.path().join("charge-events.jsonl"))?;
        assert_eq!(log.matches("firmware-connect").count(), 1);
        assert!(log.contains("TimedOut"));
        assert!(log.contains("over-limit-charging"));
        Ok(())
    }

    struct OfflineBattery;

    impl BatteryPort for OfflineBattery {
        fn read(&mut self) -> Observation<BatteryTelemetry> {
            Observation::Unavailable
        }
    }

    #[test]
    fn charge_guard_audits_missing_telemetry_without_guessing_a_write() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let firmware = FirmwareFixture::new(directory.path(), Outcome::Confirmed);
        let mut authority = Authority::open(
            directory.path().to_owned(),
            firmware.clone(),
            OfflineBattery,
        )?;
        authority.files.save(ChargeLimit::Protection80)?;
        authority.maintain(true);
        assert!(firmware.writes.borrow().is_empty());
        let log = fs::read_to_string(directory.path().join("charge-events.jsonl"))?;
        assert!(log.contains("battery-unavailable"));
        Ok(())
    }

    fn eligible_battery() -> BatteryTelemetry {
        BatteryTelemetry {
            online: Some(true),
            charging: Some(true),
            discharging: None,
            percent: Some(80),
            remaining_wh: None,
            full_wh: None,
            design_wh: None,
            voltage: None,
            rate_w: Some(1.0),
        }
    }
}
