//! Shared boundary for manual and camera-assisted pairing. Never follow links.
use std::net::Ipv4Addr;

pub(super) fn credential(address: &str, text: &str, password: bool) -> Option<(Ipv4Addr, String)> {
    let ip = address
        .trim()
        .parse::<Ipv4Addr>()
        .ok()
        .filter(Ipv4Addr::is_private)?;
    if password {
        return phone_protocol::valid_password(text).then(|| (ip, text.to_owned()));
    }
    let code: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (code.len() == 10 && code.bytes().all(|n| n.is_ascii_digit())).then_some((ip, code))
}
fn parse_qr(text: &str) -> Option<String> {
    let (address, pin) = text.strip_prefix("kobapc://pair/")?.split_once('/')?;
    let (ip, code) = credential(address, pin, false)?;
    Some(format!("{ip}/{code}"))
}

pub(super) fn scan(width: usize, height: usize, image: &[u8]) -> Option<String> {
    let size = width.checked_mul(height)?;
    if size == 0 || size > 1920 * 1080 || width > 1920 || height > 1920 {
        return None;
    }
    let mut reader = quircs::Quirc::default();
    reader
        .identify(width, height, image.get(..size)?)
        .flatten()
        .find_map(|symbol| {
            let decoded = symbol.decode().ok()?;
            parse_qr(std::str::from_utf8(&decoded.payload).ok()?)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_external_and_preserves_leading_zero() {
        assert_eq!(
            parse_qr("kobapc://pair/192.168.1.3/00123  45678").as_deref(),
            Some("192.168.1.3/0012345678")
        );
        for bad in [
            "kobapc://pair/8.8.8.8/0012345678",
            "kobapc://pair/127.0.0.1/0012345678",
            "kobapc://pair/192.168.1.1/password12345",
            "https://example.org",
        ] {
            assert!(parse_qr(bad).is_none());
        }
        assert!(credential("192.168.2.1", "1234567890", true).is_none());
        assert!(credential("10.0.2.2", "пароль от компьютера", true).is_some());
        assert!(scan(640, 480, &[0; 4]).is_none());
    }
}
