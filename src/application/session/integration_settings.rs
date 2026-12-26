use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use domain::integrations::{
    Change, ClientConnection, HOME_ASSISTANT_PORT, IntegrationSettings, MAX_HOME_ASSISTANTS,
    MAX_MCP_TOKENS, MCP_PORT, McpAuthentication, Permissions,
};
use sha2::{Digest, Sha256};
use std::io;

#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    pub home_assistant: Listener,
    pub mcp: Listener,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Listener {
    pub enabled: bool,
    pub port: u16,
    pub permissions: Permissions,
    pub lan: bool,
    pub anonymous: bool,
    pub tokens: Vec<Token>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    pub connection: ClientConnection,
    pub digest: String,
    pub last_connected: Option<u64>,
    pub reported_name: Option<String>,
}

impl Settings {
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            home_assistant: Listener {
                port: HOME_ASSISTANT_PORT,
                permissions: Permissions::DEFAULT_CONNECTION,
                ..Listener::default()
            },
            mcp: Listener {
                port: MCP_PORT,
                permissions: Permissions {
                    read: true,
                    ..Permissions::default()
                },
                ..Listener::default()
            },
        }
    }

    #[must_use]
    pub fn from_listeners(mut home_assistant: Listener, mut mcp: Listener) -> Self {
        home_assistant.normalize_home_assistant();
        mcp.normalize_mcp();
        if home_assistant.enabled && mcp.enabled && home_assistant.port == mcp.port {
            mcp.enabled = false;
        }
        Self {
            home_assistant,
            mcp,
        }
    }

    #[must_use]
    pub fn public(&self) -> IntegrationSettings {
        IntegrationSettings {
            home_assistant_enabled: self.home_assistant.enabled,
            home_assistant_port: self.home_assistant.port,
            home_assistant_permissions: self.home_assistant.permissions,
            mcp_enabled: self.mcp.enabled,
            mcp_port: self.mcp.port,
            mcp_lan: self.mcp.lan,
            mcp_authentication: McpAuthentication::from_anonymous(self.mcp.anonymous),
            home_assistant_connections: self.home_assistant.connections(),
            mcp_connections: self.mcp.connections(),
        }
    }

    /// # Errors
    /// Invalid permissions, conflicting listeners and credential failures leave settings unchanged.
    pub fn apply(
        &mut self,
        change: Change,
        entropy: &impl EntropySource,
    ) -> Result<Option<String>, &'static str> {
        let mut candidate = self.clone();
        let issued = candidate.update(change, entropy)?;
        if candidate.mcp.lan && candidate.mcp.anonymous {
            return Err("anonymous-requires-local");
        }
        let ha = &candidate.home_assistant;
        if ha.enabled && candidate.mcp.enabled && ha.port == candidate.mcp.port {
            return Err("shared-port");
        }
        *self = candidate;
        Ok(issued)
    }

    fn update(
        &mut self,
        change: Change,
        entropy: &impl EntropySource,
    ) -> Result<Option<String>, &'static str> {
        match change {
            Change::EnableHomeAssistant(enabled) => {
                self.home_assistant.enabled = enabled;
                Ok(())
            }
            Change::EditHomeAssistantConnection(connection) if connection.permissions.read => {
                self.home_assistant.edit(connection)
            }
            Change::DeleteHomeAssistantConnection(id) => self.home_assistant.remove(&id),
            Change::HomeAssistantPort(port) => self.home_assistant.set_port(port),
            Change::HomeAssistantPermissions(access) => self.home_assistant.grant(access),
            change => return self.mcp.update_mcp(change, entropy),
        }
        .map(|()| None)
    }
}

