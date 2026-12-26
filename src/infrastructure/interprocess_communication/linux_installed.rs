use std::{io, path::PathBuf};

use domain::BuildIdentity;

use crate::{
    Session, preferences::PreferenceChannel, read_build_identity, unix_socket::ENDPOINT_PREFIX,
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
    /// Returns executable, build identity or data directory lookup errors.
    pub fn locate() -> io::Result<Self> {
        let bin = std::env::current_exe()?
            .parent()
            .map(PathBuf::from)
            .ok_or_else(|| io::Error::other("missing runtime directory"))?;
        Self::at(bin)
    }

    /// # Errors
    /// Returns build identity or data directory lookup errors.
    pub fn at(bin: PathBuf) -> io::Result<Self> {
        let identity = read_build_identity(&bin.join("build-identity.json"))?;
        let settings_directory = data_directory()?.join("Koba Production").join("PC Manager");
        Ok(Self {
            bin,
            settings_directory,
            identity,
            session_endpoint: format!("{ENDPOINT_PREFIX}session"),
            preferences_endpoint: format!("{ENDPOINT_PREFIX}preferences"),
        })
    }

    /// # Errors
    /// Rejects invalid session endpoints.
    pub fn session(&self) -> io::Result<Session> {
        Session::new(self.session_endpoint.clone(), self.identity.clone())
    }

    /// # Errors
    /// Rejects invalid preference endpoints.
    pub fn preferences(&self) -> io::Result<PreferenceChannel> {
        PreferenceChannel::new(self.preferences_endpoint.clone(), self.identity.clone())
    }
}

/// # Errors
/// Fails when neither an absolute XDG data directory nor a home directory is available.
pub fn data_directory() -> io::Result<PathBuf> {
    if let Some(directory) = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(directory);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::other("user home is unavailable"))?;
    Ok(home.join(".local/share"))
}
