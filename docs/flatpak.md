# Flatpak and Flathub

BitEverything has a Flatpak manifest ready for Flathub, under the app id
`io.github.lewisjohnvillamor.BitEverything`. Nothing has been submitted to
Flathub yet; the steps for that are at the end.

Files:

- `packaging/flatpak/io.github.lewisjohnvillamor.BitEverything.yml`: the
  manifest. It builds a release tag from GitHub with the Freedesktop 26.08
  runtime and the Rust SDK extension, with no network during the build.
- `packaging/flatpak/cargo-sources.json`: every crate in `Cargo.lock`, so
  the build can run offline. It must be regenerated whenever `Cargo.lock`
  changes (see below).
- `packaging/linux/io.github.lewisjohnvillamor.BitEverything.metainfo.xml`:
  the AppStream metadata, shared with the .deb, .rpm and AppImage. The
  manifest renames the desktop entry and icon to the app id and points the
  metainfo's launchable at the renamed desktop entry.
- `.github/workflows/flatpak.yml`: builds the current commit on x86_64 and
  aarch64, runs Flathub's linter, exports a `.flatpak` bundle as an artifact
  and starts the app from it. It runs by hand (Actions, Flatpak, Run
  workflow) and on every `v*.*.*` tag.

## Build it yourself

Install Flatpak and flatpak-builder from your distribution, then add
Flathub:

```sh
sudo apt install flatpak flatpak-builder   # or dnf, pacman, zypper
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
```

The manifest builds the release tag from GitHub. To build your checkout
instead, swap the git source for the folder, as CI does:

```sh
sed '/# source-start/,/# source-end/c\      - type: dir\n        path: ../..\n        skip: [target, .flatpak-builder, flatpak-build, flatpak-repo]' \
  packaging/flatpak/io.github.lewisjohnvillamor.BitEverything.yml > packaging/flatpak/ci.yml
flatpak-builder --user --install-deps-from=flathub --force-clean --install \
  flatpak-build packaging/flatpak/ci.yml
flatpak run io.github.lewisjohnvillamor.BitEverything
```

`ci.yml`, `flatpak-build` and `.flatpak-builder` are in `.gitignore`. The
first build downloads the runtime, the SDK and the Rust extension (about
2 GB) and compiles every crate, which takes a few minutes.

To check it as Flathub will:

```sh
flatpak install --user flathub org.flatpak.Builder
flatpak run --command=flatpak-builder-lint org.flatpak.Builder manifest packaging/flatpak/io.github.lewisjohnvillamor.BitEverything.yml
flatpak-builder --user --force-clean --repo=flatpak-repo flatpak-build packaging/flatpak/ci.yml
flatpak run --command=flatpak-builder-lint org.flatpak.Builder repo flatpak-repo
```

The manifest check warns `module-biteverything-source-git-no-commit-with-tag`
until the tag's commit is added (see "Submit to Flathub"). The repo check
reports `appstream-external-screenshot-url` and
`appstream-screenshots-not-mirrored-in-ostree` on any build but Flathub's
own, which copies the screenshots to dl.flathub.org; CI passes those two
as exceptions and fails on anything else.

### Regenerate cargo-sources.json