impl Listener {
    fn set_port(&mut self, port: u16) -> Result<(), &'static str> {
        self.port = valid_port(port)?;
        Ok(())
    }

    fn update_mcp(
        &mut self,
        change: Change,
        entropy: &impl EntropySource,
    ) -> Result<Option<String>, &'static str> {
        match change {
            Change::EnableMcp(enabled) => self.enabled = enabled,
            Change::McpPort(port) => self.set_port(port)?,
            Change::McpLan(enabled) => self.lan = enabled,
            Change::McpAnonymous(enabled) => self.set_anonymous(enabled),
            connection => return self.update_connection(connection, entropy),
        }
        Ok(None)
    }

    fn normalize_home_assistant(&mut self) {
        self.lan = false;
        self.anonymous = false;
        self.tokens
            .retain(|entry| entry.valid() && entry.connection.permissions.read);
        self.tokens.truncate(MAX_HOME_ASSISTANTS);
    }

    fn normalize_mcp(&mut self) {
        self.tokens.retain(Token::valid);
        self.tokens.truncate(MAX_MCP_TOKENS);
        if self.lan {
            self.anonymous = false;
        }
    }

    fn connections(&self) -> Vec<ClientConnection> {
        self.tokens
            .iter()
            .map(|token| token.connection.clone())
            .collect()
    }

    fn remove(&mut self, id: &str) -> Result<(), &'static str> {
        let index = self.position(id)?;
        self.tokens.remove(index);
        Ok(())
    }

    fn grant(&mut self, permissions: Permissions) -> Result<(), &'static str> {
        if !permissions.valid() || !permissions.read {
            return Err("invalid-settings");
        }
        self.permissions = permissions;
        Ok(())
    }

    fn set_anonymous(&mut self, enabled: bool) {
        self.anonymous = enabled;
        if enabled {
            self.lan = false;
        }
    }

    fn update_connection(
        &mut self,
        change: Change,
        entropy: &impl EntropySource,
    ) -> Result<Option<String>, &'static str> {
        match change {
            Change::CreateMcpConnection(name) => self.create_token(name, entropy).map(Some),
            Change::RotateMcpConnection(id) => self.rotate(&id, entropy).map(Some),
            Change::EditMcpConnection(connection) => self.edit(connection).map(|()| None),
            Change::DeleteMcpConnection(id) => self.remove(&id).map(|()| None),
            _ => Err("invalid-settings"),
        }
    }

    fn position(&self, id: &str) -> Result<usize, &'static str> {
        self.tokens
            .iter()
            .position(|token| token.connection.id == id)
            .ok_or("missing-connection")
    }

    fn rotate(&mut self, id: &str, entropy: &impl EntropySource) -> Result<String, &'static str> {
        let index = self.position(id)?;
        let value = credential(entropy).map_err(|_| "random-source-unavailable")?;
        self.tokens[index].digest = token_digest(&value).ok_or("random-source-unavailable")?;
        Ok(value)
    }

    fn edit(&mut self, connection: ClientConnection) -> Result<(), &'static str> {
        if !connection.permissions.valid() || !valid_name(&connection.name) {
            return Err("invalid-settings");
        }
        let index = self.position(&connection.id)?;
        self.tokens[index].connection = connection;
        Ok(())
    }

    fn create_token(
        &mut self,
        name: String,
        entropy: &impl EntropySource,
    ) -> Result<String, &'static str> {
        if !valid_name(&name) || self.tokens.len() >= MAX_MCP_TOKENS {
            return Err("invalid-connection");
        }
        let connection = new_connection(name, Permissions::DEFAULT_CONNECTION, entropy)?;
        let value = credential(entropy).map_err(|_| "random-source-unavailable")?;
        let digest = token_digest(&value).ok_or("invalid-connection")?;
        self.tokens.push(Token {
            connection,
            digest,
            last_connected: None,
            reported_name: None,
        });
        Ok(value)
    }

    fn next_home_name(&self) -> Result<String, &'static str> {
        if self.tokens.len() >= MAX_HOME_ASSISTANTS {
            return Err("home-limit");
        }
        (1..=MAX_HOME_ASSISTANTS)
            .map(|n| format!("Home Assistant {n}"))
            .find(|name| {
                !self
                    .tokens
                    .iter()
                    .any(|entry| entry.connection.name == *name)
            })
            .ok_or("home-limit")
    }

    /// # Errors
    /// Rejects invalid or duplicate credentials and refuses to evict a paired home.
    pub fn add_home(
        &mut self,
        digest: String,
        entropy: &impl EntropySource,
    ) -> Result<(), &'static str> {
        let name = self.next_home_name()?;
        let connection = new_connection(name, self.permissions, entropy)?;
        if !valid_digest(&digest)
            || self
                .tokens
                .iter()
                .any(|t| t.digest == digest || t.connection.id == connection.id)
        {
            return Err("invalid-connection");
        }
        self.tokens.push(Token {
            connection,
            digest,
            last_connected: None,
            reported_name: None,
        });
        Ok(())
    }

    #[must_use]
    pub fn authenticated(&self, digest: &str) -> Option<&Token> {
        self.tokens
            .iter()
            .find(|token| equal_digest(&token.digest, digest))
    }

    #[must_use]
    pub fn accesses(&self, digest: &str) -> Option<Permissions> {
        if !self.enabled {
            return None;
        }
        self.authenticated(digest)
            .map(|token| token.connection.permissions)
    }
}

fn new_connection(
    name: String,
    permissions: Permissions,
    entropy: &impl EntropySource,
) -> Result<ClientConnection, &'static str> {
    let mut id = [0; 16];
    entropy
        .fill(&mut id)
        .map_err(|_| "random-source-unavailable")?;
    Ok(ClientConnection {
        id: format!("{:032x}", u128::from_be_bytes(id)),
        name,
        permissions,
    })
}

impl Token {
    fn valid(&self) -> bool {
        let id = &self.connection.id;
        valid_name(&self.connection.name)
            && valid_digest(&self.digest)
            && id.len() == 32
            && id.bytes().all(|byte| byte.is_ascii_hexdigit())
            && self.connection.permissions.valid()
    }
}

