#[must_use]
pub fn select_machine_identity(board: Option<String>, os: Option<String>) -> Option<String> {
    board
        .filter(|value| valid_board_serial(value))
        .or_else(|| os.filter(|value| !value.trim().is_empty()))
}

#[must_use]
pub fn valid_board_serial(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty() || v.len() > 128 || v.chars().any(char::is_control) {
        return false;
    }
    let lower = v.to_ascii_lowercase();
    !PLACEHOLDERS.contains(&lower.as_str())
        && v.chars().any(|c| c.is_ascii_alphanumeric())
        && !v.bytes().all(|c| c == b'0' || c == b' ' || c == b'-')
}

const PLACEHOLDERS: &[&str] = &[
    "unknown",
    "none",
    "null",
    "default string",
    "to be filled by o.e.m.",
    "to be filled by oem",
    "not specified",
    "not available",
    "system serial number",
    "123456789",
    "00000000",
];

#[cfg(test)]
mod device_identity_tests {
    use super::{select_machine_identity, valid_board_serial};

    #[test]
    fn rejects_placeholder_serials() {
        for value in [
            "",
            "Unknown",
            "To Be Filled By O.E.M.",
            "00000000",
            "123456789",
        ] {
            assert!(!valid_board_serial(value), "{value}");
        }
    }

    #[test]
    fn selects_hardware_before_os_and_falls_back() {
        let os = Some("os-id".to_owned());
        assert_eq!(
            select_machine_identity(Some("MB-ABC123".into()), os.clone()).as_deref(),
            Some("MB-ABC123")
        );
        assert_eq!(
            select_machine_identity(Some("Unknown".into()), os.clone()).as_deref(),
            Some("os-id")
        );
        assert_eq!(select_machine_identity(None, os).as_deref(), Some("os-id"));
        assert_eq!(select_machine_identity(None, None), None);
    }

    #[test]
    fn accepts_real_serials() {
        assert!(valid_board_serial("MB-2024-A1B2C3"));
        assert!(valid_board_serial("  SN12345678  "));
    }
}
