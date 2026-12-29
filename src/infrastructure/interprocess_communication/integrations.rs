use std::io;

use domain::{
    BuildIdentity,
    integrations::{Change, ClientConnection, IntegrationSettings, McpAuthentication, Permissions},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio_util::codec::FramedRead;

use crate::{
    Socket, bounded, local_connect, next_frame, validate_endpoint,
    wire::{FrameCodec, WireIdentity, invalid},
};

const LIMIT: usize = 65_536;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeActivity {
    pub connected: bool,
    pub last_connected: Option<u64>,
}

#[derive(Clone)]
pub struct IntegrationClient {
    endpoint: String,
    identity: BuildIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminState {
    #[cfg(windows)]
    pub phones: Vec<PhoneDevice>,
    pub settings: IntegrationSettings,
    pub addresses: Vec<String>,
    pub home_assistant_ready: bool,
    pub home_assistant_activity: std::collections::BTreeMap<String, HomeActivity>,
    pub mcp_ready: bool,
    pub mcp_authority: Option<String>,
}

pub struct AdminReply {
    pub state: AdminState,
    pub error: Option<String>,
    pub issued_credential: Option<String>,
}

pub struct PairingLease {
    _connection: Socket,
}

impl IntegrationClient {
    /// # Errors
    /// Rejects invalid session endpoints.
    pub fn from_session(endpoint: &str, identity: BuildIdentity) -> io::Result<Self> {
        let endpoint = format!("{endpoint}.Integration.v1");
        validate_endpoint(&endpoint)?;
        Ok(Self { endpoint, identity })
    }

    /// # Errors
    /// Reports transport failures, timeouts and incompatible replies.
    pub async fn read(&self) -> io::Result<AdminReply> {
        self.request(WireRequest::Read).await
    }

    /// # Errors
    /// Reports a failed connection or subscription request.
    pub async fn subscribe(&self) -> io::Result<Subscription> {
        let frames = bounded(self.send(WireRequest::Watch)).await?;
        Ok(Subscription {
            frames,
            identity: self.identity.clone(),
        })
    }

    /// # Errors
    /// Reports transport failures, timeouts and incompatible replies.
    #[cfg(windows)]
    pub async fn phone_change(&self, change: PhoneChange) -> io::Result<AdminReply> {
        self.request(WireRequest::PhoneChange(change)).await
    }

    /// # Errors
    /// Reports transport failures, timeouts and incompatible replies.
    pub async fn change(&self, change: Change) -> io::Result<AdminReply> {
        self.request(WireRequest::Change(ChangeDto(change))).await
    }

    /// # Errors
    /// Reports transport failures, timeouts and incompatible replies.
    pub async fn pairing_code(&self) -> io::Result<AdminReply> {
        self.request(WireRequest::PairingCode).await
    }

    /// # Errors
    /// Reports connection failures and rejected pairing leases.
    pub async fn pairing_lease(&self) -> io::Result<PairingLease> {
        let mut frames = bounded(self.send(WireRequest::HoldPairing)).await?;
        let reply = bounded(receive(&mut frames, &self.identity)).await?;
        if let Some(error) = reply.error {
            return Err(io::Error::other(error));
        }
        Ok(PairingLease {
            _connection: frames.into_inner(),
        })
    }

    async fn request(&self, request: WireRequest) -> io::Result<AdminReply> {
        bounded(async {
            let mut frames = self.send(request).await?;
            receive(&mut frames, &self.identity).await
        })
        .await
    }

    async fn send(&self, request: WireRequest) -> io::Result<FramedRead<Socket, FrameCodec>> {
        let mut message = serde_json::to_value(request).map_err(invalid)?;
        stamp(&mut message, &self.identity);
        let mut bytes = serde_json::to_vec(&message).map_err(invalid)?;
        bytes.push(b'\n');
        if bytes.len() > LIMIT {
            return Err(invalid("integration request exceeds frame limit"));
        }
        let mut socket = local_connect(&self.endpoint).await?;
        socket.write_all(&bytes).await?;
        Ok(FramedRead::new(socket, FrameCodec(LIMIT)))
    }
}

pub struct Subscription {
    frames: FramedRead<Socket, FrameCodec>,
    identity: BuildIdentity,
}

impl Subscription {
    /// # Errors
    /// Reports disconnection, malformed frames or incompatible replies.
    pub async fn changed(&mut self) -> io::Result<AdminReply> {
        receive(&mut self.frames, &self.identity).await
    }
}

fn stamp(message: &mut Value, identity: &BuildIdentity) {
    message["schema"] = json!(1);
    message["version"] = json!(identity.version);
    message["build"] = json!(identity.build);
}

async fn receive(
    frames: &mut FramedRead<Socket, FrameCodec>,
    identity: &BuildIdentity,
) -> io::Result<AdminReply> {
    let reply: Envelope<WireReply> =
        serde_json::from_str(&next_frame(frames).await?).map_err(invalid)?;
    let reply = reply.validate(identity)?;
    Ok(AdminReply {
        state: reply.state,
        error: reply.error,
        issued_credential: reply.issued_credential,
    })
}

#[derive(Deserialize)]
struct Envelope<T> {
    schema: u8,
    #[serde(flatten)]
    identity: WireIdentity,
    #[serde(flatten)]
    body: T,
}

impl<T> Envelope<T> {
    fn validate(self, expected: &BuildIdentity) -> io::Result<T> {
        if self.schema != 1 || !self.identity.matches(expected) {
            return Err(invalid("incompatible integration components"));
        }
        Ok(self.body)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", content = "value", rename_all = "camelCase")]
enum WireRequest {
    Read,
    Watch,
    Change(ChangeDto),
    HoldPairing,
    #[cfg(windows)]
    PhoneChange(PhoneChange),
    #[cfg(windows)]
    Phone {
        address: std::net::Ipv4Addr,
        grants: PhoneGrants,
        pairing: PhoneMethod,
    },
    PairingCode,
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct ChangeDto(#[serde(with = "WireChange")] Change);

#[derive(Serialize, Deserialize)]
#[serde(remote = "Change", rename_all = "camelCase")]
enum WireChange {
    EnableHomeAssistant(bool),
    HomeAssistantPort(u16),
    HomeAssistantPermissions(#[serde(with = "WirePermissions")] Permissions),
    EditHomeAssistantConnection(#[serde(with = "WireConnection")] ClientConnection),
    DeleteHomeAssistantConnection(String),
    EnableMcp(bool),
    McpPort(u16),
    McpLan(bool),
    McpAnonymous(bool),
    CreateMcpConnection(String),
    EditMcpConnection(#[serde(with = "WireConnection")] ClientConnection),
    RotateMcpConnection(String),
    DeleteMcpConnection(String),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireReply {
    #[serde(with = "WireState")]
    state: AdminState,
    error: Option<String>,
    issued_credential: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AdminState", rename_all = "camelCase")]
struct WireState {
    #[cfg(windows)]
    phones: Vec<PhoneDevice>,
    #[serde(with = "WireSettings")]
    settings: IntegrationSettings,
    addresses: Vec<String>,
    home_assistant_ready: bool,
    home_assistant_activity: std::collections::BTreeMap<String, HomeActivity>,
    mcp_ready: bool,
    mcp_authority: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "IntegrationSettings", rename_all = "camelCase")]
struct WireSettings {
    home_assistant_enabled: bool,
    home_assistant_port: u16,
    #[serde(with = "WirePermissions")]
    home_assistant_permissions: Permissions,
    #[serde(with = "connections")]
    home_assistant_connections: Vec<ClientConnection>,
    mcp_enabled: bool,
    mcp_port: u16,
    mcp_lan: bool,
    #[serde(rename = "mcpAnonymous", with = "authentication")]
    mcp_authentication: McpAuthentication,
    #[serde(with = "connections")]
    mcp_connections: Vec<ClientConnection>,
}

mod authentication {
    use super::{Deserialize, McpAuthentication};
    /// # Errors
    /// Propagates serializer errors.
    pub fn serialize<S: serde::Serializer>(
        mode: &McpAuthentication,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(mode.anonymous())
    }
    /// # Errors
    /// Rejects malformed integration data.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<McpAuthentication, D::Error> {
        bool::deserialize(deserializer).map(McpAuthentication::from_anonymous)
    }
}

mod connections {
    use super::{ClientConnection, Deserialize, Serialize, WireConnection};

    #[derive(Serialize, Deserialize)]
    #[serde(transparent)]
    struct Connection(#[serde(with = "WireConnection")] ClientConnection);

    /// # Errors
    /// Propagates serializer errors.
    pub fn serialize<S: serde::Serializer>(
        connections: &[ClientConnection],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        connections
            .iter()
            .cloned()
            .map(Connection)
            .collect::<Vec<_>>()
            .serialize(serializer)
    }

    /// # Errors
    /// Rejects malformed integration data.
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<ClientConnection>, D::Error> {
        Vec::<Connection>::deserialize(deserializer)
            .map(|items| items.into_iter().map(|item| item.0).collect())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ClientConnection")]
struct WireConnection {
    id: String,
    name: String,
    #[serde(with = "WirePermissions")]
    permissions: Permissions,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Permissions")]
struct WirePermissions {
    read: bool,
    lock: bool,
    shutdown: bool,
    devices: u8,
}

#[cfg(any(windows, target_os = "linux"))]
mod host;
#[cfg(windows)]
mod phone;
#[cfg(windows)]
pub use phone::{
    PhoneChange, PhoneControls, PhoneDevice, PhoneEvent, PhoneGrants, PhoneLease, PhoneMethod,
    PhoneRequest,
};

#[cfg(any(windows, target_os = "linux"))]
pub use host::{AdminJob, AdminOperation, IntegrationServer, PairingGate, PairingState};
#[test]
fn anonymous_flag_round_trips() {
    #[derive(Serialize, Deserialize)]
    struct Settings(#[serde(with = "WireSettings")] IntegrationSettings);
    for anonymous in [false, true] {
        let mode = McpAuthentication::from_anonymous(anonymous);
        let settings = IntegrationSettings {
            mcp_authentication: mode,
            ..IntegrationSettings::default()
        };
        let value = serde_json::to_value(Settings(settings.clone())).unwrap();
        assert_eq!(value["mcpAnonymous"], anonymous);
        assert!(value.get("mcpAuthentication").is_none());
        assert_eq!(
            serde_json::from_value::<Settings>(value).unwrap().0,
            settings
        );
    }
}
