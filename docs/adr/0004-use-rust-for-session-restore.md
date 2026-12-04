# Use Rust for session restore

Use stable Rust and Cargo for both recording modes and for restoration. Rust matches the maintainer's experience, and the local event-loop benchmark showed a modest absolute memory cost for using Rust.

## Technology choices

- Use a single-threaded `sd-event` loop and `sd-bus` from `libsystemd` to wait for window events and logind shutdown signals. Keep the native bindings behind a small Rust interface. Coalesce bursts of window events before querying or saving.
- Use Hyprland's Unix sockets for window events and snapshot queries. Apply saved placement through Hyprland's documented Lua dispatchers.
- Serialize the session snapshot as one JSON file with Serde and `serde_json`. Write changes to a temporary file and atomically replace the previous snapshot.
- Use GIO's `GDesktopAppInfo` in the one-shot restore path to launch desktop entries and invoke explicit new-window actions.
- Run continuous recording as a systemd user service and use Omarchy's existing startup hook and power menu integration. Both recording modes share the capture and restore logic.

## Benchmark and acceptance

On the development machine, optimized C and Rust test programs ran the same `libsystemd` event loop on one CPU core. Each program ran five times and responded to 20,000 pipe events per run. The table reports medians.

| Measurement | C | Rust |
| --- | ---: | ---: |
| Idle PSS | 289 KiB | 526 KiB |
| CPU time during a one-second idle interval | 0 ns | 0 ns |
| CPU time for 20,000 events | 94.1 ms | 106.5 ms |

The benchmark covers the event loop and pipe I/O. Measure the complete recorder with Hyprland IPC, D-Bus, and snapshot handling against the idle wakeup, 2 MiB PSS, and compositor CPU criteria in [ADR 0003](0003-offer-two-recording-modes.md).
