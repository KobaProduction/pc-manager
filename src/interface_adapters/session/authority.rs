use std::{future, io, sync::Arc, time::Instant as StdInstant};

use domain::{integrations::Change, presets::Catalog};
use interprocess_communication::preference_server::{PreferenceMutation, PreferencePublication};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
    time::{Instant, sleep_until},
};

use crate::integration_settings::Settings;
use domain::preset_context::PresetContext;

type SaveResult = (u64, io::Result<()>);
type SaveTask = JoinHandle<SaveResult>;

pub struct Authority<R: ::application::session::authority_repository::AuthorityRepository> {
    store: R,
    changes: mpsc::Receiver<PreferenceMutation>,
    publisher: watch::Sender<PreferencePublication>,
    save_policy: ::application::session::save_policy::SavePolicy,
    saving: Option<SaveTask>,
    integrations: Option<crate::integration_command::IntegrationChannel>,
    catalog: Option<watch::Receiver<PresetContext>>,
    preset_context: PresetContext,
    reset_charge: Option<ChargeReset>,
}

use crate::charge_reset::ChargeReset;

use crate::integration_command::{IntegrationMutation, IntegrationUpdate};

impl<R: ::application::session::authority_repository::AuthorityRepository> Authority<R> {
    pub fn new(
        store: R,
    ) -> (
        Self,
        watch::Receiver<PreferencePublication>,
        mpsc::Sender<PreferenceMutation>,
    ) {
        let initial = initial_state(&store);
        let revision = initial.snapshot.revision;
        let (publisher, state) = watch::channel(initial);
        let (publish_changes, changes) = mpsc::channel(16);
        let result = Self {
            store,
            changes,
            publisher,
            save_policy: ::application::session::save_policy::SavePolicy::new(revision),
            saving: None,
            integrations: None,
            catalog: None,
            preset_context: PresetContext::default(),
            reset_charge: None,
        };
        (result, state, publish_changes)
    }

    pub fn attach_catalog(&mut self, catalog: watch::Receiver<PresetContext>) {
        self.catalog = Some(catalog);
    }

    #[cfg(windows)]
    pub fn attach_charge_reset(
        &mut self,
        devices: watch::Receiver<domain::DeviceSnapshot>,
        commands: mpsc::Sender<interprocess_communication::controls::ControlJob>,
    ) {
        self.reset_charge = Some(ChargeReset { devices, commands });
    }

    pub fn attach_integrations(
        &mut self,
    ) -> (
        watch::Receiver<Arc<Settings>>,
        mpsc::Sender<IntegrationUpdate>,
    ) {
        let (channel, client) =
            crate::integration_command::IntegrationChannel::new(self.store.integrations());
        self.integrations = Some(channel);
        (client.settings, client.sender)
    }

    #[cfg(all(test, windows))]
    pub async fn run(self) -> io::Result<()> {
        self.run_until(future::pending()).await
    }

    pub async fn run_until(mut self, shutdown: impl future::Future<Output = ()>) -> io::Result<()> {
        tokio::pin!(shutdown);
        loop {
            tokio::select! {
                () = &mut shutdown => return self.flush().await,
                command = self.changes.recv() => {
                    let Some(command) = command else {return self.flush().await;};
                    self.apply(command).await;
                }
                update = crate::integration_command::await_update(self.integrations.as_mut()) => self.integration_event(update).await,
                catalog = await_catalog(self.catalog.as_mut()) => self.catalog_event(catalog),
                () = wait_until(self.save_policy.due(self.saving.is_some()).map(Instant::from_std)) => self.start_save()?,
                result = await_save(self.saving.as_mut()) => self.finish_task(result?),
            }
        }
    }

    async fn integration_event(&mut self, update: Option<IntegrationUpdate>) {
        match update {
            Some(update) => self.apply_integration(update).await,
            None => self.integrations = None,
        }
    }

    fn catalog_event(&mut self, context: Option<PresetContext>) {
        match context {
            Some(context) => self.apply_catalog(context),
            None => self.catalog = None,
        }
    }

    fn finish_task(&mut self, (revision, saved): SaveResult) {
        self.saving = None;
        self.complete_save(revision, &saved);
    }

    async fn apply(&mut self, mutation: PreferenceMutation) {
        if mutation.done.is_closed() {
            return;
        }
        let command = crate::preference_command::translate(mutation.command);
        let result = match command {
            ::application::session::preference_changes::PreferenceCommand::ResetPreferences {
                revision,
            } => self.reset(revision).await,
            command => ::application::session::preference_changes::ApplyPreferenceChange::execute(
                &mut self.store,
                command,
                &self.publisher.borrow().catalog,
            ),
        };
        if matches!(result, Ok(true)) {
            self.changed();
        }
        let _ = mutation.done.send(result.is_ok());
    }

    async fn reset(&mut self, revision: u64) -> io::Result<bool> {
        if self.store.snapshot().revision != revision {
            return Err(io::Error::other("settings changed before reset"));
        }
        if let Some(reset) = &self.reset_charge {
            reset.confirm().await?;
        }
        ::application::session::preference_changes::ApplyPreferenceChange::execute(
            &mut self.store,
            ::application::session::preference_changes::PreferenceCommand::ResetPreferences {
                revision,
            },
            &self.publisher.borrow().catalog,
        )
    }

