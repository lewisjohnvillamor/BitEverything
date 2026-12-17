import type { APIRoute } from "astro";
import { SITE_URL } from "@/config";

// Every crawler is welcome, including AI search and training crawlers, so
// assistants can find and cite accurate information about BitEverything.
const agents = [
  "GPTBot",
  "OAI-SearchBot",
  "ChatGPT-User",
  "ClaudeBot",
  "Claude-Web",
  "Claude-SearchBot",
  "PerplexityBot",
  "Google-Extended",
  "Applebot-Extended",
  "CCBot",
];

export const GET: APIRoute = () => {
  const lines = [
    "User-agent: *",
    "Allow: /",
    "Disallow: /thanks/",
    "",
    ...agents.flatMap((a) => [`User-agent: ${a}`, "Allow: /", "Disallow: /thanks/", ""]),
    `Sitemap: ${SITE_URL}/sitemap-index.xml`,
    "",
  ];
  return new Response(lines.join("\n"), { headers: { "Content-Type": "text/plain; charset=utf-8" } });
};
