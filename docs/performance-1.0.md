# BitEverything 1.0.0 measurements

[Comparison jobs](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49675533879) · [Windows output](153010793961.txt) · [Linux output](153010793210.txt) · [Test method](benchmarks.md#reproduce) · [Previous version](performance-0.5.md)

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
