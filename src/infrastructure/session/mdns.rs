use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Arc,
    time::Duration,
};

use super::config::Settings;
use super::discovery::{Announcement, address_reply};
use super::interfaces::Link;
use crate::device_identity::Device;
use interprocess_communication::integrations::PairingState;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::{
    net::UdpSocket,
    sync::watch,
    task::JoinSet,
    time::{MissedTickBehavior, interval},
};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const PORT: u16 = 5353;
const TTL: u32 = 120;
const MAX_PACKET: usize = 2_048;

pub async fn publish(
    device: Arc<Device>,
    port: u16,
    addresses: Vec<Link>,
    gate: watch::Receiver<PairingState>,
    settings: watch::Receiver<Arc<Settings>>,
) {
    let mut tasks = JoinSet::new();
    for link in addresses {
        let local = gate.clone();
        let settings = settings.clone();
        let device = device.clone();
        tasks.spawn(async move {
            if let Err(error) = link_service(&device, port, link, local, settings).await {
                eprintln!("Koba Home Assistant IPv4 discovery on {}: {error}", link.ip);
            }
        });
    }
    while tasks.join_next().await.is_some() {}
}

async fn link_service(
    device: &Device,
    port: u16,
    link: Link,
    gate: watch::Receiver<PairingState>,
    settings: watch::Receiver<Arc<Settings>>,
) -> io::Result<()> {
    let publisher = Publisher {
        socket: socket(link)?,
        announcement: Announcement::new(device, link.ip, port)?,
        destination: SocketAddrV4::new(GROUP, PORT),
        link,
    };
    publisher.run(Visibility::Home { gate, settings }).await
}

#[cfg(windows)]
pub(super) type Selector = watch::Receiver<Option<[u8; 8]>>;

/// The last receiver owns discovery. The TCP listener survives publication failures.
#[cfg(windows)]
pub(super) fn phone(
    device: Arc<Device>,
    link: Link,
    auth: &'static str,
    mut selector: Option<Selector>,
) -> watch::Receiver<bool> {
    let (state, visibility) = watch::channel(false);
    tokio::spawn(async move {
        while !state.is_closed() {
            let tag = selector.as_mut().and_then(current_tag);
            let publication = phone_publisher(&device, link, auth, tag);
            if let Ok(publisher) = publication {
                let sent = publisher.announce_phone(&state, &mut selector).await;
                let _ = publisher.advertise(false).await;
                if sent.is_ok() {
                    continue;
                }
            } else {
                state.send_replace(false);
            }
            tokio::select! {()=state.closed()=>break,()=tokio::time::sleep(Duration::from_secs(5))=>{}}
        }
    });
    visibility
}

#[cfg(windows)]
fn current_tag(source: &mut Selector) -> Option<[u8; 8]> {
    *source.borrow_and_update()
}

#[cfg(windows)]
fn phone_publisher(
    device: &Device,
    link: Link,
    auth: &str,
    tag: Option<[u8; 8]>,
) -> io::Result<Publisher> {
    Ok(Publisher {
        socket: socket(link)?,
        announcement: Announcement::phone(device, link.ip, auth, tag)?,
        destination: SocketAddrV4::new(GROUP, PORT),
        link,
    })
}

#[cfg(windows)]
async fn changed_selector(source: &mut Option<Selector>) {
    let Some(value) = source else {
        return std::future::pending().await;
    };
    if value.changed().await.is_err() {
        *source = None;
    }
}

struct Publisher {
    socket: UdpSocket,
    announcement: Announcement,
    destination: SocketAddrV4,
    link: Link,
}

enum Visibility {
    Home {
        gate: watch::Receiver<PairingState>,
        settings: watch::Receiver<Arc<Settings>>,
    },
    #[cfg(windows)]
    Phone,
}

