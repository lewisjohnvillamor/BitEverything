# antislop delivery 001: BitEverything website redesign

Mode: DURING (session override). Direction: `site/DESIGN.md`, filtered by antislop R-01 to R-40 with the ui, layoutmobile, human and copywriting skills.

## Design Read

Reading this as: a product and download site for a free desktop file-search utility, for people who search their own files every day (office workers, developers, people with large archives), in a native-utility language that looks at home on whatever system the visitor uses, dial ENERGY 1 / RHYTHM 2 / MOTION 1.

## Dials

- ENERGY 1: quiet, factual; one large h1 per page, no colour washes, no gradients, no decoration.
- RHYTHM 2: consistent system (lines, left-column section titles) with deliberate breaks: query tabs, a measured table beside its conditions, a full-width video, a grouped plain list, a two-column Pro block, a closing row.
- MOTION 1: hover and focus states only. No scroll reveals. The tour video plays only on the visitor's press. The only animation is the license loading spinner, which stops under `prefers-reduced-motion`.

## Decisions and their reasons (R-31)

- Colour: ink `#14161a` on paper `#ffffff`, paper `#eceef2` on ink `#121417`, greys `#565b66` / `#a3a9b4`; one accent `#1456ea` (dark `#6aa8ff`) because it is the app icon's blue and the app's selection colour. Used only for links, the primary button, focus rings and the query caret.
- Layout, home: opens with the h1 and the query tabs (four real queries beside their real screenshots) because the product is "type part of a name, see results", then proof (measured table beside its conditions), the tour, a grouped list of what else it does, Pro, FAQ and one closing row.
- Layout, download: Windows first as the supported system, with the installer and the ZIP described in two boxes and one button named for the page it opens (the Desktop builds on GitHub while no release exists, the latest release once one does), because both files are on that one page; macOS and Linux in their own "in testing" section, so no visitor mistakes a test build for a supported one.
- Layout, pricing: the owner's Free/Pro toggle stays; Pro tiers are one comparison table (rows are tiers, columns users, devices, price) because the tiers differ only in seats, and the features are listed once below.
- Layout, Pro: a "you ask / the assistant gets" pair (the prompt is a plain quoted sentence, not the query motif, because it is not a BitEverything query), a table of what an assistant can reach (permissions are the buyer's real question), then the real five-step setup as a plain ordered list with commands.
- Layout, compare: whole-volume table beside the per-query table from `docs/headtohead.md`, so each typed query sits next to its time; method and caveats side by side.
- Layout, search syntax: the examples table is the motif itself ("You type / It finds"); filters, ordering, command line and keys follow as reference lists.
- Layout, privacy and terms: a single reading column under 72 characters; the refund draft is a dashed box labelled "Draft, not yet final".
- Layout, thanks, recover, 404: one bordered box per state or form; 404 lists the pages that exist.
- Typography: system UI stack and system monospace stack from DESIGN.md, because the app draws with the system font and the site downloads none; mono only for typed queries, file names and commands; sentence case, no uppercase labels.
- Spacing: rem scale with body 16px on phones and 17px from 768px (root at 106.25%); section gaps vary (48 to 128px) to set rhythm, padding halves on phones.
- Cards: only for real separate objects (the two Windows downloads, the free plan, the license state, the recover form, the "you ask" pair); every other group is separated by 1px lines or whitespace.
- Icons: none decorative; Lucide removed from the project. Inline SVG only for actions: GitHub link, theme toggle, menu open/close, all with labels.
- Images: real app screenshots and the real tour video only, the only elements with a shadow (they stand for a window). Open Graph image switched from the promo card (grid background, pill labels, a "< 10 ms" claim) to the real `invoice` screenshot.
- Motion: the old IntersectionObserver autoplay and `loop` removed; the video keeps `controls`, `poster`, `muted`, `playsinline`, `preload="metadata"`.
- Radius: 6px on buttons, inputs, boxes and screenshots; 0 on sections and tables; no pills.
- Platform wording: Windows 10 and 11 supported today; macOS and Linux "in testing, will be supported later, test builds only" on home, download, FAQ, footer, search syntax keys, JSON-LD (`operatingSystem: "Windows 10, Windows 11"`), `llms.txt` and `llms-full.txt`. Nothing is styled after Windows.

## Removed slop

Eyebrow pill above the home h1 and eyebrows on every page header; uppercase tracked labels (FEATURES, A QUICK TOUR, HOW IT WORKS); twelve identical Lucide feature cards in tinted squares; the numbered 3-step how-it-works; four stat cards; the three pricing cards and the "Most devices per user" badge; the gradient CTA band; the gradient headline text and hero glow; the 4-column footer; arrows on buttons; the blurred sticky header; self-hosted Inter (files, preload, footer credit, `/fonts` cache rule); tour autoplay on scroll; pill badges for assistant names; the amber alerts; the unused shadcn components (accordion, alert, badge, button, card, input, label, separator, table, tabs) and the `lucide-react` and `tw-animate-css` packages.

## Delivery Gate

### Block 1: Hard Gate (all must be "no")

- R-02 no: a grep for U+2014 over `src`, `public` and `dist` (astro, tsx, ts, css, html, txt, md) finds nothing; `docs/privacy.md` has 0.
- R-03 no: Playwright at 390x844 and 1440x900, light and dark, all 11 pages: `scrollWidth <= innerWidth` on all 44 loads; also none at 320, 600, 768, 1024, 1280. Re-checked after revision 1 at 320, 390, 768 and 1440 in both themes: 88 loads, no page overflow. Non-inline tap targets under 44px on every page at 390: only the visually hidden skip link.
- R-17 no: every number comes from `docs/headtohead.md` (tables, per-query times, conditions), `docs/startup.md` (179 million entries, 45 MB, 9.8 GB, 1.8 s, 78 s) or `src/config.ts` (prices, users, devices, version).
- R-18 no: no testimonials section exists.
- R-23 no: no new logo, avatar or illustration; the existing app icon and real screenshots only.
- R-24 no: nav items Download, Pro, Pricing, Compare, Search syntax all navigate (clicked: `/download/`, `/pro/`, `/pricing/`, `/compare/everything/`, `/docs/search/`, each with `aria-current`); footer internal links return 200.
- R-25 no: in-browser scan of 953 text nodes per theme across all pages: lowest 5.92:1 light (white on `#1456ea`), 7.15:1 dark; 0 fails. contrast-check.py: body 18.11 / 15.88, secondary 6.81 / 7.81, secondary on muted 6.24 / 7.15, links 5.92 / 7.61, errors 6.54 / 8.08, control borders 3.21 / 3.76.
- R-26 no: every control acts (click-through below); the three Buy buttons are disabled "Coming soon" with a `// TODO` in `PricingPlans.tsx` while the Polar links contain REPLACE; the Pro download step says "coming soon" in text, not as a dead button.
- R-27 no: /thanks/ has loading ("Preparing your license" with spinner), ready, revoked (410), timeout and missing states; /recover/ has empty/invalid error, sending, service failure and success states.
- R-28 no: FAQs are product questions (NTFS indexing, content: search, Everything comparison, Pro tiers, license recovery).
- R-32 no: skip link focused by first Tab; query tabs move with arrows/Home/End; pricing toggle and FAQ work with Enter; mobile menu closes on Escape and returns focus; focus ring 2px accent outline, seen in `focus-query-tab.png`, `focus-pricing-toggle.png`. Every sideways scroller is a focusable labelled region (`tabindex="0"`, `role="region"`, `aria-label`): the three compare tables, the home table, the commands on home, Pro, search syntax and /thanks/. At 320px Tab reached all of them on /, /pro/, /compare/everything/ and /docs/search/, each showed the 2px outline, and arrow keys scrolled them (`focus-region-320.png`).
- R-33 no: every change is in source files; no patch scripts.
- R-34 no: 22 light and 22 dark loads with no console errors, theme toggle switches, saves and survives reload; contrast passes in both. One `theme-color` meta follows the site's theme, not only the system: on all 88 re-check loads it was `#ffffff` light and `#121417` dark, and at 390px it went `#ffffff` on load, `#121417` after the toggle, stayed `#121417` after reload with the system set to light, `#ffffff` after toggling back, and followed the system again once nothing was saved.
- R-35 no: `npm run build` completes (11 pages, one expected warning about the unset `PUBLIC_LICENSING_URL`), re-run after revision 1; `tsc --noEmit` clean (exit 0); the `astro preview` servers used for the checks (pid 2084, then pid 10308) were stopped with `astro preview stop` before this report was finished, and no preview server is running; click-through recorded below; console errors only from the mocked 500 and 410 responses used to test error states.
- R-36 no: claims carry conditions ("one runner, one run"); no compliance or customer claims; "answers in milliseconds" rests on the measured 1.9 to 26 ms. The word "instant" is gone (`grep -ri instant dist` finds nothing): the relaunch claim is the measured 0.61 s on 2.46 million files and folders, and llms.txt says a relaunch does not rescan. The Pro network row says Pro connects to the licensing service only if you activate a license online, as `docs/privacy.md` says. Pro JSON-LD carries an Offer only for a tier whose Buy link is live; with every Polar link still a placeholder it has no `offers` and no `PreOrder` (`grep -r PreOrder dist` finds nothing; JSON-LD on every page parses).
- R-37 no: built from `site/DESIGN.md`.
- R-38 no: the four home queries are the exact queries visible in the screenshots (`invoice`, `report ext:pdf`, `content:revenue ext:txt`, `regex:^IMG_41[0-4]\d\.jpg$`); the per-query table copies `docs/headtohead.md`. The memory setting is named as the app names it, Use less memory, on every page that mentions low-memory mode (home, download, compare, FAQ, llms-full.txt, the Settings alt text), and the Settings caption says to turn it on rather than that it is on, since the screenshot shows it Off.
- R-39 no: `cursor: pointer` set once in the base layer for `a[href]`, enabled buttons, summary, tabs and radios; `not-allowed` on disabled (Buy buttons measured `not-allowed`); icon buttons have `aria-label`; the email field has a visible `<label>`; every page has `lang`, a unique `<title>`, header/nav/main/footer and one h1; reduced-motion rule stops animation; viewport allows zoom.
- R-40 no: every `<img>` has width and height (checked in `dist`), the video has 1280x720 and `aspect-video`; the first home screenshot is an eager `<img>` with `fetchpriority="high"`; no external scripts in `<head>`; no performance score reported (not measured).

### Block 2: Purpose-Gate (all must be "no")

- R-01 no: no gradients or glows on the site; the app icon keeps its own gradient because it is the real icon.
- R-04 no: no feature icons; action icons only (GitHub, theme, menu), with labels.
- R-06 no: monospace only for typed queries, commands and file names at body size; no uppercase tracked labels; system stacks with the written reason above.
- R-07 no: no background pattern or grid.
- R-08 no: no arrows on any button.
- R-09 no: no badges or pills; "Draft" on terms is plain text inside a dashed box because the refund policy really is a draft.
- R-10 no: no backdrop blur anywhere (removed from the header).
- R-12 no: one shadow, on screenshots and the video only, as the window-on-a-desktop elevation.
- R-13 no: no glow.
- R-14 no: features are a grouped definition list, not cards; Pro points are a permissions table.
- R-19 no: only hover/focus transitions and the loading spinner; video waits for a press (checked: still paused after scrolling into view).
- R-22 no: no illustrations.

### Block 3: Liveliness (all must be "yes")

- Dials set: yes, ENERGY 1 / RHYTHM 2 / MOTION 1, from DESIGN.md.
- Output matches dials: yes; sections share lines and a left title column but change composition (tabs, table beside text, video, grouped list, two-column Pro, closing row); nothing moves on its own.
- One focal point per screen: yes; h1 plus the query tabs on home, the h1 on inner pages, the tier table on pricing.
- Whitespace structural: yes; 96 to 128px between home sections on desktop, about half on phones, with 1px lines where a section changes subject.
- One deliberate accent: yes; app blue on links, primary buttons, focus ring and the query caret only.
- Identity motif: yes; real queries in monospace with the blue caret, next to what they find, on home (tabs), compare (per-query times) and search syntax (examples table). The assistant prompt on home and Pro is a plain quoted sentence, because it is not a BitEverything query and has no screenshot behind it.
- Design Read declared before building: yes, line above.

### Block 4: Craftsmanship and Quality Locks (all must be "no")

- C-1 no: every major decision has a reason above.
- C-2 no: every control does its job (list below).
- C-3 no: sections follow the product story; how-it-works, stat cards and the CTA band are gone.
- C-4 no: 44 page loads, two themes, five extra widths, keyboard checks, all states of /thanks/ and /recover/ exercised.
- C-5 no: numbers come from the repository's docs with their conditions.
- R-05 no: no hero-plus-card-grid, no 3-step, no three pricing columns, no 4-column footer (one row of links), sections vary.
- R-11 no: 6px radius on controls and boxes, 0 on sections and tables, no pills.
- R-15 no: CTAs name the action: "Download for Windows", "Read the search syntax", "Compare Pro tiers, from $29", "Read the setup steps", "Open the Windows builds on GitHub" ("Open the latest release on GitHub" once a release exists), "Open the test builds on GitHub", "Email my license". Each label names what the click does: no Download label points at a page that is not a file.
- R-16 no: no buzzwords; copy states what the app does and the measured result.
- R-20 no: the query motif and the real screenshots tie the page to this product; with another name the queries and numbers would not fit.
- R-21 no: light default follows the system setting, with a working toggle.
- R-29 no: two neutrals plus one accent; the destructive red appears only in form errors.
- R-30 no: no imitation of another product's site; no OS imitation.
- R-31 no: reasons recorded above.

### Skill checklists

- antislop-ui: palette from DESIGN.md, accent at key moments, no emoji, sections vary, no bento/terminal/three columns/stripes, no nested boxes, nothing above the h1, every control real, motion within MOTION 1, one shadow, no dots, real numbers, honest placeholders (`email@example.com`), states name cause and next step, media sized: all yes.
- antislop-layoutmobile: distinct mobile states (stacked tabs, tier rows as blocks, examples table as rows), checked at 320/390/600/768/1024/1280/1440, mobile type and padding steps, grids collapse (`min-width: 0` on grid items), 44px targets, labelled "Menu" button instead of a bare hamburger, compact 60px header: all yes.
- antislop-human: contrast computed (script and in-browser), 3:1 control borders, visible focus in both themes, keyboard operation, all states perceivable in text, 200% zoom reflows (rem type, no clipping containers), pointer cursors in the base layer: all yes.
- antislop-copywriting: no invented facts, no buzzwords, no em dashes, no all-caps, actors named, specific CTAs, no rhythm or suspense tells, sentence case: all yes.

## Click-through (R-35), Playwright, Chromium 1243, against `astro preview`

- Desktop nav Download / Pro / Pricing / Compare / Search syntax -> each opens its page with `aria-current="page"` on the matching link.
- Tab then Enter on "Skip to content" -> link focused and visible, URL hash `#main`.
- Theme toggle -> dark on, saved `dark`, still dark after reload, label "Switch to light theme"; again -> light.
- Query tabs filters / content / regex / invoice -> each sets `aria-selected=true` and shows only its panel; ArrowDown from invoice -> focus and panel move to filters; End -> regex.
- Tour video -> on load paused, autoplay false, muted, controls, no loop; still paused after scrolling into view; play -> plays (1.40 s) and stays muted until unmuted.
- Home FAQ -> 8 of 8 open on click, first closes on second click; Enter on a focused summary toggles it.
- Home "Download for Windows" -> `/download/`; "Read the search syntax" -> `/docs/search/`; "See how Pro works" -> `/pro/`; "Compare Pro tiers" -> `/pricing/?plan=pro`; "Per-query times, method and caveats" -> `/compare/everything/`.
- Pricing on load -> Pro panel shown; click "Free app" -> Free shown, Pro hidden, URL `?plan=free`; Enter and ArrowRight work by keyboard; click Pro -> Pro shown, `?plan=pro`; load `?plan=free` -> Free shown.
- Pricing Buy buttons (3) -> disabled, "Coming soon", cursor not-allowed.
- Pro "Read the setup steps" -> `#setup`, section at 85px under the sticky header; "Compare Pro tiers, from $29" -> `/pricing/?plan=pro` with Pro shown.
- Download page: one Windows button, "Open the Windows builds on GitHub", and "Open the test builds on GitHub" -> the Desktop builds workflow on GitHub (no release yet, as the page says); the installer and ZIP boxes are descriptions only. Caption under Settings reads "Settings: turn on Use less memory for very large collections."
- Recover empty submit -> "Enter the email address you used at checkout.", `aria-invalid=true`; "not-an-email" -> same message; valid address while the service answers 500 -> button "Sending" and disabled, then "We could not reach the license service..."; service 200 -> "Check your inbox"; "Try another address" -> empty form again.
- Thanks without checkout_id -> "No purchase to show"; with checkout_id, first poll pending -> "Preparing your license", second poll -> "Your BitEverything Pro license (Professional tier)" with key BEPRO-TEST-0000; three copy buttons -> clipboard holds the key, the activate command and the setup command, label "Copied"; 410 -> "This license has been revoked".
- 404 "Pricing" -> `/pricing/`.
- Footer internal links -> all return 200.
- Mobile menu, light and dark -> opens (`aria-expanded=true`, label "Close"), Escape closes and returns focus to the button, outside tap closes, Close button closes, link "Search syntax" navigates; mobile theme toggle switches; tap "Free app" switches the pricing panel; tap a query tab switches the screenshot.
- Console: no errors on any of the 44 page loads; the only errors in the interaction run are the browser's resource messages for the deliberately mocked 500 and 410 responses.

Screenshots: `/tmp/claude-0/s/971444992948/scratchpad/antislop-shots/` (every page at 1440 and 390 in light and dark, focus states, open mobile menu, /thanks/ ready state).

## Revision 1: audit findings applied

All ten findings were checked against the source, the docs and the built pages before changing anything; all ten were correct.

1. "instant" (FAQ twice, llms.txt, llms-full.txt, pricing row): replaced with the measured relaunch (0.61 s to a complete index on 2.46 million files and folders, `docs/headtohead.md`), "from an index built from the NTFS file table", "File-name search as you type on every drive" and "so a relaunch does not rescan".
2. Download buttons: two "Download" buttons with one page as destination became one button named for that page. With a release, the button reads "Open the latest release on GitHub" rather than two direct-download buttons, because the release asset file names are not fixed anywhere in the repository and inventing them would make dead links.
3. Query motif on the assistant prompt: removed on home and Pro; the prompt is a quoted sentence in the body font.
4. "low-memory mode" now carries the app's label, Use less memory, on each page that uses it; caption and alt text fixed.
5. Pro network row: "Pro connects to the licensing service only if you activate a license online. After that it works offline."
6. Scroll regions: focusable, labelled regions (R-32 above).
7. theme-color: one meta, set from the resolved theme in the head script and updated by the toggle and the system-change listener (R-34 above).
8. JSON-LD: no Offer for a tier that cannot be bought (R-36 above).
9. Home meta description: 149 characters, "works offline" kept as "all offline". Other pages over 155 characters (download 168, search syntax 164, compare 160) were not in the findings and are unchanged.
10. Preview server: stopped (R-35 above).

Screenshots of the revision: `/tmp/claude-0/s/971444992948/scratchpad/pw2/` (download at 1440 light and 390 dark, Pro at 390 dark, a focused scroll region at 320).

## Result

Gate: PASS. No FAIL in any block. Not measured: Lighthouse and Core Web Vitals. Not exercised live: the 120-second /thanks/ timeout state (checked by reading the code; it shares the Note box used by the other states).
