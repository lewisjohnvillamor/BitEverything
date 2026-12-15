# Desktop 1.0.0

![Dark theme with saved queries](dark.png)

Settings offers two independent opt-ins for sign-in startup and a disk cache. The cache contains plaintext filenames, parent folders, sizes and timestamps in the user cache directory under BitEverything. The app creates private directories and files on Unix. Turn caching off and save to remove the snapshot. Saved searches store the query string in preferences.json. Click a saved search and choose Unsave search to remove it.

The application memory-maps a versioned snapshot at launch, checks the settings and checksum, then decodes it into directory blocks. Writers publish by atomic rename. While indexing, cached names can be stale. A new complete scan replaces the snapshot and live updates can checkpoint at most once per five minutes. A crash can lose recent changes. Refresh bypasses cached results. Network storage and offline volumes can delay reconciliation.

With one Windows drive-letter root the app takes a journal checkpoint before scanning. At warm startup it registers recursive monitoring, checks the NTFS journal identity and reads V2 change records since the stored checkpoint. It refreshes affected parents, discards moved subtrees and reuses unchanged directory blocks. An unchanged volume can skip the journal read. The replay budget is 512 batches of up to 64 KiB and 65,536 tracked references. Missing access, a journal gap, unsupported records, hard-link changes or a budget overrun trigger a normal scan. Multiple roots use normal scans. The app never creates a journal, requests elevation or installs a service. There is no direct MFT scan.

Linux registers inotify watches per directory, macOS uses the system watcher. Isolated events settle after 45 ms and bursts batch for up to about 225 ms before processing. Overflow requests reconciliation.

Search recognizes size in bytes, KB, MB, GB or TB with powers of 1024. Use < or > for strict inequalities. A plain word like today still matches filenames. Date filters use local time where available. If one ASCII word of 5–48 characters finds nothing, the desktop offers a single edit or adjacent transposition as an explicit suggestion.

Press Space after selecting with arrows or clicking a result. F3 works while typing. macOS uses Quick Look. Other systems show up to 16 KiB of text or basic metadata. Drag a row from the full table to export it on Windows or macOS. On Linux install the optional dragon-drop helper for a drag source window. The Wayland command starts a new process. Windows sign-in starts in the tray when available. Linux and macOS open a normal window. Disable sign-in launch before relocating a portable build.

The Windows installer uses Inno Setup 6. macOS produces an app ZIP and a drag-to-Applications disk image. See [verification and distribution](verification.md) for signing, platform limitations and hardware testing.
