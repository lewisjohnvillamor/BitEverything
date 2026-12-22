# BitEverything privacy policy

Effective 22 December 2026. Lewis Software Solutions publishes BitEverything. This policy covers the app for computers. The Android app keeps other things and has [a policy of its own](https://biteverything.pages.dev/privacy/android/).

## What the app reads

BitEverything reads the names, sizes and modification dates of files and folders in the locations you choose, so that you can search them. It reads a file's contents only when you ask for a preview of that file, or when a search includes a `content:` term: then it reads regular files under 64 MiB that match the rest of that search, on this computer, and keeps nothing it read. Other programs using the app's shared index may search inside files only when they ask to and, for an assistant through Pro, only when you have allowed it to read files.

## What it keeps

It keeps that index, your locations, exclusions, saved searches and preferences on your computer only, in your user profile's application data and cache folders. Turning off **Keep the index between launches** deletes the saved index. It changes your files only when you ask: to rename one or to move some to the trash. It writes a list of results only where you choose to export one. It does not record what you open, unless you turn on **List what you open first** in Settings. Then it remembers at most 500 files and folders you opened from the app, how often and when, in a file of its own on this computer only, so that they come near the top of later searches, below a name that is exactly what you typed. Other programs that search the index cannot see this. **Forget** clears it, and turning the setting off deletes the file and writes nothing more. Uninstalling the app removes them when Windows installed it from the Microsoft Store.

## What it sends

Nothing. BitEverything has no accounts, analytics, telemetry, advertising or crash reporting, and it makes no connections to the internet or to other computers. It listens only on this computer's own loopback address (127.0.0.1), so that the `bite` command-line tool and BitEverything Pro on the same computer can search its index; nothing outside the computer can reach it. Opening a result hands it to the application your system uses for that kind of file.

## BitEverything Pro

BitEverything Pro, sold separately, lets AI assistants that you connect to it search the folders you allow. What an assistant does with results is governed by that assistant's own policy. Pro checks its license on your computer. If you activate a license online, the licensing service receives the license and a random device identifier, to count the devices it is used on. Purchases are handled by the store you buy from, such as Polar or AppSumo, under their policies.

## Children

The app collects no personal information from anyone.

## Changes and contact

Changes to this policy are published at this address with a new effective date. Questions: open an issue at https://github.com/lewisjohnvillamor/BitEverything/issues.
