# The desktop app

![Dark theme with saved queries](dark.png)

Settings offers an opt-in for sign-in startup and a switch, on by default, to keep the index between launches. The index holds plaintext filenames, parent folders, sizes and timestamps in `index.bin` in the user cache directory under BitEverything, a folder the index itself never lists. The app creates it private on Unix. Turn the switch off and save to delete the file.

The index file is versioned and checksummed, written beside the old copy and swapped in, so a crash leaves the previous one. At launch its folders are shown at once and then brought up to date: on NTFS from the change journal, with or without administrator rights, and elsewhere by comparing each folder's change time in the order the folders lie on the disk. It is written when the first scan settles, when a new journal position is proven, every thirty minutes otherwise, and once more on exit. Refresh discards it and reads everything again, but not the pictures. The app never creates a journal, requests elevation or installs a service. Started as administrator it reads an NTFS volume's file table directly. [How startup works and what it was measured against](startup.md).

Linux registers inotify watches per directory, macOS uses the system watcher, and Windows, where no change journal can be read, reports changes per location. Changes are gathered for 125 ms and taken in together. When reports are dropped, every folder is compared with the disk in the background, at [a pace that keeps it cheap](startup.md).

Linux counts inotify watches per user against `fs.inotify.max_user_watches`, and every program the user runs shares that count. BitEverything takes at most half of it, so other programs keep the rest. When there are more folders than that, the locations, the home folder and the folders nearest them get watches first, across every location whichever drive it is on, and among folders at the same depth the most recently changed win. Every folder without a watch is checked on a timer: about once a minute the app compares its change time with the one it holds and reads it again if they differ, spreading each pass over about 30 seconds so it costs little processor time. New, renamed and deleted files there show up within about a minute. A change to a file's size or date inside such a folder does not change the folder's time, so it shows up at the next launch or Refresh. The footer then says how many folders are checked each minute. Hovering over it shows a command that raises the limit to 524288, or to twice the current limit when that is higher, and clicking copies it:

```
echo fs.inotify.max_user_watches=524288 | sudo tee /etc/sysctl.d/90-biteverything.conf && sudo sysctl --system
```

The app never changes the setting itself. It reads the limit again every 20 seconds and takes watches for the waiting folders on its next pass, so a raised limit needs no restart. For testing, `BIT_WATCHES` sets the most watches the app takes and `BIT_SWEEP` sets the time between passes in seconds.

Settings also leaves names out of the index. Under **Excluded names**, `node_modules` leaves out every file and folder with that name and all it holds, `*.tmp` every name that ends so, `target/debug` a debug right inside a target, `src/**/gen` a gen anywhere below a src, and `build/` folders only. Case does not matter. **Developer clutter** adds a set of such names at once: package folders, version control data, caches and build output. A folder you add as a location is always indexed, whatever its name, unless it lies inside another location and is left out there. The patterns are kept in settings.json beside the excluded folders and hold for the first scan, the NTFS file table, the change journal and live changes alike. A pattern you add applies to the saved index as soon as you save. When you remove one, every folder is read again to find what it left out, while search goes on with what was there.

settings.json, preferences.json, searches.json and recent.json are flushed to the disk before they take the place of the old ones. If one cannot be opened at the start, the app tries again for half a second. If it is damaged, each value that can still be read is kept, the damaged file is copied beside it with `.bad` after its name, as in `settings.json.bad`, and a message says so. A file that could not be opened and can be read again later is not written over: start the app again to use it. Picture folders and the words read from pictures stay when the locations were lost. Settings asks about a picture folder that is in no location before it lets go of it.

`bite` lists close matches, and those of a search with its typing mistakes put right, only in a terminal. When its output goes to a script or a file it writes nothing there, says on stderr that there are close matches and exits with 1. With `--json` it prints its usual object with a `total` of 0 and no `hits`, in a terminal too. A search that ran out of time exits with 2.

