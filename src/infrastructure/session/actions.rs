use std::io;

use domain::{
    BuildIdentity, Observation,
    controls::{Control, FirmwareCommand, Outcome},
    presets::{STARTER_POWER_ID, find_button},
};
use interprocess_communication::{
    controls::{Authorization, ControlJob, ControlServer},
    machine::MachineClient,
    preference_server::PreferencePublication,
};
use tokio::sync::{mpsc, watch};

use crate::{
    audio, brightness, display, energy_saver,
    feedback::{Feedback, PresetNotice},
    media, power_schemes, system_actions,
};

pub struct Host {
    server: ControlServer,
    actor: Actor,
    sender: mpsc::Sender<ControlJob>,
    microphone: mpsc::Sender<()>,
}

pub struct Binding {
    pub identity: BuildIdentity,
    pub machine: Option<MachineClient>,
    pub preferences: watch::Receiver<PreferencePublication>,
    pub feedback: mpsc::Sender<Feedback>,
    pub invalidate: mpsc::Sender<()>,
    pub metadata: mpsc::Sender<()>,
}

impl Binding {
    fn into_actor(
        self,
        jobs: mpsc::Receiver<ControlJob>,
        reconcile_microphone: mpsc::Receiver<()>,
    ) -> Actor {
        Actor {
            jobs,
            reconcile_microphone,
            invalidate: self.invalidate,
            metadata: self.metadata,
            controller: Controller {
                identity: self.identity,
                machine: self.machine,
                preferences: self.preferences,
                feedback: self.feedback,
            },
        }
    }
}

impl Host {
    pub fn bind(endpoint: &str, binding: Binding) -> io::Result<Self> {
        let (sender, jobs) = mpsc::channel(8);
        let (microphone, reconcile_microphone) = mpsc::channel(1);
        let server = ControlServer::bind(endpoint, binding.identity.clone(), sender.clone())?;
        let actor = binding.into_actor(jobs, reconcile_microphone);
        Ok(Self {
            server,
            actor,
            sender,
            microphone,
        })
    }

    pub fn sender(&self) -> mpsc::Sender<ControlJob> {
        self.sender.clone()
    }

    pub fn microphone(&self) -> mpsc::Sender<()> {
        self.microphone.clone()
    }

    pub async fn run(self) -> io::Result<()> {
        tokio::try_join!(self.server.run(), self.actor.run())?;
        Ok(())
    }
}

struct Actor {
    controller: Controller,
    jobs: mpsc::Receiver<ControlJob>,
    reconcile_microphone: mpsc::Receiver<()>,
    invalidate: mpsc::Sender<()>,
    metadata: mpsc::Sender<()>,
}

impl Actor {
    async fn run(mut self) -> io::Result<()> {
        loop {
            let job = tokio::select! {
                job = self.jobs.recv() => job,
                Some(()) = self.reconcile_microphone.recv() => {
                    self.reconcile().await;
                    continue;
                }
            };
            let Some(job) = job else { return Ok(()) };
            if !job.complete.is_closed() {
                self.dispatch(job).await;
            }
        }
    }

    async fn reconcile(&self) {
        if let Some(machine) = self.controller.machine.as_ref() {
            let _ = self.controller.sync_microphone(machine).await;
            let _ = self.invalidate.try_send(());
        }
    }

    async fn dispatch(&self, job: ControlJob) {
        if !allowed(job.authorized.as_deref()) {
            let _ = job.complete.send(Outcome::Denied);
            return;
        }
        if job.command == Control::PreviewOsd {
            let _ = job.complete.send(self.controller.preview());
            return;
        }
        let result = self.controller.execute(&job).await;
        if needs_readback(&job.command, result) {
            let _ = self.invalidate.try_send(());
            let _ = self.metadata.try_send(());
        }
        let _ = job.complete.send(result);
    }
}

fn needs_readback(command: &Control, result: Outcome) -> bool {
    // Surface a lost firmware connection immediately, even when the write never started.
    match command {
        Control::Preset { .. } => true,
        Control::Firmware(_) => result != Outcome::Busy,
        _ => matches!(
            result,
            Outcome::Confirmed | Outcome::Accepted | Outcome::Unconfirmed | Outcome::Unknown
        ),
    }
}

struct Controller {
    machine: Option<MachineClient>,
    identity: BuildIdentity,
    preferences: watch::Receiver<PreferencePublication>,
    feedback: mpsc::Sender<Feedback>,
}

impl Controller {
    fn preview(&self) -> Outcome {
        if self.feedback.try_send(Feedback::Preview).is_ok() {
            Outcome::Accepted
        } else {
            Outcome::Unavailable
        }
    }

    async fn compatible_machine(&self, job: &ControlJob) -> Result<MachineClient, Outcome> {
        let machine = self.machine.ok_or(Outcome::Unavailable)?;
        let identity = machine.identity().await.map_err(|_| Outcome::Unavailable)?;
        if identity.build != self.identity {
            return Err(Outcome::Incompatible);
        }
        if job.complete.is_closed() {
            return Err(Outcome::TimedOut);
        }
        if !allowed(job.authorized.as_deref()) {
            return Err(Outcome::Denied);
        }
        Ok(machine)
    }

    async fn execute(&self, job: &ControlJob) -> Outcome {
        let machine = match self.compatible_machine(job).await {
            Ok(machine) => machine,
            Err(outcome) => return outcome,
        };
        if let Control::Preset {
            preset_id,
            button_id,
        } = &job.command
        {
            return self
                .execute_preset(&machine, preset_id, button_id, job)
                .await;
        }
        self.apply(&machine, job.command.clone(), job.authorized.clone())
            .await
    }

