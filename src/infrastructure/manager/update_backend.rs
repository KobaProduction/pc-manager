use reqwest::{blocking::Client, redirect};
use serde::Deserialize;
use sha2::{Digest, Sha256};
const ONE_DAY: Duration = Duration::from_hours(24);
const RELEASES: &str = "https://api.github.com/repositories/1407669664/releases";
const FEED_LIMIT: u64 = 4_194_304;
const PACKAGE_LIMIT: u64 = 256 * 1024 * 1024;
use interprocess_communication::installed::InstalledRuntime;
use reqwest::Url;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

#[derive(Clone)]
pub(super) struct Release {
    pub(super) version: String,
    pub(super) asset: Option<Asset>,
}

#[derive(Clone)]
pub(super) struct Asset {
    pub(super) name: String,
    pub(super) url: Url,
    pub(super) bytes: u64,
    pub(super) checksum: String,
}

#[derive(Clone)]
pub(super) struct DownloadedInstaller {
    pub(super) file: PathBuf,
    pub(super) asset: Asset,
    pub(super) version: String,
}

#[derive(Deserialize)]
pub(super) struct ReleaseRecord {
    pub(super) tag_name: String,
    pub(super) html_url: Url,
    pub(super) draft: bool,
    pub(super) prerelease: bool,
    pub(super) assets: Vec<AssetRecord>,
}

#[derive(Deserialize)]
pub(super) struct AssetRecord {
    pub(super) name: String,
    pub(super) browser_download_url: Url,
    pub(super) digest: Option<String>,
    pub(super) size: u64,
}

pub(super) struct GithubReleases;

impl application::updates::ReleaseSource for GithubReleases {
    type Release = Release;
    type Error = io::Error;

    fn latest(&self, installed: [u32; 3]) -> Result<Option<Self::Release>, Self::Error> {
        find_update(installed)
    }
}

impl application::updates::UpdateDelivery for GithubReleases {
    type Asset = Asset;
    type Downloaded = DownloadedInstaller;
    type Error = io::Error;

    fn download(
        &self,
        asset: Asset,
        version: String,
        on_progress: &dyn Fn(u8),
    ) -> io::Result<DownloadedInstaller> {
        download_to(&cache()?, asset, version, on_progress)
    }

    fn install(&self, downloaded: &DownloadedInstaller) -> io::Result<()> {
        install(downloaded)
    }
}

pub(super) fn find_update(installed: [u32; 3]) -> io::Result<Option<Release>> {
    let channel = installed_channel()?;
    let latest = release_feed(channel)?
        .into_iter()
        .filter_map(|record| channel.select(record))
        .max_by_key(|(version, _)| *version);
    let Some((latest, release)) = latest else {
        return Err(io::Error::other(
            "GitHub has no compatible release information",
        ));
    };
    if !application::updates::newer(latest, installed) {
        return Ok(None);
    }
    let label = format!("{}.{}.{}", latest[0], latest[1], latest[2]);
    Ok(Some(Release {
        asset: select_asset(&release, &label),
        version: label,
    }))
}

#[path = "update_channel.rs"]
mod channel;
use channel::{Channel, installed_channel};

fn release_feed(channel: Channel) -> io::Result<Vec<ReleaseRecord>> {
    let path = match channel {
        Channel::Stable => "/latest",
        Channel::Nightly => "?per_page=100",
    };
    let bytes = fetch_feed(path)?;
    match channel {
        Channel::Stable => serde_json::from_slice(&bytes).map(|release| vec![release]),
        Channel::Nightly => serde_json::from_slice(&bytes),
    }
    .map_err(io::Error::other)
}

