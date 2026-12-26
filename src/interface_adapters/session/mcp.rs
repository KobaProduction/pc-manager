use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Extension, Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use domain::controls::Outcome;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use super::{
    config,
    gateway::{Caller, Gateway, Peer},
    projection,
};

const PROTOCOL: &str = "2025-11-25";
const SESSION: &str = "mcp-session-id";
use application::session::mcp_sessions::Sessions;
use domain::integrations::Permissions;
#[path = "mcp_tools.rs"]
mod tools;
use tools::{TOOLS, Tool};

#[derive(Clone)]
struct Server {
    gateway: Gateway,
    sessions: Arc<Mutex<Sessions>>,
}

enum Conversation {
    Anonymous,
    Initialize(String),
    Active(String),
}

impl Conversation {
    fn session(&self) -> Option<String> {
        match self {
            Self::Active(id) => Some(id.clone()),
            _ => None,
        }
    }
}

impl Server {
    fn conversation(
        &self,
        caller: &Caller,
        headers: &HeaderMap,
        initialize: bool,
    ) -> Result<Conversation, StatusCode> {
        match caller {
            Caller::Mcp { digest, .. } if initialize => {
                if headers.contains_key(SESSION) {
                    return Err(StatusCode::BAD_REQUEST);
                }
                Ok(Conversation::Initialize(digest.clone()))
            }
            Caller::Mcp { digest, .. } => self.resume(digest, headers),
            Caller::Anonymous(_) if !headers.contains_key(SESSION) => Ok(Conversation::Anonymous),
            _ => Err(StatusCode::NOT_FOUND),
        }
    }

    fn resume(&self, digest: &str, headers: &HeaderMap) -> Result<Conversation, StatusCode> {
        let id = single(headers, SESSION)
            .filter(|id| id.len() <= 128)
            .ok_or(StatusCode::BAD_REQUEST)?;
        let mut sessions = self.sessions.lock().map_err(|_| StatusCode::NOT_FOUND)?;
        if !sessions.resume(digest, id, Instant::now()) {
            return Err(StatusCode::NOT_FOUND);
        }
        Ok(Conversation::Active(id.to_owned()))
    }

    fn reply(
        &self,
        conversation: &Conversation,
        payload: Option<Value>,
    ) -> Result<Response, StatusCode> {
        let Some(payload) = payload else {
            return Ok(StatusCode::ACCEPTED.into_response());
        };
        if let Conversation::Initialize(digest) = conversation
            && payload.get("result").is_some()
        {
            let id = self
                .sessions
                .lock()
                .ok()
                .and_then(|mut sessions| {
                    sessions.open(digest, &crate::entropy::OsEntropy, Instant::now())
                })
                .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
            return Ok(([(SESSION, id)], Json(payload)).into_response());
        }
        Ok(Json(payload).into_response())
    }
}

pub fn router(gateway: Gateway) -> Router {
    Router::new()
        .route("/mcp", post(handle))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(Server {
            gateway,
            sessions: Arc::default(),
        })
}

