pub mod desktop;
use crate::{battery_sampling::BatterySampling, telemetry};
use domain::{BuildIdentity, DeviceSnapshot, Observation, controls::Outcome};
use interprocess_communication::{
    battery::BatteryDemand, controls::ControlJob, device_server::RefreshRequest,
    machine::MachineClient, preference_server::PreferencePublication,
};
use std::{io, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval},
};

pub(crate) struct Actions {
    jobs: mpsc::Receiver<ControlJob>,
    identity: BuildIdentity,
    invalidate: mpsc::Sender<()>,
}

impl Actions {
    pub fn new(
        jobs: mpsc::Receiver<ControlJob>,
        identity: BuildIdentity,
        invalidate: mpsc::Sender<()>,
    ) -> Self {
        Self {
            jobs,
            identity,
            invalidate,
        }
    }

    pub async fn run(mut self) -> io::Result<()> {
        while let Some(job) = self.jobs.recv().await {
            if job.complete.is_closed() {
                continue;
            }
            let outcome = self.execute(&job).await;
            if matches!(
                outcome,
                Outcome::Accepted | Outcome::Confirmed | Outcome::Unconfirmed | Outcome::Unknown
            ) {
                let _ = self.invalidate.try_send(());
            }
            let _ = job.complete.send(outcome);
        }
        Ok(())
    }

    async fn execute(&self, job: &ControlJob) -> Outcome {
        let Ok(identity) = MachineClient::Installed.identity().await else {
            return Outcome::Unavailable;
        };
        if identity.build != self.identity {
            return Outcome::Incompatible;
        }
        if job.complete.is_closed() {
            return Outcome::TimedOut;
        }
        let authorized = || job.authorized.as_ref().is_none_or(|check| check());
        if !authorized() {
            return Outcome::Denied;
        }
        desktop::apply(job.command.clone(), || {
            !job.complete.is_closed() && authorized()
        })
        .await
    }
}

pub(crate) struct Observations {
    published: watch::Sender<DeviceSnapshot>,
    pending: mpsc::Receiver<RefreshRequest>,
    sampling: BatterySampling,
    identity: BuildIdentity,
}

impl Observations {
    pub fn publisher() -> watch::Sender<DeviceSnapshot> {
        watch::Sender::new(empty_snapshot())
    }
    pub fn subscribe(&self) -> watch::Receiver<DeviceSnapshot> {
        self.published.subscribe()
    }

    pub fn new(
        identity: BuildIdentity,
        published: watch::Sender<DeviceSnapshot>,
        pending: mpsc::Receiver<RefreshRequest>,
        demand: watch::Receiver<BatteryDemand>,
        state: watch::Receiver<PreferencePublication>,
    ) -> Self {
        let mut sampling = BatterySampling::new(demand);
        sampling.preferences(state);
        Self {
            published,
            pending,
            sampling,
            identity,
        }
    }

    pub async fn run(mut self) -> io::Result<()> {
        let mut reconcile = interval(Duration::from_secs(10));
        reconcile.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            let (request, reconciliation) = tokio::select! {
                _ = reconcile.tick() => (None, true),
                () = self.sampling.tick() => (None, false),
                request = self.pending.recv() => {
                    if request.is_none() { return Ok(()); }
                    (request, false)
                }
            };
            self.refresh(request, reconciliation).await?;
        }
    }

    async fn refresh(
        &mut self,
        request: Option<RefreshRequest>,
        reconciliation: bool,
    ) -> io::Result<()> {
        let requests: Vec<_> = request
            .into_iter()
            .chain(std::iter::from_fn(|| self.pending.try_recv().ok()).take(15))
            .collect();
        let refresh_profile =
            !requests.is_empty() || (reconciliation && self.published.borrow().profile.is_none());
        let refreshed = self.observe(refresh_profile).await?;
        for request in requests {
            let _ = request.done.send(refreshed);
        }
        Ok(())
    }

    async fn observe(&self, refresh_profile: bool) -> io::Result<bool> {
        let sample = tokio::task::spawn_blocking(telemetry::battery)
            .await
            .map_err(io::Error::other)?;
        let profile = self.read_profile(refresh_profile).await;
        let refreshed =
            profile.is_some() && matches!(sample, Observation::Ready(_) | Observation::Unsupported);
        self.publish(sample, profile);
        Ok(refreshed)
    }

    async fn read_profile(
        &self,
        refresh: bool,
    ) -> Option<std::sync::Arc<domain::device_profile::DeviceProfile>> {
        if !refresh {
            return None;
        }
        MachineClient::Installed
            .profile(&self.identity)
            .await
            .ok()
            .map(std::sync::Arc::new)
    }

    fn publish(
        &self,
        sample: Observation<domain::BatteryTelemetry>,
        profile: Option<std::sync::Arc<domain::device_profile::DeviceProfile>>,
    ) {
        self.published.send_if_modified(|previous| {
            let new_profile = profile.or_else(|| previous.profile.clone());
            if previous.telemetry == sample && previous.profile == new_profile {
                return false;
            }
            previous.telemetry = sample;
            previous.profile = new_profile;
            previous.revision += 1;
            true
        });
    }
}

fn empty_snapshot() -> DeviceSnapshot {
    DeviceSnapshot {
        revision: 0,
        profile: None,
        telemetry: Observation::Unavailable,
        firmware_warning: None,
        charge_limit: Observation::NotImplemented,
        performance: Observation::NotImplemented,
        microphone_muted: Observation::NotImplemented,
        internal_display_hz: Observation::NotImplemented,
        display_modes: Vec::new(),
        monitors: Vec::new(),
        energy_saver: Observation::NotImplemented,
        vendor_input: domain::shortcuts::InputState::NotImplemented,
    }
}
