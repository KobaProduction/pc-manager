use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, watch};

use super::{
    AdminReply, AdminState, BuildIdentity, Change, ChangeDto, Envelope, FrameCodec, FramedRead,
    IntegrationClient, LIMIT, WireReply, WireRequest, bounded, invalid, io, next_frame, stamp,
};
use crate::{UserListener, wire::send_json};
#[cfg(target_os = "linux")]
use tokio::net::UnixStream as ServerSocket;
#[cfg(windows)]
use tokio::net::windows::named_pipe::NamedPipeServer as ServerSocket;

pub enum AdminOperation {
    #[cfg(windows)]
    Phone(super::PhoneRequest),
    #[cfg(windows)]
    PhoneChange(super::PhoneChange),
    Change(Change),
    PairingCode,
}

pub struct AdminJob {
    pub op: AdminOperation,
    pub complete: oneshot::Sender<AdminReply>,
}

#[derive(Clone, Default)]
pub struct PairingGate(Arc<watch::Sender<PairingState>>);

#[derive(Clone, Copy, Default)]
pub struct PairingState {
    leases: usize,
    epoch: u64,
}

impl PairingState {
    #[must_use]
    pub fn open(self) -> bool {
        self.leases != 0
    }
}

impl PairingGate {
    #[must_use]
    pub fn open(&self) -> bool {
        self.0.borrow().open()
    }

    #[must_use]
    pub fn ticket(&self) -> Option<u64> {
        let state = self.0.borrow();
        state.open().then_some(state.epoch)
    }

    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<PairingState> {
        self.0.subscribe()
    }

    fn lease(&self) -> Lease {
        self.0.send_if_modified(|state| {
            state.leases += 1;
            state.leases == 1
        });
        Lease(self.clone())
    }
}

struct Lease(PairingGate);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.0.send_if_modified(|state| {
            state.leases -= 1;
            if state.open() {
                return false;
            }
            state.epoch = state.epoch.wrapping_add(1);
            true
        });
    }
}

#[cfg(test)]
#[test]
fn closing_last_pairing_page_invalidates_that_open_interval() {
    let gate = PairingGate::default();
    assert_eq!(gate.ticket(), None);
    let first = gate.lease();
    let opened = gate.ticket().unwrap();
    let second = gate.lease();
    drop(first);
    assert_eq!(gate.ticket(), Some(opened));
    drop(second);
    assert_eq!(gate.ticket(), None);
    let _reopened = gate.lease();
    assert_ne!(gate.ticket(), Some(opened));
}

pub struct IntegrationServer {
    listener: UserListener,
    peer: Peer,
}

impl IntegrationServer {
    /// # Errors
    /// Reports an invalid endpoint or failure to bind the integration listener.
    pub fn bind(
        endpoint: &str,
        identity: BuildIdentity,
        state: watch::Receiver<Arc<AdminState>>,
        gate: PairingGate,
        jobs: mpsc::Sender<AdminJob>,
    ) -> io::Result<Self> {
        let client = IntegrationClient::from_session(endpoint, identity)?;
        Ok(Self {
            listener: UserListener::bind(&client.endpoint)?,
            peer: Peer {
                identity: Arc::new(client.identity),
                state,
                gate,
                jobs,
            },
        })
    }

    /// # Errors
    /// Reports listener errors that prevent accepting new connections.
    pub async fn run(self) -> io::Result<()> {
        let peer = self.peer;
        self.listener
            .serve(8, move |pipe| peer.clone().serve(pipe))
            .await
    }
}

#[derive(Clone)]
struct Peer {
    identity: Arc<BuildIdentity>,
    state: watch::Receiver<Arc<AdminState>>,
    gate: PairingGate,
    jobs: mpsc::Sender<AdminJob>,
}

