# Restore applications and window placement

The first release primarily helps users reopen applications at the next Omarchy login after a shutdown or reboot. Favor low overhead and a simple implementation when they trade off against more precise recording or restoration. Make a best-effort attempt at each application and placement, then continue with the remaining windows when an operation fails.

Applications own their session contents, such as browser tabs, and users restart their terminal commands. Return tiled windows to their original workspaces and let Hyprland lay them out. Apply the saved workspace, position, and size to floating windows when the display configuration is unchanged.

Restore from a snapshot of the preceding session produced by either [recording mode](0003-offer-two-recording-modes.md). When that session has no usable snapshot, Omarchy starts normally.

If a display is unavailable at restore time, preserve workspace names or numbers and keep floating windows visible on an available display. Restore application windows to ordinary workspaces and the scratchpad. The scratchpad starts hidden, and Omarchy manages its own drop-down terminal and screensaver.
