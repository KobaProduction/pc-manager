use domain::{BuildIdentity, ChargeLimit, Observation, RuntimeHealth};
use tokio_util::{bytes::BytesMut, codec::Decoder};

use super::{FrameCodec, parse_snapshot, parse_status};

#[test]
fn frame_preserves_fragments_and_requires_newline() {
    let mut codec = FrameCodec(10);
    let mut input = BytesMut::from(&b"rea"[..]);
    assert!(codec.decode(&mut input).unwrap().is_none());
    input.extend_from_slice(b"dy\r\nnext\n");
    assert_eq!(codec.decode(&mut input).unwrap().as_deref(), Some("ready"));
    assert_eq!(codec.decode(&mut input).unwrap().as_deref(), Some("next"));

    assert!(
        codec
            .decode(&mut BytesMut::from(&b"0123456789\n"[..]))
            .is_err()
    );
    assert!(
        codec
            .decode_eof(&mut BytesMut::from(&b"truncated"[..]))
            .is_err()
    );
}

fn identity() -> BuildIdentity {
    BuildIdentity {
        version: "1.2.11".into(),
        build: "gexpected".into(),
    }
}

#[test]
fn status_requires_both_builds_even_with_the_same_version() {
    use RuntimeHealth::{CoreUnavailable, Ready, VersionMismatch};
    let expected = identity();
    for (frame, health) in [
        (
            "RMB/1 OK 100 up 22 1.2.11 gexpected 1.2.11 gexpected",
            Ready,
        ),
        (
            "RMB/1 OK 100 up 22 1.2.11 gother 1.2.11 gexpected",
            VersionMismatch,
        ),
        ("RMB/1 OK 100 up 22 1.2.11 gexpected", VersionMismatch),
        ("RMB/1 OK 100 down 0 - - 1.2.11 gexpected", CoreUnavailable),
        ("RMB/1 OK 100 down 0 - - 1.2.11 gother", VersionMismatch),
        ("RMB/1 OK 100 down 0 - -", VersionMismatch),
    ] {
        assert_eq!(parse_status(frame, &expected).unwrap(), health, "{frame}");
    }
}

#[test]
fn malformed_status_is_not_a_version_mismatch() {
    for fields in ["0 up 22", "100 up ?", "100 busy 22", "100 up 22 x"] {
        let frame = format!("RMB/1 OK {fields} 1.2.11 gexpected");
        assert!(parse_status(&frame, &identity()).is_err());
    }
}

const FRAME: &str = r#"{
          "schema": 1, "version": "1.2.11", "build": "gexpected", "revision": "17",
          "microphone": {"status": 1, "muted": null},
          "display": {"status": 0, "items": [{"internal": true, "hz": 120}, {"internal": true, "hz": 60}]},
          "battery": {"status": 0, "limit": 80},
          "batteryTelemetry": {"status": 0, "percent": 101, "rateW": null},
          "performance": {"status": 10, "profile": null}
        }"#;
#[test]
fn snapshot_preserves_unknowns_and_refuses_ambiguous_display() {
    let expected = identity();
    let snapshot = parse_snapshot(FRAME, &expected).unwrap();
    assert_eq!(snapshot.revision, 17);
    assert_eq!(
        snapshot.charge_limit,
        Observation::Ready(ChargeLimit::Protection80)
    );
    assert_eq!(snapshot.performance, Observation::OutcomeUnknown);
    assert_eq!(snapshot.microphone_muted, Observation::NotImplemented);
    assert_eq!(snapshot.internal_display_hz, Observation::Unavailable);
    let Observation::Ready(telemetry) = snapshot.telemetry else {
        panic!("expected available telemetry frame");
    };
    assert_eq!(telemetry.percent, None);
    assert_eq!(telemetry.rate_w, None);
    assert!(parse_snapshot(&FRAME.replace("gexpected", "gother"), &expected).is_err());
}
