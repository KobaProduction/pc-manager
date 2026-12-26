use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use domain::{BuildIdentity, RuntimeHealth};
use interprocess_communication::{
    installed::{InstalledRuntime, installation_root},
    machine::SERVICE_NAME,
};
use windows::core::BSTR;

use crate::{machine, payload, restart, task};

use std::{os::windows::io::FromRawHandle, ptr};
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
    System::Threading::CreateMutexW,
};

#[path = "payload_swap.rs"]
mod payload_swap;
use payload_swap::Swap;

#[path = "upgrade.rs"]
mod upgrade;
use upgrade::Upgrade;

pub fn install() -> io::Result<()> {
    let (root, stage) = staging()?;
    let _transaction = maintenance_lock("Transaction")?;
    let stage = stage.join("bin");
    let identity = payload::verify(&stage)?;
    let mut previous = Previous::open(&root)?;
    previous.detect_upgrade(&root)?;
    let mut swap = Swap::new(&root)?;
    let result = (|| {
        previous.quiesce()?;
        previous.park(&mut swap, &root)?;
        swap.activate(&stage, &root)?;
        previous.register(root.join("bin"), &identity)
    })();
    finish(result, &mut previous, swap, &root)
}

fn wait_for_session(bin: PathBuf, machine_running: bool) -> io::Result<()> {
    let runtime = InstalledRuntime::at(bin)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(12),
                check_session(&runtime, machine_running),
            )
            .await
            .map_err(io::Error::other)?
        })
}

async fn check_session(runtime: &InstalledRuntime, machine_running: bool) -> io::Result<()> {
    let session = runtime.session()?;
    let preferences = runtime.preferences()?;
    while !session_ready(session.check_health().await?, machine_running)? {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    preferences.read().await?;
    Ok(())
}

fn session_ready(health: RuntimeHealth, machine_running: bool) -> io::Result<bool> {
    match health {
        RuntimeHealth::Ready => Ok(true),
        RuntimeHealth::CoreUnavailable => Ok(!machine_running),
        RuntimeHealth::VersionMismatch => Err(io::Error::other(
            "system service and session have incompatible build identities",
        )),
        RuntimeHealth::SessionUnavailable => Ok(false),
    }
}

pub fn uninstall() -> io::Result<()> {
    let (root, _) = staging()?;
    let _transaction = maintenance_lock("Transaction")?;
    if !root.join("bin").join("pc-manager-core.exe").is_file() {
        return Err(io::Error::other(
            "the Rust installation could not be located",
        ));
    }
    let mut previous = Previous::open(&root)?;
    let mut swap = Swap::new(&root)?;
    let result = (|| {
        previous.quiesce()?;
        swap.park(&root)?;
        previous.runtime.remove()
    })();
    finish(result, &mut previous, swap, &root)
}

pub fn restart_runtime() -> io::Result<()> {
    let bin = installed_bin()?;
    let _lock = maintenance_lock("Maintenance")?;
    let _transaction = maintenance_lock("Transaction")?;
    let runtime = Registrations::open()?;
    runtime.restart(bin)
}

fn installed_bin() -> io::Result<PathBuf> {
    let root = installation_root()?;
    let bin = root.join("bin");
    payload::directory(&bin)?;
    let current = std::env::current_exe()?.canonicalize()?;
    if current.parent() != Some(bin.canonicalize()?.as_path()) {
        return Err(io::Error::other(
            "runtime restart requires the installed maintenance helper",
        ));
    }
    Ok(bin)
}

#[allow(unsafe_code)]
fn maintenance_lock(operation: &str) -> io::Result<std::os::windows::io::OwnedHandle> {
    let name: Vec<_> = format!("Global\\KobaProduction.PCManager.{operation}")
        .encode_utf16()
        .chain([0])
        .collect();
    let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    let busy = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let handle = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle) };
    if busy {
        Err(io::Error::other(
            "Koba PC Manager maintenance is already running",
        ))
    } else {
        Ok(handle)
    }
}

fn finish(
    result: io::Result<()>,
    previous: &mut Previous,
    mut swap: Swap,
    root: &Path,
) -> io::Result<()> {
    if let Err(cause) = result {
        if let Err(rollback) = previous.rollback(&mut swap, root) {
            let recovery = swap.keep();
            return Err(io::Error::other(format!(
                "{cause}; previous payload kept in {} after rollback error: {rollback}",
                recovery.display()
            )));
        }
        return Err(cause);
    }
    swap.retire(root)
}

fn staging() -> io::Result<(PathBuf, PathBuf)> {
    let root = installation_root()?;
    payload::directory(&root)?;
    payload::directory(
        root.parent()
            .ok_or_else(|| io::Error::other("no installation parent"))?,
    )?;
    let executable = std::env::current_exe()?;
    let setup = executable
        .parent()
        .ok_or_else(|| io::Error::other("no staging directory"))?;
    payload::directory(setup)?;
    validate_staging(&root, setup, &executable)?;
    Ok((root, setup.to_owned()))
}

