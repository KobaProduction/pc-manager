use super::{
    Envelope, FrameCodec, FramedRead, IntegrationClient, Socket, WireRequest, bounded, invalid,
    next_frame,
};
use domain::BuildIdentity;
use serde::{Deserialize, Serialize};
use std::{io, net::Ipv4Addr};

#[derive(Serialize, Deserialize)]
#[serde(tag = "event", content = "value", rename_all = "camelCase")]
pub enum PhoneEvent {
    Listening(String),
    Waiting(String),
    Approval(String, u32),
    Retry(u8),
    Published,
    DiscoveryFailed,
    TooManyAttempts,
    UpdateRequired,
    Saved,
    Expired,
    Busy,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneGrants {
    pub screen: bool,
    pub power: bool,
    pub controls: PhoneControls,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneControls {
    pub input: bool,
    pub media: bool,
    pub slides: bool,
}

impl Default for PhoneGrants {
    fn default() -> Self {
        Self {
            screen: false,
            power: false,
            controls: PhoneControls {
                input: true,
                media: true,
                slides: true,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneDevice {
    pub id: String,
    pub name: String,
    pub grants: PhoneGrants,
    pub online: bool,
}

#[derive(Serialize, Deserialize)]
pub enum PhoneChange {
    Edit(String, PhoneGrants),
    Revoke(String),
    Disconnect(String),
}

#[derive(Default, Serialize, Deserialize)]
pub enum PhoneMethod {
    #[default]
    Nearby,
    Code,
    Password(String),
}

pub struct PhoneRequest {
    pub address: Ipv4Addr,
    pub grants: PhoneGrants,
    pub pairing: PhoneMethod,
    pub approval: Option<tokio::sync::oneshot::Receiver<()>>,
    pub events: tokio::sync::mpsc::Sender<PhoneEvent>,
}

/// Closing this pipe cancels pending pairing. Active sessions are owned by the registry.
pub struct PhoneLease {
    frames: FramedRead<Socket, FrameCodec>,
    identity: BuildIdentity,
}

impl IntegrationClient {
    /// # Errors
    /// Fails if the authenticated session endpoint cannot be reached.
    pub async fn phone(
        &self,
        address: Ipv4Addr,
        grants: PhoneGrants,
        pairing: PhoneMethod,
    ) -> io::Result<PhoneLease> {
        let frames = bounded(self.send(WireRequest::Phone {
            address,
            grants,
            pairing,
        }))
        .await?;
        Ok(PhoneLease {
            frames,
            identity: self.identity.clone(),
        })
    }
}

impl PhoneLease {
    /// # Errors
    /// The invitation was closed before local confirmation.
    pub async fn approve(&mut self) -> io::Result<()> {
        use tokio::io::AsyncWriteExt;
        bounded(self.frames.get_mut().write_all(b"approve\n")).await
    }

    /// # Errors
    /// Fails on disconnect, version mismatch or a malformed event.
    pub async fn next_event(&mut self) -> io::Result<PhoneEvent> {
        let msg: Envelope<PhoneEvent> =
            serde_json::from_str(&next_frame(&mut self.frames).await?).map_err(invalid)?;
        msg.validate(&self.identity)
    }
}
