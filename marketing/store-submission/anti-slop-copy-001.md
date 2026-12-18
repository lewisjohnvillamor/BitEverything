# antislop copy pass 001: README and Store listing

Mode: During (session override). Skills applied: antislop-copywriting, with core rules R-02, R-15, R-16, R-17, R-36 and R-38. Facts come only from the existing text, docs/privacy.md and the owner's platform decision. No number was added; one existing number was reworded (README relaunch time, same figure and source).

Files edited: `README.md`, `packaging/msix/listing.md`, `marketing/store-submission/listing/en-us/short-description.txt`, `description.txt`, `features.txt`, `marketing/store-submission/certification-notes.txt`, `runfulltrust-justification.txt`, and the counts table in `SUBMISSION.md`. Unchanged after review: `whats-new.txt`, `search-terms.txt`, `copyright.txt`, `developed-by.txt`, `additional-license-terms.txt`.

## Before and after

1. Short description (Store file and packaging/msix/listing.md)
   - Before: "... Instantly, privately, offline."
   - After: "... Results as you type, all offline."
   - Why: a three-word fragment run (rule of three, staccato) and an unmeasured "instantly". 96 characters, under the 100 planned.
2. README opening
   - Before: "Free, open source (MIT), and it never connects to the network."
   - After: "It is free and open source (MIT), and it makes no internet connections." plus a new line: "BitEverything runs on Windows 10 and 11 today. macOS and Linux versions are in testing and will be supported later."
   - Why: network wording (the app does listen on 127.0.0.1) and the owner's platform decision.
3. README Download
   - Before: macOS and Linux rows looked as supported as Windows.
   - After: rows read "macOS (Intel and Apple silicon), in testing" and "Linux (x64), in testing", and the intro says the builds exist only as CI artifacts and full support comes later. The quick-search shortcut row now reads "(Windows; macOS and X11 in testing)".
4. README Features
   - Before: every bullet opened with a bold label ("**Fast first index on Windows.**", "**Filters:**", "**Windows 11 look:**") and the last read "**No account, no telemetry, no network connections.**"
   - After: plain sentence-case bullets with no bold lead-ins. The relaunch figure now reads "In the head-to-head, a relaunch reached a complete index of 2.46 million entries in 0.61 s." Last bullet: "No account, no telemetry, no internet connections."
   - Why: inline-header lists and boldface overuse (R-36). "Fast" labels were swapped for the measured fact.
5. README Performance: "**At scale:** with 179 million entries" became "With 179 million entries" (inline-header label).
6. README Privacy: "makes no network connections" became "makes no internet connections. It listens only on this computer's loopback address (127.0.0.1), so that `bite` and BitEverything Pro on the same computer can search its index." (wording from docs/privacy.md).
7. description.txt
   - "Search the way you think:" became "How to search:" (slogan heading).
   - "Private by design: no account, no telemetry, no advertising and no network connections." became "BitEverything has no account, telemetry or advertising, and it makes no internet connections." (colon-reveal slogan, network wording).
8. features.txt: "No account, no telemetry, no network connections" became "No account, no telemetry, no internet connections".
9. packaging/msix/listing.md
   - "so the first search after starting is instant" became "so it is ready to search again soon after it starts" (unmeasured "instant"; matches description.txt).
   - "Add whole drives with one click. C:, D: and external drives together." became one sentence ("..., so C:, D: and external drives are searched together.").
   - Features line "Instant search as you type", "Saved index for instant startup" became "Search as you type", "Index saved between launches".
   - Search terms synced to `search-terms.txt`, which drops "everything search" (another brand; SUBMISSION.md says no other brands).
   - Certification note "It makes no network connections." became "It makes no internet connections; it listens only on 127.0.0.1, for the bite command-line tool in the same package."
