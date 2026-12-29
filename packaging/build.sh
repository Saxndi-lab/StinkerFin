#!/usr/bin/env bash
# Builds dist/StinkerFin-Setup-<version>.exe on Linux.
# Needs: rustup target x86_64-pc-windows-gnu, mingw-w64, nsis, 7z, curl, cmake, ninja.
set -euo pipefail
cd "$(dirname "$0")/.."

# Pinned, so every build ships the same, checked player.
MPV_FILE=mpv-dev-x86_64-20261108-git-55d3feb45c.7z
MPV_SHA256=7c147cb7ceaba717414e782ef4398de728f679db6e86daaa8aeb175670cb7994
MPV_URL="https://sourceforge.net/projects/mpv-player-windows/files/libmpv/$MPV_FILE/download"

# Frame generation for older cards: the library ncnn, and the RIFE model in its format.
NCNN=ncnn-1.0.20261020
NCNN_SHA256=ad8cdd63e9755cfa8e23b9b6d9ce46156077d80298a89e7c3ba325ffccfca200
NCNN_URL=https://files.pythonhosted.org/packages/b7/50/32b5172afe7d3e0dce410b7d8f4a5b7b84b942a0d69affbaedf669de52bc/$NCNN.tar.gz
MODEL_FILE=rife-v4.6-flownet.bin
MODEL_SHA256=f334ed2260149ce0188a6dcf049844e8b0cdd912e01cbcfb63553157d2508958
MODEL_URL=https://raw.githubusercontent.com/nihui/rife-ncnn-vulkan/20221029/models/rife-v4.6/flownet.bin

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=x86_64-pc-windows-gnu

mkdir -p vendor dist
fetch() { # file, checksum, address
  [ -f "vendor/$1" ] || curl -fL --retry 3 -o "vendor/$1" "$3"
  echo "$2  vendor/$1" | sha256sum -c -
}
fetch "$MPV_FILE" "$MPV_SHA256" "$MPV_URL"
fetch "$NCNN.tar.gz" "$NCNN_SHA256" "$NCNN_URL"
fetch "$MODEL_FILE" "$MODEL_SHA256" "$MODEL_URL"

# Only takes long the first time.
[ -d "target/$NCNN" ] || { mkdir -p target && tar xzf "vendor/$NCNN.tar.gz" -C target; }
cmake -G Ninja -S rife -B target/rife -DNCNN="$PWD/target/$NCNN" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_TOOLCHAIN_FILE="$PWD/rife/mingw.cmake" >target/rife.log
ninja -C target/rife >>target/rife.log || { tail -40 target/rife.log; exit 1; }

cargo build --release --locked --target "$target"
packaging/check.sh "target/$target/release/stinkerfin.exe"

stage=dist/stage
rm -rf "$stage"
mkdir -p "$stage/fonts" "$stage/rife" "$stage/shaders"
7z e -y -o"$stage" "vendor/$MPV_FILE" libmpv-2.dll >/dev/null
cp "target/$target/release/stinkerfin.exe" "$stage/"
cp assets/fonts/* "$stage/fonts/"
cp assets/shaders/*.glsl "$stage/shaders/"
cp target/rife/rife.dll rife/flownet.param rife/LICENSES.txt "$stage/rife/"
cp "vendor/$MODEL_FILE" "$stage/rife/flownet.bin"
cp LICENSE "$stage/LICENSE.txt"
cp THIRD-PARTY.md "$stage/"

makensis -V2 -DVERSION="$version" -DSTAGE="$PWD/$stage" \
  -DSIZE_KB="$(du -sk "$stage" | cut -f1)" \
  -DOUT="$PWD/dist/StinkerFin-Setup-$version.exe" packaging/installer.nsi
ls -l "dist/StinkerFin-Setup-$version.exe"
