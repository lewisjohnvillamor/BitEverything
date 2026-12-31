# Releasing

A release is built by [.github/workflows/release.yml](../.github/workflows/release.yml). It runs the same [Desktop builds](../.github/workflows/desktop.yml) workflow as every pull request, so the release files are the ones that passed those tests. It then creates a draft GitHub Release. Drafts are not public until you publish them.

## Cut a release

1. Set the new version everywhere it is kept. `packaging/linux.sh`, which Desktop builds runs, stops when one of the last three was forgotten.
   - `Cargo.toml` (for example `version = "1.0.2"`). Then run `cargo build` so `Cargo.lock` matches. Set the same version for `biteverything` in `android/core/Cargo.lock`, which the Android build needs.
   - `packaging/linux/changelog`: an entry at the top. Its bullet points become the release notes.
   - `packaging/linux/io.github.lewisjohnvillamor.BitEverything.metainfo.xml`: a `<release>` at the top of the list, with the day and a sentence or two. Linux app stores show it.
   - `site/src/config.ts`: `APP_VERSION`, which the website shows.

   If `docs/privacy.md` changed since the last release, set its **Effective** date to the day of the release. For 1.3.1 it did not. Nothing checks this.
2. Commit and push to `main`.
3. Run [Desktop builds](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/desktop.yml) by hand on that commit with **pictures** ticked, and wait for it to pass. The Release workflow does not test reading the words in pictures, on Windows, on macOS or from inside the Store package. Run [Flatpak](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/flatpak.yml) and [AUR packages](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/aur.yml) by hand on the same commit too. The Release workflow does not wait for either.
4. Tag that commit and push the tag:

   ```sh
   git tag v1.0.2
   git push origin v1.0.2
   ```

   Or, without a terminal: open **Actions**, choose **Release**, press **Run workflow** on `main` and enter the tag, such as `v1.0.2`. When the tag does not exist yet, the workflow makes it on the commit it runs from, and only if `Cargo.toml` there has that version.

