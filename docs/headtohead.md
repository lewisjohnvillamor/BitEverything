# Head to head with Everything

[Run 50099457589](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50099457589) of [.github/workflows/headtohead.yml](../.github/workflows/headtohead.yml), commit a0ab041, on one fresh GitHub-hosted Windows runner (build 26100, 4 logical CPUs). [bench/headtohead.py](../bench/headtohead.py) made 1,000,000 empty files in 4,000 folders, then had each engine index that folder. Everything 1.4.1.1032 was downloaded from voidtools, its hash checked, and driven through its SDK. BitEverything ran as its headless probe, answering over a pipe. Both returned the same full result set for every query before any time was taken. Searches are medians of ten rounds after a warm-up.

| | BitEverything | Everything 1.4.1.1032 |
| --- | ---: | ---: |
| Launch to a complete index | 0.73 s | 5.01 s |
| Private memory once indexed | 74.1 MiB | 80.3 MiB |
| Relaunch to a complete index | 0.12 s (searchable after 0.08 s) | 0.22 s |
| Private memory after relaunch | 38.3 MiB | 77.3 MiB |
| Saved database | 20.3 MiB | 38.0 MiB |
| `atlas`, 142,858 hits, first result | 5.99 ms | 15.80 ms |
| `invoice`, 142,857 hits | 5.91 ms | 13.25 ms |
| `04291`, 120 hits | 1.10 ms | 16.28 ms |
| `.pdf`, 200,000 hits | 6.78 ms | 17.45 ms |
| `not-present`, no hits | 0.97 ms | 10.55 ms |
| `regex:^scan-\d+1\.png$`, 14,286 hits | 20.62 ms | 42.35 ms |
| 2,000 paths of `atlas` | 7.99 ms | 17.76 ms |

What this does and does not show:

- Both indexed a folder, not a whole volume, so neither read the NTFS file table. Whole volumes are compared below.
- Everything runs with its window and tray icon; the probe has no window. The desktop app adds its interface on top of the probe's memory.
- The interfaces differ: Everything answers through its SDK, BitEverything through a pipe. Each is the engine's own programmatic way in.
- The files were just made, so both read them from a warm disk cache. One runner, one run: a second run on another day may differ.

## Whole volumes

[Run 50109754989](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50109754989), commit 093d97a, with `mode=volumes`: the same million files on a fresh 16 GB NTFS volume (X:, a virtual disk on the runner's D:), and each engine indexing every fixed volume, as Everything does by default. That is C: (Windows and the runner's tools, about 1.4 million entries), D: and X:, 2.46 million entries in all, read from each volume's file table as an administrator. Hidden and system files were included on both sides. Result sets were compared within the generated files, since each engine may count system files the other does not, and were identical.

| | BitEverything | Everything 1.4.1.1032 |
| --- | ---: | ---: |
| Launch to a complete index | 7.08 s | 17.15 s |
| Private memory once indexed | 128.5 MiB | 200.9 MiB |
| Relaunch to a complete index | 0.61 s (searchable after 0.60 s) | 0.59 s |
| Private memory after relaunch | 127.2 MiB | 197.7 MiB |
| Saved database | 71.5 MiB | 91.5 MiB |
| `atlas`, 142,873 hits, first result | 7.31 ms | 54.55 ms |
| `invoice`, 142,862 hits | 7.09 ms | 50.67 ms |
| `04291`, 122 hits | 1.95 ms | 54.28 ms |
| `.pdf`, 200,128 hits | 8.24 ms | 56.43 ms |
| `not-present`, no hits | 1.92 ms | 40.45 ms |
| `regex:^scan-\d+1\.png$`, 14,286 hits | 26.09 ms | 107.05 ms |
| 2,000 paths of `atlas` | 9.67 ms | 56.00 ms |

The first index needs a note. A cloud runner's disk is fetched from storage the first time each part is read, and the file tables of C: are about 1.4 GB. In the first two runs ([50104580636](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50104580636), [50107114845](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/50107114845)) BitEverything went first and took 56.4 s and 53.4 s against Everything's 17.3 s and 22.6 s; a timing trace showed 52.6 s of that in reading C:'s table, which Everything then found already fetched. The benchmark now reads every volume once, uncounted, before either engine is timed. That uncounted read took 12.1 s in this run, on a disk fetched faster than in the first two, and the timed launch then 7.08 s: 6.4 s for C:, 4.3 s for X:, side by side. The reader also skips records the table's bitmap marks free, which on this runner were few (660 of 1.4 million on C:) but on a volume that has seen many files come and go can be most of the table.
