use std::io;

use application::session::remote_status::PlaybackStatus;
pub use application::session::remote_status::Projection;
use domain::{
    BatteryTelemetry, ChargeLimit, DeviceSnapshot, Observation, PerformanceProfile,
    controls::{Outcome, Playback},
    integrations::{DevicePermission, Permissions},
    preset_context::PresetContext,
    presets::{Button, STARTER_POWER_ID},
    remote_control_policy::permits_plan,
};
use interprocess_communication::preference_server::PreferencePublication;
use serde_json::{Map, Value, json};
use tokio::sync::watch;

#[path = "remote_commands.rs"]
mod commands;
pub use commands::{command, home_assistant_command};

#[cfg(test)]
#[path = "remote_projection_tests.rs"]
mod tests;

// The preference authority persists starter presets on the first catalog.
// Wait for both sources so a partial startup read cannot omit available actions.
pub async fn catalog(
    mut metrics: watch::Receiver<Projection>,
    mut devices: watch::Receiver<DeviceSnapshot>,
    result: watch::Sender<PresetContext>,
) -> io::Result<()> {
    wait_for_initial(&mut metrics, &mut devices).await?;
    loop {
        let value = metrics
            .borrow_and_update()
            .context(&devices.borrow_and_update());
        result.send_if_modified(|previous| {
            if *previous == value {
                return false;
            }
            *previous = value;
            true
        });
        tokio::select! {
            changed = metrics.changed() => changed.map_err(io::Error::other)?,
            changed = devices.changed() => changed.map_err(io::Error::other)?,
        }
    }
}

async fn wait_for_initial(
    metrics: &mut watch::Receiver<Projection>,
    devices: &mut watch::Receiver<DeviceSnapshot>,
) -> io::Result<()> {
    drop(
        metrics
            .wait_for(|value| value.revision != 0)
            .await
            .map_err(io::Error::other)?,
    );
    drop(
        devices
            .wait_for(|value| value.performance != Observation::Unavailable)
            .await
            .map_err(io::Error::other)?,
    );
    Ok(())
}

pub struct View<'a> {
    pub observed: &'a Projection,
    pub devices: &'a DeviceSnapshot,
    pub access: Permissions,
}

pub fn state(
    epoch: &str,
    observed: &Projection,
    devices: &DeviceSnapshot,
    access: Permissions,
) -> Value {
    View {
        observed,
        devices,
        access,
    }
    .frame(epoch)
}

impl View<'_> {
    fn frame(&self, epoch: &str) -> Value {
        let profile = ready(self.devices.performance).and_then(profile_name);
        let revision = self.observed.revision.saturating_add(self.devices.revision);
        let mut data = self.data(profile);
        data["_observations"] = Value::Object(availability(&data));
        data["status"] = json!("confirmed");
        json!({
            "type":"state","status":"confirmed","epoch":epoch,
            "revision":revision.min(i64::MAX.cast_unsigned()),
            "data":data,"capabilities":self.capabilities(profile.is_some()),
            "access":access_json(self.access),
        })
    }

    fn battery(&self) -> Option<&BatteryTelemetry> {
        match &self.devices.telemetry {
            Observation::Ready(telemetry) => Some(telemetry),
            _ => None,
        }
    }

    fn data(&self, profile: Option<&str>) -> Value {
        let observed = self.observed;
        let memory = observed.system.memory;
        let mut data = json!({
            "brightness": observed.brightness,
            "volume": observed.output.map(|pair| pair.0),
            "muted": observed.output.map(|pair| pair.1),
            "playback": observed.media.playback.map(playback_name),
            "firmware_profile": profile,
            "power_scheme": observed.scheme,
            "cpu_percent": observed.system.cpu_percent,
            "memory_used_bytes": memory.map(|memory| memory.used_bytes),
            "memory_total_bytes": memory.map(|memory| memory.total_bytes),
        });
        self.battery_fields(&mut data);
        data
    }

    fn battery_fields(&self, data: &mut Value) {
        let battery = self.battery();
        data["battery_percent"] = json!(battery.and_then(|sample| sample.percent));
        data["battery_power_watts"] = json!(
            battery
                .and_then(|sample| sample.rate_w)
                .map(discharge_watts)
        );
        data["battery_charging"] = json!(battery.and_then(|sample| sample.charging));
        data["battery_discharging"] = json!(battery.and_then(|sample| sample.discharging));
        data["ac_online"] = json!(battery.and_then(|sample| sample.online));
    }

    fn can_play(&self, command: Playback) -> bool {
        self.access.device(DevicePermission::Playback)
            && self.observed.media.commands.contains(&command)
    }

    fn capabilities(&self, profile: bool) -> Value {
        let observed = self.observed;
        let access = self.access;
        json!({
            "status": "confirmed",
            "brightness": observed.brightness.is_some() && access.device(DevicePermission::Brightness),
            "volume": observed.output.is_some() && access.device(DevicePermission::Volume),
            "mute": observed.output.is_some() && access.device(DevicePermission::Volume),
            "media_play": self.can_play(Playback::Play),
            "media_pause": self.can_play(Playback::Pause),
            "media_next": self.can_play(Playback::Next),
            "media_previous": self.can_play(Playback::Previous),
            "lock": observed.lock && access.lock, "shutdown": observed.shutdown && access.shutdown,
            "firmware_profile": profile && access.device(DevicePermission::Performance),
            "power_scheme": observed.scheme.is_some() && access.device(DevicePermission::PowerScheme),
            "power_schemes": observed.schemes.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            "power_scheme_names": scheme_names(observed),
            "telemetry": TELEMETRY,
        })
    }

    pub fn home_assistant(
        &self,
        epoch: &str,
        preferences: &PreferencePublication,
        nfc: Option<bool>,
    ) -> Value {
        let mut frame = self.frame(epoch);
        self.add_power(&mut frame);
        add_sensor(&mut frame, "nfc_field", json!(nfc));
        self.add_presets(&mut frame, preferences);
        frame
    }

    fn add_power(&self, frame: &mut Value) {
        let wear = self.battery().and_then(BatteryTelemetry::wear_percent);
        let limit = ready(self.devices.charge_limit).map(ChargeLimit::percent);
        let saver = ready(self.devices.energy_saver);
        let access = self.access;
        frame["capabilities"]["charge_limit"] =
            json!(limit.is_some() && access.device(DevicePermission::ChargeLimit));
        frame["capabilities"]["energy_saver"] = json!(
            saver.is_some()
                && self.observed.saver_control
                && access.device(DevicePermission::EnergySaver)
        );
        add_sensor(frame, "battery_wear_percent", json!(wear));
        record(frame, "charge_limit", json!(limit));
        record(frame, "energy_saver", json!(saver));
    }

    fn add_presets(&self, frame: &mut Value, preferences: &PreferencePublication) {
        let mut options = Vec::new();
        let mut selected = None;
        let controls = self.observed.observed_controls(self.devices);
        for (preset, button, plan) in allowed_buttons(preferences, self.access) {
            let id = format!("{preset}/{}", button.id);
            if selected.is_none() && plan.iter().all(|action| controls.matches(action)) {
                selected = Some(id.clone());
            }
            options.push(preset_option(&id, preset, button));
        }
        frame["capabilities"]["preset"] = json!(!options.is_empty());
        frame["capabilities"]["presets"] = json!(options);
        record(frame, "preset", json!(selected));
    }
}

