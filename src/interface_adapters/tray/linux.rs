use std::{
    fs::{OpenOptions, TryLockError},
    io,
    path::Path,
};

use crate::labels::{self, MenuLabels};
use interprocess_communication::{installed::InstalledRuntime, preferences::PreferenceObserver};
use ksni::{TrayMethods, menu::StandardItem};
use tokio::{
    process::{Child, Command},
    signal::unix::{SignalKind, signal},
    sync::mpsc,
};

pub async fn run() -> io::Result<()> {
    let runtime = InstalledRuntime::locate()?;
    let Some(_ownership) = claim(&runtime.settings_directory)? else {
        return Ok(());
    };
    let (events, actions) = mpsc::channel(8);
    let preferences = runtime.preferences()?.observe(|| {}).ok();
    let tray = Tray {
        events,
        preferences,
    }
    .spawn()
    .await
    .map_err(io::Error::other)?;
    let manager = runtime.bin.join("pc-manager");
    let closed = serve(&manager, actions).await;
    tray.shutdown().await;
    closed
}

fn claim(directory: &Path) -> io::Result<Option<std::fs::File>> {
    let ownership = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("linux-tray.lock"))?;
    match ownership.try_lock() {
        Ok(()) => Ok(Some(ownership)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

async fn next_action(
    actions: &mut mpsc::Receiver<Action>,
    terminate: &mut tokio::signal::unix::Signal,
) -> Option<Action> {
    tokio::select! {
        action = actions.recv() => action,
        _ = tokio::signal::ctrl_c() => None,
        _ = terminate.recv() => None,
    }
}

async fn serve(manager: &Path, mut actions: mpsc::Receiver<Action>) -> io::Result<()> {
    let mut dashboard = None;
    let mut terminate = signal(SignalKind::terminate())?;
    loop {
        let action = next_action(&mut actions, &mut terminate).await;
        match action {
            Some(Action::Manager) => {
                let _ = Command::new(manager).spawn();
            }
            Some(Action::Dashboard) => dashboard_action(manager, &mut dashboard).await,
            Some(Action::Quit) | None => break,
        }
    }
    if let Some(mut process) = dashboard {
        process.kill().await?;
    }
    Ok(())
}

async fn dashboard_action(manager: &Path, dashboard: &mut Option<Child>) {
    if let Err(error) = toggle_dashboard(manager, dashboard).await {
        eprintln!("Koba tray dashboard: {error}");
    }
}

async fn toggle_dashboard(manager: &Path, dashboard: &mut Option<Child>) -> io::Result<()> {
    if let Some(mut process) = dashboard.take()
        && process.try_wait()?.is_none()
    {
        return process.kill().await;
    }
    *dashboard = Some(spawn_dashboard(manager)?);
    Ok(())
}

#[allow(unsafe_code)]
fn spawn_dashboard(manager: &Path) -> io::Result<Child> {
    let parent = libc::pid_t::try_from(std::process::id()).map_err(io::Error::other)?;
    let mut command = Command::new(manager);
    command.arg("--dashboard").kill_on_drop(true);
    // Use only async-signal-safe operations between fork and exec. Checking the parent
    // also covers a tray that exits before the child configures its death signal.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    command.spawn()
}

#[derive(Clone, Copy)]
enum Action {
    Manager,
    Dashboard,
    Quit,
}

struct Tray {
    events: mpsc::Sender<Action>,
    preferences: Option<PreferenceObserver>,
}

impl Tray {
    fn item(label: &str, action: Action) -> ksni::MenuItem<Self> {
        StandardItem {
            label: label.into(),
            activate: Box::new(move |tray: &mut Self| {
                let _ = tray.events.try_send(action);
            }),
            ..Default::default()
        }
        .into()
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "production.koba.PCManager".into()
    }
    fn title(&self) -> String {
        "Koba PC Manager".into()
    }
    fn icon_name(&self) -> String {
        "production.koba.PCManager".into()
    }

    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.events.try_send(Action::Dashboard);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        let russian = labels::russian(self.preferences.as_ref(), labels::russian_system());
        let titles = MenuLabels::new(russian);
        vec![
            Self::item(titles.open, Action::Manager),
            ksni::MenuItem::Separator,
            Self::item(titles.quit, Action::Quit),
        ]
    }
}
