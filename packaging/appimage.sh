#!/usr/bin/env bash
# Builds the AppImage from the tarball that packaging/linux.sh made, so
# the AppImage holds the same binaries, icons, desktop file and AppStream
# metadata as the Debian package. Run packaging/linux.sh first.
#
# Nothing else is bundled: the app opens the system's OpenGL, X11, Wayland
# and keyboard libraries while running, and those must come from the
# system so they match its graphics driver.
#
# appimagetool and the AppImage runtime are downloaded from their official
# GitHub releases at pinned versions and checked against the checksums
# below. Set APPIMAGETOOL and APPIMAGE_RUNTIME to use local copies instead.
set -euo pipefail
version=$(awk -F'"' '/^version =/ {print $2; exit}' Cargo.toml)
arch=$(dpkg --print-architecture)
case $arch in
  amd64) machine=x86_64 ;;
  arm64) machine=aarch64 ;;
  *) echo "No AppImage build for $arch" >&2; exit 1 ;;
esac
tarball="dist/BitEverything-$version-linux-$arch.tar.gz"
[ -f "$tarball" ] || { echo "$tarball is missing. Run packaging/linux.sh first" >&2; exit 1; }

tool_version=1.9.1
runtime_version=20251108
declare -A sums=(
  [appimagetool-x86_64.AppImage]=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
  [appimagetool-aarch64.AppImage]=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
  [runtime-x86_64]=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
  [runtime-aarch64]=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
)
tools=target/appimage-tools
mkdir -p "$tools"
# Downloads a file once into target/appimage-tools and checks its checksum.
fetch() {
  local name=$1 url=$2 file="$tools/$1"
  if [ ! -f "$file" ]; then
    curl -fsSL --retry 3 -o "$file.part" "$url"
    mv "$file.part" "$file"
  fi
  echo "${sums[$name]}  $file" | sha256sum -c --quiet - ||
    { rm -f "$file"; echo "$name does not match its pinned checksum" >&2; exit 1; }
  chmod +x "$file"
}
if [ -z "${APPIMAGETOOL:-}" ]; then
  fetch "appimagetool-$machine.AppImage" \
    "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-$machine.AppImage"
  APPIMAGETOOL="$tools/appimagetool-$machine.AppImage"
fi
if [ -z "${APPIMAGE_RUNTIME:-}" ]; then
  fetch "runtime-$machine" \
    "https://github.com/AppImage/type2-runtime/releases/download/$runtime_version/runtime-$machine"
  APPIMAGE_RUNTIME="$tools/runtime-$machine"
fi

app=$(mktemp -d)/BitEverything.AppDir
mkdir -p "$app/usr"
tar -C "$app/usr" -xzf "$tarball"
cp "$app/usr/share/applications/biteverything.desktop" "$app/biteverything.desktop"
cp "$app/usr/share/icons/hicolor/256x256/apps/biteverything.png" "$app/biteverything.png"
ln -s biteverything.png "$app/.DirIcon"
# A link to the AppImage named bite runs the command line search.
cat >"$app/AppRun" <<'RUN'
#!/bin/sh
here=$(dirname "$(readlink -f "$0")")
case ${ARGV0##*/} in
  bite | bite.*) exec "$here/usr/bin/bite" "$@" ;;
esac
exec "$here/usr/bin/biteverything" "$@"
RUN
chmod 755 "$app/AppRun"

# appimagetool is itself an AppImage. Extracting it avoids needing FUSE
# on the build machine. Its AppStream check looks only for a file named
# after the desktop file, so it is turned off: the metainfo file is in
# usr/share/metainfo under the app's own ID, and CI validates it with
# appstreamcli.
output="dist/BitEverything-$version-$machine.AppImage"
ARCH=$machine APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream \
  --runtime-file "$APPIMAGE_RUNTIME" "$app" "$output"
rm -rf "$(dirname "$app")"
