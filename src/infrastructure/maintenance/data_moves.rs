//! Rename whole sibling directories on their original volume. No secret is read
//! by setup, and the transfer never passes through the binary staging area.
use crate::payload;
use interprocess_communication::installed::installation_data_roots;
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct DataMoves {
    moved: Vec<(PathBuf, PathBuf)>,
}

impl DataMoves {
    pub(super) fn migrate(&mut self) -> io::Result<()> {
        for source in installation_data_roots()? {
            self.move_root(&source)?;
        }
        Ok(())
    }

    fn move_root(&mut self, source: &Path) -> io::Result<()> {
        let target = source.with_file_name("PC Manager");
        if source == target {
            return Ok(());
        }
        rename_directory(source, &target)?;
        self.moved.push((source.to_owned(), target));
        Ok(())
    }

    pub(super) fn restore(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        for (old, new) in self.moved.iter().rev() {
            result = result.and(rename_directory(new, old));
        }
        result
    }
}

fn rename_directory(source: &Path, destination: &Path) -> io::Result<()> {
    let parent = source
        .parent()
        .ok_or_else(|| io::Error::other("missing profile parent"))?;
    payload::directory(parent)?;
    payload::directory(source)?;
    if destination.try_exists()? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "refusing to overwrite an existing profile",
        ));
    }
    fs::rename(source, destination)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn move_and_rollback_preserve_the_entire_profile() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("previous");
        let target = dir.path().join("PC Manager");
        fs::create_dir(&source)?;
        fs::write(source.join("settings.json"), b"profile")?;
        fs::write(source.join("identity"), b"identity")?;
        let mut migration = DataMoves::default();
        migration.move_root(&source)?;
        assert!(!source.exists());
        assert_eq!(fs::read(target.join("identity"))?, b"identity");
        migration.restore()?;
        assert!(!target.exists());
        assert_eq!(fs::read(source.join("settings.json"))?, b"profile");
        Ok(())
    }

    #[test]
    fn conflicting_profile_is_never_replaced() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("previous");
        let target = dir.path().join("PC Manager");
        fs::create_dir(&source)?;
        fs::create_dir(&target)?;
        let mut migration = DataMoves::default();
        assert_eq!(
            migration.move_root(&source).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(source.exists() && target.exists());
        Ok(())
    }
}