    fn apply_catalog(&mut self, context: PresetContext) {
        let result = self.store.init_presets(&context.catalog);
        self.preset_context = context;
        if matches!(result, Ok(true)) {
            self.changed();
        } else {
            self.publish_preferences();
        }
    }

    async fn apply_integration(&mut self, update: IntegrationUpdate) {
        if update.completed.is_closed() {
            return;
        }
        let result = match update.mutation {
            IntegrationMutation::Change(change) => self.apply_integration_change(change).await,
            IntegrationMutation::HomeAssistantConnected { id, at, source } => {
                self.record_home_connection(&id, at, source)
            }
            IntegrationMutation::HomeAssistantToken {
                digest,
                gate,
                ticket,
            } => self
                .commit_home_assistant_token(digest, &gate, ticket, &update.completed)
                .await
                .map(|()| None),
        };
        let _ = update.completed.send(result);
    }

    fn record_home_connection(
        &mut self,
        id: &str,
        at: u64,
        source: String,
    ) -> Result<Option<String>, &'static str> {
        use application::session::integration_changes::record_home_connection;
        if let Some(settings) = record_home_connection(&mut self.store, id, at, source)? {
            self.publish_integrations(settings);
        }
        Ok(None)
    }

    async fn apply_integration_change(
        &mut self,
        change: Change,
    ) -> Result<Option<String>, &'static str> {
        self.drain_before_commit().await;
        let (settings, issued) =
            ::application::session::integration_changes::ApplyIntegrationChange::execute(
                &mut self.store,
                change,
                &crate::entropy::OsEntropy,
            )
            .await?;
        self.publish_committed(settings);
        Ok(issued)
    }

    async fn commit_home_assistant_token(
        &mut self,
        digest: String,
        gate: &interprocess_communication::integrations::PairingGate,
        ticket: u64,
        reply: &oneshot::Sender<Result<Option<String>, &'static str>>,
    ) -> Result<(), &'static str> {
        // An older queued write must never overwrite the newly issued credential.
        self.drain_before_commit().await;
        ::application::session::pairing::CommitPairing::execute(
            &mut self.store,
            digest,
            !reply.is_closed() && gate.ticket() == Some(ticket),
        )
        .await?;
        self.publish_committed(self.store.integrations());
        Ok(())
    }

    fn publish_committed(&mut self, settings: Settings) {
        self.publish_integrations(settings);
        self.save_policy.started();
        self.complete_save(self.store.snapshot().revision, &Ok(()));
    }

    async fn drain_before_commit(&mut self) {
        if let Some(task) = self.saving.take() {
            match task.await {
                Ok((revision, saved)) => self.complete_save(revision, &saved),
                Err(error) => self.complete_save(
                    self.save_policy.durable_revision(),
                    &Err(io::Error::other(error)),
                ),
            }
        }
    }

    fn publish_integrations(&mut self, settings: Settings) {
        if let Some(integrations) = &self.integrations {
            integrations.publish(settings);
        }
        self.changed();
    }

    fn changed(&mut self) {
        self.publish_preferences();
        self.save_policy.changed(StdInstant::now());
    }

    fn publish_preferences(&self) {
        crate::preference_publication::publish(&self.publisher, &self.store, &self.preset_context);
    }

    fn start_save(&mut self) -> io::Result<()> {
        self.saving = Some(tokio::spawn(self.store.schedule_persist()?));
        self.save_policy.started();
        Ok(())
    }

    fn complete_save(&mut self, revision: u64, saved: &io::Result<()>) {
        let failed = saved.is_err();
        self.save_policy
            .completed(revision, !failed, StdInstant::now());
        self.publisher.send_if_modified(|current| {
            if current.save_failed == failed {
                return false;
            }
            current.save_failed = failed;
            true
        });
    }

    async fn flush(mut self) -> io::Result<()> {
        if let Some(task) = self.saving.take() {
            let (revision, saved) = task.await.map_err(io::Error::other)?;
            self.complete_save(revision, &saved);
        }
        if self.save_policy.needs_flush(self.store.snapshot().revision) {
            self.start_save()?;
            await_save(self.saving.as_mut()).await?.1?;
        }
        Ok(())
    }
}

fn initial_state(
    store: &impl ::application::session::authority_repository::AuthorityRepository,
) -> PreferencePublication {
    PreferencePublication {
        snapshot: store.snapshot(),
        save_failed: false,
        presets: Arc::new(store.presets()),
        catalog: Arc::new(Catalog::default()),
        active_presets: Arc::default(),
    }
}

async fn await_catalog(
    catalog: Option<&mut watch::Receiver<PresetContext>>,
) -> Option<PresetContext> {
    let Some(catalog) = catalog else {
        return future::pending().await;
    };
    catalog.changed().await.ok()?;
    Some(catalog.borrow_and_update().clone())
}

async fn wait_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => future::pending().await,
    }
}

async fn await_save(saving: Option<&mut SaveTask>) -> io::Result<SaveResult> {
    match saving {
        Some(task) => task.await.map_err(io::Error::other),
        None => future::pending().await,
    }
}