5. Wait for the **Release** workflow. It stops if the tag is not `v` plus the version in `Cargo.toml`.
6. Open [Releases](https://github.com/lewisjohnvillamor/BitEverything/releases), check the draft's notes and files, then press **Publish release**.
7. [Publish the website](#publish-the-website), and only then send the update to the Store ([store-updates.md](store-updates.md)). The Store links to the privacy policy on the website, so the new one has to be there first.

To build a draft again for a tag that already exists, run the **Release** workflow by hand and enter the tag. It replaces the files of a draft but never changes a published release. For new files after publishing, bump the version and tag again.

A version with a suffix, such as `1.1.0-beta.1`, is marked as a pre-release.

## Publish the website

The [Website](../.github/workflows/site.yml) workflow publishes the site only when the repository secret `CLOUDFLARE_API_TOKEN` is set. Without it the run is green all the same, but only builds the site, and says so in a notice. Then publish by hand from the release commit, with a token that may edit Cloudflare Pages and Workers KV Storage:

```sh
cd site
npm ci
PUBLIC_SITE_URL=https://biteverything.pages.dev PUBLIC_RELEASED=1 npm run build
CLOUDFLARE_API_TOKEN=... CLOUDFLARE_ACCOUNT_ID=... node scripts/publish-kv.mjs
```

- `PUBLIC_RELEASED=1` links the download buttons to the files of the latest release. Leave it out while no release is published on GitHub. For the workflow it is a repository variable.
- Give the build the other `PUBLIC_` values too, if they are set for the live site ([site/README.md](../site/README.md)). Without them it uses its defaults.

Then look at the live site: the [download page](https://biteverything.pages.dev/download/) shows the new version, and the [privacy policy](https://biteverything.pages.dev/privacy/) its new date.

With the first release on GitHub, also change the start of **Download** in `README.md`, which says that there is none yet.

## What the release holds

Each file is attached twice: once with the version in its name, and once under a stable name that stays the same in every release. `SHA256SUMS.txt` lists the checksums of all of them.

For a stable version the release also holds `aur-biteverything-bin.tar.gz` and `aur-biteverything.tar.gz`: the AUR packages with this version and its checksums, ready to push ([distribution.md](distribution.md)).

The Microsoft Store packages (`.msix`, `.msixupload`) are never attached. They ship only through the Store. To update the Store after publishing a release, see [store-updates.md](store-updates.md).

| Download | Stable name | Versioned name |
| --- | --- | --- |
| Windows installer, x64 | `BitEverything-windows-x64-setup.exe` | `BitEverything-X.Y.Z-Windows-x64-Setup.exe` |
| Windows installer, ARM64 | `BitEverything-windows-arm64-setup.exe` | `BitEverything-X.Y.Z-Windows-arm64-Setup.exe` |
| Windows portable, x64 | `BitEverything-windows-x64.zip` | `BitEverything-X.Y.Z-Windows-x64.zip` |
| Windows portable, ARM64 | `BitEverything-windows-arm64.zip` | `BitEverything-X.Y.Z-Windows-arm64.zip` |
| macOS, Apple silicon | `BitEverything-macos-arm64.dmg` | `BitEverything-X.Y.Z-macOS-arm64.dmg` |
| macOS, Intel | `BitEverything-macos-x64.dmg` | `BitEverything-X.Y.Z-macOS-x86_64.dmg` |
| macOS app as ZIP, Apple silicon | `BitEverything-macos-arm64.zip` | `BitEverything-X.Y.Z-macOS-arm64.zip` |
| macOS app as ZIP, Intel | `BitEverything-macos-x64.zip` | `BitEverything-X.Y.Z-macOS-x86_64.zip` |
| Linux AppImage, x64 | `BitEverything-linux-x86_64.AppImage` | `BitEverything-X.Y.Z-x86_64.AppImage` |
| Linux AppImage, ARM64 | `BitEverything-linux-aarch64.AppImage` | `BitEverything-X.Y.Z-aarch64.AppImage` |
| Debian and Ubuntu, x64 | `BitEverything-linux-amd64.deb` | `BitEverything-X.Y.Z-amd64.deb` |
| Debian and Ubuntu, ARM64 | `BitEverything-linux-arm64.deb` | `BitEverything-X.Y.Z-arm64.deb` |
| Fedora and other RPM systems, x64 | `BitEverything-linux-x86_64.rpm` | `BitEverything-X.Y.Z-x86_64.rpm` |
| Fedora and other RPM systems, ARM64 | `BitEverything-linux-aarch64.rpm` | `BitEverything-X.Y.Z-aarch64.rpm` |
| Linux tarball, x64 | `BitEverything-linux-amd64.tar.gz` | `BitEverything-X.Y.Z-linux-amd64.tar.gz` |
| Linux tarball, ARM64 | `BitEverything-linux-arm64.tar.gz` | `BitEverything-X.Y.Z-linux-arm64.tar.gz` |

Stable names are `BitEverything-<system>-<arch>` in lower case. Windows and macOS use `x64` and `arm64`. Linux uses the word each format's own tools use: `amd64` and `arm64` for `.deb` and the tarball, `x86_64` and `aarch64` for `.rpm` and the AppImage.

## Links that never change

This address always serves the file from the newest published release:

```
https://github.com/lewisjohnvillamor/BitEverything/releases/latest/download/<stable name>
```

For example, `https://github.com/lewisjohnvillamor/BitEverything/releases/latest/download/BitEverything-windows-x64-setup.exe`. Drafts and pre-releases are skipped, so these links work only once a release is published.

## Flatpak

A version tag also runs the Flatpak workflow, which builds the Flathub manifest from the tag and keeps `.flatpak` bundles as workflow artifacts. They are not attached to the release. Flathub builds its own copy once the app is listed there; see [flatpak.md](flatpak.md).

## Signing

Windows files are not code-signed yet. Mac files are signed and notarized only when the Apple secrets exist; the release workflow passes them to the build. See [signing.md](signing.md).
