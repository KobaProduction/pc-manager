use std::{
    io,
    time::{Duration, Instant},
};

use axum::{
    Extension, Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket, close_code},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use domain::controls::{Control, Outcome};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{task::JoinSet, time::timeout};

use super::{
    gateway::{Caller, Gateway, HomeAssistantAuthError, Peer},
    projection,
};

const MAX_FRAME: usize = 64 * 1024;
const AUTH_DEADLINE: Duration = Duration::from_secs(5);
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
const PRESET_DEADLINE: Duration = Duration::from_secs(45);

pub fn router(gateway: Gateway) -> Router {
    Router::new()
        .route("/pc-manager/v1", get(controls))
        .route("/pc-manager/v1/pair", get(pairing))
        .with_state(gateway)
}

async fn controls(
    State(gateway): State<Gateway>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade_connection(gateway, peer, &headers, upgrade, Endpoint::Control)
}

async fn pairing(
    State(gateway): State<Gateway>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade_connection(gateway, peer, &headers, upgrade, Endpoint::Pairing)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Endpoint {
    Pairing,
    Control,
}

fn upgrade_connection(
    gateway: Gateway,
    peer: Peer,
    headers: &HeaderMap,
    upgrade: WebSocketUpgrade,
    endpoint: Endpoint,
) -> Response {
    if headers.contains_key("Origin")
        || !gateway.settings.borrow().home_assistant.enabled
        || (endpoint == Endpoint::Pairing && !gateway.gate.open())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(slot) = gateway.homes.acquire() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    upgrade
        .max_frame_size(MAX_FRAME)
        .max_message_size(MAX_FRAME)
        .write_buffer_size(8 * 1024)
        .max_write_buffer_size(MAX_FRAME * 2)
        .on_upgrade(move |socket| handle(socket, gateway, peer, endpoint, slot))
}

async fn handle(
    mut socket: WebSocket,
    gateway: Gateway,
    peer: Peer,
    endpoint: Endpoint,
    _slot: tokio::sync::OwnedSemaphorePermit,
) {
    let result = match endpoint {
        Endpoint::Pairing => pair_once(&mut socket, &gateway, peer).await,
        Endpoint::Control => control_connection(&mut socket, &gateway, peer).await,
    };
    if result.is_err() {
        close(&mut socket, endpoint).await;
    }
}

async fn close(socket: &mut WebSocket, endpoint: Endpoint) {
    let code = match endpoint {
        Endpoint::Pairing => close_code::POLICY,
        Endpoint::Control => close_code::ERROR,
    };
    let close = CloseFrame {
        code,
        reason: "Connection interrupted".into(),
    };
    let _ = timeout(
        Duration::from_secs(1),
        socket.send(Message::Close(Some(close))),
    )
    .await;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairRequest {
    #[serde(rename = "type")]
    kind: String,
    protocol: u8,
    device_id: String,
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthRequest {
    #[serde(rename = "type")]
    kind: String,
    protocol: u8,
    token: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Subscribe {
        id: String,
        instance: Option<String>,
    },
    Command {
        id: String,
        command: Command,
    },
    Ping {
        id: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    action: String,
    parameters: Value,
}

async fn pair_once(socket: &mut WebSocket, gateway: &Gateway, peer: Peer) -> io::Result<()> {
    let pair: PairRequest = timeout(AUTH_DEADLINE, read(socket)).await??;
    if pair.kind != "pair"
        || pair.protocol != 1
        || (!pair.device_id.is_empty() && pair.device_id != gateway.device.id)
    {
        return Err(rejected());
    }
    let token = timeout(AUTH_DEADLINE, gateway.pair(&pair.code))
        .await?
        .ok_or_else(rejected)?;
    let mut reply = gateway.identity("pair_ok", peer);
    reply["token"] = json!(token);
    send(socket, reply).await
}

async fn control_connection(
    socket: &mut WebSocket,
    gateway: &Gateway,
    peer: Peer,
) -> io::Result<()> {
    let auth = read_auth(socket).await?;
    let caller = match gateway.authenticate_home_assistant(&auth.token, peer) {
        Ok(caller) => caller,
        Err(HomeAssistantAuthError::InvalidCredential) => {
            return send(socket, json!({"type": "auth_error", "status": "denied"})).await;
        }
        Err(HomeAssistantAuthError::Unavailable) => return Err(rejected()),
    };
    let (id, source) =
        subscribe(socket, gateway.identity("auth_ok", peer), peer.remote.ip()).await?;
    let mut stream = Stream::new(gateway, caller, peer.local.port());
    stream.publish(socket, Some(id)).await?;
    let _active = gateway.home_subscription(&stream.caller, source).await?;
    stream.follow(socket).await
}

async fn read_auth(socket: &mut WebSocket) -> io::Result<AuthRequest> {
    let auth: AuthRequest = timeout(AUTH_DEADLINE, read(socket)).await??;
    if auth.kind != "auth" || auth.protocol != 1 {
        return Err(rejected());
    }
    Ok(auth)
}

async fn subscribe(
    socket: &mut WebSocket,
    mut identity: Value,
    address: std::net::IpAddr,
) -> io::Result<(String, String)> {
    identity["accepts_instance"] = json!(true);
    send(socket, identity).await?;
    let Request::Subscribe { id, instance } =
        timeout(AUTH_DEADLINE, read::<Request>(socket)).await??
    else {
        return Err(rejected());
    };
    if !valid_id(&id) {
        return Err(rejected());
    }
    let source = instance
        .filter(|label| valid_label(label))
        .unwrap_or_else(|| address.to_string());
    Ok((id, source))
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.len() <= 256
        && !label.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

struct Stream<'a> {
    gateway: &'a Gateway,
    caller: Caller,
    port: u16,
    revision: u64,
    last_frame: Option<Value>,
    period: Instant,
    requests: u8,
    command: JoinSet<Outcome>,
    in_flight: Option<(String, Control)>,
}

impl<'a> Stream<'a> {
    fn new(gateway: &'a Gateway, caller: Caller, port: u16) -> Self {
        Self {
            gateway,
            caller,
            port,
            revision: 0,
            last_frame: None,
            period: Instant::now(),
            requests: 0,
            command: JoinSet::new(),
            in_flight: None,
        }
    }

    fn current_frame(&self) -> io::Result<Value> {
        if self.gateway.settings.borrow().home_assistant.port != self.port {
            return Err(rejected());
        }
        let access = self
            .gateway
            .grant(&self.caller)
            .filter(|grant| grant.read)
            .ok_or_else(rejected)?;
        Ok(self.gateway.home_assistant_view(access))
    }

    async fn publish(&mut self, socket: &mut WebSocket, initial: Option<String>) -> io::Result<()> {
        let mut frame = self.current_frame()?;
        frame["revision"] = Value::Null;
        if initial.is_none() && self.last_frame.as_ref() == Some(&frame) {
            return Ok(());
        }
        self.last_frame = Some(frame.clone());
        frame["revision"] = json!(self.revision);
        if let Some(id) = initial {
            frame["id"] = json!(id);
        }
        self.revision = self
            .revision
            .saturating_add(1)
            .min(i64::MAX.cast_unsigned());
        send(socket, frame).await
    }

    async fn follow(&mut self, socket: &mut WebSocket) -> io::Result<()> {
        let mut updates = self.gateway.clone();
        loop {
            tokio::select! {
                event = read::<Request>(socket) => self.receive(socket,event?).await?,
                result = self.command.join_next(), if !self.command.is_empty() => {
                    if let (Some(result),Some((id,_)))=(result,self.in_flight.take()){
                        send_result(socket,&id,result.map_err(io::Error::other)?).await?;
                    }
                }
                update=changes(&mut updates)=>{
                    update?;
                    self.publish(socket,None).await?;
                }
            }
        }
    }

    fn count_request(&mut self) -> io::Result<()> {
        if self.period.elapsed() >= Duration::from_secs(1) {
            self.period = Instant::now();
            self.requests = 0;
        }
        self.requests += 1;
        if self.requests > 10 {
            return Err(rejected());
        }
        Ok(())
    }

    async fn receive(&mut self, socket: &mut WebSocket, request: Request) -> io::Result<()> {
        self.count_request()?;
        match request {
            Request::Ping { id } if valid_id(&id) => {
                send(socket, json!({"type": "pong", "id": id})).await
            }
            Request::Subscribe { id, .. } if valid_id(&id) => self.publish(socket, Some(id)).await,
            Request::Command { id, command } if valid_id(&id) => {
                self.command(socket, id, command).await
            }
            _ => Err(rejected()),
        }
    }

    async fn command(
        &mut self,
        socket: &mut WebSocket,
        id: String,
        command: Command,
    ) -> io::Result<()> {
        let Some(control) =
            projection::home_assistant_command(&command.action, &command.parameters)
        else {
            return send_result(socket, &id, Outcome::Invalid).await;
        };
        if let Some((running_id, running_control)) = &self.in_flight {
            if &id == running_id {
                return same_command(&control, running_control);
            }
            return send_result(socket, &id, Outcome::Busy).await;
        }
        self.schedule(id, control);
        Ok(())
    }

    fn schedule(&mut self, id: String, control: Control) {
        let deadline = if matches!(control, Control::Preset { .. }) {
            PRESET_DEADLINE
        } else {
            REQUEST_DEADLINE
        };
        let gateway = self.gateway.clone();
        let caller = self.caller.clone();
        self.in_flight = Some((id.clone(), control.clone()));
        // Keep state and liveness frames flowing while native work finishes.
        self.command.spawn(async move {
            timeout(deadline, gateway.control(caller, None, id, control))
                .await
                .unwrap_or(Outcome::Unknown)
        });
    }
}

fn same_command(requested: &Control, running: &Control) -> io::Result<()> {
    if requested == running {
        Ok(())
    } else {
        Err(rejected())
    }
}

async fn changes(gateway: &mut Gateway) -> io::Result<()> {
    let nfc = async {
        match &mut gateway.nfc {
            Some(presence) => presence.changed().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        result=gateway.settings.changed()=>result,
        result=gateway.devices.changed()=>result,
        result=gateway.projected.changed()=>result,
        result=gateway.preferences.changed()=>result,
        result=nfc=>result,
    }
    .map_err(io::Error::other)
}

async fn send_result(socket: &mut WebSocket, id: &str, outcome: Outcome) -> io::Result<()> {
    send(
        socket,
        json!({
            "type": "result", "id": id, "status": projection::outcome(outcome), "operation_id": id,
        }),
    )
    .await
}

async fn read<T: serde::de::DeserializeOwned>(socket: &mut WebSocket) -> io::Result<T> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Text(message))) if message.len() <= MAX_FRAME => {
                return serde_json::from_str(message.as_str()).map_err(io::Error::other);
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
            _ => return Err(rejected()),
        }
    }
}

async fn send(socket: &mut WebSocket, frame: Value) -> io::Result<()> {
    let formatted = serde_json::to_string(&frame).map_err(io::Error::other)?;
    if formatted.len() > MAX_FRAME {
        return Err(rejected());
    }
    timeout(
        Duration::from_secs(3),
        socket.send(Message::Text(formatted.into())),
    )
    .await?
    .map_err(io::Error::other)
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn rejected() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "rejected Home Assistant connection",
    )
}
