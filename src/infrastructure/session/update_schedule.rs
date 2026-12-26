use std::{future, path::PathBuf, process::Command};

use interprocess_communication::preference_server::PreferencePublication;
use tokio::{
    sync::watch,
    time::{Instant, MissedTickBehavior, interval_at},
};

pub async fn run(executable: Option<PathBuf>, settings: watch::Receiver<PreferencePublication>) {
    let Some(executable) = executable else {
        return future::pending().await;
    };
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        future::pending::<()>().await;
    }
    let mut schedule = interval_at(
        Instant::now() + ::application::updates::FIRST_CHECK_AFTER,
        ::application::updates::CHECK_INTERVAL,
    );
    schedule.set_missed_tick_behavior(MissedTickBehavior::Skip);
    loop {
        schedule.tick().await;
        if settings.borrow().snapshot.check_updates {
            check(executable.clone()).await;
        }
    }
}

async fn check(app: PathBuf) {
    let _ =
        tokio::task::spawn_blocking(move || Command::new(app).arg("--background-update").status())
            .await;
}
