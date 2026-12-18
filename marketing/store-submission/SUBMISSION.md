# Microsoft Store submission: BitEverything

A checklist for the first Partner Center submission of BitEverything as an MSIX app. It follows the order of the submission pages: Pricing and availability, Properties, Age ratings, Packages, Store listings, Submission options. Every value to type is in a file in this folder. Where this list says what Partner Center requires, the source is Microsoft Learn, *Publish your MSIX app* pages, read on 18 December 2026 (links at the end).

## Product identity (Partner Center, Product management, Product identity)

| Field | Value | In the package? |
| --- | --- | --- |
| Package/Identity/Name | `LewisSoftwareSolutions.BitEverything` | Yes, matches |
| Package/Identity/Publisher | `CN=E16D5EE4-AF4F-4DC4-B312-F27852D941B1` | Yes, matches |
| Package/Properties/PublisherDisplayName | `Lewis Software Solutions` | Yes, matches |
| Package Family Name | `LewisSoftwareSolutions.BitEverything_nbhgq1k6a8ygp` | Derived from Name and Publisher |
| Store ID | `9PL00NB221S7` | Not in the package |

Manifest values are case-sensitive and must match exactly.

## Blockers and open items before you press Submit

1. **The website does not answer.** On 18 December 2026 `https://biteverything.pages.dev/`, `/privacy/` and `/terms/` all returned HTTP 522 (Cloudflare could not reach the site), while other `*.pages.dev` sites loaded. The Website workflow (`.github/workflows/site.yml`) is still an uncommitted file in this checkout. The privacy policy URL must work when certification checks it. Either publish the site first, or use the same policy from the repository instead: `https://github.com/lewisjohnvillamor/BitEverything/blob/main/docs/privacy.md` (also enter that in the certification notes, which mention the site URL).
2. **Trailer not ready.** The tour video is being regenerated (see `trailer/README.md`). The trailer is optional; submit without it or add it before submitting. Its thumbnail must be a 1920 x 1080 **PNG** (the existing poster is a JPG).
3. **App Certification Kit not run yet.** Run the *Store certification check* workflow (`.github/workflows/store-check.yml`, added in this change, not yet committed) and fix anything it reports as FAILED.
4. **Promotional screenshots carry marketing text.** Microsoft's screenshot guidance says not to add logos, icons or marketing messages. The `screenshots/promo/` set has headlines, a footer URL, and figures (2.46 M files, ~130 MB, reopens in 0.6 s) that come from the whole-volume head-to-head, which read each file table **as an administrator**; the Store copy runs without administrator rights. The plain captures in `screenshots/plain/` avoid both issues. Choose one set (see Store listings).
5. **The settings screenshot shows a control the Store copy does not have** (the Launch at sign-in toggle). Recapture it from the installed package or upload four screenshots (see Store listings, Screenshots).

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
| Privacy policy: does the app access, collect or transmit personal information? | **No.** It reads file names, sizes and dates in folders the user chooses, keeps them on the PC and sends nothing (docs/privacy.md). Partner Center may still mark it Yes because of the capabilities in the package; enter the URL either way. |
| Privacy policy URL | `privacy-policy-url.txt`: `https://github.com/lewisjohnvillamor/BitEverything/blob/main/docs/privacy.md` (see Blocker 1; fallback `https://github.com/lewisjohnvillamor/BitEverything/blob/main/docs/privacy.md`). |
| Website | `https://biteverything.pages.dev` (optional; leave empty, or use `https://github.com/lewisjohnvillamor/BitEverything`, until the site answers). |
| Support contact info | `https://github.com/lewisjohnvillamor/BitEverything/issues` |
| Phone number and address | Required for business/company accounts (and needed for the France market). Enter Lewis Software Solutions' own details; they are not shown on the listing. Not in this repository. |
| Display mode | Leave all unchecked. |
| Product declarations | See below. |
| System requirements | Leave empty. Nothing beyond what the package declares (Windows 10 version 1809, build 17763, or later, x64) is needed; Store download eligibility already follows the package. |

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

