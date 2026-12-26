//! Schema 1 uses typed JSON in snapshots and text values in update requests.
use domain::{
    preferences::{
        HotkeyChange, LanguagePreference, OsdChange, OsdMonitor, OsdPosition,
        PreferenceChange as Change, RefreshCycle, ThemePreference, TraySections, battery_interval,
    },
    shortcuts::Binding,
};
use serde_json::{Value, json};

fn language_name(language: LanguagePreference) -> &'static str {
    match language {
        LanguagePreference::System => "system",
        LanguagePreference::English => "en",
        LanguagePreference::Russian => "ru",
    }
}
fn theme_name(theme: ThemePreference) -> &'static str {
    match theme {
        ThemePreference::System => "system",
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
    }
}
const POSITIONS: [&str; 9] = [
    "top-left",
    "top-center",
    "top-right",
    "center-left",
    "center",
    "center-right",
    "bottom-left",
    "bottom-center",
    "bottom-right",
];

pub(crate) fn language(value: &str) -> Option<LanguagePreference> {
    [
        LanguagePreference::System,
        LanguagePreference::English,
        LanguagePreference::Russian,
    ]
    .into_iter()
    .find(|item| language_name(*item) == value)
}
pub(crate) fn theme(value: &str) -> Option<ThemePreference> {
    [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Dark,
    ]
    .into_iter()
    .find(|item| theme_name(*item) == value)
}
pub(crate) fn position(value: &str) -> Option<OsdPosition> {
    POSITIONS
        .iter()
        .position(|code| *code == value)
        .map(|index| OsdPosition::ALL[index])
}
pub(crate) fn monitor(value: &str) -> Option<OsdMonitor> {
    if value == "auto" {
        return Some(OsdMonitor(None));
    }
    let index = value.strip_prefix("windows-display-")?.parse::<u8>().ok()?;
    (index > 0).then_some(OsdMonitor(Some(index)))
}

