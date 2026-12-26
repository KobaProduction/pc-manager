use crate::{
    preference_codec as codec,
    wire::{self, WireIdentity},
};
use domain::{
    BuildIdentity,
    preferences::{
        LanguagePreference, OsdPreferences, PreferenceChange, PreferenceSnapshot, RefreshCycle,
        ThemePreference, TraySections, battery_interval,
    },
    presets::{Catalog, Preset},
    shortcuts::Binding,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, io, sync::Arc};

pub(crate) enum Command {
    Setting(PreferenceChange),
    SavePresets { revision: u64, presets: Vec<Preset> },
    ResetPresets { revision: u64 },
    ResetPreferences { revision: u64 },
}

pub(super) fn request(
    identity: &BuildIdentity,
    id: u64,
    change: Option<Command>,
) -> io::Result<Value> {
    let mut message = json!({
        "protocol": 1,
        "version": identity.version,
        "build": identity.build,
        "id": id,
        "op": "hello"
    });
    if let Some(command) = change {
        encode_command(&mut message, command)?;
    }
    Ok(message)
}
fn encode_command(message: &mut Value, command: Command) -> io::Result<()> {
    match command {
        Command::Setting(change) => {
            let (key, value) = codec::command(change);
            message["op"] = json!("update");
            message["key"] = json!(key);
            message["value"] = json!(value);
        }
        Command::SavePresets { revision, presets } => {
            revision_request(message, "savePresets", revision);
            message["presets"] = crate::presets::encode(&presets)?;
        }
        Command::ResetPresets { revision } => revision_request(message, "resetPresets", revision),
        Command::ResetPreferences { revision } => {
            revision_request(message, "resetPreferences", revision);
        }
    }
    Ok(())
}
fn revision_request(message: &mut Value, operation: &str, revision: u64) {
    message["op"] = json!(operation);
    message["revision"] = json!(revision);
}

