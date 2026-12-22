# 5. Privacy, listing and Console forms

[User data policy](https://support.google.com/googleplay/android-developer/answer/10144311).

## Privacy policy: every app, also one that collects nothing
- [ ] In the Console **and** in the app, as a link or as text.
- [ ] A public web page that opens in every country. Not a PDF, not editable by others.
- [ ] Titled "privacy policy", and names the app or the developer as the listing does.
- [ ] Says what the app accesses, collects, uses and shares, with whom, how it is kept safe, how long it is kept, how it is deleted, and how to ask.

Search the app for one before anything else: `grep -rni privacy` over its sources and resources. A missing one is a blocker.

## Disclosure
If the app reads personal data in a way people would not expect, above all in the background:
- [ ] It says so on screen in normal use, before the permission: which data, for what, and when.
- [ ] The user agrees with a clear action. Going back is not agreeing.

Files, photos, contacts, location, messages, the list of installed apps and the screen are all personal data.

## Data safety form ([rule](https://support.google.com/googleplay/android-developer/answer/10787469))
- [ ] Filled in, also for "no data collected".
- [ ] Data used only on the phone is **not** "collected". Data sent off it is, also by an SDK.
- [ ] It matches the privacy policy and what the build can do. No `INTERNET` permission in the merged manifest is strong evidence that the app sends nothing itself.
- [ ] Data goes over HTTPS. No cleartext traffic allowed without a reason.
- [ ] No tokens, personal data or file contents in release logs. No secrets in the app.

## Account deletion ([rule](https://support.google.com/googleplay/android-developer/answer/13327111))
Only if accounts can be made in the app or from it:
- [ ] Deletion can be started in the app, **and** on a web page that does not need the app.
- [ ] The data goes too. Freezing the account is not deleting it.

## Store listing ([policy](https://support.google.com/googleplay/android-developer/answer/9898842))
- [ ] Title of 30 characters or fewer. No emoji, no ALL CAPS unless it is the brand.
- [ ] Title, icon and developer name: no price, offer, rank or Play programme ("free", "#1", "best", "new").
- [ ] Description: no lists of keywords, no unnamed testimonials, no comparison with other apps or brands.
- [ ] Every claim is true and can be shown. Screenshots show the real app.
- [ ] The core purpose behind each restricted permission is stated early and plainly.

## Only visible in the Console
Never mark these as passed from the code: privacy policy address, ads, app access for reviewers, content rating, target ages, data safety, permission declarations, health, financial features, government apps, and contact details.
