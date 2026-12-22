# BitEverything 1.0.0 measurements

[Comparison jobs](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49675533879) · [Windows output](153010793961.txt) · [Linux output](153010793210.txt) · [Test method](benchmarks.md#reproduce) · [Previous version](performance-0.5.md)

## Searching inside files

`content:` now finds text in PDF, Office and other documents. Measured on a 4-core Linux host with the files already in memory, before and after taking turns, with [examples/content.rs](../examples/content.rs). Medians in milliseconds.

| Files | Search | Before | After |
| --- | --- | ---: | ---: |
| 24,000 text files, 140 MB | a word in none | 63.7 | 60.1 |
| | a word in 240 | 64.3 | 59.4 |
| | an accented phrase in none | 65.4 | 60.1 |
| 6 text files, 211 MB | a word in none | 20.2 | 20.5 |
| 240 pictures, songs and videos, 289 MB | a word in none | 21.7 | 6.3 |
| | an accented phrase in none | 4,623 | 5.6 |
| 748 documents, 100 MB | a word in none | 10, without reading their text | 346 |
| the documents again, once a search is done | the same search or a longer word | | 1.4 |
| 32 large documents, 176 MB | a word in none | | about 850 |

The host had other work to do as well. Plain text is as quick as before: in quieter rounds the two were within 2 ms of each other, and they take the same processor time. The documents are 12 formats made by pandoc, LibreOffice and Python libraries. Each phrase put in them was found in exactly the files that hold it.

- **Small files do not wait for large ones.** Documents take one thread a core, at most 8, and other files have the rest of the 16. With large documents, small ones and text together, the first match in a text file showed after 44 ms. Read in one line it took 1,133 ms.
- **The window goes first.** The threads that read give way to others. A stand-in for the window, drawing 60 times a second beside a search in documents, was late for a third to a half of its frames before this and for none after. Beside the text files it was late for 37% before and 4% after.
- **Letting go.** A search given up on ended within 8 ms, also in the middle of files of 60 MB made to be slow, and with **Inside files** on over a made-up index of 2 million files. A file like that can hold one thread for some seconds if the search goes on. It is given up after ten seconds and one more for each MiB of it.
- **Keeping up.** With a search in 210,000 files on screen, one more file in the index took 15 ms of processor time to take in, where looking at every file again took 431 ms.
- **Memory.** A process of 4 MiB grew by 1 to 2 MiB at the most while it searched the 32 large documents or the 748 small ones. What a search used is free again at its end. Of the files made to take as much as possible, the worst, a PDF of a million empty pages, held 25 MiB while it was read, and there can be one such for each core at a time.
- **Pictures, video and sound** are read for their first 256 KiB unless the search names their type.
- **Size.** `bite` grew from 1.82 to 2.09 MB and the Linux app from 12.03 to 12.32 MB.

Files that are not in memory yet are as slow as the disk. Finding text in a large folder of PDFs takes seconds, and the results show as they are found.

## Search after 1.0.2

What the engine does now, where it differs from the sections below:

- **One number per match.** How good a match is and how new it is become one number, and the threads share the worst number that still makes the page. Most matches of a broad search are passed over on their time alone. The number of matches stays exact.
- **A small filter in the low-memory mode.** The map file `index.map` carries, for each block of names, which triples of letters occur in it. A search reads from disk only the blocks that can hold a match. A map file from an earlier version is written again on the first launch.
- **Changes on disk.** A search left standing looks again only at the blocks a change touched.

Before is 1.0.2, after is the same query on the same saved index and the same 4-core Linux host, in milliseconds. Medians of repeated runs of [examples/tune.rs](../examples/tune.rs), the two builds taking turns.

| Search | Before | After |
| --- | ---: | ---: |
| 5 million names: `e`, 4.3 million hits | 25.3 | 25.7 |
| the same, by name | 93.7 | 28.3 |
| `co`, 440,000 hits | 15.2 | 10.7 |
| `config`, 82,000 hits | 9.6 | 8.8 |
| `.js`, 802,000 hits | 20.2 | 14.6 |
| `ext:png`, 506,000 hits | 29.9 | 13.2 |
| `path:config`, 684,000 hits | 27.9 | 18.0 |
| nothing typed, newest first | 21.9 | 6.4 |
| nothing typed, by name | 96.9 | 8.3 |
| no hit | 4.2 | 4.0 |
| no hit, low-memory mode | 4.3 | 0.2 |
| no hit, low-memory mode, nothing cached | 117 | 1.4 |
| `/`, 839,000 entries: `e` | 7.1 | 4.4 |
| `config`, 2,693 hits | 1.6 | 1.5 |
| `.js`, 30,768 hits | 1.7 | 2.2 |
| `ext:png`, 3,839 hits | 3.6 | 1.0 |

The names of [examples/large.rs](../examples/large.rs) are made up. `/` is a real Linux system. There `.js` is a little slower: telling whole words from parts of words, and what programs keep from what people keep, takes a look at each match that could still make the page.

## Search after 1.0.1

Three exact changes, measured on one 4-core Linux host, medians of 20 or 10 runs, before and after on the same build settings. [examples/scale.rs](../examples/scale.rs) generates a million names; [examples/real.rs](../examples/real.rs) indexes `/usr`, `/opt` and `/var` (176,831 entries in 22,522 folders).

- **Every core.** Folders are cut into shares of about equal size, each share keeps its own best 2,000, and those are merged. The best 2,000 overall are always among the best 2,000 of each share, so nothing can be lost. Below 65,536 entries one thread is quicker.
- **A fingerprint per folder, since removed.** Each folder carries 16 bytes recording which pairs of adjacent letters occur in its names. A folder missing a pair of the search term cannot hold a match and is skipped without being read. Like a Bloom filter it can let a folder through needlessly, never turn one away wrongly. Once names were kept in blocks of many folders, scanning them outright was as quick, so the fingerprint is gone. [What replaced it](#search-after-102) is below.
- **The previous keystroke.** A name that contains `confi` also contains `conf`, so each added letter searches only the folders the last search found, when those are fewer than half.

| Search | Before | After |
| --- | ---: | ---: |
| `.pdf`, a million hits | 46.7 ms | 17.4 to 18.6 ms |
| `invoice`, 125,000 hits | 9.5 ms | 5.2 to 5.9 ms |
| `0999999`, one hit | 1.21 ms | 1.05 to 1.29 ms |
| `missing`, no hit | 1.05 ms | 0.17 to 0.33 ms |
| `/usr` etc.: `config` | 2.61 ms | 1.51 ms |
| `/usr` etc.: `python3` | 2.33 ms | 0.68 ms |
| `/usr` etc.: `libssl.so` | 1.92 ms | 0.38 to 0.50 ms |
| `/usr` etc.: `zzqx`, no hit | 2.02 ms | 0.42 to 0.50 ms |

Typing `config` one letter at a time cost 15.4 to 17.6 ms in all against 16.9 to 18.6 ms when every keystroke searched everything. The first one or two letters match nearly every folder and dominate. The later letters were about a third quicker. Memory grew by about 3 MiB in the million-name test, mostly thread stacks. [tests/search.rs](../tests/search.rs) checks all three against a plain count over 80,000 random names.

## Search delivery

The headless adapter returned results sooner on each of five queries on both runners. The test checked the entire result set against independent expectations before timing 20 rounds. The fixture contained 50,000 empty files in 200 folders. Times are medians in milliseconds to deliver up to 2,000 paths. Compare columns within the same OS.

| Query | Hits | Windows BitEverything | Everything SDK | Linux BitEverything | plocate |
| --- | ---: | ---: | ---: | ---: | ---: |
| atlas | 7,143 | 1.522 | 5.137 | 1.302 | 4.510 |
| invoice | 7,143 | 1.585 | 5.023 | 1.334 | 4.540 |
| 04291 | 1 | 0.123 | 3.232 | 0.109 | 2.038 |
| .pdf | 10,000 | 1.870 | 5.245 | 1.535 | 7.236 |
| not-present | 0 | 0.112 | 2.817 | 0.083 | 1.958 |

Windows ran the actual voidtools Everything 1.4.1.1032 executable in folder monitoring mode with the SDK. Each path requires an SDK call. BitEverything uses a buffered pipe. Linux launches plocate per request. These interfaces have different costs. The results do not establish a desktop or whole-volume winner. Absolute times on these hosts were slower for both BitEverything and its competitors than in the previous run. The [first comparison](benchmarks.md#why-the-first-run-matters) favored Everything on broad queries.

## Scale and storage

Three consecutive [scale runs](scale-1.0.txt) each generated one million entries in memory. The medians of the three per-process medians were 50.254 ms for a million results, 15.902 ms for 125,000 results, 1.904 ms for a single hit and 1.572 ms for a miss. The broad invoice search exceeded the 15 ms target. Median peak process memory was 49,816 KiB (48.65 MiB). Desktop graphics and the optional suggestion pass are excluded.

The [storage harness](../tools/storage.py) measured a median 171.253 ms for launch and scanning, 50.44 ms for file creation or deletion to appear and 0.192 ms per count query on a 50,000-file virtual filesystem. [Raw measurements](storage-1.0.json) include all three scans and twelve changes. The fixture was newly written. Cache state and virtual storage prevent conclusions about cold HDD or SSD performance. [Reproduction and platform verification](verification.md).

## Linux desktop comparison

We extracted the actual x64 Debian packages and ran both on separate 1200 × 820 virtual X11 displays on the same Linux host at the same time. Both had the same 50,200 indexed entries, cache enabled and the query invoice focused. After letting the UI settle for five seconds, we read process CPU ticks from /proc over 60 seconds at 100 Hz. RSS includes software rendering and shared libraries.

| Metric | 0.5.0 | 1.0.0 |
| --- | ---: | ---: |
| Idle CPU ticks | 13 | 3 |
| Approximate share of one core | 0.217% | 0.050% |
| Process RSS | 87,712 KiB | 89,220 KiB |
| Median time to quick window geometry | 47.6 ms | 27.4 ms |

We issued Ctrl + Shift + Space with xdotool and measured until the width first reached 660 pixels, restoring the full window between trials. Samples in milliseconds were 99.3, 40.5, 44.9, 47.6 and 81.7 for 0.5.0 and 73.9, 27.4, 14.4, 17.0 and 48.6 for 1.0.0. These measure a geometry change in an already focused app. A visible, fully painted frame or focus transfer can take longer.

An earlier standalone 30-second sample for 1.0.0 recorded four ticks, about 0.133% of one core, and a median 27.1 ms resize. The 60-second sample cleared the 0.1% CPU target, but short measurements vary. The desktop used about 1.5 MiB more RSS in the paired run. Hardware, display servers and accessibility services can affect both measurements.

## Folder sizes

What each folder holds is kept in a table of 16 bytes a folder, sorted by a hash of the path. A change adds up only the blocks it replaced and the folders above them. The [sizes example](../examples/sizes.rs) measured it on generated indexes, on a shared 4-core virtual Linux machine.

| Measure | 2.4 million entries | 5 million entries |
| --- | ---: | ---: |
| Folders | 257,325 | 525,657 |
| Table | 4.0 MiB | 8.2 MiB |
| Add up after loading | 29 to 33 ms | 62 ms |
| One changed folder, median | 0.27 ms | 0.26 ms |
| Disk usage of everything | 2.4 ms | 4.5 ms |

Everything sorted by size, with nothing typed, takes longer than before, because each folder's total has to be looked up: about 30 ms instead of 4 ms at 2.4 million entries. The other searches in the same comparison were within its noise.

In the low-memory mode adding up reads the whole map once, so it waits until folder sizes are needed.
