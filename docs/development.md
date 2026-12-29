# Development and quality contract

Use the pinned Rust toolchain from `rust-toolchain.toml`, Python 3.12 or newer,
and complete Git history with release tags. Install `aiohttp` and `cryptography`
in the Python environment used by the verification script for the HACS tests.

- Windows x64 uses the MSVC linker and Windows SDK resource tooling provided by
  Visual Studio Build Tools. Packaging uses PowerShell 7 and NSIS 3.11. Git for Windows
  provides `sh` for the verification script and hooks.
- Linux package builds use a C linker, `pkg-config`, OpenSSL development files,
  `dpkg-deb` and `rpmbuild`. The current DEB targets the Ubuntu 24.04 runtime
  baseline. The RPM uses the same binary payload and declares native libraries.

```sh
git config --local core.hooksPath .githooks
sh tools/verify-rust.sh
```

While iterating, use the affected crate and its consumers, such as
`cargo test --locked -p domain -p interprocess-communication`. Run the full gate once on
the integrated revision immediately before an authorized checkpoint. It checks
formatting, Clippy, workspace tests, build, Git versioning and the HACS client.
Linux CI also runs the real HACS client against the extracted DEB in an isolated
network namespace. See [test coverage](test-coverage.md) for test ownership.

## Rust quality limits

Run `python tools/rust-quality.py` for a structural report on all tracked and
non-ignored untracked Rust files in the working tree. Run
`python tools/rust-quality.py --clippy` for compiler-based checks on the host.
The application, tests and standalone analyzer share the same limits.
Clippy checks both the `all` and `pedantic` groups. Staged diagnostics are scoped
to edited Rust files. The full gate denies warnings across all targets.

Run `python tools/rust-quality.py --architecture` to validate the
[package graph](../tools/rust_architecture.py). Cargo metadata covers all
platforms and dependency kinds, including build scripts and test dependencies.
The domain must stay dependency-free. Application may use the domain,
base64 and SHA-256. Storage formats, IPC, the GUI and native bindings belong
outside these two packages. Changes to package paths or new workspace members
require an explicit policy update. The index hook checks this contract even
when only a Cargo manifest or the Clippy configuration changes.

| Metric | Maximum |
| --- | ---: |
| Physical lines per Rust file | 500 |
| Physical lines per function body, including braces, comments and blanks | 20 |
| Parameters, including the receiver | 5 |
| Plain `bool` parameters | 1 |
| Nesting of conditionals and loops | 3 |
| Depth-weighted branch score | 15 |
| Cyclomatic complexity | 10 |
| Clippy cognitive complexity | 15 |
| Clippy type complexity | 150 |

The [syntax check](../tools/rust-quality/src/metrics.rs) visits functions and
methods with bodies before macro expansion, including inactive platform code.
It measures closures inside the enclosing function. Cyclomatic complexity starts
at one and counts decisions, including extra match arms, guards, short-circuit
operators, `?` and `let … else`. A flat match with eleven arms exceeds the limit
even with a nesting depth of one. [Clippy](../clippy.toml) checks compiled targets.

With hooks enabled, pre-commit checks complete staged Rust files in a temporary
checkout of the index. Compilation errors also block the commit. Pre-push
and both desktop CI jobs run the full verification script with no exceptions for
existing violations. When a check fails, use the file, line and measured value
to split responsibilities, then stage the corrected files.

## Runtime and packaging

Use [isolated runtime commands](dev-runtime.md) for UI and IPC tests. Package
commands are documented in the [README](../README.md). NSIS verifies staged
binary names, sizes and digests before setup. DEB and RPM share the version
resolver and privately stage their payload. Version and exact payload build ID
are separate from the Cargo package version.

For an authorized local Windows update, use
`./tools/install-dev.ps1 -Installer <path-to-exe>`. Setup requests UAC, replaces
the installed payload and verifies the compatible session and service. Package
acceptance compares two payload identities and covers clean install, upgrade,
launch and removal with retained data.

For Android packaging use `./tools/build-android.ps1 -Channel Nightly` or
`-Channel Stable` on Windows after configuring the chosen signing profile.
`./tests/android_signing.ps1 -Channel Nightly` (or `Stable`) checks one universal APK with disposable keys and rejects the other channel. To reuse an aligned APK, pass `-UnsignedApk <file> -ReleaseTag <tag>`.
See the [Android setup and signing guide](android-remote.ru.md).
