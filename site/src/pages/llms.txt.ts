import type { APIRoute } from "astro";
import { SEARCH_RANGE } from "@/data/facts";
import { DOWNLOAD_URL, DOWNLOADS_FROM_RELEASE, GITHUB_URL, HEADTOHEAD_URL, SITE_URL, TIERS } from "@/config";

// https://llmstxt.org/ format: H1, blockquote summary, then sections of links.
export const GET: APIRoute = () => {
  const u = (p: string) => `${SITE_URL}${p}`;
  const pro = TIERS.map((t) => `${t.name} $${t.price}`).join(", ");
  const body = `# BitEverything

> BitEverything is a free, open-source (MIT) app by Lewis Software Solutions that finds files and folders by name as you type, across every drive. It is written in Rust with egui. It supports Windows 10 and 11 and Linux, both on x64 and ARM64 (Windows on ARM64 is new in 1.3 and was tested automatically, not yet on a real ARM laptop); macOS (Intel and Apple silicon) is a preview, not yet notarized by Apple. It listens only on 127.0.0.1, for its bite command-line tool and Pro. On Windows it reads the NTFS file table to index whole drives, and follows the NTFS change journal so a relaunch does not rescan. It has no account or telemetry and makes no internet connections. BitEverything Pro is a separate paid program (one-time, USD: ${pro}) that gives desktop AI apps folder maps, file search by name, recent changes and, if allowed, document reading through the Model Context Protocol, limited to folders the user allows. It runs no model and works with whichever model the app uses; what the assistant receives goes to that model's provider, and with a local model nothing leaves the computer.

Key facts: on a GitHub-hosted Windows runner (4 vCPUs) with 2.46 million files and folders, BitEverything's first full index took 7.1 s versus 17.2 s for Everything 1.4.1.1032, used 128 MiB versus 201 MiB of private memory, and answered searches in ${SEARCH_RANGE.be.lo}-${SEARCH_RANGE.be.hi} ms versus ${SEARCH_RANGE.ev.lo}-${SEARCH_RANGE.ev.hi} ms.

## Product

- [Home](${u("/")}): What BitEverything is, features, measured numbers and FAQ
- [Download](${u("/download/")}): Windows installer and ZIP, Linux AppImage, .deb, .rpm and tarball, macOS preview disk images, system requirements
- [Microsoft Store](https://apps.microsoft.com/detail/9PL00NB221S7): BitEverything for Windows 10 and 11, signed by Microsoft and updated by the Store
- [Search syntax](${u("/docs/search/")}): ext: size: date: path: file: folder: a|b !word "phrase" regex: content: and keyboard shortcuts
- [Compared with Everything](${u("/compare/everything/")}): Measured head to head with voidtools Everything, method and caveats
- [Tour video](${u("/video/tour-720.mp4")}): 47 seconds with music, recorded from the app on Windows 11: typing, ext:pdf, content:, regex:, a location, Settings and measured speed figures

## BitEverything Pro

- [Pro for AI assistants](${u("/pro/")}): What Pro gives Claude Desktop, Claude Code, Cursor, VS Code, Codex, Cline, LM Studio and other MCP apps; measured comparison, permissions, privacy, setup and limits
- [Pricing](${u("/pricing/")}): The free app and the three one-time Pro tiers with users and devices

## Policies

- [Privacy policy](${u("/privacy/")}): The app collects and sends nothing; what Pro activation sends
- [Privacy policy for Android](${u("/privacy/android/")}): What the Android app reads and keeps on the phone
- [Terms and license](${u("/terms/")}): MIT license for the app, Pro license terms

## Optional

- [Full facts for LLMs](${u("/llms-full.txt")}): All key facts, features, numbers, pricing and FAQ in one Markdown file
- [Source code on GitHub](${GITHUB_URL}): Rust source, issues and documentation
${DOWNLOADS_FROM_RELEASE ? `- [Latest release](${DOWNLOAD_URL}): Download files for every platform` : `- [Desktop builds](${DOWNLOAD_URL}): Builds for every platform as workflow artifacts (no release published yet; GitHub sign-in needed)`}
- [Benchmark method and raw results](${HEADTOHEAD_URL}): docs/headtohead.md in the repository
`;
  return new Response(body, { headers: { "Content-Type": "text/plain; charset=utf-8" } });
};
