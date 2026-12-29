use crate::integration_settings as config;
#[path = "../../../interface_adapters/session/discovery.rs"]
mod discovery;
#[path = "../../../interface_adapters/session/gateway.rs"]
mod gateway;
#[cfg(windows)]
#[path = "../../../infrastructure/session/interfaces.rs"]
mod interfaces;
#[cfg(target_os = "linux")]
#[path = "../../../infrastructure/session/linux_interfaces.rs"]
mod interfaces;
#[path = "../../../infrastructure/session/link.rs"]
mod link;
#[path = "../../../interface_adapters/session/listener.rs"]
mod listener;
#[path = "../../../interface_adapters/session/mcp.rs"]
mod mcp;
#[path = "../../../infrastructure/session/mdns.rs"]
mod mdns;
#[path = "../../../interface_adapters/session/remote_projection.rs"]
pub(crate) mod projection;
#[path = "../../../infrastructure/session/tls.rs"]
mod tls;

mod network;
#[cfg(windows)]
#[path = "../../../interface_adapters/session/phone.rs"]
mod phone;
#[cfg(windows)]
#[path = "../../../infrastructure/session/phone_desktop.rs"]
mod phone_desktop;
#[cfg(windows)]
#[path = "../../../infrastructure/session/phone_store.rs"]
mod phone_store;
#[path = "../../../interface_adapters/session/home_presence.rs"]
mod presence;
#[path = "../../../interface_adapters/session/websocket.rs"]
mod websocket;

use self::{
    config::Settings,
    gateway::{Gateway, Setup},
};
use crate::integration_command::IntegrationUpdate;
use domain::{BuildIdentity, DeviceSnapshot};
use interprocess_communication::{
    controls::ControlJob,
    integrations::{
        AdminJob, AdminOperation, AdminReply, AdminState, IntegrationServer, PairingGate,
    },
    preference_server::PreferencePublication,
};
use std::{io, path::PathBuf, sync::Arc};
use tokio::sync::{mpsc, watch};

pub struct Host {
    #[cfg(windows)]
    phone_tag: Option<mdns::Selector>,
    gateway: Gateway,
    server: IntegrationServer,
    jobs: mpsc::Receiver<AdminJob>,
    public: watch::Sender<Arc<AdminState>>,
    links: watch::Sender<Vec<interfaces::Link>>,
    directory: PathBuf,
}

pub struct Binding {
    #[cfg(windows)]
    pub phone_tag: Option<mdns::Selector>,
    pub endpoint: String,
    pub directory: PathBuf,
    pub identity: BuildIdentity,
    pub settings: watch::Receiver<Arc<Settings>>,
    pub devices: watch::Receiver<DeviceSnapshot>,
    pub projected: watch::Receiver<projection::Projection>,
    pub preferences: watch::Receiver<PreferencePublication>,
    pub nfc: Option<watch::Receiver<Option<bool>>>,
    pub invalidate: mpsc::Sender<()>,
    pub commands: mpsc::Sender<ControlJob>,
    pub updates: mpsc::Sender<IntegrationUpdate>,
}

impl Binding {
    fn gateway(
        self,
        gate: PairingGate,
        interfaces: watch::Receiver<Vec<interfaces::Link>>,
    ) -> io::Result<Gateway> {
        Gateway::new(Setup {
            build: self.identity,
            device: crate::device_identity::Device::from_machine()?,
            gate,
            settings: self.settings,
            projected: self.projected,
            preferences: self.preferences,
            nfc: self.nfc,
            devices: self.devices,
            links: interfaces,
            commands: self.commands,
            updates: self.updates,
            invalidate: self.invalidate,
        })
    }

    fn initial(&self) -> Arc<AdminState> {
        Arc::new(AdminState {
            settings: self.settings.borrow().public(),
            addresses: Vec::new(),
            #[cfg(windows)]
            phones: Vec::new(),
            home_assistant_ready: false,
            home_assistant_activity: std::collections::BTreeMap::new(),
            mcp_ready: false,
            mcp_authority: None,
        })
    }
}

impl Host {
    pub fn bind(input: Binding) -> io::Result<Self> {
        let (links, interfaces) = watch::channel(Vec::new());
        let gate = PairingGate::default();
        let (jobs, commands) = mpsc::channel(8);
        let (public, state) = watch::channel(input.initial());
        let server = input.admin_server(state, gate.clone(), jobs)?;
        let directory = input.directory.clone();
        #[cfg(windows)]
        let phone_tag = input.phone_tag.clone();
        Ok(Self {
            #[cfg(windows)]
            phone_tag,
            gateway: input.gateway(gate, interfaces)?,
            server,
            jobs: commands,
            public,
            links,
            directory,
        })
    }

    #[cfg(windows)]
    async fn phone_hub(&self) -> phone::Hub {
        phone::Hub::new(
            self.directory.clone(),
            self.public.clone(),
            self.gateway.device.clone(),
            self.phone_tag.clone(),
        )
        .await
    }
    pub async fn run(self) -> io::Result<()> {
        #[cfg(windows)]
        let phones = self.phone_hub().await;
        #[cfg(windows)]
        let _resume = phones.listen(self.links.subscribe());
        let admin = admin(
            self.gateway.clone(),
            self.public.subscribe(),
            self.jobs,
            #[cfg(windows)]
            phones,
        );
        tokio::try_join!(
            self.server.run(),
            admin,
            network::run(self.gateway, self.public, self.links, self.directory),
        )?;
        Ok(())
    }
}

async fn admin(
    gateway: Gateway,
    state: watch::Receiver<Arc<AdminState>>,
    mut jobs: mpsc::Receiver<AdminJob>,
    #[cfg(windows)] phones: phone::Hub,
) -> io::Result<()> {
    while let Some(job) = jobs.recv().await {
        if job.complete.is_closed() {
            continue;
        }
        let output = admin_operation(
            &gateway,
            job.op,
            #[cfg(windows)]
            &phones,
        )
        .await;
        let reply = admin_reply(&gateway, &state.borrow(), output);
        let _ = job.complete.send(reply);
    }
    Ok(())
}

async fn admin_operation(
    gateway: &Gateway,
    operation: AdminOperation,
    #[cfg(windows)] phones: &phone::Hub,
) -> Result<Option<String>, &'static str> {
    match operation {
        AdminOperation::Change(change) => {
            gateway
                .change(crate::integration_command::IntegrationMutation::Change(
                    change,
                ))
                .await
        }
        #[cfg(windows)]
        AdminOperation::Phone(request) => {
            phones.start(request);
            Ok(None)
        }
        #[cfg(windows)]
        AdminOperation::PhoneChange(change) => phones.change(change).await,
        AdminOperation::PairingCode => gateway.issue_pairing_code().map(Some),
    }
}
fn admin_reply(
    gateway: &Gateway,
    current: &AdminState,
    output: Result<Option<String>, &'static str>,
) -> AdminReply {
    let (issued_credential, error) = match output {
        Ok(value) => (value, None),
        Err(error) => (None, Some(error.to_owned())),
    };
    AdminReply {
        state: AdminState {
            settings: gateway.settings.borrow().public(),
            home_assistant_activity: gateway
                .homes
                .activity(&gateway.settings.borrow().home_assistant),
            ..current.clone()
        },
        error,
        issued_credential,
    }
}

impl Binding {
    fn admin_server(
        &self,
        state: watch::Receiver<Arc<AdminState>>,
        gate: PairingGate,
        jobs: mpsc::Sender<AdminJob>,
    ) -> io::Result<IntegrationServer> {
        IntegrationServer::bind(&self.endpoint, self.identity.clone(), state, gate, jobs)
    }
}
