pub const FIRST_CHECK_AFTER: std::time::Duration = std::time::Duration::from_secs(5);
pub const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_hours(1);

#[must_use]
pub fn version(text: &str) -> Option<[u32; 3]> {
    let plain = text.strip_prefix('v').unwrap_or(text);
    let parts: Vec<_> = plain
        .split('.')
        .map(|value| {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                None
            } else {
                value.parse().ok()
            }
        })
        .collect::<Option<_>>()?;
    parts.try_into().ok()
}

#[must_use]
pub fn newer(candidate: [u32; 3], installed: [u32; 3]) -> bool {
    candidate > installed
}

/// Application port for obtaining the latest compatible release.
pub trait ReleaseSource {
    type Release;
    type Error;

    /// # Errors
    /// Returns the source error if the available release cannot be determined.
    fn latest(&self, installed: [u32; 3]) -> Result<Option<Self::Release>, Self::Error>;
}

pub struct CheckUpdates;

impl CheckUpdates {
    /// # Errors
    /// Propagates release lookup failures from the source.
    pub fn execute<S: ReleaseSource>(
        source: &S,
        installed: [u32; 3],
    ) -> Result<Option<S::Release>, S::Error> {
        source.latest(installed)
    }
}

/// Application port for transferring and installing an approved release.
pub trait UpdateDelivery {
    type Asset;
    type Downloaded;
    type Error;

    /// # Errors
    /// Returns the delivery error if the transfer or validation fails.
    fn download(
        &self,
        asset: Self::Asset,
        version: String,
        on_progress: &dyn Fn(u8),
    ) -> Result<Self::Downloaded, Self::Error>;

    /// # Errors
    /// Returns the delivery error if installation cannot start.
    fn install(&self, downloaded: &Self::Downloaded) -> Result<(), Self::Error>;
}

pub struct DownloadUpdate;

impl DownloadUpdate {
    /// # Errors
    /// Propagates download and validation failures.
    pub fn execute<D: UpdateDelivery>(
        delivery: &D,
        asset: D::Asset,
        version: String,
        on_progress: &dyn Fn(u8),
    ) -> Result<D::Downloaded, D::Error> {
        delivery.download(asset, version, on_progress)
    }
}

pub struct InstallUpdate;

impl InstallUpdate {
    /// # Errors
    /// Propagates installer launch failures.
    pub fn execute<D: UpdateDelivery>(
        delivery: &D,
        downloaded: &D::Downloaded,
    ) -> Result<(), D::Error> {
        delivery.install(downloaded)
    }
}
