# Independent Stable and Nightly releases

The source repository contains the desktop, Android and Home Assistant products.
`.github/workflows/ci.yml` runs `tools/release_plan.py` before selecting jobs.

| Product | Nightly on push to main | Stable tag on a reviewed main commit |
| --- | --- | --- |
| Desktop | `desktop-nightly-X.Y.Z`, Windows installer and Linux DEB/RPM | `vX.Y.Z` |
| Android | `android-nightly-X.Y.Z`, signed universal APK | `android-vX.Y.Z` |
| Home Assistant | `X.Y.Zb0` with `pc_manager.zip` | `ha-vX.Y.Z` promotes HACS release `X.Y.Z` |

Nightly releases are GitHub prereleases. Only stable desktop releases update the
main repository's Latest pointer. Android and desktop builds use their own tags
and checksums. The desktop updater filters by product and installed channel.
Stable is the default for desktop installations made before the split.

A push to `main` compares the complete pushed range. Only changed products run
their release jobs. PRs run all checks without publishing. `codex/*` branches
run affected checks without publishing. Dispatch on main retries one named
Nightly. Publishing requires the owner's authorization to push. A release
branch is no longer used. Existing remote branches and tags remain untouched.

## Version ownership

`tools/component_versions.py` is shared by planning and packaging. Each product
starts at the last common Git version before the split. First-parent commits
that touch its inputs advance its patch number once. A merge counts once.
A matching Stable tag promotes the existing number. An explicitly approved
higher major/minor series starts at patch zero. There are no editable counters.

- Android owns `src/processes/android`, `packaging/android` and its build script.
- Home Assistant owns `custom_components/pc_manager`, `hacs.json` and its packager.
- Desktop owns other executable sources, desktop assets and platform packaging.
- The phone protocol and shared Rust packaging affect desktop and Android.
  Dependency graph changes are counted for consumers. Documentation, workflow
  edits and standalone examples do not increase product versions.

Use `python tools/release_plan.py --before <previous-main-sha>` to inspect a
committed range. Use `python tools/git-version.py --source . --component android
--channel nightly` to see the local identity. Full history and tags are required.
Local edits only change the build fingerprint. Release jobs reject dirty artifacts.

Payload identity is the commit SHA, plus a content hash for uncommitted tracked or
untracked files. Staging does not change identity; changing bytes does. Ignored build
outputs do not participate. Components compare both numeric version and this exact
payload identity. UI shows the Git release label; About/runtime diagnostics expose
the payload identity. Local package filenames use `-dirty-<12 hex characters>`:
one shortened SHA-256 of the complete payload identity, covering both the commit
and uncommitted content. For example,
`PCManager-1.2.0-x86_64-dirty-0123456789ab.exe`.
The extension identifies the package format.
Clean release filenames keep the version and architecture without the dirty suffix.
The full identity remains in the manifest and is used for compatibility checks.

`build-identity.json` is generated with the binaries and installed beside them.
Each package has a matching `.identity.json` sidecar. Installer helpers read this
metadata and verify the installed core/session identity, rather than guessing a
version from the source checkout or filename. CI fetches complete history/tags,
checks all package manifests against its source SHA and publishes their computed
release tag. Dirty payloads cannot be published. A rerun must not overwrite assets
or move an existing tag. No commit/publication is authorized merely by a local build.

## Required evidence

1. Full local verify, release build and bounded GUI checks.
2. Package payload and digest verification with development paths removed.
3. Installer, application and removal checks with retained data.
4. Independent review and a known source commit; no pending source changes.
5. Windows/Linux CI build, test, deployment and package checks on that revision.
6. Package checksums and a source-commit link attached to the release.

Unsigned development artifacts must be described as such. Linux headless checks do not
replace desktop/hardware acceptance; native battery and hotkey support require separate
target-device evidence. Never label a local-only verification as a successful CI release.

## Android signing

The Android builder uses Windows 2025, Temurin JDK 17, Android SDK 35,
Build Tools 35.0.1 and NDK 27.2.12479018. It caches Cargo dependencies and
compiled targets, builds each ABI once, then packages one aligned universal APK.
Signing tests use a disposable copy. Local builds accept JDK 17 or newer and
require a signing identity unless explicitly run with `-Unsigned -OutputDirectory <dir>`.

For publication, Actions retains `android-unsigned` for seven days. The signing
runner needs only JDK 17 and Build Tools 35.0.1. It checks the SHA-256 from the
build job, package name, version, native libraries and alignment before using
the channel key. Only the verified signed APK and its identity reach publication.
If signing or publishing fails, use **Re-run failed jobs** on the same run to
reuse the successful steps while their artifacts remain available.

Use the [signing guide](android-remote.ru.md) to create or connect a keystore.
Create two GitHub Actions environments with selected deployment branches and tags.
Allow only the branch `main` in `nightly` and only tags `android-v*` in `stable`.
Only the signing job uses these environments, after tests on a separate runner.
Use the prefix `PC_MANAGER_ANDROID_NIGHTLY_` in `nightly` and
`PC_MANAGER_ANDROID_STABLE_` in `stable`. Put the Base64 encoded keystore in the
`SIGNING_KEY` secret, its password in `STORE_PASSWORD`, and the optional separate
private key password in `KEY_PASSWORD`. Set the public `CERT_SHA256` and optional
`KEY_ALIAS` environment variables with the same prefix. Default aliases are
`pc-manager-nightly` and `pc-manager-stable`. Missing or mismatched signing
inputs fail that product's publication. Disposable test keys never ship.

## HACS distribution

Add `https://github.com/KobaProduction/pc-manager` as a custom Integration in HACS.
The workflow uses the built-in GitHub Actions token with repository contents write
access in the publishing job only. The numeric integration release tags above
are distinct from the stable desktop and Android tags. The ZIP is built from
committed files, stamped with its own version and verified against the source
commit before publication. Select a beta release to install a Nightly.

HACS [discovers releases at repository level](https://www.hacs.xyz/docs/publish/start/#versions).
It may display a client tag. Every new client release therefore includes the
same fixed filename specified by `hacs.json`. Stable clients carry the last
stable integration baseline. Nightly clients carry the integration from their
commit with its independent version. A client-only change does not increment
the integration version. Choose the numeric integration tag in HACS to pin
a specific integration release.
