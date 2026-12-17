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

- Both indexed a folder, not a whole volume, so neither read the NTFS file table. Whole-volume indexing is not compared here.
- Everything runs with its window and tray icon; the probe has no window. The desktop app adds its interface on top of the probe's memory.
- The interfaces differ: Everything answers through its SDK, BitEverything through a pipe. Each is the engine's own programmatic way in.
- The files were just made, so both read them from a warm disk cache. One runner, one run: a second run on another day may differ.
