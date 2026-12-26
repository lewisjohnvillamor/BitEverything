#!/usr/bin/env bash
# Builds the Debian package and the tarball from binaries already built.
# BIN_DIR names the folder that holds them (target/release by default).
set -euo pipefail
version=$(awk -F'"' '/^version =/ {print $2; exit}' Cargo.toml)
arch=$(dpkg --print-architecture)
bin=${BIN_DIR:-target/release}
id=io.github.lewisjohnvillamor.BitEverything
here=packaging/linux

for tool in convert dpkg-shlibdeps readelf; do
  command -v "$tool" >/dev/null ||
    { echo "$tool is missing. Install it with: sudo apt-get install imagemagick dpkg-dev binutils" >&2; exit 1; }
done
for name in biteverything bite; do
  [ -x "$bin/$name" ] ||
    { echo "$bin/$name is missing. Run cargo build --release first, or set BIN_DIR" >&2; exit 1; }
done

# The release notes and the website must already have this version.
head -1 "$here/changelog" | grep -qF "biteverything ($version)" ||
  { echo "Add $version to $here/changelog" >&2; exit 1; }
grep -qF "<release version=\"$version\"" "$here/$id.metainfo.xml" ||
  { echo "Add $version to $here/$id.metainfo.xml" >&2; exit 1; }
grep -qF "APP_VERSION = \"$version\"" site/src/config.ts ||
  { echo "Set APP_VERSION in site/src/config.ts to $version" >&2; exit 1; }

pkg=$(mktemp -d)
mkdir -p "$pkg/DEBIAN" dist
install -Dm755 "$bin/biteverything" "$pkg/usr/bin/biteverything"
install -Dm755 "$bin/bite" "$pkg/usr/bin/bite"

icons="$pkg/usr/share/icons/hicolor"
install -Dm644 assets/icon.svg "$icons/scalable/apps/biteverything.svg"
install -Dm644 assets/icon.png "$icons/512x512/apps/biteverything.png"
for size in 48 64 128 256; do
  mkdir -p "$icons/${size}x${size}/apps"
  convert assets/icon.png -resize "${size}x${size}" -strip "$icons/${size}x${size}/apps/biteverything.png"
done

install -Dm644 packaging/biteverything.desktop "$pkg/usr/share/applications/biteverything.desktop"
install -Dm644 "$here/$id.metainfo.xml" "$pkg/usr/share/metainfo/$id.metainfo.xml"

man="$pkg/usr/share/man/man1"
mkdir -p "$man"
for page in biteverything bite; do
  sed "s/@VERSION@/$version/" "$here/$page.1" | gzip -9n >"$man/$page.1.gz"
done

doc="$pkg/usr/share/doc/biteverything"
install -Dm644 LICENSE "$doc/copyright"
install -Dm644 assets/Inter-OFL.txt "$doc/Inter-OFL.txt"
gzip -9n <"$here/changelog" >"$doc/changelog.gz"
chmod 644 "$man"/*.gz "$doc/changelog.gz"

# Libraries the binaries link to, at the oldest versions they need. The
# window system and OpenGL libraries are opened while running, so they
# are listed by hand.
shlibs=$(mktemp -d)
mkdir "$shlibs/debian"
printf 'Source: biteverything\n\nPackage: biteverything\nArchitecture: any\n' >"$shlibs/debian/control"
linked=$(cd "$shlibs" && dpkg-shlibdeps -O "$pkg/usr/bin/biteverything" "$pkg/usr/bin/bite" |
  sed -n 's/^shlibs:Depends=//p')
# The libc6 symbols file on newer systems asks for 2.34 whenever sysconf
# is used, although sysconf has been there since 2.2.5. The newest glibc
# symbol version the binaries ask for is the real floor, so use it when
# it is lower.
glibc=$(readelf -VW "$pkg/usr/bin/biteverything" "$pkg/usr/bin/bite" |
  grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -uV | tail -1)
listed=$(sed -n 's/.*libc6 (>= \([0-9.]*\)).*/\1/p' <<<"$linked")
if [[ -n "$glibc" && -n "$listed" ]] && dpkg --compare-versions "$glibc" lt "$listed"; then
  linked=${linked/"libc6 (>= $listed)"/"libc6 (>= $glibc)"}
fi
opened="libgl1, libegl1, libxkbcommon0, libx11-6, libxcursor1, libxi6, libxrandr2, libxkbcommon-x11-0, xdg-utils"

size=$(du -sk --exclude=DEBIAN "$pkg" | cut -f1)
cat >"$pkg/DEBIAN/control" <<META
Package: biteverything
Version: $version
Section: utils
Priority: optional
Architecture: $arch
Maintainer: BitEverything contributors <lewisjohnvillamor@users.noreply.github.com>
Installed-Size: $size
Depends: ${linked:+$linked, }$opened
Recommends: xdg-desktop-portal
Suggests: tesseract-ocr
Homepage: https://github.com/lewisjohnvillamor/BitEverything
Description: find files and folders by name as you type
 BitEverything searches the names of files and folders in the locations
 you choose and shows results as you type. Its index lives in memory, is
 saved between launches and stays up to date while the app runs.
 .
 Searches take filters for extension, size, date and path, a pattern with
 regex:, and text inside files with content:. A quick search window opens
 with biteverything --quick, and the bite command searches the same index
 from a terminal or a script.
 .
 It makes no internet connections and has no accounts or telemetry.
META
(cd "$pkg" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$pkg/DEBIAN/md5sums"
chmod 755 "$pkg" "$pkg/DEBIAN"
chmod 644 "$pkg/DEBIAN/control" "$pkg/DEBIAN/md5sums"
dpkg-deb --root-owner-group --build "$pkg" "dist/BitEverything-$version-$arch.deb"
tar -C "$pkg/usr" -czf "dist/BitEverything-$version-linux-$arch.tar.gz" bin share
