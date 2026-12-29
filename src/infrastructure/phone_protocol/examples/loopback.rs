//! Synthetic 720p loopback. No monitor access, input injection or external endpoints.
use phone_protocol::{
    Command, Endpoint, Message, Reply, invitation,
    video::{ScreenDecoder, ScreenEncoder},
};
use std::{
    io,
    net::Ipv4Addr,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    time::{sleep_until, timeout},
};

const SIZE: (usize, usize) = (1280, 720);
const SAMPLES: usize = 60;

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    timeout(Duration::from_secs(30), measure()).await?
}

async fn connect() -> io::Result<(Endpoint, Endpoint)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let mobile = TcpStream::connect(listener.local_addr()?).await?;
    let (host, _) = listener.accept().await?;
    let pin = invitation()?;
    tokio::try_join!(
        Endpoint::connect(
            host,
            &pin,
            Some(phone_protocol::Grants {
                controls: phone_protocol::Controls::default(),
                screen: true,
                power: true
            })
        ),
        Endpoint::connect(mobile, &pin, None)
    )
}

async fn measure() -> io::Result<()> {
    let (mut host, mut phone) = connect().await?;
    let mut codec = ScreenEncoder::new()?;
    let mut decoder = ScreenDecoder::new()?;
    let mut samples = Vec::new();
    let mut frames = Vec::new();
    for index in 0..SAMPLES {
        let start = encode(&host, &mut codec, index).await?;
        samples.push(round_trip(&mut host, &mut phone).await?);
        receive(&mut phone, &mut decoder).await?;
        frames.push(start.elapsed());
        sleep_until((start + Duration::from_secs_f64(1.0 / 30.0)).into()).await;
    }
    report("DataChannel ping RTT", &mut samples);
    report("Encode through decode including ping", &mut frames);
    Ok(())
}

async fn encode(host: &Endpoint, codec: &mut ScreenEncoder, index: usize) -> io::Result<Instant> {
    let pixels = pattern(index);
    let start = Instant::now();
    let data = codec.encode(&pixels, SIZE, index == 0)?;
    if data.is_empty() {
        return Err(io::Error::other("encoder skipped benchmark frame"));
    }
    host.transmit
        .send(data.into())
        .await
        .map_err(io::Error::other)?;
    Ok(start)
}

async fn round_trip(host: &mut Endpoint, phone: &mut Endpoint) -> io::Result<Duration> {
    let ping = Message::Input(Command::Ping);
    let response = Message::Status(Reply::Pong);
    let start = Instant::now();
    phone
        .send
        .send(ping.clone())
        .await
        .map_err(io::Error::other)?;
    assert_eq!(host.receive.recv().await, Some(ping));
    host.send
        .send(response.clone())
        .await
        .map_err(io::Error::other)?;
    assert_eq!(phone.receive.recv().await, Some(response));
    Ok(start.elapsed())
}

async fn receive(phone: &mut Endpoint, decoder: &mut ScreenDecoder) -> io::Result<()> {
    let encoded = phone
        .frames
        .recv()
        .await
        .ok_or(io::ErrorKind::UnexpectedEof)?;
    let picture = decoder
        .decode(&encoded)?
        .ok_or(io::ErrorKind::InvalidData)?;
    assert_eq!(picture.size, [SIZE.0, SIZE.1]);
    Ok(())
}

fn pattern(index: usize) -> Vec<u8> {
    let mut rgb = vec![28; SIZE.0 * SIZE.1 * 3];
    for (row, line) in rgb.chunks_exact_mut(SIZE.0 * 3).enumerate() {
        if row % 40 < 3 {
            line.fill(88);
        }
        let start = 3 * (index * 13 + 100);
        if (110..400).contains(&row) {
            line[start..start + 720].fill(214);
        }
    }
    rgb
}

fn report(label: &str, times: &mut [Duration]) {
    times.sort_unstable();
    let count = times.len();
    let p50 = times[count.div_ceil(2) - 1];
    let p95 = times[(count * 95).div_ceil(100) - 1];
    println!("{label}: n={count} p50={p50:.2?} p95={p95:.2?}");
}
