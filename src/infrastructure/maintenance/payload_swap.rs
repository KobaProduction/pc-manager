use crate::payload;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;
pub(super) struct Swap {
    backup: TempDir,
    moved: Vec<PathBuf>,
    activated: bool,
}

impl Swap {
    pub(super) fn new(root: &Path) -> io::Result<Self> {
        let root_path = root.canonicalize()?;
        let backup = tempfile::Builder::new()
            .prefix(".previous-")
            .tempdir_in(root)?;
        if backup.path().canonicalize()?.parent() != Some(root_path.as_path()) {
            let _ = backup.keep();
            return Err(io::Error::other(
                "previous payload directory escaped the installation root",
            ));
        }
        Ok(Self {
            backup,
            moved: Vec::new(),
            activated: false,
        })
    }

    pub(super) fn park(&mut self, root: &Path) -> io::Result<()> {
        self.park_paths(payload::movable(root)?)
    }

    pub(super) fn park_paths(&mut self, paths: Vec<PathBuf>) -> io::Result<()> {
        for path in paths {
            let name = path
                .file_name()
                .ok_or_else(|| io::Error::other("missing payload name"))?;
            fs::rename(&path, self.backup.path().join(name))?;
            self.moved.push(path);
        }
        Ok(())
    }

    pub(super) fn activate(&mut self, stage: &Path, root: &Path) -> io::Result<()> {
        fs::rename(stage, root.join("bin"))?;
        self.activated = true;
        Ok(())
    }

    pub(super) fn restore(&mut self, root: &Path) -> io::Result<()> {
        if self.activated {
            fs::rename(root.join("bin"), self.backup.path().join("failed-bin"))?;
        }
        for path in self.moved.drain(..).rev() {
            let name = path
                .file_name()
                .ok_or_else(|| io::Error::other("missing payload name"))?;
            fs::rename(self.backup.path().join(name), path)?;
        }
        Ok(())
    }

    pub(super) fn activated(&self) -> bool {
        self.activated
    }

    pub(super) fn keep(self) -> PathBuf {
        self.backup.keep()
    }

    pub(super) fn retire(self, root: &Path) -> io::Result<()> {
        if let Err(error) = self.validate_backup(root) {
            let _ = self.backup.keep();
            return Err(error);
        }
        self.backup.close()
    }

    fn validate_backup(&self, root: &Path) -> io::Result<()> {
        let backup = self.backup.path();
        payload::directory(backup)?;
        if backup.canonicalize()?.parent() != Some(&root.canonicalize()?) {
            return Err(io::Error::other(
                "could not validate the retired payload location",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(root: &Path, name: &str, version: &str) -> io::Result<PathBuf> {
        let directory = root.join(name);
        fs::create_dir(&directory)?;
        fs::write(directory.join("version"), version)?;
        Ok(directory)
    }

    #[test]
    fn rollback_after_activation_restores_old_payload_only() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        version(root, "bin", "previous")?;
        fs::write(root.join("settings.json"), "owner")?;
        let stage = version(root, "stage", "new")?;
        let mut swap = Swap::new(root)?;
        swap.park(root)?;
        swap.activate(&stage, root)?;
        assert_eq!(fs::read(root.join("bin/version"))?, b"new");
        swap.restore(root)?;
        assert_eq!(fs::read(root.join("bin/version"))?, b"previous");
        assert_eq!(fs::read(root.join("settings.json"))?, b"owner");
        Ok(())
    }

    #[test]
    fn partial_move_can_be_undone() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let manifest = root.join("payload.manifest");
        fs::write(&manifest, "old")?;
        let mut swap = Swap::new(root)?;
        let paths = vec![manifest.clone(), root.join("missing")];
        assert!(swap.park_paths(paths).is_err());
        assert!(!manifest.try_exists()?);
        swap.restore(root)?;
        assert_eq!(fs::read(manifest)?, b"old");
        Ok(())
    }
}
