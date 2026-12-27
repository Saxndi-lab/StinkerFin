#!/usr/bin/env bash
# Builds dist/StinkerFin-Setup-<version>.exe on Linux.
# Needs: rustup target x86_64-pc-windows-gnu, mingw-w64, nsis, 7z, curl.
set -euo pipefail
cd "$(dirname "$0")/.."

# Pinned, so every build ships the same, checked player.
MPV_FILE=mpv-dev-x86_64-20261108-git-55d3feb45c.7z
MPV_SHA256=7c147cb7ceaba717414e782ef4398de728f679db6e86daaa8aeb175670cb7994
MPV_URL="https://sourceforge.net/projects/mpv-player-windows/files/libmpv/$MPV_FILE/download"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=x86_64-pc-windows-gnu

mkdir -p vendor dist
[ -f "vendor/$MPV_FILE" ] || curl -fL --retry 3 -o "vendor/$MPV_FILE" "$MPV_URL"
echo "$MPV_SHA256  vendor/$MPV_FILE" | sha256sum -c -

cargo build --release --locked --target "$target"

stage=dist/stage
rm -rf "$stage"
mkdir -p "$stage/fonts"
7z e -y -o"$stage" "vendor/$MPV_FILE" libmpv-2.dll >/dev/null
cp "target/$target/release/stinkerfin.exe" "$stage/"
cp assets/fonts/* "$stage/fonts/"
cp LICENSE "$stage/LICENSE.txt"
cp THIRD-PARTY.md "$stage/"

makensis -V2 -DVERSION="$version" -DSTAGE="$PWD/$stage" \
  -DSIZE_KB="$(du -sk "$stage" | cut -f1)" \
  -DOUT="$PWD/dist/StinkerFin-Setup-$version.exe" packaging/installer.nsi
ls -l "dist/StinkerFin-Setup-$version.exe"
