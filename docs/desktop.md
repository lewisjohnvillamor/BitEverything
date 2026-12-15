# Desktop preview 0.5.0

![Dark theme with saved queries](dark.png)

Settings offers two independent opt-ins for sign-in startup and a disk cache. The cache contains plaintext filenames, parent folders, sizes and timestamps in the user cache directory under BitEverything. The app creates private directories and files on Unix. Turn caching off and save to remove the snapshot. Saved searches store the query string in preferences.json. Click a saved search and choose Unsave search to remove it.

The application memory-maps a versioned snapshot at launch, checks the settings and checksum, then decodes it into directory blocks. Writers publish by atomic rename. While indexing, cached names can be stale. A new complete scan replaces the snapshot and live updates can checkpoint at most once per five minutes. A crash can lose recent changes. Refresh bypasses cached results. Network storage and offline volumes can delay reconciliation.

On Windows a single drive-letter location can reuse cached blocks when the NTFS journal identifier and next USN are unchanged since before the original scan. The app registers recursive monitoring and rechecks the checkpoint before reuse. Denied access, any volume change or missing journal falls back to directory enumeration. This optimization mainly targets quiet secondary drives. There is no privileged service, journal creation, MFT scan or journal replay. Linux registers inotify watches per directory, macOS uses the system watcher. Isolated events settle after 45 ms and bursts batch for up to about 225 ms before processing. Overflow requests reconciliation.

Search recognizes size in bytes, KB, MB, GB or TB with powers of 1024. Use < or > for strict inequalities. A plain word like today still matches filenames. Date filters use local time where available. If one ASCII word of 5–48 characters finds nothing, the desktop offers a single edit or adjacent transposition as an explicit suggestion.

Press Space after selecting with arrows or clicking a result. F3 works while typing. macOS uses Quick Look. Other systems show up to 16 KiB of text or basic metadata. Drag a row from the full table to export it on Windows or macOS. On Linux install the optional dragon-drop helper for a drag source window. The Wayland command starts a new process. Windows sign-in starts in the tray when available. Linux and macOS open a normal window. Disable sign-in launch before relocating a portable build.

The Windows installer uses Inno Setup 6 if installed. macOS produces an app ZIP and a drag-to-Applications disk image. Windows builds are unsigned. macOS uses an ad hoc signature unless APPLE_SIGN_IDENTITY is set. The preview is not notarized. Previous benchmark reports apply to the versions named there. Physical SSD/HDD startup and accessibility testing remain release gates.