    fn preset(
        &self,
        preset_id: &str,
        button_id: &str,
    ) -> Result<(Vec<Control>, PresetNotice), Outcome> {
        let current = self.preferences.borrow();
        let button = find_button(&current.presets, preset_id, button_id).ok_or(Outcome::Invalid)?;
        let plan = current.catalog.plan(button).ok_or(Outcome::Unsupported)?;
        let notice = PresetNotice::new(preset_id == STARTER_POWER_ID, button, &plan);
        Ok((plan, notice))
    }

    async fn execute_preset(
        &self,
        machine: &MachineClient,
        preset_id: &str,
        button_id: &str,
        job: &ControlJob,
    ) -> Outcome {
        let (plan, notice) = match self.preset(preset_id, button_id) {
            Ok(preset) => preset,
            Err(outcome) => return outcome,
        };
        for command in plan {
            if job.complete.is_closed() {
                return Outcome::TimedOut;
            }
            let result = self.apply(machine, command, job.authorized.clone()).await;
            if result != Outcome::Confirmed {
                return result;
            }
        }
        let _ = self.feedback.try_send(Feedback::Preset(notice));
        Outcome::Confirmed
    }

    async fn apply(
        &self,
        machine: &MachineClient,
        command: Control,
        authorization: Option<Authorization>,
    ) -> Outcome {
        let Control::Firmware(command) = command else {
            return run_native(command, authorization).await;
        };
        let result = self
            .firmware(machine, command, authorization.as_deref())
            .await;
        if result == Outcome::Confirmed && matches!(command, FirmwareCommand::MicrophoneMuted(_)) {
            return self.sync_microphone(machine).await;
        }
        result
    }

    async fn firmware(
        &self,
        machine: &MachineClient,
        command: FirmwareCommand,
        authorization: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Outcome {
        match machine
            .change_guarded(&self.identity, command, || allowed(authorization))
            .await
        {
            Ok(result) => result,
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Outcome::Unknown,
            Err(_) => Outcome::Unavailable,
        }
    }

    async fn sync_microphone(&self, machine: &MachineClient) -> Outcome {
        let Ok(state) = machine.firmware(&self.identity).await else {
            return Outcome::Unconfirmed;
        };
        let Observation::Ready(muted) = state.microphone_desired_muted else {
            return Outcome::Unconfirmed;
        };
        // The action actor owns this operation until native readback finishes. Firmware
        // events arriving in the meantime enqueue another read, never a stale mute value.
        tokio::task::spawn_blocking(move || {
            if audio::microphone_muted() == Observation::Ready(muted) {
                Outcome::Confirmed
            } else {
                audio::set_microphone_muted(muted)
            }
        })
        .await
        .unwrap_or(Outcome::Failed)
    }
}

fn allowed(check: Option<&(dyn Fn() -> bool + Send + Sync)>) -> bool {
    check.is_none_or(|check| check())
}

async fn run_native(command: Control, authorization: Option<Authorization>) -> Outcome {
    tokio::task::spawn_blocking(move || {
        let authorized = || allowed(authorization.as_deref());
        if !authorized() {
            return Outcome::Denied;
        }
        match command {
            Control::Media(command) => media::control(command, authorized),
            _ => native(command),
        }
    })
    .await
    .unwrap_or(Outcome::Failed)
}

fn native(command: Control) -> Outcome {
    match command {
        Control::DisplayRefresh(rate) => display::set_refresh(rate),
        Control::Brightness(value) => brightness::set(value),
        Control::Volume(value) => audio::set_volume(value),
        Control::PlaybackMuted(muted) => audio::set_playback_muted(muted),
        Control::PowerScheme(scheme) => power_schemes::select(&scheme),
        Control::EnergySaver(enabled) => energy_saver::set(enabled),
        Control::Lock => system_actions::lock(),
        Control::Shutdown => system_actions::shutdown(),
        Control::Firmware(_) | Control::Media(_) | Control::Preset { .. } | Control::PreviewOsd => {
            Outcome::Invalid
        }
    }
}

pub async fn microphone_shortcut(
    actions: mpsc::Sender<ControlJob>,
    mut keys: mpsc::Receiver<()>,
    identity: BuildIdentity,
) {
    let machine = MachineClient::Installed;
    while let Some(()) = keys.recv().await {
        if let Ok(state) = machine.firmware(&identity).await
            && let Observation::Ready(muted) = state.microphone_desired_muted
        {
            let _ = interprocess_communication::controls::dispatch(
                Control::Firmware(FirmwareCommand::MicrophoneMuted(!muted)),
                &actions,
            )
            .await;
        }
    }
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::*;

    #[test]
    fn firmware_access_failure_requests_a_fresh_snapshot_without_retrying_busy_commands() {
        let command = Control::Firmware(FirmwareCommand::ChargeLimit(domain::ChargeLimit::Full));
        for failure in [
            Outcome::Unavailable,
            Outcome::Denied,
            Outcome::TimedOut,
            Outcome::Failed,
        ] {
            assert!(needs_readback(&command, failure));
            assert!(!needs_readback(&Control::Lock, failure));
        }
        assert!(!needs_readback(&command, Outcome::Busy));
    }

    #[tokio::test]
    async fn native_worker_checks_current_grant_at_dispatch() {
        let current = Arc::new(AtomicBool::new(true));
        let observed = current.clone();
        let authorized: Authorization = Arc::new(move || observed.load(Ordering::Acquire));
        assert!(authorized());
        current.store(false, Ordering::Release);
        assert_eq!(
            run_native(Control::PreviewOsd, Some(authorized)).await,
            Outcome::Denied
        );
    }
}
