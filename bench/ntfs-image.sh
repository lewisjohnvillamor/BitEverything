#!/usr/bin/env bash
# Build a real NTFS image and list what its mounted view holds, so that
# tests/mft.rs can check a raw read of the file table against the same
# volume as a filesystem driver sees it.
#
#   bench/ntfs-image.sh <output directory> [files] [megabytes]
#   BIT_NTFS_IMAGE=<output directory> cargo test --no-default-features --test mft
#
# Needs mkntfs and ntfs-3g (package ntfs-3g) and the right to mount.
set -euo pipefail
out=${1:?usage: ntfs-image.sh <output directory> [files] [megabytes]}
files=${2:-6000}
megabytes=${3:-$((96 + files / 400))}
sudo=$([ "$(id -u)" = 0 ] || echo sudo)
mkdir -p "$out"
out=$(cd "$out" && pwd)
image=$out/ntfs.img
mount=$out/mount
rm -f "$image" "$out/listing.tsv"
mkdir -p "$mount"
truncate -s "${megabytes}M" "$image"
mkntfs --quiet --fast --force --label BitTest "$image"
$sudo ntfs-3g -o big_writes "$image" "$mount"
trap '$sudo umount "$mount" 2>/dev/null || true' EXIT

cd "$mount"
mkdir -p empty "deep/a/b/c/d/e/f/g/h" many .hidden-folder/inside "Ünïcödé 文件夹" old
printf 'tiny' >tiny.txt
printf 'hidden' >.dotfile
printf 'inside' >.hidden-folder/inside/file.txt
printf 'bottom' >deep/a/b/c/d/e/f/g/h/bottom.txt
printf 'café' >"Ünïcödé 文件夹/Café Ünïcödé.JPG"
printf 'emoji' >"Ünïcödé 文件夹/😀 grin.txt"
printf 'MiXeD' >"MiXeD Case Name.TXT"
head -c 3000000 /dev/zero >large.bin
head -c 700 /dev/zero >resident.bin
: >zero.len
ln tiny.txt "deep/a/second name for tiny.txt"
touch -d '1999-12-31 23:59:59 UTC' old/last-century.txt
touch -d '2038-01-19 03:14:08 UTC' old/after-2038.txt
touch -d '1985-10-26 01:21:00 UTC' old
# One folder large enough that its index leaves the file record, and the
# rest spread over a tree so the table holds far more folders than fit in
# one read.
for ((i = 0; i < 5200 && i < files; i++)); do : >"many/file-$i.dat"; done
for ((i = 5200; i < files; i++)); do
  dir="tree/$((i % 97))/$((i % 13))"
  [ -d "$dir" ] || mkdir -p "$dir"
  printf '%s' "$i" >"$dir/item-$i.log"
done
# Files made and deleted again leave records the table's bitmap marks free.
mkdir gone
for ((i = 0; i < 2000; i++)); do printf '%s' "$i" >"gone/deleted-$i.tmp"; done
rm -rf gone
cd /
sync
# Symbolic links are left out. Windows shows the kind this driver writes as
# plain system files.
find "$mount" -mindepth 1 \( -type d -o -type f \) -printf '%P\t%y\t%s\t%Ts\n' >"$out/listing.tsv"
$sudo umount "$mount"
trap - EXIT
rmdir "$mount"
echo "$image: $(wc -l <"$out/listing.tsv") entries"
