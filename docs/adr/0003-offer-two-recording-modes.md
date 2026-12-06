# Offer two recording modes

When users enable session restore, default to continuous recording. Users can select shutdown-only recording in the configuration, and the choice takes effect at the next Omarchy login. Both modes require a resident recorder and use the same snapshot format and restore behavior.

Continuous recording uses a resident process that waits for Hyprland events. After 10 seconds without a relevant event, capture a session snapshot in memory. If it differs from the last successfully persisted snapshot, wait another 30 seconds before writing it. A relevant event during either delay restarts the 10-second capture delay and cancels any pending write. Sustained activity can leave the on-disk snapshot older than 40 seconds. A move or resize within one workspace may be picked up at the next capture.

Shutdown-only recording waits for logind without subscribing to Hyprland window events or scheduling captures during ordinary desktop use.

Both modes use logind's `PrepareForShutdown` signal and a delay inhibitor to attempt a final capture. This covers ordinary terminal reboot and poweroff requests and hardware power-key actions handled by logind. Keep the stock Omarchy power actions. The stock menu can close windows before requesting system shutdown, so its final snapshot can contain fewer windows than were open when the user clicked the menu. When final capture is unavailable, use the latest successfully persisted snapshot from that session if one exists.

On `PrepareForShutdown(true)`, cancel pending background work and attempt one final capture and write. In continuous mode, if a window closed in the preceding three seconds and the final capture contains fewer windows, keep the last saved snapshot from the same session. A window manually closed just before shutdown can also be retained. Release the inhibitor when the attempt finishes or reaches the one-second deadline. Log the reason for a failed attempt when available.

For both modes, target zero periodic wakeups while idle and at most 2 MiB of proportional set size (PSS). Compare Hyprland CPU usage with and without continuous recording during window opening and closing, dragging, and workspace switching.
