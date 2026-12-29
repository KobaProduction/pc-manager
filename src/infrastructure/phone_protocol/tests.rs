use super::{
    Command, Endpoint, Message, Reply,
    video::{ScreenDecoder, ScreenEncoder},
};
use std::{net::Ipv4Addr, time::Duration};
use tokio::{
    net::{TcpListener, TcpStream},
    time::timeout,
};

#[test]
fn pairing_requires_a_computer_id_android_can_restore() {
    let mut ticket = super::Ticket {
        computer: "af".repeat(32),
        name: "Test PC".to_owned(),
        id: "12".repeat(16),
        key: "34".repeat(32),
    };
    let encoded = Message::Paired(ticket.clone()).encode();
    assert_eq!(
        Message::decode(&encoded).unwrap(),
        Message::Paired(ticket.clone())
    );
    for invalid in ["pc".to_owned(), "AF".repeat(32), "zz".repeat(32)] {
        ticket.computer = invalid;
        assert!(Message::decode(&Message::Paired(ticket.clone()).encode()).is_err());
    }
}

async fn pair(screen: bool) -> (Endpoint, Endpoint) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mobile = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (host, _) = listener.accept().await.unwrap();
    let code = super::invitation().unwrap();
    let grants = crate::Grants {
        controls: crate::Controls::default(),
        screen,
        power: !screen,
    };
    let (a, b) = tokio::join!(
        Endpoint::connect(host, &code, Some(grants)),
        Endpoint::connect(mobile, &code, None)
    );
    (a.unwrap(), b.unwrap())
}
#[tokio::test]
async fn rtc_control_without_media() {
    let (mut host, mut mobile) = timeout(Duration::from_secs(8), pair(false)).await.unwrap();
    assert!(!mobile.grants.screen);
    assert!(mobile.grants.power);
    let msg = Message::Input(Command::Text("Привет".into()));
    mobile.send.send(msg.clone()).await.unwrap();
    assert_eq!(next(&mut host).await, msg);
    host.send.send(Message::Status(Reply::Sent)).await.unwrap();
    assert_eq!(next(&mut mobile).await, Message::Status(Reply::Sent));
    drop(host);
    assert!(
        timeout(Duration::from_secs(3), mobile.receive.recv())
            .await
            .unwrap()
            .is_none()
    );
}
async fn next(peer: &mut Endpoint) -> Message {
    timeout(Duration::from_secs(3), peer.receive.recv())
        .await
        .unwrap()
        .unwrap()
}
#[tokio::test]
async fn rtc_h264_video_and_binary_controls() {
    let (mut host, mobile) = timeout(Duration::from_secs(8), pair(true)).await.unwrap();
    assert!(mobile.grants.screen);
    assert!(host.live_display && mobile.live_display);
    send_picture(&host).await;
    for x in 0..96 {
        mobile
            .send
            .send(Message::Input(Command::Move(x, -1)))
            .await
            .unwrap();
    }
    for x in 0..96 {
        assert_eq!(next(&mut host).await, Message::Input(Command::Move(x, -1)));
    }
    verify_picture(mobile).await;
}
async fn send_picture(host: &Endpoint) {
    let mut encoder = ScreenEncoder::new().unwrap();
    let frame = encoder
        .encode(&vec![215; 128 * 64 * 3], (128, 64), true)
        .unwrap();
    assert!(!frame.is_empty());
    let packet = crate::video::tag_display(4711, frame);
    host.transmit.send(packet.into()).await.unwrap();
}
async fn verify_picture(mut mobile: Endpoint) {
    let received = timeout(Duration::from_secs(4), mobile.frames.recv())
        .await
        .unwrap()
        .unwrap();
    let (id, video) = crate::video::split_display(&received).unwrap();
    assert_eq!(id, 4711);
    let frame = ScreenDecoder::new()
        .unwrap()
        .decode(video)
        .unwrap()
        .unwrap();
    assert_eq!(frame.size, [128, 64]);
    assert!(frame.rgb.iter().all(|v| v.abs_diff(215) < 8));
}