#[derive(Deserialize)]
struct WireReply {
    protocol: u8,
    #[serde(flatten)]
    identity: WireIdentity,
    id: Option<u64>,
    ok: bool,
    snapshot: Option<WireSnapshot>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct WireSnapshot {
    schema: Option<u8>,
    #[serde(default)]
    revision: u64,
    #[serde(default)]
    ui: WireUi,
    #[serde(default)]
    #[serde(rename = "presetCatalog")]
    preset_catalog: Option<CatalogDto>,
    #[serde(default, rename = "activePresets")]
    active_presets: BTreeMap<String, String>,
}

#[derive(Deserialize, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct CatalogDto(#[serde(with = "crate::presets::WireCatalog")] pub Catalog);

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireUi {
    language: Option<String>,
    theme: Option<String>,
    osd_enabled: Option<bool>,
    osd_sound: Option<bool>,
    osd_position: Option<String>,
    osd_screen: Option<String>,
    auto_updates: Option<bool>,
    tray_autostart: Option<bool>,
    fn_s_action: Option<u64>,
    vendor_key_action: Option<u64>,
    refresh_cycle_rates: Option<Vec<u16>>,
    tray_sections: Option<Vec<String>>,
    battery_interval_ms: Option<u16>,
    design: Option<String>,
    #[serde(default)]
    tray_presets: Value,
}

#[derive(Default)]
pub(super) struct Reply {
    pub(super) id: Option<u64>,
    pub(super) ok: bool,
    pub(super) snapshot: Option<PreferenceSnapshot>,
    pub(super) error: Option<String>,
    pub(super) presets: Arc<Vec<Preset>>,
    pub(super) catalog: Arc<Catalog>,
    pub(super) active_presets: Arc<BTreeMap<String, String>>,
}

pub(super) fn decode_reply(frame: &str, identity: &BuildIdentity) -> io::Result<Reply> {
    let wire: WireReply = serde_json::from_str(frame).map_err(wire::invalid)?;
    if wire.protocol != 1 || BuildIdentity::from(wire.identity) != *identity {
        return Err(wire::invalid("incompatible preference authority"));
    }
    if wire.error.as_deref() == Some("invalid-settings") {
        return Err(wire::invalid("invalid preferences at authority"));
    }
    let mut reply = Reply {
        id: wire.id,
        ok: wire.ok,
        error: wire.error,
        ..Reply::default()
    };
    if let Some(snapshot) = wire.snapshot {
        reply.populate(snapshot)?;
    }
    Ok(reply)
}

impl Reply {
    fn populate(&mut self, wire: WireSnapshot) -> io::Result<()> {
        self.snapshot = Some(decode_snapshot(&wire)?);
        self.presets = Arc::new(crate::presets::decode(&wire.ui.tray_presets)?);
        self.catalog = Arc::new(
            wire.preset_catalog
                .map(|catalog| catalog.0)
                .unwrap_or_default(),
        );
        self.active_presets = Arc::new(wire.active_presets);
        Ok(())
    }
}

fn decode_snapshot(wire: &WireSnapshot) -> io::Result<PreferenceSnapshot> {
    if wire.schema.unwrap_or(1) != 1 {
        return Err(wire::invalid("unsupported preferences schema"));
    }
    let ui = &wire.ui;
    Ok(PreferenceSnapshot {
        revision: wire.revision,
        language: ui.language()?,
        theme: ui.theme()?,
        osd: ui.osd(),
        check_updates: ui.auto_updates.unwrap_or(true),
        tray_autostart: ui.tray_autostart.unwrap_or(true),
        fn_s: binding(ui.fn_s_action),
        mi_key: binding(ui.vendor_key_action),
        refresh_cycle: ui.refresh_cycle(),
        tray_sections: ui.tray_sections(),
        battery_interval_ms: ui.battery_interval(),
        classic_design: ui.design.as_deref() == Some("classic"),
    })
}
fn binding(value: Option<u64>) -> Binding {
    value.and_then(Binding::from_code).unwrap_or_default()
}
impl WireUi {
    fn battery_interval(&self) -> u16 {
        self.battery_interval_ms
            .and_then(battery_interval)
            .unwrap_or(1000)
    }
    fn language(&self) -> io::Result<LanguagePreference> {
        codec::language(self.language.as_deref().unwrap_or("system"))
            .ok_or_else(|| wire::invalid("invalid language preference"))
    }
    fn theme(&self) -> io::Result<ThemePreference> {
        codec::theme(self.theme.as_deref().unwrap_or("system"))
            .ok_or_else(|| wire::invalid("invalid theme preference"))
    }
    fn osd(&self) -> OsdPreferences {
        OsdPreferences {
            enabled: self.osd_enabled.unwrap_or(true),
            sound: self.osd_sound.unwrap_or(true),
            position: self
                .osd_position
                .as_deref()
                .and_then(codec::position)
                .unwrap_or_default(),
            monitor: self
                .osd_screen
                .as_deref()
                .and_then(codec::monitor)
                .unwrap_or_default(),
        }
    }
    fn refresh_cycle(&self) -> RefreshCycle {
        self.refresh_cycle_rates
            .as_deref()
            .and_then(RefreshCycle::from_values)
            .unwrap_or_default()
    }
    fn tray_sections(&self) -> TraySections {
        self.tray_sections
            .as_deref()
            .and_then(TraySections::from_ids)
            .unwrap_or_default()
    }
}

/// # Errors
/// Returns invalid data for unsupported schemas, malformed preferences or invalid revisions.
pub fn project_document(document: &Value) -> io::Result<PreferenceSnapshot> {
    if !document.is_object() {
        return Err(wire::invalid("expected a preference document"));
    }
    let snapshot = decode_snapshot(&WireSnapshot::deserialize(document).map_err(wire::invalid)?)?;
    if snapshot.revision > i64::MAX as u64 {
        return Err(wire::invalid(
            "preference revision outside the supported range",
        ));
    }
    Ok(snapshot)
}
