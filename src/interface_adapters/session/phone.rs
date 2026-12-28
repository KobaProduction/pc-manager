use super::{interfaces, mdns, phone_desktop::WindowsDesktop};
use crate::device_identity::Device;
use application::session::phone::{self, Action, Output};
use interprocess_communication::integrations::{PhoneEvent, PhoneRequest};
use phone_protocol::{Command, Endpoint, Message, PORT, Reply, invitation};
use std::{io, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

const INVITATION: Duration = Duration::from_mins(2);
const SESSION: Duration = Duration::from_hours(1);
const IDLE: Duration = Duration::from_secs(12);

pub(super) fn start(mut request: PhoneRequest, slot: Arc<Semaphore>, device: Arc<Device>) {
    let Ok(permit) = slot.try_acquire_owned() else {
        let _ = request.events.try_send(PhoneEvent::Busy);
        return;
    };
    tokio::spawn(async move {
        let _permit = permit;
        let consent = request.approval.take();
        tokio::select! {
            biased;
            ()=request.events.closed()=>{},
            result=run(&request,&device,consent)=>{
                let event=result.unwrap_or(PhoneEvent::Failed);
                let _=request.events.send(event).await;
            }
        }
    });
}

async fn run(
    request: &PhoneRequest,
    device: &Device,
    mut consent: Option<tokio::sync::oneshot::Receiver<()>>,
) -> io::Result<PhoneEvent> {
    let link = interface(request.address).await?;
    let key = AccessKey::new(request.password.as_deref())?;
    let listener = TcpListener::bind((link.ip, PORT)).await?;
    let mut advertisement = Some(device);
    loop {
        let waiting = key.wait(&listener, link, request, advertisement.take());
        let pair = match waiting.await? {
            Ok(pair) => pair,
            Err(event) => return Ok(event),
        };
        if key.nfc() {
            approve_tap(request, &pair, consent.take()).await?;
        }
        let event = connected(request, pair.1, pair.0).await;
        if !key.reusable() {
            return event;
        }
    }
}

async fn approve_tap(
    request: &PhoneRequest,
    (endpoint, peer): &Peer,
    consent: Option<tokio::sync::oneshot::Receiver<()>>,
) -> io::Result<()> {
    let approval = consent.ok_or(io::ErrorKind::PermissionDenied)?;
    report(request, PhoneEvent::Approval(*peer, endpoint.comparison)).await?;
    confirm_phone(approval, endpoint).await
}

async fn connected(
    request: &PhoneRequest,
    peer: std::net::Ipv4Addr,
    endpoint: Endpoint,
) -> io::Result<PhoneEvent> {
    report(request, PhoneEvent::Connected(peer)).await?;
    session(endpoint, request).await
}
struct AccessKey {
    pin: String,
    auth: String,
}
type Peer = (Endpoint, std::net::Ipv4Addr);
impl AccessKey {
    fn new(secret: Option<&str>) -> io::Result<Self> {
        let Some(value) = secret else {
            return Ok(Self {
                pin: invitation()?,
                auth: "code".to_owned(),
            });
        };
        if !phone_protocol::valid_password(value) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let auth = phone_protocol::nfc_id(value)
            .map_or_else(|| "password".to_owned(), |id| format!("nfc-{id}"));
        Ok(Self {
            pin: value.to_owned(),
            auth,
        })
    }
    fn nfc(&self) -> bool {
        self.auth.starts_with("nfc-")
    }
    fn reusable(&self) -> bool {
        self.auth == "password"
    }
    async fn wait(
        &self,
        listener: &TcpListener,
        link: interfaces::Link,
        request: &PhoneRequest,
        device: Option<&Device>,
    ) -> io::Result<Result<Peer, PhoneEvent>> {
        let discovery = device.map(|d| mdns::phone(d, link, &self.auth));
        if matches!(discovery, Some(Err(_))) {
            report(request, PhoneEvent::DiscoveryFailed).await?;
        }
        let event = if self.auth == "code" {
            PhoneEvent::Listening(self.pin.clone())
        } else {
            PhoneEvent::Waiting
        };
        report(request, event).await?;
        let duration = if self.reusable() { SESSION } else { INVITATION };
        let Ok(attempt) = timeout(duration, authenticate(listener, link, request, &self.pin)).await
        else {
            return Ok(Err(PhoneEvent::Expired));
        };
        Ok(attempt?.ok_or(PhoneEvent::TooManyAttempts))
    }
}

async fn confirm_phone(
    consent: tokio::sync::oneshot::Receiver<()>,
    endpoint: &Endpoint,
) -> io::Result<()> {
    timeout(Duration::from_secs(45), consent)
        .await?
        .map_err(|_| io::ErrorKind::PermissionDenied)?;
    endpoint
        .send
        .send(Message::Status(Reply::Sent))
        .await
        .map_err(io::Error::other)
}

fn grants(request: &PhoneRequest) -> phone_protocol::Grants {
    phone_protocol::Grants {
        screen: request.grants.screen,
        power: request.grants.power,
    }
}

async fn authenticate(
    listener: &TcpListener,
    link: interfaces::Link,
    request: &PhoneRequest,
    pin: &str,
) -> io::Result<Option<(Endpoint, std::net::Ipv4Addr)>> {
    for left in (0..5).rev() {
        let (stream, address) = listener.accept().await?;
        let SocketAddr::V4(peer) = address else {
            continue;
        };
        if !link.contains(*peer.ip()) {
            continue;
        }
        stream.set_nodelay(true)?;
        let handshake = Endpoint::connect(stream, pin, Some(grants(request)));
        if let Ok(Ok(endpoint)) = timeout(Duration::from_secs(14), handshake).await {
            return Ok(Some((endpoint, *peer.ip())));
        }
        if left > 0 {
            report(request, PhoneEvent::Retry(left)).await?;
        }
    }
    Ok(None)
}
async fn interface(address: std::net::Ipv4Addr) -> io::Result<interfaces::Link> {
    let links = tokio::task::spawn_blocking(interfaces::links)
        .await
        .map_err(io::Error::other)??;
    links
        .into_iter()
        .find(|l| l.ip == address && l.ip.is_private())
        .ok_or_else(|| io::Error::other("no private interface"))
}
async fn session(endpoint: Endpoint, request: &PhoneRequest) -> io::Result<PhoneEvent> {
    match timeout(SESSION, serve(endpoint, request, WindowsDesktop)).await {
        Ok(Ok(())) => Ok(PhoneEvent::Closed),
        Ok(Err(err)) if err.kind() == io::ErrorKind::UnexpectedEof => Ok(PhoneEvent::Closed),
        Ok(Err(err)) => Err(err),
        Err(_) => Ok(PhoneEvent::Expired),
    }
}

async fn report(request: &PhoneRequest, event: PhoneEvent) -> io::Result<()> {
    request
        .events
        .send(event)
        .await
        .map_err(|_| io::Error::other("manager closed"))
}

trait LocalDesktop: phone::Desktop + Copy + Send + 'static {}
impl<T: phone::Desktop + Copy + Send + 'static> LocalDesktop for T {}

async fn serve(
    mut endpoint: Endpoint,
    request: &PhoneRequest,
    desktop: impl LocalDesktop,
) -> io::Result<()> {
    let (enable, active) = tokio::sync::watch::channel(false);
    let stream = screen::publish(
        active,
        endpoint.transmit.clone(),
        endpoint.keyframe.clone(),
        request.events.clone(),
        desktop,
    );
    tokio::select! {
        result=stream=>result,
        result=controls(&mut endpoint,request,desktop,enable)=>result,
    }
}
async fn controls(
    endpoint: &mut Endpoint,
    request: &PhoneRequest,
    desktop: impl LocalDesktop,
    enable: tokio::sync::watch::Sender<bool>,
) -> io::Result<()> {
    while let Some(message) = timeout(IDLE, endpoint.receive.recv()).await? {
        let Message::Input(command) = message else {
            return Err(io::Error::other("unexpected status"));
        };
        if command == Command::Disconnect {
            return Ok(());
        }
        if let Some(reply) = dispatch(command, request, desktop, &enable).await? {
            endpoint
                .send
                .try_send(Message::Status(reply))
                .map_err(io::Error::other)?;
        }
    }
    Ok(())
}
fn allowed(command: &Command, request: &PhoneRequest) -> bool {
    let power = matches!(command, Command::Sleep | Command::Shutdown);
    command.allowed(request.grants.screen) && (!power || request.grants.power)
}

async fn dispatch(
    command: Command,
    request: &PhoneRequest,
    desktop: impl LocalDesktop,
    enable: &tokio::sync::watch::Sender<bool>,
) -> io::Result<Option<Reply>> {
    if !allowed(&command, request) {
        return Ok(Some(Reply::Denied));
    }
    if let Command::Stream(active) = command {
        enable.send_if_modified(|previous| std::mem::replace(previous, active) != active);
        return Ok(None);
    }
    apply_command(command, request, desktop).await
}
async fn apply_command(
    command: Command,
    request: &PhoneRequest,
    desktop: impl LocalDesktop,
) -> io::Result<Option<Reply>> {
    let reply = match &command {
        Command::Text(_) => Some(Reply::Sent),
        Command::Ping => Some(Reply::Pong),
        _ => None,
    };
    let action = translate(command).ok_or_else(|| io::Error::other("invalid action"))?;
    match execute(action, request, desktop).await {
        Ok(Output::Applied) => Ok(reply),
        Ok(Output::Volume(Some((volume, muted)))) => Ok(Some(Reply::Volume(volume.get(), muted))),
        Ok(Output::Volume(None)) => Ok(Some(Reply::NoAudio)),
        Err(e) if e.kind() != io::ErrorKind::PermissionDenied => Err(e),
        _ => Ok(Some(Reply::Denied)),
    }
}
async fn execute(
    action: Action,
    request: &PhoneRequest,
    desktop: impl phone::Desktop + Send + 'static,
) -> io::Result<Output> {
    let events = request.events.clone();
    let screen = request.grants.screen;
    let completion = tokio::task::spawn_blocking(move || {
        if events.is_closed() {
            return Err(io::Error::other("cancelled"));
        }
        phone::execute(&desktop, screen, action)
    });
    timeout(IDLE, completion).await?.map_err(io::Error::other)?
}

fn translate(command: Command) -> Option<Action> {
    Some(match command {
        Command::Move(x, y) => Action::Move(x, y),
        Command::Scroll(lines) => Action::Scroll(lines),
        Command::Click => Action::Primary,
        Command::SecondaryClick => Action::Secondary,
        Command::MiddleClick => Action::MiddleClick,
        other => return media(other),
    })
}
fn media(command: Command) -> Option<Action> {
    Some(match command {
        Command::PreviousTrack => Action::PreviousTrack,
        Command::PlayPause => Action::PlayPause,
        Command::NextTrack => Action::NextTrack,
        Command::ReadVolume => Action::Audio(phone::Audio::Read),
        Command::SetVolume(n) => {
            Action::Audio(phone::Audio::SetVolume(domain::controls::Percent::new(n)?))
        }
        Command::SetMuted(muted) => Action::Audio(phone::Audio::SetMuted(muted)),
        other => return keyboard_or_display(other),
    })
}
fn keyboard_or_display(command: Command) -> Option<Action> {
    Some(match command {
        Command::Text(text) => Action::Type(text),
        Command::Enter => Action::Enter,
        Command::Backspace => Action::Backspace,
        Command::Tap(x, y) => Action::Tap(x, y),
        Command::Ping => Action::Check,
        other => return presentation_or_power(&other),
    })
}
fn presentation_or_power(command: &Command) -> Option<Action> {
    Some(match command {
        Command::PreviousSlide => Action::PreviousSlide,
        Command::NextSlide => Action::NextSlide,
        Command::StartSlides => Action::StartSlides,
        Command::EndSlides => Action::EndSlides,
        Command::Sleep => Action::Sleep,
        Command::Shutdown => Action::Shutdown,
        _ => return None,
    })
}

#[path = "phone_screen.rs"]
mod screen;
#[cfg(test)]
#[path = "phone_tests.rs"]
mod tests;
