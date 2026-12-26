use std::{io, os::windows::process::CommandExt, path::PathBuf, process::Command};

use domain::{
    BuildIdentity, DeviceSnapshot, Observation,
    controls::{Control, RefreshRate},
    preferences::PreferenceSnapshot,
    shortcuts::{Binding, InputState, VendorAction, VendorSequence},
};
use interprocess_communication::{
    controls::{ControlJob, dispatch},
    machine::MachineClient,
    preference_server::PreferencePublication,
};
use tokio::sync::{mpsc, watch};

use crate::{
    display,
    vendor_input::{self, Input},
};

pub struct Host {
    pub machine: MachineClient,
    pub build: BuildIdentity,
    pub preferences: watch::Receiver<PreferencePublication>,
    pub states: watch::Sender<DeviceSnapshot>,
    pub actions: mpsc::Sender<ControlJob>,
    pub microphone: mpsc::Sender<()>,
    pub invalidate: mpsc::Sender<()>,
    pub bin: PathBuf,
}

impl Host {
    pub async fn run(self) {
        self.input_status(InputState::Starting);
        let status = match self.machine.profile(&self.build).await {
            Ok(profile) if VendorSequence::supports(&profile) => self.listen().await,
            Ok(_) => InputState::Unsupported,
            Err(_) => InputState::Unavailable,
        };
        self.input_status(status);
    }
    async fn listen(&self) -> InputState {
        let (sender, mut events) = mpsc::channel(128);
        let source = tokio::task::spawn_blocking(move || vendor_input::subscribe(&sender));
        while let Some(input) = events.recv().await {
            self.handle(input).await;
        }
        source_status(source.await)
    }

    async fn handle(&self, input: Input) {
        let preferences = self.preferences.borrow().snapshot;
        let action = self.resolve(input, &preferences);
        match action {
            VendorAction::Launch(binding) => self.launch(binding),
            VendorAction::CycleRefresh => self.cycle_refresh(preferences).await,
            VendorAction::RefreshPerformance => {
                let _ = self.invalidate.try_send(());
            }
            VendorAction::RefreshMicrophone => {
                let _ = self.microphone.try_send(());
            }
            VendorAction::Ignore => {}
        }
    }
    fn resolve(&self, input: Input, preferences: &PreferenceSnapshot) -> VendorAction {
        match input {
            Input::Started => {
                self.input_status(InputState::Ready);
                VendorAction::RefreshMicrophone
            }
            Input::Event(event) => event.action(preferences.mi_key, preferences.fn_s),
        }
    }

    async fn cycle_refresh(&self, preferences: PreferenceSnapshot) {
        let next = tokio::task::spawn_blocking(move || next_refresh(preferences))
            .await
            .ok()
            .flatten();
        let Some(next) = next else { return };
        let _ = dispatch(Control::DisplayRefresh(next), &self.actions).await;
    }

    fn launch(&self, action: Binding) {
        let (executable, args): (_, &[_]) = match action {
            Binding::OpenManager => ("pc-manager.exe", &["--overview"]),
            Binding::OpenTray => ("pc-manager-tray.exe", &["--open-dashboard"]),
            _ => return,
        };
        let _ = Command::new(self.bin.join(executable))
            .args(args)
            .creation_flags(0x0800_0000)
            .spawn();
    }

    fn input_status(&self, state: InputState) {
        self.states.send_if_modified(|previous| {
            if previous.vendor_input == state {
                return false;
            }
            previous.vendor_input = state;
            previous.revision += 1;
            true
        });
    }
}

fn source_status(result: Result<io::Result<()>, tokio::task::JoinError>) -> InputState {
    match result {
        Ok(Ok(())) => InputState::Stopped,
        Ok(Err(error)) if error.to_string().contains("overflow") => InputState::Overflow,
        Ok(Err(error)) if error.kind() == io::ErrorKind::PermissionDenied => InputState::Denied,
        Ok(Err(error)) => {
            eprintln!("Koba vendor input: {error}");
            InputState::Unavailable
        }
        Err(_) => InputState::Failed,
    }
}

fn next_refresh(preferences: PreferenceSnapshot) -> Option<RefreshRate> {
    let Observation::Ready(current) = display::internal_refresh() else {
        return None;
    };
    let advertised = display::available_refresh().ok()?;
    preferences.refresh_cycle.next_rate(current, &advertised)
}
