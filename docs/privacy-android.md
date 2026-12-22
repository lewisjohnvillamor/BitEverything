# BitEverything for Android privacy policy

Effective 22 December 2026. Lewis Software Solutions publishes BitEverything. This policy covers the Android app, `io.github.lewisjohnvillamor.biteverything`.

## In short

BitEverything finds files on your phone. It collects nothing and sends nothing: Android gives an app the internet only if it asks for it, and this one does not.

## What the app reads

- **Names, sizes and dates** of the files and folders in your phone's shared storage and on memory cards, so that you can search them. This is why it asks for “All files access”. It works while the app is open, and while the phone charges if you turned on text in images.
- **The text inside documents**, such as PDF, Word and Excel files, from the first time you search inside files or turn on text in images.
- **The words in images and scanned PDFs**, only if you turn this on. They are recognised on the phone.

It cannot open the private storage of other apps.

## What it keeps on the phone

- The list of names, sizes and dates.
- The text of the documents, images and scanned pages it read.
- Up to 500 files and folders you opened from the app, how often and when, so that they come first in later searches.
- Your settings, such as whether to include hidden files.

All this is in the app's private storage, which Android closes to other apps. The app does not encrypt it further. The list, the texts and what you opened are left out of Android's backups.

Files you put in the trash stay in a hidden folder named `.BitEverything` in shared storage, where other apps with access to your files can read them, until you delete them.

## What it sends or shares

Nothing by itself. There are no accounts, ads, analytics or crash reports, and we receive none of your data. The text recognition is Google's ML Kit; it runs inside the app, and the parts that would report its use to Google are taken out.

A file leaves the app only when you open it, share it or export a list of results, and then goes to the app or place you choose. What happens there is up to that app's own policy.

If you install the app from Google Play, Google handles that under its own policy, and may show us statistics and crash reports from people who agreed to share them with developers.

## Changes to your files

The app moves, copies, renames or deletes a file only when you tell it to.

## How to delete what it keeps

- **Text in images and scans:** turn the feature off. The saved words are deleted at once.
- **Everything:** open Android's Settings, then Apps, BitEverything, Storage, and clear the storage, or uninstall the app.
- **The trash:** empty it in the app before you uninstall. It is in shared storage, so it stays otherwise.

There is no time limit on what is kept. The saved text of a file you deleted can stay until the app next tidies up or you clear its storage.

## Children

The app is not made for children in particular. It collects no personal information from anyone.

## Changes and contact

Changes to this policy are published at https://biteverything.pages.dev/privacy/android/ with a new effective date. For questions about privacy, open an issue at https://github.com/lewisjohnvillamor/BitEverything/issues. Issues are public, so leave out anything personal.
