use std::{io, time::Duration};

use domain::device_readings::{DesktopReadings, FirmwareRead, LocalReadings};
use domain::{BuildIdentity, DeviceSnapshot, Observation, firmware::FirmwareObservations};
use interprocess_communication::device_server::{DeviceServer, RefreshRequest};
use interprocess_communication::{
    machine::MachineClient, preference_server::PreferencePublication,
};
use tokio::{
    sync::{mpsc, watch},
    time::{Interval, MissedTickBehavior, interval, timeout},
};
use windows_native::battery::Battery;

use crate::{
    audio, battery_sampling::BatterySampling, display, energy_saver, power_watch::PowerWatch,
};

const RECONCILIATION: Duration = Duration::from_secs(10);
const FIRMWARE_REFRESH_DEADLINE: Duration = Duration::from_secs(12);
const MAX_REFRESHERS: usize = 16;

pub struct DeviceHost {
    server: DeviceServer,
    sampler: Sampler,
    _watch: Option<PowerWatch>,
    invalidate: mpsc::Sender<()>,
}

fn initial_snapshot() -> DeviceSnapshot {
    DeviceSnapshot {
        revision: 0,
        profile: None,
        telemetry: Observation::Unavailable,
        firmware_warning: None,
        charge_limit: Observation::Unavailable,
        performance: Observation::Unavailable,
        microphone_muted: Observation::Unavailable,
        internal_display_hz: Observation::Unavailable,
        display_modes: Vec::new(),
        monitors: Vec::new(),
        energy_saver: Observation::NotImplemented,
        vendor_input: domain::shortcuts::InputState::Stopped,
    }
}

fn subscribe_power(notify_power_change: mpsc::Sender<()>) -> Option<PowerWatch> {
    match PowerWatch::subscribe(notify_power_change) {
        Ok(watch) => Some(watch),
        Err(error) => {
            eprintln!("Windows power notifications unavailable: {error}");
            None
        }
    }
}

impl DeviceHost {
    pub fn bind(
        endpoint: &str,
        identity: BuildIdentity,
        machine: Option<MachineClient>,
    ) -> io::Result<Self> {
        let (publisher, state) = watch::channel(initial_snapshot());
        let (refresh, requests) = mpsc::channel(MAX_REFRESHERS);
        let mut server = DeviceServer::bind(endpoint, identity.clone(), state, refresh)?;
        if let Some(machine) = machine {
            server = server.with_machine(machine);
        }
        let firmware = machine.map(|client| FirmwareSource { client, identity });
        Ok(Self::start(server, publisher, requests, firmware))
    }
    fn start(
        server: DeviceServer,
        publisher: watch::Sender<DeviceSnapshot>,
        requests: mpsc::Receiver<RefreshRequest>,
        firmware: Option<FirmwareSource>,
    ) -> Self {
        let (notify_power_change, power) = mpsc::channel(1);
        let (invalidate, invalidations) = mpsc::channel(1);
        let sampler = Sampler {
            publisher,
            requests,
            firmware,
            sampling: BatterySampling::new(server.battery_demand()),
            power,
            invalidations,
        };
        Self {
            server,
            sampler,
            _watch: subscribe_power(notify_power_change),
            invalidate,
        }
    }

    pub fn invalidate(&self) -> mpsc::Sender<()> {
        self.invalidate.clone()
    }

    pub fn with_preferences(mut self, state: watch::Receiver<PreferencePublication>) -> Self {
        self.sampler.sampling.preferences(state);
        self
    }

    pub fn publisher(&self) -> watch::Sender<DeviceSnapshot> {
        self.sampler.publisher.clone()
    }

    pub async fn run(self) -> io::Result<()> {
        let Self {
            server,
            sampler,
            _watch,
            invalidate: _keep_open,
        } = self;
        tokio::try_join!(server.run(), sampler.run())?;
        Ok(())
    }
}

struct Sampler {
    publisher: watch::Sender<DeviceSnapshot>,
    requests: mpsc::Receiver<RefreshRequest>,
    power: mpsc::Receiver<()>,
    invalidations: mpsc::Receiver<()>,
    firmware: Option<FirmwareSource>,
    sampling: BatterySampling,
}

struct FirmwareSource {
    client: MachineClient,
    identity: BuildIdentity,
}

enum Trigger {
    Battery,
    Devices,
    Refresh(RefreshRequest),
}

struct Batch {
    pending: Vec<RefreshRequest>,
    full: bool,
    profile: bool,
}

impl Sampler {
    async fn run(mut self) -> io::Result<()> {
        let mut timer = interval(RECONCILIATION);
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut battery = Battery::default();
        let mut initial = true;
        while let Some(trigger) = self.next_trigger(&mut timer).await {
            let batch = self.batch(trigger, std::mem::take(&mut initial));
            let (reusable, success) = self.sample(battery, &batch).await?;
            battery = reusable;
            for request in batch.pending {
                let _ = request.done.send(success);
            }
        }
        Ok(())
    }

