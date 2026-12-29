use super::*;
const TEST_GRANTS: phone_protocol::Grants = phone_protocol::Grants {
    controls: phone_protocol::Controls {
        input: true,
        media: true,
        slides: true,
    },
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
fn phone_nearby_compares_numbers_before_enabling_controls() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let std::net::SocketAddr::V4(address) = listener.local_addr().unwrap() else {
        panic!()
    };
    listener.set_nonblocking(true).unwrap();
    let pin = format!("nearby:{}", "12".repeat(32));
    let link = test_link(address, pin.clone());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        timeout(DEADLINE, nearby_peer(listener, &link, &pin))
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
async fn nearby_peer(listener: std::net::TcpListener, link: &Link, pin: &str) {
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    let (stream, _) = listener.accept().await.unwrap();
    let grants = phone_protocol::Grants::default();
    let mut peer = Endpoint::connect(stream, pin, Some(grants)).await.unwrap();
    confirm_nearby(link, &mut peer).await;
    issue_ticket(&peer).await;
    check_ticket(next_event(link).await);
    assert!(link.events.try_recv().is_err());
    link.stored();
    accept_storage(&mut peer).await;
    assert!(matches!(next_event(link).await,Event::Ready(g) if !g.screen && !g.power));
    verify_updates(link, &peer).await;
}
async fn verify_updates(link: &Link, peer: &Endpoint) {
    for reply in [Reply::Permissions(TEST_GRANTS), Reply::Displays(1, 2, 7)] {
        peer.send.send(Message::Status(reply)).await.unwrap();
    }
    assert!(matches!(next_event(link).await,Event::Permissions(g) if g==TEST_GRANTS));
    assert!(matches!(next_event(link).await, Event::Displays(1, 2, 7)));
}

async fn confirm_nearby(link: &Link, peer: &mut Endpoint) {
    assert!(matches!(next_event(link).await,Event::Confirm(number) if number==peer.comparison));
    assert!(link.events.try_recv().is_err());
    link.confirm(peer.comparison);
    assert_eq!(peer.receive.recv().await, Some(Message::Confirm));
    peer.send.send(Message::Confirm).await.unwrap();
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
    link.stored();
    assert!(matches!(next(),Event::Ready(g) if g.screen && g.power));
    assert!(link.send(Command::Text("тест".into())));
    assert!(matches!(next(), Event::Sent));
    assert!(matches!(next(), Event::Volume(Some((38, true)))));
    assert!(link.send(Command::Stream(true)));
    assert!(matches!(next(), Event::Frame));
    check_selected_image(&link);
    assert!(link.send(Command::Stream(false)));
    task.join().unwrap();
}
fn check_selected_image(link: &Link) {
    let (id, image) = link.take_frame().unwrap();
    assert_eq!((id, image.size), (7, [128, 64]));
}
fn check_ticket(event: Event) {
    assert!(matches!(event, Event::Paired(ticket) if ticket.valid() && ticket.name=="Test PC"));
}
async fn accept_storage(peer: &mut Endpoint) {
    assert_eq!(peer.receive.recv().await, Some(Message::Stored));
    peer.send.send(Message::Registered).await.unwrap();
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
    accept_storage(&mut peer).await;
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
    let tagged = phone_protocol::video::tag_display(7, bytes);
    peer.transmit.send(tagged.into()).await.unwrap();
}

#[test]
fn reject_frames_older_than_current_decoder() {
    let packet = phone_protocol::video::tag_display(7, vec![1, 2, 3]);
    assert!(frame_header(&packet, true, 8).is_none());
    assert!(frame_header(&[1, 2, 3], true, 7).is_none());
    assert_eq!(frame_header(&packet, true, 7), Some((7, packet.len() - 3)));
    assert_eq!(frame_header(&[1, 2, 3], false, 0), Some((0, 0)));
}