fn fetch_feed(path: &str) -> io::Result<Vec<u8>> {
    let response = client(Duration::from_secs(10))?
        .get(format!("{RELEASES}{path}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(io::Error::other)?;
    let mut bytes = Vec::new();
    response.take(FEED_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > FEED_LIMIT {
        return Err(io::Error::other("GitHub release feed exceeds size limit"));
    }
    Ok(bytes)
}

pub(super) fn select_asset(release: &ReleaseRecord, label: &str) -> Option<Asset> {
    let platform = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => return None,
    };
    let nightly = format!("nightly-{label}");
    let file_label = if release.prerelease {
        nightly.as_str()
    } else {
        label
    };
    package_names(file_label, platform)
        .into_iter()
        .find_map(|name| matching_package(release, name))
}

fn matching_package(release: &ReleaseRecord, name: String) -> Option<Asset> {
    let asset = release.assets.iter().find(|asset| asset.name == name)?;
    let url = &asset.browser_download_url;
    let expected = format!("/releases/download/{}/{name}", release.tag_name);
    if !trusted_release(url)
        || !url.path().ends_with(&expected)
        || !(1..=PACKAGE_LIMIT).contains(&asset.size)
    {
        return None;
    }
    let checksum = checksum(asset.digest.as_deref()?)?;
    Some(Asset {
        name,
        url: url.clone(),
        bytes: asset.size,
        checksum,
    })
}
fn checksum(digest: &str) -> Option<String> {
    let value = digest.strip_prefix("sha256:")?;
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(value.to_ascii_lowercase())
}

#[cfg(windows)]
pub(super) fn package_names(label: &str, platform: &str) -> Vec<String> {
    let native = if platform == "arm64" {
        "aarch64"
    } else {
        platform
    };
    vec![format!("PCManager-{label}-{native}.exe")]
}

#[cfg(target_os = "linux")]
fn package_format() -> Option<&'static str> {
    let installed = InstalledRuntime::locate().ok()?;
    let stored = fs::read_to_string(installed.bin.join("package-format")).ok()?;
    match stored.trim() {
        "deb" => Some("deb"),
        "rpm" => Some("rpm"),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn package_names(label: &str, platform: &str) -> Vec<String> {
    let Some(extension) = package_format() else {
        return Vec::new();
    };
    let native = if platform == "arm64" {
        "aarch64"
    } else {
        platform
    };
    vec![
        format!("PCManager-{label}-{native}.{extension}"),
        format!("PCManager-{label}-Linux-{platform}.{extension}"),
    ]
}
pub(super) use application::updates::version;

pub(super) fn trusted_release(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("github.com")
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url
            .path()
            .starts_with("/KobaProduction/pc-manager/releases/")
}

fn allowed_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some(
                "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
                    | "github-releases.githubusercontent.com"
            )
        )
}
pub(super) fn client(deadline: Duration) -> io::Result<Client> {
    Client::builder()
        .user_agent("PCManager")
        .timeout(deadline)
        .connect_timeout(Duration::from_secs(10))
        .redirect(redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 4 || !allowed_redirect(attempt.url()) {
                return attempt.stop();
            }
            attempt.follow()
        }))
        .build()
        .map_err(io::Error::other)
}

pub(super) fn cache() -> io::Result<PathBuf> {
    Ok(InstalledRuntime::locate()?
        .settings_directory
        .join("cache")
        .join("updates"))
}

pub(super) fn download_to(
    root: &Path,
    asset: Asset,
    version: String,
    notify: &dyn Fn(u8),
) -> io::Result<DownloadedInstaller> {
    let root = root.join(&asset.checksum);
    fs::create_dir_all(&root)?;
    let file = root.join(&asset.name);
    let mut staged = tempfile::NamedTempFile::new_in(&root)?;
    let response = package_response(&asset.url)?;
    transfer(&asset, response, &mut staged, notify)?;
    staged.as_file().sync_all()?;
    staged.persist(&file).map_err(|error| error.error)?;
    Ok(DownloadedInstaller {
        file,
        asset,
        version,
    })
}

fn package_response(url: &Url) -> io::Result<reqwest::blocking::Response> {
    let response = client(Duration::from_mins(5))?
        .get(url.clone())
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(io::Error::other)?;
    if !response.status().is_success() {
        return Err(io::Error::other("package download rejected"));
    }
    Ok(response)
}
fn transfer(
    asset: &Asset,
    mut response: impl Read,
    staged: &mut impl Write,
    notify: &dyn Fn(u8),
) -> io::Result<()> {
    let mut last = 0;
    checked_copy(asset, &mut response, |chunk, received| {
        staged.write_all(chunk)?;
        let percent = u8::try_from(received * 100 / asset.bytes).map_err(io::Error::other)?;
        if percent != last {
            notify(percent);
            last = percent;
        }
        Ok(())
    })
}
pub(super) fn checked_copy(
    asset: &Asset,
    input: &mut impl Read,
    mut consume: impl FnMut(&[u8], u64) -> io::Result<()>,
) -> io::Result<()> {
    let mut hash = Sha256::new();
    let mut count = 0;
    let mut buffer = vec![0; 65_536];
    loop {
        let length = input.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        count += length as u64;
        if count > asset.bytes {
            return Err(oversized_package());
        }
        hash.update(&buffer[..length]);
        consume(&buffer[..length], count)?;
    }
    validate_download(asset, count, hash)
}

