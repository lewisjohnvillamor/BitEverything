# BitEverything 0.2.0 startup

[Code changes](https://github.com/lewisjohnvillamor/BitEverything/compare/8459681...b2a0824) · [Desktop builds and tests](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49602145702) · [Comparison run](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49602150943) · [0.1.1 search measurements](optimizations.md)

Earlier versions rebuilt the index at every launch by visiting every folder. This version keeps the index in one file, shows it at once on the next launch, and brings it up to date from what changed. On NTFS it follows the change journal, with or without administrator rights, and reads the file table directly when it has them.

## Windows: whole NTFS volumes, against Everything

One hosted Windows runner, as an administrator. Both programs indexed the same fixed NTFS volumes, `C:\` and `D:\`, about 1.46 million files and folders. The comparator was the actual **voidtools Everything 1.4.1.1032** with its default settings, which read the file table and follow the change journal. Milliseconds from starting each program until a search for the test's own files returned exactly what the disk holds. Lower is better.

| Step | BitEverything | Everything |
| --- | ---: | ---: |
| First index, BitEverything going first | 7,390 | 7,903 |
| First index again, Everything going second again | 4,974 | 7,456 |
| Relaunch from the saved index | 301 | 313 |
| Relaunch after files changed while both were closed | 295 | 345 |
| Memory in use once ready | 164 to 177 MiB | 135 to 138 MiB |
| Saved on disk | 61.45 MiB | 53.67 MiB |

[Raw output](152748116490.txt) · [Windows job](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49602150943/job/152748116490) · [Harness](../bench/startup.py)

On relaunch BitEverything showed its saved results after 288 ms and Everything reported its database loaded after 264 ms. Both then caught up from the journal. The changes made while closed were 220 new files, 60 of them in a new tree of three folders, with 40 deletions, 40 renames and a removed folder. Each program found all of them.

**Read these as comparable, with BitEverything ahead on the first index in this run.** Hosted runners differ from one run to the next by more than some of these gaps. In the three runs before this one, with earlier builds of this change, the first index took 6.5 to 15.0 s against 10.3 to 13.3 s for Everything, the repeated first index 4.2 to 7.3 s against 9.8 to 14.2 s, and the relaunch 387 to 430 ms against 336 to 540 ms. BitEverything was slower on the first cold read in one of those runs and slower on relaunch in one. Three runs after it, the [last](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49622645621/job/152821855607) on the code as it stands, gave 7.6, 7.4 and 15.1 s against 12.6, 11.1 and 16.7 s for the first index, 4.2, 5.2 and 12.6 s against 12.1, 10.9 and 16.4 s for the repeat, and 414, 485 and 442 ms against 520, 620 and 542 ms on relaunch. Whoever reads a volume's file table first also leaves it in the machine's cache for the other, which is why the harness measures the first index twice. Everything uses about a fifth less memory and an eighth less disk here. These are headless measurements of both engines. They say nothing about how either window feels.

### Without administrator rights

Everything needs administrator rights or its service to read an NTFS volume. BitEverything does not need them to follow the journal. Windows hands a standard user the journal's records without file names, so each record is taken as "list this folder again" rather than as a named change.

The same runner, the same volumes, as a newly created standard user:

| Step | Time |
| --- | ---: |
| First index, by visiting 209,900 folders | 416.6 s |
| Relaunch from the saved index, exact | 342 ms |

The first index is slow here because this runner's disk serves only a few hundred small reads a second, and a standard user may not read the file table. Folder reads run side by side on drives without moving parts, which this disk did not reward. It is a one-time cost. Every later launch resumed from the journal in about a third of a second, as fast as with administrator rights. A [test run as that standard user](152748117334.txt) read the journal, saw the records for a create, a rename and a delete, and was correctly refused the file table.

## Linux: a folder tree, against plocate

One hosted Ubuntu runner, 200,000 empty files in 12,500 folders, the disk cache emptied before each launch. plocate's `updatedb` is the closest comparison: it also keeps a database and skips folders whose time has not changed. Milliseconds.

| Step | BitEverything | plocate updatedb |
| --- | ---: | ---: |
| First index or database | 505 | 2,934 |
| Relaunch or update, nothing changed | 73 | 958 |
| Relaunch after changes, exact | 75 | not measured |
| Saved results searchable after | 29 | not applicable |
| Saved on disk | 6.05 MiB | 1.40 MiB |

[Raw output](152748115934.txt) · [Linux job](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49602150943/job/152748115934)

The same run counted the system calls that read folders, under `strace`:

| Calls | First index | Relaunch | plocate update |
| --- | ---: | ---: | ---: |
| Folder listings (`getdents64`) | 29,084 | 24 | 2 |
| File and folder lookups (`statx`, `fstat`) | 243,642 | 14,709 | 14,554 |
| Folders opened (`openat`) | 14,559 | 33 | 14,555 |

A relaunch costs one lookup per folder, as plocate's update does, and no longer one per file. plocate keeps a much smaller database, compressed and without sizes or dates, and holds nothing in memory between searches. BitEverything stays resident and answers searches from memory.

On a four-core virtual machine with one million files in 62,500 folders the first index took 1.9 s and a relaunch was exact after 0.35 s, with saved results after 0.12 s, a 30.9 MiB file and 78 to 90 MiB in use. plocate took 6.0 s and 3.4 s. [Raw output](startup-0.2.0.txt).

**No physical hard disk was measured.** The ordering described below is meant for one, and its benefit there is argued from how such disks work and from published measurements of the same technique in other tools, not shown here.

## How a restart avoids the disk

**One file.** The index is written as a single sequential file: folders sorted by path, each path stored as what differs from the one before, numbers in a variable-length form, dates as differences. It is written beside the old file and swapped in, so a crash leaves the previous copy. A checksum covers it, and a file this build cannot prove sound, or whose version it does not know, is ignored and rebuilt. Nothing in it is trusted while decoding: tests feed the decoder thousands of damaged files with the checksum repaired. The file is cut into runs that are checked and decoded on every core at once.

**The NTFS change journal.** Windows records every change on an NTFS volume in a journal. The saved file holds the position the index was exact for. On launch the records since then name the folders that changed, and only those are listed again. If the journal no longer reaches back that far, or was replaced, the launch falls back to the next method. A journal knows only what Windows wrote, and another system that mounts the volume keeps none. So on drives without moving parts every folder's time is still compared afterwards, in the background at half speed, and such changes surface as well.

**Folder times.** Elsewhere, each saved folder is asked for the time its list of names last changed, and is read again only if that differs from the saved one. The time used is the later of the modification time and the change time, since a program can set the first back, as unpacking an archive does. A folder whose time was within two seconds of the moment it was read is never trusted, because a later change could carry the same time. This is only done on filesystems known to keep those times: ext2/3/4, XFS, Btrfs, ZFS, F2FS, bcachefs, tmpfs and overlay, Linux's own NTFS driver, APFS and HFS+, and NTFS and ReFS on Windows. FAT, exFAT, network shares and anything unrecognised are read in full. What a kernel makes up as it is asked, such as `/proc` and `/sys`, is not indexed at all.

**A background pass.** A folder's time does not move when a file inside is rewritten in place. So after the names are settled, every folder that came from the file is read again at half speed. Until that pass reaches a file, its size and date may be those of the last run. The journal path needs no such pass.

**Constant writing.** Some programs write to their folders all the time. A scan ends once every folder there was has been read, and what changes meanwhile is taken in beside it. When the system drops reports of changes, or the journal has moved on too far, every folder's time is compared again in the background, and the footer does not go back to Indexing. That pass rests ten times what the last one took, from five seconds to ten minutes, and one more always follows the last loss. A folder that was slow to list twice in a row rests twenty times what the quicker of the two took, five seconds at most, so a disk that stalls once hides nothing, while a change in a quiet folder shows at once. All changes together get a fifth of one processor once they have used up three seconds of it. Drives that all change without end have that fifth between them, while a slow drive holds up no other. The newest is taken in turn with the one that has waited longest. Folders found for the first time are read at full speed beside that, and a location that turns up while the app runs is scanned like one that was there at the launch. Where Windows shows one folder at two paths, it is kept at the first and read at no other. Each look at the journal ends where the journal stood when the look began. A journal that cannot be read is tried again for ten seconds before the app falls back to watching. `BIT_NO_JOURNAL=1` leaves the journal and the file table alone, for testing.

**The file table.** With administrator rights the first index of an NTFS volume is one sequential read of its file table instead of a visit to every folder. What the system had not yet written to that table is recovered by replaying the last five minutes of the journal, found by a binary search over the journal's pages. Whole drives are read this way at once. A smaller location is given three seconds to finish a normal scan first, since the table costs the same to read however little of it is wanted. Junctions and symbolic links are not followed. Cloud and compressed system files, which also carry link data, are kept as the ordinary files they are.

**Disk order.** Folders waiting to be read are served in ascending order of their place in the inode or file table, turning back only at the end, as a lift serves floors. Within a folder on Unix, files are looked up in inode order. A mechanical disk then sweeps across once instead of seeking between folders in the order they were found. Two volumes on one mechanical disk take turns. On drives without moving parts, where order does not matter, folders are read on several threads. A disk is taken to be mechanical when it says it seeks or will not say, unless it is flash by its nature or a virtual machine's disk that accepts discards.

**Drives that come and go.** A location that is not there, such as an unplugged drive or a mount point left empty, keeps its saved folders in the file. Each location is looked at every five seconds while the app is idle, so a drive that returns is searchable moments later, from what was saved. What happened to it while it was away is then made up for:

- An NTFS drive with the same change journal, which still reaches back to where the app was, goes on from there, as a launch does. Only the folders that changed are listed again. Another Windows computer writes to the same journal, so its changes are found too. A system that writes no journal leaves other folder times, so every folder's time is compared afterwards in the background. A file it rewrote in place leaves not even that, so then every folder is read again as well, slowly, with nine tenths of the time at rest.
- With any other drive, or if anything about the journal is in doubt, every folder is compared with the disk. The first time that happens at once and at full speed. FAT, exFAT and network drives keep no dependable folder times, so there it means listing every folder.
- A drive that keeps dropping out and coming back is not compared in full each time. Comparing it again rests ten times what the last time took, from five seconds to ten minutes, and always happens once more after that if the drive stays. Until then what was saved is shown, so a change made elsewhere can take ten minutes to show, and on Linux so can one made on the drive itself. A few folders do not wait for that: the location itself, up to 24 each of the folders at its top that changed last, of those with the newest files and of those whose list changed last, and the folders of the first 40 results on screen. The first three together are never more than about one folder in thirty. They are listed as soon as the drive is back, in the time that changes on all drives share. In a test with 817 folders at 2 ms each, a file added where files were changing lately showed after 1 second and 26 folders instead of 29 seconds and 698. The footer names the drive until all of it was compared. A drive that is gone again before all of it was compared goes on at that folder the next time, so every change shows in the end, after as many stays as comparing it takes. Several locations on such a drive take turns. The reading for files rewritten in place begins only once a stay was long enough for the comparison to end. Refresh reads everything at once, whenever it is asked for.
- That rest is only for the same volume, known by its number or by when it was made. Another one in its place, as a second memory card under the same drive letter, is compared at once. Where the system tells nothing of the kind, so is every return.
- When a drive goes while its folders are being read, none of them is taken for deleted. Only the locations that were away are compared, not others on the same disk.
- A folder that could not be read is looked at a second time before it is taken for deleted, and its location has to be there before and after that. If it still does not answer, but nothing says it is gone, what was known of it stays, and it is tried once more after five seconds. After that it is tried at growing distances, up to ten minutes, until it answers.
- On Linux a drive that was unmounted and is mounted again before the app has looked is taken for one that came back. What was known of it stays searchable. If it is another drive, it is scanned as one.

**Ejecting a drive on Windows.** Windows does not remove a drive while a program has a folder, a file or the volume itself open there, and following changes needs one of these. So the app has Windows tell it before a drive with a location on it is removed, or locked by a program that wants it to itself. It then closes all it has open there, which stops a scan or a search inside files on that drive, and Windows waits up to three seconds for it. Until it is known how that went, for at most 30 seconds, nothing on the drive is opened and it counts as unplugged. If another program keeps the drive from being removed, it is taken up again like one that came back, so changes made meanwhile are found. If it goes, its folders are kept as above. Windows tells nothing of the kind about network drives, and the drive Windows is on is left out.

A location removed in Settings is removed from the file at the next launch.

**Writing the file.** The file is written when the first scan settles, when a new journal position has been proven, every thirty minutes otherwise, and once more when the app closes if anything changed since. Each write after the first appends only the folders whose listing changed, found by comparing a sum of each folder's bytes with the one saved, to a log beside the file. Once the log reaches a quarter of the file, the whole file is written again and the log dropped, so the bytes written over time stay within five times those that changed. A record cut short by a crash is ignored, losing only that one save. On a 214,000-file folder, five changed folders cost a 4 KB record instead of the 4.9 MB file. A whole file is written and read a few runs of folders at a time, so neither holds a second copy of the index in memory. With 10 million entries a full save took 102 MB beyond the index instead of 1,111 MB, and a launch peaked at 1,124 MB instead of 1,656 MB. Files written before this layout (version 4) are still read. Since version 6 each entry takes 16 bytes instead of 24, and a name is kept once, folded for search, with its own spelling stored as a case mask of a bit per letter (or nothing at all for lower case and a single leading capital). With 10 million entries the index took 83 bytes per entry in memory instead of 105, and the file 37.5 bytes per entry instead of 51.6, with search times unchanged within noise. Files of versions 4 and 5 are converted as they load.

**Using less memory.** With *Use less memory* on in Settings, large runs of the index are kept in files beside it that the system maps into memory, rather than in the app's own memory. The system keeps the pages it has room for and reads the rest back from the file when a search needs them, so the memory can go to other programs. The saved index is mapped from one file, `index.map` beside `index.bin`, which is kept between launches: the next launch checks it belongs to the saved index (a generation number in both, sizes and alignment of every part, a checksum over every block, valid text in every name) and maps it as it is instead of reading `index.bin` again. A map that is missing, damaged or from another save is written again while loading; where the name cannot be taken, as on Windows while an older map is still in use, the new one serves that launch under a temporary name. With 179 million entries a launch that built the map took 97 s, and the next one was searchable after 1.8 s, or 8.3 s with the system's file cache emptied first, against 78 s for a launch with the index in memory. Checking the blocks is most of that time: it reads the whole file, so the system holds its pages afterwards, as cache it gives up when memory is wanted. The map took 10.2 GB of disk beside the 7.8 GB index file; turning the mode off removes it. Other spill files, for changes made while running, are private to the app and removed when it closes. With 179 million entries in 47 million folders the app held 45 MB of its own instead of 9.8 GB, and peaked at 186 MB while loading instead of 10 GB; searches took 0.22 to 0.55 s for words and names, against 0.18 to 0.45 s with the index in memory. The files take about as much disk space as the index takes memory.

**Linux change reports.** While running on Linux the app now takes change reports straight from the kernel. The library used before spent about 40 microseconds per folder registering a watch, which was most of a relaunch. It remains in use on macOS and Windows, where one watch covers a whole tree.

## What was checked

- A crafted NTFS volume holding one of each awkward case: hard links, short-name aliases, non-ASCII and unpaired-surrogate names, a file table in pieces with a hole, records spread over extension records, 1,024 and 4,096-byte records, stale records, junctions, cloud files, a name containing a separator. [tests/ntfs.rs](../tests/ntfs.rs).
- A real NTFS image made by `mkntfs` and filled through a filesystem driver, read raw and compared entry for entry with that driver's listing. [bench/ntfs-image.sh](../bench/ntfs-image.sh).
- On Windows, the live journal and file table of the system volume, with the table's view of `System32\drivers` compared with a normal listing, as an administrator and as a standard user.
- Thousands of randomly damaged file tables, journal buffers and saved index files. None may panic, hang or yield a name that cannot be used.
- Restarts after every kind of change made while closed, changed settings, damaged files, a location unplugged and returned both between launches and during one, one folder replacing another under the same name, and two folders trading places. [tests/persist.rs](../tests/persist.rs).
- On Windows, a disk made for the test, once as NTFS and once as exFAT, removed the way *Eject* does it and locked while it is indexed, and kept from being removed by an open file. [tests/ntfs.rs](../tests/ntfs.rs).

These run on Linux, macOS and Windows in the [desktop workflow](../.github/workflows/desktop.yml).

## Limits

- Hosted virtual machines only. No physical hard disk, no laptop, no machine with millions of files in daily use.
- Everything 1.5, its service and its folder indexing were not measured. The comparison is with 1.4.1.1032 reading volumes as an administrator.
- A standard user's journal records carry no names, so a change costs a listing of its folder. In a folder with very many files that is more work than a named change would be.
- On a mechanical NTFS disk the journal is trusted without the background comparison. Changes made to such a volume from another operating system while the app was closed appear after Refresh. A drive that returns while the app runs is always compared, and if the app is closed before that has ended, the next launch compares every folder. On any disk with a journal, a file that such a system rewrote in place while the app was closed keeps its old size and date until its folder changes, the drive comes back while the app runs, or Refresh. The same goes for one rewritten before the drive came back, if the app is closed while such files are being read again.
- Where no journal can be read, a burst of changes larger than the system's notification buffer is dropped by the system. The app is told that something was dropped, but not what, so until the pass described above has compared every folder, the ones involved can be out of date.
- A drive-managed shingled hard disk in a virtual machine, or one presented over SAS that accepts discards, would be read on several threads.
- Sizes and dates of files held open come from the folder's own copy, which Windows refreshes when the file is closed.
- Several locations on one NTFS volume are each read from the file table separately.
- ReFS, FAT and exFAT volumes are indexed by visiting folders, and FAT and exFAT are read in full at each launch on every system, since their folder times are not kept reliably.

## Reproduce

```sh
cargo build --release --locked --no-default-features --example probe
python3 -u bench/startup.py                  # BIT_FILES=1000000 for the larger run
bash bench/ntfs-image.sh /tmp/ntfs 20000     # needs ntfs-3g and the right to mount
BIT_NTFS_IMAGE=/tmp/ntfs cargo test --locked --no-default-features --test ntfs -- --nocapture
```

On Linux the harness empties the disk cache before each launch when it may, and counts system calls when `strace` is installed. On Windows it must run on a fresh hosted runner, as the [comparison workflow](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/compare.yml) does: it downloads Everything from voidtools, checks pinned digests, and indexes every fixed NTFS volume with both programs. Each program is started, timed until a search for the fixture's own names returns exactly what the disk holds, asked to leave, and started again.
