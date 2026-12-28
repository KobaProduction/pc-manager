use super::*;
use application::session::remote_status::Media;
use std::time::Duration;

fn observed_device() -> DeviceSnapshot {
    DeviceSnapshot {
        revision: 1,
        profile: None,
        telemetry: Observation::Unavailable,
        firmware_warning: None,
        charge_limit: Observation::Unavailable,
        performance: Observation::Ready(PerformanceProfile::Quiet),
        microphone_muted: Observation::Unavailable,
        internal_display_hz: Observation::Unavailable,
        display_modes: Vec::new(),
        monitors: Vec::new(),
        energy_saver: Observation::Unavailable,
        vendor_input: domain::shortcuts::InputState::Stopped,
    }
}

fn with_media() -> Projection {
    Projection {
        output: Some((30, false)),
        media: Media {
            playback: Some(PlaybackStatus::Paused),
            commands: vec![Playback::Play, Playback::Previous],
        },
        ..Projection::default()
    }
}

#[test]
fn media_frame_exposes_only_native_controls_with_playback_permission() {
    let device = observed_device();
    let laptop = with_media();
    let mut permissions = Permissions::DEFAULT_CONNECTION;
    let frame = state("test", &laptop, &device, permissions);
    assert_eq!(frame["data"]["playback"], "paused");
    let caps = &frame["capabilities"];
    assert_eq!(caps["media_play"], true);
    assert_eq!(caps["media_pause"], false);
    assert_eq!(caps["media_next"], false);
    assert_eq!(caps["media_previous"], true);

    permissions.set_device(DevicePermission::Playback, false);
    let frame = state("test", &laptop, &device, permissions);
    let caps = &frame["capabilities"];
    assert_eq!(caps["media_play"], false);
    assert_eq!(caps["media_previous"], false);
    assert_eq!(caps["volume"], true);
}

fn battery(rate: f64) -> domain::BatteryTelemetry {
    domain::BatteryTelemetry {
        online: None,
        charging: None,
        discharging: None,
        percent: None,
        remaining_wh: None,
        full_wh: None,
        design_wh: None,
        voltage: None,
        rate_w: Some(rate),
    }
}

#[test]
fn battery_power_frames_keep_discharge_positive_without_negative_zero() {
    let mut device = observed_device();
    for (rate, expected) in [(0.0_f64, 0.0), (-0.0, 0.0), (-3.5, 3.5), (2.5, -2.5)] {
        device.telemetry = Observation::Ready(battery(rate));
        let frame = state(
            "test",
            &Projection::default(),
            &device,
            Permissions::default(),
        );
        let actual = frame["data"]["battery_power_watts"].as_f64().unwrap();
        assert_eq!(actual.to_bits(), f64::to_bits(expected));
    }
}

fn first_observation() -> Projection {
    Projection {
        revision: 1,
        schemes: vec![(
            "{381b4222-f694-41f0-9685-ff5bb260df2e}".into(),
            "Balanced".into(),
        )],
        saver_control: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn first_catalog_waits_for_windows_power_settings_after_firmware() {
    let (metrics, projected) = watch::channel(Projection::default());
    let (_devices, observed) = watch::channel(observed_device());
    let (publish, mut published) = watch::channel(PresetContext::default());
    let catalog = tokio::spawn(catalog(projected, observed, publish));
    assert!(
        tokio::time::timeout(Duration::from_millis(25), published.changed())
            .await
            .is_err()
    );
    metrics.send_replace(first_observation());
    tokio::time::timeout(Duration::from_secs(2), published.changed())
        .await
        .unwrap()
        .unwrap();
    let first = published.borrow_and_update();
    assert!(first.catalog.performance && first.catalog.energy_saver);
    assert_eq!(first.catalog.power_schemes.len(), 1);
    catalog.abort();
}

#[test]
fn wmi_failure_blocks_a_mixed_preset_without_disabling_volume() {
    let mut device = observed_device();
    let mut laptop = with_media();
    laptop.saver_control = true;
    device.performance = Observation::Ready(PerformanceProfile::Balanced);
    let available = laptop.context(&device).catalog;
    let preset = available.starter();
    let button = &preset.buttons[0];
    assert!(available.plan(button).is_some());
    let issue = domain::firmware::FirmwareIssue::WmiUnavailable;
    device.performance = Observation::FirmwareError(issue);
    assert!(laptop.context(&device).catalog.plan(button).is_none());
    let frame = state("test", &laptop, &device, Permissions::DEFAULT_CONNECTION);
    assert_eq!(frame["capabilities"]["volume"], true);
    device.performance = Observation::Ready(PerformanceProfile::Quiet);
    assert!(laptop.context(&device).catalog.plan(button).is_some());
}
