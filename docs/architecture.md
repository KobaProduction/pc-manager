# Architecture and source navigation

Koba PC Manager uses a Cargo workspace with separate desktop, resident-session
and system processes. All runtime components check Git version and payload
identity before enabling commands.

| Responsibility | Crate |
| --- | --- |
| Device observations, firmware state, preferences, shortcuts, presets and NDEF | `src/domain` |
| Session and core use cases, update delivery, ports and admission policy | `src/application` |
| Wire frames, compatibility, authenticated local channels and installed paths | `src/infrastructure/interprocess_communication` |
| Manager, shared appearance and language, Glow renderer and GitHub updater | `src/processes/manager` |
| Windows notification-area icon and dashboard, Linux StatusNotifier | `src/processes/tray` |
| User settings authority, native device actions, hotkeys, NFC, OSD and integrations | `src/processes/session` |
| Windows SCM machine service, firmware policy and Linux system diagnostic host | `src/processes/core` |
| Shared Windows native bindings and battery telemetry | `src/infrastructure/windows_native` |
| Windows service/task registration, verified payload transfer and rollback | `src/processes/maintenance` |

Domain types have no transport, UI or OS dependencies. IPC owns DTOs and identity
negotiation. Manager and tray consume device snapshots and send explicit requests.
The session persists user settings and qualifies platform capabilities. The system
host owns privileged firmware policy. Client processes use the local channels and
remain unelevated. Add platform-specific functionality behind the relevant
module boundary and expose controls only for assembled capabilities.

The Windows session uses user-scoped named pipes. Clients check the server
process image under Program Files and the user's SID before exchanging data.
Session-scoped endpoints also require the same Windows session. The machine
client validates the SCM service PID, and the host checks peer identity. Linux uses
owner-only Unix sockets for the session and a separate root-verified system
endpoint. Windows targets the tested TM2309 firmware and NTAG5 driver; Linux
qualifies device paths independently.

The Home Assistant extension stays under `custom_components/redmibook_manager`. Its original registry domain preserves installed config entries, device links and automations across product renames.
The session exposes its pinned TLS transport and mDNS discovery. MCP is a separate
listener and permission scope. Authenticated MCP clients use the session ID returned
during initialization. Repeated control requests within the retry window reuse
the original outcome, and remote permissions are checked again before execution.
The Koba PC Manager integration identifiers are the current contract; historical
Redmibook Manager identifiers are not retained as compatibility aliases.

[Module boundaries](module-layout.md) · [IPC and preferences](component-contracts.md) ·
[Process lifetimes and upgrades](process-lifecycle.md) ·
[Development runtime](dev-runtime.md) · [Test coverage](test-coverage.md)

## Rust architecture boundaries

The Windows service entry point in `src/processes/core/windows_service_host.rs`
composes the platform adapters from `src/infrastructure/core/host.rs` with
the charge policy. The application records a typed charge event. The file store
owns its JSON representation and pending-write recovery information.

