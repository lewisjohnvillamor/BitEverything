# BitEverything website

The public site for BitEverything and BitEverything Pro: a static [Astro](https://astro.build) site with [Tailwind CSS v4](https://tailwindcss.com) and [shadcn/ui](https://ui.shadcn.com) components, built for Cloudflare Pages.

Pages are plain HTML. Only four small parts load JavaScript as React islands: the Free/Pro toggle on `/pricing/`, the license page `/thanks/`, the form on `/recover/` and the mobile menu (loaded only on narrow screens). The theme toggle is a few lines of plain script. There are no analytics, trackers or external fonts.

## Local development

Requires Node 22 (see `.nvmrc`).

```sh
cd site
npm ci
npm run dev        # http://localhost:4321
```

## Build

```sh
npm ci && npm run build   # output in site/dist
npm run preview           # serve dist locally
```

Screenshots are optimised at build time into AVIF and WebP (with a PNG fallback) at several widths.

## Deploy with Cloudflare Pages (Git integration)

1. In the Cloudflare dashboard: **Workers & Pages > Create > Pages > Connect to Git**, and choose the `BitEverything` repository.
2. Build settings:
   - Framework preset: **Astro**
   - Root directory: `site`
   - Build command: `npm ci && npm run build`
   - Build output directory: `dist`
3. Environment variables (Production, and Preview if wanted):
   - `NODE_VERSION` = `22`
   - `PUBLIC_SITE_URL` = the site's final address, e.g. `https://biteverything.pages.dev` or your custom domain. Used for canonical URLs, the sitemap, Open Graph tags, `robots.txt` and `llms.txt`.
   - `PUBLIC_LICENSING_URL` = the licensing Worker's real address. **Required for Pro.** The default, `https://biteverything-licensing.workers.dev`, is only a placeholder and not a valid Worker address (a `workers.dev` address has the form `<worker-name>.<account-subdomain>.workers.dev`), so left unset, `/thanks/` and `/recover/` call a host that does not exist. The build prints a warning while it is unset.
   - `PUBLIC_RELEASED` = `1` once a GitHub release is published. Unset (the default), every download button opens the Desktop builds workflow page, and the download page explains the GitHub sign-in and Artifacts steps. With `1`, each button links straight to its file at `https://github.com/lewisjohnvillamor/BitEverything/releases/latest/download/<stable name>`, using the stable names from the release workflow (`docs/releasing.md`), and the footer, JSON-LD and `llms.txt` point at the latest release. The names live in `src/data/downloads.ts`.
   - `PUBLIC_PRO_DOWNLOAD_URL` = where buyers download `biteverything-mcp`. While empty, `/pro/` and `/thanks/` say the download is coming soon.
   - `PUBLIC_POLAR_PERSONAL_URL`, `PUBLIC_POLAR_PROFESSIONAL_URL`, `PUBLIC_POLAR_TEAM_URL` = the Polar checkout links (see below).
4. Save and deploy. Every push to the production branch rebuilds the site; other branches get preview URLs.

All variables are read at build time, so redeploy after changing one. They are public values and end up in the HTML: never put secrets in them. `.env.example` lists them for local builds (copy it to `.env`).

## Publishing without Pages' asset upload

`scripts/publish-kv.mjs` publishes `dist/` to the same Pages project another way: it stores every file in a Workers KV namespace (`biteverything-site`) and deploys a small `_worker.js` that serves them, with the rules of `public/_headers`, clean URLs, `404.html` and byte ranges for the video. It needs a token with **Cloudflare Pages: Edit** and **Workers KV Storage: Edit**:

```
npm run build
CLOUDFLARE_API_TOKEN=... CLOUDFLARE_ACCOUNT_ID=... node scripts/publish-kv.mjs
```

The site was first published this way. The Website workflow (`wrangler pages deploy`) is the usual route and replaces it on its next run; once it does, the KV namespace can be deleted.

## Configuration

Everything configurable lives in [`src/config.ts`](src/config.ts): site URL, licensing URL, GitHub links, app version, the Pro tiers (prices, users, devices) and the Polar checkout links. Each value with a `PUBLIC_` variable can be overridden from Cloudflare Pages without editing code.

### Polar checkout links

In Polar, create one product per tier and a checkout link for each. Set each link's **success URL** to:

```
https://<your site>/thanks/?checkout_id={CHECKOUT_ID}
```

so that buyers land on `/thanks/`, which fetches their license from the licensing service. Then put the three links either in the `PUBLIC_POLAR_*` variables or directly in `POLAR_CHECKOUT` in `src/config.ts`. While a link still contains `REPLACE`, its Buy button shows **Coming soon** and is disabled.

### Licensing service

The licensing service is the `biteverything-licensing` Cloudflare Worker. For `/thanks/` and `/recover/` to work in production, set these on the Worker (in its `wrangler.toml` `[vars]` or in the dashboard), then redeploy it:

- `SITE_ORIGINS` = the site's origin(s), comma-separated, for example `https://biteverything.pages.dev,https://www.example.com`. The default is empty, which allows **no** browser calls, so both pages fail until this is set.
- `SITE_URL` = the site's address without a trailing slash, for the links in license emails. Empty leaves the links out.
- `MAIL_FROM` = the sender of license emails, on a domain verified in Resend, for example `BitEverything <licenses@example.com>`. Empty sends no email.
- `RESEND_API_KEY` secret (`npx wrangler secret put RESEND_API_KEY`). Without it no email is sent, so neither the purchase email that `/thanks/` mentions nor recovery emails go out.

Then set `PUBLIC_LICENSING_URL` on the site to the Worker's real URL (or its custom domain).

The site expects these endpoints on `PUBLIC_LICENSING_URL`:

- `GET /v1/claim?checkout_id=…`: `404 {"error":"pending"}` while the order is processing, `200 {"license":"BEPRO-…","tier":"personal|professional|team"}` when ready, `410` if revoked. `/thanks/` polls every 3 s for up to 2 minutes, then points the buyer to their email and `/recover/`.
- `POST /v1/recover` with JSON `{"email":"…"}`: the Worker answers `200 {"ok":true}` whether or not the address bought a license, so the page shows the same neutral confirmation on any 200. Any other status, or no answer (network error, CORS refusal), is a real fault: the page keeps the form and asks the visitor to try again or contact support.

## Security headers and caching

[`public/_headers`](public/_headers) sets a Content Security Policy, `X-Content-Type-Options`, `Referrer-Policy`, `Permissions-Policy`, frame protection and HSTS, and long-lived caching for hashed assets in `/_astro/` and fonts. `connect-src` allows the licensing origin; when `PUBLIC_LICENSING_URL` points elsewhere, the build rewrites that origin in `dist/_headers` automatically (see `astro.config.mjs`). The CSP allows inline scripts because Astro's island loader and the theme script are inline.

## SEO and AI answer engines

- Unique title, description and canonical URL per page; Open Graph and Twitter cards with a 1200×675 image.
- JSON-LD: Organization, WebSite, SoftwareApplication (free app), SoftwareApplication + Product with three Offers (Pro), FAQPage and BreadcrumbList.
- `sitemap-index.xml` from `@astrojs/sitemap` (excludes `/thanks/`, `/recover/` and the 404 page, which are also `noindex`).
- `robots.txt` allows all crawlers, including GPTBot, ClaudeBot, Claude-Web, PerplexityBot, Google-Extended and Applebot-Extended.
- [`/llms.txt`](https://llmstxt.org/) and `/llms-full.txt` give language models a concise, citable summary and the full facts.

The measured numbers come from `docs/headtohead.md` and live in `src/data/facts.ts`; FAQ text is in `src/data/faq.ts`. The privacy page renders `../docs/privacy.md` directly, so there is one source for the policy.

## Project layout

```
site/
  astro.config.mjs        Astro, React, Tailwind, sitemap, _headers origin rewrite
  public/                 _headers, favicons, web manifest, tour video
  scripts/generate-icons.mjs   regenerates the PNG favicons from ../assets/icon.svg
  src/config.ts           all settings
  src/components/ui/      shadcn/ui toggle group (the Free/Pro switch on /pricing/)
  src/components/         layout pieces and the React islands
  src/data/               facts, FAQ and screenshot metadata
  src/layouts/Base.astro  <head>, SEO tags, JSON-LD, header and footer
  src/pages/              one file per page, plus robots.txt, llms.txt, llms-full.txt
```

Add more shadcn/ui components with `npx shadcn@latest add <name>`; check that new files import `cn` from `@/lib/utils`.

## Before launch

- Confirm the refund policy on `/terms/` (currently marked **Draft**).
- Set the Polar checkout links and `PUBLIC_LICENSING_URL`, and the Worker's `SITE_ORIGINS`, `SITE_URL`, `MAIL_FROM` and `RESEND_API_KEY`.
- Set `PUBLIC_PRO_DOWNLOAD_URL` to the `biteverything-mcp` download.
- Publish a GitHub release, then set `PUBLIC_RELEASED` to `1` (a repository variable for the site workflow, or a Cloudflare Pages variable).
- Set `PUBLIC_SITE_URL` to the final domain.
