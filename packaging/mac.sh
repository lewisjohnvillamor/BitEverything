#!/usr/bin/env bash
set -euo pipefail
version=$(awk -F'"' '/^version =/ {print $2; exit}' Cargo.toml)
name="BitEverything"
bundle="target/$name.app"
root="$bundle/Contents"
icons="target/$name.iconset"
mkdir -p "$root/MacOS" "$root/Resources" "$icons" dist
for size in 16 32 128 256 512; do
  # The lines of the full icon blur at 16 pixels.
  from=assets/icon.png
  if [ "$size" = 16 ]; then from=assets/icon-small.png; fi
  sips -z "$size" "$size" "$from" --out "$icons/icon_${size}x${size}.png"
  sips -z "$((2*size))" "$((2*size))" assets/icon.png --out "$icons/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$icons" -o "$root/Resources/$name.icns"
cp assets/Inter-OFL.txt LICENSE "$root/Resources/"
cp "target/release/biteverything" "$root/MacOS/$name"
# The command line search, for a link such as /usr/local/bin/bite.
cp "target/release/bite" "$root/MacOS/bite"
cat >"$root/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>$name</string>
<key>CFBundleIconFile</key><string>$name.icns</string>
<key>CFBundleName</key><string>$name</string>
<key>CFBundleIdentifier</key><string>com.biteverything.desktop</string>
<key>CFBundleVersion</key><string>$version</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSDesktopFolderUsageDescription</key><string>Search the names of files on your Desktop, and what is inside them when you ask.</string>
<key>NSDocumentsFolderUsageDescription</key><string>Search the names of files in Documents, and what is inside them when you ask.</string>
<key>NSDownloadsFolderUsageDescription</key><string>Search the names of files in Downloads, and what is inside them when you ask.</string>
</dict></plist>
PLIST
plutil -lint "$root/Info.plist"
arch=$(lipo -archs "$root/MacOS/$name")
output="dist/$name-$version-macOS-$arch"
# With a Developer ID identity the app is signed with the hardened runtime
# and notarized. It needs no entitlements: see docs/signing.md.
# APPLE_NOTARY_KEYCHAIN names the keychain that holds the notarytool
# profile when it is not in the default search list, as in CI.
notary=()
if [[ -n "${APPLE_SIGN_IDENTITY:-}" ]]; then
  : "${APPLE_NOTARY_PROFILE:?Supply a notarytool keychain profile for distribution builds}"
  notary=(--keychain-profile "$APPLE_NOTARY_PROFILE")
  if [[ -n "${APPLE_NOTARY_KEYCHAIN:-}" ]]; then
    notary+=(--keychain "$APPLE_NOTARY_KEYCHAIN")
  fi
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGN_IDENTITY" "$root/MacOS/bite"
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGN_IDENTITY" "$bundle"
  ditto -c -k --keepParent "$bundle" target/notarize.zip
  xcrun notarytool submit target/notarize.zip "${notary[@]}" --wait
  xcrun stapler staple "$bundle"
  xcrun stapler validate "$bundle"
  # Gatekeeper should now accept it as notarized Developer ID software.
  spctl --assess --type execute --verbose=4 "$bundle"
else
  codesign --force --sign - "$root/MacOS/bite"
  codesign --force --sign - "$bundle"
fi
codesign --verify --strict "$bundle"
ditto -c -k --keepParent "$bundle" "$output.zip"
stage=$(mktemp -d)
ditto "$bundle" "$stage/$name.app"
ln -s /Applications "$stage/Applications"
# Something else on the Mac, such as its virus check, can hold the new image
# for a moment. It is then "busy", and made once that is over.
for try in 1 2 3 4 5; do
  hdiutil create -volname "$name" -srcfolder "$stage" -ov -format UDZO "$output.dmg" && break
  [[ $try -lt 5 ]] || exit 1
  sleep $((try * 5))
done
if [[ -n "${APPLE_SIGN_IDENTITY:-}" ]]; then
  codesign --force --timestamp --sign "$APPLE_SIGN_IDENTITY" "$output.dmg"
  xcrun notarytool submit "$output.dmg" "${notary[@]}" --wait
  xcrun stapler staple "$output.dmg"
  xcrun stapler validate "$output.dmg"
  spctl --assess --type open --context context:primary-signature --verbose=4 "$output.dmg"
fi
hdiutil verify "$output.dmg"
