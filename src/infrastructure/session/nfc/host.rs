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
                #[cfg(windows)]
                phone: PhoneEvents::new(),
                access,
                invalidations,
                snapshot,
                field,
            },
        })
    }

    #[cfg(windows)]
    pub fn on_phone_tap(&mut self, action: impl FnMut() + Send + 'static) {
        self.actor.phone.tap = Some(Box::new(action));
    }

    #[cfg(windows)]
    pub fn phone_selector(&self) -> watch::Receiver<Option<[u8; 8]>> {
        self.actor.phone.selector.subscribe()
    }
    pub fn presence(&self) -> watch::Receiver<Option<bool>> {
        self.presence.clone()
    }

    pub async fn run(self) -> io::Result<()> {
        tokio::try_join!(self.server.run(), self.actor.run())?;
        Ok(())
    }
}

#[cfg(windows)]
type PhoneTap = Box<dyn FnMut() + Send>;

#[cfg(windows)]
struct PhoneEvents {
    tap: Option<PhoneTap>,
    selector: watch::Sender<Option<[u8; 8]>>,
}
#[cfg(windows)]
impl PhoneEvents {
    fn new() -> Self {
        Self {
            tap: None,
            selector: watch::channel(None).0,
        }
    }
}
struct Actor {
    tag: Tag,
    #[cfg(windows)]
    phone: PhoneEvents,
    access: mpsc::Receiver<AccessJob>,
    invalidations: mpsc::Receiver<()>,
    snapshot: watch::Sender<Snapshot>,
    field: watch::Sender<Option<bool>>,
}

impl Actor {
    async fn run(self) -> io::Result<()> {
        let mut tag = self.tag;
        #[cfg(windows)]
        let mut phone = self.phone;
        let mut requests = Requests::new(self.access, self.invalidations);
        while let Some(job) = requests.next().await {
            let (owned, commit) = tokio::task::spawn_blocking(move || {
                let commit = Observation::execute(&mut tag, job);
                (tag, commit)
            })
            .await
            .map_err(io::Error::other)?;
            tag = owned;
            #[cfg(windows)]
            commit.activate(*self.field.borrow(), &mut phone);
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
    #[cfg(windows)]
    fn activate(&self, previous: Option<bool>, phone: &mut PhoneEvents) {
        let hint = self
            .state
            .phone_token()
            .and_then(|token| token[..8].try_into().ok());
        publish_change(&phone.selector, &hint);
        if let Some(action) = &mut phone.tap
            && self.phone_tap(previous)
        {
            action();
        }
    }
    #[cfg(windows)]
    fn phone_tap(&self, previous: Option<bool>) -> bool {
        previous == Some(false)
            && self.state.field == Some(true)
            && self.state.phone_token().is_some()
    }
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

#[cfg(all(test, windows))]
#[test]
fn phone_tap_requires_field_edge_and_first_record() {
    use domain::nfc::ndef::{Record, encode};
    let mut event = Observation {
        state: Snapshot {
            status: Status::Ready,
            field: Some(true),
            ..Snapshot::default()
        },
        completion: None,
    };
    assert!(!event.phone_tap(Some(false)));
    let tag = Record::phone(&[37; 32]);
    event.state.content = encode(&[Record::text("Test", "en").unwrap(), tag.clone()]).unwrap();
    assert!(!event.phone_tap(Some(false)));
    event.state.content = encode(&[tag]).unwrap();
    assert!(!event.phone_tap(None));
    assert!(!event.phone_tap(Some(true)));
    assert!(event.phone_tap(Some(false)));
}
