//! DNS-SD encoding and question matching for Home Assistant and phone pairing.
use crate::device_identity::Device;
use std::{io, net::Ipv4Addr};
const SERVICE: &str = "_pc-manager._tcp.local";

pub(super) struct Announcement {
    service: &'static str,
    instance: String,
    host: String,
    text: Vec<u8>,
    address: Ipv4Addr,
    port: u16,
}

impl Announcement {
    pub(super) fn new(device: &Device, address: Ipv4Addr, port: u16) -> io::Result<Self> {
        let label = device.id.get(..8).ok_or_else(malformed)?;
        let mut text = Vec::new();
        txt(&mut text, &format!("id={}", device.id));
        txt(&mut text, &format!("name={}", device.name));
        Ok(Self {
            service: SERVICE,
            instance: format!("koba-{label}.{SERVICE}"),
            host: format!("koba-{label}.local"),
            text,
            address,
            port,
        })
    }

    #[cfg(windows)]
    pub(super) fn phone(
        device: &Device,
        address: Ipv4Addr,
        auth: &str,
        tag: Option<[u8; 8]>,
    ) -> io::Result<Self> {
        let mut result = Self::new(device, address, phone_protocol::PORT)?;
        result.service = "_koba-phone._tcp.local";
        // A goodbye for a previous method must not evict the current service.
        let prefix = result.phone_role(auth)?;
        let label = device.id.get(..8).ok_or_else(malformed)?;
        let tag = tag.map(u64::from_be_bytes);
        let suffix = tag.map_or_else(String::new, |hint| format!("-{hint:016x}"));
        result.instance = format!("{prefix}-{label}{suffix}.{}", result.service);
        result.host = format!("{prefix}-{label}{suffix}.local");
        txt(&mut result.text, &format!("auth={auth}"));
        if let Some(hint) = tag {
            txt(&mut result.text, &format!("tap={hint:016x}"));
        }
        txt(&mut result.text, "v=2");
        Ok(result)
    }

    #[cfg(windows)]
    fn phone_role(&mut self, auth: &str) -> io::Result<&'static str> {
        match auth {
            "trusted" => {
                self.port = phone_protocol::RESUME_PORT;
                Ok("trusted")
            }
            "code" => Ok("phone"),
            "password" => Ok("password"),
            "nearby" => Ok("nearby"),
            _ => Err(malformed()),
        }
    }

    pub(super) fn response(&self, ttl: u32, echo: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let mut reply = Reply::new(ttl, echo, 4)?;
        let mut endpoint = vec![0; 4];
        put16(&mut endpoint, self.port);
        endpoint.extend(wire_name(&self.host)?);
        reply.record(self.service, 12, &wire_name(&self.instance)?)?;
        reply.record(&self.instance, 33, &endpoint)?;
        reply.record(&self.instance, 16, &self.text)?;
        reply.record(&self.host, 1, &self.address.octets())?;
        Ok(reply.packet)
    }

    pub(super) fn question(&self, packet: &[u8]) -> Option<Question> {
        Question::find(packet, |name, kind| self.matches(name, kind))
    }

    fn matches(&self, name: &str, kind: u16) -> bool {
        (name == self.service && matches!(kind, 12 | 255))
            || (name == self.instance && matches!(kind, 16 | 33 | 255))
            || (name == self.host && matches!(kind, 1 | 255))
    }
}

struct Reply {
    packet: Vec<u8>,
    ttl: u32,
    multicast: bool,
}

impl Reply {
    fn new(ttl: u32, echo: Option<&[u8]>, records: u16) -> io::Result<Self> {
        let mut packet = Vec::with_capacity(400);
        let id = echo.and_then(|query| read16(query, 0)).unwrap_or_default();
        let questions = echo.and_then(|query| read16(query, 4)).unwrap_or_default();
        for field in [id, 0x8400, questions, records, 0, 0] {
            put16(&mut packet, field);
        }
        if let Some(query) = echo {
            packet.extend_from_slice(query.get(12..).ok_or_else(malformed)?);
        }
        let multicast = echo.is_none();
        let ttl = if multicast { ttl } else { ttl.min(10) };
        Ok(Self {
            packet,
            ttl,
            multicast,
        })
    }

    fn record(&mut self, name: &str, kind: u16, data: &[u8]) -> io::Result<()> {
        let length = u16::try_from(data.len()).map_err(|_| malformed())?;
        self.packet.extend(wire_name(name)?);
        put16(&mut self.packet, kind);
        // Shared PTR records never carry the cache flush bit.
        let flush = self.multicast && kind != 12;
        put16(&mut self.packet, if flush { 0x8001 } else { 1 });
        self.packet.extend_from_slice(&self.ttl.to_be_bytes());
        put16(&mut self.packet, length);
        self.packet.extend_from_slice(data);
        Ok(())
    }
}

pub(super) struct Question {
    pub end: usize,
    pub unicast: bool,
}

