//! Pairing and authenticated device sessions have independent lifetimes.
use super::{
    Device, Endpoint, PhoneGrants, PhoneRequest, WindowsDesktop, interfaces::Link, mdns,
    phone_store::Entry, protocol_grants, registry::Registry, serve,
};
use interprocess_communication::integrations::{AdminState, PhoneChange};
use phone_protocol::{Message, RESUME_PORT};
use std::{io, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::JoinSet,
    time::timeout,
};

#[derive(Clone)]
pub(in crate::remote) struct Hub {
    pub(super) invitations: Arc<Semaphore>,
    pub(super) device: Arc<Device>,
    pub(super) tag: Option<mdns::Selector>,
    registry: Registry,
    handshakes: Arc<Semaphore>,
}

impl Hub {
    pub async fn new(
        directory: PathBuf,
        public: watch::Sender<Arc<AdminState>>,
        device: Arc<Device>,
        tag: Option<mdns::Selector>,
    ) -> Self {
        Self {
            tag,
            registry: Registry::open(directory, public).await,
            device,
            invitations: Arc::new(Semaphore::new(1)),
            handshakes: Arc::new(Semaphore::new(8)),
        }
    }
    pub fn start(&self, request: PhoneRequest) {
        super::start(request, self.clone());
    }
    pub async fn change(&self, change: PhoneChange) -> Result<Option<String>, &'static str> {
        self.registry
            .change(change)
            .await
            .map(|()| None)
            .map_err(|_| "phone-update-failed")
    }

    pub(super) async fn enroll(
        &self,
        mut endpoint: Endpoint,
        name: String,
        grants: PhoneGrants,
    ) -> io::Result<()> {
        let (ticket, entry) = Registry::prepare(&self.device, name, grants)?;
        endpoint
            .send
            .send(Message::Paired(ticket))
            .await
            .map_err(io::Error::other)?;
        if timeout(Duration::from_secs(15), endpoint.receive.recv()).await? != Some(Message::Stored)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.registry.commit(entry.clone()).await?;
        if endpoint.send.send(Message::Registered).await.is_err() {
            self.registry
                .change(PhoneChange::Revoke(entry.device.id))
                .await?;
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        self.activate(endpoint, entry).await
    }

    async fn activate(&self, endpoint: Endpoint, entry: Entry) -> io::Result<()> {
        let grants = self.registry.attach(entry).await?;
        let registry = self.registry.clone();
        tokio::spawn(async move {
            let _ = serve(
                endpoint,
                grants,
                WindowsDesktop,
                crate::windows_events::display_changes(),
            )
            .await;
            registry.release().await;
        });
        Ok(())
    }

    pub fn listen(&self, links: watch::Receiver<Vec<Link>>) -> JoinSet<()> {
        let mut tasks = JoinSet::new();
        let hub = self.clone();
        tasks.spawn(hub.monitor(links));
        tasks
    }

    async fn monitor(self, mut links: watch::Receiver<Vec<Link>>) {
        let mut enabled = self.registry.enabled.clone();
        let mut listeners = JoinSet::new();
        loop {
            listeners.shutdown().await;
            if *enabled.borrow_and_update() {
                for link in links
                    .borrow_and_update()
                    .iter()
                    .filter(|l| l.ip.is_private())
                {
                    listeners.spawn(self.clone().listener(*link));
                }
            }
            tokio::select! {
                result=enabled.changed()=>if result.is_err(){break;},
                result=links.changed()=>if result.is_err(){break;},
            }
        }
    }

    async fn listener(self, link: Link) {
        let Ok(listener) = TcpListener::bind((link.ip, RESUME_PORT)).await else {
            eprintln!("Cannot listen on phone reconnection port");
            return;
        };
        let _discovery = mdns::phone(self.device.clone(), link, "trusted", None);
        while let Ok((stream, SocketAddr::V4(peer))) = listener.accept().await {
            if link.contains(*peer.ip()) && peer.ip().is_private() {
                self.accept(stream);
            }
        }
    }
    fn accept(&self, stream: TcpStream) {
        let Ok(permit) = self.handshakes.clone().try_acquire_owned() else {
            return;
        };
        let hub = self.clone();
        tokio::spawn(async move {
            let _slot = permit;
            let _ = timeout(Duration::from_secs(14), hub.resume(stream)).await;
        });
    }
    async fn resume(&self, mut stream: TcpStream) -> io::Result<()> {
        stream.set_nodelay(true)?;
        let mut bytes = [0; phone_protocol::ID_LEN];
        stream.read_exact(&mut bytes).await?;
        let id = String::from_utf8(bytes.to_vec()).map_err(io::Error::other)?;
        let entry = self.registry.lookup(id).await?;
        let grants = protocol_grants(entry.device.grants);
        let endpoint = Endpoint::connect(stream, &entry.key, Some(grants)).await?;
        self.activate(endpoint, entry).await
    }
}

#[cfg(test)]
#[path = "phone_resume_tests.rs"]
mod tests;
