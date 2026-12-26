#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "../../infrastructure/session/actions.rs"]
mod actions;
#[cfg(windows)]
#[path = "../../infrastructure/session/audio.rs"]
mod audio;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/session/authority.rs"]
mod authority;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/session/battery_sampling.rs"]
mod battery_sampling;
#[cfg(windows)]
#[path = "../../infrastructure/session/brightness.rs"]
mod brightness;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/charge_reset.rs"]
mod charge_reset;
#[cfg(any(windows, target_os = "linux"))]
mod device_identity;
#[cfg(windows)]
#[path = "../../infrastructure/session/device_state.rs"]
mod device_state;
#[cfg(windows)]
#[path = "../../infrastructure/session/display.rs"]
mod display;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/document_projection.rs"]
mod document_projection;
#[cfg(windows)]
#[path = "../../infrastructure/session/energy_saver.rs"]
mod energy_saver;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/entropy.rs"]
mod entropy;
#[cfg(windows)]
#[path = "../../infrastructure/session/feedback.rs"]
mod feedback;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/session/integration_command.rs"]
mod integration_command;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/integration_document.rs"]
mod integration_document;
#[cfg(any(windows, target_os = "linux"))]
mod lifecycle;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/platform_device_identity.rs"]
mod platform_device_identity;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/session/preference_command.rs"]
mod preference_command;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/session/preference_publication.rs"]
mod preference_publication;
#[cfg(windows)]
#[path = "../../infrastructure/session/windows_events.rs"]
mod windows_events;
#[cfg(any(windows, target_os = "linux"))]
use ::application::session::integration_settings;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
#[path = "../../infrastructure/session/linux/mod.rs"]
mod linux_device;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/media.rs"]
mod media;
#[cfg(windows)]
#[path = "../../infrastructure/session/native_com.rs"]
mod native_com;
#[cfg(windows)]
#[path = "../../infrastructure/session/nfc/mod.rs"]
mod nfc;
#[cfg(target_os = "linux")]
#[path = "../../infrastructure/session/linux/nfc.rs"]
mod nfc;
#[cfg(windows)]
#[path = "../../interface_adapters/session/notices.rs"]
mod notices;
#[cfg(windows)]
#[path = "../../infrastructure/session/osd.rs"]
mod osd;
#[cfg(windows)]
#[path = "../../infrastructure/session/power_events.rs"]
mod power_events;
#[cfg(windows)]
#[path = "../../infrastructure/session/power_schemes.rs"]
mod power_schemes;
#[cfg(windows)]
#[path = "../../infrastructure/session/power_watch.rs"]
mod power_watch;
#[cfg(windows)]
#[path = "../../infrastructure/session/profile.rs"]
mod profile;
#[cfg(any(windows, target_os = "linux"))]
mod remote;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/remote_sampling.rs"]
mod remote_sampling;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/store.rs"]
mod store;
#[cfg(windows)]
#[path = "../../infrastructure/session/system_actions.rs"]
mod system_actions;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/tag_memory.rs"]
mod tag_memory;
#[cfg(windows)]
#[path = "../../infrastructure/session/telemetry.rs"]
mod telemetry;
#[cfg(target_os = "linux")]
#[path = "../../infrastructure/session/linux/telemetry.rs"]
mod telemetry;
#[cfg(all(test, windows))]
mod tests;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/session/update_schedule.rs"]
mod update_schedule;
#[cfg(windows)]
#[path = "../../infrastructure/session/vendor_actions.rs"]
mod vendor_actions;
#[cfg(windows)]
#[path = "../../infrastructure/session/vendor_input.rs"]
mod vendor_input;

#[cfg(windows)]
mod launch;
#[cfg(windows)]
mod probes;
#[cfg(windows)]
mod runtime;

#[cfg(windows)]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    launch::run(&args).await
}

#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    linux::run().await
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() -> std::process::ExitCode {
    eprintln!("The Rust session is currently available for Windows development profiles.");
    std::process::ExitCode::FAILURE
}
