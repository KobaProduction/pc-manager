//! Windows session composition. All endpoints are bound before publishing readiness.
use domain::{BuildIdentity, DeviceSnapshot, preset_context::PresetContext, shortcuts::Chord};
use interprocess_communication::{
    machine::MachineClient,
    preference_server::{PreferencePublication, PreferenceServer},
};
use std::{
    future, io,
    path::{Path, PathBuf},
};
use tokio::sync::{mpsc, watch};

use crate::{
    actions,
    authority::Authority,
    device_state::DeviceHost,
    feedback, lifecycle, nfc, profile,
    remote::{
        self,
        projection::{self, Projection},
    },
    store::Store,
    update_schedule, vendor_actions,
};

type Preferences = watch::Receiver<PreferencePublication>;

pub(super) enum Mode {
    Preferences,
    Development {
        machine: Option<MachineClient>,
        nfc: bool,
    },
    Installed {
        bin: PathBuf,
        tray: bool,
        microphone: Option<Chord>,
    },
}

pub(super) struct Launch {
    pub profile: profile::Profile,
    pub identity: BuildIdentity,
    pub settings: Store,
    pub mode: Mode,
}

impl Launch {
    pub async fn run(self) -> io::Result<()> {
        let (mut authority, state, requests) = Authority::new(self.settings);
        let session = Session {
            profile: self.profile,
            identity: self.identity,
            state,
        };
        let services = session.bind(&self.mode, &mut authority)?;
        let server = PreferenceServer::bind(
            &session.profile.endpoint,
            session.identity,
            session.state,
            requests,
        )?;
        announce(&self.mode, &session.profile)?;
        Box::pin(supervise(authority, server, services)).await
    }
}

fn announce(mode: &Mode, profile: &profile::Profile) -> io::Result<()> {
    match mode {
        Mode::Installed {
            bin, tray: true, ..
        } => start_tray(bin),
        Mode::Installed { .. } => (),
        _ => return print_endpoints(profile, !matches!(mode, Mode::Preferences)),
    }
    Ok(())
}

async fn supervise(
    authority: Authority<Store>,
    server: PreferenceServer,
    mut services: Services,
) -> io::Result<()> {
    let hardware = services.hardware;
    // Keep the Windows shutdown guard alive until pending preferences have been flushed.
    let shutdown = shutdown_signal(&mut services.lifecycle);
    lifecycle::with_writer(authority, async {
        tokio::select! {
            result = server.run() => result,
            result = optional(hardware.map(|host| Box::pin(host.run()))) => result,
            result = shutdown => result,
        }
    })
    .await
}

async fn shutdown_signal(host: &mut Option<crate::windows_events::Host>) -> io::Result<()> {
    match host {
        Some(host) => host.shutdown().await,
        None => tokio::signal::ctrl_c().await,
    }
}

#[derive(Default)]
struct Services {
    hardware: Option<Hardware>,
    lifecycle: Option<crate::windows_events::Host>,
}

async fn optional(task: Option<impl Future<Output = io::Result<()>>>) -> io::Result<()> {
    match task {
        Some(task) => task.await,
        None => future::pending().await,
    }
}

struct Session {
    profile: profile::Profile,
    identity: BuildIdentity,
    state: Preferences,
}

struct Hardware {
    devices: DeviceHost,
    controls: actions::Host,
    tag: Option<nfc::host::Host>,
    feedback: mpsc::Receiver<feedback::Feedback>,
    preferences: Preferences,
    installed: Option<Installed>,
}

impl Mode {
    fn device_options(&self) -> Option<(Option<MachineClient>, bool)> {
        match self {
            Self::Preferences => None,
            Self::Development { machine, nfc } => Some((*machine, *nfc)),
            Self::Installed { .. } => Some((Some(MachineClient::Installed), true)),
        }
    }
}

fn activate_on_tap(tag: &mut nfc::host::Host, program: PathBuf) {
    use std::time::{Duration, Instant};
    let mut last: Option<Instant> = None;
    tag.on_phone_tap(move || {
        if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        last = Some(Instant::now());
        let manager = program.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = std::process::Command::new(manager)
                .arg("--phone-tap")
                .spawn()
            {
                eprintln!("Phone activation failed: {error}");
            }
        });
    });
}

