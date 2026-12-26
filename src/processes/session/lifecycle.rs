use crate::{authority::Authority, store::Store};
use std::io;
use tokio::sync::oneshot;

/// A session must finish its last preference write before acknowledging shutdown.
pub(super) async fn with_writer(
    authority: Authority<Store>,
    work: impl Future<Output = io::Result<()>>,
) -> io::Result<()> {
    let (stop, shutdown) = oneshot::channel::<()>();
    let writer = tokio::spawn(authority.run_until(async {
        let _ = shutdown.await;
    }));
    let result = work.await;
    let _ = stop.send(());
    writer.await.map_err(io::Error::other)??;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::preferences::{PreferenceChange, ThemePreference};
    use interprocess_communication::preference_server::{Mutation, PreferenceMutation};

    #[tokio::test]
    async fn shutdown_flushes_accepted_changes_even_on_session_error() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path(), None).unwrap();
        let (authority, _, requests) = Authority::new(store);
        let work = async {
            let (done, accepted) = oneshot::channel();
            let command = Mutation::Setting(PreferenceChange::Theme(ThemePreference::Dark));
            requests
                .send(PreferenceMutation { command, done })
                .await
                .unwrap();
            assert!(accepted.await.unwrap());
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        };
        let result = with_writer(authority, work).await.unwrap_err();
        assert_eq!(result.kind(), io::ErrorKind::BrokenPipe);
        let restored = Store::open(directory.path(), None).unwrap();
        assert_eq!(restored.snapshot().theme, ThemePreference::Dark);
    }
}
