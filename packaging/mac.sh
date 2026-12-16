#!/usr/bin/env bash
set -euo pipefail
version=$(awk -F'"' '/^version =/ {print $2; exit}' Cargo.toml)
name="BitEverything"
bundle="target/$name.app"
root="$bundle/Contents"
icons="target/$name.iconset"
mkdir -p "$root/MacOS" "$root/Resources" "$icons" dist
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" assets/icon.png --out "$icons/icon_${size}x${size}.png"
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
<key>NSDesktopFolderUsageDescription</key><string>Search file names on your Desktop.</string>
<key>NSDocumentsFolderUsageDescription</key><string>Search file names in Documents.</string>
<key>NSDownloadsFolderUsageDescription</key><string>Search file names in Downloads.</string>
</dict></plist>
PLIST
plutil -lint "$root/Info.plist"
arch=$(lipo -archs "$root/MacOS/$name")
output="dist/$name-$version-macOS-$arch"
if [[ -n "${APPLE_SIGN_IDENTITY:-}" ]]; then
  : "${APPLE_NOTARY_PROFILE:?Supply a notarytool keychain profile for distribution builds}"
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGN_IDENTITY" "$root/MacOS/bite"
  codesign --force --options runtime --timestamp --sign "$APPLE_SIGN_IDENTITY" "$bundle"
  ditto -c -k --keepParent "$bundle" target/notarize.zip
  xcrun notarytool submit target/notarize.zip --keychain-profile "$APPLE_NOTARY_PROFILE" --wait
  xcrun stapler staple "$bundle"
  xcrun stapler validate "$bundle"
else
  codesign --force --sign - "$root/MacOS/bite"
  codesign --force --sign - "$bundle"
fi
codesign --verify --strict "$bundle"
ditto -c -k --keepParent "$bundle" "$output.zip"
stage=$(mktemp -d)
ditto "$bundle" "$stage/$name.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname "$name" -srcfolder "$stage" -ov -format UDZO "$output.dmg"
if [[ -n "${APPLE_SIGN_IDENTITY:-}" ]]; then
  codesign --force --timestamp --sign "$APPLE_SIGN_IDENTITY" "$output.dmg"
  xcrun notarytool submit "$output.dmg" --keychain-profile "$APPLE_NOTARY_PROFILE" --wait
  xcrun stapler staple "$output.dmg"
  xcrun stapler validate "$output.dmg"
fi
hdiutil verify "$output.dmg"