impl Question {
    fn find(packet: &[u8], mut matches: impl FnMut(&str, u16) -> bool) -> Option<Self> {
        let count = question_count(packet)?;
        let mut question = Question {
            end: 12,
            unicast: false,
        };
        let mut relevant = false;
        for _ in 0..count {
            let (name, end) = name_at(packet, question.end)?;
            let kind = read16(packet, end)?;
            let class = read16(packet, end + 2)?;
            question.end = end + 4;
            if class & 0x7fff == 1 && matches(&name, kind) {
                relevant = true;
                question.unicast |= class & 0x8000 != 0;
            }
        }
        relevant.then_some(question)
    }
}

// This is an address hint only. The client must still verify the pinned WSS peer.
fn recovery_name(digest: &str) -> String {
    use sha2::{Digest, Sha256};
    let label = Sha256::digest(format!("pc-manager-ip-v1:{digest}"));
    let hex = format!("{label:x}");
    format!("pc-{}.local", &hex[..32])
}

pub(super) fn address_reply(
    packet: &[u8],
    address: Ipv4Addr,
    settings: &super::config::Listener,
    direct: bool,
) -> Option<(Vec<u8>, bool)> {
    let mut matched = None;
    let query = Question::find(packet, |name, kind| {
        if kind == 1 && accepts_address(name, settings) {
            matched = Some(name.to_owned());
            return true;
        }
        false
    })?;
    let echo = direct.then_some(&packet[..query.end]);
    let mut reply = Reply::new(5, echo, 1).ok()?;
    reply.record(&matched?, 1, &address.octets()).ok()?;
    Some((reply.packet, direct || query.unicast))
}

fn accepts_address(name: &str, settings: &super::config::Listener) -> bool {
    settings.enabled
        && name.starts_with("pc-")
        && settings
            .tokens
            .iter()
            .any(|token| token.connection.permissions.read && recovery_name(&token.digest) == name)
}

fn question_count(packet: &[u8]) -> Option<u16> {
    if packet.len() < 12 || read16(packet, 2)? & 0x8000 != 0 {
        return None;
    }
    read16(packet, 4).filter(|count| (1..=16).contains(count))
}

fn name_at(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut position = start;
    let mut consumed = None;
    let mut labels = Vec::new();
    for _ in 0..32 {
        match *packet.get(position)? {
            0 => return finish_name(labels, consumed.unwrap_or(position + 1)),
            0xc0..=0xff => {
                let pointer = preceding_label(packet, position)?;
                consumed.get_or_insert(position + 2);
                position = pointer;
            }
            length @ 1..=63 => position = append_label(&mut labels, packet, position, length)?,
            _ => return None,
        }
    }
    None
}

fn preceding_label(packet: &[u8], position: usize) -> Option<usize> {
    let pointer = usize::from(read16(packet, position)? & 0x3fff);
    (pointer < position).then_some(pointer)
}

fn finish_name(labels: Vec<u8>, end: usize) -> Option<(String, usize)> {
    Some((String::from_utf8(labels).ok()?.to_ascii_lowercase(), end))
}

fn append_label(labels: &mut Vec<u8>, packet: &[u8], position: usize, length: u8) -> Option<usize> {
    let end = position + 1 + usize::from(length);
    if !labels.is_empty() {
        labels.push(b'.');
    }
    labels.extend_from_slice(packet.get(position + 1..end)?);
    (labels.len() <= 253).then_some(end)
}

fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid DNS-SD data")
}

fn wire_name(name: &str) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for label in name.split('.') {
        let length = u8::try_from(label.len()).map_err(|_| malformed())?;
        if !(1..=63).contains(&length) {
            return Err(malformed());
        }
        out.push(length);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    Ok(out)
}

fn txt(target: &mut Vec<u8>, value: &str) {
    if let Ok(length) = u8::try_from(value.len()) {
        target.push(length);
        target.extend_from_slice(value.as_bytes());
    }
}

