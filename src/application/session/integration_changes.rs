use super::integration_settings::{EntropySource, Settings};
use domain::integrations::Change;

/// Persistence contract for applying integration changes without knowing the file store.
pub trait IntegrationSettingsRepository {
    fn load_integration_settings(&self) -> Settings;
    /// # Errors
    /// Fails if the settings cannot be written.
    fn commit_integrations(
        &mut self,
        settings: &Settings,
    ) -> impl std::future::Future<Output = Result<(), &'static str>> + Send;

    /// # Errors
    /// Fails if the connection timestamp cannot be staged for the next settings save.
    fn stage_activity(&mut self, settings: &Settings) -> std::io::Result<()>;
}

/// The committed settings and any newly issued one-time secret.
pub type AppliedChange = (Settings, Option<String>);

pub struct ApplyIntegrationChange;

impl ApplyIntegrationChange {
    /// # Errors
    /// Rejects invalid changes and returns a save error if persistence fails.
    pub async fn execute(
        repository: &mut impl IntegrationSettingsRepository,
        change: Change,
        entropy: &impl EntropySource,
    ) -> Result<AppliedChange, &'static str> {
        let mut settings = repository.load_integration_settings();
        let issued = settings.apply(change, entropy)?;
        repository.commit_integrations(&settings).await?;
        Ok((settings, issued))
    }
}

/// # Errors
/// A revoked connection may disappear before its subscription can be recorded.
pub fn record_home_connection(
    repository: &mut impl IntegrationSettingsRepository,
    id: &str,
    at: u64,
    source: String,
) -> Result<Option<Settings>, &'static str> {
    let mut settings = repository.load_integration_settings();
    let token = settings
        .home_assistant
        .tokens
        .iter_mut()
        .find(|token| token.connection.id == id)
        .ok_or("missing-connection")?;
    if !token.observe(at, source) {
        return Ok(None);
    }
    repository
        .stage_activity(&settings)
        .map_err(|_| "save-failed")?;
    Ok(Some(settings))
}
