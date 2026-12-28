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
    publisher.run(gate, &settings).await
}

/// Dropping the invitation also withdraws the DNS-SD record.
#[cfg(windows)]
pub(super) fn phone(
    device: &Device,
    link: Link,
    auth: &str,
) -> io::Result<tokio::sync::oneshot::Sender<()>> {
    let publisher = Publisher {
        socket: socket(link)?,
        announcement: Announcement::phone(device, link.ip, auth)?,
        destination: SocketAddrV4::new(GROUP, PORT),
        link,
    };
    let (guard, stop) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        tokio::select! {
            _=stop=>{},
            result=publisher.phone_loop()=>if let Err(error)=result{eprintln!("Phone discovery: {error}")},
        }
        let _ = publisher.advertise(false).await;
    });
    Ok(guard)
}

struct Publisher {
    socket: UdpSocket,
    announcement: Announcement,
    destination: SocketAddrV4,
    link: Link,
}

impl Publisher {
    #[cfg(windows)]
    async fn phone_loop(&self) -> io::Result<()> {
        let mut timer = announcement_timer();
        let mut packet = [0; MAX_PACKET];
        loop {
            tokio::select! {
                _=timer.tick()=>self.advertise(true).await?,
                received=self.socket.recv_from(&mut packet)=>{
                    let (size,source)=received?;
                    self.answer(source,&packet[..size]).await?;
                }
            }
        }
    }

    async fn run(
        &self,
        mut gate: watch::Receiver<PairingState>,
        settings: &watch::Receiver<Arc<Settings>>,
    ) -> io::Result<()> {
        let mut advertise = announcement_timer();
        let mut packet = [0; MAX_PACKET];
        let mut open = gate.borrow_and_update().open();
        loop {
            tokio::select! {
                change = gate.changed() => {
                    if change.is_err() { return Ok(()); }
                    let active = gate.borrow_and_update().open();
                    self.transition(&mut open, active, &mut advertise).await?;
                }
                _ = advertise.tick(), if open => self.advertise(true).await?,
                received = self.socket.recv_from(&mut packet) => {
                    let (size, source) = received?;
                    let allowed = gate.borrow().open();
                    self.home_query(source, &packet[..size], settings, allowed).await?;
                }
            }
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
