use domain::preset_context::PresetContext;
use interprocess_communication::preference_server::PreferencePublication;
use std::sync::Arc;
use tokio::sync::watch;

pub fn publish<R: ::application::session::authority_repository::AuthorityRepository>(
    publisher: &watch::Sender<PreferencePublication>,
    store: &R,
    context: &PresetContext,
) {
    let snapshot = store.snapshot();
    publisher.send_if_modified(|current| {
        let changed = current.snapshot != snapshot;
        if changed {
            current.snapshot = snapshot;
            current.presets = Arc::new(store.presets());
        }
        update_context(current, context) || changed
    });
}

fn update_context(current: &mut PreferencePublication, context: &PresetContext) -> bool {
    let mut changed = false;
    if *current.catalog != context.catalog {
        current.catalog = Arc::new(context.catalog.clone());
        changed = true;
    }
    let active = context
        .observed
        .active_presets(&context.catalog, &current.presets);
    if *current.active_presets != active {
        current.active_presets = Arc::new(active);
        changed = true;
    }
    changed
}
