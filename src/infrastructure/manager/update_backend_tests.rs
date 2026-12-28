use super::{Asset, CheckResult, allowed_redirect, check_at_release, transfer};
use reqwest::Url;
use std::{cell::Cell, io};

#[test]
fn accepts_only_authenticated_transport_to_release_hosts() {
    let allowed = |text| allowed_redirect(&Url::parse(text).unwrap());
    assert!(allowed(
        "https://release-assets.githubusercontent.com/package?key=fixture"
    ));
    assert!(!allowed(
        "http://release-assets.githubusercontent.com/package"
    ));
    assert!(!allowed("https://github.com/package"));
    assert!(!allowed(
        "https://user@objects.githubusercontent.com/package"
    ));
    assert!(!allowed(
        "https://objects.githubusercontent.com:9443/package"
    ));
}

fn fixture() -> Asset {
    Asset {
        name: "fixture.exe".into(),
        url: Url::parse("https://example.com/fixture.exe").unwrap(),
        bytes: 3,
        checksum: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into(),
    }
}

#[test]
fn transfer_reports_completion_and_preserves_package_bytes() -> io::Result<()> {
    let mut out = Vec::new();
    let progress = Cell::new(0);
    transfer(&fixture(), &b"abc"[..], &mut out, &|value| {
        progress.set(value);
    })?;
    assert_eq!(out, b"abc");
    assert_eq!(progress.get(), 100);
    Ok(())
}

#[test]
fn rejects_partial_oversized_and_changed_packages() {
    for bytes in [&b"ab"[..], &b"abcd"[..], &b"abd"[..]] {
        let error = transfer(&fixture(), bytes, &mut io::sink(), &|_| {}).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn failed_lookup_does_not_skip_the_next_daily_check() -> io::Result<()> {
    type Fetch = fn([u32; 3]) -> io::Result<Option<super::Release>>;
    let root = tempfile::tempdir()?;
    let check = |fetch: Fetch| check_at_release(root.path(), [1, 2, 3], true, fetch);
    assert!(check(|_| Err(io::Error::other("offline"))).is_err());
    assert!(matches!(check(|_| Ok(None))?, CheckResult::Completed(None)));
    assert!(matches!(
        check(|_| panic!("duplicate check"))?,
        CheckResult::Skipped
    ));
    Ok(())
}

fn record(tag: &str, prerelease: bool) -> super::ReleaseRecord {
    super::ReleaseRecord {
        tag_name: tag.into(),
        html_url: Url::parse(&format!(
            "https://github.com/KobaProduction/pc-manager/releases/tag/{tag}"
        ))
        .unwrap(),
        draft: false,
        prerelease,
        assets: Vec::new(),
    }
}
#[test]
fn desktop_channels_ignore_other_products_and_wrong_release_types() {
    use super::Channel::{Nightly, Stable};
    let cases = [
        (Stable, "v1.2.23", false, true),
        (Stable, "android-v2.0.0", false, false),
        (Nightly, "desktop-nightly-1.2.23", true, true),
        (Nightly, "desktop-nightly-1.2.23", false, false),
        (Nightly, "android-nightly-2.0.0", true, false),
        (Nightly, "v2.0.0", false, false),
        (Stable, "desktop-nightly-2.0.0", true, false),
    ];
    for (channel, tag, beta, accept) in cases {
        assert_eq!(channel.select(record(tag, beta)).is_some(), accept);
    }
}
