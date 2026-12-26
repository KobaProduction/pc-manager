# Module layout and dependency contracts

The [source map](architecture.md) lists the workspace crates and their ownership.
The domain defines typed messages, policy and observed state. Session and system
hosts assemble native adapters. Transport and presentation stay outside of domain.

The Rust implementation follows `src/domain` for pure rules, `src/application` for use cases and ports, `src/interface_adapters` for desktop and network translation, `src/infrastructure` for OS and persistence, and `src/processes` for executable composition. Internal packages are named by responsibility without a product prefix.

- Add platform-independent rules to the corresponding `domain` module.
- Add a versioned frame and the client/server translation in `interprocess-communication` when a
  capability crosses a process boundary. Keep addresses, frameworks and native handles
  in the outer layer. Reuse an existing channel where its authority and lifetime fit.
- Put user-scoped device operations in `pc-manager-session`. Put privileged firmware
  operations in `pc-manager-core` and qualify model and firmware before exposing writes.
- Keep shared Win32 bindings in `windows-native` when multiple owners use them.
- Use the common Manager appearance and localization paths. Build screens from
  capability and state snapshots. Keep app-specific controls and intents in the
  desktop crate and device actions in the session.
- Keep installation scripts and OS service registration outside the product domain.
  `pc-manager-maintenance` is the elevated Windows setup helper.
- Keep tests near the responsible crate. The HACS integration and Git version tests
  remain under `tests/`.

A capability says whether a feature is supported. A command result reports whether
a specific request succeeded. An observation records the actual device state
independently of either. Route platform ownership in composition code. A second
frontend can reuse existing IPC without owning a settings file or hardware handle.