impl Peer {
    async fn serve(mut self, pipe: ServerSocket) -> io::Result<()> {
        let mut frames = FramedRead::new(pipe, FrameCodec(LIMIT));
        let frame = bounded(next_frame(&mut frames)).await?;
        let envelope: Envelope<WireRequest> = serde_json::from_str(&frame).map_err(invalid)?;
        self.dispatch(frames, envelope.validate(&self.identity)?)
            .await
    }
    async fn dispatch(
        &mut self,
        mut frames: FramedRead<ServerSocket, FrameCodec>,
        request: WireRequest,
    ) -> io::Result<()> {
        match request {
            WireRequest::Read => self.send(&mut frames, self.public_reply(None)).await,
            #[cfg(windows)]
            WireRequest::Phone {
                address,
                grants,
                pairing,
            } => self.phone(frames, address, grants, pairing).await,
            other => self.command(frames, other).await,
        }
    }
    async fn command(
        &mut self,
        mut frames: FramedRead<ServerSocket, FrameCodec>,
        request: WireRequest,
    ) -> io::Result<()> {
        match request {
            #[cfg(windows)]
            WireRequest::PhoneChange(change) => {
                self.submit(&mut frames, AdminOperation::PhoneChange(change))
                    .await
            }
            WireRequest::Watch => self.watch(frames).await,
            WireRequest::HoldPairing => self.hold_pairing(frames).await,
            WireRequest::Change(ChangeDto(change)) => {
                self.submit(&mut frames, AdminOperation::Change(change))
                    .await
            }
            WireRequest::PairingCode => self.issue_code(&mut frames).await,
            _ => Err(invalid("unexpected integration request")),
        }
    }
    #[cfg(windows)]
    async fn phone(
        &self,
        mut frames: FramedRead<ServerSocket, FrameCodec>,
        address: std::net::Ipv4Addr,
        grants: super::PhoneGrants,
        pairing: super::PhoneMethod,
    ) -> io::Result<()> {
        let (approve, consent) = oneshot::channel();
        let mut approve = Some(approve);
        let mut updates = self
            .phone_updates(address, grants, pairing, consent)
            .await?;
        loop {
            let event = tokio::select! {
                _=next_frame(&mut frames)=>return Ok(()),
                item=updates.recv()=>item,
            };
            let Some(event) = event else { return Ok(()) };
            let needs_consent = matches!(event, super::PhoneEvent::Approval(..));
            self.send_phone_event(&mut frames, event).await?;
            if needs_consent {
                self.confirm(&mut frames, &mut updates, approve.take())
                    .await?;
            }
        }
    }
    #[cfg(windows)]
    async fn send_phone_event(
        &self,
        frames: &mut FramedRead<ServerSocket, FrameCodec>,
        event: super::PhoneEvent,
    ) -> io::Result<()> {
        let mut value = serde_json::to_value(event).map_err(invalid)?;
        stamp(&mut value, &self.identity);
        bounded(send_json(frames.get_mut(), value)).await?;
        Ok(())
    }
    #[cfg(windows)]
    async fn confirm(
        &self,
        frames: &mut FramedRead<ServerSocket, FrameCodec>,
        updates: &mut mpsc::Receiver<super::PhoneEvent>,
        approve: Option<oneshot::Sender<()>>,
    ) -> io::Result<()> {
        tokio::select! {
            reply=next_frame(frames)=>{
                if reply? != "approve"{return Err(invalid("wrong consent"))}
                approve.ok_or_else(||invalid("expired consent"))?.send(()).map_err(|()|invalid("expired consent"))
            }
            item=updates.recv()=>self.send_phone_event(frames, item.ok_or_else(||invalid("disconnected"))?).await,
        }
    }
    #[cfg(windows)]
    async fn phone_updates(
        &self,
        address: std::net::Ipv4Addr,
        grants: super::PhoneGrants,
        pairing: super::PhoneMethod,
        consent: oneshot::Receiver<()>,
    ) -> io::Result<mpsc::Receiver<super::PhoneEvent>> {
        let (events, updates) = mpsc::channel(4);

        let op = AdminOperation::Phone(super::PhoneRequest {
            address,
            grants,
            pairing,
            approval: Some(consent),
            events,
        });
        let (complete, wait) = oneshot::channel();
        self.jobs
            .try_send(AdminJob { op, complete })
            .map_err(|_| io::Error::other("busy"))?;
        bounded(async { wait.await.map_err(io::Error::other) }).await?;
        Ok(updates)
    }

    async fn watch(&mut self, mut frames: FramedRead<ServerSocket, FrameCodec>) -> io::Result<()> {
        loop {
            self.state.borrow_and_update();
            self.send(&mut frames, self.public_reply(None)).await?;
            tokio::select! {
                changed = self.state.changed() => changed.map_err(io::Error::other)?,
                message = next_frame(&mut frames) => {
                    message?;
                    return Err(invalid("unexpected integration observation frame"));
                }
            }
        }
    }
    async fn hold_pairing(
        &self,
        mut frames: FramedRead<ServerSocket, FrameCodec>,
    ) -> io::Result<()> {
        let _lease = self.gate.lease();
        self.send(&mut frames, self.public_reply(None)).await?;
        let _ = next_frame(&mut frames).await;
        Ok(())
    }
    async fn issue_code(
        &self,
        frames: &mut FramedRead<ServerSocket, FrameCodec>,
    ) -> io::Result<()> {
        if !self.gate.open() {
            return self
                .send(frames, self.public_reply(Some("pairing-closed")))
                .await;
        }
        self.submit(frames, AdminOperation::PairingCode).await
    }
    async fn submit(
        &self,
        frames: &mut FramedRead<ServerSocket, FrameCodec>,
        op: AdminOperation,
    ) -> io::Result<()> {
        let (complete, wait) = oneshot::channel();
        if self.jobs.try_send(AdminJob { op, complete }).is_err() {
            return self.send(frames, self.public_reply(Some("busy"))).await;
        }
        let reply = bounded(async { wait.await.map_err(io::Error::other) }).await?;
        self.send(frames, reply).await
    }

    async fn send(
        &self,
        pipe: &mut FramedRead<ServerSocket, FrameCodec>,
        reply: AdminReply,
    ) -> io::Result<()> {
        let wire = WireReply {
            state: reply.state,
            error: reply.error,
            issued_credential: reply.issued_credential,
        };
        let mut output = serde_json::to_value(wire).map_err(invalid)?;
        stamp(&mut output, &self.identity);
        bounded(send_json(pipe.get_mut(), output)).await
    }

    fn public_reply(&self, error: Option<&str>) -> AdminReply {
        let state = self.state.borrow();
        AdminReply {
            state: (**state).clone(),
            error: error.map(str::to_owned),
            issued_credential: None,
        }
    }
}