impl Token {
    pub(super) fn observe(&mut self, at: u64, source: String) -> bool {
        if !valid_name(&source) {
            return false;
        }
        let name = &self.connection.name;
        let automatic = self.reported_name.as_ref().map_or_else(
            || (1..=MAX_HOME_ASSISTANTS).any(|n| name == &format!("Home Assistant {n}")),
            |previous| previous == name,
        );
        if self.last_connected == Some(at) && self.reported_name.as_ref() == Some(&source) {
            return false;
        }
        if automatic {
            self.connection.name.clone_from(&source);
        }
        self.reported_name = Some(source);
        self.last_connected = Some(at);
        true
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control)
}

fn valid_port(port: u16) -> Result<u16, &'static str> {
    (port >= 1024).then_some(port).ok_or("invalid-port")
}

fn valid_digest(digest: &str) -> bool {
    digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

#[must_use]
pub fn equal_digest(expected: &str, observed: &str) -> bool {
    valid_digest(expected)
        && valid_digest(observed)
        && expected
            .bytes()
            .zip(observed.bytes())
            .fold(0, |diff, (a, b)| diff | (a ^ b))
            == 0
}

#[must_use]
pub fn token_digest(token: &str) -> Option<String> {
    if !(32..=128).contains(&token.len())
        || !token.bytes().all(|byte| (b'!'..=b'~').contains(&byte))
    {
        return None;
    }
    Some(format!("{:x}", Sha256::digest(token)))
}

pub trait EntropySource {
    /// # Errors
    /// Fails if the platform entropy source is unavailable.
    fn fill(&self, bytes: &mut [u8]) -> io::Result<()>;
}

/// # Errors
/// Returns an error when the system cannot provide random bytes.
pub fn credential(entropy: &impl EntropySource) -> io::Result<String> {
    let mut random = [0; 32];
    entropy
        .fill(&mut random)
        .map_err(|_| io::Error::other("random-source-unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(random))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};
    struct TestEntropy;
    static SEQUENCE: AtomicU8 = AtomicU8::new(1);
    impl EntropySource for TestEntropy {
        fn fill(&self, bytes: &mut [u8]) -> io::Result<()> {
            let value = SEQUENCE.fetch_add(1, Ordering::Relaxed);
            bytes.fill(value);
            Ok(())
        }
    }

    fn issue(settings: &mut Settings, change: Change) -> String {
        let value = settings.apply(change, &TestEntropy).unwrap().unwrap();
        token_digest(&value).unwrap()
    }

    fn add_client(settings: &mut Settings, name: &str) -> String {
        issue(settings, Change::CreateMcpConnection(name.into()))
    }

    #[test]
    fn replacing_token_keeps_existing_permissions_and_invalidates_only_that_token() {
        let mut settings = Settings::defaults();
        settings
            .apply(Change::EnableMcp(true), &TestEntropy)
            .unwrap();
        let previous = add_client(&mut settings, "Client");
        let other = add_client(&mut settings, "Other client");
        let connection = settings.public().mcp_connections[0].clone();
        let rotate = Change::RotateMcpConnection(connection.id.clone());
        let replacement = issue(&mut settings, rotate);
        assert_eq!(settings.public().mcp_connections[0], connection);
        assert_eq!(settings.mcp.accesses(&previous), None);
        assert_eq!(
            settings.mcp.accesses(&replacement),
            Some(connection.permissions)
        );
        assert!(settings.mcp.accesses(&other).is_some());
    }

    #[test]
    fn rejected_lan_change_leaves_anonymous_listener_local() {
        let mut settings = Settings::defaults();
        settings
            .apply(Change::McpAnonymous(true), &TestEntropy)
            .unwrap();
        assert_eq!(
            settings.apply(Change::McpLan(true), &TestEntropy),
            Err("anonymous-requires-local")
        );
        assert!(!settings.mcp.lan);
    }

    #[test]
    fn enabling_anonymous_mcp_closes_lan_access_and_keeps_stored_tokens() {
        let mut settings = Settings::defaults();
        settings
            .apply(Change::CreateMcpConnection("Client".into()), &TestEntropy)
            .unwrap();
        settings.apply(Change::McpLan(true), &TestEntropy).unwrap();
        settings
            .apply(Change::McpAnonymous(true), &TestEntropy)
            .unwrap();
        assert!(settings.mcp.anonymous);
        assert!(!settings.mcp.lan);
        assert_eq!(settings.public().mcp_connections.len(), 1);
    }

    #[test]
    fn instance_renames_sync_until_the_user_sets_a_custom_name() {
        let mut listener = Settings::defaults().home_assistant;
        listener.add_home("a".repeat(64), &TestEntropy).unwrap();
        let token = &mut listener.tokens[0];
        assert!(token.observe(1, "192.0.2.1".into()));
        assert!(token.observe(2, "Office · ha.example".into()));
        assert_eq!(token.connection.name, "Office · ha.example");
        token.connection.name = "My office".into();
        assert!(token.observe(3, "Operations · other.example".into()));
        assert_eq!(token.connection.name, "My office");
        assert_eq!(token.last_connected, Some(3));
    }
}