The session application layer owns listener state, permissions and admission
of commands keyed by credentials, namespace and request ID.
`src/infrastructure/session/integration_document.rs` maps stored Home Assistant
and MCP data, including legacy permission flags, into those types. The
[dependency check](development.md#rust-quality-limits) verifies package boundaries.

- `src/domain`: platform-independent device, preference, integration, preset, remote authorization, and charge reset policy.
- `src/application`: independent `application` Cargo package with use cases, repository ports, request admission, and machine identity source port. Core firmware, battery, and policy-store ports and the `MaintainChargePolicy` use case are owned by application. Windows Core composes the firmware and battery adapters with the filesystem-backed `policy_store.rs`; its `policy.rs` is a thin composition wrapper.
- `src/interface_adapters/session`: transport mapping, remote projections, MCP, WebSocket, gateway, listener, and settings authority.
- `src/infrastructure/session`: file persistence, TLS, OS interfaces, charge reset dispatch, and machine identity source implementation.
- `src/processes/session`: composition and lifecycle, including the remote host; it connects application ports to infrastructure and adapters.
- `src/interface_adapters/manager` and `src/interface_adapters/tray`: desktop presentation, controls, and tray integrations.
- `src/infrastructure/core`, `src/infrastructure/maintenance`, `src/infrastructure/manager`, and `src/infrastructure/tray`: operating-system integrations and persistence.
- Manager control dispatch, popup placement, window activation and installer execution are infrastructure adapters. UI modules consume their results without directly invoking Windows APIs.
- `src/processes`: process entrypoints and composition, with session lifecycle coordination.

The session preference authority is generic over the application `AuthorityRepository` port; the session store implements the persistence and pairing contracts. Durable writes are scheduled by the infrastructure store and observed asynchronously by the authority.

The session integration settings are validated in `application`; JSON document decoding, encoding and token sanitization input mapping are implemented by `src/infrastructure/session/integration_document.rs`. Manager update downloads and installer execution are implemented in `src/infrastructure/manager/update_backend.rs`, with progress notifications passed to the UI through a callback.

The tray dashboard subprocess host is implemented in `src/infrastructure/tray/windows_dashboard.rs`; the tray interface adapter sends bounded dashboard intents to that host.

Remote command admission and deduplication are application policy in `src/application/session/remote_requests.rs`; Tokio watch channels and the 30-second client wait belong to the session gateway adapter. Timing out a client wait does not cancel or reissue the underlying command, so retries with the same request ID attach to the existing execution. The Manager caption is rendered by `src/interface_adapters/manager/window_caption.rs`; Win32 window mechanics remain in infrastructure.

Session save coalescing, durable-revision tracking and retry timing are application policy in `src/application/session/save_policy.rs`; the session authority translates this policy into Tokio scheduling and infrastructure persistence.

Tray icon loading, ownership, anchor bounds, Windows message registration, per-monitor DPI initialization, and single-instance locking are implemented by infrastructure drivers; the tray adapter handles presentation and user intent. Manager update version parsing and comparison are application policy in `src/application/updates.rs`, while GitHub release retrieval, verification and installation remain infrastructure concerns.

Manager update operations are composed at the process root: `src/processes/manager/main.rs` wires `src/interface_adapters/manager/update.rs` to `src/infrastructure/manager/update_backend.rs`. The application `ReleaseSource` and `UpdateDelivery` ports expose check, download and install use cases without requiring network, filesystem or GUI dependencies in `application`. Tray window registration and message pumping are implemented by `src/infrastructure/tray/window_dispatch.rs`, while the window callback translates Win32 events into tray intents.

The Manager process declares `application` as a Cargo dependency for update use cases. Background update notices read the authoritative preference snapshot before performing a network check, so disabling update checks suppresses unnecessary release requests.

The domain defines which preferences reset. `src/infrastructure/session/document_projection.rs` maps those preferences and presets into the stored document and preserves unrelated fields. Preference publication is handled by `src/interface_adapters/session/preference_publication.rs`, keeping transport projection separate from the Session Authority event loop. Remote requests reject oversized identifiers and report a still-running operation as Busy when a client wait times out, without cancelling or repeating the hardware command.

The update delivery application port reports progress as numeric callbacks rather than exposing the UI atomic counter. The infrastructure backend translates its transfer counter into callback notifications; the Manager adapter updates its UI state and schedules repaint.

Windows and Linux session composition lives in `src/processes/session/runtime.rs` and `src/processes/session/linux.rs`. Both supervise the preference writer through `lifecycle.rs`. Platform adapters supply NFC I/O and telemetry. Application owns NFC write admission, pairing, MCP session lifetimes and remote status. Interface adapters project observations into client messages and OSD notices.

Remote command deduplication retains unresolved or uncertain outcomes as fail-closed reservations; only definitive outcomes may age out after the retention period. Reservations for revoked credentials are reclaimed when the gateway next processes an authorized command. There is no automatic replay of a possibly running hardware command. Integration command channels and their publication are managed by the session integration adapter, not by the authority event loop.