Upload **`BitEverything-1.0.1.0-x64.msixupload`** (from the latest *Desktop builds* run, or from `package/` here, or from the Store certification check run). Microsoft recommends the `.msixupload` over a bare `.msix` for Windows 10 and later.

- **Device family availability:** the package targets only `Windows.Desktop`, so only **Windows 10/11 Desktop** is offered. Keep "let Microsoft make the app available to any future Windows 10/11 device families" at its default.
- **Signing:** upload it unsigned, as built. The Store re-signs MSIX packages with a Microsoft certificate after certification; no code signing certificate is needed. (`msix.ps1 -Test` signs only a local test copy.)
- **Version rule:** the version comes from `Cargo.toml` plus `.0` (`msix.ps1`). The fourth part is reserved for the Store and **must be 0**; the others must be 0 to 65535, and the first cannot be 0. Each later update must have a **higher** version than the published package so customers are offered it (the Store always serves the highest applicable version). Bump `version` in `Cargo.toml` before every new submission.
- **Windows App Certification Kit:** run `.github/workflows/store-check.yml` before submitting (Blocker 3).

### Package verification (done 18 December 2026)

Source: *Desktop builds* run [50241364593](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50241364593) on `main`, the latest successful run, built from commit **`1cb102bd4459015aeea1010c94df07fac90d1391`** ("Add a 40-second tour video of the app to the website, the README and the marketing folder", 2026-12-18), artifact `BitEverything-Windows-X64`. Extracted into `package/` (ignored by git): the `.msixupload`, the `.msix` inside it (`package/upload/`), and its contents (`package/msix/`).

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
| StartupTask | `TaskId="BitEverythingAtSignIn" Enabled="false" DisplayName="BitEverything"` | OK, off until the user turns it on |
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
| Description | `listing/en-us/description.txt` | 1,693 | 10,000, plain text, no URLs |
| What's new in this version | `listing/en-us/whats-new.txt` | 37 | 1,500. **Leave blank on this first submission**, as Microsoft advises; use the file's text, or real release notes, from the first update. |
| Product features | `listing/en-us/features.txt`, one line per feature, no bullets | 16 features, longest 74 | 20 features, 200 each |
| Short description (Supplemental fields) | `listing/en-us/short-description.txt` | 93 | 1,000 (only the first 270 show in some views; kept under 100 as planned) |
| Keywords (formerly Search terms) | `listing/en-us/search-terms.txt`, one per box | 7 terms, longest 20, 18 words in all | 7 terms, 40 each, 21 words in all; no prices, no other brands |
| Copyright and trademark info | `listing/en-us/copyright.txt` | 31 | 200 |
| Additional license terms | `listing/en-us/additional-license-terms.txt` (a single URL, shown as a link to the MIT license) | 68 | 10,000, or one URL |
| Developed by | `listing/en-us/developed-by.txt` | 24 | 255 |
| Short title, Sort title, Voice title, Additional system requirements | Leave empty | | 50 / 255 / 255 / 11 items |

Feature lengths: 58, 31, 74, 42, 51, 25, 42, 51, 61, 14, 38, 45, 38, 48, 48, 42.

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

Both sets meet the size rule. Option B is the safer choice for certification (Blocker 4).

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

- **Trailer** (optional): `trailer/tour-1080.mp4` when ready. MP4 (H.264) or MOV, 1920 x 1080, under 2 GB, 60 seconds or less recommended; a 1920 x 1080 PNG thumbnail and a title up to 255 characters are required (suggested title: "BitEverything tour"). No age rating in the video.
- **16:9 Super hero art** (recommended): `logos/super-hero-art-16x9-1920x1080.png` or `-3840x2160.png`. No text and no app UI, as Microsoft requires.
- Xbox and Holographic images: not applicable (Desktop only).

