#[cfg(windows)]
#[path = "../../infrastructure/core/firmware/mod.rs"]
mod firmware;
#[cfg(windows)]
#[path = "../../infrastructure/core/host.rs"]
mod host;
#[cfg(windows)]
#[path = "../../infrastructure/core/policy.rs"]
mod policy;
#[cfg(windows)]
#[path = "../../infrastructure/core/policy_store.rs"]
mod policy_store;
#[cfg(windows)]
#[path = "../../infrastructure/core/smb.rs"]
mod smb;
#[cfg(windows)]
mod windows_service_host;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    windows_service_host::run()
}

#[cfg(target_os = "linux")]
#[path = "../../infrastructure/core/linux_host.rs"]
mod linux_host;

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    linux_host::run()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() -> std::process::ExitCode {
    eprintln!("Koba PC Manager does not have a machine host on this platform.");
    std::process::ExitCode::FAILURE
}