The size of a folder is that of every indexed file beneath it. It is added up from the index after the index loads, on a thread of its own, and follows every change after that. The disk is not read for it. While the very first scan runs folders show no size, because half a sum would mislead, and a folder that is not indexed never shows one. Sorting by size places folders among files by that total. `size:` compares it with `folder:` or when Folders is chosen at the side, and only files otherwise. With *Use less memory* on, nothing is added up until something needs it, such as sorting by size or Disk usage, because that reads the whole mapped index once. [What it costs](performance-1.0.md#folder-sizes).

**Disk usage** at the side, in a folder's menu or on Ctrl U (Cmd U on a Mac) shows what takes the space in a folder, or in every location. Areas lie in proportion to size and take the color of the kind of file that fills most of them. Click a folder to go in, a step of the path to go back, and right-click for the actions a result has, all but renaming. Their keys work here too. The arrow keys move, Enter goes in or opens, Backspace goes up and Esc closes. The bar above shows the size by kind, and a click on a kind lists its files by size. The biggest files at any depth stand beside the map in a wide enough window. Excluded and unreadable folders are not counted. Sizes are the lengths of files, so hard links count once for each name, and compressed, sparse and online-only files can take less on disk.

Search recognizes size in bytes, KB, MB, GB or TB with powers of 1024. Use < or > for strict inequalities, <= and >= to include the limit, and 1mb..5mb for a range. A plain word like today still matches filenames. `file:` and `folder:` pick one kind, `a|b` finds either and `!word` leaves out. A word with a slash in it is looked for in the whole path, so a pasted path finds the file, or the folder and what is in it. A filter that cannot be understood finds nothing, and the line under the search box says why. Date filters use local time where available.

When a search finds nothing, not even close matches, words with typing mistakes are changed to the nearest words in the names of your files and folders, and the results are those of the changed search. A single word can be the starts of words by chance, as `strign` is of stripIgnoredCharacters, so there the changed search is shown unless the close matches are more. A line above them says what was typed and what is shown. The search box and a saved search keep what you typed. A long search is cut in that line to where it was changed, and pointing at it shows all of it. One letter may be missing, too many or wrong, or two next to each other swapped. In a word of 10 letters or more that can happen twice, as long as the first letter is right. In a word of four letters the first has to be right too, and none may be wrong. Shorter words, numbers, words in quotes or with `*` or `?`, words left out and the filters other than `path:` stay as typed, and searches with `content:` or `|` are not changed at all. Chinese, Japanese and Korean words are not either. A word that some name has, or begins a word with, counts as right. Words in a name are told apart by anything but a letter and by capitals, as in InvoiceList, and an s at the end may be missing, so `invocie` finds invoices too. Of other longer words the beginning is not compared. A search with more than 12 such words is not changed.

The folders a file is in count as well, where the search looks at paths. Of several words some can be in the path, so `atals readme` shows what `atlas readme` finds in the folder Atlas. The text after `path:`, a word with a slash in it such as `atals/readme`, and what stands before the last slash of a pattern, as in `atals/*.md`, are put right too, each part of the path by one folder. A single word finds a folder by its name, but not what is in it. If a search has more than 12 such words with those of its paths, or more than 64 words and numbers in all, only the ones outside paths are changed. In the folder chosen with Search in this folder, only what is found there counts.

Of several words the one with the fewest mistakes is taken, then one with the same first letter, then one that needs no word from the folder's path, then one that names have without an added s, then the one that finds the most with the rest of the search.

### Previews

Press Space after selecting with arrows or clicking a result. F3 works while typing. macOS uses Quick Look. Windows and Linux show the following in the app:

- **Pictures**, the right way up. On Windows these are the kinds that Windows itself can read: JPEG, PNG, GIF, BMP, TIFF, icons in their largest size, and WebP, HEIC, AVIF and raw photos where their extension from the Microsoft Store is installed. On Linux they are JPEG, PNG and BMP. Files over 100 MB or 110 megapixels are left out.
- **PDF, Word, Excel, PowerPoint, OpenDocument, EPUB, RTF and mail** as the text in them, up to 16 KiB and without pictures or layout. A mail begins with who it is from and to, its subject and its date. One saved by Outlook (`.msg`) shows these without the date, in the order the file has them. A scanned PDF has no text to show, and neither have Pages, Numbers and Keynote files.
- **Anything else** as text, up to 16 KiB, or its size where it is no text.

Left and Right go to the file before and after, also when the one on show has left the list. Up and Down do so too for a picture, and scroll text. Files that are only online are not read, as that would download them. A picture is unpacked by a second process of the app, which gets the bytes and never a path, may take 1 GB of memory and 20 seconds, and ends with that picture. The app keeps only the picture as large as it is shown, until the preview closes. While a drive does not answer, at most two files on it are waited for, and the preview shows the one you went to last once it does.

### Dragging, sign-in and closing

Drag a row from the full table to another program on Windows or macOS; if it is one of several selected rows, all of them go. On Linux install the optional dragon-drop helper for a drag source window. The Wayland command starts a new process. Windows sign-in starts in the tray when available, also for the copy from the Microsoft Store. Linux and macOS start with `--background`: on X11 the window stays hidden, and on Wayland and macOS it starts minimized, while the index builds. The global shortcut, a second launch or the macOS Dock icon shows it. macOS calls the setting Open at login and refuses it while the app runs from its disk image or a translocated copy, since that path is gone at the next login. Disable sign-in launch before relocating a portable build.

On Linux under X11, closing the window hides it and the app keeps running while a global shortcut is registered, so the shortcut or a second launch brings it back. If the shortcut is empty or failed to register, closing quits. On Wayland the app cannot register a global shortcut, so closing quits there too. When Launch at sign-in is on, each launch brings an autostart entry from an older version up to date, so it starts in the background. Ctrl Q quits, and Settings can make closing quit instead. On Windows closing the window hides it to the tray, which a notice says the first time. The shortcut, the tray icon or a second launch brings it back. Ctrl Q or the tray icon's menu quits, and Settings can make closing quit there too. On macOS closing the window quits. The window's Wayland app ID is `biteverything`, matching `packaging/biteverything.desktop`.

### The list before you type

With nothing typed the newest files come first. Browsers and other programs change their own files all day, so that list leaves out the folders where they keep them, such as `AppData` and `Windows` on Windows, `Library` on a Mac, folders whose names start with a dot, `node_modules` and caches. These are the same folders whose files come last in a search. While only such files change, the rows stay where they are.

- The footer says so beside the count: programs' files left out until you type. Quick search says it at its foot.
- The first letter typed searches everything, those folders too.
- A chosen folder or location, and any order but Newest first, list everything as well. A chosen kind, such as Images, does not.
- A location you added yourself is listed even if it lies in such a place, for example `AppData\Roaming\Notes`. Caches and the like inside it are still left out.
- If there would be nothing else to list, everything is listed.
- The count beside the heading, Select all and Export go by what is listed. The count in the footer is that of the whole index. After a change to files left out it is brought up to date when the window is next painted, half a minute later at most.

**Leave out programs' files until you type** in Settings is on at first. Turn it off to list all files again. An older version of the app ignores it. The `bite` command and other programs that ask the index are not affected.

### Searching in one folder

**Search in this folder**, in the menu of a single folder in the results or in Disk usage, limits the search to that folder and all beneath it. It clears the words and the kind and puts the cursor in the search box. From quick search it opens the full window. A label above the results shows the folder's name, and its whole path when you point at it. Click the label to search everywhere again. Quick search opened from the full window keeps the kind and the folder or location, and names them under its search box, as in *Only Images Reports*. Click one there to take it off, or go to it with Tab and press Enter. Opened with the shortcut, quick search looks for everything everywhere.

Refresh keeps the folder. When you take its location off in Settings, everything is searched again and a message says so. When the folder itself cannot be searched, the page says why and offers **Search everywhere**:

- It was deleted, moved to another drive or to the trash, or left out of the index. If it comes back under the same name, it is searched again. One that was renamed or moved is followed, as told below.
- Its drive is not connected, or its whole location was moved or is empty. The search goes on by itself once it is back.
- It is a link or cannot be read, is excluded, or is in none of your search locations.

### Folders that are renamed or moved

A search limited to a folder goes with that folder when it, or one it is in, gets another name or another place on the same drive. That holds for the search on screen and for saved and recent searches. A name given in the app is followed at once. One given outside it is followed while the app runs, or at the next start for a saved or recent search, once the index has the folder in its new place. A message says so. While Disk usage is open no folder is looked for. Each drive is asked by itself, so one that does not answer holds up only its own folders.

The app goes by the number the system gives each folder and by when the folder was made, never by its name. So it does not follow a folder:

- to another drive, as that makes a copy and deletes the folder, or out of your search locations
- into the trash. It counts as deleted there, and is found again once it is put back.
- on FAT and exFAT, which most USB sticks have, and on network and other drives that do not number their folders for good or do not say when one was made. There a folder with another name is said to be gone.
- whose old name another folder has by now. The search stays with the name.
- while its drive is not connected. The search waits for the drive.

A saved or recent search has to have been in the list while the app had its folder in the index, so that the folder is known. On Linux and macOS a drive can get another number after a restart, and what was renamed while the app did not run is then not followed.

### Saved searches

**Save search** at the side or Ctrl D (Cmd D on a Mac) saves the words with the kind, the folder or location and the sort order. A kind or a folder is enough: *Videos* with a folder is all videos in it, and a folder alone is saved as *All files* in it. A click on a saved search brings all of that back. To remove it, click it and choose **Unsave search**. The same words with another kind or place are another saved search. With only another sort order they are the same one, and **Save this order** changes it.

The icon shows the kind, and the name of the place comes after the words. Where two would look the same, the nearest folder above that differs is shown too, as in *ClientA/…/Reports*. Point at one to see all of it. A saved search whose folder is gone stays, and a click on it says why nothing is found. When the folder was only renamed or moved, the search follows it.

The words are in preferences.json, as they were before 1.2. The kind, place and sort order are in searches.json beside it, a file that is only there when a saved search has any of them. Searches saved by an older version work as before. A version before 1.2 shows and runs the words alone, and leaves searches.json as it is, so all of it is back once you use 1.2 again, even if the older version saved its settings in between. A search added there has only its words. If you remove one of several with the same words there, those that stay take the kinds and places in the order they were saved, so one of them can get those of the one removed.

A saved search without words has some in both files that say its kind and folder, such as `ext:mp4,mov` with the other ends of video names, as an empty row would tell nothing. An older version shows these. Version 1.2 finds the same with them. 1.1 searches for the kind and leaves the folder out, and 1.0 finds nothing where there is a folder. This version reads them back as a search without words, also when an older one saved, moved or removed some in between.

A quote mark in the name of such a folder is written as `%22` there, as it would end the name too early for an older version.

places.json has the numbers of the folders of saved and recent searches, by which they are followed. It is for this computer only: on Windows it is in `%LOCALAPPDATA%\BitEverything\BitEverything`, elsewhere beside the two. It is only there when there are such folders. Once the last search in a folder is taken off or cleared, its number goes too. If the file is lost or damaged, the app makes it anew.

### Recent searches

The last 5 searches are kept with their kind, folder or location and sort order, the newest first and each once. Click the empty search box, press Ctrl K (Cmd K on a Mac) or press Down in the empty box to see them, in the full window and in quick search. Emptying the box by hand shows them too. A click or Enter brings a search back whole. Delete, or the cross at the end of its row, takes it off, and **Clear all** empties the list. Esc puts the list away, and Down past its last row or after Esc goes to the files. While a kind or a folder is chosen, Down goes to the files at once.

A search is kept once you do something with one of its results, such as open, preview, copy or drag it, or export them all. It is also kept when its words stood there for 3 seconds with results, and you then replace or clear them, minimize or hide the window, or quit. What you typed on the way to a longer search is not, nor are words with a typing mistake that was put right for you, unless you used what they found. Words over 1,000 bytes are left out. When a folder gets another name or place, the recent searches in it [follow it](#folders-that-are-renamed-or-moved) as saved ones do.

They are in recent.json, for this computer only: on Windows in `%LOCALAPPDATA%\BitEverything\BitEverything`, as work networks can copy the folder with the preferences from computer to computer, elsewhere beside preferences.json. They are written at once and away from the window, so they are there after a crash as well. The search on screen is in the file once it stood there for 3 seconds with results, in case the app or the computer stops before you are done with it. If you only type on, it leaves the file again. A message says so when that fails. A file that is damaged loses only what cannot be read, and no copy of it is made. Without any recent searches there is no file. **Recent searches** in Settings deletes the file and turns this off. If the file cannot be deleted, it stays on and Settings says why. If the preferences are damaged so that the app cannot tell whether it was on, it stays off until you turn it on again, and those from before are back then. A version before 1.3 does not know this setting and drops it when it saves its own, so turn it off again if you went back to one in between. Results are never kept: names are found again in about a millisecond. A search inside files reads them again, [which takes longer](#searching-inside-files).

### Duplicate files

**Find duplicates** in the Disk usage view or in a folder's menu lists files that hold the same, those that would free the most space first. The index tells which files have the same size, and only those are read: a small part of each first, then the whole of those still alike, side by side. Files are listed together only once every byte was compared. That can take a while, so groups show up as they are found. Stop, or leaving the view, ends the reading. What the last finished search found is kept while Disk usage is open: **Find duplicates** for the same place shows it again, without files that have gone or have another size since. Looking in another place, closing Disk usage or Refresh drops it. Refresh while duplicates are shown looks for them again. Files under 1 MB are left out unless you choose a smaller size at the top.

These never count as duplicates: empty files, links, two names of one file (hard links), one file reached by two paths, files that are only online, and files that changed while they were read. On a network drive or another place where the app cannot tell whether two paths lead to one file, it lists them only if their dates differ in a way that one file could not show. Folders of the system and of programs are left out, also those on another disk with a system on it, and so are hidden folders, because a copy there is often needed. So are Mac apps and their plug-ins, photo, music and iMovie libraries, Final Cut, Logic and GarageBand projects, disk images, virtual machines and the like, which are folders that a Mac shows as one item. The app knows them by the ending of the name, so a rare kind may still be listed. So are the folders for temporary files such as `/tmp`, which the system empties. Files that could not be read, and those that may be one file by another path, are counted at the foot of the list.

The space shown is the most that can come free, once the trash is emptied. Less does where copies share their space on the disk, as those made by Duplicate in Finder on a Mac, or by `cp` on Btrfs and XFS, do. The app does not look into that.

Nothing is selected at first. Select files with their boxes or with Space, or use **Select all but the oldest**, which leaves the copy with the earliest date in each group. The other actions of a result work here too, with F3 for the preview. Esc clears the selection first, and only the next Esc goes back. On a selected file **Move to trash**, in the menu or by its key, is for all that are selected. On another it is for that file alone. It asks first and refuses while every copy of a file is selected. Right before a file goes, the app checks that an unselected copy is still there, that it is another file and not another path to the same one, and that both are as they were when compared. If either changed since, both are read again in full. On FAT, exFAT and some other drives they always are, because such a drive may not tell of every change. A file that fails this stays where it is, and a message says so.

### Searching inside files

`content:` reads files as they are when you search. There is no index of what they hold, nothing is written to disk, and the memory it takes is given back when the search ends. The words you add beside it, such as `ext:docx` or `path:Clients`, decide which files are read, so they make it quicker.

It finds text in:

- Plain text of any kind, such as notes, code, CSV and logs, in UTF-8 or UTF-16. Accented letters are also found in older text with one byte to a letter, as Excel saves plain CSV: Windows-1252, or on Windows the computer's own code page if it is one of 1250 to 1254.
- PDF.
- Word, Excel and PowerPoint, both today's files and those from 97 to 2003, OpenDocument, RTF and EPUB. Headers, notes, comments and text boxes count too. Pages, Numbers and Keynote files are read where they hold text plainly.
- Saved mail: `.eml`, `.emlx`, `.msg` and `.mht`. In `.eml`, what the headers say, text attachments and the names of all attachments count, but not what is inside an attached document.
- Web pages, both as they are written and as they show.

A phrase is found wherever it reads as one: over a line break in a PDF, or with some of its letters in bold. Text of two cells, paragraphs or slides is not joined. A PDF does not say where those end, so in one, cells and lines close together can read as one text. In Excel files, dates and percentages are found as the number behind them, such as 46095 for 2026-03-14 or 0.125 for 12.5%. Any other file is searched as the bytes it is.

It does not find:

- Words in the scanned pages of a PDF. They are pictures, with no text in them. Words in picture files are found once [reading them](#words-in-pictures) is turned on.
- Anything in a document that needs a password to open. One made to take more work than any real one is given up before its end, and the footer says how many were.
- Files over 64 MiB, links, and files that are only in the cloud on Windows and Mac.
- Text more than 256 KiB into a picture, video or sound. Captions and titles are near the start. To have such files read whole, name their type, as in `ext:jpg`, or choose Images, Videos or Audio at the side.
- Text in a zip or other archive, apart from what lies in it as it is, such as the names of its files.
- Words in a few files that keep them in a way of their own: some PDF fonts without a table of letters, letters set far apart in a PDF, `.xlsb` sheets, and some RTF files and mail in Chinese, Japanese or Korean.

Matches show while the search goes on. A document costs more work than a plain file, so documents are read beside the others and hold none of them up. When a search is done and you add to it, or a file changes somewhere, files that did not change since are not read again.

### The switches in the footer

**Inside files** and **Pictures** at the foot of the window are off at first and remembered. With both off a plain word is looked for in names only, and no file is opened. They do nothing in Disk usage, and quick search follows what they are set to.

**Inside files** (Ctrl I, Cmd I on a Mac) also looks for plain words in documents, text and code. Names show at once. 0.15 s after the last letter files begin to be read, and what is found in them is listed below the names with the mark *in file*. Each word has to be in the name or in the file. It works for words of 3 letters or more, 2 in Chinese, Japanese and Korean. A shorter word is looked for only beside a longer one. Words with `*` or `?`, `regex:` and searches made of filters alone look at names, and `-word` leaves out names. Accents count inside files, so `cafe` does not find café there.

It reads files of up to 32 MiB, your own folder first and the newest first, and not in hidden folders or where programs keep their files. After 200,000 files or 10 seconds it stops, and the footer says so. `content:` has no such limit and looks at every kind of file. While such a search stands, new and changed names show as fast as in a search by name. Of the files only those that came or changed are read, every 2 seconds at most. Many at once are read in one go, and after long reading it rests for up to a minute. While files are still to be read, the footer says how many. Up to 10,000 names can be scrolled while files are still being read, and Ctrl A selects all matches once they are.

**Pictures** (Ctrl P, Cmd P on a Mac) also looks for the words in the pictures that were read, and marks what it finds *in picture*. In a narrow window a small picture stands for these words, and a small file for *in file*. It searches the saved words and opens no picture. A search on screen follows as more pictures are read, and the switch's tooltip says how many are. Until reading is set up, a click on it opens that part of Settings.

### Words in pictures

**Read words in pictures** in Settings is off at first. Turned on, it reads the pictures in the folders you pick, once each, and saves the words, for `content:` and the **Pictures** switch to search. Pick folders inside your search locations: pictures are found through the index, so a folder outside it has none. When you remove a location, its picture folders go off the list too.

- Windows and macOS read with the text recognition they have built in. Linux needs the `tesseract` package, and one for each language besides English. The Flathub version cannot run it.
- PNG, JPEG, GIF, BMP, WebP and TIFF from 2 KiB to 40 MiB, and HEIC and AVIF where the system reads them. Not in hidden folders, where programs keep files, or in Apple photo libraries.
- One picture is read at a time, newest first, by a separate process at the lowest priority. It rests in between, and waits on battery and while other programs keep the computer busy.
- The words are in `pictures.bin` beside the index, 256 MB at most, in plain text and readable by your user account. [What that means for your privacy](privacy.md#what-it-keeps).
- **Forget** deletes the words and turns reading off, at once. The folders you picked stay on the list for when you turn it on again.

Recognition makes mistakes, above all in photos, small print and handwriting.

### Acting on results

Ctrl-click (Cmd on a Mac) adds a result to the selection or takes it out. Shift-click and Shift with the arrows select a range. Once a row is selected, Ctrl A selects every match, up to 100,000. A bar then shows how many are selected and their size, with all that is inside folders. A file inside a selected folder counts once. The selection holds paths: when files appear or vanish while you look, it stays on the same files.

- **Open** asks first above 10 items or when one may run a program, and opens at most 100 at once.
- **Copy** (Ctrl C) puts the files themselves on the clipboard, to paste in a file manager. **Cut** (Ctrl X) moves them when pasted, on Windows and Linux X11. On X11 the files can be pasted while BitEverything runs. On Wayland, copying files needs the `wl-clipboard` package, and there is no cut.
- **Copy full paths** (Ctrl Shift C) and **Copy names** put text on the clipboard, one item per line.
- **Rename** (F2) edits the name in place. Enter or a click elsewhere keeps the new name, Esc drops it. It never replaces another file.
- **Move to trash** (Delete, Cmd Delete on a Mac; the recycle bin on Windows) asks first, naming the file or the count. A folder that is or holds a search location cannot be moved or cut until you remove that location in Settings. A link goes itself, not what it points to. Where a disk has no trash, nothing happens to the file and a message says so. Windows may still delete an item for good when it is too large for the recycle bin. It is asked to warn first, and when it did delete one, a message says that and not that it was moved. On Linux it follows the freedesktop trash specification, with a trash on each disk. There a folder with a disk or share mounted in it stays where it is until you eject or unmount that.
- When a file cannot be renamed, moved to the recycle bin or written over because it is open, Windows is asked which program has it open, and the message names up to two. It is asked only then. For a folder, or when Windows does not know, the message says another program has it open.
- **Open with** and **Properties** (Alt Enter) use the system's own windows on Windows, and the desktop portal and the file manager on Linux. The Mac version has neither.
- **Export** (Ctrl E, or the button beside the sort order) writes all matches, not only those on screen, as a spreadsheet (CSV) or a plain list of paths. The CSV gives folders the size of all they hold, where it is known. In it, a name that a spreadsheet could read as a formula gets an apostrophe in front.

**List what you open first** in Settings is off at first. Turned on, the files and folders you open from the app come near the top of later searches. The app offers it once, in a bar below the list, after you have opened files or folders five times. Until then it keeps only the number, [not which they were](privacy.md#what-it-keeps). Turn it on there, or say no, and the bar does not come back. If you leave it alone it stays until the app quits, comes once more at the next start, and then no longer. Changing the setting yourself also ends it. Quick search never shows it, nor does a search that finds nothing.

Browse… asks the desktop's folder portal on Linux from a background thread. When no portal dialog appears it tries `zenity` and then `kdialog`, and if neither is installed it asks for the path to be typed.

The Windows installer uses Inno Setup 6. macOS produces an app ZIP and a drag-to-Applications disk image. See [verification and distribution](verification.md) for signing, platform limitations and hardware testing.
