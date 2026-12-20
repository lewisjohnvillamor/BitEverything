import {
  APP_VERSION,
  CURRENCY,
  GITHUB_URL,
  STORE_PAGE_URL,
  PUBLISHER,
  DOWNLOAD_URL,
  SITE_NAME,
  SITE_URL,
  TIERS,
  checkoutReady,
} from "@/config";

export type JsonLd = Record<string, unknown>;

export const abs = (path: string) => new URL(path, SITE_URL + "/").toString();

const ORG_ID = `${SITE_URL}/#organization`;
const SITE_ID = `${SITE_URL}/#website`;
const APP_ID = `${SITE_URL}/#app`;
const PRO_ID = `${SITE_URL}/pro/#product`;

export function organization(): JsonLd {
  return {
    "@type": "Organization",
    "@id": ORG_ID,
    name: PUBLISHER,
    url: SITE_URL + "/",
    logo: abs("/icon-512.png"),
    sameAs: [GITHUB_URL],
  };
}

export function website(): JsonLd {
  return {
    "@type": "WebSite",
    "@id": SITE_ID,
    name: SITE_NAME,
    url: SITE_URL + "/",
    inLanguage: "en",
    publisher: { "@id": ORG_ID },
  };
}

export function freeApp(screenshots: string[] = []): JsonLd {
  return {
    "@type": "SoftwareApplication",
    "@id": APP_ID,
    name: SITE_NAME,
    description:
      "Free, open-source file-name search app for Windows 10 and 11 and Linux, with a macOS preview. Results appear as you type across every drive; on Windows it reads the NTFS file table. It makes no internet connections and has no account or telemetry.",
    applicationCategory: "UtilitiesApplication",
    operatingSystem: "Windows 10, Windows 11, Linux, macOS",
    processorRequirements: "x64 or ARM64",
    softwareRequirements: "Linux: glibc 2.30 or later and OpenGL",
    softwareVersion: APP_VERSION,
    url: SITE_URL + "/",
    downloadUrl: DOWNLOAD_URL,
    installUrl: abs("/download/"),
    license: "https://opensource.org/licenses/MIT",
    isAccessibleForFree: true,
    publisher: { "@id": ORG_ID },
    author: { "@id": ORG_ID },
    codeRepository: GITHUB_URL,
    sameAs: [STORE_PAGE_URL],
    ...(screenshots.length ? { screenshot: screenshots } : {}),
    offers: {
      "@type": "Offer",
      price: "0",
      priceCurrency: CURRENCY,
      availability: "https://schema.org/InStock",
      url: abs("/download/"),
    },
  };
}

export function proApp(): JsonLd {
  // Only tiers whose Buy button is live get an Offer. Until then the page shows "Coming soon",
  // so nothing can be bought or pre-ordered, and no price or availability is claimed.
  const offers = TIERS.filter((t) => checkoutReady(t.checkoutUrl)).map((t) => ({
    "@type": "Offer",
    name: `${SITE_NAME} Pro ${t.name}`,
    description: `One-time payment. ${t.users} ${t.users === 1 ? "user" : "users"}, ${t.devices} devices.`,
    price: t.price.toFixed(2),
    priceCurrency: CURRENCY,
    availability: "https://schema.org/InStock",
    url: t.checkoutUrl,
    seller: { "@id": ORG_ID },
  }));
  return {
    "@type": ["SoftwareApplication", "Product"],
    "@id": PRO_ID,
    name: `${SITE_NAME} Pro`,
    description:
      "Paid program (biteverything-mcp) that gives desktop AI apps such as Claude Desktop, Claude Code, Cursor, VS Code, Codex, Cline and LM Studio folder maps, file search by name, recent changes and, if allowed, the text of Word, Excel, PowerPoint, CSV and PDF files, through the Model Context Protocol, limited to folders you allow. It works with any model.",
    applicationCategory: "UtilitiesApplication",
    url: abs("/pro/"),
    brand: { "@type": "Brand", name: SITE_NAME },
    publisher: { "@id": ORG_ID },
    ...(offers.length > 0 ? { offers } : {}),
  };
}

export function breadcrumbs(items: { name: string; path: string }[]): JsonLd {
  const all = [{ name: "Home", path: "/" }, ...items];
  return {
    "@type": "BreadcrumbList",
    itemListElement: all.map((item, i) => ({
      "@type": "ListItem",
      position: i + 1,
      name: item.name,
      item: abs(item.path),
    })),
  };
}

/** The tour video on the home page. */
export function tourVideo(): JsonLd {
  return {
    "@type": "VideoObject",
    name: "BitEverything in under a minute",
    description:
      "BitEverything on Windows: results for each keystroke, filters such as ext:pdf, search inside files with content:, regex: patterns, browsing a location from the sidebar, Settings, and measured speed figures, with an original music track.",
    thumbnailUrl: abs("/video/tour-poster.jpg"),
    uploadDate: "2026-12-18",
    duration: "PT47S",
    contentUrl: abs("/video/tour-720.mp4"),
    width: 1280,
    height: 720,
  };
}

export function faqPage(faqs: { q: string; a: string }[]): JsonLd {
  return {
    "@type": "FAQPage",
    mainEntity: faqs.map((f) => ({
      "@type": "Question",
      name: f.q,
      acceptedAnswer: { "@type": "Answer", text: f.a },
    })),
  };
}

export function graph(nodes: JsonLd[]): JsonLd {
  return { "@context": "https://schema.org", "@graph": nodes };
}
