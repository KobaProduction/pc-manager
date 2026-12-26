//! Bind the Linux session processes to their platform and IPC adapters.
use crate::{
    authority::Authority,
    lifecycle,
    linux_device::{Actions, Observations},
    nfc, remote,
    remote::projection::Projection,
    store::Store,
    update_schedule,
};
use domain::{DeviceSnapshot, preset_context::PresetContext};
use interprocess_communication::{
    controls::{ControlJob, ControlServer},
    device_server::DeviceServer,
    installed::InstalledRuntime,
    machine::MachineClient,
    preference_server::{PreferencePublication, PreferenceServer},
};
use std::io;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{mpsc, watch},
};

pub async fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next().ok_or_else(usage)?;
    let runtime = InstalledRuntime::locate()?;
    if mode == "--probe-installed" && args.next().is_none() {
        return probe(&runtime).await;
    }
    if (mode == "--with-tray" || mode == "--resident") && args.next().is_none() {
        return serve(runtime, mode == "--with-tray").await;
    }
    Err(usage())
}

async fn probe(runtime: &InstalledRuntime) -> io::Result<()> {
    let health = runtime.session()?.check_health().await?;
    let preferences = runtime.preferences()?.read().await?;
    println!("{health:?} {:?}", preferences.snapshot);
    if health != domain::RuntimeHealth::Ready {
        return Err(io::Error::other("installed runtime is not ready"));
    }
    Ok(())
}

struct Resident {
    authority: Authority<Store>,
    preferences: PreferenceServer,
    devices: Devices,
    integrations: Integrations,
    updates: watch::Receiver<PreferencePublication>,
}

impl Resident {
    fn bind(runtime: &InstalledRuntime, store: Store) -> io::Result<Self> {
        let (mut authority, state, requests) = Authority::new(store);
        let preferences = PreferenceServer::bind(
            &runtime.preferences_endpoint,
            runtime.identity.clone(),
            state.clone(),
            requests,
        )?;
        let devices = Devices::bind(runtime, &state)?;
        let integrations = Integrations::bind(runtime, &mut authority, &devices, state.clone())?;
        Ok(Self {
            authority,
            preferences,
            devices,
            integrations,
            updates: state,
        })
    }

    async fn run(self, runtime: &InstalledRuntime) -> io::Result<()> {
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        let updates = update_schedule::run(Some(runtime.bin.join("pc-manager")), self.updates);
        let work = async move {
            tokio::select! {
                result = self.preferences.run() => result,
                result = self.devices.run() => result,
                result = self.integrations.run() => result,
                () = updates => Ok(()),
                _ = terminate.recv() => Ok(()),
                _ = hangup.recv() => Ok(()),
                signal = tokio::signal::ctrl_c() => signal,
            }
        };
        lifecycle::with_writer(self.authority, Box::pin(work)).await
    }
}

struct Devices {
    metrics: watch::Sender<Projection>,
    server: DeviceServer,
    observations: Observations,
    control: ControlServer,
    actor: Actions,
    nfc: nfc::host::Host,
    commands: mpsc::Sender<ControlJob>,
    invalidate: mpsc::Sender<()>,
    invalidations: mpsc::Receiver<()>,
}

impl Devices {
    fn bind(
        runtime: &InstalledRuntime,
        state: &watch::Receiver<PreferencePublication>,
    ) -> io::Result<Self> {
        let endpoint = &runtime.session_endpoint;
        let identity = &runtime.identity;
        let (invalidate, invalidations) = mpsc::channel(1);
        let (commands, jobs) = mpsc::channel(8);
        let (server, observations) = bind_observations(runtime, state)?;
        Ok(Self {
            metrics: watch::Sender::new(Projection::default()),
            server,
            observations,
            control: ControlServer::bind(endpoint, identity.clone(), commands.clone())?,
            actor: Actions::new(jobs, identity.clone(), invalidate.clone()),
            nfc: nfc::host::Host::bind(endpoint, identity.clone())?,
            commands,
            invalidate,
            invalidations,
        })
    }

    async fn run(self) -> io::Result<()> {
        tokio::select! {
            result = self.server.run() => result,
            result = self.observations.run() => result,
            result = self.control.run() => result,
            result = self.actor.run() => result,
            result = self.nfc.run() => result,
            result = crate::remote_sampling::sample(self.invalidations, self.metrics) => result,
        }
    }
}

fn bind_observations(
    runtime: &InstalledRuntime,
    state: &watch::Receiver<PreferencePublication>,
) -> io::Result<(DeviceServer, Observations)> {
    let (refresh, pending) = mpsc::channel(16);
    let published = Observations::publisher();
    let devices = DeviceServer::bind(
        &runtime.session_endpoint,
        runtime.identity.clone(),
        published.subscribe(),
        refresh,
    )?
    .with_machine(MachineClient::Installed);
    let observations = Observations::new(
        runtime.identity.clone(),
        published,
        pending,
        devices.battery_demand(),
        state.clone(),
    );
    Ok((devices, observations))
}

struct Integrations {
    remote: remote::Host,
    catalog: watch::Sender<PresetContext>,
    projected: watch::Receiver<Projection>,
    devices: watch::Receiver<DeviceSnapshot>,
}
impl Integrations {
    fn bind(
        runtime: &InstalledRuntime,
        authority: &mut Authority<Store>,
        devices: &Devices,
        state: watch::Receiver<PreferencePublication>,
    ) -> io::Result<Self> {
        let (catalog, selections) = watch::channel(PresetContext::default());
        authority.attach_catalog(selections);
        let (settings, updates) = authority.attach_integrations();
        let binding = remote::Binding {
            endpoint: runtime.session_endpoint.clone(),
            directory: runtime.settings_directory.clone(),
            identity: runtime.identity.clone(),
            settings,
            devices: devices.observations.subscribe(),
            projected: devices.metrics.subscribe(),
            preferences: state,
            nfc: Some(devices.nfc.presence()),
            invalidate: devices.invalidate.clone(),
            commands: devices.commands.clone(),
            updates,
        };
        Self::from_binding(binding, catalog)
    }

    fn from_binding(
        binding: remote::Binding,
        catalog: watch::Sender<PresetContext>,
    ) -> io::Result<Self> {
        let projected = binding.projected.clone();
        let devices = binding.devices.clone();
        let remote = remote::Host::bind(binding)?;
        Ok(Self {
            remote,
            catalog,
            projected,
            devices,
        })
    }

    async fn run(self) -> io::Result<()> {
        tokio::select! {
            result = self.remote.run() => result,
            result = remote::projection::catalog(self.projected,self.devices,self.catalog) => result,
        }
    }
}

async fn serve(runtime: InstalledRuntime, start_tray: bool) -> io::Result<()> {
    std::fs::create_dir_all(&runtime.settings_directory)?;
    let store = Store::open(&runtime.settings_directory, None)?;
    let should_launch = start_tray && store.tray_autostart();
    let resident = Resident::bind(&runtime, store)?;
    let mut tray = if should_launch {
        spawn_tray(&runtime.bin.join("pc-manager-tray"))
    } else {
        None
    };
    let result = resident.run(&runtime).await;
    if let Some(tray) = &mut tray {
        let _ = tray.kill().await;
    }
    result
}

fn spawn_tray(path: &std::path::Path) -> Option<tokio::process::Child> {
    match tokio::process::Command::new(path)
        .kill_on_drop(true)
        .spawn()
    {
        Ok(process) => Some(process),
        Err(error) => {
            eprintln!("Koba tray: {error}");
            None
        }
    }
}

fn usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "expected --resident, --with-tray or --probe-installed",
    )
}