fn read16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn put16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    fn announcement() -> Announcement {
        let device = Device {
            id: "12345678".into(),
            name: "Test".into(),
        };
        Announcement::new(&device, Ipv4Addr::LOCALHOST, 9171).unwrap()
    }
    fn query() -> Vec<u8> {
        let mut packet = vec![0x12, 0x34, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        packet.extend(wire_name(SERVICE).unwrap());
        put16(&mut packet, 12);
        put16(&mut packet, 0x8001);
        packet
    }
    fn paired_listener() -> super::super::config::Listener {
        use super::super::config::{Settings, Token, token_digest};
        use domain::integrations::ClientConnection;
        let mut listener = Settings::defaults().home_assistant;
        listener.enabled = true;
        listener.tokens.push(Token {
            connection: ClientConnection {
                id: "1".into(),
                name: "Home".into(),
                permissions: listener.permissions,
            },
            digest: token_digest(&"a".repeat(43)).unwrap(),
            last_connected: None,
            reported_name: None,
        });
        listener
    }

    fn address_query() -> Vec<u8> {
        let mut question = query();
        question.truncate(12);
        question.extend(wire_name("pc-a6c6b2df99985261f6bb179a6bd5c697.local").unwrap());
        put16(&mut question, 1);
        put16(&mut question, 0x8001);
        question
    }

    #[test]
    fn address_query_tracks_dhcp_changes_without_pairing_advertisements() {
        let listener = paired_listener();
        let packet = address_query();
        assert!(announcement().question(&packet).is_none());
        for last in [11, 10, 11] {
            let ip = Ipv4Addr::new(192, 168, 1, last);
            let (reply, unicast) = address_reply(&packet, ip, &listener, false).unwrap();
            assert!(unicast);
            assert_eq!(read16(&reply, 6), Some(1));
            let (name, end) = name_at(&reply, 12).unwrap();
            assert_eq!(name, name_at(&packet, 12).unwrap().0);
            assert_eq!(read16(&reply, end), Some(1));
            assert_eq!(&reply[end + 10..], &ip.octets());
        }
    }

    #[test]
    fn address_recovery_respects_revocation_and_ignores_service_browsing() {
        let mut listener = paired_listener();
        let ip = Ipv4Addr::new(192, 168, 1, 11);
        let packet = address_query();
        assert!(address_reply(&query(), ip, &listener, false).is_none());
        let mut unrelated = packet.clone();
        unrelated[18] ^= 1;
        assert!(address_reply(&unrelated, ip, &listener, false).is_none());
        listener.enabled = false;
        assert!(address_reply(&packet, ip, &listener, false).is_none());
        listener.enabled = true;
        listener.tokens.clear();
        assert!(address_reply(&packet, ip, &listener, false).is_none());
    }

    #[test]
    #[cfg(windows)]
    fn phone_announcement_is_separate_from_home_assistant() {
        let device = Device {
            id: "12345678".into(),
            name: "Test".into(),
        };
        let hint = Some(0x0123_4567_89ab_cdef_u64.to_be_bytes());
        let phone = Announcement::phone(&device, Ipv4Addr::LOCALHOST, "nearby", hint).unwrap();
        let plain = Announcement::phone(&device, Ipv4Addr::LOCALHOST, "nearby", None).unwrap();
        assert_ne!(plain.instance, phone.instance);
        assert!(phone.question(&query()).is_none());
        assert!(phone.matches("_koba-phone._tcp.local", 12));
        assert_eq!(phone.port, 9173);
        let packet = phone.response(120, None).unwrap();
        let auth = b"auth=nearby";
        let tap = b"tap=0123456789abcdef";
        assert!(packet.windows(tap.len()).any(|x| x == tap));
        assert!(packet.windows(auth.len()).any(|x| x == auth));
        check_records(&packet, 12, 120, true);
    }
    #[test]
    #[cfg(windows)]
    fn phone_modes_do_not_replace_each_others_dns_records() {
        let device = Device {
            id: "ab".repeat(32),
            name: "Laptop".into(),
        };
        let ip = Ipv4Addr::new(192, 168, 1, 25);
        let modes = ["code", "password", "nearby", "trusted"];
        let services = modes.map(|auth| Announcement::phone(&device, ip, auth, None).unwrap());
        for (index, service) in services.iter().enumerate() {
            for other in &services[..index] {
                assert_ne!(service.instance, other.instance);
                assert_ne!(service.host, other.host);
            }
        }
        assert_eq!(services[3].port, phone_protocol::RESUME_PORT);
    }

    #[test]
    fn direct_query_echoes_id_and_question_without_cache_flush() {
        let service = announcement();
        let query = query();
        let question = service.question(&query).unwrap();
        assert!(question.unicast);
        assert_eq!(question.end, query.len());
        let reply = service.response(120, Some(&query)).unwrap();
        assert_eq!(read16(&reply, 0), Some(0x1234));
        assert_eq!(&reply[12..query.len()], &query[12..]);
        check_records(&reply, query.len(), 10, false);
    }

    #[test]
    fn multicast_goodbye_expires_all_four_records() {
        let service = announcement();
        check_records(&service.response(0, None).unwrap(), 12, 0, true);
        check_records(&service.response(120, None).unwrap(), 12, 120, true);
    }

    fn check_records(packet: &[u8], mut at: usize, ttl: u32, multicast: bool) {
        assert_eq!(read16(packet, 6), Some(4));
        for kind in [12, 33, 16, 1] {
            let (_, end) = name_at(packet, at).unwrap();
            assert_eq!(read16(packet, end), Some(kind));
            let class = if multicast && kind != 12 { 0x8001 } else { 1 };
            assert_eq!(read16(packet, end + 2), Some(class));
            assert_eq!(&packet[end + 4..end + 8], &ttl.to_be_bytes());
            at = end + 10 + usize::from(read16(packet, end + 8).unwrap());
        }
        assert_eq!(at, packet.len());
    }
}
