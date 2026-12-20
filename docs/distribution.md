# Getting the free app into Linux app stores

Every Linux channel for BitEverything, in the order worth doing them. Nothing here has been submitted yet: each channel needs an account or a review that only the owner can do.

| Order | Channel | Effort | Reach | Ready in this repo |
| --- | --- | --- | --- | --- |
| 1 | GitHub Release | 10 minutes per release | Everyone who downloads by hand; prerequisite for the rest | Yes ([releasing.md](releasing.md)) |
| 2 | Flathub | A day, then a review of days to weeks | Every major distribution; GNOME Software and KDE Discover | Separate Flatpak work ([flatpak.md](flatpak.md), added by the Flatpak branch) |
| 3 | AUR | An hour once, then copy and push per release | Arch, Manjaro, EndeavourOS, CachyOS | Yes (`packaging/aur/`) |
| 4 | Snap Store | A day, plus a confinement review | Ubuntu App Center (formerly Ubuntu Software), Snap users | No |
| 5 | Homebrew on Linux, Nix | Hours each, reviewed by volunteers | Developers | No |
| 6 | Own signed APT and DNF repositories | A day to set up, then automatic | Ubuntu, Debian, Fedora users who want `apt upgrade` updates | No |
| 7 | Official Debian, Ubuntu and Fedora repositories | Months | Default package managers | No |

## 1. Publish a GitHub Release first

Most channels download the files of a published release, and a draft is invisible to them.

1. Follow [releasing.md](releasing.md): bump the version, tag `vX.Y.Z`, push the tag.
2. When the **Release** workflow finishes, open the draft under Releases, check it, and press **Publish release**.

The release also carries `aur-biteverything-bin.tar.gz` and `aur-biteverything.tar.gz` for step 3 (stable versions only).

## 2. Flathub

Flathub is the main Linux app store. Apps on it appear in GNOME Software and KDE Discover on most distributions with Flatpak enabled. The Flatpak manifest, its build check and the sandbox permissions are described in [flatpak.md](flatpak.md); that work is separate from this guide.