## 6. Submission options

| Field | Enter |
| --- | --- |
| Publishing hold options | Default (publish as soon as it passes certification), or **Don't publish this submission until I select Publish now** to launch on a chosen day. |
| Notes for certification | `certification-notes.txt` (1,831 characters). If the site is still down, change the privacy URL in its last line. |
| Restricted capabilities: runFullTrust | `runfulltrust-justification.txt` (1,166 characters). |
| Submission notification audience | Optional. |

Then, on the app overview page, **Submit for certification**.

## What certification commonly rejects, and where this package stands

- **Privacy policy URL that does not load** when the package's capabilities can reach personal data: currently failing (Blocker 1).
- **Restricted capability without a clear reason**: runFullTrust is explained (`runfulltrust-justification.txt`); an unconvincing reason fails certification.
- **App Certification Kit failures**: wrong image sizes or missing images, debug builds, UAC/elevation requests, mixed architectures, drivers or services in the registry, private keys (`.pfx`) in the package. Package checks above pass; the kit run is pending (Blocker 3).
- **Listing that does not match the app**, or claims the app cannot meet: the Store copy cannot read the file table without administrator rights, so that is not claimed in the text; see Blocker 4 about the figures on the promo screenshots.
- **Incomplete or crashing app, or features testers cannot reach**: the notes give step-by-step instructions; `msix.ps1 -Test` already starts the packaged app and `bite` in CI. On a machine without OpenGL the window cannot show (msix.ps1 checks this against the unpackaged exe).
- **Purchases outside Store commerce or links to them**: none in the app; Pro is neither sold nor mentioned in the package or listing.
- **Version not higher than the last published package** on updates, or a non-zero fourth part.
- **Requests for administrator rights or changes to startup without consent**: none; the StartupTask is disabled by default.

## Not verified

- IARC questionnaire wording (shown only in Partner Center).
- That Partner Center accepts this `.msixupload`, which `msix.ps1` makes by zipping the `.msix` (no `.appxsym`); it is uploaded only on submission.
- The exact XML layout of the kit's report, which the summary step in `store-check.yml` parses (`REPORT@OVERALL_RESULT`, `REQUIREMENT@TITLE`, `TEST@NAME`, `RESULT`); if it differs the step still saves the raw XML and says no tests were found.
- That the App Certification Kit runs on a GitHub-hosted runner at all: Microsoft says the command line must run elevated (the runner is) and "within the context of an active user session", not Session 0. If the run hangs or reports that it cannot launch the app, run the same two `appcert.exe` commands on a Windows PC instead.
- That the App Certification Kit is installed on GitHub's `windows-latest` image; the workflow stops with a clear message if `appcert.exe` is missing.

## Sources (Microsoft Learn, Publish your MSIX app)

- Create an app submission: https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/create-app-submission
- Pricing and availability: https://learn.microsoft.com/windows/apps/publish/publish-your-app/msix/price-and-availability
- Properties, categories, support info, product declarations, system requirements: `.../msix/enter-app-properties`, `.../msix/categories-and-subcategories`, `.../msix/support-info`, `.../msix/product-declarations`, `.../msix/system-requirements`
- Age ratings: `.../msix/age-ratings`
- Packages and version numbering, Store signing: `.../msix/upload-app-packages`, `.../msix/app-package-requirements`
- Store listing fields, keywords and other fields, images and trailers: `.../msix/add-and-edit-store-listing-info`, `.../msix/add-additional-information`, `.../msix/screenshots-and-images`
- Submission options and restricted capabilities: `.../msix/manage-submission-options`
- Windows App Certification Kit command line and Desktop Bridge tests: https://learn.microsoft.com/windows/uwp/debug-test-perf/windows-app-certification-kit, https://learn.microsoft.com/windows/uwp/debug-test-perf/windows-desktop-bridge-app-tests