    async fn next_trigger(&mut self, timer: &mut Interval) -> Option<Trigger> {
        tokio::select! {
            _ = timer.tick() => Some(Trigger::Devices),
            () = self.sampling.tick() => Some(Trigger::Battery),
            Some(()) = self.power.recv() => Some(Trigger::Battery),
            Some(()) = self.invalidations.recv() => Some(Trigger::Devices),
            request = self.requests.recv() => request.map(Trigger::Refresh),
        }
    }

    fn batch(&mut self, trigger: Trigger, initial: bool) -> Batch {
        let devices = matches!(trigger, Trigger::Devices);
        let first = match trigger {
            Trigger::Refresh(request) => Some(request),
            _ => None,
        };
        let pending = self.pending(first);
        let _ = self.power.try_recv();
        let full = initial || devices || !pending.is_empty();
        let profile = full && (self.publisher.borrow().profile.is_none() || !pending.is_empty());
        Batch {
            pending,
            full,
            profile,
        }
    }

    async fn sample(&self, battery: Battery, batch: &Batch) -> io::Result<(Battery, bool)> {
        let (local, firmware_ok, ()) = tokio::join!(
            self.sample_local(battery, batch.full),
            self.sample_firmware(batch.full),
            self.sample_profile(batch.profile),
        );
        let (battery, local_ok) = local?;
        Ok((battery, local_ok && firmware_ok))
    }

    async fn sample_local(&self, mut battery: Battery, full: bool) -> io::Result<(Battery, bool)> {
        let (battery, readings) = tokio::task::spawn_blocking(move || {
            let readings = LocalReadings {
                battery: battery.read(),
                desktop: full.then(read_desktop),
            };
            (battery, readings)
        })
        .await
        .map_err(io::Error::other)?;
        let success = readings.successful();
        self.publisher
            .send_if_modified(|state| readings.publish(state));
        Ok((battery, success))
    }

    async fn sample_profile(&self, requested: bool) {
        let Some(source) = self.firmware.as_ref().filter(|_| requested) else {
            return;
        };
        if let Ok(Ok(profile)) = timeout(
            Duration::from_secs(3),
            source.client.profile(&source.identity),
        )
        .await
        {
            self.publisher.send_if_modified(|state| {
                if state.profile.as_deref() == Some(&profile) {
                    return false;
                }
                state.profile = Some(std::sync::Arc::new(profile));
                state.revision += 1;
                true
            });
        }
    }

    async fn sample_firmware(&self, requested: bool) -> bool {
        let Some(source) = self.firmware.as_ref().filter(|_| requested) else {
            return true;
        };
        let observed = timeout(
            FIRMWARE_REFRESH_DEADLINE,
            source.client.session_firmware(&source.identity),
        )
        .await;
        publish_firmware(
            &self.publisher,
            observed.unwrap_or_else(|error| Err(error.into())),
        )
    }

    fn pending(&mut self, earliest: Option<RefreshRequest>) -> Vec<RefreshRequest> {
        let mut pending = Vec::from_iter(earliest);
        while pending.len() < MAX_REFRESHERS {
            match self.requests.try_recv() {
                Ok(request) => pending.push(request),
                Err(_) => break,
            }
        }
        pending
    }
}

fn read_desktop() -> DesktopReadings {
    let (refresh, modes) = display::snapshot();
    DesktopReadings {
        refresh,
        modes,
        microphone: audio::microphone_muted(),
        monitors: crate::osd::monitors(),
        saver: saver_observation(),
    }
}

fn publish_firmware(
    publisher: &watch::Sender<DeviceSnapshot>,
    sample: io::Result<FirmwareObservations>,
) -> bool {
    use domain::firmware::FirmwareIssue;
    let reading = match sample {
        Ok(value) => FirmwareRead::Observed(value),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => FirmwareRead::Busy,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            FirmwareRead::Error(FirmwareIssue::ServiceDenied)
        }
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            FirmwareRead::Error(FirmwareIssue::ServiceTimedOut)
        }
        Err(error) if error.kind() == io::ErrorKind::Other => {
            FirmwareRead::Error(FirmwareIssue::ReadFailed)
        }
        Err(_) => FirmwareRead::Unavailable,
    };
    let success = reading.successful();
    publisher.send_if_modified(|state| reading.publish(state));
    success
}

