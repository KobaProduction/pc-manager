use application::session::integration_settings::{Listener, Settings, Token};
use domain::integrations::{MCP_PORT, McpConnection, Permissions};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn from_document(document: &Value) -> Settings {
    let ui = &document["ui"];
    let defaults = Settings::defaults();
    let ha = read_listener(&ui["homeAssistant"], defaults.home_assistant);
    let mcp = read_listener(&ui["mcp"], defaults.mcp);
    Settings::from_listeners(ha, mcp)
}

pub fn write_document(settings: &Settings, document: &mut Value) {
    document["ui"]["homeAssistant"] = listener_fields(&settings.home_assistant);
    let mcp = &settings.mcp;
    let mut fields = listener_fields(mcp);
    fields["anonymous"] = json!(mcp.anonymous);
    fields["tokens"] = Value::Array(mcp.tokens.iter().map(token_fields).collect());
    document["ui"]["mcp"] = fields;
}

fn permission_fields(access: Permissions) -> Value {
    json!({
        "read": access.read,
        "allow_lock": access.lock,
        "allow_shutdown": access.shutdown,
        "device_permissions": access.devices,
    })
}

fn listener_fields(listener: &Listener) -> Value {
    let mut fields = permission_fields(listener.permissions);
    fields["enabled"] = json!(listener.enabled);
    fields["port"] = json!(listener.port);
    fields["lan"] = json!(listener.lan);
    fields["token_digest"] = json!(listener.token_digest);
    fields
}

fn token_fields(token: &Token) -> Value {
    let mut fields = permission_fields(token.connection.permissions);
    fields["id"] = json!(token.connection.id);
    fields["name"] = json!(token.connection.name);
    fields["digest"] = json!(token.digest);
    fields
}

fn read_permissions(value: &Value, default: Permissions) -> Permissions {
    let mask = value["device_permissions"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| *n <= Permissions::ALL_DEVICES);
    Permissions {
        read: value["read"].as_bool().unwrap_or(default.read),
        lock: value["allow_lock"].as_bool().unwrap_or(default.lock),
        shutdown: value["allow_shutdown"]
            .as_bool()
            .unwrap_or(default.shutdown),
        devices: if value.is_null() {
            default.devices
        } else {
            mask.unwrap_or(0)
        },
    }
}

fn read_listener(value: &Value, mut listener: Listener) -> Listener {
    listener.enabled = value["enabled"].as_bool().unwrap_or_default();
    listener.lan = value["lan"].as_bool().unwrap_or_default();
    listener.anonymous = value["anonymous"].as_bool().unwrap_or_default();
    listener.token_digest = value["token_digest"].as_str().unwrap_or_default().into();
    listener.permissions = read_permissions(value, listener.permissions);
    if let Some(port) = value["port"].as_u64().and_then(|n| u16::try_from(n).ok()) {
        listener.port = port;
    }
    if listener.port < 1024 {
        listener.enabled = false;
        listener.port = MCP_PORT;
    }
    listener.tokens = read_tokens(&value["tokens"]);
    listener
}

#[derive(Deserialize)]
struct StoredToken {
    id: String,
    name: String,
    digest: String,
    read: bool,
    #[serde(flatten)]
    actions: StoredActions,
    #[serde(default)]
    device_permissions: u8,
}

#[derive(Deserialize)]
struct StoredActions {
    allow_lock: bool,
    allow_shutdown: bool,
}

impl From<StoredToken> for Token {
    fn from(entry: StoredToken) -> Self {
        let permissions = Permissions {
            read: entry.read,
            lock: entry.actions.allow_lock,
            shutdown: entry.actions.allow_shutdown,
            devices: entry.device_permissions,
        };
        Self {
            connection: McpConnection {
                id: entry.id,
                name: entry.name,
                permissions,
            },
            digest: entry.digest,
        }
    }
}

fn read_tokens(value: &Value) -> Vec<Token> {
    Vec::<StoredToken>::deserialize(value)
        .unwrap_or_default()
        .into_iter()
        .map(Token::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        json!({"ui": {
            "homeAssistant": {"enabled": true, "token_digest": "a".repeat(64), "device_permissions": Permissions::DEFAULT_DEVICES},
            "mcp": {"enabled": true, "tokens": [{
                "id": "1".repeat(32), "digest": "b".repeat(64), "name": "client",
                "read": true, "device_permissions": 0, "allow_lock": true, "allow_shutdown": false
            }]}
        }})
    }

    #[test]
    fn current_settings_keep_pairing_and_independent_permissions() {
        let mut document = fixture();
        let original = from_document(&document);
        write_document(&original, &mut document);
        let restored = from_document(&document);
        assert!(original == restored);
        assert_eq!(restored.home_assistant.token_digest, "a".repeat(64));
        assert_eq!(
            restored.home_assistant.permissions,
            Permissions::DEFAULT_CONNECTION
        );
        let access = restored.mcp.accesses(&"b".repeat(64)).unwrap();
        assert!(access.read && access.lock);
        assert!(!access.shutdown);
        assert_eq!(access.devices, 0);
    }

    #[test]
    fn missing_mask_denies_device_access_and_invalid_tokens_are_discarded() {
        let mut document = fixture();
        document["ui"]["homeAssistant"]
            .as_object_mut()
            .unwrap()
            .remove("device_permissions");
        document["ui"]["mcp"]["tokens"][0]["device_permissions"] = json!(255);
        let settings = from_document(&document);
        assert_eq!(settings.home_assistant.permissions.devices, 0);
        assert!(settings.mcp.tokens.is_empty());
    }
}
