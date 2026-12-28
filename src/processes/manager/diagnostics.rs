use crate::{
    AppResult, MANAGER_MIN_SIZE, Manager, Page, PreviewDialog, USAGE, integrations::Preview,
    launch, manager_window,
};
use domain::RefreshResult;
use interprocess_communication::{
    RefreshState, Session, ViewState, preferences::PreferenceChannel,
};
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

fn invalid_arguments() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, USAGE)
}

pub(super) fn run(args: &[String]) -> AppResult {
    let [mode, endpoint, identity, tail @ ..] = args else {
        return Err(invalid_arguments().into());
    };
    let identity = Path::new(identity);
    if mode == "--probe-preferences" && tail.is_empty() {
        let channel = PreferenceChannel::from_identity_file(endpoint.clone(), identity)?;
        return Ok(probe_preferences(&channel)?);
    }
    let session = Session::from_identity_file(endpoint.clone(), identity)?;
    dispatch(mode, session, tail)
}

fn dispatch(mode: &str, session: Session, tail: &[String]) -> AppResult {
    match (mode, tail) {
        ("--connect", []) => launch(Some(session), None, None),
        ("--probe" | "--probe-refresh", []) => Ok(probe(&session, mode == "--probe-refresh")?),
        ("--capture", [output]) => launch(Some(session), None, Some(output.into())),
        (_, [preferences, args @ ..]) => with_preferences(mode, session, preferences, args),
        _ => Err(invalid_arguments().into()),
    }
}

fn with_preferences(mode: &str, session: Session, endpoint: &str, args: &[String]) -> AppResult {
    let channel = PreferenceChannel::new(endpoint.to_owned(), session.expected_identity().clone())?;
    match (mode, args) {
        ("--connect", []) => launch(Some(session), Some(channel), None),
        ("--capture-layout", [output, layout @ ..]) => {
            capture_layout(session, channel, output.into(), layout)
        }
        #[cfg(any(windows, target_os = "linux"))]
        ("--capture-dashboard", [output, placement @ ..]) => {
            capture_dashboard(session, channel, output.into(), placement)
        }
        _ => Err(invalid_arguments().into()),
    }
}

fn capture_layout(
    session: Session,
    channel: PreferenceChannel,
    output: PathBuf,
    layout: &[String],
) -> AppResult {
    let [width, height, page @ ..] = layout else {
        return Err(invalid_arguments().into());
    };
    let size = [
        f32::from(width.parse::<u16>()?).clamp(MANAGER_MIN_SIZE[0], 1800.0),
        f32::from(height.parse::<u16>()?).clamp(MANAGER_MIN_SIZE[1], 1200.0),
    ];
    let (page, preview) = capture_page(page)?;
    manager_window(Some(output), size, move |context| {
        Manager::new(context, Some(session), Some(channel)).at_page(page, preview)
    })
}

#[cfg(any(windows, target_os = "linux"))]
fn capture_dashboard(
    session: Session,
    channel: PreferenceChannel,
    output: PathBuf,
    placement: &[String],
) -> AppResult {
    let anchor = match placement {
        [] => None,
        [x, y] if cfg!(windows) => Some([x.parse()?, y.parse()?]),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
    };
    crate::dashboard_window(session, channel, anchor, Some(output), false)
}

fn capture_page(view: &[String]) -> io::Result<(Page, Option<PreviewDialog>)> {
    let name = match view {
        [] => "overview",
        [name] => name.as_str(),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    };
    named_page(name)
}
fn named_page(name: &str) -> io::Result<(Page, Option<PreviewDialog>)> {
    Ok(match name {
        "overview" => (Page::Overview, None),
        "device" => (Page::Device, None),
        "hotkeys" => (Page::Hotkeys, None),
        "home-assistant" => (Page::HomeAssistant, None),
        "mcp" => (Page::Mcp, None),
        "settings" => (Page::Settings, None),
        #[cfg(windows)]
        "phone" => (Page::Phone, None),
        "about" => (Page::About, None),
        _ => return dialog_page(name),
    })
}
fn dialog_page(name: &str) -> io::Result<(Page, Option<PreviewDialog>)> {
    Ok(match name {
        "license" => (Page::About, Some(PreviewDialog::License)),
        "reset-settings" => (Page::Settings, Some(PreviewDialog::ResetSettings)),
        "nfc-records" => (Page::Device, Some(PreviewDialog::NfcRecords)),
        "nfc-edit" => (Page::Device, Some(PreviewDialog::NfcEdit)),
        "presets" => (Page::Settings, Some(PreviewDialog::Presets)),
        _ => return integration_page(name),
    })
}
fn integration_page(name: &str) -> io::Result<(Page, Option<PreviewDialog>)> {
    let (page, preview) = match name {
        "pairing" => (Page::HomeAssistant, Preview::Pairing),
        "ha-addresses" => (Page::HomeAssistant, Preview::Addresses),
        "mcp-addresses" => (Page::Mcp, Preview::Addresses),
        "ha-permissions" => (Page::HomeAssistant, Preview::Permissions),
        "mcp-permissions" => (Page::Mcp, Preview::Permissions),
        _ => return Err(invalid_arguments()),
    };
    Ok((page, Some(PreviewDialog::Integration(preview))))
}

fn probe_preferences(channel: &PreferenceChannel) -> io::Result<()> {
    let mut observer = channel.observe(|| {})?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let state = tokio::time::timeout(Duration::from_secs(5), observer.changed()).await??;
            let snapshot = state.snapshot.ok_or_else(|| {
                io::Error::other(
                    state
                        .error
                        .unwrap_or_else(|| "missing preference snapshot".into()),
                )
            })?;
            println!("{snapshot:#?}");
            Ok(())
        })
}

fn probe(session: &Session, refresh: bool) -> io::Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(22), inspect(session, refresh)).await?
        })
}

async fn inspect(session: &Session, refresh: bool) -> io::Result<()> {
    let mut observer = session.observe(|| {})?;
    let mut requested = false;
    loop {
        let state = observer.changed().await?;
        let Some(status) = refresh_status(&state)? else {
            continue;
        };
        if !refresh || matches!(status, RefreshState::Finished(_)) {
            return report(&state);
        }
        if !requested && status == RefreshState::Idle {
            queue_refresh(&observer)?;
            requested = true;
        }
    }
}
fn refresh_status(state: &ViewState) -> io::Result<Option<RefreshState>> {
    match state {
        ViewState::Observing { refresh, .. } => Ok(Some(*refresh)),
        ViewState::Connecting => Ok(None),
        ViewState::Offline(health) => Err(io::Error::other(format!("{health:?}"))),
        ViewState::Failed(error) => Err(io::Error::other(error.clone())),
    }
}
fn queue_refresh(observer: &interprocess_communication::Observer) -> io::Result<()> {
    if observer.refresh() {
        Ok(())
    } else {
        Err(io::Error::other("could not queue refresh"))
    }
}
fn report(state: &ViewState) -> io::Result<()> {
    let ViewState::Observing {
        snapshot,
        health,
        refresh: state,
    } = state
    else {
        return Err(io::Error::other("missing device snapshot"));
    };
    println!("Runtime health: {health:?}");
    println!("{snapshot:#?}");
    if let RefreshState::Finished(result) = state
        && *result != RefreshResult::Completed
    {
        return Err(io::Error::other(format!("refresh {result:?}")));
    }
    Ok(())
}
