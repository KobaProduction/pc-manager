use super::commands::Commands;
use egui::{ColorImage, Context};
use phone_protocol::{Command, Endpoint, Message, Reply, video::ScreenDecoder};
use std::{
    io,
    net::SocketAddrV4,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::{mpsc as queue, oneshot},
    time::{Instant, interval, timeout},
};

const DEADLINE: Duration = Duration::from_secs(15);
type Latest = Arc<Mutex<Option<(u32, ColorImage)>>>;

#[derive(Clone)]
pub(super) enum Event {
    Paired(phone_protocol::Ticket),
    Ready(phone_protocol::Grants),
    Permissions(phone_protocol::Grants),
    Displays(u8, u8, u32),
    Frame,
    Sent,
    Volume(Option<(u8, bool)>),
    Denied,
    Failed,
    Rejected,
    Confirm(u32),
    Unreachable,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decision {
    Waiting,
    Confirm(u32),
    Stored,
}
pub(super) struct Link {
    _stop: oneshot::Sender<()>,
    consent: tokio::sync::watch::Sender<Decision>,
    commands: Arc<Commands>,
    frame: Latest,
    pub events: mpsc::Receiver<Event>,
}
struct Sink {
    consent: tokio::sync::watch::Receiver<Decision>,
    sender: mpsc::Sender<Event>,
    context: Context,
    frame: Latest,
}

impl Sink {
    fn new(
        sender: mpsc::Sender<Event>,
        context: Context,
        consent: tokio::sync::watch::Receiver<Decision>,
    ) -> Self {
        Self {
            sender,
            context,
            consent,
            frame: Latest::default(),
        }
    }

    fn spawn(
        self,
        address: SocketAddrV4,
        login: Login,
        input: Arc<Commands>,
        cancel: oneshot::Receiver<()>,
    ) -> io::Result<()> {
        thread::Builder::new()
            .name("computer-link".into())
            .spawn(move || {
                if let Err(error) = worker(address, &login, &input, &self, cancel) {
                    self.emit(match error.kind() {
                        io::ErrorKind::PermissionDenied => Event::Rejected,
                        io::ErrorKind::NotConnected => Event::Unreachable,
                        _ => Event::Failed,
                    });
                }
            })?;
        Ok(())
    }

    fn emit(&self, event: Event) {
        if self.sender.send(event).is_ok() {
            self.context.request_repaint();
        }
    }

    fn permissions(&self, grants: phone_protocol::Grants) {
        let event = Event::Permissions(grants);
        if grants.screen {
            self.emit(event);
        } else {
            self.reset_video(event);
        }
    }
    fn reset_video(&self, event: Event) {
        *self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.emit(event);
    }
    fn display(&self, serial: u32, image: ColorImage) {
        let mut frame = self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if frame.replace((serial, image)).is_none() {
            drop(frame);
            self.emit(Event::Frame);
        }
    }
}

impl Link {
    pub fn start(address: SocketAddrV4, login: Login, context: Context) -> io::Result<Self> {
        let (stop, cancel) = oneshot::channel();
        let (sender, events) = mpsc::channel();
        let commands = Arc::new(Commands::default());
        let (consent, response) = tokio::sync::watch::channel(Decision::Waiting);
        let sink = Sink::new(sender, context, response);
        let frame = sink.frame.clone();
        sink.spawn(address, login, commands.clone(), cancel)?;
        Ok(Self {
            _stop: stop,
            consent,
            commands,
            events,
            frame,
        })
    }

    pub fn confirm(&self, number: u32) {
        let _ = self.consent.send(Decision::Confirm(number));
    }

    pub fn stored(&self) {
        let _ = self.consent.send(Decision::Stored);
    }
    pub fn send(&self, command: Command) -> bool {
        self.commands.push(command)
    }
    pub fn take_frame(&self) -> Option<(u32, ColorImage)> {
        self.frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

fn worker(
    address: SocketAddrV4,
    login: &Login,
    receiver: &Commands,
    sink: &Sink,
    cancel: oneshot::Receiver<()>,
) -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        tokio::select! {
            biased;
            _=cancel=>Ok(()),
            result=run(address,login,receiver,sink)=>result,
        }
    })
}
pub(super) enum Login {
    Invite(String, String),
    Saved(String, String),
}

impl Login {
    pub fn port(&self) -> u16 {
        match self {
            Self::Invite(..) => phone_protocol::PORT,
            Self::Saved(..) => phone_protocol::RESUME_PORT,
        }
    }
    async fn connect(&self, address: SocketAddrV4) -> io::Result<Endpoint> {
        use tokio::io::AsyncWriteExt;
        let mut stream = timeout(Duration::from_secs(5), TcpStream::connect(address))
            .await
            .map_err(|_| io::ErrorKind::NotConnected)?
            .map_err(|_| io::ErrorKind::NotConnected)?;
        stream.set_nodelay(true)?;
        match self {
            Self::Invite(pin, name) => Endpoint::connect_named(stream, pin, None, Some(name)).await,
            Self::Saved(id, key) => {
                stream.write_all(id.as_bytes()).await?;
                Endpoint::connect(stream, key, None).await
            }
        }
    }

    async fn ready(&self, peer: &mut Endpoint, sink: &Sink) -> io::Result<()> {
        if let Self::Invite(pin, _) = self {
            let expected = phone_protocol::nearby_computer(pin);
            if expected.is_some() {
                timeout(Duration::from_secs(50), compare(peer, sink)).await??;
            }
            let Some(Message::Paired(ticket)) = timeout(DEADLINE, peer.receive.recv()).await?
            else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            if expected.is_some_and(|id| id != ticket.computer) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            persist(peer, sink, ticket).await?;
        }
        sink.emit(Event::Ready(peer.grants));
        Ok(())
    }
}

