//! Per-user preference channel. The session remains the only persistence owner.

use std::{collections::BTreeMap, io, path::Path, sync::Arc, thread};

use domain::{
    BuildIdentity,
    preferences::{PreferenceChange, PreferenceSnapshot},
    presets::{Catalog, Preset},
};
use tokio::{
    io::{ReadHalf, WriteHalf},
    sync::{mpsc, oneshot, watch},
    time::Instant,
};
use tokio_util::codec::FramedRead;

use crate::{
    START_DEADLINE, Socket, bounded, local_connect, next_frame, validate_endpoint,
    wait_for_reconciliation, wait_until,
    wire::{self, FrameCodec, send_json as send},
};

mod protocol;
#[cfg(test)]
mod tests;
pub use protocol::project_document;
pub(crate) use protocol::{CatalogDto, Command};
use protocol::{Reply, decode_reply, request};

pub(crate) const PREFERENCE_FRAME_LIMIT: usize = 131_072;
pub(crate) const RESET_DEADLINE: std::time::Duration = std::time::Duration::from_secs(18);

#[derive(Clone)]
pub struct PreferenceChannel {
    endpoint: String,
    identity: BuildIdentity,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreferenceView {
    pub connected: bool,
    pub snapshot: Option<PreferenceSnapshot>,
    pub pending: bool,
    pub error: Option<String>,
    pub presets: Arc<Vec<Preset>>,
    pub catalog: Arc<Catalog>,
    pub active_presets: Arc<BTreeMap<String, String>>,
}

pub struct PreferenceObserver {
    changes: mpsc::Sender<PreferenceRequest>,
    state: watch::Receiver<PreferenceView>,
}

/// `true` acknowledges acceptance by the session, `false` reports rejection.
/// A closed receiver indicates that the connection ended before acknowledging the request.
pub type PresetReceipt = oneshot::Receiver<bool>;

impl PreferenceObserver {
    #[must_use]
    pub fn current(&self) -> PreferenceView {
        self.state.borrow().clone()
    }

    #[must_use]
    pub fn change(&self, change: PreferenceChange) -> bool {
        self.enqueue(Command::Setting(change), None)
    }

    #[must_use]
    pub fn save_presets(&self, revision: u64, presets: Vec<Preset>) -> Option<PresetReceipt> {
        self.preset_request(Command::SavePresets { revision, presets })
    }

    #[must_use]
    pub fn reset_presets(&self, revision: u64) -> Option<PresetReceipt> {
        self.preset_request(Command::ResetPresets { revision })
    }

    fn preset_request(&self, command: Command) -> Option<PresetReceipt> {
        let (receipt, result) = oneshot::channel();
        self.enqueue(command, Some(receipt)).then_some(result)
    }

    fn enqueue(&self, command: Command, receipt: Option<oneshot::Sender<bool>>) -> bool {
        self.changes
            .try_send(PreferenceRequest { command, receipt })
            .is_ok()
    }

    #[must_use]
    pub fn reset_preferences(&self, revision: u64) -> bool {
        self.enqueue(Command::ResetPreferences { revision }, None)
    }

    /// # Errors
    /// Returns an error when the preference worker has stopped.
    pub async fn changed(&mut self) -> io::Result<PreferenceView> {
        self.state.changed().await.map_err(io::Error::other)?;
        Ok(self.state.borrow_and_update().clone())
    }
}

impl PreferenceChannel {
    /// # Errors
    /// Rejects invalid session endpoints.
    pub fn new(endpoint: String, identity: BuildIdentity) -> io::Result<Self> {
        validate_endpoint(&endpoint)?;
        Ok(Self { endpoint, identity })
    }

    /// # Errors
    /// Rejects invalid endpoints and inaccessible or invalid build identities.
    pub fn from_identity_file(endpoint: String, path: &Path) -> io::Result<Self> {
        Self::new(endpoint, crate::read_build_identity(path)?)
    }

    /// # Errors
    /// Reports a failed connection, handshake or read timeout.
    pub async fn read(&self) -> io::Result<PreferenceView> {
        bounded(self.handshake())
            .await
            .map(|(_, snapshot)| snapshot)
    }

    /// # Errors
    /// Reports failure to start the preference worker.
    pub fn observe(&self, notify: impl Fn() + Send + 'static) -> io::Result<PreferenceObserver> {
        let channel = self.clone();
        let (changes, commands) = mpsc::channel(1);
        let (publisher, state) = watch::channel(PreferenceView::default());
        thread::Builder::new()
            .name("pc-manager-preference-client".into())
            .spawn(move || channel.run(commands, &publisher, &notify))?;
        Ok(PreferenceObserver { changes, state })
    }

