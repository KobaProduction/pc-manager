#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "../../interface_adapters/firmware_status.rs"]
mod firmware_status;
#[cfg(windows)]
#[path = "../../infrastructure/tray/instance_lock.rs"]
mod instance_lock;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/tray/labels.rs"]
mod labels;
#[cfg(windows)]
#[path = "../../infrastructure/tray/popup_menu.rs"]
mod popup_menu;
#[cfg(windows)]
#[path = "../../infrastructure/tray/process_launch.rs"]
mod process_launch;
#[cfg(windows)]
#[path = "../../infrastructure/tray/tray_icon.rs"]
mod tray_icon;
#[cfg(windows)]
#[path = "../../infrastructure/tray/window_dispatch.rs"]
mod window_dispatch;
#[cfg(windows)]
#[path = "../../interface_adapters/tray/windows.rs"]
mod windows;
#[cfg(windows)]
#[path = "../../infrastructure/tray/windows_dashboard.rs"]
mod windows_dashboard;
#[cfg(windows)]
#[path = "../../infrastructure/tray/windows_restart.rs"]
mod windows_restart;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    windows::run(
        std::env::args_os()
            .skip(1)
            .any(|arg| arg == "--open-dashboard"),
    )
}

#[cfg(target_os = "linux")]
#[path = "../../interface_adapters/tray/linux.rs"]
mod linux;

#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::io::Result<()> {
    linux::run().await
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() -> std::process::ExitCode {
    eprintln!("Koba PC Manager does not have a tray host on this platform.");
    std::process::ExitCode::FAILURE
}
