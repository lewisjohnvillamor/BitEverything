import type { APIRoute } from "astro";
import {
  APP_VERSION,
  FREE_INCLUDES,
  GITHUB_URL,
  HEADTOHEAD_URL,
  PRO_DOWNLOAD_READY,
  PRO_DOWNLOAD_URL,
  PRO_INCLUDES,
  PUBLISHER,
  DOWNLOAD_URL,
  DOWNLOADS_FROM_RELEASE,
  SITE_URL,
  SUPPORTED_ASSISTANTS,
  TIERS,
  fileUrl,
} from "@/config";
import { LINUX, MAC, WINDOWS } from "@/data/downloads";
import { FOLDER, SCALE, VOLUMES, BENCH_VERSION, BENCH_RUNNER } from "@/data/facts";
import { HOME_FAQ, PRO_FAQ } from "@/data/faq";

type Row = { metric: string; be: string; ev: string; note?: string };

const table = (label: string, rows: Row[]) =>
  [
    `| ${label} | BitEverything | ${BENCH_VERSION} |`,
    "| --- | ---: | ---: |",
    ...rows.map((r) => `| ${r.metric}${r.note ? ` (${r.note})` : ""} | ${r.be} | ${r.ev} |`),
  ].join("\n");

const bullets = (items: string[]) => items.map((i) => `- ${i}`).join("\n");

