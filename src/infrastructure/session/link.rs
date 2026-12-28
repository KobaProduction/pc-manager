use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub ip: Ipv4Addr,
    pub prefix_length: u8,
    pub mac: Option<[u8; 6]>,
    pub has_gateway: bool,
}

impl Link {
    pub fn new(ip: Ipv4Addr, prefix_length: u8, mac: Option<[u8; 6]>) -> Option<Self> {
        if !(1..=32).contains(&prefix_length)
            || ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_multicast()
            || ip == Ipv4Addr::BROADCAST
        {
            return None;
        }
        let mac = mac.filter(|bytes| *bytes != [0; 6] && bytes[0] & 1 == 0);
        Some(Self {
            ip,
            prefix_length,
            mac,
            has_gateway: false,
        })
    }

    pub fn contains(self, source: Ipv4Addr) -> bool {
        if !(1..=32).contains(&self.prefix_length) {
            return false;
        }
        let shift = 32 - u32::from(self.prefix_length);
        let mask = u32::MAX.checked_shl(shift).unwrap_or_default();
        u32::from(self.ip) & mask == u32::from(source) & mask
    }

    pub fn mac_text(self) -> Option<String> {
        self.mac.map(|bytes| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(":")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_valid_subnet_matches_peers() {
        let local = Ipv4Addr::new(192, 168, 12, 10);
        let link = Link::new(local, 24, Some([0; 6])).unwrap();
        assert_eq!(link.mac, None);
        assert!(link.contains(Ipv4Addr::new(192, 168, 12, 20)));
        assert!(!link.contains(Ipv4Addr::new(192, 168, 13, 20)));
        assert!(Link::new(local, 0, None).is_none());
        assert!(Link::new(local, 33, None).is_none());
        assert!(Link::new(Ipv4Addr::LOCALHOST, 8, None).is_none());
    }
}
