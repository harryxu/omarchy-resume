# Omarchy Session Restore

Reopen applications from the preceding Omarchy session. Restore workspace assignments and try to restore the position and size of floating windows. Hyprland lays out tiled windows, and applications handle their own session contents.

## Install

The first release targets Omarchy's Lua-based Hyprland 0.56 session. It uses stable Rust and Cargo to build, and the `systemd` and `glib2` packages at runtime.

```sh
cargo install --locked --path .
"$HOME/.cargo/bin/omarchy-resume" setup
```

Setup installs a user systemd unit, an Omarchy startup hook, and overrides for the Omarchy Reboot and Shutdown menu actions. Existing menu comments and unrelated entries are preserved. Setup stops if those two actions already have different user overrides. Session restore takes effect at the next Omarchy login. To start it in the current session, run `omarchy-resume start`.

## Choose a recording mode

Continuous recording is the default. It waits for Hyprland events, captures after 10 seconds of quiet, and saves a changed snapshot after another 30 seconds. An event during either wait starts the capture delay again. An orderly shutdown tries to save immediately, with a one-second budget. If the final save fails, shutdown proceeds and the last saved snapshot from that session remains available.

For shutdown-only recording, create `~/.config/omarchy-resume/config.json` with the following content. `XDG_CONFIG_HOME` overrides the `~/.config` base directory. The mode takes effect at the next Omarchy login.

```json
{
  "mode": "shutdown-only"
}
```

The shutdown-only mode has no resident recorder. Use the Omarchy power menu or `omarchy-resume reboot` and `omarchy-resume shutdown` so capture runs before applications exit. The continuous recorder also attempts a final capture for normal logind shutdowns, including a typical terminal `systemctl reboot`.

## Restore behavior

The snapshot lives in `~/.local/state/omarchy-resume/session.json`, with `XDG_STATE_HOME` overriding the `~/.local/state` base directory. If the preceding session has no usable snapshot, Omarchy starts normally.

Applications are matched to installed desktop launchers by desktop ID or `StartupWMClass`. For ambiguous or unusual apps, add a `launchers` object in the config. Each key is the window's Hyprland class, and its value is the desktop file ID.

```json
{
  "mode": "continuous",
  "launchers": {
    "example-window-class": "org.example.Editor.desktop"
  }
}
```

The recorder logs to `journalctl --user -u omarchy-resume.service`. See the [architecture decisions](docs/adr) for the capture and performance budgets.

## Verify a build

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked --release
```

The CLI tests use temporary Unix sockets and desktop launchers. The recording test exercises the real capture and write delays, so the suite takes about a minute.