After any change to `Cargo.lock`, regenerate the crate list with
`flatpak-cargo-generator.py` from
[flatpak-builder-tools](https://github.com/flatpak/flatpak-builder-tools).
It needs Python with `aiohttp` and `tomlkit`:

```sh
python3 -m venv /tmp/fbt && /tmp/fbt/bin/pip install aiohttp tomlkit
curl -LO https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
/tmp/fbt/bin/python flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
```

Commit only the JSON, not the script.

## Permissions, and why

| Permission | Why |
|---|---|
| `--share=ipc` | X11 shared memory, which the window uses under X11. |
| `--socket=wayland` | The window on Wayland. |
| `--socket=fallback-x11` | The window on X11, only when there is no Wayland. The global shortcut needs X11 (see below). |
| `--device=dri` | GPU drawing (OpenGL). |
| `--filesystem=host:ro` | A file name search must read every folder it indexes. `host` shows home, other disks under `/media`, `/run/media` and `/mnt`, and `/opt` and `/srv`, at the same paths as outside the sandbox. It also includes `host-os` and `host-etc`, so the computer's `/usr` and `/etc` are visible read-only under `/run/host`; the app does not index those (see below). Read-only, because searching only reads. Renaming and moving to the trash are therefore not available in the Flatpak (see [Known limits](#known-limits-in-the-sandbox)). |
| `--talk-name=org.freedesktop.FileManager1` | Show in folder asks the file manager to open the folder with the item selected. Without it, the folder still opens, without the selection. |

Not asked for:

- **Network.** The app makes no internet connections. The command line
  (`bite`) and other programs on the same computer reach the app's index
  through a Unix socket in `$XDG_RUNTIME_DIR/app/io.github.lewisjohnvillamor.BitEverything/`,
  a folder Flatpak shares between the sandbox and the computer without any
  permission. Outside Flatpak the app still uses its loopback port, as
  before.
- **`home` instead of `host`.** `home` alone would leave out other disks.
  There is no narrower permission that shows home and the other disks
  without the computer's `/usr` and `/etc` under `/run/host`.
- **Autostart folder access.** "Launch at sign-in" asks the Background
  portal, which writes the autostart entry itself. The desktop may ask
  the person first.
- **Opening files and choosing folders.** `xdg-open` in the runtime goes
  through the OpenURI portal, and the folder dialog is the FileChooser
  portal (the app's dialog library already uses it). Neither needs a
  permission.

## How the app behaves in the sandbox

The app knows it is in Flatpak from the `FLATPAK_ID` variable or the
`/.flatpak-info` file. Outside Flatpak nothing changes.

- **"/" and whole drives.** The sandbox's `/` holds the runtime and the
  app, not the computer's system. Adding `/` as a location adds the
  computer's folders the sandbox shows instead: `/home`, `/media`, `/mnt`,
  `/opt`, `/srv` and `/run/media`, those that exist. The sandbox's own
  `/app`, `/usr`, `/etc`, `/proc`, `/sys` and `/dev` cannot be added, and a
  settings file that lists them is cleaned up when it is read. Other
  drives in Settings are found under `/media`, `/run/media` and `/mnt`, as
  outside Flatpak.
- **Default location.** Home, as outside Flatpak. Home is the real home
  folder.
- **Paths.** Indexed paths are the computer's own paths, so results, Copy
  path and `bite` output match what a terminal outside the sandbox shows.
- **Folder dialog.** The desktop's FileChooser portal. With `host:ro` the
  portal hands back the real path. If it hands back a document portal path
  (`/run/user/<uid>/doc/...`), the app asks the Documents portal for the
  real one.
- **Settings and index** live in `~/.var/app/io.github.lewisjohnvillamor.BitEverything/`
  (`config/biteverything/` and `cache/biteverything/`). A copy installed
  from a .deb, .rpm or AppImage keeps its own in `~/.config/biteverything`
  and `~/.cache/biteverything`; the two do not share settings.
- **Watching for changes.** inotify works on the computer's folders inside
  the sandbox. The watch limit is the computer's
  (`fs.inotify.max_user_watches`), shared with every other program, as
  outside Flatpak.
- **One window.** A second launch, such as a shortcut bound to
  `flatpak run io.github.lewisjohnvillamor.BitEverything --quick`, hands
  over to the open window through a socket in the shared runtime folder.

### The bite command

Inside the Flatpak, run it as:

```sh
flatpak run --command=bite io.github.lewisjohnvillamor.BitEverything report ext:pdf
```

An alias makes it shorter:

```sh
alias bite='flatpak run --command=bite io.github.lewisjohnvillamor.BitEverything'
```

It asks the running app's index through the shared socket, or reads the
saved index when the app is closed. A `bite` installed outside Flatpak (from
the .deb, .rpm, AppImage or tarball) also finds the Flatpak's index: it
looks in `~/.var/app/io.github.lewisjohnvillamor.BitEverything/` after its
own folders, and connects to the same socket.

## Known limits in the sandbox

- **The computer's system folders** (`/usr`, `/etc`, `/bin`, `/lib`) are not
  indexed. The sandbox can read them under `/run/host`, but choosing "/"
  deliberately skips `/run/host`, because results there would not match the
  paths on the computer. `/var` and `/tmp` are the sandbox's own and are not
  shown either.
- **Global shortcut** works on X11 sessions only, as outside Flatpak. On
  Wayland, bind a shortcut in the desktop's keyboard settings to
  `flatpak run io.github.lewisjohnvillamor.BitEverything --quick`.
- **Drag and drop** of results is not available: outside Flatpak it uses a
  separate `dragon-drop` program, which the sandbox cannot run.
- **Rename and move to trash** are not available, because the sandbox can only
  read the computer's files. The app says so and leaves the file as it is.
- **Copying files** works on X11. On Wayland it needs the separate `wl-copy`
  program, which the sandbox cannot run. Copying paths and names works on both.
- **Show in folder** without a file manager that offers `FileManager1`
  opens the folder without selecting the item.
- **Launch at sign-in** depends on the desktop's Background portal. The app
  waits for the portal's answer: if the person or the desktop says no, or
  the desktop has no such portal (some window managers), the setting stays
  off and an error is shown. The app can then be added to that desktop's
  startup list by hand with the command above.
- **Older bite or Pro builds** that only know the loopback port cannot reach
  the Flatpak's running index. They read its saved index if they look in
  `~/.var/app`, which only builds from this version on do.

## Submit to Flathub

These steps are for the owner. Flathub's current guide is at
<https://docs.flathub.org/docs/for-app-authors/submission>.

1. Tag the release that contains this Flatpak support (for example
   `v1.0.1`), and let the Release and Flatpak workflows pass.
2. In the manifest, set `tag:` to the new tag and `commit:` to the output
   of `git rev-parse vX.Y.Z^{commit}` for that tag. Both still name
   an older release. Run the linter again: the manifest check should then
   print nothing.
3. Make sure the metainfo has a `<release>` entry for that version.
4. Fork <https://github.com/flathub/flathub>, make a branch from its
   `new-pr` branch, and add the manifest and `cargo-sources.json` at the
   top level. Open a pull request against `new-pr` named
   `Add io.github.lewisjohnvillamor.BitEverything`.
5. Answer the reviewers. Expect questions about `--filesystem=host:ro`:
   the reason is that the app is a whole-disk file name search, as above.
   They may also ask for Linux screenshots (see open questions below).
6. Once merged, Flathub makes a repository
   `flathub/io.github.lewisjohnvillamor.BitEverything` where later updates
   go. The `x-checker-data` entry lets Flathub's checker open update pull
   requests when a new `v*` tag appears; `cargo-sources.json` must still be
   regenerated by hand when `Cargo.lock` changes.
7. The `io.github.lewisjohnvillamor` id is verified on Flathub by signing in
   with the `lewisjohnvillamor` GitHub account, which gives the verified
   badge.

Open questions for the owner:

- The screenshots in the metainfo are the Windows ones from
  `docs/screenshots/`, linked from the `main` branch. Flathub's quality
  guidelines prefer screenshots of the app on Linux, without other
  systems' window frames, and links that do not change (a tag rather than
  `main`).
- Whether choosing "/" should also add `/run/host/usr` and `/run/host/etc`,
  so the computer's system folders can be searched, with results shown
  under `/run/host`. It is left out for now.
