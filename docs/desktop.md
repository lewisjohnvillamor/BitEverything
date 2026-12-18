# Desktop 1.0.0

![Dark theme with saved queries](dark.png)

Settings offers an opt-in for sign-in startup and a switch, on by default, to keep the index between launches. The index holds plaintext filenames, parent folders, sizes and timestamps in `index.bin` in the user cache directory under BitEverything, a folder the index itself never lists. The app creates it private on Unix. Turn the switch off and save to delete the file. Saved searches store the query string in preferences.json. Click a saved search and choose Unsave search to remove it.

The index file is versioned and checksummed, written beside the old copy and swapped in, so a crash leaves the previous one. At launch its folders are shown at once and then brought up to date: on NTFS from the change journal, with or without administrator rights, and elsewhere by comparing each folder's change time in the order the folders lie on the disk. It is written when the first scan settles, when a new journal position is proven, every thirty minutes otherwise, and once more on exit. Refresh discards it and reads everything again. The app never creates a journal, requests elevation or installs a service. Started as administrator it reads an NTFS volume's file table directly. [How startup works and what it was measured against](startup.md).

Linux registers inotify watches per directory, macOS uses the system watcher. Isolated events settle after 45 ms and bursts batch for up to about 225 ms before processing. Overflow requests reconciliation.

Linux counts inotify watches per user against `fs.inotify.max_user_watches`, and every program the user runs shares that count. BitEverything takes at most half of it, so other programs keep the rest. When there are more folders than that, the locations, the home folder and the folders nearest them get watches first, across every location whichever drive it is on, and among folders at the same depth the most recently changed win. Every folder without a watch is checked on a timer: about once a minute the app compares its change time with the one it holds and reads it again if they differ, spreading each pass over about 30 seconds so it costs little processor time. New, renamed and deleted files there show up within about a minute. A change to a file's size or date inside such a folder does not change the folder's time, so it shows up at the next launch or Refresh. The footer then says how many folders are checked each minute. Hovering over it shows a command that raises the limit to 524288, or to twice the current limit when that is higher, and clicking copies it:

```
echo fs.inotify.max_user_watches=524288 | sudo tee /etc/sysctl.d/90-biteverything.conf && sudo sysctl --system
```

The app never changes the setting itself. It reads the limit again every 20 seconds and takes watches for the waiting folders on its next pass, so a raised limit needs no restart. For testing, `BIT_WATCHES` sets the most watches the app takes and `BIT_SWEEP` sets the time between passes in seconds.

Search recognizes size in bytes, KB, MB, GB or TB with powers of 1024. Use < or > for strict inequalities. A plain word like today still matches filenames. Date filters use local time where available. If one ASCII word of 5–48 characters finds nothing, the desktop offers a single edit or adjacent transposition as an explicit suggestion.

Press Space after selecting with arrows or clicking a result. F3 works while typing. macOS uses Quick Look. Other systems show up to 16 KiB of text or basic metadata. Drag a row from the full table to export it on Windows or macOS. On Linux install the optional dragon-drop helper for a drag source window. The Wayland command starts a new process. Windows sign-in starts in the tray when available. Linux and macOS start with `--background`: on X11 the window stays hidden, and on Wayland and macOS it starts minimized, while the index builds. The global shortcut, a second launch or the macOS Dock icon shows it. macOS calls the setting Open at login and refuses it while the app runs from its disk image or a translocated copy, since that path is gone at the next login. Disable sign-in launch before relocating a portable build.

On Linux under X11, closing the window hides it and the app keeps running while a global shortcut is registered, so the shortcut or a second launch brings it back. If the shortcut is empty or failed to register, closing quits. On Wayland the app cannot register a global shortcut, so closing quits there too. When Launch at sign-in is on, each launch brings an autostart entry from an older version up to date, so it starts in the background. Ctrl Q quits, and Settings can make closing quit instead. On macOS closing the window quits. The window's Wayland app ID is `biteverything`, matching `packaging/biteverything.desktop`.

Browse… asks the desktop's folder portal on Linux from a background thread. When no portal dialog appears it tries `zenity` and then `kdialog`, and if neither is installed it asks for the path to be typed.

The Windows installer uses Inno Setup 6. macOS produces an app ZIP and a drag-to-Applications disk image. See [verification and distribution](verification.md) for signing, platform limitations and hardware testing.