fn oversized_package() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "package is larger than published",
    )
}
fn validate_download(asset: &Asset, count: u64, hash: Sha256) -> io::Result<()> {
    if count != asset.bytes || format!("{:x}", hash.finalize()) != asset.checksum {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "package size or digest does not match the release",
        ));
    }
    Ok(())
}

pub(super) fn install(download: &DownloadedInstaller) -> io::Result<()> {
    #[cfg(windows)]
    let mut verified = crate::installer_windows::open_verified(&download.file)?;
    #[cfg(target_os = "linux")]
    let mut verified = File::open(&download.file)?;
    checked_copy(&download.asset, &mut verified, |_, _| Ok(()))?;
    launch_installer(download, verified)
}

#[cfg(windows)]
pub(super) fn launch_installer(download: &DownloadedInstaller, verified: File) -> io::Result<()> {
    crate::installer_windows::launch_installer(&download.file, verified)
}

#[cfg(target_os = "linux")]
pub(super) fn launch_installer(download: &DownloadedInstaller, _verified: File) -> io::Result<()> {
    let status = std::process::Command::new("/usr/bin/pkexec")
        .arg("--disable-internal-agent")
        .arg("/usr/lib/pc-manager/pc-manager-maintenance")
        .arg("--install-verified")
        .arg(&download.file)
        .arg(&download.asset.checksum)
        .arg(download.asset.bytes.to_string())
        .status()
        .map_err(io::Error::other)?;
    installation_result(status.code())
}
#[cfg(target_os = "linux")]
fn installation_result(code: Option<i32>) -> io::Result<()> {
    match code {
        Some(0) => Ok(()),
        Some(3) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the downloaded package changed",
        )),
        _ => Err(io::Error::other(
            "the Linux package installation did not complete",
        )),
    }
}

pub(super) enum CheckResult {
    Skipped,
    Completed(Option<Release>),
}

pub(super) fn check_at_release(
    root: &Path,
    installed: [u32; 3],
    daily: bool,
    fetch: impl FnOnce([u32; 3]) -> io::Result<Option<Release>>,
) -> io::Result<CheckResult> {
    let lease = check_lease(root)?;
    let history = root.join("last-checked");
    if daily && (lease.is_none() || recently_checked(&history)) {
        return Ok(CheckResult::Skipped);
    }
    let release = fetch(installed)?;
    if lease.is_some() {
        fs::write(history, b"checked\n")?;
    }
    Ok(CheckResult::Completed(release))
}

fn check_lease(root: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(root)?;
    let lease = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("check.lock"))?;
    match lease.try_lock() {
        Ok(()) => Ok(Some(lease)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

fn recently_checked(history: &Path) -> bool {
    fs::metadata(history)
        .and_then(|info| info.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < ONE_DAY)
}

pub(super) fn installed_version() -> io::Result<Option<[u32; 3]>> {
    let runtime = InstalledRuntime::locate()?;
    Ok(version(&runtime.identity.version))
}

pub(super) fn notice_preferences()
-> Result<Option<domain::preferences::PreferenceSnapshot>, Box<dyn std::error::Error>> {
    let runtime = InstalledRuntime::locate()?;
    let snapshot = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(runtime.preferences()?.read())?
        .snapshot;
    Ok(snapshot.filter(|preferences| preferences.check_updates))
}

pub(super) fn open_updates() -> bool {
    std::env::current_exe().ok().is_some_and(|path| {
        std::process::Command::new(path)
            .arg("--updates")
            .spawn()
            .is_ok()
    })
}

#[cfg(test)]
#[path = "update_backend_tests.rs"]
mod tests;