async fn persist(
    peer: &mut Endpoint,
    sink: &Sink,
    ticket: phone_protocol::Ticket,
) -> io::Result<()> {
    timeout(DEADLINE, store_ticket(peer, sink, ticket)).await?
}
async fn store_ticket(
    peer: &mut Endpoint,
    sink: &Sink,
    ticket: phone_protocol::Ticket,
) -> io::Result<()> {
    let mut receipt = sink.consent.clone();
    receipt.mark_unchanged();
    sink.emit(Event::Paired(ticket));
    tokio::select! {
        _=peer.receive.recv()=>return Err(io::ErrorKind::BrokenPipe.into()),
        result=receipt.changed()=>result.map_err(io::Error::other)?,
    }
    if *receipt.borrow() != Decision::Stored {
        return Err(io::ErrorKind::InvalidData.into());
    }
    peer.send
        .send(Message::Stored)
        .await
        .map_err(io::Error::other)?;
    if peer.receive.recv().await != Some(Message::Registered) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

async fn compare(peer: &mut Endpoint, sink: &Sink) -> io::Result<()> {
    let mut consent = sink.consent.clone();
    sink.emit(Event::Confirm(peer.comparison));
    tokio::select! {
        _=peer.receive.recv()=>return Err(io::ErrorKind::PermissionDenied.into()),
        result=consent.changed()=>result.map_err(io::Error::other)?,
    }
    if *consent.borrow() != Decision::Confirm(peer.comparison) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    peer.send
        .send(Message::Confirm)
        .await
        .map_err(io::Error::other)?;
    if peer.receive.recv().await != Some(Message::Confirm) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

async fn run(
    address: SocketAddrV4,
    login: &Login,
    commands: &Commands,
    sink: &Sink,
) -> io::Result<()> {
    let mut peer = timeout(DEADLINE, login.connect(address)).await??;
    login.ready(&mut peer, sink).await?;
    tokio::select! {
        result=control(commands,sink,&peer.send,&mut peer.receive)=>result,
        result=video(&mut peer.frames,sink,peer.live_display)=>result,
    }
}

async fn control(
    commands: &Commands,
    sink: &Sink,
    send: &queue::Sender<Message>,
    receive: &mut queue::Receiver<Message>,
) -> io::Result<()> {
    let mut heartbeat = interval(Duration::from_secs(4));
    heartbeat.tick().await;
    let mut pong = Instant::now();
    loop {
        let command = tokio::select! {
            next=commands.next()=>next,
            status=receive.recv()=>{ack(status.as_ref(),sink,&mut pong)?;continue;}
            _=heartbeat.tick()=>{
                if pong.elapsed()>=Duration::from_secs(12){return Err(io::ErrorKind::TimedOut.into());}
                Command::Ping
            }
        };
        timeout(Duration::from_secs(2), send.send(Message::Input(command)))
            .await?
            .map_err(io::Error::other)?;
    }
}

fn ack(status: Option<&Message>, sink: &Sink, pong: &mut Instant) -> io::Result<()> {
    match status {
        Some(Message::Status(Reply::Volume(n, m))) => sink.emit(Event::Volume(Some((*n, *m)))),
        Some(Message::Status(Reply::NoAudio)) => sink.emit(Event::Volume(None)),
        Some(Message::Status(Reply::Permissions(grants))) => sink.permissions(*grants),
        Some(Message::Status(Reply::Displays(index, count, id))) => {
            sink.reset_video(Event::Displays(*index, *count, *id));
        }
        Some(Message::Status(Reply::Pong)) => *pong = Instant::now(),
        Some(Message::Status(Reply::Sent)) => sink.emit(Event::Sent),
        Some(Message::Status(Reply::Denied)) => sink.emit(Event::Denied),
        _ => return Err(io::ErrorKind::UnexpectedEof.into()),
    }
    Ok(())
}

async fn video(frames: &mut queue::Receiver<Arc<[u8]>>, sink: &Sink, live: bool) -> io::Result<()> {
    let mut decoder = None;
    let mut serial = 0;
    while let Some(bytes) = frames.recv().await {
        let Some((id, offset)) = frame_header(&bytes, live, serial) else {
            continue;
        };
        let previous = decoder.filter(|_| id == serial);
        serial = id;
        let (codec, image) =
            tokio::task::spawn_blocking(move || decode(previous, &bytes[offset..]))
                .await
                .map_err(io::Error::other)??;
        decoder = Some(codec);
        if let Some(frame) = image {
            sink.display(id, frame);
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
}

fn frame_header(bytes: &[u8], live: bool, current: u32) -> Option<(u32, usize)> {
    if !live {
        return Some((0, 0));
    }
    let (id, frame) = phone_protocol::video::split_display(bytes)?;
    (id >= current).then_some((id, bytes.len() - frame.len()))
}

fn decode(
    decoder: Option<ScreenDecoder>,
    bytes: &[u8],
) -> io::Result<(ScreenDecoder, Option<ColorImage>)> {
    let mut decoder = match decoder {
        Some(codec) => codec,
        None => ScreenDecoder::new()?,
    };
    // A lost reference frame can be recovered by the next IDR.
    let frame = decoder
        .decode(bytes)
        .ok()
        .flatten()
        .map(|pic| ColorImage::from_rgb(pic.size, &pic.rgb));
    Ok((decoder, frame))
}

#[cfg(test)]
#[path = "connection_tests.rs"]
mod tests;
