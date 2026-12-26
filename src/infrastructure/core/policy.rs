use crate::policy_store::PolicyFiles;
use application::core::{BatteryPort, FirmwarePort, MaintainChargePolicy};
#[cfg(test)]
use application::core::{FirmwareConnection, PolicyStore};
#[cfg(test)]
use domain::{BatteryTelemetry, ChargeLimit, Observation};
use domain::{
    controls::{FirmwareCommand, Outcome},
    firmware::FirmwareObservations,
};
use std::{fs, io, path::PathBuf};

pub struct Authority<F, B> {
    files: PolicyFiles,
    firmware: F,
    battery: B,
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
        })
    }

    pub fn read(&self) -> io::Result<FirmwareObservations> {
        self.firmware.read()
    }

    pub fn apply(&self, command: FirmwareCommand) -> Outcome {
        MaintainChargePolicy::new(&self.firmware, &self.files).apply(command)
    }

    pub fn maintain(&mut self, reconcile: bool) {
        MaintainChargePolicy::new(&self.firmware, &self.files)
            .maintain(&mut self.battery, reconcile);
    }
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
    }

    impl FirmwarePort for FirmwareFixture {
        type Connection = Self;

        fn read(&self) -> io::Result<FirmwareObservations> {
            unreachable!("these tests exercise control and maintenance")
        }

        fn connect(&self) -> Result<Self, Outcome> {
            Ok(self.clone())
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
