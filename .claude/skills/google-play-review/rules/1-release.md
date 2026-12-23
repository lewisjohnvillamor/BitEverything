# 1. Release and technical requirements

## Format
- [ ] New apps are published as an [Android App Bundle](https://developer.android.com/guide/app-bundle).
- [ ] Every ABI folder in the bundle has **all** the native libraries the app loads. A library that ships more ABIs than the app does gives those devices an app that crashes at start. Fix with `ndk.abiFilters`.
- [ ] `splits.abi` is off for bundle builds. With resource shrinking it fails with "Multiple shrunk-resources files".
- [ ] Release build: not debuggable, not test-only, signed with the upload key, `versionCode` higher than the last.

## Target API ([rule](https://support.google.com/googleplay/android-developer/answer/11926878))
Since 31 August 2026 new apps and updates must target:

| Phones, tablets | Wear OS, Automotive | TV, XR |
|---|---|---|
| 36 | 35 | 34 |

Phone apps already on Play need 35 to stay visible to new users on newer Android versions.

## 16 KB pages ([rule](https://developer.android.com/guide/practices/page-sizes))
Apps targeting 35 or higher must support 16 KB pages on 64-bit devices. From 1 February 2027 updates that do not are refused. Every LOAD segment of each `arm64-v8a` and `x86_64` library needs an alignment of at least `0x4000`. Third-party libraries count.

## Product requirements from 15 February 2027 ([rule](https://support.google.com/googleplay/android-developer/answer/18852573))
- **Memory**: the daily 90th percentile of anonymous RSS and swap stays under the limits. For apps, foreground / background: 2 / 1 GB on 4 GB phones, 2.25 / 1.25 GB on 6 GB, 2.25 / 1.5 GB on 8 GB. Bitmaps kept out of view: 200 MB in services and background, 400 MB cached. Games have higher memory limits.
- **DEX**: apps over 10 MB of DEX (games over 50 MB) need at least 25% optimised, shrunk and obfuscated. Turn on R8.

Only Android vitals has these numbers. A local measurement is a hint.

## Sign-in restore from April 2027 ([rule](https://support.google.com/googleplay/android-developer/answer/17492799))
Phone and tablet apps with sign-in must restore it on a new phone with no tap, through Restore Credentials. Games are out for now. So are apps without sign-in.

## Quality ([policy](https://support.google.com/googleplay/android-developer/answer/9898783))
- [ ] It installs, opens and responds, also with permissions refused and without a network.
- [ ] Crash rate under 1.09% and ANR rate under 0.47% overall, 8% on any one phone model.
- [ ] It does more than show a web page, a text or a PDF.
- [ ] No self-update, and no DEX, JAR or `.so` loaded from outside Play ([policy](https://support.google.com/googleplay/android-developer/answer/9888379)). JavaScript in a WebView or interpreter is allowed, if what it does keeps to the policies.
- [ ] No WebView with a JavaScript interface that opens untrusted pages.

## Account and testing
- [ ] Personal accounts made after 13 November 2023: a closed test with at least 12 testers, opted in for 14 days running, before asking for production ([rule](https://support.google.com/googleplay/android-developer/answer/14151465)).
- [ ] Finance, health, VPN and government apps need an **organisation** account ([rule](https://support.google.com/googleplay/android-developer/answer/10788890)).
- [ ] The package name is registered for [developer verification](https://developer.android.com/developer-verification). It already applies to installs from participating stores in Brazil, Indonesia, Singapore and Thailand, and goes worldwide in 2027. Play registers most apps by itself.
- [ ] Reviewers get a working login, and whatever else they need to see everything.
