use super::{
    integration_changes::IntegrationSettingsRepository, integration_settings::Settings,
    pairing::PairingRepository, preference_changes::PreferenceRepository,
};
use domain::{
    preferences::PreferenceSnapshot,
    presets::{Catalog, Preset},
};
use std::io;

pub trait AuthorityRepository:
    PreferenceRepository + IntegrationSettingsRepository + PairingRepository
{
    fn snapshot(&self) -> PreferenceSnapshot;
    fn presets(&self) -> Vec<Preset>;
    fn integrations(&self) -> Settings;
    /// # Errors
    /// Returns a storage error if the initial catalog cannot be saved.
    fn init_presets(&mut self, catalog: &Catalog) -> io::Result<bool>;
    /// # Errors
    /// Fails if the persistence operation cannot be prepared.
    fn schedule_persist(
        &self,
    ) -> io::Result<impl std::future::Future<Output = (u64, io::Result<()>)> + Send + 'static>;
}
