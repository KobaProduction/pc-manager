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
type Latest = Arc<Mutex<Option<ColorImage>>>;

#[derive(Clone)]
pub(super) enum Event {
    Paired(phone_protocol::Ticket),
    Ready(phone_protocol::Grants),
    Frame,
    Sent,
    Volume(Option<(u8, bool)>),
    Denied,
    Failed,
    Rejected,
    Confirm(u32),
    Unreachable,
}
pub(super) struct Link {
    _stop: oneshot::Sender<()>,
    commands: Arc<Commands>,
    frame: Latest,
    pub events: mpsc::Receiver<Event>,
}
struct Sink {
    sender: mpsc::Sender<Event>,
    context: Context,
    frame: Latest,
}

impl Sink {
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

    fn display(&self, image: ColorImage) {
        let mut frame = self
            .frame
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if frame.replace(image).is_none() {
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
        let frame = Latest::default();
        let sink = Sink {
            sender,
            context,
            frame: frame.clone(),
        };
        sink.spawn(address, login, commands.clone(), cancel)?;
        Ok(Self {
            _stop: stop,
            commands,
            events,
            frame,
        })
    }

    pub fn send(&self, command: Command) -> bool {
        self.commands.push(command)
    }
    pub fn take_frame(&self) -> Option<ColorImage> {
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
        if matches!(self,Self::Invite(pin,_) if phone_protocol::nfc_id(pin).is_some()) {
            sink.emit(Event::Confirm(peer.comparison));
            if timeout(Duration::from_secs(50), peer.receive.recv()).await?
                != Some(Message::Status(Reply::Sent))
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        if matches!(self, Self::Invite(..)) {
            let Some(Message::Paired(ticket)) = timeout(DEADLINE, peer.receive.recv()).await?
            else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            sink.emit(Event::Paired(ticket));
        }
        sink.emit(Event::Ready(peer.grants));
        Ok(())
    }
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
        result=video(&mut peer.frames,sink)=>result,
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
        Some(Message::Status(Reply::Pong)) => *pong = Instant::now(),
        Some(Message::Status(Reply::Sent)) => sink.emit(Event::Sent),
        Some(Message::Status(Reply::Denied)) => sink.emit(Event::Denied),
        _ => return Err(io::ErrorKind::UnexpectedEof.into()),
    }
    Ok(())
}

async fn video(frames: &mut queue::Receiver<Arc<[u8]>>, sink: &Sink) -> io::Result<()> {
    let mut decoder = None;
    while let Some(bytes) = frames.recv().await {
        let (codec, image) = tokio::task::spawn_blocking(move || decode(decoder, &bytes))
            .await
            .map_err(io::Error::other)??;
        decoder = Some(codec);
        if let Some(frame) = image {
            sink.display(frame);
        }
    }
    Err(io::ErrorKind::UnexpectedEof.into())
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
mod tests {
    use super::*;
    const TEST_GRANTS: phone_protocol::Grants = phone_protocol::Grants {
        screen: true,
        power: true,
    };
    fn test_link(address: SocketAddrV4, pin: String) -> Link {
        let login = Login::Invite(pin, "Test".into());
        assert_eq!(login.port(), phone_protocol::PORT);
        Link::start(address, login, Context::default()).unwrap()
    }
    const PIN: &str = "1234567890";
    #[test]
    fn phone_nfc_compares_numbers_before_enabling_controls() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            panic!()
        };
        listener.set_nonblocking(true).unwrap();
        let pin = format!("nfc:{}", "ab".repeat(32));
        let link = test_link(address, pin.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            timeout(DEADLINE, nfc_peer(listener, &link, &pin))
                .await
                .unwrap();
        });
    }
    async fn next_event(link: &Link) -> Event {
        loop {
            if let Ok(event) = link.events.try_recv() {
                return event;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    async fn nfc_peer(listener: std::net::TcpListener, link: &Link, pin: &str) {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let grants = phone_protocol::Grants::default();
        let peer = Endpoint::connect(stream, pin, Some(grants)).await.unwrap();
        let next = || next_event(link);
        assert!(matches!(next().await,Event::Confirm(number) if number==peer.comparison));
        assert!(link.events.try_recv().is_err());
        peer.send.send(Message::Status(Reply::Sent)).await.unwrap();
        issue_ticket(&peer).await;
        check_ticket(next().await);
        assert!(matches!(next().await,Event::Ready(g) if !g.screen && !g.power));
    }
    #[test]
    fn encrypted_link_delivers_typed_text_and_screen() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            panic!()
        };
        let task = thread::spawn(move || serve_peer(listener));
        let link = test_link(address, PIN.into());
        let next = || link.events.recv_timeout(DEADLINE).unwrap();
        check_ticket(next());
        assert!(matches!(next(),Event::Ready(g) if g.screen && g.power));
        assert!(link.send(Command::Text("тест".into())));
        assert!(matches!(next(), Event::Sent));
        assert!(matches!(next(), Event::Volume(Some((38, true)))));
        assert!(link.send(Command::Stream(true)));
        assert!(matches!(next(), Event::Frame));
        assert_eq!(link.take_frame().unwrap().size, [128, 64]);
        assert!(link.send(Command::Stream(false)));
        task.join().unwrap();
    }
    fn check_ticket(event: Event) {
        assert!(matches!(event, Event::Paired(ticket) if ticket.valid() && ticket.name=="Test PC"));
    }
    async fn issue_ticket(peer: &Endpoint) {
        assert_eq!(peer.registration.as_deref(), Some("Test"));
        peer.send
            .send(Message::Paired(phone_protocol::Ticket {
                computer: "12".repeat(32),
                name: "Test PC".into(),
                id: "34".repeat(16),
                key: "56".repeat(32),
            }))
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn saved_phone_authenticates_and_renews_without_a_pairing_code() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            panic!()
        };
        let login = Login::Saved("34".repeat(16), "56".repeat(32));
        assert_eq!(login.port(), phone_protocol::RESUME_PORT);
        let link = Link::start(address, login, Context::default()).unwrap();
        timeout(DEADLINE, saved_peer(listener, &link))
            .await
            .unwrap();
    }

    async fn saved_peer(listener: tokio::net::TcpListener, link: &Link) {
        use tokio::io::AsyncReadExt;
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut id = [0; phone_protocol::ID_LEN];
        stream.read_exact(&mut id).await.unwrap();
        assert_eq!(id.as_slice(), "34".repeat(16).as_bytes());
        let mut pc = Endpoint::connect(stream, &"56".repeat(32), Some(TEST_GRANTS))
            .await
            .unwrap();
        assert!(pc.registration.is_none());
        assert!(matches!(next_event(link).await, Event::Ready(_)));
        for _ in 0..2 {
            assert_eq!(pc.receive.recv().await, Some(Message::Input(Command::Ping)));
            pc.send.send(Message::Status(Reply::Pong)).await.unwrap();
        }
    }

    fn serve_peer(listener: std::net::TcpListener) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async { timeout(DEADLINE, peer(listener)).await.unwrap() });
    }
    async fn peer(listener: std::net::TcpListener) {
        listener.set_nonblocking(true).unwrap();
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let (stream, _) = listener.accept().await.unwrap();

        let mut peer = Endpoint::connect(stream, PIN, Some(TEST_GRANTS))
            .await
            .unwrap();
        issue_ticket(&peer).await;
        assert_eq!(
            peer.receive.recv().await,
            Some(Message::Input(Command::Text("тест".into())))
        );
        for reply in [Reply::Sent, Reply::Volume(38, true)] {
            peer.send.send(Message::Status(reply)).await.unwrap();
        }
        expect_stream(&mut peer, true).await;
        send_frame(&peer).await;
        expect_stream(&mut peer, false).await;
    }
    async fn expect_stream(peer: &mut Endpoint, enabled: bool) {
        assert_eq!(
            peer.receive.recv().await,
            Some(Message::Input(Command::Stream(enabled)))
        );
    }
    async fn send_frame(peer: &Endpoint) {
        let mut codec = phone_protocol::video::ScreenEncoder::new().unwrap();
        let bytes = codec
            .encode(&vec![42; 128 * 64 * 3], (128, 64), true)
            .unwrap();
        peer.transmit.send(bytes.into()).await.unwrap();
    }
}
