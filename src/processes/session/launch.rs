use crate::{
    probes, profile,
    runtime::{Launch, Mode},
    store,
};
use interprocess_communication::{
    installed::InstalledRuntime, machine::MachineClient, read_build_identity,
};
use std::{ffi::OsString, io, path::Path};

pub(super) async fn run(args: &[OsString]) -> io::Result<()> {
    let launch = match args {
        [operation, output] if operation == "--probe-installed" => {
            return probes::installed(Path::new(output)).await;
        }
        [operation] if operation == "--probe-battery" => return probes::battery().await,
        [command, options @ ..] if command == "--resident" || command == "--with-tray" => {
            installed(command == "--with-tray", options)
        }
        [command, name, identity, options @ ..] => {
            development(command, name, Path::new(identity), options)
        }
        _ => Err(usage_error()),
    }?;
    Box::pin(launch.run()).await
}

fn installed(with_tray: bool, args: &[OsString]) -> io::Result<Launch> {
    let microphone = microphone(args)?;
    let runtime = InstalledRuntime::locate()?;
    enable_service_check();
    let profile = profile::Profile::installed(&runtime)?;
    let settings = store::Store::open(&profile.path, None)?;
    let mode = Mode::Installed {
        bin: runtime.bin,
        tray: with_tray && settings.tray_autostart(),
        microphone,
    };
    Ok(Launch {
        profile,
        identity: runtime.identity,
        settings,
        mode,
    })
}

fn microphone(args: &[OsString]) -> io::Result<Option<domain::shortcuts::Chord>> {
    match args {
        [] => Ok(None),
        [key, chord] if key == "--microphone-hotkey" => chord
            .to_str()
            .and_then(domain::shortcuts::microphone_chord)
            .map(Some)
            .ok_or_else(usage_error),
        _ => Err(usage_error()),
    }
}

fn development(
    command: &std::ffi::OsStr,
    name: &std::ffi::OsStr,
    identity: &Path,
    args: &[OsString],
) -> io::Result<Launch> {
    let options = parse_options(args)?;
    let mode = options.mode(command)?;
    let profile = profile::Profile::open(name)?;
    let identity = read_build_identity(identity)?;
    let settings = store::Store::open(&profile.path, options.import)?;
    Ok(Launch {
        profile,
        identity,
        settings,
        mode,
    })
}

fn usage_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "pc-manager-session (--development | --preferences) <profile> <build-identity.json> [--import <settings.json>] [--machine-process <pid>] [--nfc] or --probe-battery",
    )
}

#[derive(Default)]
struct ProfileOptions<'a> {
    import: Option<&'a std::path::Path>,
    machine_process: Option<std::num::NonZeroU32>,
    nfc: bool,
}

impl ProfileOptions<'_> {
    fn mode(&self, command: &std::ffi::OsStr) -> io::Result<Mode> {
        match command.to_str() {
            Some("--preferences") if self.machine_process.is_none() && !self.nfc => {
                Ok(Mode::Preferences)
            }
            Some("--development") => Ok(Mode::Development {
                machine: self.machine_process.map(MachineClient::Development),
                nfc: self.nfc,
            }),
            _ => Err(usage_error()),
        }
    }
}

fn parse_options(args: &[OsString]) -> io::Result<ProfileOptions<'_>> {
    let mut options = ProfileOptions::default();
    let mut args = args.iter();
    while let Some(key) = args.next() {
        match key.to_str() {
            Some("--import") if options.import.is_none() => {
                options.import = Some(Path::new(args.next().ok_or_else(usage_error)?));
            }
            Some("--machine-process") if options.machine_process.is_none() => {
                options.machine_process = Some(process_id(args.next())?);
            }
            Some("--nfc") if !options.nfc => options.nfc = true,
            _ => return Err(usage_error()),
        }
    }
    Ok(options)
}

fn process_id(value: Option<&OsString>) -> io::Result<std::num::NonZeroU32> {
    value
        .and_then(|pid| pid.to_str())
        .and_then(|pid| pid.parse().ok())
        .ok_or_else(usage_error)
}

fn enable_service_check() {
    if let Err(error) = interprocess_communication::machine::allow_service_identity_check() {
        // Keep local controls available. The authenticated firmware read reports write access.
        eprintln!("Cannot enable machine service identity checks: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_rejects_hardware_options() {
        for args in [vec!["--nfc"], vec!["--machine-process", "42"]] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            let options = parse_options(&args).unwrap();
            assert!(options.mode("--preferences".as_ref()).is_err());
            assert!(options.mode("--development".as_ref()).is_ok());
        }
    }

    #[test]
    fn rejects_invalid_or_duplicate_switches() {
        for args in [
            vec!["--nfc", "--nfc"],
            vec!["--import"],
            vec!["--machine-process", "0"],
            vec!["--other"],
        ] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            assert!(parse_options(&args).is_err());
        }
    }
}