10. certification-notes.txt: "No account, sign-in or network service is needed, and the app makes no network connections; the only socket is on loopback (127.0.0.1)" became "No account, sign-in or online service is needed, and the app makes no internet connections. It listens only on loopback (127.0.0.1)".
11. runfulltrust-justification.txt: "makes no network connections beyond that loopback port" became "makes no internet connections; that loopback port is its only socket."
12. SUBMISSION.md counts: description 1,693 to 1,688; short description 93 to 96; feature 15 length 48 to 49 (16 features, longest 74); certification notes 1,831 to 1,864 (the old 1,831 was already stale: the previous file measured 1,867); runFullTrust justification 1,166 to 1,180. All within limits (10,000 / 1,000 and under 100 planned / 200 per feature / Partner Center notes).

Store files stay Windows-only because the MSIX package is Windows-only; they make no macOS or Linux claim.

## Delivery Gate (scoped report: copy pass)

Scope: the eight files listed above. Evidence commands ran over `README.md packaging/msix/listing.md marketing/store-submission/listing/en-us marketing/store-submission/certification-notes.txt marketing/store-submission/runfulltrust-justification.txt`.

- R-02 PASS: a grep for the em dash character (U+2014) and for " -- " returns no lines. No actorless passive or chatbot phrasing added; sentences read aloud as plain statements.
- R-15 PASS: `grep -rni -E "get started|learn more|try now|explore|discover"` returns no lines. The only calls to action are specific links (Watch the tour (47 seconds), Download, build from source).
- R-16 PASS: `grep -rni -E "AI.powered|next.generation|revolutionary|seamless|cutting.edge|intelligent|ultimate|powerful|effortless"` returns no lines; `grep -rni "instant"` returns no lines (three unmeasured "instant" claims removed).
- R-17 PASS: every number present (7.1 s, 17.2 s, 0.61 s, 2.46 million, 179 million, 9.8 GB, 45 MB, 1.8 s, 8.3 s, 78 s, 64 MiB, 47 seconds) was already in the text and traces to docs/headtohead.md, docs/startup.md or the tour video; no number was added. README link list unchanged (`diff` of all `](...)` targets before and after: identical; 9 `##` sections before and after).
- R-36 PASS: no new claim. Network wording narrowed to "no internet connections" plus the 127.0.0.1 listener stated in docs/privacy.md; `grep -rni "network connection"` returns no lines. macOS and Linux are no longer presented as supported.
- R-38 PASS: the one placeholder, "Coming soon." for the Store row in README, is labeled as such. No invented feature, person or testimonial.

Copywriting skill checklist:

- No fabricated numbers, names, dates or claims: PASS (see R-17, R-36).
- Buzzwords and empty AI vocabulary: PASS, `grep -rni -E "unlock|elevate|empower|delve|robust|countless|myriad|serves as|boasts|in order to"` hits only "unlocked" in its literal license sense (listing.md line 37, certification-notes.txt line 1).
- No em dashes: PASS (R-02 above).
- No excessive quotation marks: PASS; quotes remain only around search syntax and the SmartScreen dialog text.
- No all-caps emphasis: PASS, `grep -rnE "\b[A-Z]{4,} [A-Z]{3,}\b"` returns no lines.
- Actors named: PASS; new sentences name BitEverything, the app or the builds as subject.
- CTAs specific: PASS (R-15).
- No AI-rhythm tells: PASS; the "Instantly, privately, offline." trio was the one found and is gone.
- No manufactured suspense: PASS; "Search the way you think:" and "Private by design:" removed.
- No participial tack-ons, mic-drop closers or summary echoes: PASS on read-through.
- No chatbot openers, reader address, audience sweeps, straw men, concessions or cutoff disclaimers: PASS on read-through.
- No keynote cadence or exclamation marks: PASS, `grep -rn "[a-z]!"` outside code returns no lines.
- Plain verbs and real quantities: PASS ("millions of files" stays, backed by the 2.46 million and 179 million runs).
- Headings label content: PASS; README keeps its fixed sections (README carve-out); "How to search:" and "Made for Windows:" label their lists.
- No temporal runway clichés: PASS on read-through.
- Sentence case in list items: PASS, `grep -nE "^([A-Z][a-z]+ ){3,}" features.txt` returns no lines.
- Voice present: PASS; the existing plain, factual voice is kept.
- Read aloud: PASS.

Untouched blocks (outside this edit): Purpose-Gate, Liveliness and visual Craftsmanship blocks are N/A for a text-only pass; the site/ folder was not touched.
