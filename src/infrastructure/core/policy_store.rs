use application::core::{ChargeEvent, PendingWrite, PolicyStore};
use domain::{ChargeLimit, controls::FirmwareCommand};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

pub(crate) struct PolicyFiles {
    pub(crate) root: PathBuf,
}

impl PolicyStore for PolicyFiles {
    fn load(&self) -> io::Result<Option<ChargeLimit>> {
        let path = self.root.join("charge-policy.v2");
        if !is_regular(&path)? {
            return Ok(None);
        }
        let mut bytes = String::new();
        File::open(path)?.take(65).read_to_string(&mut bytes)?;
        if bytes.len() > 64 {
            return Err(io::Error::other("invalid stored charge policy size"));
        }
        let parts: Vec<_> = bytes.split_ascii_whitespace().collect();
        match parts.as_slice() {
            ["PCM-CHARGE-1", "80"] => Ok(Some(ChargeLimit::Protection80)),
            ["PCM-CHARGE-1", "100"] => Ok(Some(ChargeLimit::Full)),
            _ => Err(io::Error::other("invalid stored charge policy")),
        }
    }

    fn unsettled(&self) -> io::Result<bool> {
        is_regular(&self.root.join("charge-write.pending"))
    }

    fn pending(&self) -> io::Result<Option<PendingWrite>> {
        let path = self.root.join("charge-write.pending");
        if !is_regular(&path)? {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        File::open(path)?.take(4097).read_to_end(&mut bytes)?;
        if bytes.len() > 4096 {
            return Ok(Some(PendingWrite::Invalid));
        }
        Ok(Some(parse_pending(&bytes)))
    }
    fn save(&self, limit: ChargeLimit) -> io::Result<()> {
        let mut stage = tempfile::NamedTempFile::new_in(&self.root)?;
        writeln!(stage, "PCM-CHARGE-1 {}", limit.percent())?;
        stage.as_file().sync_all()?;
        stage
            .persist(self.root.join("charge-policy.v2"))
            .map_err(|error| error.error)?;
        Ok(())
    }

    fn begin(&self, commands: &[FirmwareCommand]) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(self.root.join("charge-write.pending"))?;
        let intent = serde_json::json!({"schema": 1, "commands": commands.iter().copied().map(journal_command).collect::<Vec<_>>()});
        writeln!(file, "{intent}")?;
        file.sync_all()
    }

    fn finish(&self) -> io::Result<()> {
        fs::remove_file(self.root.join("charge-write.pending"))
    }

    fn record(&self, event: ChargeEvent) {
        if let Err(error) = self.append_event(event) {
            eprintln!("Koba charge policy audit: {error}");
        }
    }
}

impl PolicyFiles {
    pub(crate) fn has_charge_history(&self) -> io::Result<bool> {
        Ok(is_regular(&self.root.join("charge-events.jsonl"))?
            || is_regular(&self.root.join("charge-events.previous.jsonl"))?)
    }

    fn append_event(&self, event: ChargeEvent) -> io::Result<()> {
        let path = self.root.join("charge-events.jsonl");
        if is_regular(&path)? && fs::metadata(&path)?.len() > 524_288 {
            fs::rename(&path, self.root.join("charge-events.previous.jsonl"))?;
        }
        let line = serde_json::json!({
            "utc": utc_now(), "reason": event.reason,
            "observed": event.observed.map(ChargeLimit::percent),
            "desired": event.desired.percent(),
            "after": event.confirmed_limit().map(ChargeLimit::percent),
            "result": format!("{:?}", event.outcome),
        });
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(file, "{line}")?;
        file.sync_data()
    }
}

fn parse_pending(bytes: &[u8]) -> PendingWrite {
    pending_commands(bytes).map_or(PendingWrite::Invalid, PendingWrite::Known)
}

fn pending_commands(bytes: &[u8]) -> Option<Vec<FirmwareCommand>> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if value["schema"].as_u64()? != 1 {
        return None;
    }
    let items = value["commands"].as_array()?;
    if !(1..=16).contains(&items.len()) {
        return None;
    }
    items.iter().map(parse_command).collect()
}

