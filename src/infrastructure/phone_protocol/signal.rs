//! SDP is authenticated by the one-use invitation before any ICE traffic.
use super::{Channel, Grants, Role, invalid, rtc::Peer};
use std::{io, time::Instant};
use str0m::{
    Candidate, RtcConfig,
    change::{SdpAnswer, SdpOffer},
    media::{Direction, MediaKind},
};
use tokio::net::{TcpStream, UdpSocket};

pub(super) const LABEL: &str = "koba.input.v2";

impl Peer {
    pub(super) async fn negotiate(
        stream: TcpStream,
        pin: &str,
        grant: Option<Grants>,
    ) -> io::Result<Self> {
        let local = stream.local_addr()?.ip();
        let remote = stream.peer_addr()?.ip();
        let role = if grant.is_some() {
            Role::Computer
        } else {
            Role::Phone
        };
        let mut signal = Channel::pair(stream, role, pin)
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::PermissionDenied))?;
        let mut peer = Self::bind(local, remote).await?;
        peer.comparison = signal.comparison;
        match grant {
            Some(grants) => peer.offer(&mut signal, grants).await?,
            None => peer.answer(&mut signal).await?,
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
        let answer = signal.receive::<String>().await?;
        let answer = SdpAnswer::from_sdp_string(&answer).map_err(invalid)?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(invalid)?;
        self.grants = grants;
        Ok(())
    }
    async fn answer(&mut self, signal: &mut Channel<TcpStream>) -> io::Result<()> {
        let (grants, description) = signal.receive::<(Grants, String)>().await?;
        let offer = SdpOffer::from_sdp_string(&description).map_err(invalid)?;
        let answer = self.rtc.sdp_api().accept_offer(offer).map_err(invalid)?;
        self.grants = grants;
        signal.send(&answer.to_sdp_string()).await
    }
}