impl Visibility {
    fn timer(&self) -> tokio::time::Interval {
        let timer = announcement_timer();
        match self {
            Self::Home { .. } => timer,
            #[cfg(windows)]
            Self::Phone => {
                let mut delayed = timer;
                delayed.reset();
                delayed
            }
        }
    }
    fn open(&self) -> bool {
        match self {
            Self::Home { gate, .. } => gate.borrow().open(),
            #[cfg(windows)]
            Self::Phone => true,
        }
    }

    async fn changed(&mut self) -> Option<bool> {
        match self {
            Self::Home { gate, .. } => {
                gate.changed().await.ok()?;
                Some(gate.borrow_and_update().open())
            }
            #[cfg(windows)]
            Self::Phone => std::future::pending().await,
        }
    }
}

#[cfg(windows)]
async fn visibility_during(
    state: &watch::Sender<bool>,
    initial: io::Result<()>,
    active: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    state.send_replace(initial.is_ok());
    initial?;
    let result = active.await;
    state.send_replace(false);
    result
}

impl Publisher {
    #[cfg(windows)]
    async fn announce_phone(
        &self,
        state: &watch::Sender<bool>,
        selector: &mut Option<Selector>,
    ) -> io::Result<()> {
        let initial = self.advertise(true).await;
        let active = async {
            tokio::select! {
                ()=state.closed()=>Ok(()),
                ()=changed_selector(selector)=>Ok(()),
                result=self.run(Visibility::Phone)=>result,
            }
        };
        visibility_during(state, initial, active).await
    }

    async fn run(&self, mut visibility: Visibility) -> io::Result<()> {
        let mut timer = visibility.timer();
        let mut packet = [0; MAX_PACKET];
        let mut open = visibility.open();
        loop {
            tokio::select! {
                change = visibility.changed() => {
                    let Some(active) = change else {return Ok(())};
                    self.transition(&mut open, active, &mut timer).await?;
                }
                _ = timer.tick(), if open => self.advertise(true).await?,
                received = self.socket.recv_from(&mut packet) => {
                    let (size, source) = received?;
                    self.query(source, &packet[..size], &visibility).await?;
                }
            }
        }
    }

    async fn query(
        &self,
        source: SocketAddr,
        packet: &[u8],
        visibility: &Visibility,
    ) -> io::Result<()> {
        match visibility {
            Visibility::Home { settings, .. } => {
                self.home_query(source, packet, settings, visibility.open())
                    .await
            }
            #[cfg(windows)]
            Visibility::Phone => self.answer(source, packet).await,
        }
    }

    async fn home_query(
        &self,
        source: SocketAddr,
        packet: &[u8],
        settings: &watch::Receiver<Arc<Settings>>,
        pairing: bool,
    ) -> io::Result<()> {
        let Some(peer) = self.local_peer(source) else {
            return Ok(());
        };
        let response = address_reply(
            packet,
            self.link.ip,
            &settings.borrow().home_assistant,
            peer.port() != PORT,
        );
        if let Some((reply, unicast)) = response {
            let target = if unicast { peer } else { self.destination };
            self.socket.send_to(&reply, target).await?;
        } else if pairing {
            self.answer(source, packet).await?;
        }
        Ok(())
    }

    async fn transition(
        &self,
        open: &mut bool,
        active: bool,
        timer: &mut tokio::time::Interval,
    ) -> io::Result<()> {
        if *open != active {
            self.advertise(active).await?;
            *open = active;
            timer.reset();
        }
        Ok(())
    }

    async fn advertise(&self, open: bool) -> io::Result<()> {
        let ttl = if open { TTL } else { 0 };
        let packet = self.announcement.response(ttl, None)?;
        self.socket.send_to(&packet, self.destination).await?;
        Ok(())
    }

    fn local_peer(&self, source: SocketAddr) -> Option<SocketAddrV4> {
        let SocketAddr::V4(peer) = source else {
            return None;
        };
        self.link.contains(*peer.ip()).then_some(peer)
    }

