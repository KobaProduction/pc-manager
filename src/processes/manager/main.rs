#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/manager/activation.rs"]
mod activation;
#[path = "../../interface_adapters/manager/capture.rs"]
mod capture;
#[path = "../../infrastructure/manager/control_worker.rs"]
mod control_worker;
#[path = "../../interface_adapters/manager/controls.rs"]
mod controls;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/manager/dashboard.rs"]
mod dashboard;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/manager/dashboard_indicators.rs"]
mod dashboard_indicators;
#[cfg(windows)]
#[path = "../../interface_adapters/manager/dashboard_windows.rs"]
mod dashboard_windows;
#[path = "../../interface_adapters/manager/device_page.rs"]
mod device_page;
mod diagnostics;
#[path = "../../interface_adapters/firmware_status.rs"]
mod firmware_status;
#[path = "../../interface_adapters/manager/icons.rs"]
mod icons;
#[cfg(windows)]
#[path = "../../infrastructure/manager/installer_windows.rs"]
mod installer_windows;
#[path = "../../infrastructure/manager/integration_worker.rs"]
mod integration_worker;
#[path = "../../interface_adapters/manager/integrations.rs"]
mod integrations;
#[path = "../../interface_adapters/manager/nfc.rs"]
mod nfc;
#[path = "../../infrastructure/manager/nfc_worker.rs"]
mod nfc_worker;
#[cfg(windows)]
#[path = "../../infrastructure/manager/popup_native.rs"]
mod popup_native;
#[path = "../../interface_adapters/manager/presentation.rs"]
mod presentation;
#[path = "../../interface_adapters/manager/presets.rs"]
mod presets;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../interface_adapters/manager/update.rs"]
mod update;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../infrastructure/manager/update_backend.rs"]
mod update_backend;
#[cfg(windows)]
#[path = "../../infrastructure/manager/window_activation.rs"]
mod window_activation;
#[cfg(windows)]
#[path = "../../interface_adapters/manager/window_caption.rs"]
mod window_caption;
#[cfg(windows)]
#[path = "../../interface_adapters/manager/window_reveal.rs"]
mod window_reveal;
#[cfg(windows)]
#[path = "../../infrastructure/manager/window_windows.rs"]
mod window_windows;

use eframe::egui;
use interprocess_communication::{Session, preferences::PreferenceChannel};
use presentation::{Manager, Page, PreviewDialog};
use std::{
    io,
    path::{Path, PathBuf},
};

const MANAGER_SIZE: [f32; 2] = [900.0, 620.0];
const MANAGER_MIN_SIZE: [f32; 2] = [440.0, 320.0];

type AppResult = Result<(), Box<dyn std::error::Error>>;

