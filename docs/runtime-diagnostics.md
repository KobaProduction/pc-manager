# Runtime diagnostics

The Cargo workspace uses the Koba PC Manager interface and icon. The Manager uses
egui and eframe with the Glow renderer. Rust domain types are
independent of the UI, the operating system and the wire format. The local IPC
adapter translates versioned session frames into observed device state.
On Windows, the Rust package consists of Manager, tray, a resident user session
and a LocalService machine host. The session owns the user preference document,
hotkeys, OSD, NFC and integration listeners. The machine host owns qualified
firmware commands and charge policy. See [validation](validation.md) for the
checks completed on Windows and Linux.

The Rust Manager accepts the exact Git identity of a separately built runtime for
compatibility testing. It checks the session identity before opening the device
stream. Local observations remain available when the machine service is absent.
The client distinguishes that case from an incompatible service or runtime.

On Windows, a connected machine service can still lose access to the BIOS.
Overview, Device and the tray report WMI connection failures, access denial,
timeouts and an unavailable firmware provider separately. For a connection
failure, check Windows Management Instrumentation (`Winmgmt`) in Services.
If the provider is unavailable, check the device firmware and OEM driver.
Use Refresh after correcting the cause or wait for the next device sample.
Unsupported hardware and unverified BIOS revisions do not imply a WMI outage.

Each installed session grants the dedicated machine service SID only
PROCESS_QUERY_LIMITED_INFORMATION on its own process. The service validates
the active console and installed session image during firmware sampling and
again before mutations. A read-only session keeps the measured values and
reports the failure in the dashboard and Manager before a write is requested.
The service reports a missing charge policy when a charge history exists,
a mismatch with BIOS, inaccessible policy data and unsettled writes separately.
Reselecting a limit saves it even if the BIOS currently reports that value.
No history entry is replayed and an unsettled write stays blocked.

Its separate per-user preferences connection reads live theme
and language settings and requests changes by key. The GUI has no preferences-file
access. It applies the snapshot returned by the authority and does not send an
entire settings document back. Presets, integrations and other keys remain owned
by their respective contracts.

## Windows verification and packaging

```powershell
sh tools/verify-rust.sh
./tools/build-rust-installer.ps1
```

Use the pinned toolchain from `rust-toolchain.toml`. On Windows with multiple
toolchain hosts configured, add `+1.95.0-x86_64-pc-windows-msvc` after `cargo`
to select the tested MSVC build explicitly.
The pre-push hook and the Windows and Linux CI jobs call `sh tools/verify-rust.sh`.

The installer stages and verifies the Rust binaries before swapping the payload.
It keeps the existing Windows service and logon task identities and preserves
Local AppData settings, integration identities and ProgramData charge policy.
The setup uses the output of the shared Git identity resolver. The installed
session probe checks the machine-service and preference-channel handshake.

```powershell
$bin = Join-Path $env:ProgramW6432 'Koba Production/PC Manager/bin'
Start-Process -Wait -FilePath (Join-Path $bin 'pc-manager-session.exe') -ArgumentList '--probe-installed koba-runtime.json'
Get-Content koba-runtime.json
```

For an explicitly opened development window, use
`pc-manager --connect <session> <build-identity.json> <preferences-endpoint>`.
The capture command renders one application frame from a compatible fixture. It
has a bounded exit when the fixture does not deliver state.

## Isolated Windows session

Start the Rust preference authority with a separate development profile. Use
the identity manifest from a matching test build or save the shared Git
resolver's `identity` object as JSON. Pass an explicit fixture to import
schema 1 into a fresh profile.

```powershell
./target/debug/pc-manager-session.exe --preferences profile-check <build-identity.json> --import <settings-fixture.json>
```

The authority prints its Windows pipe endpoint. Use that endpoint with
`pc-manager --probe-preferences` and the same identity manifest.
The pipe ACL permits the current user and rejects remote clients. The authority
holds an exclusive profile lease, projects language and theme to peers, and
preserves unknown fields and stored settings when applying those two keys.
After a change, it acknowledges the new revision in RAM, coalesces disk writes
on a worker and flushes accepted changes on graceful shutdown. The development
profile lives under the separate PC Manager Development directory in
Local AppData.

Start both the Rust device stream and preferences authority with the development
command. It prints a JSON line with the bound session and preferences endpoints.

```powershell
./target/debug/pc-manager-session.exe --development profile-check <build-identity.json>
```

In another terminal, pass the printed endpoints and the same manifest to the
Rust Manager. The refresh probe waits for a new native read and its correlated
acknowledgement.

```powershell
./target/debug/pc-manager.exe --probe-refresh <session> <build-identity.json>
./target/debug/pc-manager.exe --connect <session> <build-identity.json> <preferences>
```

The development session keeps one battery sampler running on a worker. Windows
power-source, battery-level and resume notifications request a sample, with a
ten-second reconciliation interval. The stream publishes actual changes to
connected clients. Its status reply reports the machine service as unavailable
unless a compatible development machine process is explicitly connected.

The read-only battery probe runs the native Windows queries on a worker and
prints the resulting device observation.

```powershell
./target/debug/pc-manager-session.exe --probe-battery
```

## Isolated Windows machine process

Start the machine process with the same Git identity manifest. It prints its PID.
That PID selects a private development pipe. On the installed service path, the
client verifies the OS-reported pipe server PID against Windows Service Control
Manager. Both paths check protocol and build identity for firmware diagnostics.

```powershell
./target/debug/pc-manager-core.exe --development <build-identity.json>
./target/debug/pc-manager-core.exe --profile-development <pid> <build-identity.json>
./target/debug/pc-manager-core.exe --firmware-development <pid> <build-identity.json>
./target/debug/pc-manager-session.exe --development profile-check <build-identity.json> --machine-process <pid>
```

The SMBIOS profile contains the machine model, board and firmware versions. The
firmware query reads charge limit, performance mode and microphone intent through
the qualified WMI provider. Its result distinguishes unsupported hardware,
unqualified firmware, denied access and read failure. The firmware microphone
flag is independent of the current Windows audio endpoint. A worker owns each
read until it finishes. If a client deadline expires, the worker still holds the
slot until WMI returns.

The development session projects charge and performance observations from the
machine process at startup and after an explicit refresh. It reports a denied
or failed refresh even when the battery telemetry read succeeds. Battery power
events and battery reconciliation do not issue WMI requests.

`pc-manager-core --probe-firmware` runs the same read directly under the caller's
Windows identity. `pc-manager-core --firmware-installed <build-identity.json>` queries
the registered Rust service after installation. Development-process verification
does not cover SCM registration, the service account's WMI access or writes to
hardware policy.
