# BitEverything

Find any file on your computer by the part of its name you remember. Results appear as you type, across every drive you choose. It is free and open source (MIT), and it makes no internet connections.

BitEverything runs on Windows 10 and 11 and on Linux, on x64 and ARM64. macOS (Intel and Apple silicon) is a preview, not yet notarized by Apple.

<a href="https://apps.microsoft.com/detail/9pl00nb221s7?mode=direct"><img src="site/public/badges/microsoft-store-dark.svg" width="176" alt="Get it from Microsoft"></a>

[![BitEverything on Windows: typing "invoice" lists 50 matching PDFs as you type](docs/media/search.gif)](https://biteverything.pages.dev)

[Website](https://biteverything.pages.dev) · [Watch the tour (47 seconds)](marketing/video/tour-1080.mp4) · [Download](#download) · [Head-to-head with Everything](docs/headtohead.md) · [Privacy](docs/privacy.md) · [MIT license](LICENSE)

Published by Lewis Software Solutions. Written in Rust with [egui](https://github.com/emilk/egui).

## Download

No release has been published on GitHub yet, so [Releases](https://github.com/lewisjohnvillamor/BitEverything/releases) is empty for now. Until then, open the latest successful [Desktop builds](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/desktop.yml) run and download your system under **Artifacts** (`BitEverything-Windows-X64`, `BitEverything-Windows-ARM64`, `BitEverything-Linux-X64`, `BitEverything-Linux-ARM64`, `BitEverything-macOS-ARM64` or `BitEverything-macOS-X64`). GitHub requires sign-in for these downloads. Extract the outer Actions archive first. Once a release is out, each file will also have a fixed link, such as `https://github.com/lewisjohnvillamor/BitEverything/releases/latest/download/BitEverything-windows-x64-setup.exe` ([all names](docs/releasing.md)).

| Platform | Package | How to run |
| --- | --- | --- |
| Windows 10 and 11 (x64 and ARM64) | Installer (`.exe`) or portable `.zip` | Run the per-user installer, or extract the ZIP and run `BitEverything.exe`. Take `x64` for a PC with an Intel or AMD processor, `arm64` for one with a Snapdragon or another ARM processor. |
| Windows, [Microsoft Store](https://apps.microsoft.com/detail/9PL00NB221S7) | Store package | Install from the Store, which picks the one for your processor. Signed by Microsoft and updated by the Store; runs without administrator rights, so the first index reads folders rather than the NTFS file table. |
| Linux (x64 and ARM64) | AppImage, Debian package, RPM package or tarball | Any distribution: `chmod +x` the `.AppImage` and run it. Ubuntu 20.04+ and Debian 11+: `sudo apt install ./BitEverything-<version>-amd64.deb` (`arm64` on ARM). Fedora and openSUSE: `sudo dnf install ./BitEverything-<version>-x86_64.rpm` or `sudo zypper install ./BitEverything-<version>-x86_64.rpm` (`aarch64` on ARM). Or extract the tarball and run `bin/biteverything`. Arch: AUR packages are prepared; Flathub and other stores are planned ([distribution.md](docs/distribution.md)). |
| macOS (Apple silicon and Intel), preview | Disk image (`.dmg`) | Open the disk image and move BitEverything to Applications. See the first-open steps below. |

The Linux builds need glibc 2.30 or later (Ubuntu 20.04, Debian 11, Fedora 32 and newer) and OpenGL, and run on X11 and Wayland. A link to the AppImage named `bite` runs the command line search. Live updates use inotify: on very large trees the app uses at most half of `fs.inotify.max_user_watches` and checks unwatched folders every minute, and the footer offers a `sysctl` command to raise the limit (the app never changes system settings).

Windows on ARM is new in 1.3. It is built and tested automatically on Windows 11 for ARM, but nobody has seen the window on a real ARM laptop yet. The window needs OpenGL, which Windows often lacks there. If the app does not open, install Microsoft's free [OpenCL, OpenGL and Vulkan Compatibility Pack](https://apps.microsoft.com/detail/9NQPSL29BFFF) from the Store. `bite` works without it.

The Windows installer is not yet code-signed, so Microsoft Defender SmartScreen may show "Windows protected your PC". Choose **More info**, then **Run anyway**.

The Mac app is not yet signed or notarized by Apple. On macOS 15 Sequoia and later, open it once (macOS blocks it), then go to **System Settings > Privacy & Security**, scroll to **Security**, choose **Open Anyway** and confirm with your password. Full Disk Access is optional, only to search protected folders. Builds will be signed and notarized once the Apple Developer ID is set up ([how](docs/signing.md)).

You can always [build from source](#build-from-source).

## Features

- Results as you type across every drive and folder you add. Settings adds a whole drive with one click.
- On Windows, started as administrator, it reads each NTFS volume's file table directly for the first index. Without administrator rights it walks the folders instead.
- The index is saved between launches. On NTFS it catches up from the change journal (with or without administrator rights); elsewhere it checks which folders changed. In the head-to-head, a relaunch reached a complete index of 2.46 million entries in 0.61 s.
- Filters `ext:` `size:` `date:` `path:` `file:` `folder:`, `a|b` for either, `!word` to leave out, `*` and `?` wildcards and `"exact phrase"`.
- Leave names out of the index with patterns such as `node_modules` or `*.tmp`, and developer clutter with one switch.
- Name patterns with `regex:`, using BitEverything's own regular-expression engine.
- Text inside files with `content:`: plain text and code, PDF, Word, Excel, PowerPoint, OpenDocument, RTF, EPUB, saved mail and web pages, with accented letters in any case. No copy or index of what files hold is kept. [What it reads and what it does not](docs/desktop.md#searching-inside-files).
- Two switches in the footer, both off at first. **Inside files** has plain words looked for in documents, text and code too, listed after the names. **Pictures** does the same with the words in screenshots, scans and photos, in the folders you pick in Settings. They are read on your computer with what Windows and macOS have built in, or with `tesseract` on Linux, and those words are saved there. [How the switches work](docs/desktop.md#the-switches-in-the-footer).
- Before you type, the list shows your own newest files. Folders where programs keep theirs, such as AppData, are left out, so the rows stay still while you work. A search still finds everything, and Settings can turn this off. [What is left out](docs/desktop.md#the-list-before-you-type).
- Folder sizes in the list, and a Disk usage view of what takes the space, both from the index and without a scan of their own.
- **Search in this folder**, in the menu of any folder, looks only in it and all beneath it. [How it works](docs/desktop.md#searching-in-one-folder).
- Saved searches at the side keep their words, kind, place and sort order. A kind or a folder is enough, and one limited to a folder follows it when it is renamed or moved on the same drive. [When it cannot](docs/desktop.md#folders-that-are-renamed-or-moved).
- Your last 5 searches are one click or key away below the empty search box, also after a restart. Take one off, clear them all, or turn this off in Settings. [What is kept](docs/desktop.md#recent-searches).
- Find duplicate files in a folder or everywhere, compared byte for byte, and move the copies you select to the trash. One of each always stays. [How it decides](docs/desktop.md#duplicate-files).
- Preview the selected file with Space. On Windows and Linux, photos show as pictures and PDF, Word, Excel and other documents as the text in them, and Left and Right go to the file before or after. On Linux the pictures are JPEG, PNG and BMP. A Mac uses Quick Look. [What it shows](docs/desktop.md#previews).
- Low-memory mode for very large indexes keeps the index in a mapped file instead of the app's own memory.
- Select several results to open, copy, cut, drag or move to the trash, and rename one in place. On Windows, a file too large for the recycle bin may be deleted for good. [What each action does](docs/desktop.md#acting-on-results).
- On Windows, a USB drive with a search location on it can be ejected while the app runs, and its files stay in the index for when it is back.
- When a drive is back, the folders of the results on screen and those that changed last are checked first, and the footer names the drive until all of it was checked.
- On Windows, when a file cannot be renamed or moved because it is open, the message names the program that has it open.
- Files you opened from the app can come first in later searches. This is off at first and offered once, after you have opened files or folders five times. The list stays on your computer.
- Export every match as CSV or a list of paths.
- A quick search window from any app with Ctrl + Shift + Space on Windows and Linux X11, or Cmd + Shift + Space on a Mac (changeable in Settings; on Wayland bind `biteverything --quick` in your compositor). A tray icon on Windows.
- A Windows 11 look with Segoe UI, the system accent colour, and light and dark themes. The footer shows the app's own memory and CPU use.
- The `bite` command-line tool searches the same index from a terminal or script.
- No account, no telemetry, no internet connections.

| Search | Filters, dark theme | Settings |
| --- | --- | --- |
| ![Search results in the light theme](docs/screenshots/search-light.png) | ![Filtered search in the dark theme](docs/screenshots/filters-dark.png) | ![Settings page](docs/screenshots/settings-light.png) |

## Performance

Measured against voidtools Everything 1.4.1.1032 on fresh GitHub-hosted Windows runners (4 logical CPUs), one run per table, both reading a warmed disk; the whole-volume run read each NTFS file table as administrator. Searches are medians of ten rounds. Another run may differ. Full method, every query and caveats: [docs/headtohead.md](docs/headtohead.md).

**Whole volumes: 2.46 million files and folders** (C:, D: and a test volume, read from each NTFS file table)

| | BitEverything | Everything 1.4.1.1032 |
| --- | ---: | ---: |
| First full index | 7.1 s | 17.2 s |
| Private memory once indexed | 128 MiB | 201 MiB |
| Searches (7 queries) | 1.9 to 26 ms | 40 to 107 ms |
| Relaunch to a complete index | 0.61 s | 0.59 s |
| Saved database | 71.5 MiB | 91.5 MiB |

**One folder of 1,000,000 files** (no file-table read on either side)

| | BitEverything | Everything 1.4.1.1032 |
| --- | ---: | ---: |
| First full index | 0.73 s | 5.01 s |
| Private memory once indexed | 74 MiB | 80 MiB |
| Searches (7 queries) | 1.0 to 20.6 ms | 10.6 to 42.4 ms |

BitEverything was measured as its headless probe, without a window; Everything ran with its window and tray icon. The desktop app adds its interface on top of the probe's memory.

With 179 million entries the index takes 9.8 GB of memory in normal mode. In low-memory mode the app holds 45 MB of its own, and a relaunch from the kept map is searchable after 1.8 s (8.3 s with the system file cache emptied first), against 78 s for loading the index into memory. Details: [docs/startup.md](docs/startup.md).

## Search syntax

Searches ignore case and accents. Every word must appear in the name, in any order.

`resume` finds résumé and `résumé` finds resume, in Latin and Greek letters. Letters most keyboards lack are found by what is typed for them: `lodz` finds Łódź, `strasse` finds Straße and `aero` finds Ærø. In names so are curly quotes, long dashes and no-break spaces. An accented letter is found whether a name stores it as one character (NFC, as typed) or as a letter and a combining accent (NFD, as macOS often does), and so are Korean and Japanese letters. Cyrillic keeps й apart from и, and treats ё as е. `regex:` and `content:` also ignore case and the form an accent is stored in, but an accent still counts: `content:cafe` does not find café.

| Type | Matches |
| --- | --- |
| `deck final` | Both words, in either order |
| `"annual report" !draft` | The exact phrase, without the word "draft" (`-draft` does the same) |
| `jpg\|png` | Names with either word |
| `<annual report>\|budget 2026` | 2026, with either "annual" and "report" or "budget" |
| `inv*2026.pdf` | Whole names: `*` is any text and `?` any one character |
| `ext:pdf,docx invoice` | An invoice in either file type |
| `*.png size:>1mb` | PNG files larger than 1 MiB |
| `size:1mb..5mb` or `size:<=300kb` | A range of sizes, both ends included, or a limit |
| `folder: size:>1gb` | Folders that hold more than 1 GiB in all |
| `date:today` or `date:7d` | Modified today, or in the last seven days |
| `date:lastweek` or `date:thisyear` | Also `yesterday`, `thisweek` and `thismonth`. Weeks start on Monday |
| `date:2026-01` | In that month. A year and a day work too, and `date:2025-06..2026-01` or `date:>=2026-01-15` |
| `folder:invoices` or `file:invoices` | Only folders, or only files |
| `path:"Design Team" logo` | A name containing "logo" under a matching parent path |
| `docs/brief.txt` or `"C:\Design Team\docs"` | A path, all or part of it: the file or folder, and what is in it. On Windows `/` and `\` are the same. Put a path with ` -` in it, as in `"docs/report -old.txt"`, in quotes: without them `-old` is left out |
| `regex:^img_\d{4}\.jpe?g$` | Names matching a pattern, in any case, with accents as written |
| `content:"quarterly budget" ext:pdf,docx` | PDF and Word files that contain the phrase (reads each candidate, so slower) |
| `content:invoice ext:png` | Pictures with the word in them, once **Read words in pictures** is on in Settings |

`|` joins the terms beside it before the space does: `a b|c` is a, with b or c. Group with `< >`, or with `( )` when there is a `|` inside.

Quotes make text literal: `"wow!"`, `"a|b"`. Without quotes, `!` is only special at the start of a word, and brackets with no `|` inside are text, so `report (1)` finds `Report (1).pdf`.

When nothing matches, the app shows close matches: some of the words can be in the path of the folder, so `atlas readme` finds `Atlas/README.md`. If there are none of those either, words with a typing mistake are changed to the nearest ones your files and folders have, and a line under the search box says so: *No matches for “invocie”. Showing “invoice”.* That goes for folder names in a path too: `atals readme`, `atals/readme` and `path:atals` all find what is in `Atlas`. A single word is also changed when that finds at least as many files as the close matches. Numbers, words in quotes and words left out are never changed. The filters `ext:`, `size:`, `date:`, `path:`, `file:` and `folder:` and words left out still count. Searches with `content:`, `regex:` or `|` have no close matches, but typing mistakes beside a `regex:` are put right.

A filter that cannot be understood, such as `size:big` or `date:soon`, finds nothing and says why under the search box.

Sizes accept bytes, KB, MB, GB or TB, in powers of 1024. Press **F1** in the app for search tips and keyboard shortcuts.

| Shortcut | Action |
| --- | --- |
| Ctrl + Shift + Space (Mac: Cmd + Shift + Space) | Quick search from any app (on Wayland, bind `biteverything --quick`) |
| Enter / Shift + Enter | Open / show in folder |
| Mac: Return or Cmd + O / Cmd + Return | Open / show in Finder |
| Space or F3 | Preview: photos as pictures, documents as their text (Mac: Quick Look) |
| Left / Right in a preview | The file before / after (Windows and Linux) |
| Down, in the empty search box | Recent searches |
| Ctrl/Cmd + Shift + C | Copy the full path |
| Ctrl/Cmd + click, Shift + click, Shift + arrows | Select several |
| Ctrl/Cmd + A | Select all, after selecting a row |
| Ctrl/Cmd + C / Ctrl + X | Copy / cut the selected files (no cut on a Mac or Wayland) |
| F2 | Rename |
| Delete (Mac: Cmd + Delete) | Move to the trash or recycle bin, after asking |
| Alt + Enter | Properties (Windows and Linux) |
| Ctrl/Cmd + E | Export all results |
| Ctrl/Cmd + U | Disk usage, of the selected folder or of everything |
| Ctrl/Cmd + I | Inside files on or off |
| Ctrl/Cmd + P | Pictures on or off |
| Ctrl/Cmd + D | Save or remove the current search, with its kind, place and sort order |
| Ctrl/Cmd + R | Rebuild the index |
| Esc | Clear the query, then the filters |

## Privacy

BitEverything reads file names, sizes and modification dates in the locations you choose. It reads file contents only for a preview you ask for, a search with a `content:` term, a search for duplicates, or when you turn on **Inside files** or **Read words in pictures**, both off at first. Of what it reads it keeps only the words in pictures, in a file on your computer that **Forget** in Settings deletes. It also keeps your last 5 searches there, until you clear them or turn that off in Settings, and for the folders that saved and recent searches are limited to, what it takes to know them again under another name. The app sends its index and your settings nowhere. It has no accounts, analytics, telemetry or crash reporting, and makes no internet connections. It listens only on this computer's loopback address (127.0.0.1), so that `bite` and BitEverything Pro on the same computer can search its index. Full policy: [docs/privacy.md](docs/privacy.md).

## BitEverything Pro

BitEverything Pro is a separate, paid program (`biteverything-mcp`) that lets AI assistants such as Claude Desktop, Claude Code, Cursor, VS Code and Codex search files on your PC by name through the Model Context Protocol, limited to folders you allow. It uses the free app's live index when the app is running. The free app and `bite` need no license.

## Build from source

Use Rust 1.91 or newer. On Windows use the MSVC toolchain with the Visual Studio C++ Build Tools; on macOS, the Xcode Command Line Tools. Linux needs a C toolchain, X11 or Wayland, OpenGL, xkbcommon, xdg-utils and a desktop portal for the native folder picker.

```sh
git clone https://github.com/lewisjohnvillamor/BitEverything.git
cd BitEverything
cargo build --locked --release
cargo test --locked --all-targets
```

This builds the desktop app (`target/release/biteverything`) and the `bite` command-line tool (`target/release/bite`). The desktop app is behind the default `desktop` feature; the search engine alone builds with `cargo build --locked --no-default-features --lib`.

For distributable packages run `bash packaging/linux.sh` or `bash packaging/mac.sh`. The Linux script packages binaries that are already built, so run `cargo build --locked --release` first (or set `BIN_DIR` to another build folder, such as the cargo-zigbuild output), and install its tools with `sudo apt-get install imagemagick dpkg-dev binutils`. On Windows run `./packaging/windows.ps1` in PowerShell with the Windows SDK and Inno Setup 6 installed. It packages for the processor of the PC it runs on. Packages go to `dist/`. Signing and notarization are covered in [docs/verification.md](docs/verification.md).

### The `bite` command-line tool

Every package also includes `bite`. While the app is running it asks the app's live index; otherwise it searches the saved index, building one first if there is none.

```sh
bite invoice ext:pdf            # paths, best matches first
bite -l -n 20 report date:7d    # with size and date
bite -d . config                # only inside the current folder
bite -k image holiday           # folder, document, image, video, audio, archive or code
bite -n 0 ext:mp4               # just the count
bite --json budget              # one JSON object, for scripts
bite '<invoice|receipt> !draft' # quote | < > ( ) * ? and ! for the shell
```

A value can also follow `=`, as in `--limit=5`. An unknown option that starts with `--` is refused; put `--` before words that begin so. The dates of `-l` are local ones. While the app runs, it hands over at most 10,000 results, and `bite` says on stderr when there are more. With the app closed there is no such limit.

When nothing matched and you run it in a terminal, `bite` lists close matches as the app does and says so on stderr. When the output goes to a script or a file, it holds nothing, and stderr says that there are close matches. `--json` never lists them: it prints its usual object, with a `total` of 0 and no `hits`. `-n 0` counts only what matches. It exits with 1 in each case.

It exits with 0 when something matched, 1 when nothing did and 2 when the search could not be understood, took too long or could not be run, with the reason on stderr. The running app gives a search 15 seconds. Run `bite --help` for every option.

On a Mac, link it into your path: `ln -s /Applications/BitEverything.app/Contents/MacOS/bite /usr/local/bin/bite`. On Windows, `bite.exe` sits next to `BitEverything.exe` (for the installer, by default in `%LOCALAPPDATA%\Programs\BitEverything`), so add that folder to your PATH or call it by its full path.

## Documentation

- [Head to head with Everything](docs/headtohead.md): folder and whole-volume measurements on Windows
- [Startup](docs/startup.md): how the saved index, change journal and low-memory mode work, and how they were measured
- [Desktop](docs/desktop.md): settings, the saved index, monitoring and previews
- [Privacy policy](docs/privacy.md)
- [Verification and distribution](docs/verification.md): tests, packaging and signing
- [Search measurements](docs/performance-1.0.md) and [earlier benchmarks](docs/benchmarks.md)

## License

BitEverything is released under the [MIT license](LICENSE). The bundled [Inter](https://github.com/rsms/inter) font subsets are under the [SIL Open Font License](assets/Inter-OFL.txt).

Everything is a separate product by voidtools. It is downloaded only by the isolated Windows comparison job and is never distributed with BitEverything.