type Entry = (&'static str, Value);

/// Encodes one field for both the persistent document and published snapshots.
#[must_use]
pub fn field(change: Change) -> Entry {
    match change {
        Change::Language(value) => ("language", json!(language_name(value))),
        Change::Theme(value) => ("theme", json!(theme_name(value))),
        Change::Osd(value) => osd_field(value),
        Change::Hotkey(value) => hotkey_field(value),
        Change::CheckUpdates(value) => ("autoUpdates", json!(value)),
        Change::TrayAutostart(value) => ("trayAutostart", json!(value)),
        Change::TraySections(value) => ("traySections", json!(value.ids().collect::<Vec<_>>())),
        Change::BatteryIntervalMs(value) => ("batteryIntervalMs", json!(value)),
        Change::ClassicDesign(value) => ("design", json!(if value { "classic" } else { "fluent" })),
    }
}

fn osd_field(change: OsdChange) -> Entry {
    match change {
        OsdChange::Enabled(value) => ("osdEnabled", json!(value)),
        OsdChange::Sound(value) => ("osdSound", json!(value)),
        OsdChange::Position(value) => ("osdPosition", json!(POSITIONS[value as usize])),
        OsdChange::Monitor(value) => {
            let name = value
                .0
                .map_or_else(|| "auto".into(), |index| format!("windows-display-{index}"));
            ("osdScreen", Value::String(name))
        }
    }
}

fn hotkey_field(change: HotkeyChange) -> Entry {
    match change {
        HotkeyChange::FnS(value) => ("fnSAction", json!(value.code())),
        HotkeyChange::MiKey(value) => ("vendorKeyAction", json!(value.code())),
        HotkeyChange::RefreshCycle(value) => ("refreshCycleRates", json!(value.values())),
    }
}

pub(crate) fn command(change: Change) -> (&'static str, String) {
    let (key, value) = field(change);
    (key, command_value(value))
}

fn command_value(value: Value) -> String {
    match value {
        Value::String(text) => text,
        Value::Array(values) => values
            .into_iter()
            .map(command_value)
            .collect::<Vec<_>>()
            .join(","),
        other => other.to_string(),
    }
}

pub(crate) fn decode(key: &str, value: &str) -> Option<Change> {
    match key {
        "language" => language(value).map(Change::Language),
        "theme" => theme(value).map(Change::Theme),
        "autoUpdates" => parse_bool(value).map(Change::CheckUpdates),
        "trayAutostart" => parse_bool(value).map(Change::TrayAutostart),
        "traySections" => sections(value).map(Change::TraySections),
        "batteryIntervalMs" => battery_interval(value.parse().ok()?).map(Change::BatteryIntervalMs),
        "design" => design(value).map(Change::ClassicDesign),
        _ => osd_change(key, value)
            .map(Change::Osd)
            .or_else(|| hotkey_change(key, value).map(Change::Hotkey)),
    }
}
fn osd_change(key: &str, value: &str) -> Option<OsdChange> {
    match key {
        "osdEnabled" => parse_bool(value).map(OsdChange::Enabled),
        "osdSound" => parse_bool(value).map(OsdChange::Sound),
        "osdPosition" => position(value).map(OsdChange::Position),
        "osdScreen" => monitor(value).map(OsdChange::Monitor),
        _ => None,
    }
}
fn hotkey_change(key: &str, value: &str) -> Option<HotkeyChange> {
    match key {
        "fnSAction" => Binding::from_code(value.parse().ok()?).map(HotkeyChange::FnS),
        "vendorKeyAction" => Binding::from_code(value.parse().ok()?).map(HotkeyChange::MiKey),
        "refreshCycleRates" => rates(value).map(HotkeyChange::RefreshCycle),
        _ => None,
    }
}
fn design(value: &str) -> Option<bool> {
    match value {
        "fluent" => Some(false),
        "classic" => Some(true),
        _ => None,
    }
}
fn parse_bool(value: &str) -> Option<bool> {
    match value {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}
fn sections(value: &str) -> Option<TraySections> {
    let ids: Vec<&str> = if value.is_empty() {
        vec![]
    } else {
        value.split(',').collect()
    };
    TraySections::from_ids(&ids)
}
fn rates(value: &str) -> Option<RefreshCycle> {
    if value.is_empty() {
        return Some(RefreshCycle::default());
    }
    let values = value
        .split(',')
        .map(str::parse::<u16>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    RefreshCycle::from_values(&values)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::project_document;

    fn fixture() -> Value {
        json!({
            "schema":1,"revision":17,
            "ui":{
                "language":"ru","theme":"dark","osdEnabled":false,"osdSound":true,
                "osdPosition":"bottom-right","osdScreen":"windows-display-3",
                "autoUpdates":false,"trayAutostart":true,"fnSAction":1,"vendorKeyAction":2,
                "refreshCycleRates":[60,144],"traySections":["battery","connection"],
                "batteryIntervalMs":5000,"design":"classic"
            }
        })
    }

    #[test]
    fn settings_round_trip_through_document_and_text_commands() {
        let input = fixture();
        let snapshot = project_document(&input).unwrap();
        let mut ui = json!({});
        for change in snapshot.changes() {
            let (key, value) = field(change);
            ui[key] = value;
            let (name, text) = command(change);
            assert_eq!(name, key);
            assert_eq!(decode(key, &text), Some(change));
        }
        assert_eq!(ui, input["ui"]);
    }

    #[test]
    fn accepts_legacy_values_and_rejects_malformed_requests() {
        assert_eq!(
            decode("osdSound", "1"),
            Some(Change::Osd(OsdChange::Sound(true)))
        );
        assert_eq!(
            decode("batteryIntervalMs", "5"),
            Some(Change::BatteryIntervalMs(5000))
        );
        assert_eq!(decode("osdScreen", "windows-display-0"), None);
        assert_eq!(decode("refreshCycleRates", "60,60"), None);
        assert_eq!(decode("traySections", "battery,"), None);
        assert_eq!(decode("unknown", "true"), None);
    }
}
