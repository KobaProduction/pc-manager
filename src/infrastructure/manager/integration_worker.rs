use domain::integrations::Change;
use interprocess_communication::integrations::{
    AdminReply, AdminState, IntegrationClient, PairingLease,
};
use std::{io, sync::mpsc as desktop, thread};
use tokio::sync::{mpsc, watch};

pub(crate) enum Work {
    #[cfg(windows)]
    Phone(interprocess_communication::integrations::PhoneChange),
    Change(Change),
    PairingCode,
}

pub(crate) enum Event {
    Updated(AdminState),
    Complete {
        pairing: bool,
        result: io::Result<AdminReply>,
    },
    Offline,
}

pub(crate) struct Connection {
    pub requests: mpsc::Sender<Work>,
    pub pairing_visible: watch::Sender<bool>,
    pub events: desktop::Receiver<Event>,
}

struct Worker {
    client: IntegrationClient,
    work: mpsc::Receiver<Work>,
    visible: watch::Receiver<bool>,
    events: desktop::Sender<Event>,
    wake: Box<dyn Fn() + Send>,
}

pub(crate) fn connect(
    client: IntegrationClient,
    wake: impl Fn() + Send + 'static,
) -> io::Result<Connection> {
    let (events, inbox) = desktop::channel();
    let (requests, work) = mpsc::channel(1);
    let (pairing_visible, visible) = watch::channel(false);
    let worker = Worker {
        client,
        work,
        visible,
        events,
        wake: Box::new(wake),
    };
    thread::Builder::new()
        .name("koba-integrations".into())
        .spawn(move || worker.run())?;
    Ok(Connection {
        requests,
        pairing_visible,
        events: inbox,
    })
}

impl Worker {
    fn run(mut self) {
        match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime.block_on(self.follow()),
            Err(_) => self.deliver(Event::Offline),
        }
    }

    fn deliver(&self, event: Event) {
        if self.events.send(event).is_ok() {
            (self.wake)();
        }
    }

    async fn follow(&mut self) {
        while self.subscribe().await.is_err() {
            self.deliver(Event::Offline);
            if !interprocess_communication::wait_for_reconciliation(&mut self.work).await {
                break;
            }
        }
    }

    async fn lease(&mut self) -> Option<PairingLease> {
        if !*self.visible.borrow_and_update() {
            return None;
        }
        self.client.pairing_lease().await.ok()
    }

    async fn subscribe(&mut self) -> io::Result<()> {
        let mut observation = self.client.subscribe().await?;
        let mut lease = self.lease().await;
        loop {
            tokio::select! {
                biased;
                change = self.visible.changed() => {
                    change.map_err(io::Error::other)?;
                    lease = self.lease().await;
                }
                request = self.work.recv() => {
                    let Some(request) = request else { return Ok(()) };
                    self.handle(request,lease.as_ref()).await;
                }
                update = observation.changed() => self.deliver(Event::Updated(update?.state)),
            }
        }
    }

    async fn handle(&self, request: Work, lease: Option<&PairingLease>) {
        let pairing = matches!(request, Work::PairingCode);
        let result = match request {
            #[cfg(windows)]
            Work::Phone(change) => self.client.phone_change(change).await,
            Work::Change(change) => self.client.change(change).await,
            Work::PairingCode if lease.is_some() => self.client.pairing_code().await,
            Work::PairingCode => Err(io::Error::other("pairing page is closed")),
        };
        self.deliver(Event::Complete { pairing, result });
    }
}