fn saver_observation() -> Observation<bool> {
    use domain::controls::Outcome;
    match energy_saver::observe() {
        Ok(saver) if saver.controllable => Observation::Ready(saver.enabled),
        Ok(_) | Err(Outcome::Unsupported) => Observation::NotImplemented,
        Err(Outcome::Denied) => Observation::Denied,
        Err(Outcome::Failed) => Observation::Failed,
        Err(_) => Observation::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use domain::{ChargeLimit, PerformanceProfile, shortcuts::InputState};

    use super::*;

    #[test]
    fn firmware_write_denial_is_published_before_any_command_and_clears_on_recovery() {
        let (publisher, subscriber) = watch::channel(ready_snapshot());
        let mut sample = updated_firmware();
        sample.firmware_warning = Some(domain::firmware::FirmwareIssue::WriteDenied);
        assert!(!publish_firmware(&publisher, Ok(sample)));
        assert!(subscriber.borrow().firmware_write_blocked());
        assert_eq!(subscriber.borrow().charge_limit, sample.charge_limit);
        assert_eq!(
            subscriber.borrow().firmware_issue(),
            sample.firmware_warning
        );
        let revision = subscriber.borrow().revision;
        assert!(publish_firmware(&publisher, Ok(updated_firmware())));
        assert_eq!(subscriber.borrow().revision, revision + 1);
        assert_eq!(subscriber.borrow().firmware_issue(), None);
    }

    #[test]
    fn busy_firmware_read_keeps_controls_until_readback() {
        let (publisher, mut subscriber) = watch::channel(ready_snapshot());
        assert!(!publish_firmware(
            &publisher,
            Err(io::ErrorKind::WouldBlock.into())
        ));
        assert!(!subscriber.has_changed().unwrap());
        assert!(publish_firmware(&publisher, Ok(updated_firmware())));
        assert!(subscriber.has_changed().unwrap());
        check_refreshed(&subscriber.borrow_and_update());
        check_unavailable(&publisher, &subscriber);
    }

    #[test]
    fn wmi_outage_invalidates_stale_controls_once_and_recovers() {
        use domain::firmware::FirmwareIssue;
        let (publisher, subscriber) = watch::channel(ready_snapshot());
        let issue = FirmwareIssue::WmiUnavailable;
        let failed = FirmwareObservations {
            charge_limit: Observation::FirmwareError(issue),
            performance: Observation::FirmwareError(issue),
            ..updated_firmware()
        };
        assert!(!publish_firmware(&publisher, Ok(failed)));
        assert!(!publish_firmware(&publisher, Ok(failed)));
        assert_eq!(subscriber.borrow().revision, 2);
        assert_eq!(subscriber.borrow().charge_limit, failed.charge_limit);
        assert_eq!(subscriber.borrow().performance, failed.performance);
        assert!(publish_firmware(&publisher, Ok(updated_firmware())));
        check_refreshed(&subscriber.borrow());
        assert_eq!(subscriber.borrow().firmware_issue(), None);
    }

    #[test]
    fn machine_errors_do_not_blame_wmi() {
        use domain::firmware::FirmwareIssue;
        let (publisher, state) = watch::channel(ready_snapshot());
        for (error, issue) in [
            (io::ErrorKind::TimedOut, FirmwareIssue::ServiceTimedOut),
            (
                io::ErrorKind::PermissionDenied,
                FirmwareIssue::ServiceDenied,
            ),
            (io::ErrorKind::Other, FirmwareIssue::ReadFailed),
        ] {
            assert!(!publish_firmware(&publisher, Err(error.into())));
            assert_eq!(state.borrow().firmware_issue(), Some(issue));
        }
    }

    fn ready_snapshot() -> DeviceSnapshot {
        DeviceSnapshot {
            revision: 1,
            profile: None,
            telemetry: Observation::Unsupported,
            firmware_warning: None,
            charge_limit: Observation::Ready(ChargeLimit::Full),
            performance: Observation::Ready(PerformanceProfile::Balanced),
            microphone_muted: Observation::Unsupported,
            internal_display_hz: Observation::Unsupported,
            display_modes: Vec::new(),
            monitors: Vec::new(),
            energy_saver: Observation::Unsupported,
            vendor_input: InputState::Stopped,
        }
    }

    fn updated_firmware() -> FirmwareObservations {
        FirmwareObservations {
            firmware_warning: None,
            charge_limit: Observation::Ready(ChargeLimit::Protection80),
            performance: Observation::Ready(PerformanceProfile::Quiet),
            microphone_desired_muted: Observation::Unsupported,
        }
    }

    fn check_refreshed(state: &DeviceSnapshot) {
        assert_eq!(
            state.charge_limit,
            Observation::Ready(ChargeLimit::Protection80)
        );
        assert_eq!(
            state.performance,
            Observation::Ready(PerformanceProfile::Quiet)
        );
    }

    fn check_unavailable(
        publisher: &watch::Sender<DeviceSnapshot>,
        subscriber: &watch::Receiver<DeviceSnapshot>,
    ) {
        assert!(!publish_firmware(
            publisher,
            Err(io::ErrorKind::NotConnected.into())
        ));
        assert!(subscriber.has_changed().unwrap());
        let state = subscriber.borrow();
        assert_eq!(state.charge_limit, Observation::Unavailable);
        assert_eq!(state.performance, Observation::Unavailable);
    }

    #[test]
    fn battery_refresh_preserves_desktop_and_skips_duplicate_revisions() {
        let mut state = ready_snapshot();
        state.monitors = vec![1, 2];
        state.display_modes = vec![60, 120];
        let update = || LocalReadings {
            battery: Observation::Unavailable,
            desktop: None,
        };
        assert!(update().publish(&mut state));
        assert!(!update().publish(&mut state));
        assert_eq!(state.revision, 2);
        assert_eq!(state.monitors, [1, 2]);
        assert_eq!(state.display_modes, [60, 120]);
    }
}
