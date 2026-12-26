use crate::integration_settings::{self as config, Settings};
use ::application::session::remote_requests::{Completion, RETENTION, Requests, Scope};
use application::session::{
    pairing::PairingWindow,
    remote_requests::{Admission, RequestKey, can_expire},
};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use domain::{
    BuildIdentity, DeviceSnapshot,
    controls::{Control, Outcome},
    integrations::Permissions,
};
use interprocess_communication::{
    controls::{ControlJob, dispatch_guarded},
    integrations::PairingGate,
    preference_server::PreferencePublication,
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::device_identity::Device;
use crate::integration_command::{IntegrationMutation, IntegrationUpdate};

use super::{
    interfaces::Link,
    projection::{self, Projection},
};

type Replies = watch::Receiver<Completion>;
type Reservation = Admission<Replies, watch::Sender<Completion>>;

#[derive(Clone)]
pub struct Gateway {
    pub build: BuildIdentity,
    pub device: Arc<Device>,
    pub gate: PairingGate,
    pub settings: watch::Receiver<Arc<Settings>>,
    pub projected: watch::Receiver<Projection>,
    pub devices: watch::Receiver<DeviceSnapshot>,
    pub preferences: watch::Receiver<PreferencePublication>,
    pub nfc: Option<watch::Receiver<Option<bool>>>,
    pub homes: super::presence::Homes,
    pub links: watch::Receiver<Vec<Link>>,
    epoch: String,
    commands: mpsc::Sender<ControlJob>,
    updates: mpsc::Sender<IntegrationUpdate>,
    invalidate: mpsc::Sender<()>,
    pairing: Arc<Mutex<PairingWindow>>,
    requests: Arc<Requests<Replies>>,
}

#[derive(Clone, Copy)]
pub struct Peer {
    pub remote: SocketAddr,
    pub local: SocketAddr,
}

#[derive(Clone)]
pub enum Caller {
    HomeAssistant { digest: String, peer: Peer },
    Mcp { digest: String, peer: Peer },
    Anonymous(Peer),
}

pub(super) enum HomeAssistantAuthError {
    InvalidCredential,
    Unavailable,
}

impl Caller {
    fn request(&self, session: Option<&str>, id: String) -> Result<RequestKey, Outcome> {
        let scope = match self {
            Self::HomeAssistant { digest, .. } => Scope {
                credential: digest.clone(),
                namespace: "home-assistant".into(),
            },
            Self::Mcp { digest, .. } => Scope {
                credential: digest.clone(),
                namespace: format!("mcp:{}", session.ok_or(Outcome::Denied)?),
            },
            Self::Anonymous(_) => return Err(Outcome::Denied),
        };
        scope.request(id)
    }
}

pub struct Setup {
    pub build: BuildIdentity,
    pub device: Device,
    pub gate: PairingGate,
    pub settings: watch::Receiver<Arc<Settings>>,
    pub projected: watch::Receiver<Projection>,
    pub devices: watch::Receiver<DeviceSnapshot>,
    pub preferences: watch::Receiver<PreferencePublication>,
    pub nfc: Option<watch::Receiver<Option<bool>>>,
    pub links: watch::Receiver<Vec<Link>>,
    pub commands: mpsc::Sender<ControlJob>,
    pub updates: mpsc::Sender<IntegrationUpdate>,
    pub invalidate: mpsc::Sender<()>,
}

impl Gateway {
    pub fn new(setup: Setup) -> io::Result<Self> {
        Ok(Self {
            build: setup.build,
            device: Arc::new(setup.device),
            gate: setup.gate,
            settings: setup.settings,
            projected: setup.projected,
            devices: setup.devices,
            preferences: setup.preferences,
            nfc: setup.nfc,
            homes: super::presence::Homes::default(),
            links: setup.links,
            epoch: crate::entropy::credential()?,
            commands: setup.commands,
            updates: setup.updates,
            invalidate: setup.invalidate,
            pairing: Arc::default(),
            requests: Arc::default(),
        })
    }

    pub fn view(&self, permissions: Permissions) -> Value {
        projection::state(
            &self.epoch,
            &self.projected.borrow(),
            &self.devices.borrow(),
            permissions,
        )
    }

    pub fn home_assistant_view(&self, permissions: Permissions) -> Value {
        let projected = self.projected.borrow();
        let devices = self.devices.borrow();
        let view = projection::View {
            observed: &projected,
            devices: &devices,
            access: permissions,
        };
        let presence = self.nfc.as_ref().and_then(|presence| *presence.borrow());
        view.home_assistant(&self.epoch, &self.preferences.borrow(), presence)
    }

    pub fn grant(&self, caller: &Caller) -> Option<Permissions> {
        let current = self.settings.borrow();
        let mcp = &current.mcp;
        match caller {
            Caller::HomeAssistant { digest, peer } => {
                home_assistant_access(&current.home_assistant, digest, *peer).ok()
            }
            Caller::Mcp { digest, peer }
                if !mcp.anonymous && self.mcp_origin(*peer, mcp.port, mcp.lan) =>
            {
                mcp.accesses(digest)
            }
            Caller::Anonymous(peer) => self.anonymous(*peer, mcp),
            Caller::Mcp { .. } => None,
        }
    }

    fn anonymous(&self, peer: Peer, mcp: &config::Listener) -> Option<Permissions> {
        let local =
            mcp.enabled && mcp.anonymous && !mcp.lan && self.mcp_origin(peer, mcp.port, false);
        local.then_some(Permissions {
            read: true,
            ..Permissions::default()
        })
    }

    pub(super) fn authenticate_home_assistant(
        &self,
        token: &str,
        peer: Peer,
    ) -> Result<Caller, HomeAssistantAuthError> {
        let current = self.settings.borrow();
        let digest = config::token_digest(token).unwrap_or_default();
        home_assistant_access(&current.home_assistant, &digest, peer)?;
        Ok(Caller::HomeAssistant { digest, peer })
    }

    pub fn mcp_origin(&self, peer: Peer, port: u16, lan: bool) -> bool {
        if peer.local.port() != port {
            return false;
        }
        if peer.local.ip().is_loopback() {
            return peer.remote.ip().is_loopback();
        }
        matches!(peer.local.ip(), IpAddr::V4(local)
            if lan && self.links.borrow().iter().any(|link| link.ip == local))
    }

    fn permits(&self, caller: &Caller, command: &Control) -> bool {
        self.grant(caller).is_some_and(|access| {
            let current = self.preferences.borrow();
            domain::remote_control_policy::permits_control(
                access,
                matches!(caller, Caller::HomeAssistant { .. }),
                command,
                &current.catalog,
                &current.presets,
            )
        })
    }

    pub async fn control(
        &self,
        caller: Caller,
        session: Option<String>,
        id: String,
        command: Control,
    ) -> Outcome {
        let preset_revision = matches!(command, Control::Preset { .. })
            .then(|| self.preferences.borrow().snapshot.revision);
        if !self.permits(&caller, &command) {
            return Outcome::Denied;
        }
        let mut admission = match self.reserve(&caller, session.as_deref(), id, &command) {
            Ok(reservation) => reservation,
            Err(outcome) => return outcome,
        };
        if let Some(complete) = admission.complete {
            self.dispatch(caller.clone(), command.clone(), preset_revision, complete);
        }
        let outcome = wait(&mut admission.result).await;
        if self.permits(&caller, &command) {
            outcome
        } else {
            Outcome::Denied
        }
    }

    fn reserve(
        &self,
        caller: &Caller,
        session: Option<&str>,
        id: String,
        command: &Control,
    ) -> Result<Reservation, Outcome> {
        let key = caller.request(session, id)?;
        let settings = self.settings.borrow();
        self.requests.retain_credentials(
            |digest| {
                settings.home_assistant.accesses(digest).is_some()
                    || settings.mcp.accesses(digest).is_some()
            },
            |reply| {
                reply
                    .borrow()
                    .is_some_and(|(_, outcome)| can_expire(outcome))
            },
        )?;
        self.requests
            .admit(key, command, expired, || watch::channel(None))
    }

    fn dispatch(
        &self,
        caller: Caller,
        command: Control,
        preset_revision: Option<u64>,
        complete: watch::Sender<Completion>,
    ) {
        let gateway = self.clone();
        tokio::spawn(async move {
            let result = gateway.execute(caller, command, preset_revision).await;
            complete.send_replace(Some((Instant::now(), result)));
        });
    }

    async fn execute(
        &self,
        caller: Caller,
        command: Control,
        preset_revision: Option<u64>,
    ) -> Outcome {
        let guard = self.clone();
        let queued = command.clone();
        let result = dispatch_guarded(command, &self.commands, move || {
            guard.permits(&caller, &queued)
                && preset_revision
                    .is_none_or(|revision| guard.preferences.borrow().snapshot.revision == revision)
        })
        .await;
        if matches!(
            result,
            Outcome::Confirmed | Outcome::Accepted | Outcome::Unconfirmed | Outcome::Unknown
        ) {
            let _ = self.invalidate.try_send(());
        }
        result
    }

    pub async fn change(
        &self,
        mutation: IntegrationMutation,
    ) -> Result<Option<String>, &'static str> {
        let (completed, wait) = oneshot::channel();
        self.updates
            .try_send(IntegrationUpdate {
                mutation,
                completed,
            })
            .map_err(|_| "busy")?;
        wait.await.map_err(|_| "settings-unavailable")?
    }

    pub fn fingerprint(&self, fingerprint: Option<String>) {
        if let Ok(mut window) = self.pairing.lock() {
            window.set_fingerprint(fingerprint);
        }
    }

    pub fn issue_pairing_code(&self) -> Result<String, &'static str> {
        if self.settings.borrow().home_assistant.tokens.len()
            >= domain::integrations::MAX_HOME_ASSISTANTS
        {
            return Err("home-limit");
        }
        if !self.settings.borrow().home_assistant.enabled {
            return Err("pairing-closed");
        }
        let ticket = self.gate.ticket().ok_or("pairing-closed")?;
        let (secret, fingerprint) = self.pairing.lock().map_err(|_| "pairing-closed")?.issue(
            ticket,
            &crate::entropy::OsEntropy,
            Instant::now(),
        )?;
        Ok(format!("pcm2.{secret}.{fingerprint}"))
    }

    fn consume_ticket(&self, observed: &str) -> Option<u64> {
        if !self.settings.borrow().home_assistant.enabled {
            return None;
        }
        let ticket = self.gate.ticket()?;
        let mut pairing = self.pairing.lock().ok()?;
        pairing
            .consume(ticket, observed, Instant::now())
            .then_some(ticket)
    }

    pub async fn pair(&self, observed: &str) -> Option<String> {
        let ticket = self.consume_ticket(observed)?;
        let secret = crate::entropy::credential().ok()?;
        let digest = config::token_digest(&secret)?;
        self.change(IntegrationMutation::HomeAssistantToken {
            digest,
            gate: self.gate.clone(),
            ticket,
        })
        .await
        .ok()?;
        Some(secret)
    }

    pub fn identity(&self, kind: &str, peer: Peer) -> Value {
        let mac = self
            .links
            .borrow()
            .iter()
            .find(|item| peer.local.ip() == item.ip)
            .and_then(|item| item.mac_text());
        json!({
            "type": kind, "protocol": 1, "device_id": self.device.id,
            "name": self.device.name, "mac_address": mac,
            "model": self.devices.borrow().profile.as_ref().map(|profile| profile.model.as_str()).filter(|model| !model.trim().is_empty()),
        })
    }
}

fn home_assistant_access(
    settings: &config::Listener,
    digest: &str,
    peer: Peer,
) -> Result<Permissions, HomeAssistantAuthError> {
    if !settings.enabled || settings.port != peer.local.port() {
        return Err(HomeAssistantAuthError::Unavailable);
    }
    settings
        .accesses(digest)
        .filter(|grant| grant.read)
        .ok_or(HomeAssistantAuthError::InvalidCredential)
}

fn expired(reply: &Replies) -> bool {
    reply
        .borrow()
        .is_some_and(|(time, outcome)| can_expire(outcome) && time.elapsed() >= RETENTION)
}

async fn wait(reply: &mut Replies) -> Outcome {
    match tokio::time::timeout(Duration::from_secs(30), reply.wait_for(Option::is_some)).await {
        Ok(Ok(result)) => result.map_or(Outcome::Unknown, |(_, outcome)| outcome),
        Ok(Err(_)) => Outcome::Unknown,
        Err(_) => Outcome::Busy,
    }
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
