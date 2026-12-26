// Site-wide settings. Every value marked "env" can be overridden at build time
// with a PUBLIC_ environment variable (for example in Cloudflare Pages:
// Settings > Environment variables), so the code does not need editing to deploy.

const env = import.meta.env;

function pick(name: string, fallback: string): string {
  const value = env[name];
  return typeof value === "string" && value.trim() !== "" ? value.trim() : fallback;
}

function stripSlash(url: string): string {
  return url.replace(/\/+$/, "");
}

/** Public address of this site, used for canonical URLs, the sitemap and Open Graph. env: PUBLIC_SITE_URL */
export const SITE_URL = stripSlash(pick("PUBLIC_SITE_URL", "https://biteverything.pages.dev"));

/** Licensing service (Cloudflare Worker) used by /thanks and /recover. env: PUBLIC_LICENSING_URL */
export const LICENSING_URL = stripSlash(
  pick("PUBLIC_LICENSING_URL", "https://biteverything-licensing.workers.dev"),
);

/**
 * Where buyers download the Pro program, biteverything-mcp. env: PUBLIC_PRO_DOWNLOAD_URL
 * Empty until the owner publishes it; while empty, the site says the download is coming soon.
 */
export const PRO_DOWNLOAD_URL = stripSlash(pick("PUBLIC_PRO_DOWNLOAD_URL", ""));
export const PRO_DOWNLOAD_READY = PRO_DOWNLOAD_URL !== "";

/** Safer ways to activate that keep the key out of shell history and the process list. */
export const ACTIVATE_FROM_FILE = "biteverything-mcp activate license.txt";

export const SITE_NAME = "BitEverything";
export const PUBLISHER = "Lewis Software Solutions";
export const GITHUB_URL = "https://github.com/lewisjohnvillamor/BitEverything";
export const RELEASES_URL = `${GITHUB_URL}/releases/latest`;
/** The Desktop builds workflow, whose run artifacts hold the builds until a release is published. */
// The Microsoft Store listing. "mode=direct" opens the Store app on Windows
// and the web listing elsewhere.
export const STORE_ID = "9PL00NB221S7";
export const STORE_PAGE_URL = `https://apps.microsoft.com/detail/${STORE_ID}`;
export const STORE_URL = `https://apps.microsoft.com/detail/${STORE_ID.toLowerCase()}?mode=direct`;
export const BUILDS_URL = `${GITHUB_URL}/actions/workflows/desktop.yml`;

/**
 * True once a GitHub release has been published. env: PUBLIC_RELEASED=1
 * False (the default): every download button opens the Desktop builds workflow page,
 * whose run artifacts need a GitHub sign-in. True: each button links straight to its
 * file under /releases/latest/download/, using the stable names from release.yml.
 */
export const RELEASED = env.PUBLIC_RELEASED === "1";
/** Where the general Download links point: the latest release, or the builds page until one exists. */
export const DOWNLOAD_URL = RELEASED ? RELEASES_URL : BUILDS_URL;
/** True when downloads come from a published GitHub release rather than workflow artifacts. */
export const DOWNLOADS_FROM_RELEASE = RELEASED;
/** The direct link to one release file by its stable name, or the builds page before a release. */
export function fileUrl(stableName: string): string {
  return RELEASED ? `${GITHUB_URL}/releases/latest/download/${stableName}` : BUILDS_URL;
}
export const ISSUES_URL = `${GITHUB_URL}/issues`;
export const HEADTOHEAD_URL = `${GITHUB_URL}/blob/main/docs/headtohead.md`;
export const PRIVACY_SOURCE_URL = `${GITHUB_URL}/blob/main/docs/privacy.md`;
export const ANDROID_PRIVACY_SOURCE_URL = `${GITHUB_URL}/blob/main/docs/privacy-android.md`;
export const LICENSE_URL = `${GITHUB_URL}/blob/main/LICENSE`;
export const APP_VERSION = "1.3.0";

export type TierId = "personal" | "professional" | "team";

export interface Tier {
  id: TierId;
  name: string;
  price: number; // USD, one-time
  users: number;
  devices: number;
  blurb: string;
  checkoutUrl: string;
}

/**
 * Polar checkout links, one per tier. Replace the placeholders with the links
 * from the Polar dashboard (Products > Checkout links), or set
 * PUBLIC_POLAR_PERSONAL_URL, PUBLIC_POLAR_PROFESSIONAL_URL and PUBLIC_POLAR_TEAM_URL.
 * While a link still contains "REPLACE", its Buy button shows "Coming soon" and is disabled.
 */
export const POLAR_CHECKOUT: Record<TierId, string> = {
  personal: pick("PUBLIC_POLAR_PERSONAL_URL", "https://buy.polar.sh/REPLACE_WITH_PERSONAL_LINK"),
  professional: pick(
    "PUBLIC_POLAR_PROFESSIONAL_URL",
    "https://buy.polar.sh/REPLACE_WITH_PROFESSIONAL_LINK",
  ),
  team: pick("PUBLIC_POLAR_TEAM_URL", "https://buy.polar.sh/REPLACE_WITH_TEAM_LINK"),
};

export function checkoutReady(url: string): boolean {
  return !url.includes("REPLACE");
}

export const CURRENCY = "USD";

export const TIERS: Tier[] = [
  {
    id: "personal",
    name: "Personal",
    price: 29,
    users: 1,
    devices: 3,
    blurb: "For one person on a few computers.",
    checkoutUrl: POLAR_CHECKOUT.personal,
  },
  {
    id: "professional",
    name: "Professional",
    price: 59,
    users: 1,
    devices: 10,
    blurb: "For one person with many machines.",
    checkoutUrl: POLAR_CHECKOUT.professional,
  },
  {
    id: "team",
    name: "Team",
    price: 119,
    users: 5,
    devices: 20,
    blurb: "For a small team sharing one license.",
    checkoutUrl: POLAR_CHECKOUT.team,
  },
];

/** What every Pro tier includes. */
export const PRO_INCLUDES: string[] = [
  "biteverything-mcp, the Pro program for desktop AI apps",
  "Works in Claude Desktop, Claude Code, Cursor, VS Code, Codex, Cline, LM Studio and other MCP apps, with any model",
  "Search, folder maps, folder summaries and recent changes",
  "Reads Word, Excel, PowerPoint, CSV, PDF and text files, only if you turn it on",
  "Reorganizing plans you approve, with undo; nothing is ever deleted",
  "Only the folders you allow, set per assistant",
  "A local log of every call, without file contents",
  "Works offline after activation",
  "One-time payment, no subscription",
];

export const FREE_INCLUDES: string[] = [
  "Results as you type across every drive",
  "NTFS file table indexing and change journal",
  "Filters, regex: patterns and content: search",
  "Help with typing mistakes",
  "Preview of photos and documents",
  "Saved searches, and your last 5 searches",
  "Disk usage map and duplicate finder",
  "Quick search window, light and dark, tray icon on Windows",
  "Windows and Linux, plus a macOS preview",
  "bite command-line tool",
  "No account, no telemetry, no internet connections",
  "MIT licensed, source on GitHub",
];

export const NAV = [
  { href: "/download/", label: "Download" },
  { href: "/pro/", label: "Pro" },
  { href: "/pricing/", label: "Pricing" },
  { href: "/docs/search/", label: "Search syntax" },
];

export const SUPPORTED_ASSISTANTS = [
  "Claude Desktop",
  "Claude Code",
  "Cursor",
  "VS Code",
  "Codex",
  "Cline",
  "LM Studio",
  "Other MCP apps",
];
