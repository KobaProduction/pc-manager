use domain::RuntimeHealth;
use interprocess_communication::{Observer, ViewState, installed::InstalledRuntime};
use std::{io, path::Path, time::Duration};

pub(super) async fn battery() -> io::Result<()> {
    let observed =
        tokio::task::spawn_blocking(|| windows_native::battery::Battery::default().read())
            .await
            .map_err(std::io::Error::other)?;
    println!("{observed:#?}");
    Ok(())
}

pub(super) async fn installed(path: &Path) -> io::Result<()> {
    let runtime = InstalledRuntime::locate()?;
    let report = tokio::time::timeout(Duration::from_secs(12), report(&runtime)).await??;
    let bytes = serde_json::to_vec(&report).map_err(io::Error::other)?;
    tokio::task::spawn_blocking({
        let path = path.to_owned();
        move || std::fs::write(path, bytes)
    })
    .await
    .map_err(io::Error::other)?
}

async fn report(runtime: &InstalledRuntime) -> io::Result<serde_json::Value> {
    let mut devices = runtime.session()?.observe(|| {})?;
    let mut preferences = runtime.preferences()?.observe(|| {})?;
    let health = health(&mut devices).await?;
    let preferences = preferences.changed().await?;
    Ok::<_, io::Error>(serde_json::json!({
        "compatible": health == RuntimeHealth::Ready && preferences.connected && preferences.snapshot.is_some(),
        "sessionVersion": runtime.identity.version,
        "sessionBuild": runtime.identity.build,
        "build": runtime.identity.build,
        "health": format!("{health:?}"),
    }))
}

async fn health(devices: &mut Observer) -> io::Result<RuntimeHealth> {
    loop {
        match devices.changed().await? {
            ViewState::Observing { health, .. } | ViewState::Offline(health) => return Ok(health),
            ViewState::Failed(error) => return Err(io::Error::other(error)),
            ViewState::Connecting => {}
        }
    }
}