impl Services {
    fn new(
        mut hardware: Hardware,
        resident: Option<(Installed, crate::windows_events::Host)>,
    ) -> Self {
        let lifecycle = resident.map(|(installed, guard)| {
            if let Some(tag) = &mut hardware.tag {
                activate_on_tap(tag, installed.program.clone());
            }
            hardware.installed = Some(installed);
            guard
        });
        Self {
            hardware: Some(hardware),
            lifecycle,
        }
    }
}
impl Session {
    fn bind(&self, mode: &Mode, authority: &mut Authority<Store>) -> io::Result<Services> {
        let Some((machine, nfc)) = mode.device_options() else {
            return Ok(Services::default());
        };
        let refresh = mpsc::channel(1);
        let hardware = self.hardware(machine, nfc, refresh.0.clone())?;
        if machine.is_some() {
            authority.attach_charge_reset(hardware.states(), hardware.controls.sender());
        }
        let resident = match mode {
            Mode::Installed {
                bin, microphone, ..
            } => {
                let integrations = self.integrations(authority, &hardware, refresh)?;
                Some(self.installed(&hardware, bin, *microphone, integrations)?)
            }
            _ => None,
        };
        Ok(Services::new(hardware, resident))
    }

    fn hardware(
        &self,
        machine: Option<MachineClient>,
        nfc: bool,
        metadata: mpsc::Sender<()>,
    ) -> io::Result<Hardware> {
        let endpoint = &self.profile.session_endpoint;
        let devices = DeviceHost::bind(endpoint, self.identity.clone(), machine)?
            .with_preferences(self.state.clone());
        let tag = nfc
            .then(|| nfc::host::Host::bind(endpoint, self.identity.clone()))
            .transpose()?;
        let (sender, feedback) = mpsc::channel(8);
        let binding = self.action_binding(machine, devices.invalidate(), metadata, sender);
        let controls = actions::Host::bind(endpoint, binding)?;
        let preferences = self.state.clone();
        Ok(Hardware {
            devices,
            controls,
            tag,
            feedback,
            preferences,
            installed: None,
        })
    }

    fn action_binding(
        &self,
        machine: Option<MachineClient>,
        invalidate: mpsc::Sender<()>,
        metadata: mpsc::Sender<()>,
        feedback: mpsc::Sender<feedback::Feedback>,
    ) -> actions::Binding {
        actions::Binding {
            identity: self.identity.clone(),
            machine,
            preferences: self.state.clone(),
            invalidate,
            metadata,
            feedback,
        }
    }

    fn integrations(
        &self,
        authority: &mut Authority<Store>,
        hardware: &Hardware,
        (metadata, invalidations): (mpsc::Sender<()>, mpsc::Receiver<()>),
    ) -> io::Result<Integrations> {
        let (metrics, projected) = watch::channel(Projection::default());
        let (catalog, receiver) = watch::channel(PresetContext::default());
        authority.attach_catalog(receiver);
        let binding = self.remote_binding(authority, hardware, metadata, projected.clone());
        let host = remote::Host::bind(binding)?;
        Ok(Integrations {
            host,
            metrics,
            projected,
            catalog,
            invalidations,
            devices: hardware.states(),
        })
    }

    fn remote_binding(
        &self,
        authority: &mut Authority<Store>,
        hardware: &Hardware,
        metadata: mpsc::Sender<()>,
        projected: watch::Receiver<Projection>,
    ) -> remote::Binding {
        let (settings, updates) = authority.attach_integrations();
        remote::Binding {
            endpoint: self.profile.session_endpoint.clone(),
            directory: self.profile.path.clone(),
            identity: self.identity.clone(),
            settings,
            devices: hardware.states(),
            projected,
            preferences: self.state.clone(),
            #[cfg(windows)]
            phone_tag: hardware.tag.as_ref().map(nfc::host::Host::phone_selector),
            nfc: hardware.tag.as_ref().map(nfc::host::Host::presence),
            invalidate: metadata,
            commands: hardware.controls.sender(),
            updates,
        }
    }

