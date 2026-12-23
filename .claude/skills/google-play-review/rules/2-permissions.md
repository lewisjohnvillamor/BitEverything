# 2. Permissions

[Policy](https://support.google.com/googleplay/android-developer/answer/16558241). Judge the **merged release manifest**, not the source one: libraries add permissions.

For every permission: a feature the user has now, that the listing promotes, needs it, and no narrower way does the job. Ask when the feature is used. If refused, the rest of the app keeps working. Remove leftovers with `tools:node="remove"`.

## Needs a declaration, or a very good reason

| Permission | Allowed when | Otherwise use |
|---|---|---|
| `MANAGE_EXTERNAL_STORAGE` | The core purpose is file management, **on-device search**, backup, anti-virus, document management, encryption or phone transfer ([list](https://support.google.com/googleplay/android-developer/answer/10467955)). Declaration, and the listing must promote that purpose | Storage Access Framework, MediaStore |
| `READ_MEDIA_IMAGES`, `READ_MEDIA_VIDEO` | The photo picker cannot do the core feature. Declaration | Photo picker |
| SMS, call log | The app is the default SMS, phone or assistant app, with few exceptions ([list](https://support.google.com/googleplay/android-developer/answer/9047303)) | SMS Retriever |
| `QUERY_ALL_PACKAGES` | Device search, anti-virus, file managers, browsers ([list](https://support.google.com/googleplay/android-developer/answer/10158779)) | `<queries>` for named apps |
| `REQUEST_INSTALL_PACKAGES` | Sending or receiving packages is a core feature. Never for self-update ([list](https://support.google.com/googleplay/android-developer/answer/12085295)) | Play in-app updates |
| `ACCESS_BACKGROUND_LOCATION` | Core feature that helps the user. Declaration | Location while in use |
| Accessibility service | Declaration, disclosure and consent, unless it is a true accessibility tool. Not for agents that act on their own, nor recording calls ([rules](https://support.google.com/googleplay/android-developer/answer/10964491)) | A narrower API |
| `VpnService` | VPN is the core feature, or a listed exception. Organisation account, encrypted tunnel, named in the listing | |
| `USE_EXACT_ALARM` | Alarm, timer or calendar app | `SCHEDULE_EXACT_ALARM` |
| `USE_FULL_SCREEN_INTENT` | Alarms and calls are granted it by default; others must ask the user | A normal notification |
| `BODY_SENSORS`, Health Connect | Approved health and fitness uses. Target 36 needs the granular `android.permission.health.*` | |

## Foreground services ([rule](https://support.google.com/googleplay/android-developer/answer/13392821))
Targeting 34 or higher: a type for each service, its matching permission, and a Console declaration with a description and a **video**. The user must start or notice it, and be able to stop it. If the system may delay the work, use WorkManager or JobScheduler, which need none of this.

## Coming
- **27 January 2027**: apps targeting 37 use the location button for one-off location, and declare why they need precise location. Reading all contacts is restricted; use the contact picker.
- **14 April 2027**: rules for AppFunctions, which AI agents call.
- **25 August 2027**: declarations for the local network permission (target 37) and the manage contacts permission (target 38).
