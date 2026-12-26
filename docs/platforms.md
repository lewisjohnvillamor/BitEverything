# Linux and macOS: plan and status

Support status, 18 December 2026 (version 1.0.1, CI run 50332237647 at fbbeee9, all five jobs green):

- **Windows 10 and 11, x64:** supported. Installer `.exe` and portable `.zip`, not yet code-signed. Also in the [Microsoft Store](https://apps.microsoft.com/detail/9PL00NB221S7).
- **Windows 10 and 11, ARM64:** built and tested on Windows 11 for ARM since 1.3.0. Installer, portable `.zip` and Store package. The tests have no graphics driver, and nobody has seen the window on a real ARM laptop yet. It needs OpenGL, which Microsoft's Compatibility Pack adds where it is missing.
- **Linux, x64 and ARM64:** supported. AppImage, `.deb` (Ubuntu 20.04+, Debian 11+), `.rpm` (tested on Fedora) and `.tar.gz`, built against glibc 2.31 and needing at most GLIBC_2.30. X11 and Wayland.
- **Linux app stores:** AUR packages are prepared and the other channels are planned, in [distribution.md](distribution.md).
- **macOS, Apple silicon and Intel:** preview. `.dmg`, not yet signed or notarized by Apple; signing switches on in CI once the secrets exist ([signing.md](signing.md)).

Plan status, 18 December 2026: the first batch below is done and passed CI on Windows, Ubuntu 24.04, macOS 15 Intel and macOS 15 Apple silicon: L1, L2, L4, L6, L8, L9, L10, L11, M1, M2, M3, M5, M6 (sign-in part) and M8. L5 (the GNOME title bar) and the second batch remain, as do the items that need the owner or a Mac (section B).

## The plan

This plan merges the Linux, macOS and market audits. I checked three of their claims in the repo myself (`git status` clean, no edits):
- `src/main.rs` never calls `with_app_id`.
- Both Mac matrix entries in `.github/workflows/desktop.yml` (lines 20 and 22) use `os: macos-15-intel`.
- `packaging/linux.sh:20` hard-codes `Depends: libc6 (>= 2.39)`.

Everything else comes from the audits as they were written.

Effort key: XS is under 1 hour, S is about half a day to 1 day, M is 2 to 3 days, L is about a week or more.

---

### A. Can be done and verified now (this container + CI)

#### Linux

| # | Item | What it fixes | Files | Effort | How to verify |
|---|---|---|---|---|---|
| L1 | Fallback fonts for CJK, Arabic, Hebrew, Thai and emoji, found with `fc-match -f '%{file}' 'sans:lang=xx'`. If that fails, scan /usr/share/fonts. | Japanese, Korean and Arabic names showing as □□□. This is the most visible bug. | src/design.rs | S | Screenshot under Xvfb with the existing test file names |
| L2 | Build Linux release binaries against an old glibc: an ubuntu:20.04/22.04 container job, or `cargo zigbuild …gnu.2.31`. Compute Depends with `dpkg-shlibdeps`. | The .deb and tarball refuse to run on Ubuntu 22.04, Debian 12, Fedora 39 and RHEL 9 | .github/workflows/desktop.yml, packaging/linux.sh | S | `readelf -V` shows no GLIBC_2.3x above the target, and the CI artifact installs in a `debian:12` container |
| L3 | Make the app respect the inotify watch limit: read `max_user_watches`, keep the app's own use to about 50% of it, watch shallow folders first, sweep unwatched folders on a timer using their stamps, and show a footer with the sysctl fix. Optionally ship a sysctl.d file in the .deb. | The app taking most of the user's watches and starving other apps, and changes missed without any notice | src/watch.rs, src/index.rs (~800/822/1071/1138), src/main.rs:660, packaging/linux.sh | M | The audit's repro: lower the limit to 3000, create a file in an unwatched folder, and it appears within the sweep interval |
| L4 | Call `with_app_id("biteverything")` | Wayland showing a generic icon and dock pinning breaking | src/main.rs | XS | `WAYLAND_DEBUG` on Weston shows `set_app_id` |
| L5 | Turn on winit's `wayland-csd-adwaita` feature (a feature of a crate already in use) | The bare fallback title bar on GNOME Wayland | Cargo.toml | S | Weston screenshot. Check whether it adds transitive crates (`cargo tree` diff); if it does, that is an owner decision. |
| L6 | Index symlinks from lstat data, without following them | `/usr/bin/python3`, links in ~/.local/bin and dotfile links not found | src/index.rs:429 | S | `bite -d /usr/bin python3` |
| L7 | "Show in folder" selects the file via `FileManager1.ShowItems` through `gdbus`, falling back to xdg-open on the parent | Show in folder opens the parent folder without selecting the file | src/platform.rs | S | PATH shim logs the gdbus call; a real file manager is not verifiable here |
| L8 | Add a `--background` start, use `$APPIMAGE` when set, and change the copy until it is true | "Start in the background" currently opens a full window at login | src/preferences.rs, src/main.rs, docs/desktop.md | S | Inspect the autostart file, then launch with the flag under Xvfb |
| L9 | Setting to keep running when the window is closed (hide it; the hotkey or a relaunch reopens it through the existing socket) | Closing the window kills the global shortcut, and Linux has no tray | src/main.rs, src/preferences.rs | S | xdotool Alt+F4, then hotkey, under Xvfb |
| L10 | Folder picker: run it off the UI thread; fall back to zenity/kdialog; if neither works, show "type the path"; Recommend `xdg-desktop-portal-gtk \| xdg-desktop-portal-backend` | Browse… silently doing nothing | src/dialogs.rs:525, packaging/linux.sh | S | Under Xvfb with no portal installed |
| L11 | Packaging polish: scalable SVG plus 48–256 PNG icons, AppStream metainfo, extended description, changelog, man pages, Installed-Size, libwayland-* Depends; desktop file gets Categories, StartupNotify and a Quick action | Bare entries in GNOME Software and Discover; lintian warnings | packaging/linux.sh, new metainfo xml | S | `lintian`, `appstreamcli validate`, `desktop-file-validate` |
| L12 | AppImage built on an old base, plus an .rpm. Optional aarch64 build (arm runner or `cross`). | No package for Fedora, openSUSE, other distros, or ARM | desktop.yml, packaging/ | M | CI artifacts. Run the AppImage under Xvfb and the .rpm in a fedora container. |
| L13 | Small fixes: fold accents in name matching (shared with M4); toast when xdg-open fails; ~/ paths and kind icons in the quick panel; repaint only while focused; socket in `$XDG_RUNTIME_DIR`; document uninstall cleanup | P2 polish | src/index.rs, src/platform.rs, src/quick.rs, src/main.rs:722, src/share.rs, docs | XS–S each | Unit tests, and measuring CPU with top |
| L14 | Pass `XDG_ACTIVATION_TOKEN` through the socket handoff | `--quick` not raising the window on GNOME/KDE Wayland | src/main.rs, src/share.rs/socket code | M | Partly. Weston 13 does not advertise xdg_activation, so the real behaviour is not verifiable here. |

#### macOS: code verifiable here by cross-compile (`cargo check --target aarch64/x86_64-apple-darwin`) plus CI runners

| # | Item | What it fixes | Files | Effort | How to verify |
|---|---|---|---|---|---|
| M1 | Treat UF_HIDDEN (`st_flags & 0x8000`) like a dot name, and exclude the app's own cache folder | The default home location pulls in `~/Library`: millions of junk results, privacy prompts, permission errors, and FSEvents churn that triggers re-sweeps | src/index.rs:430/464 | S | Cross-check here, plus a unit test that runs on the macOS CI runner |
| M2 | Run the ARM64 entry on `runs-on: macos-15` (free for public repos) with native build, tests and smoke. Optional universal `lipo` artifact, named "universal". | The Apple silicon build is never executed | .github/workflows/desktop.yml, packaging/mac.sh | S | A green CI run on macos-15 |
| M3 | Skip SF_DATALESS (`0x4000_0000`) files in `content:` search | `content:` searches trigger iCloud, Dropbox and OneDrive downloads | src/search.rs:80-120 | S | Cross-check; real cloud files need a Mac |
| M4 | Normalize NFD to NFC in `fold()` and in queries with a small built-in table for U+0300–036F; recheck `pairs`, regex and content | Normally typed text cannot find decomposed (NFD) names; this also fixes résumé/resume (L13) | src/index.rs:179, src/search.rs | M | Linux unit tests with the audit's probe names |
| M5 | `drives()`: skip symlinks. When "/" is a root, skip `/System/Volumes/*`, or dedupe by device and inode. | "Macintosh HD" offered, and adding "/" indexes everything twice | src/platform.rs, src/system.rs | S | Unit test in macOS CI |
| M6 | Login item: add the XML header, refuse translocated or `/Volumes/` paths, use the Mac wording "Open at login", and pass a background flag (shared with L8) | A login item that breaks or opens a full window | src/preferences.rs:182 | S | `plutil -lint` in CI; launchd behaviour needs a Mac |
| M7 | Mac labels "Show in Finder", Cmd+Return/Cmd+O, a different default hotkey on Mac, README fix | Wrong terminology and shortcuts for Mac users | table.rs, quick.rs, dialogs.rs, main.rs, preferences.rs:26, README | S | Cross-check; the feel needs a Mac |
| M8 | CJK system fonts from /System/Library/Fonts (Hiragino, AppleSDGothicNeo; `.ttc` index), mirroring the Windows `system_font` code | □□□ for Chinese, Japanese and Korean names on Mac | src/design.rs | S–M | Code shares L1's structure. Exact font file names and SF variable-font handling need a Mac or a CI screenshot. |

---

### B. Needs the owner or hardware

| # | Item | Blocker | Effort |
|---|---|---|---|
| O1 | Developer ID signing and notarization in CI. Until then, rewrite README:24 with the real macOS 15 "Open Anyway" steps (the doc fix can be done now). | Apple Developer account (99 USD/yr). The certificate and notary profile must go into Actions secrets by the owner; the secrets API is blocked for us. | S code |
| O2 | Menu bar icon (NSStatusItem via objc runtime), keep running on close, Dock reopen | Needs a real Mac. Whether to call objc2 directly is an owner decision. | M–L |
| O3 | Quick panel as a floating, all-Spaces panel; Esc hides instead of minimizing; retry Focus on the next frame | Needs a real Mac to confirm the focus bug | S–M |
| O4 | Own FSEvents module (one stream, scoped MustScanSubDirs) replacing notify on macOS | Large. The FFI compiles here, but correctness and performance need a Mac (CI tests help). | M–L |
| O5 | FSEvents `sinceWhen` replay for instant restarts | Builds on O4; needs a Mac | M |
| O6 | `getattrlistbulk` reader; packages (.app etc.) as single items; /Applications default | Benchmark needs a Mac | M each |
| O7 | SMAppService login item | Mac + objc decision | M |
| O8 | Native drag on Linux: XDND over x11rb (M) and Wayland (L, winit doesn't expose it); GlobalShortcuts portal; StatusNotifierItem tray | Real GNOME/KDE sessions to verify; scope decision | M–L |
| O9 | Channels: COPR/PPA/OBS listings. AUR: packages and CI are ready in packaging/aur, steps in [distribution.md](distribution.md); the first push is the owner's step. Flatpak: manifest, CI and the Flathub steps are ready in [flatpak.md](flatpak.md); submitting is the owner's step. | Accounts and maintenance commitment from the owner | - |
| O10 | Whether to ship an optional sysctl.d file raising `max_user_watches` from the .deb | Owner decision: it changes system settings | XS |

---

### C. Proposed first batch (high impact, verifiable here or in CI)

1. **L1 + M8 fonts** (shared fallback mechanism; Linux verified by screenshot, Mac by cross-check and CI).
2. **L2** glibc floor plus dpkg-shlibdeps.
3. **L4** app_id. **L5** CSD only if `cargo tree` shows no new crates; otherwise defer it to the owner.
4. **M1** UF_HIDDEN and cache exclusion.
5. **M2** native ARM64 CI on macos-15.
6. **M3** dataless skip, and **M5** drives/firmlink dedupe.
7. **L6** symlinks.
8. **L8/M6** honest login start (background flag, plist header, translocation guard, copy).
9. **L9** keep running on close (Linux; on Mac only show "Closing quits" until O2).
10. **L10** folder picker fallback.
11. **L11** packaging metadata.

**Second batch:**
- L3 inotify budget and sweep (M, high impact on big trees)
- M4 NFC/NFD folding (M)
- M7 Mac terminology
- L7 file-manager reveal
- L12 AppImage, .rpm and arm64
- L13 small fixes

**Not verified anywhere in these audits:**
- anything on a real Mac (Gatekeeper, launchd, focus, fonts, FSEvents behaviour);
- running on glibc older than 2.39 (inferred from ELF version needs);
- real GNOME/KDE Wayland focus and fractional scaling;
- a real file-manager reveal and a real dragon-drop;
- a comparison with fsearch (the package was unavailable);
- the Refresh button re-reading unwatched folders (only a relaunch was confirmed).
