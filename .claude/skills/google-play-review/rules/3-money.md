# 3. Payments, ads and ratings

## Payments ([policy](https://support.google.com/googleplay/android-developer/answer/9858738))
- [ ] Digital goods, features and subscriptions use Google Play Billing. Selling the app itself does too.
- [ ] Physical goods and services, bills, person-to-person payments, donations that are tax exempt, and online gambling must **not** use it.
- [ ] No link, button, web view or sign-up flow leads to another way to pay for digital goods, unless the developer is enrolled in a programme for that country. Such programmes exist for the EEA, India, South Korea and the US, and their terms change: [check](https://support.google.com/googleplay/android-developer/answer/10281818) before flagging or clearing one. Establish the country and the enrolment first.
- [ ] Prices in the app match the billing screen. The listing says when a feature costs extra.
- [ ] Odds of random items are shown right before the purchase.
- [ ] Billing Library 8 or newer; version 7 is refused since 31 August 2026, version 8 from 31 August 2027 ([table](https://developer.android.com/google/play/billing/deprecation-faq)).

## Subscriptions ([policy](https://support.google.com/googleplay/android-developer/answer/9900533))
- [ ] Before buying: the price actually charged, how often, that it renews, how to cancel, and whether the app works without it. In the user's language and currency.
- [ ] A yearly plan does not show its monthly price as the main one.
- [ ] A trial says how long it lasts and what is charged after.
- [ ] The way to close the offer is easy to see.
- [ ] Settings link to managing or cancelling it.
- [ ] It gives lasting value. A one-time benefit is a one-time product.
- [ ] From 27 January 2027: student and similar plans say who qualifies, how it is checked, and the price afterwards.

## Ads ([policy](https://support.google.com/googleplay/android-developer/answer/9857753))
- [ ] The Console says the app has ads, if it does.
- [ ] No full-screen ad out of the blue, before the loading screen, or on leaving the app. Closeable within 15 seconds. Rewarded ads the user chose are exempt.
- [ ] None outside the app, on the lock screen, or dressed as a notification or a part of the app.
- [ ] They suit the app's content rating.
- [ ] `AD_ID` is in the manifest only if the advertising ID is used. SDKs add it by themselves.

## Ratings ([policy](https://support.google.com/googleplay/android-developer/answer/9898684))
- [ ] No reward for a rating, review or install, and no pressure. The In-App Review API is the safe way to ask.
