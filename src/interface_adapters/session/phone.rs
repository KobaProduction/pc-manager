use super::{interfaces, mdns, phone_desktop::WindowsDesktop, phone_store};
use crate::device_identity::Device;
use interprocess_communication::integrations::PhoneGrants;
#[path = "phone_registry.rs"]
mod registry;
#[path = "phone_resume.rs"]
mod resume;
use application::session::phone::{self, Action, Output};
use interprocess_communication::integrations::{PhoneEvent, PhoneRequest};
use phone_protocol::{Command, Endpoint, Message, PORT, Reply, invitation};
pub(super) use resume::Hub;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{net::TcpListener, time::timeout};

const PAIRING_WINDOW: Duration = Duration::from_mins(2);
const PASSWORD_WINDOW: Duration = Duration::from_hours(1);
const IDLE: Duration = Duration::from_secs(12);

fn start(mut request: PhoneRequest, hub: Hub) {
    let Ok(permit) = hub.invitations.clone().try_acquire_owned() else {
        let _ = request.events.try_send(PhoneEvent::Busy);
        return;
    };
    tokio::spawn(async move {
        let _permit = permit;
        let consent = request.approval.take();
        tokio::select! {
            biased;
            ()=request.events.closed()=>{},
            result=run(&request,&hub,consent)=>{
                let event=result.unwrap_or(PhoneEvent::Failed);
                let _=request.events.send(event).await;
            }
        }
    });
}

async fn run(
    request: &PhoneRequest,
    hub: &Hub,
    consent: Option<tokio::sync::oneshot::Receiver<()>>,
) -> io::Result<PhoneEvent> {
    let link = interface(request.address).await?;
    let key = AccessKey::new(request.password.as_deref())?;
    let listener = TcpListener::bind((link.ip, PORT)).await?;
    let waiting = key.wait(&listener, link, request, &hub.device);
    let mut pair = match waiting.await? {
        Ok(pair) => pair,
        Err(event) => return Ok(event),
    };
    let Some(name) = pair.0.registration.take() else {
        return Ok(PhoneEvent::UpdateRequired);
    };
    if key.nfc() {
        approve_tap(request, &pair, consent).await?;
    }
    hub.enroll(pair.0, name, request.grants).await?;
    Ok(PhoneEvent::Saved)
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
    fn waiting_event(&self) -> PhoneEvent {
        if self.auth == "code" {
            PhoneEvent::Listening(self.pin.clone())
        } else {
            PhoneEvent::Waiting
        }
    }
    fn window(&self) -> Duration {
        if self.auth == "password" {
            PASSWORD_WINDOW
        } else {
            PAIRING_WINDOW
        }
    }
    async fn wait(
        &self,
        listener: &TcpListener,
        link: interfaces::Link,
        request: &PhoneRequest,
        device: &Device,
    ) -> io::Result<Result<Peer, PhoneEvent>> {
        let discovery = mdns::phone(device, link, &self.auth);
        if discovery.is_err() {
            report(request, PhoneEvent::DiscoveryFailed).await?;
        }
        report(request, self.waiting_event()).await?;
        let Ok(attempt) = timeout(
            self.window(),
            authenticate(listener, link, request, &self.pin),
        )
        .await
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

fn protocol_grants(grants: PhoneGrants) -> phone_protocol::Grants {
    phone_protocol::Grants {
        screen: grants.screen,
        power: grants.power,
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
        let handshake = Endpoint::connect(stream, pin, Some(protocol_grants(request.grants)));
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
async fn report(request: &PhoneRequest, event: PhoneEvent) -> io::Result<()> {
    request
        .events
        .send(event)
        .await
        .map_err(|_| io::Error::other("manager closed"))
}

struct Access {
    grants: PhoneGrants,
    stream: tokio::sync::watch::Sender<bool>,
}
trait LocalDesktop: phone::Desktop + Copy + Send + 'static {}
impl<T: phone::Desktop + Copy + Send + 'static> LocalDesktop for T {}

async fn serve(
    mut endpoint: Endpoint,
    grants: PhoneGrants,
    desktop: impl LocalDesktop,
) -> io::Result<()> {
    let (enable, active) = tokio::sync::watch::channel(false);
    let access = Access {
        grants,
        stream: enable,
    };
    let stream = screen::publish(
        active,
        endpoint.transmit.clone(),
        endpoint.keyframe.clone(),
        access.stream.clone(),
        desktop,
    );
    tokio::select! {
        result=stream=>result,
        result=controls(&mut endpoint,&access,desktop)=>result,
    }
}
async fn controls(
    endpoint: &mut Endpoint,
    request: &Access,
    desktop: impl LocalDesktop,
) -> io::Result<()> {
    // Every authenticated command or heartbeat renews the lease. A dead peer stops renewing it.
    while let Some(message) = timeout(IDLE, endpoint.receive.recv()).await? {
        let Message::Input(command) = message else {
            return Err(io::Error::other("unexpected status"));
        };
        if command == Command::Disconnect {
            return Ok(());
        }
        if let Some(reply) = dispatch(command, request, desktop).await? {
            endpoint
                .send
                .try_send(Message::Status(reply))
                .map_err(io::Error::other)?;
        }
    }
    Ok(())
}

fn allowed(command: &Command, grants: PhoneGrants) -> bool {
    command.allowed(grants.screen)
        && match command {
            Command::Sleep | Command::Shutdown => grants.power,
            Command::PreviousTrack
            | Command::PlayPause
            | Command::NextTrack
            | Command::ReadVolume
            | Command::SetVolume(_)
            | Command::SetMuted(_) => grants.controls.media,
            Command::PreviousSlide
            | Command::NextSlide
            | Command::StartSlides
            | Command::EndSlides => grants.controls.slides,
            Command::Ping | Command::Disconnect | Command::Stream(_) => true,
            input => allows_input(input, grants.controls.input),
        }
}

fn allows_input(command: &Command, enabled: bool) -> bool {
    enabled
        && matches!(
            command,
            Command::Move(..)
                | Command::Scroll(_)
                | Command::Click
                | Command::SecondaryClick
                | Command::MiddleClick
                | Command::Text(_)
                | Command::Enter
                | Command::Backspace
                | Command::Tap(..)
        )
}

async fn dispatch(
    command: Command,
    request: &Access,
    desktop: impl LocalDesktop,
) -> io::Result<Option<Reply>> {
    if !allowed(&command, request.grants) {
        return Ok(Some(Reply::Denied));
    }
    if let Command::Stream(active) = command {
        request
            .stream
            .send_if_modified(|previous| std::mem::replace(previous, active) != active);
        return Ok(None);
    }
    apply_command(command, request, desktop).await
}
async fn apply_command(
    command: Command,
    request: &Access,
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
    request: &Access,
    desktop: impl phone::Desktop + Send + 'static,
) -> io::Result<Output> {
    let events = request.stream.clone();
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
