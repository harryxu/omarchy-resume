# Omarchy Session Restore

Reopen applications from the preceding Omarchy session. Restore workspace assignments and try to restore the position and size of floating windows. Hyprland lays out tiled windows, and applications handle their own session contents.

## Install

The first release targets Omarchy's Lua-based Hyprland 0.56 session. It uses stable Rust and Cargo to build, and the `systemd` and `glib2` packages at runtime.

```sh
cargo install --locked --path .
"$HOME/.cargo/bin/omarchy-resume" setup
```

Setup installs a user systemd unit and an Omarchy startup hook. Session restore takes effect at the next Omarchy login. To start it in the current session, run `omarchy-resume start`.

At login, window restoration starts after the `post-boot` hook runs and Omarchy's startup cover has disappeared. If the cover is still visible after 15 seconds of waiting, recovery is skipped for that login and the recorder continues running.

The `start` command initializes session state before it starts the recorder. Use it from an Omarchy terminal after a fresh setup or when the service reports that the current session needs initialization. Run `omarchy-resume setup` after upgrading to refresh the generated unit.

If an earlier version installed menu overrides, remove the `system.reboot` and `system.shutdown` entries that point to `omarchy-resume` from `~/.config/omarchy/extensions/omarchy-menu.jsonc` to restore the stock menu commands.

## Choose a recording mode

Continuous recording is the default. It waits for Hyprland events, captures after 10 seconds of quiet, and saves a changed snapshot after another 30 seconds. An event during either wait starts the capture delay again. An orderly shutdown tries to save immediately, with a one-second budget. If the final save fails, shutdown proceeds and the last saved snapshot from that session remains available.

For shutdown-only recording, create `~/.config/omarchy-resume/config.json` with the following content. `XDG_CONFIG_HOME` overrides the `~/.config` base directory. The mode takes effect at the next Omarchy login.

```json
{
  "mode": "shutdown-only"
}
```

Both modes run the same user service. In shutdown-only mode, it waits for logind without listening to window events or scheduling snapshots during normal desktop use. The final capture starts when logind sends `PrepareForShutdown`, such as during `systemctl reboot`, `systemctl poweroff`, or a power-key shutdown handled by logind.

The stock Omarchy power menu can close applications before it asks logind to shut down. In continuous mode, if a window closes within three seconds of the shutdown signal and the final capture has fewer windows, the recorder keeps the last saved snapshot from that session. This can also retain a window that you manually closed just before shutdown. Shutdown-only mode saves the windows still open when the signal arrives. Use `systemctl poweroff` or `systemctl reboot` to request shutdown or reboot directly. The previous `omarchy-resume shutdown` and `omarchy-resume reboot` commands forward to those systemd commands.

To pause recording for the current session, run `systemctl --user stop omarchy-resume.service`. To keep it disabled at future logins, remove `~/.config/omarchy/hooks/post-boot.d/omarchy-resume` as well.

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

The CLI tests use temporary Unix sockets, a private `dbus-daemon`, and test desktop launchers. The continuous recording test exercises the real capture and write delays, so the suite takes about a minute.
