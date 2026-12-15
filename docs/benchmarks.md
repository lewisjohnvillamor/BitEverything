# Search measurements for 0.1.0

[See the 0.1.1 measurements](optimizations.md) for live updates, memory use and the latest comparisons.

**What we learned.** On one hosted Windows runner, the updated BitEverything adapter delivered results faster than Everything via its SDK in five filename queries. The first run had gone the other way on all three broad queries. Both products returned every expected path. This measures how quickly another program can obtain results under these conditions. It cannot establish which graphical app feels faster or uses less memory.

[Windows job](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49414770654/job/152099318447) · [Linux job](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49414770654/job/152099318826) · [Test code](../bench/compare.py) · [Rust adapter](../examples/probe.rs)

## Windows x64

The comparator was the actual **voidtools Everything 1.4.1.1032** portable English x64 executable, with the official 64-bit SDK. The workflow downloads both directly from voidtools and checks pinned SHA-256 digests. Everything monitored the synthetic folder with fixed-volume auto-indexing disabled. The measurement does not cover NTFS volume indexing, the service, USN journal updates, cached database reloads or the 1.5 beta.

Median elapsed milliseconds for a request to return up to 2,000 paths. Lower is better.

| Query | Hits | BitEverything | Everything SDK |
| --- | ---: | ---: | ---: |
| atlas | 7,143 | 2.259 | 5.127 |
| invoice | 7,143 | 2.300 | 4.985 |
| 04291 | 1 | 0.130 | 3.279 |
| .pdf | 10,000 | 2.628 | 5.240 |
| not-present | 0 | 0.109 | 2.945 |

[Raw measurements with p95 and one-path requests](152099318447.txt). Launch through index readiness took 79.4 ms for the Rust adapter and 302.2 ms for Everything. Everything readiness includes SDK polling every 10 ms and a folder query. Working sets were 7.70 MiB for the **headless adapter** and 20.61 MiB for Everything running in the background. These processes do different work. Do not use those figures to compare desktop memory.

### Why the first run matters

In [the first Windows run](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49413637401/job/152095320934), Everything won the three broad queries. For example, “invoice” took 3.629 ms in Everything and 5.298 ms through our adapter. [Original numbers](152095320934.txt).

The next revision skipped blocks missing a required name term and buffered the adapter's path output. The latter changes measurement overhead only. Everything also varied between runners, with its “invoice” median rising to 4.985 ms. Treat the size of the improvement cautiously. A controlled, repeated same-machine UI comparison would be needed for a product speed claim.

## Linux x64

The comparator was the Ubuntu runner's plocate CLI, using basename-only case-insensitive literal searches and a private database created by updatedb. Visibility checks were disabled for the synthetic collection. Median milliseconds for up to 2,000 paths follow.

| Query | BitEverything | plocate |
| --- | ---: | ---: |
| atlas | 1.682 | 3.885 |
| invoice | 1.715 | 4.015 |
| 04291 | 0.077 | 1.864 |
| .pdf | 1.979 | 6.014 |
| not-present | 0.066 | 1.939 |

[Raw Linux numbers](152099318826.txt). Building plocate's 0.41 MiB database took 175.6 ms. The Rust adapter took 111.6 ms to start and build its in-memory index with monitoring. **plocate starts a process per query** and retains no running search process between calls. The Rust adapter stays resident and rebuilds its index on restart. If disk persistence and minimal idle memory matter most, plocate has a clear advantage.

### Desktop resource check

A separate Linux test launched the release desktop app with the same 50,200 entries on a virtual 1080 × 720 X11 display with software rendering. It showed 7,143 results for “invoice”. The process used 89,000 KiB RSS (about 87 MiB), including shared libraries and graphics memory. With a steady caret, the process accumulated zero additional CPU ticks across one ten-second idle interval while focused. These are environment-specific observations. They are distinct from the headless numbers above.

## Reproduce

1. Use the [Search comparison workflow](https://github.com/lewisjohnvillamor/BitEverything/actions/workflows/compare.yml) on a fresh GitHub-hosted runner. The Windows job requires a clean machine to prevent collision with a user's Everything instance. The archives remain outside the repository.
2. On Linux with Python 3, plocate and updatedb installed, run the following from the repository root.

```sh
cargo build --release --locked --no-default-features --example probe
python3 -u bench/compare.py
```

The harness creates 50,000 empty files in 200 directories under a temporary location. It compares the complete, unordered result sets against an independent expected set before timing. A mismatch fails the job. It then rotates five queries through one warm-up round and 20 measured rounds at each cap (one and 2,000). p95 is the 19th sorted sample. Result order can differ. Each capped response must contain the right number of distinct valid paths.

The timer includes IPC and path conversion into Python. Everything uses one SDK call per returned path. BitEverything uses a buffered text pipe. Both use resident processes, while plocate runs via subprocess. The client checks results outside the timer. The Rust engine runs first, caches are not flushed, launch is sampled only once, and this synthetic collection contains neither file contents nor deep, multilingual paths. No conclusions about millions of files, cold disks, UI painting or NTFS journal performance follow from this run.
