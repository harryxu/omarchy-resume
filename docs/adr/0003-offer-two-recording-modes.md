# Offer two recording modes

When users enable session restore, default to continuous recording. Users can select shutdown-only recording in the configuration, and the choice takes effect at the next Omarchy login. Both modes produce the same session snapshot format and use the same restore behavior.

Continuous recording uses a resident process that waits for Hyprland events. Coalesce bursts of relevant events and persist the snapshot when its contents change. A move or resize within one workspace may be picked up at the next snapshot. Try to capture the latest geometry during an orderly shutdown.

Integrate with the Omarchy power menu to capture and preserve the final snapshot before it starts closing windows. For an ordinary terminal reboot or poweroff, the continuous recorder uses logind's shutdown signal and a delay inhibitor to attempt a final capture. When final capture is unavailable, such as during a power loss, use the latest successfully persisted snapshot from that session if one exists.

Shutdown-only recording runs a one-shot capture through the Omarchy power menu or the project's terminal commands for reboot and poweroff. The project spends no time recording during ordinary desktop use and has no resident process in this mode. Those entry points capture before applications close. A shutdown path that bypasses the one-shot capture leaves no new snapshot.

In both modes, proceed with shutdown if final capture fails or times out. Log the reason when available. Use an initial one-second deadline for final capture and verify it on the target system.

For continuous recording, target zero periodic wakeups while idle and at most 2 MiB of proportional set size (PSS). Compare Hyprland CPU usage with and without recording during window opening and closing, dragging, and workspace switching.
