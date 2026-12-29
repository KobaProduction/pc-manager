use domain::{
    BatteryTelemetry, ChargeLimit, Observation,
    controls::{FirmwareCommand, Outcome},
    firmware::FirmwareObservations,
};
use std::io;

use domain::charge_reset_policy::{
    ChargeMaintenance, charging_above_protection_limit, maintenance_decision,
};
pub struct MaintainChargePolicy<'a, F, S> {
    firmware: &'a F,
    store: &'a S,
}
impl<'a, F: FirmwarePort, S: PolicyStore> MaintainChargePolicy<'a, F, S> {
    #[must_use]
    pub fn new(firmware: &'a F, store: &'a S) -> Self {
        Self { firmware, store }
    }
    /// Read-only diagnostic evidence; never clears the write latch or replays commands.
    ///
    /// # Errors
    /// Returns the store error if the pending journal cannot be read.
    pub fn inspect_pending(&self) -> io::Result<Option<PendingWrite>> {
        self.store.pending()
    }
    #[must_use]
    pub fn apply(&self, command: FirmwareCommand) -> Outcome {
        let (control, already_set) = match self.prepare(command) {
            Ok(verified) => verified,
            Err(outcome) => return outcome,
        };
        let outcome = self.set_if_needed(&control, command, already_set);
        if let FirmwareCommand::ChargeLimit(limit) = command {
            self.store.record(ChargeEvent {
                reason: "selection",
                observed: already_set.then_some(limit),
                desired: limit,
                outcome,
            });
        }
        outcome
    }

    fn prepare(&self, command: FirmwareCommand) -> Result<(F::Connection, bool), Outcome> {
        self.admitted_policy()?;
        let control = self.firmware.connect()?;
        let already_set = control.verify(command)?;
        if let FirmwareCommand::ChargeLimit(limit) = command {
            self.store.save(limit).map_err(|_| Outcome::Failed)?;
        }
        Ok((control, already_set))
    }

    fn set_if_needed(
        &self,
        connection: &F::Connection,
        command: FirmwareCommand,
        already_set: bool,
    ) -> Outcome {
        if already_set {
            return Outcome::Confirmed;
        }
        self.perform([command], |command| connection.set(command))
    }

    /// Return a diagnostic for a missed check. The resident authority records transitions.
    #[must_use]
    pub fn maintain<B: BatteryPort>(
        &self,
        battery: &mut B,
        reconcile: bool,
    ) -> Option<ChargeEvent> {
        let limit = self.admitted_policy().ok()??;
        let cutoff = observe_cutoff(battery, limit);
        if !reconcile && cutoff != Some(true) {
            return None;
        }
        let (control, observed) = match self.observe_limit(limit) {
            Ok(verified) => verified,
            Err(failure) => return Some(failure),
        };
        let decision = maintenance_decision(limit, observed, cutoff == Some(true));
        self.execute_maintenance(&control, decision, limit, observed);
        cutoff.is_none().then_some(ChargeEvent {
            reason: "battery-unavailable",
            observed: Some(observed),
            desired: limit,
            outcome: Outcome::Unavailable,
        })
    }

    fn observe_limit(
        &self,
        desired: ChargeLimit,
    ) -> Result<(F::Connection, ChargeLimit), ChargeEvent> {
        let diagnostic = |reason, outcome| ChargeEvent {
            reason,
            observed: None,
            desired,
            outcome,
        };
        let control = self
            .firmware
            .connect()
            .map_err(|e| diagnostic("firmware-connect", e))?;
        let observed = control
            .charge()
            .map_err(|e| diagnostic("firmware-read", e))?;
        Ok((control, observed))
    }

    fn execute_maintenance(
        &self,
        control: &F::Connection,
        decision: ChargeMaintenance,
        desired: ChargeLimit,
        observed: ChargeLimit,
    ) {
        let selected = FirmwareCommand::ChargeLimit(desired);
        let full = FirmwareCommand::ChargeLimit(ChargeLimit::Full);
        let (reason, sequence) = match decision {
            ChargeMaintenance::RestoreLimit => ("policy-drift", &[selected][..]),
            ChargeMaintenance::RearmProtection => ("over-limit-charging", &[full, selected][..]),
            ChargeMaintenance::NoAction => return,
        };
        let outcome = self.perform(sequence.iter().copied(), |cmd| control.set(cmd));
        self.store.record(ChargeEvent {
            reason,
            observed: Some(observed),
            desired,
            outcome,
        });
    }

