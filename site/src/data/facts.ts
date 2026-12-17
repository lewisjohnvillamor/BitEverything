// Measured numbers from docs/headtohead.md in the repository. Do not change
// them here without re-running the benchmark and updating that document.

export const BENCH_VERSION = "Everything 1.4.1.1032";
export const BENCH_RUNNER = "a GitHub-hosted Windows runner with 4 vCPUs";

/** Search time ranges on whole volumes (docs/headtohead.md: 1.92–26.09 ms vs 40.45–107.05 ms). */
export const SEARCH_RANGE = {
  be: { lo: "1.9", hi: "26" },
  ev: { lo: "40", hi: "107" },
};
/** "1.9–26 ms" style, for tables and stat cards. */
export const searchDash = (r: { lo: string; hi: string }) => `${r.lo}–${r.hi} ms`;
/** "1.9 to 26 ms" style, for sentences. */
export const searchWords = (r: { lo: string; hi: string }) => `${r.lo} to ${r.hi} ms`;

export const VOLUMES = {
  label: "Whole volumes, 2.46 million files and folders",
  rows: [
    { metric: "First full index", be: "7.1 s", ev: "17.2 s", note: "warmed disk, administrator" },
    { metric: "Private memory once indexed", be: "128 MiB", ev: "201 MiB" },
    { metric: "Searches", be: searchDash(SEARCH_RANGE.be), ev: searchDash(SEARCH_RANGE.ev) },
    { metric: "Relaunch to a complete index", be: "0.61 s", ev: "0.59 s" },
    { metric: "Saved database", be: "71.5 MiB", ev: "91.5 MiB" },
  ],
};

export const FOLDER = {
  label: "One folder of 1,000,000 files",
  rows: [
    { metric: "Index", be: "0.73 s", ev: "5.01 s" },
    { metric: "Private memory", be: "74 MiB", ev: "80 MiB" },
    { metric: "Searches", be: "1.0–20.6 ms", ev: "10.6–42.4 ms" },
  ],
};

export const SCALE = [
  { metric: "Entries indexed", value: "179 million" },
  { metric: "Memory, normal mode", value: "9.8 GB" },
  { metric: "Own memory, low-memory mode", value: "45 MB" },
  { metric: "Low-memory relaunch from the kept map", value: "1.8 s (8.3 s with a cold cache)" },
  { metric: "Relaunch loading into memory", value: "78 s" },
];