fn validate_staging(root: &Path, setup: &Path, executable: &Path) -> io::Result<()> {
    let valid_name = setup
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(".setup-"))
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(pid, tick)| pid.parse::<u32>().is_ok() && tick.parse::<u64>().is_ok());
    if !valid_name
        || setup.canonicalize()?.parent() != Some(root.canonicalize()?.as_path())
        || executable.file_name() != Some(std::ffi::OsStr::new("pc-manager-maintenance.exe"))
    {
        return Err(io::Error::other(
            "setup is outside the protected installation directory",
        ));
    }
    Ok(())
}

struct Registrations {
    machine: machine::Host,
    task: task::Task,
}

impl Registrations {
    fn restart(&self, bin: PathBuf) -> io::Result<()> {
        self.validate(&bin)?;
        let mut group = restart::Group::register(&[bin.join("pc-manager-session.exe")])?;
        group.close_applications()?;
        let machine = self.machine.restart_existing();
        let session = self.task.start_console_session();
        machine?;
        if session? {
            wait_for_session(bin, true)?;
        }
        Ok(())
    }

    fn open() -> io::Result<Self> {
        Ok(Self {
            machine: machine::Host::connect(SERVICE_NAME)?,
            task: task::Task::connect(task::NAME)?,
        })
    }

    fn validate(&self, bin: &Path) -> io::Result<()> {
        if self.machine.snapshot(bin)?.is_none() || self.task.snapshot()?.is_none() {
            return Err(io::Error::other(
                "the installed background components are incomplete",
            ));
        }
        Ok(())
    }

    fn remove(&self) -> io::Result<()> {
        let task = self.task.remove();
        let machine = self.machine.remove();
        task.and(machine)
    }
}

struct Previous {
    runtime: Registrations,
    machine_before: Option<machine::Previous>,
    task_before: Option<BSTR>,
    group: restart::Group,
    touched: bool,
    upgrade: Option<Upgrade>,
}

impl Previous {
    fn open(root: &Path) -> io::Result<Self> {
        let runtime = Registrations::open()?;
        let machine_before = runtime.machine.snapshot(&root.join("bin"))?;
        let task_before = runtime.task.snapshot()?;
        let group = restart::Group::register(&payload::binaries(root)?)?;
        Ok(Self {
            runtime,
            machine_before,
            task_before,
            group,
            touched: false,
            upgrade: None,
        })
    }

    fn detect_upgrade(&mut self, root: &Path) -> io::Result<()> {
        self.upgrade = Upgrade::detect(root)?;
        if self.upgrade.is_some()
            && (self.machine_before.is_some()
                || self.task_before.is_some()
                || !payload::movable(root)?.is_empty())
        {
            return Err(io::Error::other(
                "both current and previous installations exist",
            ));
        }
        Ok(())
    }

    fn park(&mut self, swap: &mut Swap, root: &Path) -> io::Result<()> {
        match &mut self.upgrade {
            Some(upgrade) => upgrade.park(swap),
            None => swap.park(root),
        }
    }

    fn register(&self, bin: PathBuf, identity: &BuildIdentity) -> io::Result<()> {
        let before = self
            .machine_before
            .as_ref()
            .or_else(|| self.upgrade.as_ref().map(|upgrade| &upgrade.before));
        let machine_running = self.runtime.machine.register(&bin, identity, before)?;
        self.runtime.task.register(&bin)?;
        if self.runtime.task.start_console_session()? {
            wait_for_session(bin, machine_running)?;
        }
        if let Some(upgrade) = &self.upgrade {
            upgrade.retire()?;
        }
        Ok(())
    }

    fn quiesce(&mut self) -> io::Result<()> {
        self.touched = true;
        self.runtime.task.disable()?;
        self.runtime.machine.stop()?;
        self.group.close_applications()
    }

    fn rollback(&mut self, swap: &mut Swap, root: &Path) -> io::Result<()> {
        if !self.touched {
            return Ok(());
        }
        if swap.activated() {
            let runtime = &self.runtime;
            runtime.task.disable()?;
            let mut group = restart::Group::register(&payload::binaries(root)?)?;
            group.close_applications()?;
            runtime.machine.stop()?;
        }
        swap.restore(root)?;
        self.restore_registrations()
    }

    fn restore_registrations(&mut self) -> io::Result<()> {
        let machine = self.runtime.machine.restore(self.machine_before.as_ref());
        let task = self.runtime.task.restore(self.task_before.as_ref());
        let apps = self.group.restore();
        let upgrade = self.upgrade.as_mut().map_or(Ok(()), Upgrade::restore);
        machine.and(task).and(apps).and(upgrade)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_only_accepts_missing_core_when_the_service_was_stopped() {
        assert!(session_ready(RuntimeHealth::Ready, true).unwrap());
        assert!(!session_ready(RuntimeHealth::CoreUnavailable, true).unwrap());
        assert!(session_ready(RuntimeHealth::CoreUnavailable, false).unwrap());
        assert!(session_ready(RuntimeHealth::VersionMismatch, false).is_err());
    }
}