    fn admitted_policy(&self) -> Result<Option<ChargeLimit>, Outcome> {
        if self.store.unsettled().unwrap_or(true) {
            return Err(Outcome::Unknown);
        }
        self.store.load().map_err(|_| Outcome::Failed)
    }

    fn perform(
        &self,
        sequence: impl IntoIterator<Item = FirmwareCommand>,
        mut set: impl FnMut(FirmwareCommand) -> Outcome,
    ) -> Outcome {
        let commands: Vec<FirmwareCommand> = sequence.into_iter().collect();
        if let Err(error) = self.store.begin(&commands) {
            return if error.kind() == io::ErrorKind::AlreadyExists {
                Outcome::Unknown
            } else {
                Outcome::Failed
            };
        }
        for command in commands {
            if set(command) != Outcome::Confirmed {
                return Outcome::Unknown;
            }
        }
        match self.store.finish() {
            Ok(()) => Outcome::Confirmed,
            Err(_) => Outcome::Unknown,
        }
    }
}

fn observe_cutoff(battery: &mut impl BatteryPort, limit: ChargeLimit) -> Option<bool> {
    if limit == ChargeLimit::Full {
        return Some(false);
    }
    let Observation::Ready(telemetry) = battery.read() else {
        return None;
    };
    if telemetry.online? && telemetry.charging? && telemetry.percent? >= 80 {
        telemetry.rate_w.filter(|rate| rate.is_finite())?;
    }
    Some(charging_above_protection_limit(&telemetry))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ChargeEvent {
    pub reason: &'static str,
    pub observed: Option<ChargeLimit>,
    pub desired: ChargeLimit,
    pub outcome: Outcome,
}

impl ChargeEvent {
    #[must_use]
    pub fn confirmed_limit(self) -> Option<ChargeLimit> {
        (self.outcome == Outcome::Confirmed).then_some(self.desired)
    }
}

pub trait FirmwarePort {
    type Connection: FirmwareConnection;
    /// # Errors
    /// Returns the platform error if the observations cannot be read.
    fn read(&self) -> io::Result<FirmwareObservations>;
    /// # Errors
    /// Returns the device outcome if the machine cannot be qualified or opened.
    fn connect(&self) -> Result<Self::Connection, Outcome>;
}
pub trait FirmwareConnection {
    /// # Errors
    /// Returns the device outcome if the current limit is unavailable.
    fn charge(&self) -> Result<ChargeLimit, Outcome>;
    /// # Errors
    /// Returns the device outcome when the current setting cannot be verified.
    fn verify(&self, command: FirmwareCommand) -> Result<bool, Outcome>;
    fn set(&self, command: FirmwareCommand) -> Outcome;
}
pub trait BatteryPort {
    fn read(&mut self) -> Observation<BatteryTelemetry>;
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PendingWrite {
    Invalid,
    Known(Vec<FirmwareCommand>),
}
pub trait PolicyStore {
    /// # Errors
    /// Fails for inaccessible or invalid persisted settings.
    fn load(&self) -> io::Result<Option<ChargeLimit>>;
    /// # Errors
    /// Fails if the journal's presence cannot be established.
    fn unsettled(&self) -> io::Result<bool>;
    /// # Errors
    /// Fails if the existing journal cannot be read.
    fn pending(&self) -> io::Result<Option<PendingWrite>>;
    /// # Errors
    /// Fails if the selected charge limit cannot be persisted.
    fn save(&self, limit: ChargeLimit) -> io::Result<()>;
    /// # Errors
    /// Returns `AlreadyExists` for pending work or an I/O error on journal failure.
    fn begin(&self, commands: &[FirmwareCommand]) -> io::Result<()>;
    /// # Errors
    /// Fails if the confirmed write cannot be cleared from the journal.
    fn finish(&self) -> io::Result<()>;
    fn record(&self, event: ChargeEvent);
}
