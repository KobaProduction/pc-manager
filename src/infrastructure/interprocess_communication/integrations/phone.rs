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
    Waiting,
    Approval(Ipv4Addr, u32),
    Retry(u8),
    DiscoveryFailed,
    TooManyAttempts,
    Connected(Ipv4Addr),
    Expired,
    Busy,
    Failed,
    Closed,
}

#[derive(Default, Clone, Copy, Serialize, Deserialize)]
pub struct PhoneGrants {
    pub screen: bool,
    pub power: bool,
}

pub struct PhoneRequest {
    pub address: Ipv4Addr,
    pub grants: PhoneGrants,
    pub password: Option<String>,
    pub approval: Option<tokio::sync::oneshot::Receiver<()>>,
    pub events: tokio::sync::mpsc::Sender<PhoneEvent>,
}

/// Closing the local pipe cancels the invitation and any active connection.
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
        password: Option<String>,
    ) -> io::Result<PhoneLease> {
        let frames = bounded(self.send(WireRequest::Phone {
            address,
            grants,
            password,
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
