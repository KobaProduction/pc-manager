//! Loopback-only fixture for the Android emulator (10.0.2.2).
//! Never reads or controls the host desktop. Prints only event types.
use phone_protocol::{Command, Endpoint, Message, PORT, Reply, video::ScreenEncoder};
use std::{io, net::Ipv4Addr, time::Duration};
use tokio::{net::TcpListener, time::timeout};

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).await?;
    let image = pattern();
    println!("Waiting on loopback");
    let (stream, _) = timeout(Duration::from_mins(5), listener.accept()).await??;
    drop(listener);
    let grants = permissions();
    let mut peer = timeout(
        Duration::from_secs(15),
        Endpoint::connect(stream, "1234567890", Some(grants)),
    )
    .await??;
    issue_ticket(&mut peer).await?;
    println!("paired");
    serve(&mut peer, &image).await
}

fn permissions() -> phone_protocol::Grants {
    phone_protocol::Grants {
        controls: phone_protocol::Controls {
            input: true,
            media: true,
            slides: true,
        },
        screen: true,
        power: true,
    }
}
fn frame_timer() -> tokio::time::Interval {
    let mut timer = tokio::time::interval(Duration::from_millis(34));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    timer
}
async fn serve(peer: &mut Endpoint, pixels: &[u8]) -> io::Result<()> {
    let mut codec = ScreenEncoder::new()?;
    let mut timer = frame_timer();
    let mut active = false;
    let mut volume = (42, false);
    loop {
        tokio::select! {
            message=peer.receive.recv()=>{
                let Some(Message::Input(command))=message else{return Ok(());};
                if command==Command::Disconnect{return Ok(());}
                process(command,peer,&mut active,&mut volume).await?;
            }
            _=timer.tick(),if active=>{
                send_image(peer,&mut codec,pixels).await?;
            }
        }
    }
}

async fn send_image(peer: &Endpoint, codec: &mut ScreenEncoder, pixels: &[u8]) -> io::Result<()> {
    let force = peer
        .keyframe
        .swap(false, std::sync::atomic::Ordering::AcqRel);
    let frame = codec.encode(pixels, (640, 360), force)?;
    let frame = phone_protocol::video::tag_display(u32::from(peer.live_display), frame);
    if !frame.is_empty() {
        peer.transmit
            .send(frame.into())
            .await
            .map_err(io::Error::other)?;
    }
    Ok(())
}
async fn process(
    command: Command,
    peer: &Endpoint,
    active: &mut bool,
    volume: &mut (u8, bool),
) -> io::Result<()> {
    record(&command);
    let reply = match command {
        Command::Stream(value) => {
            *active = value;
            return toggle_video(peer, value).await;
        }
        other => match response(&other, volume) {
            Some(reply) => reply,
            None => return Ok(()),
        },
    };
    peer.send
        .send(Message::Status(reply))
        .await
        .map_err(io::Error::other)
}

async fn toggle_video(peer: &Endpoint, value: bool) -> io::Result<()> {
    println!("screen {value}");
    if !value || !peer.live_display {
        return Ok(());
    }
    peer.keyframe
        .store(true, std::sync::atomic::Ordering::Release);
    peer.send
        .send(Message::Status(Reply::Displays(0, 1, 1)))
        .await
        .map_err(io::Error::other)
}

fn response(command: &Command, volume: &mut (u8, bool)) -> Option<Reply> {
    match command {
        Command::Ping => return Some(Reply::Pong),
        Command::Text(_) => return Some(Reply::Sent),
        Command::ReadVolume => {}
        Command::SetVolume(n) => volume.0 = *n,
        Command::SetMuted(muted) => volume.1 = *muted,
        _ => return None,
    }
    Some(Reply::Volume(volume.0, volume.1))
}

fn record(command: &Command) {
    match command {
        Command::Text(text) => println!("text {} characters", text.chars().count()),
        Command::Tap(x, y) | Command::ViewTap(_, x, y) => println!("tap {x} {y}"),
        Command::Move(..) => println!("pointer"),
        Command::Scroll(..) => println!("scroll"),
        Command::Ping | Command::Stream(_) | Command::Disconnect => {}
        key => println!("{key:?}"),
    }
}
fn pattern() -> Vec<u8> {
    let mut pixels = vec![0; 640 * 360 * 3];
    for (i, pixel) in pixels.chunks_exact_mut(3).enumerate() {
        let x = i % 640;
        let y = i / 640;
        let color = if x.abs_diff(320) < 3 || y.abs_diff(180) < 3 {
            [255, 255, 255]
        } else if x < 320 {
            [20, 144, 122]
        } else {
            [42, 70, 121]
        };
        pixel.copy_from_slice(&color);
    }
    pixels
}

async fn issue_ticket(peer: &mut Endpoint) -> io::Result<()> {
    peer.send
        .send(Message::Paired(phone_protocol::Ticket {
            computer: "12".repeat(32),
            name: "Test PC".into(),
            id: "34".repeat(16),
            key: "56".repeat(32),
        }))
        .await
        .map_err(io::Error::other)?;
    if peer.receive.recv().await != Some(Message::Stored) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    peer.send
        .send(Message::Registered)
        .await
        .map_err(io::Error::other)
}