fn allowed_buttons(
    preferences: &PreferencePublication,
    access: Permissions,
) -> impl Iterator<Item = (&str, &Button, Vec<domain::controls::Control>)> {
    preferences.presets.iter().flat_map(move |preset| {
        preset.buttons.iter().filter_map(move |button| {
            let plan = preferences.catalog.plan(button)?;
            permits_plan(access, &plan).then_some((preset.id.as_str(), button, plan))
        })
    })
}

fn preset_option(id: &str, preset: &str, button: &Button) -> Value {
    let label: String = button
        .title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(64)
        .collect();
    json!({"id":id,"name":label,"default_title":if preset==STARTER_POWER_ID{button.default_title}else{0}})
}

fn add_sensor(frame: &mut Value, field: &str, value: Value) {
    if !value.is_null()
        && let Some(fields) = frame["capabilities"]["telemetry"].as_array_mut()
    {
        fields.push(json!(field));
    }
    record(frame, field, value);
}

fn record(frame: &mut Value, field: &str, value: Value) {
    frame["data"]["_observations"][field] = json!({"available": !value.is_null()});
    frame["data"][field] = value;
}

fn availability(data: &Value) -> Map<String, Value> {
    data.as_object()
        .into_iter()
        .flatten()
        .map(|(field, value)| (field.clone(), json!({"available":!value.is_null()})))
        .collect()
}

fn scheme_names(observed: &Projection) -> Map<String, Value> {
    observed
        .schemes
        .iter()
        .map(|(id, name)| (id.clone(), json!(name)))
        .collect()
}

fn access_json(access: Permissions) -> Value {
    json!({
        "enabled": true, "read": access.read, "control": access.devices != 0,
        "allow_lock": access.lock, "allow_shutdown": access.shutdown,
        "device_permissions": access.devices,
    })
}

const TELEMETRY: [&str; 7] = [
    "cpu_percent",
    "memory_used_bytes",
    "memory_total_bytes",
    "battery_percent",
    "battery_power_watts",
    "ac_online",
    "battery_charging",
];

fn playback_name(status: PlaybackStatus) -> &'static str {
    match status {
        PlaybackStatus::Playing => "playing",
        PlaybackStatus::Paused => "paused",
        PlaybackStatus::Stopped => "stopped",
    }
}

fn discharge_watts(watts: f64) -> f64 {
    if watts == 0.0 { 0.0 } else { -watts }
}

fn ready<T>(observation: Observation<T>) -> Option<T> {
    match observation {
        Observation::Ready(value) => Some(value),
        _ => None,
    }
}
fn profile_name(profile: PerformanceProfile) -> Option<&'static str> {
    match profile {
        PerformanceProfile::Quiet => Some("quiet"),
        PerformanceProfile::Balanced => Some("balanced"),
        PerformanceProfile::Performance => Some("performance"),
        PerformanceProfile::FullSpeed => None,
    }
}

pub fn outcome(value: Outcome) -> &'static str {
    match value {
        Outcome::Confirmed => "confirmed",
        Outcome::Accepted => "accepted",
        Outcome::Unconfirmed | Outcome::Unknown | Outcome::Failed => "unknown_outcome",
        Outcome::Unavailable => "unavailable",
        Outcome::Unsupported | Outcome::Unverified => "unsupported",
        Outcome::Invalid => "invalid_request",
        Outcome::Denied => "denied",
        Outcome::Incompatible => "incompatible",
        Outcome::Busy => "busy",
        Outcome::TimedOut => "timed_out",
    }
}
