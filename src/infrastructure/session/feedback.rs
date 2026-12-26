pub(crate) use crate::notices::{Feedback, PresetNotice};
use crate::{
    notices::{self, Observed},
    osd::Presenter,
};
use domain::{DeviceSnapshot, preferences::LanguagePreference};
use interprocess_communication::preference_server::PreferencePublication;
use std::future;
use tokio::sync::{mpsc, watch};

pub async fn follow(
    devices: Option<watch::Receiver<DeviceSnapshot>>,
    preferences: watch::Receiver<PreferencePublication>,
    mut commands: mpsc::Receiver<Feedback>,
) {
    if let Some(mut devices) = devices
        && let Ok(Ok(presenter)) = tokio::task::spawn_blocking(Presenter::start).await
    {
        observe(&mut devices, &preferences, &mut commands, &presenter).await;
    }
    drop(commands);
    future::pending::<()>().await;
}
async fn observe(
    devices: &mut watch::Receiver<DeviceSnapshot>,
    preferences: &watch::Receiver<PreferencePublication>,
    commands: &mut mpsc::Receiver<Feedback>,
    presenter: &Presenter,
) {
    let mut previous = Observed::default();
    let _ = previous.update(&devices.borrow_and_update());
    loop {
        let change = tokio::select! {
                    biased;
                    Some(command) = commands.recv() => {
        command_event(&mut previous,command)
                    }
                    result = devices.changed() => {
                        if result.is_err() { break; }
                        previous.update(&devices.borrow_and_update())
                    }
                };
        if !change.is_empty() {
            announce(presenter, &preferences.borrow(), &change);
        }
    }
}

fn command_event(previous: &mut Observed, command: Feedback) -> Vec<Feedback> {
    if let Feedback::Preset(notice) = &command {
        previous.applied_preset(notice);
    }
    vec![command]
}

fn announce(presenter: &Presenter, state: &PreferencePublication, feedback: &[Feedback]) {
    let language = state.snapshot.language;
    let system = if language == LanguagePreference::System {
        sys_locale::get_locale()
    } else {
        None
    };
    let russian = notices::use_russian(language, system.as_deref());
    if let Some(notice) = notices::notice(&state.snapshot, feedback, russian) {
        presenter.present(notice);
    }
}
