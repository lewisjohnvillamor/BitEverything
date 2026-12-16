# BitEverything 0.5.0 measurements

[Comparison jobs](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49641697432) · [Windows output](152890058930.txt) · [Linux output](152890059736.txt) · [Method](benchmarks.md#reproduce) · [0.1.1 results](optimizations.md)

## Query delivery

We ran the 0.5.0 headless adapter on the same synthetic folder within each job as the actual voidtools Everything 1.4.1.1032 SDK or the plocate CLI. The test generated 50,000 files, verified the complete result sets for all five queries, then measured delivery to a Python client after warm-up. These are medians in milliseconds over 20 rounds for up to 2,000 paths. Compare columns on the same OS.

| Query | Hits | Windows BitEverything | Everything SDK | Linux BitEverything | plocate |
| --- | ---: | ---: | ---: | ---: | ---: |
| atlas | 7,143 | 1.112 | 3.720 | 0.907 | 2.817 |
| invoice | 7,143 | 1.157 | 3.639 | 0.913 | 2.853 |
| 04291 | 1 | 0.092 | 2.216 | 0.073 | 1.324 |
| .pdf | 10,000 | 1.407 | 3.811 | 1.003 | 4.477 |
| not-present | 0 | 0.086 | 1.952 | 0.051 | 1.389 |

BitEverything delivered all five queries faster on both hosts in this test. The buffered adapter, SDK calls and plocate process startup carry different costs. Everything used folder monitoring. The figures exclude UI work, optional desktop spelling suggestions, persisted snapshots and NTFS volume indexing. Hosted machines vary between runs. The earlier [first run](benchmarks.md#why-the-first-run-matters) favored Everything for broad queries.

## One million synthetic entries

One release run of the [scale example](../examples/scale.rs) on virtual Linux with 10 timed searches per query gave these medians. Peak headless RSS was 49,816 KiB (48.65 MiB). Fixed records were 24 bytes.

| Query | Hits | Milliseconds |
| --- | ---: | ---: |
| .pdf | 1,000,000 | 38.918 |
| invoice | 125,000 | 9.373 |
| 0999999 | 1 | 1.444 |
| missing | 0 | 1.831 |

## Desktop on Linux

The downloaded x64 package ran twice with cache enabled, the 50,200-entry fixture above, a 1.7 MiB snapshot and a 1200 × 820 Xvfb display with software rendering. On the second launch, after typing invoice, RSS was 87,916 KiB including graphics and shared libraries. Across ten idle seconds the focused process used two ticks at 100 Hz, about 0.2% of one core. This exceeded the proposed 0.1% target. Longer measurements on real desktops are needed.

With the full window focused, we sent Ctrl + Shift + Space via xdotool and timed until the window geometry first reported 660 pixels wide. Five trials took 62.6, 75.7, 103.4, 81.3 and 69.3 ms. Median time was 75.7 ms. The measurement includes the test client overhead and ends before a fully painted frame is guaranteed. It does not cover focus transfer from another app or restoring a hidden Windows tray window.

Physical hard drive and SSD tests, Windows journal reuse under different permissions, drag targets, screen readers and native Mac UI interactions remain unverified.