async fn handle(
    State(server): State<Server>,
    Extension(peer): Extension<Peer>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let mut response = match request(&server, peer, &headers, &body).await {
        Ok(response) => response,
        Err(StatusCode::UNAUTHORIZED) => (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer realm=\"Koba PC Manager\"")],
        )
            .into_response(),
        Err(status) => status.into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn request(
    server: &Server,
    peer: Peer,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<Response, StatusCode> {
    let gateway = &server.gateway;
    if headers.contains_key(header::ORIGIN) || !valid_host(gateway, peer, headers) {
        return Err(StatusCode::FORBIDDEN);
    }
    let caller = caller(gateway, peer, headers).ok_or(StatusCode::UNAUTHORIZED)?;
    validate_media(headers)?;
    let Ok(rpc) = serde_json::from_slice::<Rpc>(body) else {
        return Ok(Json(error(&Value::Null, -32700, "Invalid JSON-RPC request")).into_response());
    };
    let init = rpc.method == "initialize";
    check_version(headers, init)?;
    let connection = server.conversation(&caller, headers, init)?;
    let payload = dispatch(gateway, caller, connection.session(), &rpc).await?;
    server.reply(&connection, payload)
}

fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

fn check_version(headers: &HeaderMap, initialize: bool) -> Result<(), StatusCode> {
    const VERSION: &str = "mcp-protocol-version";
    if (initialize && !headers.contains_key(VERSION)) || single(headers, VERSION) == Some(PROTOCOL)
    {
        return Ok(());
    }
    Err(StatusCode::BAD_REQUEST)
}

fn validate_media(headers: &HeaderMap) -> Result<(), StatusCode> {
    if headers.contains_key(header::CONTENT_ENCODING)
        || !single(headers, "content-type").is_some_and(json_type)
    {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let accepts = |kind| {
        headers
            .get_all(header::ACCEPT)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .any(|value| accepts_type(value, kind))
    };
    if !accepts("application/json") || !accepts("text/event-stream") {
        return Err(StatusCode::NOT_ACCEPTABLE);
    }
    Ok(())
}

fn valid_host(gateway: &Gateway, peer: Peer, headers: &HeaderMap) -> bool {
    let Some(host) = single(headers, "host") else {
        return false;
    };
    let config = gateway.settings.borrow();
    let port = config.mcp.port;
    if !gateway.mcp_origin(peer, port, config.mcp.lan) {
        return false;
    }
    if host.eq_ignore_ascii_case(&format!("localhost:{port}")) {
        return peer.remote.ip().is_loopback() && peer.local.ip().is_loopback();
    }
    let Some((ip, source_port)) = host.rsplit_once(':') else {
        return false;
    };
    let Ok(ip) = ip.parse::<Ipv4Addr>() else {
        return false;
    };
    source_port.parse::<u16>() == Ok(port) && peer.local.ip() == ip
}

fn caller(gateway: &Gateway, peer: Peer, headers: &HeaderMap) -> Option<Caller> {
    let count = headers.get_all(header::AUTHORIZATION).iter().count();
    let caller = if count == 0 {
        Caller::Anonymous(peer)
    } else if count == 1 {
        let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
        let (scheme, token) = value.split_once(' ')?;
        if !scheme.eq_ignore_ascii_case("Bearer") {
            return None;
        }
        Caller::Mcp {
            digest: config::token_digest(token)?,
            peer,
        }
    } else {
        return None;
    };
    gateway.grant(&caller)?;
    Some(caller)
}

fn json_type(header: &str) -> bool {
    let mut parts = header.split(';').map(str::trim);
    parts
        .next()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("application/json"))
        && parts
            .next()
            .is_none_or(|encoding| encoding.eq_ignore_ascii_case("charset=utf-8"))
        && parts.next().is_none()
}

fn accepts_type(header: &str, expected: &str) -> bool {
    let mut parts = header.split(';').map(str::trim);
    parts
        .next()
        .is_some_and(|value| value.eq_ignore_ascii_case(expected))
        && parts.next().is_none_or(|quality| {
            quality
                .strip_prefix("q=")
                .and_then(|value| value.parse::<f32>().ok())
                .is_some_and(|value| value > 0.0 && value <= 1.0)
        })
        && parts.next().is_none()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rpc {
    jsonrpc: String,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

impl Rpc {
    fn valid(&self) -> bool {
        self.jsonrpc == "2.0"
            && !self.method.is_empty()
            && self.method.len() <= 128
            && self.id.as_ref().is_none_or(rpc_id)
            && (self.params.is_null() || self.params.is_object())
    }
}

async fn dispatch(
    gateway: &Gateway,
    caller: Caller,
    session: Option<String>,
    rpc: &Rpc,
) -> Result<Option<Value>, StatusCode> {
    let policy = gateway.grant(&caller).ok_or(StatusCode::FORBIDDEN)?;
    if !rpc.valid() {
        let id = rpc.id.as_ref().unwrap_or(&Value::Null);
        return Ok(Some(error(id, -32600, "Invalid Request")));
    }
    let Some(id) = &rpc.id else {
        return Ok(None);
    };
    let payload = match rpc.method.as_str() {
        "initialize" => initialize(gateway, id, &rpc.params),
        "ping" => response(id, json!({})),
        "tools/list" => list(gateway, policy, id),
        "tools/call" => invoke(gateway, caller, session, id, &rpc.params).await?,
        _ => error(id, -32601, "Method not found"),
    };
    Ok(Some(payload))
}

fn initialize(gateway: &Gateway, id: &Value, params: &Value) -> Value {
    if !initialize_valid(params) {
        return error(id, -32602, "Invalid params");
    }
    response(
        id,
        json!({
            "protocolVersion": PROTOCOL,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "pc-manager", "version": gateway.build.version},
        }),
    )
}

fn list(gateway: &Gateway, policy: Permissions, id: &Value) -> Value {
    let view = gateway.view(policy);
    let tools: Vec<_> = TOOLS
        .iter()
        .filter(|tool| tool.allowed(&view, policy.read))
        .map(Tool::schema)
        .collect();
    response(id, json!({"tools": tools}))
}

async fn invoke(
    gateway: &Gateway,
    caller: Caller,
    session: Option<String>,
    id: &Value,
    params: &Value,
) -> Result<Value, StatusCode> {
    let policy = gateway.grant(&caller).ok_or(StatusCode::FORBIDDEN)?;
    let name = params.get("name").and_then(Value::as_str);
    let Some(tool) = TOOLS.iter().find(|tool| Some(tool.name) == name) else {
        return Ok(error(id, -32602, "Invalid tool"));
    };
    let view = gateway.view(policy);
    if !tool.allowed(&view, policy.read) {
        return Ok(result(id, &json!({"status": "denied"}), false));
    }
    let default = json!({});
    let args = params.get("arguments").unwrap_or(&default);
    if tool.name == "koba_pc_status" {
        return Ok(status(id, args, &view));
    }
    let Some(command) = projection::command(tool.action, args) else {
        return Ok(error(id, -32602, "Invalid params"));
    };
    Ok(execute(gateway, caller, session, id, command).await)
}

fn status(id: &Value, args: &Value, view: &Value) -> Value {
    if !args.as_object().is_some_and(serde_json::Map::is_empty) {
        return error(id, -32602, "Invalid params");
    }
    result(id, view, true)
}

async fn execute(
    gateway: &Gateway,
    caller: Caller,
    session: Option<String>,
    id: &Value,
    command: domain::controls::Control,
) -> Value {
    let outcome = timeout(
        Duration::from_secs(10),
        gateway.control(caller, session, id.to_string(), command),
    )
    .await
    .unwrap_or(Outcome::Unknown);
    result(
        id,
        &json!({"status":projection::outcome(outcome)}),
        matches!(outcome, Outcome::Accepted | Outcome::Confirmed),
    )
}

fn rpc_id(value: &Value) -> bool {
    value.as_str().is_some_and(|value| value.len() <= 128)
        || value
            .as_i64()
            .is_some_and(|id| id.unsigned_abs() <= 9_007_199_254_740_991)
}

fn initialize_valid(params: &Value) -> bool {
    let bounded = |value: &Value| {
        value
            .as_str()
            .is_some_and(|value| !value.is_empty() && value.len() <= 128)
    };
    params.is_object()
        && bounded(&params["protocolVersion"])
        && bounded(&params["clientInfo"]["name"])
        && bounded(&params["clientInfo"]["version"])
        && params["capabilities"].is_object()
}

fn response(id: &Value, payload: Value) -> Value {
    let mut envelope = json!({"jsonrpc":"2.0","id":id});
    envelope["result"] = payload;
    envelope
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result(id: &Value, data: &Value, success: bool) -> Value {
    response(
        id,
        json!({
            "content": [{"type": "text", "text": data.to_string()}],
            "structuredContent": data, "isError": !success,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_is_optional_only_for_initialization_and_must_be_unique() {
        let mut headers = HeaderMap::new();
        assert!(check_version(&headers, true).is_ok());
        assert!(check_version(&headers, false).is_err());
        headers.insert("mcp-protocol-version", PROTOCOL.parse().unwrap());
        assert!(check_version(&headers, false).is_ok());
        headers.append("mcp-protocol-version", PROTOCOL.parse().unwrap());
        assert!(check_version(&headers, true).is_err());
    }

    #[test]
    fn rejects_ambiguous_mcp_content_types() {
        let mut headers = HeaderMap::new();
        let content = "application/json; charset=utf-8".parse().unwrap();
        headers.insert(header::CONTENT_TYPE, content);
        headers.insert(
            header::ACCEPT,
            "application/json,text/event-stream".parse().unwrap(),
        );
        assert!(validate_media(&headers).is_ok());
        headers.append(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert_eq!(
            validate_media(&headers),
            Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)
        );
    }
}
