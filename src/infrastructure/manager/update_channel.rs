use super::{ReleaseRecord, trusted_release, version};
use interprocess_communication::installed::InstalledRuntime;
use serde::Deserialize;
use std::{
    fs::File,
    io::{self, Read},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Channel {
    #[default]
    Stable,
    Nightly,
}

impl Channel {
    pub(super) fn select(self, release: ReleaseRecord) -> Option<([u32; 3], ReleaseRecord)> {
        if release.draft
            || release.prerelease != (self == Self::Nightly)
            || !trusted_release(&release.html_url)
        {
            return None;
        }
        let prefix = match self {
            Self::Stable => "v",
            Self::Nightly => "desktop-nightly-",
        };
        let label = release.tag_name.strip_prefix(prefix)?;
        let number = version(label)?;
        if label != format!("{}.{}.{}", number[0], number[1], number[2]) {
            return None;
        }
        Some((number, release))
    }
}

pub(super) fn installed_channel() -> io::Result<Channel> {
    #[derive(Deserialize)]
    struct Metadata {
        #[serde(default)]
        channel: Channel,
    }
    let path = InstalledRuntime::locate()?.bin.join("build-identity.json");
    let file = File::open(path)?;
    let data: Metadata = serde_json::from_reader(file.take(4097)).map_err(io::Error::other)?;
    Ok(data.channel)
}
