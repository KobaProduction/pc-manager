use domain::{BuildIdentity, ChargeLimit, Observation, RuntimeHealth};
use tokio_util::{bytes::BytesMut, codec::Decoder};

use super::{FrameCodec, firmware_observation, firmware_status, parse_snapshot, parse_status};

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
            "PCM/1 OK 100 up 22 1.2.11 gexpected 1.2.11 gexpected",
            Ready,
        ),
        (
            "PCM/1 OK 100 up 22 1.2.11 gother 1.2.11 gexpected",
            VersionMismatch,
        ),
        ("PCM/1 OK 100 up 22 1.2.11 gexpected", VersionMismatch),
        ("PCM/1 OK 100 down 0 - - 1.2.11 gexpected", CoreUnavailable),
        ("PCM/1 OK 100 down 0 - - 1.2.11 gother", VersionMismatch),
        ("PCM/1 OK 100 down 0 - -", VersionMismatch),
    ] {
        assert_eq!(parse_status(frame, &expected).unwrap(), health, "{frame}");
    }
}

#[test]
fn malformed_status_is_not_a_version_mismatch() {
    for fields in ["0 up 22", "100 up ?", "100 busy 22", "100 up 22 x"] {
        let frame = format!("PCM/1 OK {fields} 1.2.11 gexpected");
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

#[test]
fn firmware_errors_override_stale_values_and_do_not_reuse_unknown_codes() {
    for code in 11..=23 {
        let battery = format!(r#""status": {code}, "limit""#);
        let frame = FRAME.replace(r#""status": 0, "limit""#, &battery);
        let snapshot = parse_snapshot(&frame, &identity()).unwrap();
        assert!(snapshot.firmware_issue().is_some());
        assert_eq!(firmware_status(&snapshot.charge_limit), code);
        assert_eq!(snapshot.performance, Observation::OutcomeUnknown);
    }
    assert_eq!(
        firmware_observation(250, Some(80)),
        Observation::Unavailable
    );
}

#[test]
fn firmware_warning_preserves_real_readback_and_reselection() {
    for code in 19..=23 {
        let frame = FRAME.replacen('{', &format!(r#"{{"firmwareWarning":{code},"#), 1);
        let snapshot = parse_snapshot(&frame, &identity()).unwrap();
        assert_eq!(
            snapshot.charge_limit,
            Observation::Ready(ChargeLimit::Protection80)
        );
        assert_eq!(
            snapshot
                .firmware_issue()
                .map(super::firmware_errors::encode),
            Some(code)
        );
        assert_eq!(
            snapshot.firmware_write_blocked(),
            matches!(code, 19 | 20 | 22)
        );
    }
}

#[test]
fn recovery_clears_failed_refresh_but_keeps_live_requests() {
    use crate::{LiveView, RefreshState};
    use domain::RefreshResult;
    let mut view = LiveView {
        snapshot: parse_snapshot(FRAME, &identity()).unwrap(),
        health: RuntimeHealth::Ready,
        refresh: RefreshState::Finished(RefreshResult::Failed),
    };
    let ready = view.snapshot.charge_limit;
    view.snapshot.charge_limit = firmware_observation(11, None);
    let degraded = view.degraded();
    view.clear_recovered_failure(degraded);
    assert_eq!(view.refresh, RefreshState::Finished(RefreshResult::Failed));
    view.snapshot.charge_limit = ready;
    view.clear_recovered_failure(degraded);
    assert_eq!(view.refresh, RefreshState::Idle);
    view.refresh = RefreshState::Pending;
    view.clear_recovered_failure(degraded);
    assert_eq!(view.refresh, RefreshState::Pending);
}
