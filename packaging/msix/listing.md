# Microsoft Store listing (en-US)

Paste into Partner Center, Store listings. Screenshots: run the *Store screenshots* workflow (.github/workflows/screenshots.yml); it captures the app on Windows at 1600 × 900 in light and dark, ready to upload in numbered order.

**Product name:** BitEverything

**Short description (up to 100 characters):**
Find any file on your PC by the part of its name you remember. Results as you type, all offline.

**Description:**
BitEverything finds files and folders by name as you type, across every drive you choose.

• Results appear with every keystroke, across millions of files.
• Opens with the index it saved last time and catches up from the NTFS change journal, so it is ready to search again soon after it starts.
• Add whole drives with one click, so C:, D: and external drives are searched together.
• Filter by type, extension, size and date: ext:pdf, size:>10mb, date:7d, -word to exclude.
• Patterns with regex:, and text inside files with content: or the Inside files switch, which is off at first.
• Screenshots, scans and photos by the words in them, in the folders you pick in Settings. Windows' own text recognition reads them on your PC, and the words are saved there until you choose Forget.
• Quick search from anywhere with Ctrl + Shift + Space.
• A low-memory mode for indexes of tens of millions of files.
• Light and dark themes in the Windows 11 style, keyboard first, with its own memory and processor use shown as it runs.
• No account, no telemetry, no internet connections. Names, sizes, dates and the words read in pictures stay on your computer.
• Open source under the MIT license.

**Features (up to 20):**
Search as you type · Search several drives at once · Index saved between launches · NTFS change journal tracking · Type, size and date filters · Regular expressions · Search inside files · Find pictures by the words in them · Low-memory mode · Quick search shortcut · Saved searches · Dark mode · No account or telemetry · Open source

**Search terms (up to 7, no prices, no other brands):** file search · find files · file finder · desktop search · search files by name · regex file search · search inside files

**Category:** Utilities & tools · **Subcategory:** File managers

**Privacy policy URL:** https://github.com/lewisjohnvillamor/BitEverything/blob/main/docs/privacy.md

**Website:** https://github.com/lewisjohnvillamor/BitEverything

**Support contact:** https://github.com/lewisjohnvillamor/BitEverything/issues

**Pricing:** Free, with no purchases inside the app. BitEverything Pro is a separate product sold outside the Store and is not offered, linked or unlocked inside this package.

**Age rating questionnaire:** no user-generated content, no communication between users, no purchases inside the app, no location data.

**Notes for certification:**
BitEverything is a full-trust desktop app (runFullTrust) because it lists folders the user chooses anywhere on their drives, including other drives, and follows the NTFS change journal to keep its index current. It runs as the signed-in user and never asks for administrator rights. It makes no internet connections; it listens only on 127.0.0.1, for the bite command-line tool in the same package.
To test: start the app and wait for the counter in the status bar to finish, then type part of any file name. Settings (bottom left) adds folders or whole drives. Ctrl + Shift + Space opens a quick search window from any app (the shortcut can be changed or cleared in Settings). Closing the window keeps the app in the notification area; right-click its icon and choose Quit to exit. Launch at sign-in is off by default and is turned on only in Windows Settings › Apps › Startup. A search such as content:invoice ext:txt reads matching text files on this computer only, on request. So does the Inside files switch in the footer, off at first. Read words in pictures in Settings, also off at first, asks before it is turned on and then reads the pictures in the folders the user picks, on this computer only.

**Submission options, restricted capability justification (runFullTrust):**
The app is a desktop (Win32) file search tool. It needs full trust to list the folders and drives the user adds, to read the NTFS change journal of those drives so the index stays current, and to register a global keyboard shortcut and a notification-area icon. It does not elevate, install drivers or services, or change system settings.
