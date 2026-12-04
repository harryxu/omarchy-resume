# Offer two recording modes

When users enable session restore, default to continuous recording. Users can select shutdown-only recording in the configuration, and the choice takes effect at the next Omarchy login. Both modes produce the same session snapshot format and use the same restore behavior.

Continuous recording uses a resident process that waits for Hyprland events. After 10 seconds without a relevant event, capture a session snapshot in memory. If it differs from the last successfully persisted snapshot, wait another 30 seconds before writing it. A relevant event during either delay restarts the 10-second capture delay and cancels any pending write. Sustained activity can leave the on-disk snapshot older than 40 seconds. A move or resize within one workspace may be picked up at the next capture.

Integrate with the Omarchy power menu to capture and preserve the final snapshot before it starts closing windows. For an ordinary terminal reboot or poweroff, the continuous recorder uses logind's shutdown signal and a delay inhibitor to attempt a final capture. When final capture is unavailable, such as during a power loss, use the latest successfully persisted snapshot from that session if one exists.

Shutdown-only recording runs a one-shot capture through the Omarchy power menu or the project's terminal commands for reboot and poweroff. The project spends no time recording during ordinary desktop use and has no resident process in this mode. Those entry points capture before applications close. A shutdown path that bypasses the one-shot capture leaves no new snapshot.

In both modes, start the final capture and write immediately on a supported shutdown path. Cancel any pending background capture or write. Proceed with shutdown if the final save fails or times out, and log the reason when available. Use an initial one-second deadline for the final save and verify it on the target system.

For continuous recording, target zero periodic wakeups while idle and at most 2 MiB of proportional set size (PSS). Compare Hyprland CPU usage with and without recording during window opening and closing, dragging, and workspace switching.
