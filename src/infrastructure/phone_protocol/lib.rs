//! WebRTC sessions use numeric comparison, a pairing secret or a saved device key.
use serde::Serialize;
mod rtc;
mod signal;
#[cfg(test)]
mod tests;
pub mod video;
mod wire;
pub use rtc::{Controls, Endpoint, Grants};
use snow::{Builder, HandshakeState, TransportState};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::io;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
pub use wire::{Command, Message, Reply};

pub const PORT: u16 = 9173;
pub const RESUME_PORT: u16 = 9174;
pub const ID_LEN: usize = 32;

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ticket {
    pub computer: String,
    pub name: String,
    pub id: String,
    pub key: String,
}

impl Ticket {
    #[must_use]
    pub fn valid(&self) -> bool {
        valid_id(&self.id)
            && self.key.len() == 64
            && self.key.bytes().all(|c| c.is_ascii_hexdigit())
            && self.computer.len() == 64
            && self
                .computer
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            && self.name.len() <= 256
    }
}

impl std::fmt::Debug for Ticket {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("Ticket(<redacted>)")
    }
}

#[must_use]
pub fn valid_id(id: &str) -> bool {
    id.len() == ID_LEN && id.bytes().all(|c| c.is_ascii_hexdigit())
}
pub const MAX_TEXT: usize = 1024;
const PASSWORD_DIGITS: usize = 10;
const PROTOCOL: &[u8] = b"KobaPC/phone/2/webrtc";

/// A public rendezvous identifier, never a proof of authorization.
/// Both peers must compare the fresh handshake number before enrollment.
#[must_use]
pub fn nearby_computer(key: &str) -> Option<&str> {
    let id = key.strip_prefix("nearby:")?;
    (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
}

/// Passwords never overlap with the ten-digit invitation namespace.
#[must_use]
pub fn valid_password(value: &str) -> bool {
    (12..=128).contains(&value.chars().count())
        && !value.chars().any(char::is_control)
        && value.trim() == value
}

/// # Errors
/// Returns an error if the system randomness provider is unavailable.
pub fn invitation() -> io::Result<String> {
    let mut pin = String::new();
    while pin.len() < PASSWORD_DIGITS {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(invalid)?;
        for digit in bytes.into_iter().filter(|n| *n < 250) {
            pin.push(char::from(b'0' + digit % 10));
            if pin.len() == PASSWORD_DIGITS {
                break;
            }
        }
    }
    Ok(pin)
}

fn invalid(_: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Phone protocol error")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Phone,
    Computer,
}

struct Channel<S> {
    stream: S,
    state: TransportState,
    comparison: u32,
    buffer: Vec<u8>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Channel<S> {
    /// # Errors
    /// Fails for a malformed handshake, wrong password or transport failure.
    /// The caller must enforce a deadline and discard failed connections.
    pub async fn pair(mut stream: S, role: Role, pin: &str) -> io::Result<Self> {
        let key = Self::derive(&mut stream, role, pin).await?;
        let mut handshake = Self::handshake(&key, role)?;
        confirm(&mut stream, role, &mut handshake).await?;
        Ok(Self {
            stream,
            comparison: u32::from_be_bytes(
                handshake.get_handshake_hash()[..4]
                    .try_into()
                    .map_err(invalid)?,
            ) % 1_000_000,
            state: handshake.into_transport_mode().map_err(invalid)?,
            buffer: vec![0; 65535],
        })
    }

    async fn derive(stream: &mut S, role: Role, pin: &str) -> io::Result<Vec<u8>> {
        if !(valid_password(pin)
            || (pin.len() == PASSWORD_DIGITS && pin.bytes().all(|n| n.is_ascii_digit())))
        {
            return Err(invalid("pin"));
        }
        let password = Password::new(pin.as_bytes());
        let client = Identity::new(b"KobaPC/phone/2/mobile");
        let server = Identity::new(b"KobaPC/phone/2/computer");
        let (exchange, hello) = match role {
            Role::Phone => Spake2::<Ed25519Group>::start_a(&password, &client, &server),
            Role::Computer => Spake2::<Ed25519Group>::start_b(&password, &client, &server),
        };
        stream.write_all(&hello).await?;
        let mut peer = vec![0; hello.len()];
        stream.read_exact(&mut peer).await?;
        exchange.finish(&peer).map_err(invalid)
    }

    fn handshake(key: &[u8], role: Role) -> io::Result<HandshakeState> {
        let builder = Builder::new(
            "Noise_NNpsk0_25519_ChaChaPoly_SHA256"
                .parse()
                .map_err(invalid)?,
        )
        .prologue(PROTOCOL)
        .psk(0, key);
        let handshake = match role {
            Role::Phone => builder.build_initiator(),
            Role::Computer => builder.build_responder(),
        }
        .map_err(invalid)?;
        Ok(handshake)
    }

    /// # Errors
    /// Returns an error for an invalid message or a closed stream.
    pub async fn send<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
        self.write(&serde_json::to_vec(value).map_err(invalid)?)
            .await
    }

    /// # Errors
    /// Authentication or decoding failure requires closing the connection.
    pub async fn receive<T: serde::de::DeserializeOwned>(&mut self) -> io::Result<T> {
        let mut bytes = [0; 8192];
        let count = self.read(&mut bytes).await?;
        serde_json::from_slice(&bytes[..count]).map_err(invalid)
    }

    async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > 8192 {
            return Err(invalid("size"));
        }
        let n = self
            .state
            .write_message(bytes, &mut self.buffer)
            .map_err(invalid)?;
        self.stream
            .write_u16(u16::try_from(n).map_err(invalid)?)
            .await?;
        self.stream.write_all(&self.buffer[..n]).await
    }

    async fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let len = usize::from(self.stream.read_u16().await?);
        if len < 16 || len > output.len() + 16 {
            return Err(invalid("size"));
        }
        self.stream.read_exact(&mut self.buffer[..len]).await?;
        self.state
            .read_message(&self.buffer[..len], output)
            .map_err(invalid)
    }
}