1. Build and run the manifest locally as flatpak.md describes, and run the Flathub linter (`flatpak-builder-lint`) on the manifest and the build.
2. Fork [flathub/flathub](https://github.com/flathub/flathub) and clone the `new-pr` branch: `git clone --branch=new-pr git@github.com:<your username>/flathub.git`.
3. Add `io.github.lewisjohnvillamor.BitEverything.yml` (the manifest) and any files it needs, on a branch from `new-pr`.
4. Open the pull request against the `new-pr` base branch, not `master`, using the web interface, and fill in the template.
5. In the pull request, explain every permission. A file search app needs to read the whole home folder and other drives (for example `--filesystem=host:ro`); reviewers question broad filesystem access, so say why search needs it and that the app makes no network connections.
6. Answer review comments. Reviewers are volunteers, so this can take days or weeks. A test build is started by commenting `bot, build`.
7. After merge, Flathub creates a repository `flathub/io.github.lewisjohnvillamor.BitEverything` for future updates. The first build is usually published within 1 to 2 hours and shows on the website within a few hours.
8. Verification: after merge you get collaborator access to the app repository (ask in an issue if the invite is missing). Sign in to flathub.org with the GitHub account `lewisjohnvillamor`, open **Developer Portal**, the app, then **Verification**. An `io.github.<user>` app id is verified by that GitHub login. Verified apps get a check mark.

One risk: Flathub's requirements say "system utilities which are generally used on host will not be accepted". A file search app is a desktop app rather than a system utility, but be ready to make that case.

## 3. AUR (Arch User Repository)

Two packages are prepared in `packaging/aur/`:

- `biteverything-bin` installs the prebuilt release tarball (x86_64 and aarch64). Fast to install; start with this one.
- `biteverything` builds from the release tag with cargo, following the Arch Rust package guidelines.

The **AUR packages** workflow checks both on every pull request that touches `packaging/aur/`: namcap, `.SRCINFO` against `makepkg --printsrcinfo`, a full build and install of the source package, and of the prebuilt package once a published release exists.

First time:

1. Create an account at [aur.archlinux.org](https://aur.archlinux.org/register).
2. Make an SSH key for it: `ssh-keygen -f ~/.ssh/aur`, then paste `~/.ssh/aur.pub` into **My Account > SSH Public Key**.
3. Tell SSH to use it, in `~/.ssh/config`:

   ```
   Host aur.archlinux.org
     IdentityFile ~/.ssh/aur
     User aur
   ```

4. Download `aur-biteverything-bin.tar.gz` and `aur-biteverything.tar.gz` from the published release into `~/Downloads` and extract them there. Each holds a folder with `PKGBUILD` and `.SRCINFO`.
5. Clone the empty AUR package, copy the two files in and push:

   ```sh
   mkdir -p ~/aur && cd ~/aur
   git -c init.defaultBranch=master clone ssh://aur@aur.archlinux.org/biteverything-bin.git
   cd biteverything-bin
   cp ~/Downloads/biteverything-bin/PKGBUILD ~/Downloads/biteverything-bin/.SRCINFO .
   git add PKGBUILD .SRCINFO
   git commit -m "Upload 1.0.2"
   git push
   ```

   Repeat with `biteverything` for the source package. The AUR accepts pushes only to `master`, and every commit must contain `.SRCINFO`. The AUR submission guidelines also encourage a `LICENSE` file (0BSD is suggested) in each AUR repository; add one with the first commit if you like.

On each release: download the two `aur-*.tar.gz` files from the new release, copy `PKGBUILD` and `.SRCINFO` over the ones in each clone, commit and push. No Arch system is needed: the release workflow already set the version and the sha256 sums, and `.SRCINFO` matches the PKGBUILD. To write them by hand instead, run `bash packaging/aur/update.sh VERSION SHA_X86_64 SHA_AARCH64 SHA_SOURCE OUT_DIR`.

To change anything else in a PKGBUILD (dependencies, files), edit it in `packaging/aur/`, run `makepkg --printsrcinfo > .SRCINFO` in that folder on Arch (or copy the diff the **AUR packages** workflow prints), and bump `pkgrel` if the version stays the same.

The source package's checksum is of the archive GitHub serves for the tag. GitHub keeps those archives stable, but if one ever changes, `makepkg` fails with a checksum error: run `updpkgsums` and push with `pkgrel` raised.

## 4. Snap Store (not prepared yet)

A `snapcraft.yaml` would need:

- `base: core24`, the prebuilt binaries or a Rust build part, the `gnome` extension (or the `desktop` interfaces by hand) for OpenGL, X11 and Wayland, and the `.desktop` file and icon.
- Strict confinement with the `home` interface (auto-connected on traditional distributions; reads non-hidden files in the home folder only, so hidden folders such as `~/.config` are not searched) and `removable-media` for `/media`, `/run/media` and `/mnt` (not auto-connected: users run `snap connect biteverything:removable-media`, or the owner asks for auto-connection on the Snapcraft forum). Other drives would need `system-files`, which also needs a forum request.
- Classic confinement (no sandbox) would let it read everything, but it is granted only for listed categories such as IDEs, compilers and shells. A file search app is not among them, so expect it to be refused.

Steps once written: register the name with `snapcraft register biteverything` (needs an Ubuntu One account), `snapcraft` to build, `snapcraft upload --release=stable`. Check the current Snapcraft docs before relying on these details.

## 5. Homebrew on Linux and Nix

- **Homebrew:** a formula in homebrew-core must build from source and pass its tests on macOS and Linux, and core prefers the command line part of a program with an optional window: a formula would ship `bite`, with the app as a cask on macOS. Core also expects some popularity. Until then, a tap of your own works: a repository `lewisjohnvillamor/homebrew-tap` with `Formula/biteverything.rb`, installed with `brew install lewisjohnvillamor/tap/biteverything`. Check the current Homebrew acceptance rules (docs.brew.sh, Acceptable Formulae) before relying on this.
- **Nix:** a pull request to [NixOS/nixpkgs](https://github.com/NixOS/nixpkgs) adding `pkgs/by-name/bi/biteverything/package.nix` with `rustPlatform.buildRustPackage` (it needs a `cargoHash`, and the runtime libraries wrapped for OpenGL and X11), plus the owner added to `maintainers`. Reviews can take weeks. Check the nixpkgs contributing guide before relying on this.

## 6 and 7. Debian, Ubuntu and Fedora repositories

Getting into the official Debian, Ubuntu or Fedora archives is a later, slow step:

- Debian builds Rust programs only from crates that are themselves packaged in Debian (with `debcargo`). Every dependency in `Cargo.lock` that is missing (eframe, egui and their dependencies are many crates) must be packaged and reviewed first, or the program waits until they are.
- Fedora prefers packaged crates, but its Rust Packaging Guidelines let an application vendor its dependencies (`rust2rpm` has a vendor mode, and the bundled crates and their licenses are declared with `%cargo_vendor_manifest`). So the egui crates do not all have to be packaged first, though the package still goes through a review. Check the current Fedora Rust guidelines before relying on this.
- Debian needs a Debian Developer to sponsor the upload, and Ubuntu takes the package from Debian. Fedora needs a package review and a sponsor to join the packager group.
- Even then, stable releases ship the version that was current when they froze.

The realistic alternative is the owner's own signed repositories, so users get updates with `apt upgrade` and `dnf upgrade`:

- **Signing key:** a GPG key made once for the repository. The private key is kept only as a GitHub Actions secret (with its passphrase in another secret) and never committed. The public key is published at a fixed address.
- **APT:** a `dists/stable/` tree with `Packages`, `Release` and a signed `InRelease`, made in CI with `apt-ftparchive` or `reprepro` from the released `.deb` files. Users add the key to `/etc/apt/keyrings/` and a `sources` entry with `signed-by=`.
- **DNF:** the `.rpm` files signed with `rpm --addsign`, metadata from `createrepo_c` with `repomd.xml` signed, and a `.repo` file users drop into `/etc/yum.repos.d/`.
- **Hosting:** GitHub Pages (a separate repository or branch, under its size limits) or Cloudflare R2 (no charge for downloads, a small free storage tier). A release workflow step would rebuild the metadata and upload it.

None of this is prepared yet. It needs the GPG key and a decision on hosting first. Check current GitHub Pages and R2 limits before relying on this.
