#!/usr/bin/env bash
# Builds the RPM package from the tarball that packaging/linux.sh made, so
# it holds the same files as the Debian package. Run packaging/linux.sh
# first. Needs rpmbuild (sudo apt-get install rpm, or dnf install rpm-build).
set -euo pipefail
version=$(awk -F'"' '/^version =/ {print $2; exit}' Cargo.toml)
arch=$(dpkg --print-architecture 2>/dev/null || uname -m)
case $arch in
  amd64 | x86_64) machine=x86_64 deb=amd64 ;;
  arm64 | aarch64) machine=aarch64 deb=arm64 ;;
  *) echo "No RPM build for $arch" >&2; exit 1 ;;
esac
tarball="$PWD/dist/BitEverything-$version-linux-$deb.tar.gz"
[ -f "$tarball" ] || { echo "$tarball is missing. Run packaging/linux.sh first" >&2; exit 1; }
command -v rpmbuild >/dev/null ||
  { echo "rpmbuild is missing. Install it with: sudo apt-get install rpm" >&2; exit 1; }

top=$(mktemp -d)
rpmbuild -bb --quiet --target "$machine" \
  --define "_topdir $top" \
  --define "bit_version $version" \
  --define "bit_tarball $tarball" \
  packaging/linux/biteverything.spec
cp "$top/RPMS/$machine/biteverything-$version-1.$machine.rpm" "dist/BitEverything-$version-$machine.rpm"
rm -rf "$top"
