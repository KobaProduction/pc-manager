//! SDP is authenticated by the pairing secret or saved device key before any ICE traffic.
use super::{Channel, Grants, Role, invalid, rtc::Peer};
use std::{io, time::Instant};
use str0m::{
    Candidate, RtcConfig,
    change::{SdpAnswer, SdpOffer},
    media::{Direction, MediaKind},
};
use tokio::net::{TcpStream, UdpSocket};

pub(super) const LABEL: &str = "koba.input.v2";

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Answer {
    Session(String),
    Register {
        sdp: String,
        name: String,
        #[serde(default)]
        receipt: bool,
    },
}

impl Peer {
    pub(super) async fn negotiate(
        stream: TcpStream,
        pin: &str,
        grant: Option<Grants>,
        name: Option<&str>,
    ) -> io::Result<Self> {
        let local = stream.local_addr()?.ip();
        let remote = stream.peer_addr()?.ip();
        let role = grant.map_or(Role::Phone, |_| Role::Computer);
        let mut signal = Channel::pair(stream, role, pin)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let mut peer = Self::bind(local, remote).await?;
        peer.comparison = signal.comparison;
        match grant {
            Some(grants) => peer.offer(&mut signal, grants).await?,
            None => peer.answer(&mut signal, name).await?,
        }
        peer.lease = Some(signal.stream);
        Ok(peer)
    }

    async fn bind(local: std::net::IpAddr, remote: std::net::IpAddr) -> io::Result<Self> {
        let socket = UdpSocket::bind((local, 0)).await?;
        let mut rtc = RtcConfig::new()
            .clear_codecs()
            .enable_h264(true)
            .set_sctp_max_message_size(2048)
            .set_sctp_max_buffered_amount(131_072)
            .build(Instant::now());
        let candidate = Candidate::host(socket.local_addr()?, "udp").map_err(invalid)?;
        rtc.add_local_candidate(candidate)
            .ok_or_else(|| invalid("candidate"))?;

        Ok(Self::new(rtc, socket, remote))
    }

    async fn offer(&mut self, signal: &mut Channel<TcpStream>, grants: Grants) -> io::Result<()> {
        let mut changes = self.rtc.sdp_api();
        if grants.screen {
            self.video =
                Some(changes.add_media(MediaKind::Video, Direction::SendOnly, None, None, None));
        }
        changes.add_channel(LABEL.into());
        let (offer, pending) = changes.apply().ok_or_else(|| invalid("offer"))?;
        signal.send(&(grants, offer.to_sdp_string())).await?;
        let answer = self.description(signal.receive().await?)?;
        let answer = SdpAnswer::from_sdp_string(&answer).map_err(invalid)?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(invalid)?;
        self.grants = grants;
        Ok(())
    }
    fn description(&mut self, answer: Answer) -> io::Result<String> {
        match answer {
            Answer::Session(sdp) => Ok(sdp),
            Answer::Register { sdp, name, receipt } => {
                if !receipt {
                    return Ok(sdp);
                }
                if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control)
                {
                    return Err(invalid("phone name"));
                }
                self.registration = Some(name);
                Ok(sdp)
            }
        }
    }

    async fn answer(
        &mut self,
        signal: &mut Channel<TcpStream>,
        name: Option<&str>,
    ) -> io::Result<()> {
        let (grants, description) = signal.receive::<(Grants, String)>().await?;
        let offer = SdpOffer::from_sdp_string(&description).map_err(invalid)?;
        let answer = self.rtc.sdp_api().accept_offer(offer).map_err(invalid)?;
        self.grants = grants;
        let sdp = answer.to_sdp_string();
        let reply = match name {
            Some(name) => Answer::Register {
                sdp,
                name: name.into(),
                receipt: true,
            },
            _ => Answer::Session(sdp),
        };
        signal.send(&reply).await?;
        // Data-only sessions need an initial ICE tick without inbound traffic.
        self.rtc
            .handle_input(str0m::Input::Timeout(Instant::now()))
            .map_err(invalid)
    }
}
