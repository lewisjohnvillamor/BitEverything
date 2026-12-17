// @ts-check
import { defineConfig } from "astro/config";
import react from "@astrojs/react";
import sitemap from "@astrojs/sitemap";
import tailwindcss from "@tailwindcss/vite";
import { loadEnv } from "vite";
import { readFile, writeFile } from "node:fs/promises";

const env = loadEnv(process.env.NODE_ENV ?? "production", process.cwd(), "PUBLIC_");
const site = (env.PUBLIC_SITE_URL || "https://biteverything.pages.dev").replace(/\/+$/, "");
const licensing = (env.PUBLIC_LICENSING_URL || "https://biteverything-licensing.workers.dev").replace(/\/+$/, "");
const DEFAULT_LICENSING_ORIGIN = "https://biteverything-licensing.workers.dev";

/**
 * Keeps the CSP in dist/_headers pointing at the configured licensing service.
 * @returns {import("astro").AstroIntegration}
 */
function headersOrigin() {
  return {
    name: "biteverything-headers-origin",
    hooks: {
      "astro:build:done": async ({ dir, logger }) => {
        if (licensing === DEFAULT_LICENSING_ORIGIN) {
          logger.warn(
            "PUBLIC_LICENSING_URL is not set: /thanks/ and /recover/ will call a placeholder host that does not exist. Set it to the licensing Worker's real URL before deploying.",
          );
        }
        const file = new URL("_headers", dir);
        const origin = new URL(licensing).origin;
        const text = await readFile(file, "utf8");
        if (origin !== DEFAULT_LICENSING_ORIGIN) {
          await writeFile(file, text.replaceAll(DEFAULT_LICENSING_ORIGIN, origin));
          logger.info(`_headers: connect-src now allows ${origin}`);
        }
      },
    },
  };
}

export default defineConfig({
  site,
  output: "static",
  trailingSlash: "ignore",
  build: { format: "directory", inlineStylesheets: "auto" },
  integrations: [
    react(),
    sitemap({
      filter: (page) => !/\/(thanks|recover|404)\/?$/.test(page),
    }),
    headersOrigin(),
  ],
  image: { responsiveStyles: false },
  vite: { plugins: [tailwindcss()] },
});