fn main() -> AppResult {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => launch_installed(InstalledPage::Current),
        [mode] => single_option(mode),
        #[cfg(windows)]
        [mode, x, y] if mode == "--dashboard" => launch_dashboard(Some([x.parse()?, y.parse()?])),
        _ => diagnostics::run(&args),
    }
}
fn single_option(mode: &str) -> AppResult {
    match mode {
        #[cfg(windows)]
        "--phone-tap" => launch_installed(InstalledPage::PhoneTap),
        "--overview" => launch_installed(InstalledPage::Overview),
        "--updates" => launch_installed(InstalledPage::Updates),
        #[cfg(any(windows, target_os = "linux"))]
        "--background-update" => Ok(update::background_notice()?),
        #[cfg(windows)]
        "--tray-dashboard" => launch_tray_dashboard(),
        "--dashboard" => launch_dashboard(None),
        "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn launch_installed(page: InstalledPage) -> Result<(), Box<dyn std::error::Error>> {
    use interprocess_communication::installed::InstalledRuntime;
    match InstalledRuntime::locate() {
        Ok(installed) => {
            let Some(instance) = activation::Instance::start(&installed, page.target())? else {
                return Ok(());
            };
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new(installed.bin.join("start-session")).spawn();
            let session = installed.session()?;
            let preferences = installed.preferences()?;
            launch_session(session, preferences, instance)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => launch(None, None, None),
        Err(error) => Err(error.into()),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn launch_installed(_: InstalledPage) -> Result<(), Box<dyn std::error::Error>> {
    launch(None, None, None)
}

enum InstalledPage {
    Current,
    Overview,
    #[cfg(windows)]
    PhoneTap,
    Updates,
}

#[cfg(any(windows, target_os = "linux"))]
impl InstalledPage {
    fn target(self) -> interprocess_communication::activation::Target {
        use interprocess_communication::activation::Target;
        match self {
            InstalledPage::Current => Target::Current,
            #[cfg(windows)]
            InstalledPage::PhoneTap => Target::PhoneTap,
            InstalledPage::Overview => Target::Overview,
            InstalledPage::Updates => Target::Updates,
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn launch_session(
    session: Session,
    preferences: PreferenceChannel,
    instance: activation::Instance,
) -> AppResult {
    manager_window(None, MANAGER_SIZE, move |context| {
        let mut manager = Manager::new(context, Some(session), Some(preferences));
        manager.set_activation(instance);
        manager
    })
}

const USAGE: &str = "\
pc-manager --dashboard
pc-manager --connect <session> <build-identity.json> [preferences-endpoint]
pc-manager --probe | --probe-refresh <session> <build-identity.json>
pc-manager --probe-preferences <preferences-endpoint> <build-identity.json>
pc-manager --capture <session> <build-identity.json> <capture.png>
pc-manager --capture-layout <session> <build-identity.json> <preferences> <capture.png> <width> <height> [view]
pc-manager --capture-dashboard <session> <build-identity.json> <preferences> <capture.png> [<x> <y>]";

fn launch(
    session: Option<Session>,
    preferences: Option<PreferenceChannel>,
    capture_path: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    manager_window(capture_path, MANAGER_SIZE, move |context| {
        Manager::new(context, session, preferences)
    })
}

fn manager_window(
    capture_path: Option<PathBuf>,
    size: [f32; 2],
    create: impl FnOnce(&egui::Context) -> Manager + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let config = manager_options(size, capture_path.is_none())?;
    run_window(config, capture_path, move |creation, capture| {
        let manager = create(&creation.egui_ctx);
        #[cfg(windows)]
        let manager = {
            let mut manager = manager;
            manager.prepare_window(creation);
            manager
        };
        Ok(match capture {
            Some(capture) => Box::new(capture::CaptureApp::new(manager, capture)),
            None => Box::new(manager),
        })
    })
}

fn manager_options(size: [f32; 2], active: bool) -> image::ImageResult<eframe::NativeOptions> {
    Ok(eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("production.koba.PCManager")
            .with_icon(app_icon()?)
            .with_decorations(!cfg!(windows))
            .with_active(active)
            .with_inner_size(size)
            .with_min_inner_size(MANAGER_MIN_SIZE),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    })
}

type WindowResult = Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>>;
fn run_window(
    config: eframe::NativeOptions,
    capture_path: Option<PathBuf>,
    create: impl FnOnce(&eframe::CreationContext<'_>, Option<capture::Capture>) -> WindowResult
    + 'static,
) -> AppResult {
    let (report, result) = std::sync::mpsc::channel();
    let capture = capture_path.map(|path| capture::Capture::new(path, report));
    let capturing = capture.is_some();
    eframe::run_native(
        "Koba PC Manager",
        config,
        Box::new(move |creation| create(creation, capture)),
    )?;
    if capturing {
        result.try_recv()??;
    }
    Ok(())
}

fn app_icon() -> image::ImageResult<egui::IconData> {
    let icon = image::load_from_memory_with_format(
        include_bytes!("../../../assets/app-icon.ico"),
        image::ImageFormat::Ico,
    )?
    .into_rgba8();
    let (width, height) = icon.dimensions();
    Ok(egui::IconData {
        rgba: icon.into_raw(),
        width,
        height,
    })
}

#[cfg(any(windows, target_os = "linux"))]
fn launch_dashboard(anchor: Option<[i32; 2]>) -> Result<(), Box<dyn std::error::Error>> {
    let installed = interprocess_communication::installed::InstalledRuntime::locate()?;
    dashboard_window(
        installed.session()?,
        installed.preferences()?,
        anchor,
        None,
        false,
    )
}

#[cfg(windows)]
fn launch_tray_dashboard() -> Result<(), Box<dyn std::error::Error>> {
    let installed = interprocess_communication::installed::InstalledRuntime::locate()?;
    dashboard_window(
        installed.session()?,
        installed.preferences()?,
        None,
        None,
        true,
    )
}

#[cfg(any(windows, target_os = "linux"))]
fn dashboard_options(
    capture: Option<&Path>,
    tray_owned: bool,
) -> image::ImageResult<eframe::NativeOptions> {
    Ok(eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("production.koba.PCManager.Dashboard")
            .with_icon(app_icon()?)
            .with_inner_size([dashboard::WIDTH, 195.0])
            .with_resizable(false)
            .with_always_on_top()
            .with_active(capture.is_none() && !tray_owned)
            .with_visible(!tray_owned)
            .with_decorations(false)
            .with_taskbar(false),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    })
}

#[cfg(any(windows, target_os = "linux"))]
fn dashboard_window(
    session: Session,
    preferences: PreferenceChannel,
    anchor: Option<[i32; 2]>,
    image: Option<PathBuf>,
    tray_owned: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let executable = std::env::current_exe()?;
    let options = dashboard_options(image.as_deref(), tray_owned)?;
    run_window(options, image, move |creation, capture| {
        let launch = dashboard::Launch {
            open_manager: Box::new(move || open_manager(&executable)),
            capture,
            #[cfg(windows)]
            anchor,
        };
        #[cfg(not(windows))]
        let _ = anchor;
        let app = dashboard::Dashboard::connect(&creation.egui_ctx, &session, &preferences, launch);
        #[cfg(windows)]
        let app = prepare_dashboard(creation, app, anchor, tray_owned)?;
        Ok(Box::new(app))
    })
}

#[cfg(windows)]
fn prepare_dashboard(
    creation: &eframe::CreationContext<'_>,
    app: dashboard::Dashboard,
    anchor: Option<[i32; 2]>,
    tray_owned: bool,
) -> io::Result<dashboard::Dashboard> {
    if let Some(anchor) = anchor {
        dashboard_windows::place(creation, anchor, None, None);
    }
    if tray_owned {
        Ok(app.with_popup(dashboard_windows::Popup::prepare(creation)?))
    } else {
        Ok(app)
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn open_manager(path: &Path) -> bool {
    let mut command = std::process::Command::new(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.spawn().is_ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn launch_dashboard(_: Option<[i32; 2]>) -> Result<(), Box<dyn std::error::Error>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "The dashboard requires a desktop session host",
    )
    .into())
}
