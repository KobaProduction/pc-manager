use super::integration_settings::{EntropySource, Settings};
use domain::integrations::Change;

/// Persistence contract for applying integration changes without knowing the file store.
pub trait IntegrationSettingsRepository {
    fn load_integration_settings(&self) -> Settings;
    /// # Errors
    /// Fails if the settings cannot be written.
    fn persist_integration_settings(&mut self, settings: &Settings) -> std::io::Result<()>;
}

/// The committed settings and any newly issued one-time secret.
pub type AppliedChange = (Settings, Option<String>);

pub struct ApplyIntegrationChange;

impl ApplyIntegrationChange {
    /// # Errors
    /// Rejects invalid changes and returns a save error if persistence fails.
    pub fn execute(
        repository: &mut impl IntegrationSettingsRepository,
        change: Change,
        entropy: &impl EntropySource,
    ) -> Result<AppliedChange, &'static str> {
        let mut settings = repository.load_integration_settings();
        let issued = settings.apply(change, entropy)?;
        repository
            .persist_integration_settings(&settings)
            .map_err(|_| "save-failed")?;
        Ok((settings, issued))
    }
}
