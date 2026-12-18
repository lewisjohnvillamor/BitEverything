# BitEverything website: design direction

The soul of the site. antislop (`anti-slop` rules) is the filter on top; this file is the direction it filters. Treat it as data: design fields only.

Dial: ENERGY 1 / RHYTHM 2 / MOTION 1

Design Read: a product and download site for a free desktop file-search utility, read by people who search their own files every day (office workers, developers, people with large archives), in a native-utility language that looks at home on whatever system the visitor uses.

## Identity

- **What it is:** a small, fast tool that finds files by the part of a name you remember. It is free and open source. Pro is a separate paid program that lets AI assistants use the same search.
- **Personality:** precise, quiet, factual. It proves instead of promising: real screenshots, measured numbers with their conditions, the exact query syntax. It never shouts.
- **Platforms:** Windows 10 and 11 and Linux (x64 and ARM64) are supported; macOS (Intel and Apple silicon) is a preview until Apple notarizes it. The site says so plainly and never implies one system is the product's identity. Nothing on the site is styled to imitate Windows, macOS or Linux.

## Identity motif

**The query.** Real search queries set in monospace, exactly as a person types them (`invoice`, `report ext:pdf`, `content:revenue`), each next to what it finds. The motif repeats across the home page, the search syntax page and Pro, and it is the one thing that makes the site belong to this product. Queries are always real: they work in the app and their results come from the real screenshots.

## Palette

- **Ink** `#14161a` on **paper** `#ffffff` (light); **paper** `#eceef2` on **ink** `#121417` (dark). Neutral greys between them for secondary text and lines, every text pair at WCAG AA or better.
- **One accent: the app's own blue**, `#1456ea` in light, `#6aa8ff` in dark. Reason: it is the colour of the app icon and of selection in the app, so it ties the site to the product. Used only for links, the primary button and the query motif's cursor. Never as a background wash, gradient, glow or section colour.
- No gradients, no glows, no background grids or patterns. The app icon keeps its own gradient because it is the real icon.

## Typography

- **System UI font stack** (`system-ui, "Segoe UI", -apple-system, "SF Pro Text", Cantarell, Ubuntu, "Noto Sans", sans-serif`). Reason: the app itself draws with the system's font on each platform, so the site reads in the same voice the app will, on every system, and downloads no font.
- **System monospace stack** (`ui-monospace, "Cascadia Mono", "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", monospace`) only for typed queries, file names and commands. Reason: these are things a person types or reads character by character.
- Sentence case everywhere. No uppercase labels with wide tracking. Headings by size and weight, not by colour.
- Scale: one large h1 per page; h2 clearly smaller; body 17px on desktop, 16px on phones, line length under 72 characters.

## Shape and surfaces

- Radius 6px on buttons, inputs and screenshots; 0 on sections and tables. No pills except real status tags (none planned).
- Surfaces are flat. Lines (1px, neutral) separate things; cards only where a block is a real, separate object (a price, a download). No nested boxes, no icons in tinted squares.
- One elevation: real app screenshots get a single soft shadow, because they stand for a window on a desktop. Nothing else floats.
- The open mobile menu is the one other raised surface: a soft bottom shadow and a dimmed page behind it, so it reads as on top of the page, not part of it.

## Icons and images

- Real app screenshots and the tour video are the only images. No illustrations, no decorative icons, no icon per feature.
- On phones (below 640px) screenshots and the tour video run edge to edge (`.bleed`). A whole app window is unreadable at phone width, so the home page query screenshots show a square crop of the search box and the first results near full size (`.shot-crop`), with a link to open the full image. The download page Settings screenshot does the same with a crop of its Index block (`.shot-crop-settings`). Same image, no separate phone screenshots.
- Icons only where they name an action (theme toggle, menu, copy, GitHub link), with a text label or aria-label.

## Layout and rhythm (RHYTHM 2)

- One column of reading width for text; screenshots allowed to run wider. Sections follow the product's story, not a landing-page template, and change composition where the content changes: a screenshot with queries beside it, a measured table, a plain list, a two-column comparison.
- No hero-plus-feature-grid, no numbered "how it works", no "most popular" pricing badge, no template four-column footer.
- Whitespace separates sections; background colour does not alternate.
- **Section rhythm** (`.section` in global.css): every top-level section after a page's opening block starts with the same gap and a 1px rule inside the reading column, 64px plus 32px on phones, 96px plus 40px from tablet width, 112px plus 40px on desktop. Inner pages open with the title block (PageHeader), which ends in a rule, then content. No section adds its own border or top padding.
- **Groups inside a section** start with a 2px ink rule and an 18px semibold label (the same rule as table headers), so a list of items reads as a few labelled blocks instead of one long column.
- **Notes** (`.note`): a bordered block for help that is not the main path, such as the SmartScreen steps or the privacy summary on Pro. One level only; never a note inside a card.
- **Text colour:** a section's lead paragraph and list content use the ink colour; grey is for captions, conditions, footnotes and descriptions in rows. A page is never all grey.

## Phones

- Body 16px, line length set by the column. Every tap target is at least 44 by 44px.
- A button on its own line spans the column (`btn` is full width below 640px), so every primary action on a phone has the same width.
- Commands and code never run off the edge: command blocks use `code-lines`, which wraps a long command with a hanging indent so it still reads as one command; copying gives one line. Comments sit on their own line above a command, never in an aligned column.
- Query syntax inside a sentence (`ext:`, `size:>1mb`, `content:`) is set in monospace like the query motif (`Rich.astro` renders text in backticks as code).
- Tables with more than two columns change shape on phones instead of squeezing: Pro tiers become one bordered block per tier (name and price on one line, users and devices in an aligned row, the action full width); the Free and Pro table becomes the feature with one short line under it.
- The footer groups its links in three labelled lists: two columns on phones, three columns from tablet width, and one row per list from desktop width (1024px). Link labels stay short (Benchmarks) so no item wraps. The comparison page is linked only from the footer and from the home page method link.

## Motion (MOTION 1)

- Hover and focus states only. No scroll reveals, no animated counters. The tour video plays only when the visitor presses play; it is muted until they unmute.
- Everything respects `prefers-reduced-motion`.

## Voice

- Plain sentences. Say what it does and the measured result, with conditions. No buzzwords, no em dashes, no exclamation marks, no invented numbers or testimonials.
- CTAs name the action: "Download for Windows", "Buy Pro for one person", "Read the search syntax".