export const GET: APIRoute = () => {
  const sections = [
    "# BitEverything: full facts",
    `> Free, open-source (MIT) file-name search app for Windows 10 and 11 and Linux, with a macOS preview, by ${PUBLISHER}. Website: ${SITE_URL}/ · Source: ${GITHUB_URL} · Current version: ${APP_VERSION}.`,
    "## What it is",
    "BitEverything finds files and folders by the part of a name you remember. Results appear as you type, across every drive. It is written in Rust with the egui interface library.",
    bullets([
      `Publisher: ${PUBLISHER}`,
      "License: MIT (the app and the bite command-line tool)",
      "Platforms: Windows 10 and 11, x64 and ARM64 (installer .exe, portable .zip; or the Microsoft Store: https://apps.microsoft.com/detail/9PL00NB221S7). Windows on ARM64 is new in 1.3: tested automatically on Windows 11, not yet on a real ARM laptop. Its window needs OpenGL, which Microsoft's free OpenCL, OpenGL and Vulkan Compatibility Pack adds where it is missing. Linux, x64 and ARM64 (AppImage, .deb for Ubuntu 20.04+ and Debian 11+, .rpm tested on Fedora, .tar.gz; glibc 2.30 or later, OpenGL, X11 or Wayland). macOS preview, Apple silicon and Intel (.dmg; not yet notarized by Apple, so the first open needs System Settings > Privacy & Security > Open Anyway)",
      DOWNLOADS_FROM_RELEASE
        ? `Downloads (direct links to the latest release): ${[...WINDOWS, ...LINUX, ...MAC].flatMap((r) => r.files.map((f) => fileUrl(f.stable))).join(", ")}`
        : `Downloads: no GitHub release yet; builds for every platform are artifacts of the Desktop builds workflow (GitHub sign-in needed): ${DOWNLOAD_URL}`,
    ]),
    "## Features",
    bullets([
      "Results as you type across every drive",
      "Reads the NTFS file table for the first index of whole drives (needs administrator rights; without them it walks folders)",
      "Follows the NTFS change journal so a relaunch does not rescan; the index is saved between launches",
      'Filters: ext: size: date: path: file: folder: a|b !word (or -word) "exact phrase", * and ? wildcards, and pasted paths',
      "regex: patterns, with its own regex engine",
      "content: search inside files (text, code, PDF, Office, OpenDocument and mail, accented letters in any case, files under 64 MiB, read only on request)",
      "Inside files switch in the footer, off at first: plain words are looked for in documents, text and code too, listed after the names, for at most 10 seconds or 200,000 files",
      "Words in pictures, off at first: reads the pictures in folders you pick, on the computer (Windows and macOS text recognition, tesseract on Linux), and saves the words there unencrypted until you choose Forget",
      "Typing mistakes: when nothing matches, words are changed to the nearest ones in the names of the user's files and folders (invocie finds invoice, atals/readme finds the readme in the folder Atlas), and a line under the search box says so",
      "Last 5 searches: listed below the empty search box, kept in an unencrypted file on the computer without results or times, until they are cleared or Recent searches is turned off in Settings",
      "Saved searches keep words, kind, place and sort order; a kind or a folder alone is enough. One in a folder follows it when it is renamed or moved on the same drive, where the drive can tell folders apart (not FAT, exFAT and many network drives)",
      "Preview with Space: on Windows and Linux, photos as pictures and documents as the text in them, up to 16 KiB and without layout. Windows shows the kinds of picture it can read itself, Linux JPEG, PNG and BMP. A Mac uses Quick Look",
      "When a drive that was away is back, the folders of the results on screen and those that changed last are checked first; the footer names the drive until all of it was checked",
      "Disk usage: a map of what takes the space, from the index",
      "Find duplicates (free app): compares files byte for byte, keeps nothing it read, and moves the copies the user selects to the trash after asking; one of each always stays",
      "Rename, copy, move to the trash, and export of results as CSV or a list of paths",
      "On Windows, a USB drive with a search location on it can be ejected while the app runs, and the app names the program that has a file open when it cannot be renamed or moved",
      "Low-memory mode (Use less memory in Settings): the index lives in a mapped file",
      "Quick search window with a global shortcut: Ctrl+Shift+Space on Windows and Linux X11, Cmd+Shift+Space on a Mac; on Wayland, bind biteverything --quick in the compositor. A tray icon on Windows",
      "Name search ignores accents (resume finds résumé) and matches NFC and NFD forms; regex: and content: keep accents distinct",
      "Live updates on Linux use inotify, with at most half of the watch limit; unwatched folders are checked every minute",
      "Light and dark themes; Windows 11 look with Segoe UI and the accent colour; the footer shows the app's own memory and CPU use",
      "No account, no telemetry, no internet connections; it listens only on 127.0.0.1, for the bite tool and Pro",
      "bite command-line tool",
    ]),
    "## Measured performance",
    `Measured head to head with ${BENCH_VERSION} on ${BENCH_RUNNER}. Method and raw results: ${HEADTOHEAD_URL}`,
    table(VOLUMES.label, VOLUMES.rows),
    table(FOLDER.label, FOLDER.rows),
    "At 179 million entries (BitEverything only):",
    bullets(SCALE.map((s) => `${s.metric}: ${s.value}`)),
    "Caveats: one runner, one run; Everything ran with its window and tray icon while BitEverything ran as a headless probe; the two answer through different interfaces (SDK and pipe).",
    "## BitEverything Pro (paid)",
    "A separate program, biteverything-mcp (private source), that gives desktop AI apps a fast view of the user's files through the Model Context Protocol (MCP), limited to folders the user allows. It runs no model and works with any model the app uses.",
    bullets([
      `Supported apps: ${SUPPORTED_ASSISTANTS.join(", ")}`,
      ...PRO_INCLUDES,
    ]),
    "Tools offered to assistants:",
    bullets([
      "search_files: names with the free app's filters (ext:, size:, date:, path:, -word); exact totals and the top 50 to 200 matches, not every path",
      "folder_map: a Markdown outline of the allowed folders within a token budget (about 4,000 tokens by default)",
      "folder_summary: one folder's file types, largest and newest files, likely duplicates, empty folders and names that break on other systems",
      "recent_changes: files modified in a window such as 7 days, grouped by folder; deletions and renames are not tracked",
      "read_file (only if reading is allowed for that assistant): Word .docx, Excel .xlsx, PowerPoint .pptx, CSV and TSV, PDF text, text and code, as Markdown. Photos, video and audio give details only (size, length, date taken, whether location data exists, never coordinates). Not supported: scanned PDFs without text, old .doc, .xls and .ppt files, files that need a password",
      "propose_plan (off by default per assistant): drafts moves, renames and new folders; nothing changes until the person runs biteverything-mcp plan apply in a terminal; plan undo reverses it; plans never delete",
    ]),
    "Measured on 1,000,000 files against the reference filesystem MCP server (@modelcontextprotocol/server-filesystem 2.5.0), which Claude Desktop's Filesystem connector is built on; the bundled version may differ. One Linux machine, folders already cached, median of 5 runs:",
    bullets([
      "Overview of every folder: Pro 1 call, 95 ms, about 4,000 tokens. Reference: error (it stops at 100,000 entries); split by top folder, 100 calls, 102 s, about 30 million tokens",
      "Find \"invoice\": Pro 1 call, 5 ms. Reference: error; split by top folder, 100 calls, 27 s",
      "Summary of one big folder: Pro 1 call, 3 ms, about 600 tokens. Reference: about 300,000 tokens in one call, or 1,111 calls",
    ]),
    "Privacy: Pro sends no file names or contents over the internet. What the assistant receives (names, and contents if allowed) goes to whichever company runs its model; with a local model nothing leaves the computer.",
    "Limits: one computer; desktop AI apps only (local MCP over standard input and output), not web or phone chat apps; names and details, not meaning (no semantic search).",
    bullets([
      "Uses the free app's live index when the app runs",
      PRO_DOWNLOAD_READY ? `Download: ${PRO_DOWNLOAD_URL}` : "Download: coming soon",
      "License: Ed25519-signed key starting BEPRO-, verified offline. Online activation sends the license and a random device identifier to the licensing service only.",
      "Setup: buy, copy the license, run `biteverything-mcp activate <license>`, then `biteverything-mcp setup --install claude-desktop`",
      "Sold through Polar (merchant of record); later also AppSumo",
    ]),
    "## Pricing (USD, one-time payment)",
    bullets([
      `Free: $0. ${FREE_INCLUDES.join("; ")}`,
      ...TIERS.map((t) => `Pro ${t.name}: $${t.price}, ${t.users} ${t.users === 1 ? "user" : "users"}, ${t.devices} devices`),
    ]),
    "## FAQ",
    [...HOME_FAQ, ...PRO_FAQ].map((f) => `### ${f.q}\n\n${f.a}`).join("\n\n"),
    "## Pages",
    bullets([
      `${SITE_URL}/ (overview)`,
      `${SITE_URL}/download/ (downloads and system requirements)`,
      `${SITE_URL}/pricing/ (Free and Pro pricing)`,
      `${SITE_URL}/pro/ (Pro for AI assistants)`,
      `${SITE_URL}/compare/everything/ (head to head with Everything)`,
      `${SITE_URL}/docs/search/ (search syntax)`,
      `${SITE_URL}/privacy/ (privacy policy)`,
      `${SITE_URL}/terms/ (terms and license)`,
    ]),
    "Everything is a product of voidtools; BitEverything is not affiliated with or endorsed by voidtools.",
  ];
  return new Response(sections.join("\n\n") + "\n", {
    headers: { "Content-Type": "text/markdown; charset=utf-8" },
  });
};
