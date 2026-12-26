use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use crate::document_projection::{
    change_preference, clear_user_settings, preferences as project_document, set_presets,
};
use domain::{
    preferences::{PreferenceChange, PreferenceSnapshot},
    presets::{Catalog, Preset, STARTER_VERSION},
};
use serde_json::{Value, json};

use crate::integration_settings::Settings;

const SETTINGS_LIMIT: usize = 65_536;

pub struct Store {
    _ownership: File,
    path: PathBuf,
    document: Value,
    snapshot: PreferenceSnapshot,
}

struct StagedDocument {
    document: Value,
    snapshot: PreferenceSnapshot,
}

impl Store {
    pub fn open(directory: &Path, import: Option<&Path>) -> io::Result<Self> {
        let ownership = lock_profile(directory)?;
        let path = directory.join("settings.json");
        let document = Self::load(&path, import)?;
        let snapshot = project_document(&document)?;
        Ok(Self {
            _ownership: ownership,
            path,
            document,
            snapshot,
        })
    }

    fn load(path: &Path, import: Option<&Path>) -> io::Result<Value> {
        let exists = check_regular_or_missing(path)?;
        match (exists, import) {
            (true, Some(_)) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "profile already contains settings",
            )),
            (true, None) => read_document(path),
            (false, Some(source)) => {
                let document = read_document(source)?;
                project_document(&document)?;
                let bytes = serialized(&document)?;
                write_document(path, &bytes)?;
                Ok(document)
            }
            (false, None) => Ok(json!({"schema": 1, "revision": 0, "ui": {}})),
        }
    }

    pub fn snapshot(&self) -> PreferenceSnapshot {
        self.snapshot
    }

    pub fn tray_autostart(&self) -> bool {
        self.snapshot.tray_autostart
    }

    pub fn apply(&mut self, change: PreferenceChange) -> io::Result<bool> {
        if self.snapshot.contains(change) {
            return Ok(false);
        }
        let mut candidate = self.document.clone();
        change_preference(&mut candidate, change);
        self.accept(candidate)
    }
    pub fn persisted_bytes(&self) -> io::Result<(PathBuf, Vec<u8>)> {
        Ok((self.path.clone(), serialized(&self.document)?))
    }

    pub fn integrations(&self) -> Settings {
        crate::integration_document::from_document(&self.document)
    }

    pub fn save_integrations(&mut self, settings: &Settings) -> io::Result<()> {
        let (staged, _) = self.stage_integrations(settings)?;
        self.commit(staged);
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn stage_integrations(&self, settings: &Settings) -> io::Result<(StagedDocument, Vec<u8>)> {
        let mut candidate = self.document.clone();
        crate::integration_document::write_document(settings, &mut candidate);
        self.stage(candidate)
    }

    fn stage(&self, mut candidate: Value) -> io::Result<(StagedDocument, Vec<u8>)> {
        candidate["schema"] = json!(1);
        candidate["revision"] = json!(
            self.snapshot
                .revision
                .checked_add(1)
                .ok_or_else(|| io::Error::other("settings revision exhausted"))?
        );
        let snapshot = project_document(&candidate)?;
        let bytes = serialized(&candidate)?;
        Ok((
            StagedDocument {
                document: candidate,
                snapshot,
            },
            bytes,
        ))
    }

    fn commit(&mut self, staged: StagedDocument) {
        self.document = staged.document;
        self.snapshot = staged.snapshot;
    }

    fn accept(&mut self, candidate: Value) -> io::Result<bool> {
        if candidate == self.document {
            return Ok(false);
        }
        let (staged, _) = self.stage(candidate)?;
        self.commit(staged);
        Ok(true)
    }
    pub fn presets(&self) -> Vec<Preset> {
        crate::document_projection::presets(&self.document).unwrap_or_default()
    }

    pub fn save_presets(&mut self, revision: u64, presets: &[Preset]) -> io::Result<bool> {
        if self.snapshot.revision != revision {
            return Err(io::Error::other(
                "preferences changed while the preset editor was open",
            ));
        }
        self.update_presets(presets, None)
    }
    pub fn reset_presets(&mut self, revision: u64, catalog: &Catalog) -> io::Result<bool> {
        if self.snapshot.revision != revision {
            return Err(io::Error::other(
                "preferences changed while the preset editor was open",
            ));
        }
        self.update_presets(&[catalog.starter()], Some(STARTER_VERSION))
    }
    pub fn reset_preferences(&mut self, revision: u64, catalog: &Catalog) -> io::Result<bool> {
        if self.snapshot.revision != revision {
            return Err(io::Error::other("settings changed before reset"));
        }
        let mut candidate = self.document.clone();
        clear_user_settings(&mut candidate, &self.snapshot)?;
        set_presets(&mut candidate, &[catalog.starter()], Some(STARTER_VERSION))?;
        self.accept(candidate)
    }

    pub fn init_presets(&mut self, catalog: &Catalog) -> io::Result<bool> {
        let version = self.document["ui"]["starterPresetVersion"]
            .as_u64()
            .unwrap_or_default();
        if !catalog.needs_starter_migration(version) {
            return Ok(false);
        }
        let mut presets = crate::document_projection::presets(&self.document)?;
        catalog.migrate_presets(version, &mut presets);
        self.update_presets(&presets, Some(STARTER_VERSION))
    }

    fn update_presets(
        &mut self,
        presets: &[Preset],
        starter_version: Option<u8>,
    ) -> io::Result<bool> {
        let mut candidate = self.document.clone();
        set_presets(&mut candidate, presets, starter_version)?;
        self.accept(candidate)
    }
}