    async fn answer(&self, source: SocketAddr, packet: &[u8]) -> io::Result<()> {
        let Some(source) = self.local_peer(source) else {
            return Ok(());
        };
        let Some(question) = self.announcement.question(packet) else {
            return Ok(());
        };
        let direct = source.port() != PORT;
        let target = if direct || question.unicast {
            source
        } else {
            self.destination
        };
        let echo = direct.then_some(&packet[..question.end]);
        let response = self.announcement.response(TTL, echo)?;
        self.socket.send_to(&response, target).await?;
        Ok(())
    }
}

fn socket(link: Link) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
    socket.set_multicast_if_v4(&link.ip)?;
    socket.set_multicast_ttl_v4(255)?;
    socket.set_multicast_loop_v4(true)?;
    socket.join_multicast_v4(&GROUP, &link.ip)?;
    socket.set_nonblocking(true)?;
    UdpSocket::from_std(socket.into())
}
fn announcement_timer() -> tokio::time::Interval {
    let mut timer = interval(Duration::from_secs(30));
    timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
    timer
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn phone_mdns_answers_android_browse_on_the_requesting_link() {
        let local = Ipv4Addr::LOCALHOST;
        let client = UdpSocket::bind((local, 0)).await.unwrap();
        let server = publisher().await;
        let query = b"\x12\x34\0\0\0\x01\0\0\0\0\0\0\x0b_koba-phone\x04_tcp\x05local\0\0\x0c\0\x01";
        server
            .answer(client.local_addr().unwrap(), query)
            .await
            .unwrap();
        let mut bytes = [0; MAX_PACKET];
        let size = tokio::time::timeout(Duration::from_secs(2), client.recv(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        let packet = &bytes[..size];
        assert_eq!(&packet[..2], &query[..2]);
        for item in ["auth=code", "v=2", "name=Laptop", "_koba-phone"] {
            assert!(packet.windows(item.len()).any(|s| s == item.as_bytes()));
        }
    }

    #[tokio::test]
    async fn phone_mdns_ignores_queries_from_another_link() {
        let server = publisher().await;
        let outside = "192.168.3.8:5353".parse().unwrap();
        assert!(server.local_peer(outside).is_none());
    }

    #[tokio::test]
    async fn failed_send_does_not_publish_visibility() {
        let (state, visible) = watch::channel(false);
        let failed = Err(io::Error::other("initial send failed"));
        let idle = std::future::ready(Ok(()));
        assert!(visibility_during(&state, failed, idle).await.is_err());
        assert!(visible.has_changed().unwrap());
        assert!(!*visible.borrow());
    }

    #[tokio::test]
    async fn failure_after_announcement_clears_visibility() {
        let (state, visible) = watch::channel(false);
        let active = async {
            assert!(*visible.borrow());
            Err(io::Error::other("interface lost"))
        };
        assert!(visibility_during(&state, Ok(()), active).await.is_err());
        assert!(!*visible.borrow());
    }

    #[tokio::test]
    async fn selector_removal_withdraws_only_the_advertisement() {
        let (source, tag) = watch::channel(Some([1; 8]));
        let mut selector = Some(tag);
        let (state, mut visible) = watch::channel(false);
        let mut server = publisher().await;
        let receiver = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        server.destination =
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, receiver.local_addr().unwrap().port());
        let change = async {
            visible.changed().await.unwrap();
            assert!(*visible.borrow());
            source.send(None).unwrap();
        };
        let run = async { tokio::join!(server.announce_phone(&state, &mut selector), change) };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), run)
            .await
            .unwrap();
        result.unwrap();
        assert_eq!(*selector.unwrap().borrow(), None);
    }

    async fn publisher() -> Publisher {
        let local = Ipv4Addr::LOCALHOST;
        let device = Device {
            id: "ab".repeat(32),
            name: "Laptop".into(),
        };
        Publisher {
            socket: UdpSocket::bind((local, 0)).await.unwrap(),
            announcement: Announcement::phone(&device, local, "code", None).unwrap(),
            destination: SocketAddrV4::new(GROUP, PORT),
            link: Link {
                ip: local,
                prefix_length: 8,
                mac: None,
                has_gateway: false,
            },
        }
    }
}
