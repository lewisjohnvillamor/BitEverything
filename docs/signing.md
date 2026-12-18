# Signing the macOS and Windows builds

The Desktop builds workflow (`.github/workflows/desktop.yml`) signs and notarizes the Mac app by itself once the Apple secrets below are in the repository's settings. Until then it gives the app an ad hoc signature, as it does today, and nothing fails. This guide covers the Mac steps, then Windows.

## macOS: Developer ID signing and notarization

What you need: an Apple Developer Program membership (99 USD a year), a Mac with Keychain Access for the certificate step, and admin access to the GitHub repository.

### 1. Enrol in the Apple Developer Program

1. Go to [developer.apple.com/programs/enroll](https://developer.apple.com/programs/enroll/) and sign in with the Apple ID you want to own the app.
2. Enrol as an individual (your own name is shown as the publisher) or as an organization (needs a D-U-N-S number, and the company name is shown).
3. Wait for the confirmation email. It can take from a few hours to a couple of days.
4. Note your Team ID: [developer.apple.com/account](https://developer.apple.com/account), under **Membership details**. It is 10 characters, such as `AB12CD34EF`.

### 2. Create the Developer ID Application certificate

Only the Account Holder can create Developer ID certificates.

1. On your Mac, open **Keychain Access**. From the menu choose **Keychain Access > Certificate Assistant > Request a Certificate From a Certificate Authority**.
2. Enter your email address and name, leave CA Email empty, choose **Saved to disk**, and save the `.certSigningRequest` file.
3. Go to [Certificates, Identifiers & Profiles](https://developer.apple.com/account/resources/certificates/list), click **+**, choose **Developer ID Application**, and pick the **G2 Sub-CA** profile if asked.
4. Upload the request file, then download the `.cer` file and double-click it. It is added to your login keychain next to the private key that step 1 created.

### 3. Export the certificate as a .p12 file

1. In Keychain Access, select the **login** keychain and the **My Certificates** tab.
2. Find **Developer ID Application: Your Name (TEAMID)**. Expand it and check that a private key sits under it. Without the key the export cannot be used for signing.
3. Right-click the certificate (not the key), choose **Export**, pick **Personal Information Exchange (.p12)**, and save it as `developer-id.p12`.
4. Choose a strong export password and keep it. It becomes the `APPLE_CERTIFICATE_PASSWORD` secret.
5. Write down the certificate's full name exactly as shown, for example `Developer ID Application: Lewis Villamor (AB12CD34EF)`. It becomes the `APPLE_SIGN_IDENTITY` secret.
6. In Terminal, turn the file into one line of base64 and copy it:

   ```sh
   base64 -i developer-id.p12 | pbcopy
   ```

   That text becomes the `APPLE_CERTIFICATE_P12` secret. Keep the .p12 file somewhere safe, such as a password manager, and do not commit it.

### 4. Create an App Store Connect API key for notarization

notarytool can sign in with an API key or with an Apple ID. The API key is preferred: it is not tied to your personal password or to two-factor prompts, and you can revoke it on its own.

1. Go to [App Store Connect > Users and Access > Integrations > App Store Connect API](https://appstoreconnect.apple.com/access/integrations/api). The first time, click **Request Access** and accept the terms.
2. Under **Team Keys**, click **+** (or **Generate API Key**). Name it `BitEverything notarization` and give it the **Developer** role, which is enough to notarize.
3. Download the `AuthKey_XXXXXXXXXX.p8` file. Apple lets you download it only once.
4. Note the **Key ID** (the 10 characters in the file name) and the **Issuer ID** (a UUID shown above the list of keys).
5. Turn the key file into base64 and copy it:

   ```sh
   base64 -i AuthKey_XXXXXXXXXX.p8 | pbcopy
   ```

The other way, if you cannot use an API key: create an app-specific password at [account.apple.com](https://account.apple.com) under **Sign-In and Security > App-Specific Passwords**, and use your Apple ID email, that password and your Team ID.

### 5. Add the secrets to GitHub

In the repository on GitHub, go to **Settings > Secrets and variables > Actions** and click **New repository secret** for each of these. Names must match exactly.

| Secret | Value |
| --- | --- |
| `APPLE_CERTIFICATE_P12` | The base64 text of `developer-id.p12` (step 3.6) |
| `APPLE_CERTIFICATE_PASSWORD` | The .p12 export password (step 3.4) |
| `APPLE_SIGN_IDENTITY` | The full certificate name, such as `Developer ID Application: Lewis Villamor (AB12CD34EF)` |
| `APPLE_API_KEY_P8` | The base64 text of the `.p8` key (step 4.5) |
| `APPLE_API_KEY_ID` | The Key ID |
| `APPLE_API_ISSUER` | The Issuer ID |

If you use an Apple ID instead of an API key, leave out the three `APPLE_API_*` secrets and add these:

| Secret | Value |
| --- | --- |
| `APPLE_ID` | Your Apple ID email |
| `APPLE_APP_PASSWORD` | The app-specific password |
| `APPLE_TEAM_ID` | Your Team ID |

When both are present the API key is used.

### 6. Re-run the Desktop builds workflow

1. Go to **Actions > Desktop builds** and click **Run workflow** on `main`. A push to `main` works too.
2. In each macOS job, open the **Prepare Developer ID signing** step. It should end with "Signing as *** and notarizing with the api credentials." The `***` is expected: `APPLE_SIGN_IDENTITY` is a secret, so GitHub hides it in the log. If you used the Apple ID instead of an API key, the line says "apple-id credentials".
3. The **Run bash packaging/mac.sh** step then signs with the hardened runtime, sends the app and the disk image to Apple, waits for the result (usually a few minutes), and staples the ticket. It finishes with `spctl` checks that print `source=Notarized Developer ID`.
4. The **Remove the signing keychain** step runs at the end of every macOS job, even when an earlier step fails.

Pull request runs are not signed or notarized, so they stay quick and do not use notary submissions.

What happens with missing or partial secrets:
- No `APPLE_CERTIFICATE_P12`: the step prints "No Developer ID certificate in the secrets" and the build is ad hoc signed, as before.
- The certificate but no notarization secrets, or a missing password or identity: the job fails with a message naming the missing secret. A signed app that is not notarized is still blocked by Gatekeeper, so it is better to stop.
- `APPLE_SIGN_IDENTITY` does not match the certificate: the job fails and lists the identities the .p12 holds. Copy the right one into the secret.

### 7. Check a downloaded build

Download the macOS artifact from the run, unzip the outer Actions archive, then on a Mac:

```sh
# The app: expect "accepted" and "source=Notarized Developer ID".
unzip BitEverything-*-macOS-*.zip
spctl --assess --type execute --verbose=4 BitEverything.app
xcrun stapler validate BitEverything.app
codesign --display --verbose=2 BitEverything.app   # shows Authority=Developer ID Application: ... and flags=0x10000(runtime)

# The disk image: expect "accepted" and "source=Notarized Developer ID".
spctl --assess --type open --context context:primary-signature --verbose=4 BitEverything-*-macOS-*.dmg
xcrun stapler validate BitEverything-*-macOS-*.dmg
```

`stapler validate` prints "The validate action worked!" when the ticket is attached, so the app opens without a network check. An ad hoc build shows `rejected` from `spctl`, which is expected until the secrets exist.

If notarization fails, the log names the reason. Run this on a Mac with the submission ID from the job's output:

```sh
xcrun notarytool log <submission-id> --key AuthKey_XXXXXXXXXX.p8 --key-id <Key ID> --issuer <Issuer ID>
```

### Entitlements

The app is signed with the hardened runtime and no entitlements file, and notarization does not need one. Entitlements are needed only to relax the hardened runtime, for example for a JIT, for loading libraries signed by other teams, or for unsigned executable memory. BitEverything is plain compiled Rust that uses only system frameworks, so none apply. It reads files through ordinary file access, and macOS asks for Desktop, Documents and Downloads with the descriptions in `Info.plist`, which needs no entitlement outside the App Store sandbox. If a later feature needs one, add `packaging/mac/entitlements.plist` and pass `--entitlements` to the `codesign` call for the bundle in `packaging/mac.sh`.

### Signing on your own Mac

`packaging/mac.sh` reads the same settings when run by hand:

```sh
xcrun notarytool store-credentials biteverything-notary \
  --key AuthKey_XXXXXXXXXX.p8 --key-id <Key ID> --issuer <Issuer ID>
cargo build --locked --release
APPLE_SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
APPLE_NOTARY_PROFILE=biteverything-notary bash packaging/mac.sh
```

### Keeping it working

- The Developer ID certificate lasts five years. Before it expires, create a new one (steps 2 and 3) and replace `APPLE_CERTIFICATE_P12`, `APPLE_CERTIFICATE_PASSWORD` and, if the name changed, `APPLE_SIGN_IDENTITY`. Builds notarized earlier keep working.
- The membership must stay paid for notarization to keep working.
- If a secret leaks, revoke the API key in App Store Connect, or revoke the certificate in Certificates, Identifiers & Profiles, and replace the secrets.

## Windows: Authenticode signing

`packaging/windows.ps1` already signs when the `WINDOWS_CERT_SHA1` environment variable holds the thumbprint of a code-signing certificate installed in the Windows certificate store with its private key. It signs `BitEverything.exe`, `bite.exe` and the installer with SHA-256 and an RFC 3161 timestamp from DigiCert, then verifies each one. Without the variable it builds unsigned files, as now. See also `docs/verification.md`.

Notes for when you get a certificate:
- Since June 2023, publicly trusted code-signing keys must live on a hardware token or in a cloud signing service, so a plain .pfx file in a GitHub secret is no longer an option for new certificates. The `WINDOWS_CERT_SHA1` path suits signing on your own Windows PC with a USB token: install the token's driver, find the thumbprint with `Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert`, then run `$env:WINDOWS_CERT_SHA1 = '<thumbprint>'; ./packaging/windows.ps1`.
- To sign in CI instead, a cloud service such as Azure Trusted Signing (for individuals and organizations in supported countries) or a certificate authority's cloud signing works with SignTool through a plugin. That would need a change to `packaging/windows.ps1` and its own secrets. It is not set up yet.
- The Microsoft Store package does not need your own certificate: the Store signs it when it is published.
- An EV certificate no longer skips the SmartScreen warning by itself. Reputation builds as signed downloads are used, so the warning fades over time.
