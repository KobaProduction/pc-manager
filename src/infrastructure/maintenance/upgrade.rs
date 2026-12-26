//! One-time handover of the earlier Windows runtime. Only a verified, complete
//! installation can be retired. Both layouts share a single rollback directory.
use super::payload_swap::Swap;
#[path = "data_moves.rs"]
mod data_moves;
use crate::{firewall::MovedRules, machine, payload, restart, task};
use data_moves::DataMoves;
use std::{
    io,
    path::{Path, PathBuf},
};
use windows::core::BSTR;

const CORE: &str = "koba-core.exe";
const SESSION: &str = "koba-session.exe";
const FILES: &[&str] = &[
    "Koba PC Manager Maintenance.exe",
    "app-icon.ico",
    "build-identity.json",
    CORE,
    "koba-manager.exe",
    SESSION,
    "koba-tray.exe",
];

pub(super) struct Upgrade {
    root: PathBuf,
    machine: machine::Host,
    pub(super) before: machine::Previous,
    task: task::Task,
    definition: BSTR,
    group: restart::Group,
    rules: MovedRules,
    started: bool,
    data: DataMoves,
}

impl Upgrade {
    pub(super) fn detect(destination: &Path) -> io::Result<Option<Self>> {
        let parent = destination
            .parent()
            .ok_or_else(|| io::Error::other("no installation parent"))?;
        let root = parent.join("Koba PC Manager");
        let machine = machine::Host::connect("KobaPCManager")?;
        let task = task::Task::connect("KobaProduction.KobaPCManager.Session")?;
        let before = machine.snapshot_binary(root.join("bin").join(CORE))?;
        let definition = task.snapshot()?;
        match (before, definition) {
            (None, None) => Ok(None),
            (Some(before), Some(definition)) => {
                Self::prepare(destination, root, (machine, before), (task, definition)).map(Some)
            }
            _ => Err(io::Error::other("incomplete previous Windows installation")),
        }
    }

    fn prepare(
        destination: &Path,
        root: PathBuf,
        (machine, before): (machine::Host, machine::Previous),
        (task, definition): (task::Task, BSTR),
    ) -> io::Result<Self> {
        payload::directory(&root)?;
        payload::verify_inventory(&root.join("bin"), FILES)?;
        let session = root.join("bin").join(SESSION);
        verify_task(&definition.to_string(), &session)?;
        let group = restart::Group::register(&payload::binaries(&root)?)?;
        let rules = MovedRules::prepare(&session, destination)?;
        Ok(Self {
            root,
            machine,
            before,
            task,
            definition,
            group,
            rules,
            started: false,
            data: DataMoves::default(),
        })
    }

    pub(super) fn park(&mut self, swap: &mut Swap) -> io::Result<()> {
        let paths = owned_paths(&self.root)?;
        self.started = true;
        self.task.disable()?;
        self.machine.stop()?;
        self.group.close_applications()?;
        swap.park_paths(paths)?;
        self.data.migrate()?;
        self.rules.apply()
    }

    pub(super) fn retire(&self) -> io::Result<()> {
        self.task.remove()?;
        self.machine.remove()?;
        // Never recursively remove a vendor or application directory.
        let _ = std::fs::remove_dir(&self.root);
        Ok(())
    }

    pub(super) fn restore(&mut self) -> io::Result<()> {
        if !self.started {
            return Ok(());
        }
        let rules = self.rules.restore();
        self.data.restore()?;
        let machine = self.machine.resume(&self.before);
        let task = self.task.restore(Some(&self.definition));
        let apps = self.group.restore();
        rules.and(machine).and(task).and(apps)
    }
}

fn verify_task(definition: &str, session: &Path) -> io::Result<()> {
    let command = format!("<Command>{}</Command>", session.display());
    if definition.matches("<Command>").count() != 1 || !definition.contains(&command) {
        return Err(io::Error::other("unexpected previous session registration"));
    }
    Ok(())
}

fn owned_paths(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = vec![root.join("bin")];
    for name in ["LICENSE", "third-party-notices.txt", "Uninstall.exe"] {
        let file = root.join(name);
        payload::regular(&file)?;
        files.push(file);
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn previous_sign_in_command_must_belong_to_installed_session() {
        let path =
            Path::new(r"C:\Program Files\Koba Production\Koba PC Manager\bin\koba-session.exe");
        let xml = format!("<Command>{}</Command>", path.display());
        assert!(verify_task(&xml, path).is_ok());
        assert!(verify_task(&xml.replace("koba-session", "another"), path).is_err());
        assert!(verify_task(&xml.repeat(2), path).is_err());
    }

    fn old_runtime(root: &Path) -> io::Result<()> {
        std::fs::create_dir_all(root.join("bin"))?;
        std::fs::write(root.join("bin").join(CORE), b"original")?;
        for name in [
            "LICENSE",
            "third-party-notices.txt",
            "Uninstall.exe",
            "notes",
        ] {
            std::fs::write(root.join(name), name)?;
        }
        Ok(())
    }

    #[test]
    fn failed_handover_restores_the_original_directory_and_leaves_notes_in_place() -> io::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("previous");
        let new = dir.path().join("current");
        let staging = new.join("stage");
        old_runtime(&old)?;
        std::fs::create_dir_all(&staging)?;
        let mut swap = Swap::new(&new)?;
        swap.park_paths(owned_paths(&old)?)?;
        assert!(old.join("notes").is_file());
        assert!(!old.join("bin").exists());
        swap.activate(&staging, &new)?;
        swap.restore(&new)?;
        assert_eq!(std::fs::read(old.join("bin").join(CORE))?, b"original");
        assert!(old.join("Uninstall.exe").is_file());
        assert!(!new.join("bin").exists());
        Ok(())
    }
}
