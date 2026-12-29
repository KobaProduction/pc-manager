use super::{interfaces, mdns, phone_desktop::WindowsDesktop, phone_store};
use crate::device_identity::Device;
use interprocess_communication::integrations::PhoneGrants;
#[path = "phone_registry.rs"]
mod registry;
#[path = "phone_resume.rs"]
mod resume;
use application::session::phone::{self, Action, Output, PairingMode};
use interprocess_communication::integrations::{PhoneEvent, PhoneMethod, PhoneRequest};
use phone_protocol::{Command, Endpoint, Message, PORT, Reply, invitation};
pub(super) use resume::Hub;
use std::{io, net::SocketAddr, time::Duration};
use tokio::{net::TcpListener, time::timeout};

const IDLE: Duration = Duration::from_secs(12);
#[path = "phone_live.rs"]
mod live;
use live::Access;

fn start(mut request: PhoneRequest, hub: Hub) {
    tokio::spawn(async move {
        // An explicit method change can overlap with the previous IPC lease closing.
        let permit = hub.invitations.clone().acquire_owned();
        let Ok(Ok(_permit)) = timeout(Duration::from_secs(2), permit).await else {
            let _ = request.events.try_send(PhoneEvent::Busy);
            return;
        };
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
    let key = AccessKey::new(&request.pairing, &hub.device.id)?;
    let listener = TcpListener::bind((link.ip, PORT)).await?;
    let waiting = key.wait(&listener, link, request, hub);
    let pair = match waiting.await? {
        Ok(pair) => pair,
        Err(event) => return Ok(event),
    };
    enroll(request, hub, &key, pair.0, consent).await
}

async fn enroll(
    request: &PhoneRequest,
    hub: &Hub,
    key: &AccessKey,
    mut endpoint: Endpoint,
    consent: Option<tokio::sync::oneshot::Receiver<()>>,
) -> io::Result<PhoneEvent> {
    let Some(name) = endpoint.registration.take() else {
        return Ok(PhoneEvent::UpdateRequired);
    };
    if key.requires_approval()
        && approve_request(request, &mut endpoint, &name, consent)
            .await
            .is_err()
    {
        return Ok(PhoneEvent::Expired);
    }
    hub.enroll(endpoint, name, request.grants).await?;
    Ok(PhoneEvent::Saved)
}

async fn approve_request(
    request: &PhoneRequest,
    endpoint: &mut Endpoint,
    name: &str,
    consent: Option<tokio::sync::oneshot::Receiver<()>>,
) -> io::Result<()> {
    let approval = consent.ok_or(io::ErrorKind::PermissionDenied)?;
    report(
        request,
        PhoneEvent::Approval(name.to_owned(), endpoint.comparison),
    )
    .await?;
    confirm_phone(approval, endpoint).await
}

struct AccessKey {
    pin: String,
    mode: PairingMode,
}
type Peer = (Endpoint, std::net::Ipv4Addr);
impl AccessKey {
    fn new(method: &PhoneMethod, computer: &str) -> io::Result<Self> {
        let (pin, mode) = match method {
            PhoneMethod::Nearby => (format!("nearby:{computer}"), PairingMode::Nearby),
            PhoneMethod::Code => (invitation()?, PairingMode::Code),
            PhoneMethod::Password(value)
                if phone_protocol::valid_password(value)
                    && phone_protocol::nearby_computer(value).is_none() =>
            {
                (value.clone(), PairingMode::Password)
            }
            PhoneMethod::Password(_) => return Err(io::ErrorKind::InvalidInput.into()),
        };
        Ok(Self { pin, mode })
    }
    fn requires_approval(&self) -> bool {
        self.mode.requires_approval()
    }
    fn waiting_event(&self, name: &str) -> PhoneEvent {
        if self.mode == PairingMode::Code {
            PhoneEvent::Listening(self.pin.clone())
        } else {
            PhoneEvent::Waiting(name.to_owned())
        }
    }
    fn auth(&self) -> &'static str {
        match self.mode {
            PairingMode::Nearby => "nearby",
            PairingMode::Code => "code",
            PairingMode::Password => "password",
        }
    }
    async fn wait(
        &self,
        listener: &TcpListener,
        link: interfaces::Link,
        request: &PhoneRequest,
        hub: &Hub,
    ) -> io::Result<Result<Peer, PhoneEvent>> {
        report(request, self.waiting_event(&hub.device.name)).await?;
        let visible = mdns::phone(hub.device.clone(), link, self.auth(), hub.tag.clone());
        let handshake = authenticate(listener, link, request, &self.pin);
        let wait = async {
            tokio::select! {
                result=handshake=>result,
                result=discovery_status(request,visible)=>result,
            }
        };
        let Ok(attempt) = timeout(self.mode.window(), wait).await else {
            return Ok(Err(PhoneEvent::Expired));
        };
        Ok(attempt?.ok_or(PhoneEvent::TooManyAttempts))
    }
}

async fn discovery_status(
    request: &PhoneRequest,
    mut visibility: tokio::sync::watch::Receiver<bool>,
) -> io::Result<Option<Peer>> {
    while visibility.changed().await.is_ok() {
        let event = if *visibility.borrow_and_update() {
            PhoneEvent::Published
        } else {
            PhoneEvent::DiscoveryFailed
        };
        report(request, event).await?;
    }
    report(request, PhoneEvent::DiscoveryFailed).await?;
    std::future::pending().await
}

async fn confirm_phone(
    consent: tokio::sync::oneshot::Receiver<()>,
    endpoint: &mut Endpoint,
) -> io::Result<()> {
    timeout(Duration::from_secs(45), both_confirm(consent, endpoint)).await??;
    endpoint
        .send
        .send(Message::Confirm)
        .await
        .map_err(io::Error::other)
}

async fn both_confirm(
    mut consent: tokio::sync::oneshot::Receiver<()>,
    endpoint: &mut Endpoint,
) -> io::Result<()> {
    let (mut local, mut remote) = (false, false);
    while !local || !remote {
        tokio::select! {
            biased;
            message=endpoint.receive.recv()=>{
                if remote || message!=Some(Message::Confirm) {return Err(io::ErrorKind::PermissionDenied.into());}
                remote=true;
            }
            result=&mut consent, if !local=>{
                result.map_err(|_|io::ErrorKind::PermissionDenied)?;
                local=true;
            }
        }
    }
    Ok(())
}

fn permissions(grants: PhoneGrants) -> phone::Permissions {
    let c = grants.controls;
    phone::Permissions {
        screen: grants.screen,
        power: grants.power,
        controls: phone::Controls {
            input: c.input,
            media: c.media,
            slides: c.slides,
        },
    }
}

fn protocol_grants(grants: PhoneGrants) -> phone_protocol::Grants {
    phone_protocol::Grants {
        controls: phone_protocol::Controls {
            input: grants.controls.input,
            media: grants.controls.media,
            slides: grants.controls.slides,
        },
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

trait LocalDesktop: phone::Desktop + Copy + Send + 'static {}
impl<T: phone::Desktop + Copy + Send + 'static> LocalDesktop for T {}

async fn serve(
    mut endpoint: Endpoint,
    grants: tokio::sync::watch::Receiver<PhoneGrants>,
    desktop: impl LocalDesktop,
    changes: tokio::sync::watch::Receiver<()>,
) -> io::Result<()> {
    let (access, active) = Access::new(grants, endpoint.send.clone(), endpoint.live_display);
    let stream = screen::publish(
        active,
        endpoint.transmit.clone(),
        endpoint.keyframe.clone(),
        &access,
        desktop,
    );
    tokio::select! {
        biased;
        result=access.update()=>result,
        result=controls(&mut endpoint,&access,desktop)=>result,
        result=access.layouts(changes,desktop)=>result,
        result=stream=>result,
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

async fn dispatch(
    command: Command,
    request: &Access,
    desktop: impl LocalDesktop,
) -> io::Result<Option<Reply>> {
    if !command.allowed(request.policy().screen) {
        return Ok(Some(Reply::Denied));
    }
    match command {
        Command::Stream(false) => {
            request.stop();
            Ok(None)
        }
        Command::Stream(true) => request.select(0, desktop).await,
        Command::Monitor(index) => request.select(index, desktop).await,
        Command::Tap(x, y) => request.tap(0, x, y, desktop).await,
        Command::ViewTap(id, x, y) => request.tap(id, x, y, desktop).await,
        other => apply_command(other, request, desktop).await,
    }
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
    let access = request.clone();
    let completion = tokio::task::spawn_blocking(move || {
        if access.closed() {
            return Err(io::Error::other("cancelled"));
        }
        phone::execute(&desktop, access.policy(), action)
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
