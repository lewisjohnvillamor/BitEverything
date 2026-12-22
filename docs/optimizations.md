# BitEverything 0.1.1 performance

[See the 0.2.0 measurements](startup.md) for startup, the saved index and NTFS volumes.

[Code changes](https://github.com/lewisjohnvillamor/BitEverything/compare/d3b007f...dad9106) · [Desktop builds](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49478533460) · [0.1.0 measurements](benchmarks.md)

## Disk work when a file changes

Editing a single file in a directory with 5,000 files produced the following Linux system calls per edit. All five edits produced the same counts.

| Operation | 0.1.0 | 0.1.1 |
| --- | ---: | ---: |
| Metadata lookups | 5,001 | 2 |
| Directory reads | 8 | 0 |

The indexer now checks the parent and the changed file. It copies unchanged entries from the existing in-memory directory block. This still costs CPU time proportional to the folder size. Directory changes, large batches and uncertain updates can trigger a rescan. The first scan preserves filesystem enumeration order. Both versions made 5,002 metadata calls and eight directory reads on startup.

This measures requests to the operating system. Caching can satisfy these requests without physical disk access. The Linux host used virtual storage. **Cold startup and update latency on physical HDDs and SSDs remain unmeasured.** In 0.1.1 the app rebuilt the index each launch. Once indexed, filename searches run in RAM.

To reproduce, build the [probe](../examples/probe.rs) in release mode as described in [the comparison guide](benchmarks.md#reproduce). Point it at a directory of 5,000 empty files and leave its standard input open.

```sh
strace -f -e trace=statx,newfstatat,getdents64 -o trace.log target/release/examples/probe /path/to/fixture
```

After the count appears, write to one existing file at a time, 1.5 seconds apart, from another terminal. Keep the log outside the indexed folder. Separate startup calls from each burst following a write.

## One million entries in RAM

The fixed record shrank from 32 to 24 bytes. Only names whose lowercase spelling differs need a second copy. Search scans packed names for the longest required term first. For the first 2,000 rows it counts every match but retains at most 8,000 candidates, periodically discarding those below the current cutoff. No dependencies were added. Later versions [share one cutoff between threads](performance-1.0.md#search-after-102).

| Measure | 0.1.0 | 0.1.1 |
| --- | ---: | ---: |
| Peak process RSS, headless | 67.7 MiB | 48.6 MiB |
| Final process RSS, headless | 56.3 MiB | 48.6 MiB |
| `.pdf` · 1,000,000 hits | 42.395 ms | 38.404 ms |
| `invoice` · 125,000 hits | 24.519 ms | 9.394 ms |
| `0999999` · 1 hit | 1.596 ms | 1.587 ms |
| `missing` · 0 hits | 1.404 ms | 1.503 ms |

The two broad searches improved. The rare match barely changed and the miss was 0.099 ms slower. Individual timings vary across runs. [Raw runs in order](scale-0.1.1.txt) include the memory counters in KiB.

Run the [scale example](../examples/scale.rs) on Linux with the following command.

```sh
cargo run --release --locked --no-default-features --example scale
```

To compare revisions, copy the same example into a separate checkout of `d3b007f` and use independent target directories. We ran three pairs on the same virtual Linux host, reversing the order in the middle pair. Each process generated 1,000 blocks of 1,000 names, warmed each query once and measured ten searches. The table reports medians of the three per-process medians and memory readings. The example checks the total and the order of the returned page outside the timer. Search times exclude file reads, rendering and transfer to other programs.

In a separate desktop check with 50,200 indexed entries, the Linux application showed 7,143 matches for `invoice` and 1,429 for `invoice ext:pdf`. One RSS reading with `invoice` focused fell from 86.3 to 82.2 MiB. This includes shared libraries and software rendering on a virtual X11 display. The million-entry memory figures above apply only to the headless example.

## Comparison with Everything and plocate

[Windows run](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49478533486/job/152315988654) · [Windows output](152315988654.txt) · [Linux run](https://github.com/lewisjohnvillamor/BitEverything/actions/runs/49478533486/job/152315988224) · [Linux output](152315988224.txt) · [Harness](../bench/compare.py)

Median milliseconds to deliver up to 2,000 paths to a Python client after warm-up, over 20 rounds. The harness checked every expected path against the full results for each query before timing. Each runner used 50,000 empty files in 200 directories. Compare columns within the same OS.

| Query | Hits | Windows BitEverything | Windows Everything SDK | Linux BitEverything | Linux plocate CLI |
| --- | ---: | ---: | ---: | ---: | ---: |
| atlas | 7,143 | 0.780 | 2.755 | 0.925 | 3.108 |
| invoice | 7,143 | 0.819 | 2.742 | 0.933 | 3.159 |
| 04291 | 1 | 0.064 | 1.648 | 0.077 | 1.484 |
| .pdf | 10,000 | 0.940 | 2.814 | 1.034 | 4.907 |
| not-present | 0 | 0.060 | 1.466 | 0.056 | 1.556 |

Windows ran the actual **voidtools Everything 1.4.1.1032** executable with its official SDK in folder monitoring mode. It used one SDK call per returned path. The resident BitEverything probe used a buffered pipe. On Linux, plocate launched a new process for each request and kept its database on disk. The measured times include these interface costs.

BitEverything delivered results sooner in these five tests. The test does not measure desktop responsiveness, Everything's NTFS indexing and USN journal, or database reloads. The [first Windows run](benchmarks.md#why-the-first-run-matters) favored Everything on broad queries. Different runners vary enough that these runs cannot quantify version-to-version improvement. See [reproduction details](benchmarks.md#reproduce) and the raw logs for p95 and one-result requests.
