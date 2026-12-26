use application::session::nfc::{self, TagPort};
use std::{io, time::Duration};
use tokio::sync::OwnedSemaphorePermit;

use domain::{
    BuildIdentity,
    nfc::{Snapshot, Status},
};
use interprocess_communication::nfc::{Access, AccessJob, NfcServer};
use tokio::{
    sync::{mpsc, watch},
    time::{MissedTickBehavior, interval},
};

use super::Tag;

pub struct Host {
    server: NfcServer,
    actor: Actor,
    presence: watch::Receiver<Option<bool>>,
}

impl Host {
    pub fn bind(endpoint: &str, identity: BuildIdentity) -> io::Result<Self> {
        let (snapshot, state) = watch::channel(Snapshot::default());
        let (field, presence) = watch::channel(None);
        let (request, access) = mpsc::channel(1);
        let (invalidate, invalidations) = mpsc::channel(1);
        let server = NfcServer::bind(endpoint, identity, state, request)?;
        Ok(Self {
            server,
            presence,
            actor: Actor {
                tag: Tag::new(invalidate),
                access,
                invalidations,
                snapshot,
                field,
            },
        })
    }

    pub fn presence(&self) -> watch::Receiver<Option<bool>> {
        self.presence.clone()
    }

    pub async fn run(self) -> io::Result<()> {
        tokio::try_join!(self.server.run(), self.actor.run())?;
        Ok(())
    }
}

struct Actor {
    tag: Tag,
    access: mpsc::Receiver<AccessJob>,
    invalidations: mpsc::Receiver<()>,
    snapshot: watch::Sender<Snapshot>,
    field: watch::Sender<Option<bool>>,
}

impl Actor {
    async fn run(self) -> io::Result<()> {
        let mut tag = self.tag;
        let mut requests = Requests::new(self.access, self.invalidations);
        while let Some(job) = requests.next().await {
            let (owned, commit) = tokio::task::spawn_blocking(move || {
                let commit = Observation::execute(&mut tag, job);
                (tag, commit)
            })
            .await
            .map_err(io::Error::other)?;
            tag = owned;
            commit.publish(&self.field, &self.snapshot);
        }
        Ok(())
    }
}

struct Requests {
    access: mpsc::Receiver<AccessJob>,
    invalidations: mpsc::Receiver<()>,
    reconcile: tokio::time::Interval,
}
enum Request {
    Sample,
    Access(AccessJob),
}
impl Requests {
    fn new(access: mpsc::Receiver<AccessJob>, invalidations: mpsc::Receiver<()>) -> Self {
        let mut reconcile = interval(Duration::from_secs(10));
        reconcile.set_missed_tick_behavior(MissedTickBehavior::Skip);
        Self {
            access,
            invalidations,
            reconcile,
        }
    }
    async fn next(&mut self) -> Option<Request> {
        loop {
            tokio::select! {
                _ = self.reconcile.tick() => return Some(Request::Sample),
                Some(()) = self.invalidations.recv() => return Some(Request::Sample),
                candidate = self.access.recv() => {
                    let job = candidate?;
                    if !job.operation.abandoned() {
                        return Some(Request::Access(job));
                    }
                }
            }
        }
    }
}

struct Observation {
    state: Snapshot,
    completion: Option<(Completion, OwnedSemaphorePermit)>,
}

impl Observation {
    fn execute(tag: &mut impl TagPort, job: Request) -> Self {
        let Request::Access(AccessJob { operation, slot }) = job else {
            return Self {
                state: tag.read(),
                completion: None,
            };
        };
        let (state, completion) = match operation {
            Access::Write(request, done) => {
                let (status, state) = nfc::write(tag, &request);
                (state, Completion::Write(done, status))
            }
            Access::Refresh(done) => (tag.read(), Completion::Refresh(done)),
        };
        Self {
            state,
            completion: Some((completion, slot)),
        }
    }

    fn publish(self, field: &watch::Sender<Option<bool>>, snapshot: &watch::Sender<Snapshot>) {
        let Self { state, completion } = self;
        let detected = (state.status == Status::Ready)
            .then_some(state.field)
            .flatten();
        publish_change(field, &detected);
        publish_change(snapshot, &state);
        match completion {
            Some((Completion::Write(done, status), _slot)) => {
                let _ = done.send(status);
            }
            Some((Completion::Refresh(done), _slot)) => {
                let _ = done.send(state);
            }
            None => {}
        }
    }
}

fn publish_change<T: Clone + PartialEq>(sender: &watch::Sender<T>, value: &T) {
    sender.send_if_modified(|previous| {
        if previous == value {
            return false;
        }
        previous.clone_from(value);
        true
    });
}

enum Completion {
    Write(
        tokio::sync::oneshot::Sender<domain::nfc::Status>,
        domain::nfc::Status,
    ),
    Refresh(tokio::sync::oneshot::Sender<Snapshot>),
}
