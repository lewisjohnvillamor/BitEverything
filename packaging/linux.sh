#!/usr/bin/env bash
set -euo pipefail
version=$(awk -F'"' '/^version =/ {print $2; exit}' Cargo.toml)
arch=$(dpkg --print-architecture)
pkg=$(mktemp -d)
mkdir -p "$pkg/DEBIAN" dist
install -Dm755 target/release/biteverything "$pkg/usr/bin/biteverything"
install -Dm755 target/release/bite "$pkg/usr/bin/bite"
install -Dm644 assets/icon.png "$pkg/usr/share/icons/hicolor/512x512/apps/biteverything.png"
install -Dm644 assets/Inter-OFL.txt "$pkg/usr/share/doc/biteverything/Inter-OFL.txt"
install -Dm644 LICENSE "$pkg/usr/share/doc/biteverything/copyright"
install -Dm644 packaging/biteverything.desktop "$pkg/usr/share/applications/biteverything.desktop"
cat >"$pkg/DEBIAN/control" <<META
Package: biteverything
Version: $version
Section: utils
Priority: optional
Architecture: $arch
Maintainer: BitEverything contributors <lewisjohnvillamor@users.noreply.github.com>
Depends: libc6 (>= 2.39), libgcc-s1, libgl1, libegl1, libxkbcommon0, libx11-6, libxcursor1, libxi6, libxrandr2, libxkbcommon-x11-0, xdg-utils
Recommends: xdg-desktop-portal
Description: Local desktop filename search with a live in-memory index
META
chmod 755 "$pkg" "$pkg/DEBIAN"
chmod 644 "$pkg/DEBIAN/control"
dpkg-deb --root-owner-group --build "$pkg" "dist/BitEverything-$version-$arch.deb"
tar -C "$pkg/usr" -czf "dist/BitEverything-$version-linux-$arch.tar.gz" bin share