    fn run(
        &self,
        commands: mpsc::Receiver<PreferenceRequest>,
        publisher: &watch::Sender<PreferenceView>,
        notify: &impl Fn(),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let Err(error) =
            runtime.and_then(|runtime| runtime.block_on(self.follow(commands, publisher, notify)))
        {
            disconnected(publisher, notify, &error);
        }
    }
    async fn handshake(&self) -> io::Result<(PreferenceConnection<'_>, PreferenceView)> {
        let (reader, writer) = tokio::io::split(local_connect(&self.endpoint).await?);
        let mut connection = PreferenceConnection {
            frames: FramedRead::new(reader, FrameCodec(PREFERENCE_FRAME_LIMIT)),
            writer,
            identity: &self.identity,
            id: 0,
            deadline: None,
            receipt: None,
        };
        send(&mut connection.writer, request(&self.identity, 0, None)?).await?;
        let reply = decode_reply(&next_frame(&mut connection.frames).await?, &self.identity)?;
        Ok((connection, reply.initial_view()?))
    }

    async fn follow(
        &self,
        mut commands: mpsc::Receiver<PreferenceRequest>,
        publisher: &watch::Sender<PreferenceView>,
        notify: &impl Fn(),
    ) -> io::Result<()> {
        loop {
            let result = match bounded(self.handshake()).await {
                Ok((connection, snapshot)) => {
                    connection
                        .follow(&mut commands, publisher, notify, snapshot)
                        .await
                }
                Err(error) => Err(error),
            };
            let Err(error) = result else { return Ok(()) };
            disconnected(publisher, notify, &error);
            if !wait_for_reconciliation(&mut commands).await {
                return Ok(());
            }
        }
    }
}

fn disconnected(publisher: &watch::Sender<PreferenceView>, notify: &impl Fn(), error: &io::Error) {
    let mut view = publisher.borrow().clone();
    view.connected = false;
    view.pending = false;
    view.error = Some(error.to_string());
    super::publish(publisher, notify, view);
}

impl Reply {
    fn initial_view(self) -> io::Result<PreferenceView> {
        if !self.ok || self.id != Some(0) {
            return Err(wire::invalid("preference handshake rejected"));
        }
        if self.snapshot.is_none() {
            return Err(wire::invalid("missing preference snapshot"));
        }
        Ok(PreferenceView {
            connected: true,
            snapshot: self.snapshot,
            presets: self.presets,
            catalog: self.catalog,
            active_presets: self.active_presets,
            ..Default::default()
        })
    }
}
struct PreferenceConnection<'a> {
    frames: FramedRead<ReadHalf<Socket>, FrameCodec>,
    writer: WriteHalf<Socket>,
    identity: &'a BuildIdentity,
    id: u64,
    deadline: Option<Instant>,
    receipt: Option<oneshot::Sender<bool>>,
}

impl PreferenceConnection<'_> {
    async fn follow(
        mut self,
        commands: &mut mpsc::Receiver<PreferenceRequest>,
        publisher: &watch::Sender<PreferenceView>,
        notify: &impl Fn(),
        mut view: PreferenceView,
    ) -> io::Result<()> {
        loop {
            super::publish(publisher, notify, view.clone());
            tokio::select! {
                            queued = commands.recv(), if self.deadline.is_none() => {
            let Some(job)=queued else {return Ok(());};
            self.send_request(job).await?;
                                view.error = None;
                                view.pending = true;
                            }
                            frame = next_frame(&mut self.frames) => {
                                self.accept_frame(&frame?, &mut view)?;
                            }
                            () = wait_until(self.deadline) => {
                                return Err(io::Error::new(io::ErrorKind::TimedOut, "preference update was not acknowledged"));
                            }
                        }
        }
    }

    async fn send_request(&mut self, job: PreferenceRequest) -> io::Result<()> {
        let PreferenceRequest { command, receipt } = job;
        let timeout = if matches!(command, Command::ResetPreferences { .. }) {
            RESET_DEADLINE
        } else {
            START_DEADLINE
        };
        self.id = self.id.wrapping_add(1).max(1);
        bounded(send(
            &mut self.writer,
            request(self.identity, self.id, Some(command))?,
        ))
        .await?;
        self.deadline = Some(Instant::now() + timeout);
        self.receipt = receipt;
        Ok(())
    }

    fn accept_frame(&mut self, frame: &str, view: &mut PreferenceView) -> io::Result<()> {
        let reply = decode_reply(frame, self.identity)?;
        if self.deadline.is_some() && reply.id == Some(self.id) {
            self.acknowledge(view, reply.ok && reply.snapshot.is_some());
        }
        if reply.error.as_deref() == Some("save-failed") {
            view.error = Some("preference persistence failed".into());
        }
        view.apply(reply);
        Ok(())
    }
    fn acknowledge(&mut self, view: &mut PreferenceView, accepted: bool) {
        self.deadline = None;
        view.pending = false;
        if !accepted {
            view.error = Some("preference update rejected".into());
        }
        if let Some(receipt) = self.receipt.take() {
            let _ = receipt.send(accepted);
        }
    }
}
impl PreferenceView {
    fn apply(&mut self, reply: Reply) {
        if let Some(snapshot) = reply.snapshot
            && self
                .snapshot
                .is_none_or(|current| current.revision <= snapshot.revision)
        {
            self.snapshot = Some(snapshot);
            self.presets = reply.presets;
            self.catalog = reply.catalog;
            self.active_presets = reply.active_presets;
        }
    }
}
struct PreferenceRequest {
    command: Command,
    receipt: Option<oneshot::Sender<bool>>,
}
