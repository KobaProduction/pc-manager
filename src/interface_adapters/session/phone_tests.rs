use super::*;
use std::{
    net::Ipv4Addr,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tokio::net::TcpStream;
use tokio::time::sleep;

#[derive(Clone, Copy)]
struct Synthetic;
type Layout = tokio::sync::watch::Sender<()>;
static EXTERNAL: AtomicBool = AtomicBool::new(false);
static CAPTURES: AtomicUsize = AtomicUsize::new(0);
static TYPED: AtomicBool = AtomicBool::new(false);

impl phone::Desktop for Synthetic {
    fn ensure_interactive(&self) -> io::Result<()> {
        Ok(())
    }
    fn input(&self, action: Action) -> io::Result<()> {
        if let Action::Tap(display, 12, 34) = action {
            assert_eq!(display.left, -128);
            return Ok(());
        }
        assert!(matches!(action,Action::Type(s) if s=="Привет"));
        TYPED.store(true, Ordering::Release);
        Ok(())
    }
    fn audio(&self, action: phone::Audio) -> Option<(domain::controls::Percent, bool)> {
        use domain::controls::Percent;
        match action {
            phone::Audio::Read => Some((Percent::new(37)?, false)),
            phone::Audio::SetVolume(n) => Some((n, true)),
            phone::Audio::SetMuted(_) => None,
        }
    }
    fn displays(&self) -> io::Result<Vec<phone::Display>> {
        let screens = [0, -128].map(|left| phone::Display {
            left,
            top: 0,
            width: 128,
            height: 64,
        });
        let count = 1 + usize::from(EXTERNAL.load(Ordering::Acquire));
        Ok(screens[..count].to_vec())
    }
    fn frame(&self, display: phone::Display) -> io::Result<phone::Frame> {
        let color = if display.left == 0 { 45 } else { 205 };
        CAPTURES.fetch_add(1, Ordering::Release);
        for _ in 0..200 {
            if TYPED.load(Ordering::Acquire) {
                return Ok(phone::Frame {
                    rgb: vec![color; 128 * 64 * 3],
                    size: (128, 64),
                });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(io::Error::other("input was blocked behind capture"))
    }
}
async fn pair(screen: bool) -> (Endpoint, Endpoint) {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mobile = TcpStream::connect(socket.local_addr().unwrap())
        .await
        .unwrap();
    let (pc, _) = socket.accept().await.unwrap();
    let code = invitation().unwrap();
    let grants = protocol_grants(PhoneGrants {
        screen,
        ..PhoneGrants::default()
    });
    let (a, b) = tokio::join!(
        Endpoint::connect(pc, &code, Some(grants)),
        Endpoint::connect(mobile, &code, None)
    );
    (a.unwrap(), b.unwrap())
}
fn request(screen: bool) -> (PhoneRequest, tokio::sync::mpsc::Receiver<PhoneEvent>) {
    let (events, lease) = tokio::sync::mpsc::channel(8);
    (
        PhoneRequest {
            events,
            pairing: PhoneMethod::Nearby,
            approval: None,
            address: Ipv4Addr::LOCALHOST,
            grants: interprocess_communication::integrations::PhoneGrants {
                screen,
                power: false,
                ..Default::default()
            },
        },
        lease,
    )
}
async fn scenario(screen: bool) {
    let (host, mut mobile) = pair(false).await;
    let (source, grants) = tokio::sync::watch::channel(PhoneGrants::default());
    let (layout, events) = tokio::sync::watch::channel(());
    let client = async {
        if screen {
            live_screen(&mut mobile, &source, &layout).await;
        } else {
            send(&mobile, Command::Stream(true)).await;
            denied(&mut mobile).await;
        }
        deny_power(&mut mobile).await;
        send(&mobile, Command::Disconnect).await;
    };
    let (result, ()) = tokio::join!(serve(host, grants, Synthetic, events), client);
    result.unwrap();
}
async fn deny_power(mobile: &mut Endpoint) {
    for command in [Command::Sleep, Command::Shutdown] {
        send(mobile, command).await;
        expect(mobile, Reply::Denied).await;
    }
}
async fn send(peer: &Endpoint, command: Command) {
    peer.send.send(Message::Input(command)).await.unwrap();
}
async fn expect(peer: &mut Endpoint, reply: Reply) {
    assert_eq!(peer.receive.recv().await, Some(Message::Status(reply)));
}
async fn denied(peer: &mut Endpoint) {
    expect(peer, Reply::Denied).await;
    send(peer, Command::Tap(1, 1)).await;
    expect(peer, Reply::Denied).await;
    send(peer, Command::Ping).await;
    expect(peer, Reply::Pong).await;
    send(peer, Command::ReadVolume).await;
    expect(peer, Reply::Volume(37, false)).await;
    send(peer, Command::SetVolume(68)).await;
    expect(peer, Reply::Volume(68, true)).await;
    send(peer, Command::SetMuted(false)).await;
    expect(peer, Reply::NoAudio).await;
}
async fn live_screen(
    peer: &mut Endpoint,
    source: &tokio::sync::watch::Sender<PhoneGrants>,
    layout: &Layout,
) {
    let mut grants = *source.borrow();
    grants.screen = true;
    source.send(grants).unwrap();
    expect(peer, Reply::Permissions(protocol_grants(grants))).await;
    send(peer, Command::Stream(true)).await;
    exercise(peer, layout).await;
    grants.screen = false;
    source.send(grants).unwrap();
    expect(peer, Reply::Permissions(protocol_grants(grants))).await;
    send(peer, Command::Stream(true)).await;
    denied(peer).await;
}
async fn exercise(peer: &mut Endpoint, layout: &Layout) {
    expect(peer, Reply::Displays(0, 1, 1)).await;
    while CAPTURES.load(Ordering::Acquire) == 0 {
        sleep(Duration::from_millis(5)).await;
    }
    send(peer, Command::Text("Привет".into())).await;
    expect(peer, Reply::Sent).await;
    check_image(peer, 1, 45).await;
    EXTERNAL.store(true, Ordering::Release);
    layout.send(()).unwrap();
    expect(peer, Reply::Displays(0, 2, 1)).await;
    switch_display(peer, layout).await;
    pause_and_resume(peer).await;
}
async fn check_image(peer: &mut Endpoint, serial: u32, color: u8) {
    use phone_protocol::video::{ScreenDecoder, split_display};
    let mut decoder = ScreenDecoder::new().unwrap();
    loop {
        let bytes = peer.frames.recv().await.unwrap();
        let (id, frame) = split_display(&bytes).unwrap();
        if id != serial {
            continue;
        }
        if let Some(pic) = decoder.decode(frame).unwrap() {
            assert!(pic.rgb.iter().all(|v| v.abs_diff(color) < 8));
            break;
        }
    }
}

async fn switch_display(peer: &mut Endpoint, layout: &Layout) {
    send(peer, Command::Monitor(1)).await;
    expect(peer, Reply::Displays(1, 2, 2)).await;
    check_image(peer, 2, 205).await;
    send(peer, Command::ViewTap(1, 12, 34)).await;
    expect(peer, Reply::Denied).await;
    send(peer, Command::ViewTap(2, 12, 34)).await;
    send(peer, Command::Ping).await;
    expect(peer, Reply::Pong).await;
    EXTERNAL.store(false, Ordering::Release);
    layout.send(()).unwrap();
    expect(peer, Reply::Displays(0, 0, 0)).await;
    send(peer, Command::ViewTap(2, 12, 34)).await;
    expect(peer, Reply::Denied).await;
    send(peer, Command::Monitor(0)).await;
    expect(peer, Reply::Displays(0, 1, 3)).await;
}
async fn pause_and_resume(peer: &mut Endpoint) {
    send(peer, Command::Stream(false)).await;
    send(peer, Command::Ping).await;
    expect(peer, Reply::Pong).await;
    sleep(Duration::from_millis(80)).await;
    let paused = CAPTURES.load(Ordering::Acquire);
    sleep(Duration::from_millis(120)).await;
    assert_eq!(CAPTURES.load(Ordering::Acquire), paused);
    send(peer, Command::Stream(true)).await;
    expect(peer, Reply::Displays(0, 1, 4)).await;
    while CAPTURES.load(Ordering::Acquire) == paused {
        sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn phone_control_is_independent_of_capture() {
    timeout(IDLE, Box::pin(scenario(true))).await.unwrap();
}
#[tokio::test]
async fn phone_control_only_rejects_screen_and_taps() {
    timeout(IDLE, Box::pin(scenario(false))).await.unwrap();
}

#[tokio::test]
async fn disconnect_after_confirmation_does_not_wait_for_local_consent() {
    let (mut host, mobile) = pair(false).await;
    let (_approval, consent) = tokio::sync::oneshot::channel();
    mobile.send.send(Message::Confirm).await.unwrap();
    let pending = confirm_phone(consent, &mut host);
    tokio::pin!(pending);
    assert!(
        timeout(Duration::from_millis(150), &mut pending)
            .await
            .is_err()
    );
    drop(mobile);
    assert!(
        timeout(Duration::from_secs(4), pending)
            .await
            .unwrap()
            .is_err()
    );
}

#[tokio::test]
async fn phone_nearby_requires_consent_before_sending_ready() {
    let (mut host, mut mobile) = pair(false).await;
    assert_eq!(host.comparison, mobile.comparison);
    let (approve, consent) = tokio::sync::oneshot::channel();
    drop(approve);
    let denied = confirm_phone(consent, &mut host).await.unwrap_err();
    assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
    let (approve, consent) = tokio::sync::oneshot::channel();
    let client = approve_mobile(&mut mobile, approve);
    let (result, ()) = tokio::join!(confirm_phone(consent, &mut host), client);
    result.unwrap();
}

async fn approve_mobile(mobile: &mut Endpoint, approve: tokio::sync::oneshot::Sender<()>) {
    assert!(
        timeout(Duration::from_millis(50), mobile.receive.recv())
            .await
            .is_err()
    );
    approve.send(()).unwrap();
    assert!(
        timeout(Duration::from_millis(50), mobile.receive.recv())
            .await
            .is_err()
    );
    mobile.send.send(Message::Confirm).await.unwrap();
    assert_eq!(mobile.receive.recv().await, Some(Message::Confirm));
}

#[tokio::test]
async fn phone_wrong_password_does_not_invalidate_next_attempt() {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = socket.local_addr().unwrap();
    let (request, mut events) = request(false);
    let password = "Тестовый пароль 123";
    let run = authenticate(&socket, loopback(), &request, password);
    let client = async {
        let stream = TcpStream::connect(addr).await.unwrap();
        let wrong = Endpoint::connect(stream, "other password", None).await;
        assert!(wrong.is_err());
        assert!(matches!(events.recv().await, Some(PhoneEvent::Retry(4))));
        let stream = TcpStream::connect(addr).await.unwrap();
        Endpoint::connect(stream, password, None).await.unwrap()
    };
    let (result, mobile) = timeout(IDLE, async { tokio::join!(run, client) })
        .await
        .unwrap();
    let (host, _) = result.unwrap().unwrap();
    assert_eq!(host.comparison, mobile.comparison);
}

fn loopback() -> interfaces::Link {
    interfaces::Link {
        ip: Ipv4Addr::LOCALHOST,
        prefix_length: 8,
        mac: None,
        has_gateway: false,
    }
}

#[test]
fn discovery_never_grants_access_or_discloses_a_password() {
    let id = "ab".repeat(32);
    let nearby = AccessKey::new(&PhoneMethod::Nearby, &id).unwrap();
    assert!(nearby.requires_approval());
    assert_eq!(
        phone_protocol::nearby_computer(&nearby.pin),
        Some(id.as_str())
    );
    assert!(AccessKey::new(&PhoneMethod::Password(nearby.pin), &id).is_err());
    let secret = PhoneMethod::Password("test password 1234".into());
    let password = AccessKey::new(&secret, &id).unwrap();
    assert_eq!(password.auth(), "password");
    assert!(!password.requires_approval());
    let code = AccessKey::new(&PhoneMethod::Code, &id).unwrap();
    assert!(matches!(code.waiting_event("PC"), PhoneEvent::Listening(_)));
}
