import type { APIRoute } from "astro";
import {
  APP_VERSION,
  FREE_INCLUDES,
  GITHUB_URL,
  HEADTOHEAD_URL,
  PRO_INCLUDES,
  PUBLISHER,
  DOWNLOAD_URL,
  DOWNLOADS_FROM_RELEASE,
  SITE_URL,
  SUPPORTED_ASSISTANTS,
  TIERS,
} from "@/config";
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
    `> Free, open-source (MIT) file-name search app for Windows 10 and 11 (macOS and Linux in testing), by ${PUBLISHER}. Website: ${SITE_URL}/ · Source: ${GITHUB_URL} · Current version: ${APP_VERSION}.`,
    "## What it is",
    "BitEverything finds files and folders by the part of a name you remember. Results appear as you type, across every drive. It is written in Rust with the egui interface library.",
    bullets([
      `Publisher: ${PUBLISHER}`,
      "License: MIT (the app and the bite command-line tool)",
      "Platforms: Windows 10 and 11 are supported today (installer .exe, portable .zip, Microsoft Store package coming soon). macOS (Intel and Apple silicon) and Linux are in testing and will be supported later; their builds exist only as test builds (Desktop builds workflow artifacts on GitHub)",
      DOWNLOADS_FROM_RELEASE
        ? `Downloads: ${DOWNLOAD_URL}`
        : `Downloads: no GitHub release yet; builds for every platform are artifacts of the Desktop builds workflow (GitHub sign-in needed): ${DOWNLOAD_URL}`,
    ]),
    "## Features",
    bullets([
      "Results as you type across every drive",
      "Reads the NTFS file table for the first index of whole drives (needs administrator rights; without them it walks folders)",
      "Follows the NTFS change journal so a relaunch does not rescan; the index is saved between launches",
      'Filters: ext: size: date: path: -word "exact phrase"',
      "regex: patterns, with its own regex engine",
      "content: search inside files (UTF-8 and UTF-16, accented letters in any case, regular files under 64 MiB, read only on request)",
      "Low-memory mode (Use less memory in Settings): the index lives in a mapped file",
      "Quick search window with the global shortcut Ctrl+Shift+Space on Windows (and in the macOS and X11 test builds; on Wayland, bind biteverything --quick), and a tray icon on Windows",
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
    "A separate program, biteverything-mcp (private source), that lets AI assistants search files on the user's PC by name through the Model Context Protocol (MCP).",
    bullets([
      `Supported assistants: ${SUPPORTED_ASSISTANTS.join(", ")}`,
      ...PRO_INCLUDES,
      "Uses the free app's live index when the app runs",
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
