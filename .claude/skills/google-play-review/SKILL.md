---
name: google-play-review
description: Checks an Android app against Google Play's Developer Program Policies and product requirements before submission. Use when preparing a Google Play release, checking an Android app (Kotlin, Java, native, React Native, Expo or Flutter) for rejection risks, adding a permission, payment, ads, accounts or user content, or answering Play Console declarations. Not for the Apple App Store.
---

# Google Play review

Find what would get an Android app rejected, removed or held back on Google Play, with evidence from the app.

The rules here were read from Google's own pages on 22 December 2026. Play's policies change several times a year: before calling anything dated a blocker, open the linked page.

## How to review

1. **Build what Play gets.** New apps go up as an Android App Bundle, so run `bundleRelease`. An APK that builds proves nothing about the bundle.
2. **Run the checker** on it:

   ```bash
   python3 <this skill>/scripts/check_build.py --project <gradle project> --artifact <app-release.aab>
   ```

   It reads the bundle and the merged manifest, where permissions added by libraries show up. Each line is a lead to confirm, not a verdict.
3. **Read the rule files that apply.** Always 1, 2 and 5. Read 3 if the app sells anything, has ads, or asks for ratings. Read 4 if it has user content, AI, accounts, children, health, money, dating or gambling.
4. **Look at the code** behind each lead: what the permission is used for, what the user sees first, what leaves the phone.
5. **Report**, as below.

| File | Covers |
|---|---|
| [rules/1-release.md](rules/1-release.md) | Bundle, target API, 16 KB pages, memory, crashes, testing, developer verification |
| [rules/2-permissions.md](rules/2-permissions.md) | Restricted permissions, declarations, services, alarms |
| [rules/3-money.md](rules/3-money.md) | Billing, subscriptions, ads, ratings |
| [rules/4-content.md](rules/4-content.md) | User content, AI, children, health, finance, dating, gambling |
| [rules/5-privacy-listing.md](rules/5-privacy-listing.md) | Privacy policy, data safety, disclosure, account deletion, store listing, Console forms |

## Report

Sort findings into:

- **Blocker**: Play refuses the upload, or a rule is plainly broken. Needs proof from the app *and* the rule.
- **Risk**: a reviewer may object, or a deadline is coming. Give the date.
- **To do in Play Console**: cannot be seen in the code. Never report these as passed.
- **Passed**: what was checked, and how.

For each finding: the file and line or build output, the rule with its link, and the fix. If the evidence is missing, say what has to be checked instead of guessing. Never promise approval; Google decides.

## Not the App Store

Apple's rules do not carry over. On Play:

- naming iOS or Apple is not a violation by itself; misleading people about a link to them is;
- there is no App Tracking Transparency prompt; the advertising ID and data safety rules apply;
- there is no rule that social login needs a private alternative;
- account deletion must be possible in the app **and** on the web;
- high-risk permissions need a declaration in the Console, not a purpose string.

Do not copy an Apple finding into a Play review without a Play rule behind it.
