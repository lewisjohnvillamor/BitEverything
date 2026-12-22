# BitEverything 1.0 verification and distribution

[Desktop checks](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49675533736) · [Comparisons](performance-1.0.md)

The Windows runner read the live NTFS journal and file table as an administrator and as a standard user, and compared the file table's view of `System32\drivers` with a normal listing. Explorer accepted the tray icon, and the window successfully hid and restored. [tests/ntfs.rs](../tests/ntfs.rs) checks journal records, a crafted volume, a real NTFS image and thousands of damaged inputs. [tests/persist.rs](../tests/persist.rs) checks restarts after changes made while closed, damaged index files, changed settings and drives that come and go.

Both macOS jobs, Intel and Apple silicon, build and test on their own kind of Mac, launch the packaged app in a temporary home and check the actual quick window width using CoreGraphics. The Linux package was exercised on an isolated X11 display with software rendering. The AccessKit test checks that the icon button has a name and that a selected navigation item exposes its selected state. Narrator, VoiceOver and Orca sessions with users remain unverified.

## Repeat a storage test

Build the independent adapter, then provide existing writable test directories on the intended volumes.

```sh
cargo build --locked --release --no-default-features --example probe
python3 tools/storage.py /mnt/ssd/bench /mnt/hdd/bench
```

The harness creates and removes a fresh temporary fixture per directory, leaving other files untouched. Each iteration waits for full enumeration, checks exact filename hits and measures create and delete convergence with 5 ms polling. Launch includes watcher registration. The fixture is freshly written and filesystem caches remain enabled. Data represents metadata enumeration and updates. For cold disk measurements use a controlled machine with a previously prepared fixture and restart between samples. Record the drive model, filesystem and OS. The virtual test host cannot distinguish physical HDD and SSD behavior.

## Publisher builds

The standard workflows build unsigned Windows packages and ad hoc signed Mac apps. A version tag, or a run of the Release workflow by hand, makes a draft GitHub Release from them, which the owner publishes ([releasing](releasing.md)). For signed builds use a trusted publisher machine with the development tools in the README. Do not place signing keys or account credentials in the repository.

- Windows requires the Windows SDK, Inno Setup 6 and an installed signing certificate with its private key. Set WINDOWS_CERT_SHA1 to the certificate thumbprint and run `./packaging/windows.ps1`. SignTool uses a SHA-256 digest and RFC 3161 timestamp on both the application and installer, then verifies each. Check the Authenticode publisher on a clean machine.
- macOS requires a Developer ID Application identity and a stored notarytool keychain profile. Set APPLE_SIGN_IDENTITY and APPLE_NOTARY_PROFILE, then run `cargo build --locked --release` and `bash packaging/mac.sh` on the target architecture. The script signs with hardened runtime, submits the app to Apple, staples its ticket, packages it and repeats the notarization for the signed DMG. Validate both the app launch and the disk image after downloading to a clean Mac.
- Linux packaging produces a Debian package and tarball from the same executable. Compare the installed binary to the archive and verify the checksums for the exact distribution build.

The identity-backed signing and notarization paths require publisher credentials. Regenerate checksums after signing. Physical storage results, real screen-reader walkthroughs and publisher verification are still pending.
