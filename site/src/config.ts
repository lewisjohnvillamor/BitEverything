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
export const BUILDS_URL = `${GITHUB_URL}/actions/workflows/desktop.yml`;

/**
 * Where every Download button points. env: PUBLIC_DOWNLOAD_URL
 * No GitHub release has been published yet, so the default is the Desktop builds
 * workflow page (downloads there need a GitHub sign-in). Once a release exists, set
 * PUBLIC_DOWNLOAD_URL to RELEASES_URL (".../releases/latest").
 */
export const DOWNLOAD_URL = pick("PUBLIC_DOWNLOAD_URL", BUILDS_URL);
/** True when downloads come from a published GitHub release rather than workflow artifacts. */
export const DOWNLOADS_FROM_RELEASE = DOWNLOAD_URL.includes("/releases");
export const ISSUES_URL = `${GITHUB_URL}/issues`;
export const HEADTOHEAD_URL = `${GITHUB_URL}/blob/main/docs/headtohead.md`;
export const PRIVACY_SOURCE_URL = `${GITHUB_URL}/blob/main/docs/privacy.md`;
export const LICENSE_URL = `${GITHUB_URL}/blob/main/LICENSE`;
export const APP_VERSION = "1.0.1";

export type TierId = "personal" | "professional" | "team";

export interface Tier {
  id: TierId;
  name: string;
  price: number; // USD, one-time
  users: number;
  devices: number;
  blurb: string;
  checkoutUrl: string;
  highlighted?: boolean;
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
    highlighted: true,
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
  "biteverything-mcp, the Pro program for AI assistants",
  "Search files by name from Claude Desktop, Claude Code, Cursor, VS Code, Codex and other MCP clients",
  "Access limited to the folders you allow",
  "Optional reading of text files, only when you allow it",
  "A local log of every call (never file contents)",
  "Works offline after activation",
  "One-time payment, no subscription",
];

export const FREE_INCLUDES: string[] = [
  "Results as you type across every drive",
  "NTFS file table indexing and change journal",
  "Filters, regex: patterns and content: search",
  "Quick search window, tray icon on Windows, light and dark",
  "bite command-line tool",
  "No account, no telemetry, no internet connections",
  "MIT licensed, source on GitHub",
];

export const NAV = [
  { href: "/download/", label: "Download" },
  { href: "/pro/", label: "Pro" },
  { href: "/pricing/", label: "Pricing" },
  { href: "/compare/everything/", label: "Compare" },
  { href: "/docs/search/", label: "Search syntax" },
];

export const SUPPORTED_ASSISTANTS = [
  "Claude Desktop",
  "Claude Code",
  "Cursor",
  "VS Code",
  "Codex",
  "Other MCP clients",
];
