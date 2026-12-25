# BitEverything for Android

Early version (0.5.2). The desktop app's search engine, unchanged in how it searches, behind a small native Android screen. Android 8.0 and newer, on arm64, 32-bit ARM and x86_64.

- `core/` is the engine as a library. `session.rs` runs the index and the searches, `documents.rs` reads PDF and Office files, `texts.rs` keeps the text of documents and images, `files.rs` renames, moves, copies and deletes, `bridge.rs` is the JNI side. `rename.rs` and `export.rs` are the desktop app's own.
- `app/` is the app, in plain Java. Its one library is Google's ML Kit text recognition, used only for text in images.

Results stay in Rust and the list reads only the rows on screen. When the app leaves the screen, indexing stops and the index is saved. Unless reading images is turned on, nothing runs in the background. On return the saved index is searchable at once and is checked against the disk.

The app needs "All files access" (`MANAGE_EXTERNAL_STORAGE`), which Google Play reviews separately. It has no internet permission. Android lets no app read `Android/data` and `Android/obb` of other apps, so files there are not found.

## Inside files

**Names / Inside files** under the search box switches what is searched. Inside files:

- Text files up to 64 MB are read while you search, for the exact phrase, from two letters on. Media and archives are skipped by their extension.
- **Documents** up to 64 MB are read once, and again when they change: PDF, Word (`docx`, `docm`, `dotx`, `doc`), Excel (`xlsx`, `xlsm`, `xls`), PowerPoint (`pptx`, `pptm`, `ppsx`, `ppt`), OpenDocument (`odt`, `ods`, `odp`), EPUB and RTF. Reading starts with the first search inside files and goes on while the app is open, so early results can be incomplete; the app says how far it is. Up to 4 MB of text is kept of each. Not read: documents behind a password, scanned pages unless text in images is on, and formulas and dates in sheets, which are kept as numbers. All but PDF is read by the desktop's own reader. Kinds only the desktop lists, such as saved mail (`eml`, `msg`), iWork files and templates, are read while you search.
- Filters work beside the words, as on the desktop: `rent ext:pdf date:thisyear`, `!ext:txt`, `size:`, `path:`, `regex:` on the name.
- **Text in images** is off until turned on. Then each JPEG, PNG, WebP, HEIC, AVIF, BMP or GIF of 4 KB or more is read once, and again when it changes. "Read now" works while the app is open; otherwise a job looks for new images about once an hour, only while charging. A search finds images with every word in them, in any order.
- **Scanned PDFs** come with it. Pages with next to no text of their own are drawn by Android's `PdfRenderer` and read like images: the first 20 of each PDF, newest first, then the rest, up to 1,000 of one. Each page is kept by itself, so a long scan goes on where it stopped, and a search needs every word on the same page. PDFs over 64 MB are read this way too, whether scanned or not. A page that takes the app down three times has its PDF left alone.

ML Kit runs on the phone with its Latin-script model inside the APK. It is free but not open source. It also asks for network access to send Google usage reports; the manifest takes out those permissions and the services that would send them. The text found is saved unencrypted in the app's private storage, out of backups, and deleted when the feature is turned off. The text of documents is saved the same way, and goes with the app's storage. The library adds roughly 14 MB to an APK.

## Files

A long press on a result starts choosing; more taps add to it. What is chosen can be shared, moved, copied, renamed or put in the trash. The menu beside the search box also saves the results as a CSV table, and opens **Storage** (what takes the space, by folder or the largest files) and **Trash**.

- Nothing is written over. What is moved, copied or put back beside something of the same name gets a number, as in `note (2).txt`; a rename to a taken name is refused. Android's shared storage cannot check and move in one step, so another app creating the same name in that very moment is not guarded against.
- The trash is the hidden folder `.BitEverything/trash` at the top of each storage. It is this app's own, not the one of Files or a gallery. What is in it keeps taking space until it is deleted there, is not found by searches, and survives uninstalling the app.
- A copy is made out of sight and put in place once it is whole. A move to another storage is such a copy, after which the first one goes to the trash.
- `Android`, `Android/data`, `Android/obb` and `Android/media` cannot be moved, renamed or deleted.
- Up to Android 10 the app asks for leave to change files at the first such action, and Android lets it change nothing on a memory card.

## Privacy

The [policy](../docs/privacy-android.md) is one file, packed into the app and shown on the website. The app opens it from the menu and from the screen that asks for access. Keep it true: change it together with what the app reads, keeps or sends.

## Build

Needs Rust with the three Android targets, JDK 17 or newer, and the Android SDK with NDK 28.2.13676358.

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
./gradlew assembleRelease                    # unsigned, one APK per processor
./gradlew assembleDebug -Pabis=arm64-v8a     # for one phone
cd core && cargo test                        # the session, without a phone
```

PDF text comes from [pdf-extract](https://crates.io/crates/pdf-extract) (MIT). Against `pdftotext` on eight public PDFs (papers, tax forms, standards), it found 93.5% to 100% of the words.

## Measured

Engine only, on a 4-core x86 Linux machine with a warm disk cache, 22 December 2026. Not a phone: expect a phone to be slower, above all on the first index, which Android's shared storage layer slows down.

| | 100,000 files | 500,000 files |
| --- | ---: | ---: |
| First index | 0.06 s | 0.33 s |
| Relaunch until searchable | 9 ms | 38 ms |
| Search (median, 5 queries) | 0.3 to 1.8 ms | 0.5 to 3.6 ms |
| SQLite `LIKE '%word%'`, the kind of query Android's MediaStore runs | 10 to 11 ms | 51 to 53 ms |
| Engine's own memory | 13 MB | 42 MB |

The SQLite row is a table like MediaStore's, not MediaStore itself. No comparison with other apps has been made.

To compare with the real MediaStore and with walking the folders on a phone, install the debug build, give it access, and:

```sh
adb shell am start -n io.github.lewisjohnvillamor.biteverything/.BenchActivity -e queries invoice,img_00,a
adb logcat -s BiteBench
```

Wait until Android has finished its own media scan, or it finds less than there is.

## Google Play

```
gradle bundleRelease
python3 ../.claude/skills/google-play-review/scripts/check_build.py --project . --artifact app/build/outputs/bundle/release/app-release.aab
```

The bundle still has to be signed. The second line looks for what Google Play would refuse; the rules are in `.claude/skills/google-play-review`, which Claude Code also uses when asked to review the app for Google Play.
