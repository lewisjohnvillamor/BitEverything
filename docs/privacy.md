# BitEverything privacy policy

Effective 27 December 2026. Lewis Software Solutions publishes BitEverything. This policy covers the app for computers. The Android app keeps other things and has [a policy of its own](https://biteverything.pages.dev/privacy/android/).

## What the app reads

BitEverything reads the names, sizes and modification dates of files and folders in the locations you choose, so that you can search them. It reads a file's contents only when you ask for a preview of that file, when a search includes a `content:` term, when you look for duplicates, or when you turn on **Inside files** or **Read words in pictures**, which are both off at first. A preview is shown and not saved. This all happens on this computer.

With a `content:` term it reads regular files under 64 MiB that match the rest of that search, documents such as PDF and Word files and saved mail among them, and keeps nothing it read.

While **Find duplicates** is open it reads files that have the same size as another in the place you chose, to compare them, and keeps nothing it read. Files kept only in the cloud are not downloaded for it.

While **Inside files** at the foot of the window is on, every search for plain words also reads documents, text and code under 32 MiB in the locations you chose, apart from hidden folders and those where programs keep their files. It keeps nothing it read. The app remembers only that the switch is on.

If you turn on **Read words in pictures** in Settings, the app also reads the pictures in the folders you pick for that, once each and in the background, and recognises the words in them with what is built into Windows or macOS, or with the tesseract program on Linux. On Windows and macOS, pictures kept only in the cloud are not downloaded for it.

Other programs using the app's shared index may search inside files only when they ask to and, for an assistant through Pro, only when you have allowed it to read files.

## What it keeps

It keeps that index, your locations, exclusions, saved searches, recent searches and preferences on your computer, in your user profile's application data and cache folders. The app sends them nowhere. On Windows, the locations, exclusions, preferences and saved searches are in `%APPDATA%`, a folder that a work or school network may be set up to copy between its own computers. The index, recent searches and the other files named below are not in it. Turning off **Keep the index between launches** deletes the saved index, and `bite` then saves none either. It changes your files only when you ask: to rename one or to move some to the trash. It writes a list of results only where you choose to export one. It does not record what you open, unless you turn on **List what you open first** in Settings. Then it remembers at most 500 files and folders you opened from the app, how often and when, in a file of its own on this computer only, in your local application data on Windows, so that they come near the top of later searches, below a name that is exactly what you typed. Other programs that search the index cannot see this. **Forget** clears it, and turning the setting off deletes the file and writes nothing more. To offer you that setting, the app counts the first five times you open a file or folder. It keeps the number, without which or when, and drops it once you have answered or it has asked for the last time.

For each folder a saved or recent search is limited to, it also keeps where the folder is, the numbers the system gives it and its drive, and when it was made, to know it again after it was renamed or moved. Where a drive cannot tell folders apart for certain, as most USB sticks cannot, it keeps nothing of this. It is in the file `places.json` on this computer only, in your local application data on Windows and beside your settings on macOS and Linux, and what it has of a folder is deleted once no saved or recent search is limited to that folder.

It keeps your last 5 searches so that you can go back to them: the words you typed, with the kind of file, the folder and the sort order you had chosen, and nothing of what was found or when. A search is kept once you did something with a result of it, or once its words stood there for 3 seconds with results. If you only type on after that, the shorter words are taken out again. This is on at first. The list is in the file `recent.json` on this computer only, in your local application data on Windows and beside your settings on macOS and Linux, where only your user account can read it. It is not encrypted, so programs you run and administrators of the computer can read it. `bite` and other programs that search the index are not given it. **Clear all** in the list below the empty search box deletes the file, the cross beside a search takes that one off, and turning **Recent searches** off in Settings deletes the file and writes nothing more. What `places.json` has of their folders goes with them, unless a saved search is limited to the same folder. If the app cannot read whether this was on, it adds none until you turn it on again. Those from before stay in the file until then, and saving Settings with it off deletes them.

If you turn on **Read words in pictures**, the app keeps the words it recognised, with where each picture is, in a file of its own on this computer only. It keeps no copy of a picture. Screenshots can show passwords, card numbers, messages and other private things, and then those words are in this file too. The file is not encrypted. Your user account can read it, and so can programs you run and administrators of the computer. Words from pictures on another drive are kept on this computer as well. Other programs that search the index cannot search these words. Deleting a picture deletes its words a few minutes later, or a few minutes after the app next starts. Taking a folder off the list, **Forget**, and turning the setting off delete them at once. Turning off **Keep the index between launches** does not. If the app cannot read its own preferences, it reads no pictures and deletes no words until you choose again.

Uninstalling the app removes all of this when Windows installed it from the Microsoft Store. The Windows installer's uninstall removes the index, the words from pictures, the list of what you opened, your recent searches and `places.json`, and leaves your settings and saved searches. Other ways of removing the app leave all of it behind. Choose **Forget** and turn **Recent searches** and the settings above off first, or delete these folders afterwards:

- Windows: `%LOCALAPPDATA%\BitEverything` and `%APPDATA%\BitEverything`
- macOS: `~/Library/Caches/com.BitEverything.BitEverything` and `~/Library/Application Support/com.BitEverything.BitEverything`
- Linux: `~/.cache/biteverything` and `~/.config/biteverything`
- Linux, from a Flatpak: `~/.var/app/io.github.lewisjohnvillamor.BitEverything`

## What it sends

Nothing. BitEverything has no accounts, analytics, telemetry, advertising or crash reporting, and it makes no connections to the internet or to other computers. It listens only on this computer's own loopback address (127.0.0.1), so that the `bite` command-line tool and BitEverything Pro on the same computer can search its index; nothing outside the computer can reach it. Opening a result hands it to the application your system uses for that kind of file.

## BitEverything Pro

BitEverything Pro, sold separately, lets AI assistants that you connect to it search the folders you allow. What an assistant does with results is governed by that assistant's own policy. Pro checks its license on your computer. If you activate a license online, the licensing service receives the license and a random device identifier, to count the devices it is used on. Purchases are handled by the store you buy from, such as Polar or AppSumo, under their policies.

## Children

The app collects no personal information from anyone.

## Changes and contact

Changes to this policy are published at this address with a new effective date. Questions: open an issue at https://github.com/lewisjohnvillamor/BitEverything/issues.
