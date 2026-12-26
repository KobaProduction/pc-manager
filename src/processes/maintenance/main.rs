#[cfg(windows)]
#[path = "../../infrastructure/maintenance/com.rs"]
mod com;
#[cfg(windows)]
#[path = "../../infrastructure/maintenance/firewall.rs"]
mod firewall;
#[cfg(windows)]
#[path = "../../infrastructure/maintenance/install.rs"]
mod install;
#[cfg(windows)]
#[path = "../../infrastructure/maintenance/machine.rs"]
mod machine;
#[cfg(windows)]
#[path = "../../infrastructure/maintenance/payload.rs"]
mod payload;
#[cfg(windows)]
#[path = "../../infrastructure/maintenance/restart.rs"]
mod restart;
#[cfg(windows)]
#[path = "../../infrastructure/maintenance/task.rs"]
mod task;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use std::{ffi::OsStr, io, path::Path};
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [operation, directory] if operation == "--verify-payload" => {
            payload::verify(Path::new(directory)).map(|_| ())
        }
        [operation] if operation == OsStr::new("--install") => install::install(),
        [operation] if operation == OsStr::new("--uninstall") => install::uninstall(),
        [operation] if operation == OsStr::new("--restart-runtime") => install::restart_runtime(),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Koba PC Manager Maintenance received an invalid command",
        )),
    }
}

#[cfg(target_os = "linux")]
#[path = "../../infrastructure/maintenance/linux_update.rs"]
mod linux_update;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match linux_update::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Koba PC Manager Maintenance: {error}");
            std::process::ExitCode::from(if error.kind() == std::io::ErrorKind::InvalidData {
                3
            } else {
                1
            })
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() -> std::process::ExitCode {
    std::process::ExitCode::FAILURE
}
