#!/usr/bin/env bash
# Prepares Developer ID signing and notarization for packaging/mac.sh in CI,
# and removes it again. See docs/signing.md.
#
#   bash packaging/mac-signing.sh setup     # before packaging/mac.sh
#   bash packaging/mac-signing.sh cleanup   # always, at the end of the job
#
# setup reads these variables, which come from GitHub Actions secrets:
#   APPLE_CERTIFICATE_P12        base64 of the Developer ID Application .p12
#   APPLE_CERTIFICATE_PASSWORD   the password the .p12 was exported with
#   APPLE_SIGN_IDENTITY          for example "Developer ID Application: Name (TEAMID)"
# and either an App Store Connect API key (preferred):
#   APPLE_API_KEY_P8             base64 of the AuthKey_XXXXXXXXXX.p8 file
#   APPLE_API_KEY_ID
#   APPLE_API_ISSUER
# or an Apple ID with an app-specific password:
#   APPLE_ID, APPLE_APP_PASSWORD, APPLE_TEAM_ID
#
# With no certificate it does nothing, and packaging/mac.sh gives the app an
# ad hoc signature as before. With a certificate it creates a temporary
# keychain, imports the certificate, stores the notarytool credentials in
# that keychain and writes APPLE_SIGN_IDENTITY, APPLE_NOTARY_PROFILE and
# APPLE_NOTARY_KEYCHAIN to GITHUB_ENV for the steps that follow.
set -euo pipefail
work=${RUNNER_TEMP:-${TMPDIR:-/tmp}}
keychain="$work/biteverything-signing.keychain-db"
profile=biteverything-notary

setup() {
  if [[ -z "${APPLE_CERTIFICATE_P12:-}" ]]; then
    echo "No Developer ID certificate in the secrets, so the app gets an ad hoc signature."
    return
  fi
  : "${APPLE_CERTIFICATE_PASSWORD:?Add the APPLE_CERTIFICATE_PASSWORD secret}"
  : "${APPLE_SIGN_IDENTITY:?Add the APPLE_SIGN_IDENTITY secret}"
  local notary
  if [[ -n "${APPLE_API_KEY_P8:-}" ]]; then
    : "${APPLE_API_KEY_ID:?Add the APPLE_API_KEY_ID secret}"
    : "${APPLE_API_ISSUER:?Add the APPLE_API_ISSUER secret}"
    notary=api
  elif [[ -n "${APPLE_ID:-}" ]]; then
    : "${APPLE_APP_PASSWORD:?Add the APPLE_APP_PASSWORD secret}"
    : "${APPLE_TEAM_ID:?Add the APPLE_TEAM_ID secret}"
    notary=apple-id
  else
    echo "The certificate is there but notarization is not set up. Add APPLE_API_KEY_P8, APPLE_API_KEY_ID and APPLE_API_ISSUER, or APPLE_ID, APPLE_APP_PASSWORD and APPLE_TEAM_ID." >&2
    exit 1
  fi

  local secrets password
  secrets=$(mktemp -d "$work/signing.XXXXXX")
  trap 'rm -rf "$secrets"' EXIT
  password=$(openssl rand -base64 24)

  security create-keychain -p "$password" "$keychain"
  # Keep it unlocked for six hours, longer than any job.
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  printf '%s' "$APPLE_CERTIFICATE_P12" | base64 --decode >"$secrets/certificate.p12"
  security import "$secrets/certificate.p12" -k "$keychain" -f pkcs12 \
    -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign -T /usr/bin/security
  # Lets codesign use the key without a prompt.
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$password" "$keychain" >/dev/null
  # Search this keychain first, then the ones that were there before.
  local existing=()
  while IFS= read -r line; do
    line=${line#"${line%%[![:space:]]*}"}
    existing+=("${line//\"/}")
  done < <(security list-keychains -d user)
  security list-keychains -d user -s "$keychain" ${existing[@]+"${existing[@]}"}

  if ! security find-identity -v -p codesigning "$keychain" | grep -qF "\"$APPLE_SIGN_IDENTITY\""; then
    echo "The certificate does not hold the identity named in APPLE_SIGN_IDENTITY. It holds:" >&2
    security find-identity -v -p codesigning "$keychain" >&2
    exit 1
  fi

  if [[ $notary == api ]]; then
    printf '%s' "$APPLE_API_KEY_P8" | base64 --decode >"$secrets/AuthKey.p8"
    xcrun notarytool store-credentials "$profile" --keychain "$keychain" \
      --key "$secrets/AuthKey.p8" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER"
  else
    xcrun notarytool store-credentials "$profile" --keychain "$keychain" \
      --apple-id "$APPLE_ID" --password "$APPLE_APP_PASSWORD" --team-id "$APPLE_TEAM_ID"
  fi

  if [[ -n "${GITHUB_ENV:-}" ]]; then
    {
      echo "APPLE_SIGN_IDENTITY=$APPLE_SIGN_IDENTITY"
      echo "APPLE_NOTARY_PROFILE=$profile"
      echo "APPLE_NOTARY_KEYCHAIN=$keychain"
    } >>"$GITHUB_ENV"
  fi
  echo "Signing as $APPLE_SIGN_IDENTITY and notarizing with the $notary credentials."
}

cleanup() {
  if [[ -f "$keychain" ]]; then
    security delete-keychain "$keychain"
    echo "Removed the temporary signing keychain."
  fi
}

case ${1:-} in
  setup) setup ;;
  cleanup) cleanup ;;
  *) echo "Usage: $0 setup|cleanup" >&2; exit 2 ;;
esac
