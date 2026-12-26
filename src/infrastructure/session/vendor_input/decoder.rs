//! Adapter for the qualified 32-byte `HID_EVENT20` packet format.
use domain::{
    PerformanceProfile,
    shortcuts::{HeldKeys, VendorEvent, VendorReport, VendorSequence},
};
use std::time::Duration;

#[derive(Default)]
pub(super) struct VendorDecoder(VendorSequence);
impl VendorDecoder {
    pub(super) fn consume(
        &mut self,
        packet: &[u8],
        at: Duration,
        held: Option<HeldKeys>,
    ) -> Option<VendorEvent> {
        self.0.consume(report(packet), at, held)
    }
}
fn report(packet: &[u8]) -> Option<VendorReport> {
    let [1, selector, value, tail @ ..] = packet else {
        return None;
    };
    if packet.len() != 32 || tail.iter().any(|byte| *byte != 0) {
        return None;
    }
    match (*selector, *value) {
        (0x16, value) => observed_profile(value).map(VendorReport::Performance),
        (0x21, value @ 0..=1) => Some(VendorReport::MicrophoneMuted(value == 0)),
        (0x1a, 0) => Some(VendorReport::Refresh),
        (0x18, 1) => Some(VendorReport::MiStart),
        (0x19, 1) => Some(VendorReport::MiEnd),
        (0x18 | 0x19, _) => Some(VendorReport::MiRelease),
        _ => None,
    }
}
fn observed_profile(value: u8) -> Option<PerformanceProfile> {
    match value {
        1 => Some(PerformanceProfile::Balanced),
        2 => Some(PerformanceProfile::Quiet),
        3 => Some(PerformanceProfile::Performance),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use domain::shortcuts::{Modifiers, letter_bit};

    type ReportCase = (u8, u64, Option<VendorEvent>);
    const MI_SEQUENCE: &[ReportCase] = &[
        (0x19, 0, None),
        (0x18, 30, None),
        (0x18, 50, None),
        (0x19, 85, Some(VendorEvent::MiButton)),
        (0x19, 90, None),
        (0x18, 200, None),
        (0x19, 1_201, None),
        (0x18, 1_250, None),
        (0x19, 1_249, None),
        (0x19, 1_300, None),
        (0x18, 1_320, None),
        (0x19, 1_420, Some(VendorEvent::MiButton)),
    ];
    #[test]
    fn mi_reports_emit_once_per_complete_ordered_pair() {
        let mut decoder = VendorDecoder::default();
        let mut send = |selector, milliseconds| {
            let mut report = [0; 32];
            report[..3].copy_from_slice(&[1, selector, 1]);
            decoder.consume(
                &report,
                Duration::from_millis(milliseconds),
                Some(HeldKeys::default()),
            )
        };
        for &(selector, milliseconds, expected) in MI_SEQUENCE {
            assert_eq!(
                send(selector, milliseconds),
                expected,
                "report {selector:#x} at {milliseconds} ms"
            );
        }
    }

    #[test]
    fn microphone_announcements_are_absolute_and_invalid_packets_are_ignored() {
        let mut decoder = VendorDecoder::default();
        let mut packet = [0; 32];
        let muted = Some(VendorEvent::FirmwareMicrophoneMuted(true));
        let live = Some(VendorEvent::FirmwareMicrophoneMuted(false));
        for (header, expected) in [
            ([1, 0x21, 0], muted),
            ([1, 0x21, 1], live),
            ([1, 0x21, 1], live),
            ([1, 0x21, 2], None),
            ([1, 0x16, 4], None),
            ([2, 0x21, 0], None),
        ] {
            packet[..3].copy_from_slice(&header);
            assert_eq!(decoder.consume(&packet, Duration::ZERO, None), expected);
        }
    }
    #[test]
    fn rejects_partial_reports_and_nonzero_padding() {
        let mut decoder = VendorDecoder::default();
        let mut packet = [0; 32];
        packet[..3].copy_from_slice(&[1, 0x21, 0]);
        assert_eq!(decoder.consume(&packet[..31], Duration::ZERO, None), None);
        packet[31] = 1;
        assert_eq!(decoder.consume(&packet, Duration::ZERO, None), None);
    }

    fn modifiers(held: HeldKeys) -> [HeldKeys; 3] {
        let modified = |modifiers| HeldKeys { modifiers, ..held };
        [
            modified(Modifiers {
                shift: true,
                ..Modifiers::default()
            }),
            modified(Modifiers {
                control: true,
                ..Modifiers::default()
            }),
            modified(Modifiers {
                alt: true,
                ..Modifiers::default()
            }),
        ]
    }
    fn extra_keys(held: HeldKeys) -> [HeldKeys; 6] {
        let [shift, control, alt] = modifiers(held);
        [
            shift,
            control,
            alt,
            HeldKeys {
                super_key: true,
                ..held
            },
            HeldKeys {
                other: true,
                ..held
            },
            HeldKeys {
                letters: held.letters | letter_bit(b'K').unwrap(),
                ..held
            },
        ]
    }
    #[test]
    fn blocks_extra_keys_for_firmware_shortcuts_but_keeps_performance_notifications() {
        let mut decoder = VendorDecoder::default();
        let mut report = [0; 32];
        report[..3].copy_from_slice(&[1, 0x1a, 0]);
        let held = HeldKeys {
            letters: letter_bit(b'S').unwrap(),
            ..HeldKeys::default()
        };
        assert_eq!(
            decoder.consume(&report, Duration::ZERO, Some(held)),
            Some(VendorEvent::RefreshKey)
        );
        for extra in extra_keys(held) {
            let event = decoder.consume(&report, Duration::from_secs(1), Some(extra));
            assert_eq!(event, None);
        }
        verify_performance_event(&mut decoder);
    }
    fn verify_performance_event(decoder: &mut VendorDecoder) {
        let mut report = [0; 32];
        report[..3].copy_from_slice(&[1, 0x16, 3]);
        assert_eq!(
            decoder.consume(&report, Duration::from_secs(2), None),
            Some(VendorEvent::FirmwarePerformance(
                PerformanceProfile::Performance
            ))
        );
    }
}
