use domain::{
    ChargeLimit, PerformanceProfile,
    controls::{Control, FirmwareCommand, Percent, Playback},
    presets::identifier,
};
use serde_json::Value;

pub fn command(action: &str, parameters: &Value) -> Option<Control> {
    let keys = parameters.as_object()?;
    match keys.len() {
        0 => simple_command(action),
        1 => {
            let (key, value) = keys.iter().next()?;
            parameterized(action, key, value)
        }
        _ => None,
    }
}

fn simple_command(action: &str) -> Option<Control> {
    match action {
        "session.lock" => Some(Control::Lock),
        "system.shutdown" => Some(Control::Shutdown),
        "media.play" => Some(Control::Media(Playback::Play)),
        "media.pause" => Some(Control::Media(Playback::Pause)),
        "media.next" => Some(Control::Media(Playback::Next)),
        "media.previous" => Some(Control::Media(Playback::Previous)),
        _ => None,
    }
}

fn parameterized(action: &str, key: &str, value: &Value) -> Option<Control> {
    match (action, key) {
        ("brightness.set", "percent") => percent(value).map(Control::Brightness),
        ("volume.set", "percent") => percent(value).map(Control::Volume),
        ("volume.mute", "muted") => value.as_bool().map(Control::PlaybackMuted),
        ("firmware_profile.set", "profile") => profile(value.as_str()?),
        ("power_scheme.set", "id") => scheme(value.as_str()?),
        _ => None,
    }
}

fn percent(value: &Value) -> Option<Percent> {
    Percent::new(u8::try_from(value.as_u64()?).ok()?)
}

fn profile(name: &str) -> Option<Control> {
    let profile = match name {
        "quiet" => PerformanceProfile::Quiet,
        "balanced" => PerformanceProfile::Balanced,
        "performance" => PerformanceProfile::Performance,
        _ => return None,
    };
    Some(Control::Firmware(FirmwareCommand::Performance(profile)))
}

fn scheme(scheme: &str) -> Option<Control> {
    if scheme.len() != 38 || scheme.contains('\0') {
        return None;
    }
    Some(Control::PowerScheme(scheme.into()))
}

pub fn home_assistant_command(action: &str, parameters: &Value) -> Option<Control> {
    let keys = parameters.as_object()?;
    if keys.len() != 1 {
        return command(action, parameters);
    }
    match action {
        "charge_limit.set" => charge(keys.get("percent")?),
        "energy_saver.set" => keys.get("enabled")?.as_bool().map(Control::EnergySaver),
        "preset.apply" => preset(keys.get("id")?.as_str()?),
        _ => command(action, parameters),
    }
}

fn charge(percent: &Value) -> Option<Control> {
    let limit = match percent.as_u64()? {
        80 => ChargeLimit::Protection80,
        100 => ChargeLimit::Full,
        _ => return None,
    };
    Some(Control::Firmware(FirmwareCommand::ChargeLimit(limit)))
}

fn preset(id: &str) -> Option<Control> {
    let (preset_id, button_id) = id.split_once('/')?;
    (identifier(preset_id) && identifier(button_id)).then(|| Control::Preset {
        preset_id: preset_id.into(),
        button_id: button_id.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_extra_parameters_and_cross_protocol_commands() {
        let limit = json!({"percent":80});
        assert!(command("charge_limit.set", &limit).is_none());
        assert_eq!(
            home_assistant_command("charge_limit.set", &limit),
            Some(Control::Firmware(FirmwareCommand::ChargeLimit(
                ChargeLimit::Protection80
            )))
        );
        assert!(
            home_assistant_command("charge_limit.set", &json!({"percent":80,"extra":true}))
                .is_none()
        );
        assert!(command("media.play", &limit).is_none());
        assert!(command("volume.set", &json!({"percent":101})).is_none());
    }
}
