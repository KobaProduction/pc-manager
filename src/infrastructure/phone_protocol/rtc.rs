//! One local, host-only ICE transport. Video never enters the SCTP queue.
use super::{Message, invalid, signal::LABEL};
use std::{
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use str0m::{
    Event, IceConnectionState, Input, Output, Rtc,
    channel::ChannelId,
    media::{KeyframeRequestKind, MediaTime, Mid},
    net::{Protocol, Receive},
};
use tokio::{
    net::{TcpStream, UdpSocket},
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
type Frame = Arc<[u8]>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Controls {
    pub input: bool,
    pub media: bool,
    pub slides: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Grants {
    pub controls: Controls,
    pub screen: bool,
    pub power: bool,
}

pub struct Endpoint {
    /// Both peers support live permissions and versioned monitor selection.
    pub live_display: bool,
    pub registration: Option<String>,
    pub grants: Grants,
    pub comparison: u32,
    pub send: mpsc::Sender<Message>,
    pub receive: mpsc::Receiver<Message>,
    pub frames: mpsc::Receiver<Frame>,
    pub transmit: mpsc::Sender<Frame>,
    pub keyframe: Arc<AtomicBool>,
    worker: JoinHandle<io::Result<()>>,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        self.worker.abort();
    }
}
struct Pipes {
    ready: Option<oneshot::Sender<()>>,
    commands: mpsc::Receiver<Message>,
    incoming: mpsc::Sender<Message>,
    video: mpsc::Receiver<Frame>,
    decoded: mpsc::Sender<Frame>,
    keyframe: Arc<AtomicBool>,
}
impl Pipes {
    fn new(
        ready: oneshot::Sender<()>,
        commands: mpsc::Receiver<Message>,
        incoming: mpsc::Sender<Message>,
        video: mpsc::Receiver<Frame>,
        decoded: mpsc::Sender<Frame>,
    ) -> Self {
        Self {
            ready: Some(ready),
            commands,
            incoming,
            video,
            decoded,
            keyframe: Arc::new(AtomicBool::new(true)),
        }
    }
}
impl Endpoint {
    /// The computer offers the grants for this session. The phone passes None.
    /// # Errors
    /// Fails if authentication, SDP negotiation, ICE or DTLS fails.
    pub async fn connect(stream: TcpStream, pin: &str, grant: Option<Grants>) -> io::Result<Self> {
        Self::connect_named(stream, pin, grant, None).await
    }

    /// # Errors
    /// Returns authentication or negotiation failures before enabling control.
    pub async fn connect_named(
        stream: TcpStream,
        pin: &str,
        grant: Option<Grants>,
        name: Option<&str>,
    ) -> io::Result<Self> {
        let peer = Box::pin(Peer::negotiate(stream, pin, grant, name)).await?;
        let (ready, wait) = oneshot::channel();
        let endpoint = Self::launch(peer, ready);
        wait.await.map_err(|_| invalid("channel"))?;
        Ok(endpoint)
    }

    fn launch(mut peer: Peer, ready: oneshot::Sender<()>) -> Self {
        let (send, commands) = mpsc::channel(128);
        let (incoming, receive) = mpsc::channel(128);
        let (transmit, video) = mpsc::channel(1);
        let (decoded, frames) = mpsc::channel(3);
        let mut pipes = Pipes::new(ready, commands, incoming, video, decoded);
        let keyframe = pipes.keyframe.clone();
        Self {
            live_display: peer.live_display,
            grants: peer.grants,
            registration: peer.registration.take(),
            comparison: peer.comparison,
            send,
            receive,
            frames,
            transmit,
            keyframe,
            worker: tokio::spawn(async move { peer.run(&mut pipes).await }),
        }
    }
}
pub(super) struct Peer {
    pub(super) live_display: bool,
    pub(super) registration: Option<String>,
    pub(super) rtc: Rtc,
    socket: UdpSocket,
    remote: IpAddr,
    pub(super) lease: Option<TcpStream>,
    pub(super) video: Option<Mid>,
    pub(super) grants: Grants,
    pub(super) comparison: u32,
    control: Option<ChannelId>,
    epoch: Instant,
}

impl Peer {
    pub(super) fn new(rtc: Rtc, socket: UdpSocket, remote: IpAddr) -> Self {
        Self {
            rtc,
            socket,
            remote,
            live_display: false,
            registration: None,
            lease: None,
            video: None,
            grants: Grants::default(),
            comparison: 0,
            control: None,
            epoch: Instant::now(),
        }
    }
    async fn run(&mut self, pipes: &mut Pipes) -> io::Result<()> {
        let mut lease = self.lease.take().ok_or_else(|| invalid("lease"))?;
        let mut buf = vec![0; 65536];
        let mut sentinel = [0; 1];
        loop {
            let deadline = self.drain(pipes).await?;
            tokio::select! {
                _=tokio::io::AsyncReadExt::read(&mut lease,&mut sentinel)=>return Ok(()),
                Some(msg)=pipes.commands.recv(), if self.control.is_some()=>self.control(&msg)?,
                result=self.socket.recv_from(&mut buf)=>self.receive(result,&buf)?,
                Some(frame)=pipes.video.recv()=>self.frame(frame)?,
                ()=tokio::time::sleep_until(deadline.into())=>{
                    self.rtc.handle_input(Input::Timeout(Instant::now())).map_err(invalid)?;
                }
            }
        }
    }

    fn receive(&mut self, received: io::Result<(usize, SocketAddr)>, buf: &[u8]) -> io::Result<()> {
        // Windows also reports ICMP port-unreachable for a previous UDP check.
        // Another ICE pair can still work. Let ICE decide whether the route failed.
        match received {
            Ok((length, source)) => self.datagram(source, &buf[..length]),
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => Ok(()),
            Err(error) => Err(error),
        }
    }

    async fn drain(&mut self, pipes: &mut Pipes) -> io::Result<Instant> {
        loop {
            match self.rtc.poll_output().map_err(invalid)? {
                Output::Timeout(deadline) => return Ok(deadline),
                Output::Transmit(packet) => {
                    // Pin the destination IP to the authenticated TCP peer. Never follow
                    // SDP candidates to other machines or to an external relay.
                    if self.remote.is_loopback() && packet.destination.ip() != self.remote {
                        continue;
                    }
                    let destination = SocketAddr::new(self.remote, packet.destination.port());
                    self.socket.send_to(&packet.contents, destination).await?;
                }
                Output::Event(event) => self.event(event, pipes)?,
            }
        }
    }

    fn datagram(&mut self, source: SocketAddr, bytes: &[u8]) -> io::Result<()> {
        if source.ip() != self.remote {
            return Ok(());
        }
        let Ok(contents) = bytes.try_into() else {
            return Ok(());
        };
        let receive = Receive {
            proto: Protocol::Udp,
            source,
            destination: self.socket.local_addr()?,
            contents,
        };
        self.rtc
            .handle_input(Input::Receive(Instant::now(), receive))
            .map_err(invalid)
    }
    fn event(&mut self, event: Event, pipes: &mut Pipes) -> io::Result<()> {
        match event {
            Event::ChannelOpen(id, label) => self.open(id, &label, pipes)?,
            Event::ChannelData(data) if data.binary && Some(data.id) == self.control => {
                self.receive_control(&data.data, pipes)?;
            }
            Event::MediaData(data) => return self.incoming_video(data, pipes),
            Event::KeyframeRequest(_) => pipes.keyframe.store(true, Ordering::Release),
            other => validate(&other)?,
        }
        Ok(())
    }

    fn open(&mut self, id: ChannelId, label: &str, pipes: &mut Pipes) -> io::Result<()> {
        if label != LABEL || self.control.is_some() {
            return Err(invalid("unexpected channel"));
        }
        self.control = Some(id);
        if let Some(ready) = pipes.ready.take() {
            let _ = ready.send(());
        }
        Ok(())
    }

    fn receive_control(&mut self, bytes: &[u8], pipes: &Pipes) -> io::Result<()> {
        let message = Message::decode(bytes)?;
        if let Message::Status(super::Reply::Permissions(grants)) = &message {
            if self.video.is_some() {
                return Err(invalid("unexpected permissions"));
            }
            self.grants = *grants;
        }
        pipes.incoming.try_send(message).map_err(invalid)
    }
    fn incoming_video(&mut self, data: str0m::media::MediaData, pipes: &Pipes) -> io::Result<()> {
        if self.video.is_some() {
            return Err(invalid("unexpected track"));
        }
        if !self.grants.screen || data.data.len() > 2_000_000 {
            return Ok(());
        }
        if (pipes.decoded.try_send(data.data).is_err() || !data.contiguous)
            && let Some(mut writer) = self.rtc.writer(data.mid)
        {
            let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
        }
        Ok(())
    }

    fn control(&mut self, message: &Message) -> io::Result<()> {
        let id = self.control.ok_or_else(|| invalid("control"))?;
        let mut channel = self.rtc.channel(id).ok_or_else(|| invalid("closed"))?;
        if !channel.write(true, &message.encode()).map_err(invalid)? {
            return Err(io::Error::other("SCTP capacity exhausted"));
        }
        Ok(())
    }
    fn frame(&mut self, frame: Frame) -> io::Result<()> {
        let mid = self.video.ok_or_else(|| invalid("video"))?;
        let writer = self.rtc.writer(mid).ok_or_else(|| invalid("writer"))?;
        let pt = writer
            .payload_params()
            .next()
            .ok_or_else(|| invalid("codec"))?
            .pt();
        let now = Instant::now();
        let ticks = now.duration_since(self.epoch).as_micros() * 9 / 100;
        let timestamp = MediaTime::from_90khz(u64::try_from(ticks).map_err(invalid)?);
        writer.write(pt, now, timestamp, frame).map_err(invalid)
    }
}

fn validate(event: &Event) -> io::Result<()> {
    match event {
        Event::IceConnectionStateChange(IceConnectionState::Disconnected)
        | Event::ChannelClose(_) => Err(io::ErrorKind::UnexpectedEof.into()),
        Event::ChannelData(_) => Err(invalid("unexpected track")),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::Ipv4Addr, time::Duration};
    use tokio::{net::TcpListener, time::timeout};

    #[tokio::test]
    async fn phone_starts_ice_without_an_incoming_packet() {
        let (pc, phone) = streams().await;
        let code = crate::invitation().unwrap();
        let pin = code.clone();
        let server = Peer::negotiate(pc, &pin, Some(Grants::default()), None);
        // Keep the offerer silent after SDP negotiation, as behind a NAT.
        let client = tokio::spawn(async move { Endpoint::connect(phone, &code, None).await });
        let host = timeout(Duration::from_secs(5), Box::pin(server))
            .await
            .unwrap()
            .unwrap();
        let mut buf = [0; 1500];
        let first = host.socket.recv_from(&mut buf);
        let (size, _) = timeout(Duration::from_secs(2), first)
            .await
            .unwrap()
            .unwrap();
        client.abort();
        assert!(size >= 20 && buf[4..8] == [0x21, 0x12, 0xa4, 0x42]);
    }

    async fn streams() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let phone = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (pc, _) = listener.accept().await.unwrap();
        (pc, phone)
    }
}
