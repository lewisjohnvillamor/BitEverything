#!/usr/bin/env bash
# Writes both AUR packages for one release into OUT_DIR, from the PKGBUILD
# and .SRCINFO files next to this script:
#
#   bash packaging/aur/update.sh VERSION SHA_X86_64 SHA_AARCH64 SHA_SOURCE OUT_DIR
#
# SHA_X86_64 and SHA_AARCH64 are the sha256 sums of the release tarballs
# BitEverything-VERSION-linux-amd64.tar.gz and -linux-arm64.tar.gz.
# SHA_SOURCE is the sum of the tag archive GitHub serves at
# archive/refs/tags/vVERSION.tar.gz. SKIP is accepted for tests.
#
# OUT_DIR/biteverything-bin and OUT_DIR/biteverything then hold a PKGBUILD
# and .SRCINFO each, ready to copy into the AUR clones. The .SRCINFO is
# edited rather than made by makepkg, so this runs on any system; the AUR
# workflow checks that the result matches makepkg --printsrcinfo.
set -euo pipefail
[ $# -eq 5 ] || { sed -n '2,15p' "$0" >&2; exit 2; }
version=$1 sum_x86_64=$2 sum_aarch64=$3 sum_source=$4 out=$5
here=$(cd "$(dirname "$0")" && pwd)

# Arch versions cannot hold a hyphen, and the AUR tracks stable releases.
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
  { echo "AUR packages are made for stable versions such as 1.0.2, not '$version'" >&2; exit 1; }
for sum in "$sum_x86_64" "$sum_aarch64" "$sum_source"; do
  [[ "$sum" == SKIP || "$sum" =~ ^[0-9a-f]{64}$ ]] || { echo "Not a sha256 sum: '$sum'" >&2; exit 1; }
done

for pkg in biteverything-bin biteverything; do
  old=$(sed -n 's/^pkgver=//p' "$here/$pkg/PKGBUILD")
  mkdir -p "$out/$pkg"
  sed -e "s/^pkgver=.*/pkgver=$version/" \
    -e 's/^pkgrel=.*/pkgrel=1/' \
    -e "s/^sha256sums_x86_64=.*/sha256sums_x86_64=('$sum_x86_64')/" \
    -e "s/^sha256sums_aarch64=.*/sha256sums_aarch64=('$sum_aarch64')/" \
    -e "s/^sha256sums=.*/sha256sums=('$sum_source')/" \
    "$here/$pkg/PKGBUILD" >"$out/$pkg/PKGBUILD"
  # Only the lines that hold the version change: pkgver, the sources and
  # what the package provides.
  awk -v old="$old" -v new="$version" -v x86="$sum_x86_64" -v arm="$sum_aarch64" -v src="$sum_source" '
    function swap(line,   at, done) {
      while ((at = index(line, old)) > 0) {
        done = done substr(line, 1, at - 1) new
        line = substr(line, at + length(old))
      }
      return done line
    }
    /^\tpkgver = / { print "\tpkgver = " new; next }
    /^\tpkgrel = / { print "\tpkgrel = 1"; next }
    /^\tsha256sums_x86_64 = / { print "\tsha256sums_x86_64 = " x86; next }
    /^\tsha256sums_aarch64 = / { print "\tsha256sums_aarch64 = " arm; next }
    /^\tsha256sums = / { print "\tsha256sums = " src; next }
    /^\t(source|source_x86_64|source_aarch64|provides) = / { print swap($0); next }
    { print }
  ' "$here/$pkg/.SRCINFO" >"$out/$pkg/.SRCINFO"
done
echo "Wrote AUR packages for $version to $out"
