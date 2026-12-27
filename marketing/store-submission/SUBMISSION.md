# Microsoft Store submission: BitEverything

A checklist for the first Partner Center submission of BitEverything as an MSIX app. It follows the order of the submission pages: Pricing and availability, Properties, Age ratings, Packages, Store listings, Submission options. Every value to type is in a file in this folder. Where this list says what Partner Center requires, the source is Microsoft Learn, *Publish your MSIX app* pages, read on 18 December 2026 (links at the end).

## Sending 1.3.0

This is an update with new texts, so send it by hand and not with the *Store update* workflow, which changes only the package and What's new. First publish the website, so that the privacy policy there is the new one ([docs/releasing.md](../../docs/releasing.md)). Then open BitEverything in Partner Center and choose **Start update**. The rest of this page describes the first submission and still holds for the fields not named here.

What was tested on ARM: workflows build, install and test the ARM64 package on Windows 11 for ARM, on a machine without a graphics driver. Nobody has seen the window on a real ARM laptop. The *Store certification check* also runs the Windows App Certification Kit on ARM64, but there a missing report is only a warning, so read its summary.

1. **Packages:** upload `BitEverything-1.3.0.0.msixupload` from the *Store certification check* run on the release commit (artifact `BitEverything-Store-upload`), and remove the old x64 package. This one file holds a bundle with the packages for x64 and ARM64, and the table there has to show both. Microsoft does not allow going back: once a bundle was published, every later submission has to hold one, and a single `.msix` is refused ([why a bundle](../../docs/store-updates.md#one-upload-for-x64-and-arm64)). Leave "Make this update mandatory" and gradual rollout unticked.
2. **Store listing:** paste `description.txt`, `whats-new.txt` and `features.txt`. What's new also tells what 1.1.1 and 1.2.0 brought, as the Store had 1.1.0 until then. The screenshots are `1` to `4` and `6-disk-usage-light.png` in `screenshots/plain/`. Upload them if the live page has others. They were taken with 1.1.1 and show nothing that is new in 1.3.
3. **Additional testing information:** paste `certification-notes.txt`. It now says where the last 5 searches are, what the preview shows, that there are two packages, and what a PC with an ARM processor needs for the window.
4. The privacy policy address, the age rating and the reason for full trust stay as they are.
5. Press **Submit for certification**.

## Product identity (Partner Center, Product management, Product identity)

| Field | Value | In the package? |
| --- | --- | --- |
| Package/Identity/Name | `LewisSoftwareSolutions.BitEverything` | Yes, matches |
| Package/Identity/Publisher | `CN=E16D5EE4-AF4F-4DC4-B312-F27852D941B1` | Yes, matches |
| Package/Properties/PublisherDisplayName | `Lewis Software Solutions` | Yes, matches |
| Package Family Name | `LewisSoftwareSolutions.BitEverything_nbhgq1k6a8ygp` | Derived from Name and Publisher |
| Store ID | `9PL00NB221S7` | Not in the package |

Manifest values are case-sensitive and must match exactly.

## Open items before you press Submit

1. **Privacy policy URL.** The kit uses `https://biteverything.pages.dev/privacy/`, which is live. `https://github.com/lewisjohnvillamor/BitEverything/blob/main/docs/privacy.md` carries the same policy and works as a fallback.
2. **Choose the screenshot set.** Upload the plain captures in `screenshots/plain/` (recommended: Microsoft's guidance is no logos or marketing text in screenshots). Leave out `5-settings-light.png`, whose Launch at sign-in switch belongs to the installer copy; the Store copy points to Windows Settings there. The promo tiles are for the website and social posts.
3. **Company details.** Partner Center asks company accounts for a contact phone number and address; they are not in this repository.
4. **What's new.** Leave it empty on the first submission.
5. **Upload a fresh package.** The `.msixupload` in `package/` was built from commit `4fd6fec`. The app has changed since (copy pass, fonts, the Linux and macOS work, Unicode name matching). Upload the one from the next *Store certification check* run on `main`, which also reruns the App Certification Kit. The version can stay `1.0.1.0` because nothing has been published yet.

---

## 1. Pricing and availability

| Field | Enter |
| --- | --- |
| Markets | Leave the default: all possible markets. |
| Visibility, Audience | Public audience (default). |
| Discoverability | **Make this product available and discoverable in the Store** (default). |
| Schedule | Leave the default: release as soon as possible, never stop acquisition. |
| Pricing, Base price | **Free**. |
| Free trial | **No free trial** (default). |
| Sale pricing | None. |
| Organizational licensing | Leave the defaults. |

## 2. Properties

| Field | Enter |
| --- | --- |
| Category | **Utilities + tools** |
| Subcategory | **File managers** |
| Secondary category | Leave empty (optional). |
| Privacy policy: does the app access, collect or transmit personal information? | **No.** It reads file names, sizes and dates in folders the user chooses and, only if the user turns that on, the words in pictures. It also keeps the last 5 searches, until the user clears them or turns that off. All of it stays on the PC and nothing is sent. Files it reads to find duplicates are only compared (docs/privacy.md). Partner Center may still mark it Yes because of the capabilities in the package; enter the URL either way. |
| Privacy policy URL | `privacy-policy-url.txt`: `https://biteverything.pages.dev/privacy/` (see Open item 1). |
| Website | `https://biteverything.pages.dev` |
| Support contact info | `https://github.com/lewisjohnvillamor/BitEverything/issues` |
| Phone number and address | Required for business/company accounts (and needed for the France market). Enter Lewis Software Solutions' own details; they are not shown on the listing. Not in this repository. |
| Display mode | Leave all unchecked. |
| Product declarations | See below. |
| System requirements | Leave empty. Nothing beyond what the package declares (Windows 10 version 1809, build 17763, or later, x64 or ARM64) is needed; Store download eligibility already follows the package. |

**Product declarations** (three are checked by default):

| Declaration | Set to | Why |
| --- | --- | --- |
| This product allows users to make purchases, but does not use the Microsoft Store commerce system | **Unchecked** | No purchases of any kind inside the app. |
| This product has been tested to meet accessibility guidelines | **Unchecked** | Not tested with Narrator, Inspect or AccChecker; Microsoft says to check it only after such testing. |
| Customers can install this product to alternate drives or removable storage | Checked (default) | Nothing prevents it. |
| Windows can include this product's data in automatic backups to OneDrive | Checked (default), or uncheck to keep the large index file out of backups | The saved index lives in the user's cache folder. |
| This product supports pen and ink input | Unchecked | |
| This product incorporates generative AI features | **Unchecked** | The app has no AI features. (Pro, which is not in this package, is a separate product.) |

## 3. Age ratings

Answer the IARC questionnaire exactly as in `age-rating.md`: category for utility or productivity apps, **No** to every content question, **No** to every interactive element (users interact, shares location, shares personal information, unrestricted internet, digital purchases). Then **Save and generate**. The exact IARC question wording could not be verified (it is shown only inside Partner Center).

## 4. Packages

For an update, see [Sending 1.3.0](#sending-130). The first submission had one package for x64: **`BitEverything-1.0.1.0-x64.msixupload`** (from the latest *Desktop builds* run, or from `package/` here, or from the Store certification check run). Microsoft recommends the `.msixupload` over a bare `.msix` for Windows 10 and later.

- **Device family availability:** the package targets only `Windows.Desktop`, so only **Windows 10/11 Desktop** is offered. Keep "let Microsoft make the app available to any future Windows 10/11 device families" at its default.
- **Signing:** upload it unsigned, as built. The Store re-signs MSIX packages with a Microsoft certificate after certification; no code signing certificate is needed. (`msix.ps1 -Test` signs only a local test copy.)
- **Version rule:** the version comes from `Cargo.toml` plus `.0` (`msix.ps1`). The fourth part is reserved for the Store and **must be 0**; the others must be 0 to 65535, and the first cannot be 0. Each later update must have a **higher** version than the published package so customers are offered it (the Store always serves the highest applicable version). Bump `version` in `Cargo.toml` before every new submission.
- **Windows App Certification Kit: passed.** The *Store certification check* workflow ran the kit on this package on 18 December 2026 ([run 50256239908](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50256239908), commit `4fd6fec`): **overall PASS**, 22 tests passed, details in `appcert-summary.md`. Two optional tests report FAIL and do not block certification:
  - *Application count*: the package declares two apps, BitEverything and the `bite` command line tool (an app may declare only one alias extension, so `bite` needs its own entry, with no Start menu tile). The Store accepts packages with several apps; Python's Store package, for one, declares an app each for `python`, `pip` and more.
  - *Blocked executables*: `BitEverything.exe` refers to `CreateProcessW` and `ShellExecuteW`, which open the files and folders the user picks, and contains the text `cmd.exe`, which Rust's standard library keeps for running batch files. The app never starts `cmd.exe` itself.

### Package verification (done 18 December 2026)

Source: the *Store certification check* run [50256239908](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50256239908), built from commit **`4fd6fec6a50f13cae043ee4c24271a0bc04f69fe`** (2026-12-18), artifact `BitEverything-Store-upload`: the package the App Certification Kit passed, which `package/` now holds. Since the checks below, the executables gained a manifest declaring per-monitor DPI awareness; identity, version, capabilities and images are unchanged. Extracted into `package/` (ignored by git): the `.msixupload`, the `.msix` inside it (`package/upload/`), and its contents (`package/msix/`).

- `.msixupload` SHA-256 `815479d2b5d17769c6ffb4d98414c49ebb2fb3a494c76539a04ea45d54a4ee90`; it holds one file, `BitEverything-1.0.1.0-x64.msix` (SHA-256 `d62cb21a747343602e5c10c54463f4698144a58bf7bff3b20cac53b3b9fda4a4`), and no `.appxsym` symbols (optional; without them Partner Center shows no crash analytics).
- The `.msix` is unsigned (no `AppxSignature.p7x`), as the Store expects.

| Check | Found | Result |
| --- | --- | --- |
| Identity Name | `LewisSoftwareSolutions.BitEverything` | OK |
| Identity Publisher | `CN=E16D5EE4-AF4F-4DC4-B312-F27852D941B1` | OK |
| Identity Version | `1.0.1.0` (fourth part 0) | OK |
| ProcessorArchitecture | `x64`; both executables are PE32+ x86-64 | OK |
| PublisherDisplayName / DisplayName | `Lewis Software Solutions` / `BitEverything` | OK |
| TargetDeviceFamily | `Windows.Desktop`, MinVersion `10.0.17763.0`, MaxVersionTested `10.0.26100.0` | OK |
| Capabilities | only `rescap:runFullTrust` | OK, needs the justification below |
| StartupTask | `SignIn.exe`, which starts the app in the tray; `TaskId="BitEverythingAtSignIn" Enabled="false" DisplayName="BitEverything"` | OK, off until the user turns it on |
| App execution aliases | `biteverything.exe` (app), `bite.exe` (console, `AppListEntry="none"`) | OK |
| Administrator rights | No `requireAdministrator` manifest in either executable | OK |
| Resources | `resources.pri` and `resources.scale-200.pri` present | OK |

Every image the manifest references exists at the required pixel sizes, as 32-bit PNG, each far below the kit's 204,800-byte limit:

| Image | 100% | 200% | Target sizes (unplated) |
| --- | --- | --- | --- |
| `StoreLogo` | 50 x 50 | 100 x 100 | |
| `Square44x44Logo` | 44 x 44 | 88 x 88 | 16, 24, 32, 48, 256 |
| `Square150x150Logo` | 150 x 150 | 300 x 300 | |
| `Wide310x150Logo` | 310 x 150 | 620 x 300 | |

Cosmetic only: `msix.ps1` replaces every `VERSION` in the manifest, so the comment at the top of the packaged manifest reads "1.0.1.0 is filled in by msix.ps1".

## 5. Store listings (English, en-us)

Microsoft's minimum: a description and one screenshot. Paste each file's whole content. Counts are characters as Partner Center counts them (Unicode characters, no trailing newline).

| Field | File | Count | Limit |
| --- | --- | --- | --- |
| Product name | (choose the reserved name) **BitEverything** | 13 | |
| Description | `listing/en-us/description.txt` | 2,885 | 10,000, plain text, no URLs |
| What's new in this version | `listing/en-us/whats-new.txt` | 1,309 | 1,500 |
| Product features | `listing/en-us/features.txt`, one line per feature, no bullets | 20 features, longest 75 | 20 features, 200 each |
| Short description (Supplemental fields) | `listing/en-us/short-description.txt` | 96 | 1,000 (only the first 270 show in some views; kept under 100 as planned) |
| Keywords (formerly Search terms) | `listing/en-us/search-terms.txt`, one per box | 7 terms, longest 20, 18 words in all | 7 terms, 40 each, 21 words in all; no prices, no other brands |
| Copyright and trademark info | `listing/en-us/copyright.txt` | 31 | 200 |
| Additional license terms | `listing/en-us/additional-license-terms.txt` (a single URL, shown as a link to the MIT license) | 68 | 10,000, or one URL |
| Developed by | `listing/en-us/developed-by.txt` | 24 | 255 |
| Short title, Sort title, Voice title, Additional system requirements | Leave empty | | 50 / 255 / 255 / 11 items |

Feature lengths: 58, 31, 74, 42, 51, 25, 69, 59, 71, 41, 55, 51, 75, 40, 38, 45, 38, 48, 49, 42. All 20 are taken: a new one has to replace one of these.

The listing text does not claim the fast first index from reading the NTFS file table: that needs administrator rights, which the Store copy never has. It also does not mention BitEverything Pro.

### Screenshots (Desktop)

PNG, landscape, at least **1366 x 768** (up to 3840 x 2160), at most 50 MB each; at least 1 and up to 10 for Desktop, four or more recommended. Optional captions up to 200 characters. Upload in this order (drag to reorder after upload):

| # | Option A: `screenshots/promo/` (1920 x 1080) | Option B: `screenshots/plain/` (1600 x 900) |
| --- | --- | --- |
| 1 | `store-1-hero.png` | `1-search-light.png` |
| 2 | `store-2-filters.png` | `2-filters-dark.png` |
| 3 | `store-3-inside.png` | `3-inside-files-light.png` |
| 4 | `store-4-light.png` | `4-pattern-dark.png` |
| 5 | `store-5-settings.png` | `5-settings-light.png` |

Both sets meet the size rule. Option B is the safer choice for certification (Open item 2).

**Settings screenshot does not match the Store copy.** `plain/5-settings-light.png` (and the settings capture in `promo/store-5-settings.png`) were taken from the unpackaged app, which shows a **Launch at sign-in** toggle ("Start in the background when you sign in."). In the Store package that row has no toggle and reads "Turn on BitEverything in Windows Settings › Apps › Startup." (`src/dialogs.rs`, `platform::packaged()`). Recapture that screenshot from the installed MSIX (for example after `msix.ps1 -Test`, before it removes the package), or leave it out and upload four.

### Store logos (`logos/`)

PNG, at most 50 MB. All drawn from `assets/icon.svg` on the brand gradient (#51c5ff, #1887ff, #1456ea) by `packaging/promo/store-logos.py`; the only text is the product name, kept in the top two-thirds, white on blue at 5.1:1 contrast or better (Microsoft asks for 4.5:1).

| Slot | File | Notes |
| --- | --- | --- |
| 1:1 App tile icon (300 x 300) | `app-tile-icon-1x1-300x300.png` | **Upload this one.** Microsoft strongly recommends it for apps; the Store then prefers it over the package's logo. |
| 2:3 Poster art (720 x 1080 or 1440 x 2160) | `poster-art-2x3-720x1080.png` or `poster-art-2x3-1440x2160.png` | Optional for apps: Microsoft says it is the main logo for games and "does not apply to apps"; required only on Xbox. |
| 1:1 Box art (1080 x 1080 or 2160 x 2160) | `box-art-1x1-1080x1080.png` or `box-art-1x1-2160x2160.png` | Same as poster art. |

Optionally tick "only use images I upload" for Windows 10/11, so the Store does not use the package logos.

### Trailers and additional assets

- **Trailer** (optional): `trailer/tour-1080.mp4` (47 seconds, with music) and its thumbnail `trailer/tour-thumbnail-1080.png`. MP4 (H.264) or MOV, 1920 x 1080, under 2 GB, 60 seconds or less recommended; a 1920 x 1080 PNG thumbnail and a title up to 255 characters are required (suggested title: "BitEverything tour"). No age rating in the video.
- **16:9 Super hero art** (recommended): `logos/super-hero-art-16x9-1920x1080.png` or `-3840x2160.png`. No text and no app UI, as Microsoft requires.
- Xbox and Holographic images: not applicable (Desktop only).

## 6. Submission options

| Field | Enter |
| --- | --- |
| Publishing hold options | Default (publish as soon as it passes certification), or **Don't publish this submission until I select Publish now** to launch on a chosen day. |
| Notes for certification | `certification-notes.txt` (1,979 characters; keep it under 2,000, the limit Microsoft gives for this field of MSI and EXE apps), on the Additional Testing Information page. |
| Restricted capabilities: runFullTrust | `runfulltrust-justification.txt` (489 characters; the box holds 500). |
| Submission notification audience | Optional. |

Then, on the app overview page, **Submit for certification**.

## What certification commonly rejects, and where this package stands

- **Privacy policy URL that does not load**: the site URL loads (see Open item 1).
- **Restricted capability without a clear reason**: runFullTrust is explained (`runfulltrust-justification.txt`); an unconvincing reason fails certification.
- **App Certification Kit failures**: wrong image sizes or missing images, debug builds, UAC/elevation requests, mixed architectures, drivers or services in the registry, private keys (`.pfx`) in the package. The kit passes (see Packages).
- **Listing that does not match the app**, or claims the app cannot meet: the Store copy cannot read the file table without administrator rights, so that is not claimed in the text; upload the plain screenshots (Open item 2).
- **Incomplete or crashing app, or features testers cannot reach**: the notes give step-by-step instructions; `msix.ps1 -Test` already starts the packaged app and `bite` in CI. On a machine without OpenGL the window cannot show (msix.ps1 checks this against the unpackaged exe).
- **Purchases outside Store commerce or links to them**: none in the app; Pro is neither sold nor mentioned in the package or listing.
- **Version not higher than the last published package** on updates, or a non-zero fourth part.
- **Requests for administrator rights or changes to startup without consent**: none; the StartupTask is disabled by default.

## Not verified

- IARC questionnaire wording (shown only in Partner Center).
- That Partner Center accepts the `.msixupload` with a bundle for x64 and ARM64, which `msix-bundle.ps1` makes by zipping the `.msixbundle` (no `.appxsym`). 1.3.0 is the first version with one.
- The window on a real PC with an ARM processor.

## Sources (Microsoft Learn, Publish your MSIX app)

- Create an app submission: https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/create-app-submission
- Pricing and availability: https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/price-and-availability
- Properties, categories, support info, product declarations, system requirements: `.../msix/enter-app-properties`, `.../msix/categories-and-subcategories`, `.../msix/support-info`, `.../msix/product-declarations`, `.../msix/system-requirements`
- Age ratings: `.../msix/age-ratings`
- Packages and version numbering, Store signing: `.../msix/upload-app-packages`, `.../msix/app-package-requirements`
- Store listing fields, keywords and other fields, images and trailers: `.../msix/add-and-edit-store-listing-info`, `.../msix/add-additional-information`, `.../msix/screenshots-and-images`
- Submission options and restricted capabilities: `.../msix/manage-submission-options`
- Windows App Certification Kit command line and Desktop Bridge tests: https://learn.microsoft.com/windows/uwp/debug-test-perf/windows-app-certification-kit, https://learn.microsoft.com/windows/uwp/debug-test-perf/windows-desktop-bridge-app-tests
