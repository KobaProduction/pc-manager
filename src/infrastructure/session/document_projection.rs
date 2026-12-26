use std::io;

use domain::{
    preferences::{PreferenceChange, PreferenceSnapshot},
    presets::Preset,
};
use serde_json::Value;

pub fn preferences(document: &Value) -> io::Result<PreferenceSnapshot> {
    interprocess_communication::preferences::project_document(document)
}

pub fn presets(document: &Value) -> io::Result<Vec<Preset>> {
    interprocess_communication::presets::decode(&document["ui"]["trayPresets"])
}

fn encode_presets(presets: &[Preset]) -> io::Result<Value> {
    interprocess_communication::presets::encode(presets)
}

pub fn change_preference(document: &mut Value, change: PreferenceChange) {
    let (key, value) = interprocess_communication::preference_codec::field(change);
    document["ui"][key] = value;
}

pub fn clear_user_settings(document: &mut Value, snapshot: &PreferenceSnapshot) -> io::Result<()> {
    let ui = document["ui"]
        .as_object_mut()
        .ok_or_else(|| io::Error::other("invalid settings"))?;
    for change in snapshot.resettable_changes() {
        let (key, _) = interprocess_communication::preference_codec::field(change);
        ui.remove(key);
    }
    ui.remove("roundedCorners");
    Ok(())
}

pub fn set_presets(
    document: &mut Value,
    presets: &[Preset],
    starter_version: Option<u8>,
) -> io::Result<()> {
    document["ui"]["trayPresets"] = encode_presets(presets)?;
    if let Some(version) = starter_version {
        document["ui"]["starterPresetVersion"] = version.into();
    }
    Ok(())
}