async fn confirm<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    role: Role,
    state: &mut HandshakeState,
) -> io::Result<()> {
    let mut frame = [0; 128];
    for turn in [Role::Phone, Role::Computer] {
        if role == turn {
            let count = state.write_message(&[], &mut frame).map_err(invalid)?;
            stream
                .write_u16(u16::try_from(count).map_err(invalid)?)
                .await?;
            stream.write_all(&frame[..count]).await?;
        } else {
            confirm_peer(stream, state, &mut frame).await?;
        }
    }
    Ok(())
}

async fn confirm_peer<S: AsyncRead + Unpin>(
    stream: &mut S,
    state: &mut HandshakeState,
    frame: &mut [u8],
) -> io::Result<()> {
    let len = usize::from(stream.read_u16().await?);
    let input = frame.get_mut(..len).ok_or_else(|| invalid("size"))?;
    stream.read_exact(input).await?;
    if state.read_message(input, &mut [0; 128]).map_err(invalid)? != 0 {
        return Err(invalid("handshake"));
    }
    Ok(())
}

#[cfg(test)]
mod handshake_tests {
    use super::*;
    #[tokio::test]
    async fn invalid_code_cannot_open_either_channel() {
        let (a, b) = tokio::io::duplex(256);
        let (client, server) = tokio::join!(
            Channel::pair(a, Role::Phone, "0000000000"),
            Channel::pair(b, Role::Computer, "0000000001")
        );
        assert!(client.is_err() && server.is_err());
    }

    #[test]
    fn screen_permission_is_separate_from_keyboard() {
        assert!(!Command::Tap(0, 0).allowed(false));
        assert!(!Command::Stream(true).allowed(false));
        assert!(Command::Text("Ё".into()).allowed(false));
        assert!(!Command::Text("a\rb".into()).allowed(true));
        assert!(!Command::Scroll(i16::MIN).allowed(true));
    }
}