fn parse_command(item: &serde_json::Value) -> Option<FirmwareCommand> {
    match item["kind"].as_str()? {
        "charge-limit" => match item["percent"].as_u64()? {
            80 => Some(FirmwareCommand::ChargeLimit(ChargeLimit::Protection80)),
            100 => Some(FirmwareCommand::ChargeLimit(ChargeLimit::Full)),
            _ => None,
        },
        "performance" => parse_profile(item["mode"].as_str()?).map(FirmwareCommand::Performance),
        "microphone-muted" => item["value"]
            .as_bool()
            .map(FirmwareCommand::MicrophoneMuted),
        _ => None,
    }
}

fn parse_profile(mode: &str) -> Option<domain::PerformanceProfile> {
    use domain::PerformanceProfile;
    match mode {
        "balanced" => Some(PerformanceProfile::Balanced),
        "quiet" => Some(PerformanceProfile::Quiet),
        "performance" => Some(PerformanceProfile::Performance),
        "full-speed" => Some(PerformanceProfile::FullSpeed),
        _ => None,
    }
}

fn journal_command(command: FirmwareCommand) -> serde_json::Value {
    match command {
        FirmwareCommand::ChargeLimit(limit) => {
            serde_json::json!({"kind": "charge-limit", "percent": limit.percent()})
        }
        FirmwareCommand::Performance(profile) => {
            let mode = match profile {
                domain::PerformanceProfile::Balanced => "balanced",
                domain::PerformanceProfile::Quiet => "quiet",
                domain::PerformanceProfile::Performance => "performance",
                domain::PerformanceProfile::FullSpeed => "full-speed",
            };
            serde_json::json!({"kind": "performance", "mode": mode})
        }
        FirmwareCommand::MicrophoneMuted(muted) => {
            serde_json::json!({"kind": "microphone-muted", "value": muted})
        }
    }
}
fn is_regular(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() => Ok(true),
        Ok(_) => Err(io::Error::other("invalid machine policy file type")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[allow(unsafe_code)]
fn utc_now() -> String {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetSystemTime};
    let mut time = SYSTEMTIME::default();
    // The Windows API fills this initialized SYSTEMTIME with UTC.
    unsafe { GetSystemTime(&raw mut time) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond,
    )
}

#[cfg(test)]
mod pending_tests {
    use super::*;
    #[test]
    fn charge_policy_round_trips_and_rejects_unknown_formats() {
        let root = tempfile::tempdir().unwrap();
        let store = PolicyFiles {
            root: root.path().to_path_buf(),
        };
        let path = root.path().join("charge-policy.v2");
        fs::write(&path, "invalid 80\n").unwrap();
        assert!(store.load().is_err());
        store.save(ChargeLimit::Protection80).unwrap();
        assert_eq!(store.load().unwrap(), Some(ChargeLimit::Protection80));
        store.save(ChargeLimit::Full).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "PCM-CHARGE-1 100\n");
        assert_eq!(store.load().unwrap(), Some(ChargeLimit::Full));
    }

    #[test]
    fn inspection_never_clears_pending_marker() {
        let root = tempfile::tempdir().unwrap();
        let store = PolicyFiles {
            root: root.path().to_path_buf(),
        };
        let commands = [FirmwareCommand::ChargeLimit(ChargeLimit::Protection80)];
        store.begin(&commands).unwrap();
        assert_eq!(
            store.pending().unwrap(),
            Some(PendingWrite::Known(commands.to_vec()))
        );
        assert!(store.unsettled().unwrap());
        assert_eq!(
            store.begin(&commands).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(store.unsettled().unwrap());
    }
    #[test]
    fn pending_round_trip_and_invalid_marker_fail_closed() {
        let commands = [
            FirmwareCommand::ChargeLimit(ChargeLimit::Full),
            FirmwareCommand::ChargeLimit(ChargeLimit::Protection80),
        ];
        let bytes = serde_json::to_vec(&serde_json::json!({"schema": 1, "commands": commands.iter().copied().map(journal_command).collect::<Vec<_>>()})).unwrap();
        assert_eq!(
            parse_pending(&bytes),
            PendingWrite::Known(commands.to_vec())
        );
        assert_eq!(parse_pending(b""), PendingWrite::Invalid);
        assert_eq!(
            parse_pending(br#"{"schema":1,"commands":[]}"#),
            PendingWrite::Invalid
        );
    }
}
