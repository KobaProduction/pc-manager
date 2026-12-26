use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use domain::integrations::{
    Change, HOME_ASSISTANT_PORT, IntegrationSettings, MAX_MCP_TOKENS, MCP_PORT, McpAuthentication,
    McpConnection, Permissions,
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
    pub token_digest: String,
    pub tokens: Vec<Token>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Token {
    pub connection: McpConnection,
    pub digest: String,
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
            mcp_connections: self
                .mcp
                .tokens
                .iter()
                .map(|token| token.connection.clone())
                .collect(),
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
                self.home_assistant.enable_pairing(enabled, entropy)
            }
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
        self.tokens.clear();
        if !valid_digest(&self.token_digest) {
            self.token_digest.clear();
        }
    }

    fn normalize_mcp(&mut self) {
        self.token_digest.clear();
        self.tokens.retain(Token::valid);
        self.tokens.truncate(MAX_MCP_TOKENS);
        if self.lan {
            self.anonymous = false;
        }
    }

    fn enable_pairing(
        &mut self,
        enabled: bool,
        entropy: &impl EntropySource,
    ) -> Result<(), &'static str> {
        if enabled && self.token_digest.is_empty() {
            let secret = credential(entropy).map_err(|_| "random-source-unavailable")?;
            self.token_digest = token_digest(&secret).ok_or("random-source-unavailable")?;
        }
        self.enabled = enabled;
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
            Change::DeleteMcpConnection(id) => {
                self.position(&id)?;
                self.tokens.retain(|entry| entry.connection.id != id);
                Ok(None)
            }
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

    fn edit(&mut self, connection: McpConnection) -> Result<(), &'static str> {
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
        let mut id = [0; 16];
        entropy
            .fill(&mut id)
            .map_err(|_| "random-source-unavailable")?;
        let connection = McpConnection {
            id: format!("{:032x}", u128::from_be_bytes(id)),
            name,
            permissions: Permissions::DEFAULT_CONNECTION,
        };
        let value = credential(entropy).map_err(|_| "random-source-unavailable")?;
        let digest = token_digest(&value).ok_or("invalid-connection")?;
        self.tokens.push(Token { connection, digest });
        Ok(value)
    }

    #[must_use]
    pub fn accesses(&self, digest: &str) -> Option<Permissions> {
        if !self.enabled {
            return None;
        }
        self.tokens
            .iter()
            .find(|token| equal_digest(&token.digest, digest))
            .map(|token| token.connection.permissions)
    }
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
}