fn lock_profile(directory: &Path) -> io::Result<File> {
    let lock_path = directory.join("preferences-authority.lock");
    check_regular_or_missing(&lock_path)?;
    let ownership = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)?;
    ownership.try_lock().map_err(|error| match error {
        TryLockError::WouldBlock => io::Error::new(
            io::ErrorKind::WouldBlock,
            "profile is already owned by a session",
        ),
        TryLockError::Error(error) => error,
    })?;
    Ok(ownership)
}

fn check_regular_or_missing(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn read_document(path: &Path) -> io::Result<Value> {
    let mut buffer = Vec::new();
    File::open(path)?
        .take(SETTINGS_LIMIT as u64 + 1)
        .read_to_end(&mut buffer)?;
    if buffer.len() > SETTINGS_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "settings exceed size limit",
        ));
    }
    serde_json::from_slice(&buffer).map_err(io::Error::other)
}

fn serialized(document: &Value) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(document).map_err(io::Error::other)?;
    if bytes.len() > SETTINGS_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "settings exceed size limit",
        ));
    }
    Ok(bytes)
}

pub fn write_document(path: &Path, content: &[u8]) -> io::Result<()> {
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "settings directory missing"))?;
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(content)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

impl ::application::session::integration_changes::IntegrationSettingsRepository for Store {
    fn load_integration_settings(&self) -> Settings {
        self.integrations()
    }

    fn persist_integration_settings(&mut self, settings: &Settings) -> std::io::Result<()> {
        self.save_integrations(settings)
    }
}

impl ::application::session::preference_changes::PreferenceRepository for Store {
    fn apply_setting(
        &mut self,
        change: domain::preferences::PreferenceChange,
    ) -> std::io::Result<bool> {
        self.apply(change)
    }
    fn save_presets(
        &mut self,
        revision: u64,
        presets: Vec<domain::presets::Preset>,
    ) -> std::io::Result<bool> {
        Store::save_presets(self, revision, &presets)
    }
    fn reset_presets(
        &mut self,
        revision: u64,
        catalog: &domain::presets::Catalog,
    ) -> std::io::Result<bool> {
        Store::reset_presets(self, revision, catalog)
    }
    fn reset_preferences(
        &mut self,
        revision: u64,
        catalog: &domain::presets::Catalog,
    ) -> std::io::Result<bool> {
        Store::reset_preferences(self, revision, catalog)
    }
}

impl Store {
    pub async fn persist_pairing(&mut self, settings: &Settings) -> Result<(), &'static str> {
        let (staged, bytes) = self
            .stage_integrations(settings)
            .map_err(|_| "save-failed")?;
        let path = self.path().to_owned();
        tokio::task::spawn_blocking(move || write_document(&path, &bytes))
            .await
            .map_err(|_| "save-failed")?
            .map_err(|_| "save-failed")?;
        self.commit(staged);
        Ok(())
    }
}

impl ::application::session::pairing::PairingRepository for Store {
    fn home_assistant_enabled(&self) -> bool {
        self.integrations().home_assistant.enabled
    }

    async fn persist_digest(&mut self, digest: String) -> Result<(), &'static str> {
        let mut settings = self.integrations();
        settings.home_assistant.token_digest = digest;
        self.persist_pairing(&settings).await
    }
}

impl Store {
    pub fn schedule_persist(
        &self,
    ) -> std::io::Result<
        impl std::future::Future<Output = (u64, std::io::Result<()>)> + Send + 'static,
    > {
        let (path, bytes) = self.persisted_bytes()?;
        let revision = self.snapshot().revision;
        Ok(async move {
            let saved = tokio::task::spawn_blocking(move || write_document(&path, &bytes))
                .await
                .map_err(std::io::Error::other)
                .and_then(|result| result);
            (revision, saved)
        })
    }
}

impl ::application::session::authority_repository::AuthorityRepository for Store {
    fn snapshot(&self) -> domain::preferences::PreferenceSnapshot {
        Store::snapshot(self)
    }
    fn presets(&self) -> Vec<domain::presets::Preset> {
        Store::presets(self)
    }
    fn integrations(&self) -> Settings {
        Store::integrations(self)
    }
    fn init_presets(&mut self, catalog: &domain::presets::Catalog) -> std::io::Result<bool> {
        Store::init_presets(self, catalog)
    }
    fn schedule_persist(
        &self,
    ) -> std::io::Result<
        impl std::future::Future<Output = (u64, std::io::Result<()>)> + Send + 'static,
    > {
        Store::schedule_persist(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_keeps_the_refresh_cycle_integrations_and_unowned_fields() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::open(directory.path(), None).unwrap();
        let keep =
            json!({"refreshCycleRates":[60,120],"homeAssistant":{"port":9171},"extension":"kept"});
        let mut candidate = json!({"ui":keep});
        candidate["ui"]["language"] = json!("ru");
        assert!(store.accept(candidate).unwrap());
        let revision = store.snapshot.revision;
        let catalog = Catalog::default();
        assert!(store.reset_preferences(revision, &catalog).unwrap());
        let ui = &store.document["ui"];
        assert!(ui.get("language").is_none());
        for (key, value) in keep.as_object().unwrap() {
            assert_eq!(&ui[key], value);
        }
        assert_eq!(store.snapshot.revision, revision + 1);
        assert!(store.reset_preferences(revision, &catalog).is_err());
    }
    #[test]
    fn invalid_revision_never_replaces_the_live_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let mut store = Store::open(directory.path(), None).unwrap();
        store.snapshot.revision = u64::MAX;
        let before = store.document.clone();
        let change = PreferenceChange::CheckUpdates(false);
        assert!(store.apply(change).is_err());
        assert_eq!(store.document, before);
        assert!(!store.snapshot.contains(change));
    }
}
