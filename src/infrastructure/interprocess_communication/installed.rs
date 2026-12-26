use std::{io, os::windows::ffi::OsStringExt, path::PathBuf, ptr};

use domain::BuildIdentity;
use sha2::{Digest, Sha256};
use windows_sys::{
    Win32::{
        System::{Com::CoTaskMemFree, RemoteDesktop::ProcessIdToSessionId},
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_ProgramData, FOLDERID_ProgramFilesX64,
            SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

use crate::{
    Session, preferences::PreferenceChannel, read_build_identity, windows_pipe::current_user_sid,
};

pub struct InstalledRuntime {
    pub bin: PathBuf,
    pub settings_directory: PathBuf,
    pub session_endpoint: String,
    pub preferences_endpoint: String,
    pub identity: BuildIdentity,
}

impl InstalledRuntime {
    /// # Errors
    /// Fails if the executable directory or its installed runtime cannot be resolved.
    pub fn locate() -> io::Result<Self> {
        let bin = std::env::current_exe()?
            .parent()
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("missing runtime directory"))?;
        Self::at(bin)
    }

    /// # Errors
    /// Returns build metadata, known folder or Windows session identity errors.
    pub fn at(bin: PathBuf) -> io::Result<Self> {
        let identity = read_build_identity(&bin.join("build-identity.json"))?;
        let settings_directory = data_root(&FOLDERID_LocalAppData)?;
        let user = current_user_sid()?;
        let session = current_session()?;
        let session_key = format!("{:x}", Sha256::digest(format!("{user}:{session}")));
        let user_key = format!("{:x}", Sha256::digest(user));
        Ok(Self {
            bin,
            settings_directory,
            session_endpoint: format!("KobaProduction.PcManager.Session.{}", &session_key[..24]),
            preferences_endpoint: format!(
                "KobaProduction.PcManager.Preferences.{}",
                &user_key[..24]
            ),
            identity,
        })
    }

    /// # Errors
    /// Rejects invalid session endpoint names.
    pub fn session(&self) -> io::Result<Session> {
        Session::new(self.session_endpoint.clone(), self.identity.clone())
    }

    /// # Errors
    /// Rejects invalid preference endpoint names.
    pub fn preferences(&self) -> io::Result<PreferenceChannel> {
        PreferenceChannel::new(self.preferences_endpoint.clone(), self.identity.clone())
    }
}

/// # Errors
/// Fails when Windows cannot locate the shared program data directory.
pub fn machine_policy_directory() -> io::Result<PathBuf> {
    Ok(data_root(&FOLDERID_ProgramData)?.join("service"))
}

fn data_root(folder: &GUID) -> io::Result<PathBuf> {
    let vendor = known_folder(folder)?.join("Koba Production");
    select_data_root(&vendor)
}

/// Data roots visible to this installation, in separate Windows security contexts.
/// # Errors
/// Returns an error when Windows cannot locate either known folder.
pub fn installation_data_roots() -> io::Result<[PathBuf; 2]> {
    Ok([
        data_root(&FOLDERID_LocalAppData)?,
        data_root(&FOLDERID_ProgramData)?,
    ])
}

// Other accounts may still have profiles from before the machine-wide upgrade.
fn select_data_root(vendor: &std::path::Path) -> io::Result<PathBuf> {
    let current = vendor.join("PC Manager");
    let previous = vendor.join("Redmibook Manager");
    if !current.try_exists()? && previous.try_exists()? {
        return Ok(previous);
    }
    Ok(current)
}

/// # Errors
/// Fails when Windows cannot locate the 64-bit program files directory.
pub fn installation_root() -> io::Result<PathBuf> {
    Ok(program_files_vendor()?.join("PC Manager"))
}

fn program_files_vendor() -> io::Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramFilesX64)?.join("Koba Production"))
}

pub(crate) fn current_session() -> io::Result<u32> {
    user_session(std::process::id())
}

#[allow(unsafe_code)]
pub(crate) fn user_session(pid: u32) -> io::Result<u32> {
    let mut session = 0;
    // The output slot receives the Windows desktop session identity.
    if unsafe { ProcessIdToSessionId(pid, &raw mut session) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if session == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a user session",
        ));
    }
    Ok(session)
}

#[allow(unsafe_code)]
fn known_folder(folder: &GUID) -> io::Result<PathBuf> {
    let mut value = ptr::null_mut();
    // The Shell allocates a terminated string using the COM task allocator.
    let result = unsafe { SHGetKnownFolderPath(folder, 0, ptr::null_mut(), &raw mut value) };
    let allocation = ShellPath(value);
    if result < 0 || value.is_null() {
        return Err(io::Error::other(format!(
            "Windows known folder lookup failed ({result:#x})"
        )));
    }
    allocation.copy_path()
}

struct ShellPath(*mut u16);

impl ShellPath {
    #[allow(unsafe_code)]
    fn copy_path(&self) -> io::Result<PathBuf> {
        // The Shell contract guarantees termination while this allocation is live.
        let count = unsafe { windows_sys::Win32::Globalization::lstrlenW(self.0) };
        let length = usize::try_from(count)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| {
                io::Error::other("Windows known folder lookup returned an empty path")
            })?;
        let words = unsafe { std::slice::from_raw_parts(self.0, length) };
        Ok(PathBuf::from(std::ffi::OsString::from_wide(words)))
    }
}

impl Drop for ShellPath {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // CoTaskMemFree accepts a null pointer on failed lookups.
        unsafe { CoTaskMemFree(self.0.cast()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_profile_is_reused_and_fresh_profiles_use_current_name() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let current = dir.path().join("PC Manager");
        let previous = dir.path().join("Redmibook Manager");
        assert_eq!(select_data_root(dir.path())?, current);
        std::fs::create_dir(&previous)?;
        assert_eq!(select_data_root(dir.path())?, previous);
        std::fs::create_dir(&current)?;
        assert_eq!(select_data_root(dir.path())?, current);
        Ok(())
    }
}
