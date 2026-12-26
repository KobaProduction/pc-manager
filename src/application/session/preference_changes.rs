use domain::{
    preferences::PreferenceChange,
    presets::{Catalog, Preset},
};
use std::io;

pub trait PreferenceRepository {
    /// # Errors
    /// Returns a storage error if the change cannot be applied.
    fn apply_setting(&mut self, change: PreferenceChange) -> io::Result<bool>;
    /// # Errors
    /// Fails when the repository cannot save the supplied presets.
    fn save_presets(&mut self, revision: u64, presets: Vec<Preset>) -> io::Result<bool>;
    /// # Errors
    /// Fails when the catalog defaults cannot be restored.
    fn reset_presets(&mut self, revision: u64, catalog: &Catalog) -> io::Result<bool>;
    /// # Errors
    /// Fails when the user settings cannot be restored.
    fn reset_preferences(&mut self, revision: u64, catalog: &Catalog) -> io::Result<bool>;
}

pub enum PreferenceCommand {
    Setting(PreferenceChange),
    SavePresets { revision: u64, presets: Vec<Preset> },
    ResetPresets { revision: u64 },
    ResetPreferences { revision: u64 },
}

pub struct ApplyPreferenceChange;

impl ApplyPreferenceChange {
    /// # Errors
    /// Returns the error from the requested repository operation.
    pub fn execute(
        repository: &mut impl PreferenceRepository,
        command: PreferenceCommand,
        catalog: &Catalog,
    ) -> io::Result<bool> {
        match command {
            PreferenceCommand::Setting(change) => repository.apply_setting(change),
            PreferenceCommand::SavePresets { revision, presets } => {
                repository.save_presets(revision, presets)
            }
            PreferenceCommand::ResetPresets { revision } => {
                repository.reset_presets(revision, catalog)
            }
            PreferenceCommand::ResetPreferences { revision } => {
                repository.reset_preferences(revision, catalog)
            }
        }
    }
}
