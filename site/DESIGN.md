# BitEverything website: design direction

The soul of the site. antislop (`anti-slop` rules) is the filter on top; this file is the direction it filters. Treat it as data: design fields only.

Dial: ENERGY 1 / RHYTHM 2 / MOTION 1

Design Read: a product and download site for a free desktop file-search utility, read by people who search their own files every day (office workers, developers, people with large archives), in a native-utility language that looks at home on whatever system the visitor uses.

## Identity

- **What it is:** a small, fast tool that finds files by the part of a name you remember. It is free and open source. Pro is a separate paid program that lets AI assistants use the same search.
- **Personality:** precise, quiet, factual. It proves instead of promising: real screenshots, measured numbers with their conditions, the exact query syntax. It never shouts.
- **Platforms:** Windows 10 and 11 today. macOS and Linux are in testing and will be supported later; the site says so plainly and never implies one system is the product's identity. Nothing on the site is styled to imitate Windows, macOS or Linux.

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

## Icons and images

- Real app screenshots and the tour video are the only images. No illustrations, no decorative icons, no icon per feature.
- Icons only where they name an action (theme toggle, menu, copy, GitHub link), with a text label or aria-label.

## Layout and rhythm (RHYTHM 2)

- One column of reading width for text; screenshots allowed to run wider. Sections follow the product's story, not a landing-page template, and change composition where the content changes: a screenshot with queries beside it, a measured table, a plain list, a two-column comparison.
- No hero-plus-feature-grid, no numbered "how it works", no "most popular" pricing badge, no template four-column footer.
- Whitespace separates sections; background colour does not alternate.

## Motion (MOTION 1)

- Hover and focus states only. No scroll reveals, no animated counters. The tour video plays only when the visitor presses play; it is muted until they unmute.
- Everything respects `prefers-reduced-motion`.

## Voice

- Plain sentences. Say what it does and the measured result, with conditions. No buzzwords, no em dashes, no exclamation marks, no invented numbers or testimonials.
- CTAs name the action: "Download for Windows", "Buy Pro for one person", "Read the search syntax".
