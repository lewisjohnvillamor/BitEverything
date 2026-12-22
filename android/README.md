# BitEverything for Android

Early version (0.1.0). The desktop app's search engine, unchanged in how it searches, behind a small native Android screen. Android 8.0 and newer, on arm64, 32-bit ARM and x86_64.

- `core/` is the engine as a library. `session.rs` runs the index and the searches, `bridge.rs` is the JNI side.
- `app/` is the app, in plain Java with no libraries.

Results stay in Rust and the list reads only the rows on screen. When the app leaves the screen, indexing stops and the index is saved, so it takes no power in the background. On return the saved index is searchable at once and is checked against the disk.

The app needs "All files access" (`MANAGE_EXTERNAL_STORAGE`), which Google Play reviews separately. It has no internet permission. Android lets no app read `Android/data` and `Android/obb` of other apps, so files there are not found.

## Build

Needs Rust with the three Android targets, JDK 17 or newer, and the Android SDK with NDK 28.2.13676358.

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
./gradlew assembleRelease                    # unsigned, one APK per processor
./gradlew assembleDebug -Pabis=arm64-v8a     # for one phone
cd core && cargo test                        # the session, without a phone
```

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
