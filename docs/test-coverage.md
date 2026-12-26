# Test coverage

Run the shared [verification workflow](development.md) for formatting, Clippy,
workspace tests, builds, Git version calculation and the Home Assistant client.
Use the owning crate for targeted checks during development.

| Contract | Test owner and boundary |
| --- | --- |
| Firmware qualification and machine metadata | `pc-manager-core` tests the firmware reply and SMBIOS codecs. Windows policy tests use temporary files and a supplied write function to cover ordered charge rearm, durable blocking after an unknown result and the battery guard. |
| Local transport and session lifetimes | `interprocess-communication` tests exact build identity, control allowlists, correlated observations, pairing leases, battery sampling leases and Manager activation. Session tests cover preference persistence and reset, readback and refresh without the machine service. |
| Hotkeys and OSD | `domain` tests isolated chords, ordered Mi pairs and firmware observations. The Windows session tests the keyboard adapter and confirmed OSD transitions. Offscreen tests exercise symbol rendering at multiple DPI settings. The private-desktop test covers native composition. |
| Presets and NFC | Domain tests cover preset preflight order and NFC record integrity, malformed input, draft conflicts and Type 5 staging. Manager tests cover preset ordering and rejected saves, and NFC file/draft behavior. |
| Installation and updates | `pc-manager-maintenance` tests manifest verification, tampering, registration paths, service readiness, partial moves and rollback across installation directories. Manager tests cover update checks and the opt-in download check against a real release. Local installation verifies the exact installed build and session/core compatibility. |
| Home Assistant and MCP | The Python client tests cover Home Assistant transport. Linux CI extracts the DEB and tests TLS pairing, lease expiry and authenticated subscription with the real client in an isolated loopback namespace. Rust tests cover MCP token replacement, permission retention and loopback-only anonymous mode. |

The Win32 tray and OSD cases require a private Windows desktop and remain opt-in.
Use [isolated previews](dev-runtime.md) for application renders and [validation](validation.md)
for the distinction between automated checks, installation evidence and physical hardware acceptance.
