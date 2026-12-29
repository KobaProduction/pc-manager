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

// The old peer reads just the flattened Grants fields and ignores the extension.
#[derive(serde::Serialize, serde::Deserialize)]
struct Offer {
    #[serde(flatten)]
    grants: Grants,
    #[serde(default)]
    live_display: bool,
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Answer {
    Session(String),
    Register {
        sdp: String,
        name: String,
        #[serde(default)]
        receipt: bool,
        #[serde(default)]
        live_display: bool,
    },
    Resume {
        sdp: String,
        live_display: bool,
    },
}

impl Offer {
    fn current(grants: Grants) -> Self {
        Self {
            grants,
            live_display: true,
        }
    }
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
        // Reserve the track during SDP. Capture still requires both permission and a stream request.
        self.video =
            Some(changes.add_media(MediaKind::Video, Direction::SendOnly, None, None, None));
        changes.add_channel(LABEL.into());
        let (offer, pending) = changes.apply().ok_or_else(|| invalid("offer"))?;
        let settings = Offer::current(grants);
        signal.send(&(settings, offer.to_sdp_string())).await?;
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
            Answer::Resume { sdp, live_display } => {
                self.live_display = live_display;
                Ok(sdp)
            }
            Answer::Register {
                sdp,
                name,
                receipt,
                live_display,
            } => {
                self.live_display = live_display;
                self.register(name, receipt)?;
                Ok(sdp)
            }
        }
    }

    fn register(&mut self, name: String, receipt: bool) -> io::Result<()> {
        if !receipt {
            return Ok(());
        }
        if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            return Err(invalid("phone name"));
        }
        self.registration = Some(name);
        Ok(())
    }
    async fn answer(
        &mut self,
        signal: &mut Channel<TcpStream>,
        name: Option<&str>,
    ) -> io::Result<()> {
        let (settings, description) = signal.receive::<(Offer, String)>().await?;
        let offer = SdpOffer::from_sdp_string(&description).map_err(invalid)?;
        let answer = self.rtc.sdp_api().accept_offer(offer).map_err(invalid)?;
        self.grants = settings.grants;
        self.live_display = settings.live_display;
        let reply = Answer::new(answer.to_sdp_string(), name, self.live_display);
        signal.send(&reply).await?;
        // Idle sessions need an initial ICE tick without inbound traffic.
        self.rtc
            .handle_input(str0m::Input::Timeout(Instant::now()))
            .map_err(invalid)
    }
}

impl Answer {
    fn new(sdp: String, name: Option<&str>, live_display: bool) -> Self {
        match name {
            Some(name) => Self::Register {
                sdp,
                name: name.into(),
                receipt: true,
                live_display,
            },
            None if live_display => Self::Resume { sdp, live_display },
            None => Self::Session(sdp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_peers_keep_the_original_grant_and_resume_formats() {
        let grants = Grants {
            screen: true,
            ..Grants::default()
        };
        let offer = serde_json::to_value(Offer {
            grants,
            live_display: true,
        })
        .unwrap();
        assert_eq!(serde_json::from_value::<Grants>(offer).unwrap(), grants);
        let old = serde_json::to_value(grants).unwrap();
        assert!(!serde_json::from_value::<Offer>(old).unwrap().live_display);
    }
    #[test]
    fn legacy_session_and_registration_answers() {
        let reply = Answer::new("sdp".into(), None, false);
        assert_eq!(serde_json::to_string(&reply).unwrap(), r#""sdp""#);
        let old = r#"{"sdp":"sdp","receipt":true,"name":"Phone"}"#;
        let parsed = serde_json::from_str::<Answer>(old).unwrap();
        assert!(matches!(
            parsed,
            Answer::Register {
                live_display: false,
                ..
            }
        ));
    }
}
