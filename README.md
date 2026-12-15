# BitEverything

Find a file by the part of its name you remember. Start typing, use the arrow keys to select a result, then press **Enter** to open it or **Shift + Enter** to show its folder.

[Desktop builds](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/desktop.yml) · [Startup measured against Everything and plocate](docs/startup.md) · [Search measurements](docs/optimizations.md) · [MIT license](LICENSE)

![BitEverything on Linux showing an example folder collection](docs/desktop.png)

## Get the app

This is a preview release. Open the latest successful **Desktop builds** run and download your platform under **Artifacts**. GitHub requires sign-in for these downloads. Extract the outer Actions archive first.

| Platform | Package | How to run |
| --- | --- | --- |
| Windows x64 | Portable ZIP | Extract it and run `BitEverything.exe`. Closing the window keeps search in the tray when Windows accepts the icon. Click the icon or launch again to restore. Right-click the icon to quit. |
| macOS | Apple silicon or Intel app ZIP | Unzip and move BitEverything to Applications. Allow access only to folders you want to search. |
| Linux x64 | Debian package or tarball | On Ubuntu 24.04 or Debian 13, run `sudo apt install ./BitEverything-0.2.0-amd64.deb`. Otherwise extract the tarball and run `bin/biteverything` on a compatible desktop. |

The Windows build is unsigned. The Mac app has a local ad hoc signature, without Apple notarization. Platform security checks may prevent launching downloaded builds. You can also [build from source](#build-from-source).

## Find the right file

The first launch scans your home directory in the background. Start searching while the counter updates. Later launches show the saved index at once and check it against the disk while you search. In **Settings**, change the locations, add whole drives with one click, exclude bulky subfolders or include hidden items. To narrow a broad root to one subfolder, remove the root and add that subfolder. Removing a location leaves files untouched.

| Type | Matches |
| --- | --- |
| `deck final` | Both words, in either order |
| `"annual report" -draft` | The phrase without the word “draft” |
| `ext:pdf,docx invoice` | An invoice in either file type |
| `path:"Design Team" logo` | A name containing “logo” under a matching parent path |

Search ignores case. Exact and prefix matches come first, then recently modified items. Click a column to change the sort order. Select a type and a location together to narrow the results. Hover for the complete path, or right-click for actions. On Linux, Show in folder opens the parent directory.

| Shortcut | Action |
| --- | --- |
| Ctrl/Cmd + K or F | Focus search and select the query |
| ↑ / ↓ or Page Up / Down | Move through matches |
| Enter / Shift + Enter | Open / show in folder |
| Ctrl/Cmd + Shift + C | Copy the full path |
| Esc | Clear the query, then the filters |
| Ctrl/Cmd + R | Rebuild the index |
| Ctrl/Cmd + comma | Open settings |
| F1 | Search tips |

## Privacy and tradeoffs

- The app reads names, sizes and modification times. Searches run locally. It has no accounts, telemetry, licensing checks, network server or bundled browser. Opening a result hands it to the system's associated application.
- Locations, exclusions and preferences are stored in `settings.json` in the OS application configuration directory. The index, which holds names, sizes and dates and nothing else, is kept in `index.bin` in the OS cache directory so the next launch can start from it. Turn off **Keep the index between launches** in Settings to delete that file and rebuild on every launch. A mounted remote folder can generate filesystem traffic.
- After a restart the saved index is searchable immediately and is then brought up to date. On NTFS the change journal names the folders that changed while the app was closed, with or without administrator rights. Elsewhere each folder's own change time is compared with the saved one, in the order the folders lie on the disk, and a slower background pass reads every folder again to catch files edited in place. Until that pass reaches a file, its size and date may be those of the last run. Refresh rebuilds everything from the disk.
- While the app runs, the NTFS change journal or file notifications update changed folders in batches. The status bar reports skipped items and limited monitoring. A drive that is unplugged keeps its saved index and is searchable again moments after it returns. Use Refresh after permission changes or when a filesystem drops events.
- Started as administrator on Windows, the app reads a volume's file table directly, which indexes a whole drive in seconds. Without those rights it walks the folders instead, several at once on drives that have no moving parts. Files opened from an administrator's window also run as administrator, so prefer a normal launch for everyday use. Later launches are equally fast either way.
- The scanner skips symbolic links, Windows junctions, non-UTF-8 filenames, special files and inaccessible items. Hidden entries are off by default. Some scripts may need additional font coverage. The app uses a light theme and requires a working OpenGL desktop.
- File content search, cloud sync and paid integrations are outside this build. MCP and payment providers would be separate opt-in components.

## Build from source

Use Rust 1.91 or newer and the platform linker. On Windows use the MSVC toolchain with Visual Studio C++ Build Tools. On Mac install Xcode Command Line Tools. Linux needs a C toolchain, X11 or Wayland, OpenGL, xkbcommon, xdg-utils and a desktop portal for the native folder picker. A manual path field works without the picker.

```sh
git clone https://github.com/lewisjohnvillamor/BitEverything.git
cd BitEverything
cargo test --locked --all-targets
cargo run --locked --release
```

For a distributable build, run `cargo build --locked --release` then `bash packaging/linux.sh` or `bash packaging/mac.sh`. On Windows run `./packaging/windows.ps1` in PowerShell with the Windows SDK installed. Packages go to `dist/`.

The search engine can be built separately with `cargo build --locked --no-default-features --lib`. The [comparison harness](bench/compare.py) uses that same library.

## Implementation

The scanner stores compact, immutable blocks of names, one per folder, and looks up individual files on small edits. Each filesystem has its own worker. Folders waiting to be read are served in the order they lie on the disk, so a mechanical drive sweeps once instead of seeking, and volumes that share one such drive take turns. The saved index is a single sequential file with a checksum. A file this build cannot prove sound is ignored and rebuilt, so the format can change between versions without a migration. [How startup works and how it was measured](docs/startup.md). Searches run in memory. The search thread scans each block for the longest requested word, then checks the remaining terms only on candidate names. For broad queries it counts every hit, keeps at most 8,000 candidates during initial selection and orders the best 2,000. Scrolling requests larger pages. The desktop renders only visible rows and uses a steady caret to avoid idle redraws.

Rust source is [MIT licensed](LICENSE). The bundled [Inter](https://github.com/rsms/inter) subsets use the [SIL Open Font License](assets/Inter-OFL.txt). Everything is a separate product by voidtools. Its executable and SDK are fetched only by the isolated Windows comparison job and are never distributed with BitEverything.