    fn installed(
        &self,
        hardware: &Hardware,
        bin: &Path,
        microphone: Option<Chord>,
        integrations: Integrations,
    ) -> io::Result<(Installed, crate::windows_events::Host)> {
        let (keys, microphone_keys) = mpsc::channel(1);
        let lifecycle = crate::windows_events::Host::start(
            hardware.devices.invalidate(),
            microphone.map(|chord| (chord, keys)),
        )?;
        let installed = Installed {
            integrations,
            microphone_keys,
            vendor: self.vendor(hardware, bin),
            program: bin.join("pc-manager.exe"),
        };
        Ok((installed, lifecycle))
    }

    fn vendor(&self, hardware: &Hardware, bin: &Path) -> vendor_actions::Host {
        vendor_actions::Host {
            machine: MachineClient::Installed,
            build: self.identity.clone(),
            preferences: self.state.clone(),
            states: hardware.devices.publisher(),
            actions: hardware.controls.sender(),
            microphone: hardware.controls.microphone(),
            invalidate: hardware.devices.invalidate(),
            bin: bin.to_owned(),
        }
    }
}

impl Hardware {
    fn states(&self) -> watch::Receiver<DeviceSnapshot> {
        self.devices.publisher().subscribe()
    }

    async fn run(self) -> io::Result<()> {
        let osd = feedback::follow(Some(self.states()), self.preferences, self.feedback);
        tokio::select! {
            result = self.devices.run() => result,
            result = self.controls.run() => result,
            result = optional(self.tag.map(nfc::host::Host::run)) => result,
            result = optional(self.installed.map(|host| Box::pin(host.run()))) => result,
            () = osd => Ok(()),
        }
    }
}

struct Installed {
    integrations: Integrations,
    microphone_keys: mpsc::Receiver<()>,
    vendor: vendor_actions::Host,
    program: PathBuf,
}

impl Installed {
    async fn run(self) -> io::Result<()> {
        let updates = update_schedule::run(Some(self.program), self.vendor.preferences.clone());
        let microphone = actions::microphone_shortcut(
            self.vendor.actions.clone(),
            self.microphone_keys,
            self.vendor.build.clone(),
        );
        tokio::select! {
            result = Box::pin(self.integrations.run()) => result,
            () = updates => Ok(()),
            () = microphone => Ok(()),
            () = run_vendor(self.vendor) => Ok(()),
        }
    }
}

async fn run_vendor(vendor: vendor_actions::Host) {
    vendor.run().await;
    future::pending::<()>().await;
}

struct Integrations {
    host: remote::Host,
    metrics: watch::Sender<Projection>,
    projected: watch::Receiver<Projection>,
    catalog: watch::Sender<PresetContext>,
    invalidations: mpsc::Receiver<()>,
    devices: watch::Receiver<DeviceSnapshot>,
}

impl Integrations {
    async fn run(self) -> io::Result<()> {
        let catalog = projection::catalog(self.projected, self.devices, self.catalog);
        let sampler = crate::remote_sampling::sample(self.invalidations, self.metrics);
        tokio::select! {
            result = self.host.run() => result,
            result = async { tokio::try_join!(catalog,sampler) } => result.map(|_| ()),
        }
    }
}

fn print_endpoints(profile: &profile::Profile, devices: bool) -> std::io::Result<()> {
    use std::io::{self, Write};
    if devices {
        println!(
            "{}",
            serde_json::json!({"session": profile.session_endpoint, "preferences": profile.endpoint})
        );
    } else {
        println!("{}", profile.endpoint);
    }
    io::stdout().flush()
}

fn start_tray(bin: &Path) {
    use std::os::windows::process::CommandExt;
    if let Err(error) = std::process::Command::new(bin.join("pc-manager-tray.exe"))
        .creation_flags(0x0800_0000)
        .spawn()
    {
        eprintln!("Koba PC Manager tray: {error}");
    }
}
