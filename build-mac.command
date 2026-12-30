#!/bin/bash
# Build Evo Download di Mac. Jalankan di Terminal: bash build-mac.command
set -euo pipefail
cd "$(dirname "$0")"
say_step() { printf '\n==> %s\n' "$1"; }
die() { printf '\nGAGAL: %s\n' "$1" >&2; exit 1; }
trap 'printf "\nBuild berhenti di baris %s. Kirim isi jendela ini ke Claude.\n" "$LINENO" >&2' ERR

[ "$(uname -s)" = Darwin ] || die "Skrip ini hanya untuk Mac."
if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ]; then
  FF=arm64; NODE=arm64; TARGET=aarch64-apple-darwin
else
  FF=amd64; NODE=x64; TARGET=x86_64-apple-darwin
fi
OS=$(sw_vers -productVersion)
IFS=. read -r MAJ MIN _ <<< "$OS.0"
[ "$MAJ" -gt 13 ] || { [ "$MAJ" -eq 13 ] && [ "$MIN" -ge 5 ]; } || die "Butuh macOS 13.5 atau lebih baru (Mac ini $OS)."
echo "macOS $OS, $TARGET"

say_step "Memeriksa Xcode Command Line Tools"
if ! xcode-select -p >/dev/null 2>&1; then
  xcode-select --install || true
  die "Selesaikan pemasangan Command Line Tools di jendela yang muncul, lalu jalankan skrip ini lagi."
fi

say_step "Memeriksa Rust"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
if ! command -v cargo >/dev/null; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  . "$HOME/.cargo/env"
fi
if command -v rustup >/dev/null; then rustup target add "$TARGET"; fi

say_step "Mengunduh yt-dlp, ffmpeg, dan Node untuk Mac"
T=tools-mac/$TARGET
mkdir -p "$T"
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
get() { curl -fL --retry 3 --progress-bar -o "$2" "$1"; }
check() { # file, sha256
  [ -n "$2" ] && [ "$(shasum -a 256 "$1" | cut -d' ' -f1)" = "$2" ] || die "Unduhan $(basename "$1") rusak. Jalankan lagi."
}
if [ ! -f "$T/yt-dlp" ]; then
  R=https://github.com/yt-dlp/yt-dlp/releases/latest/download
  get $R/yt-dlp_macos "$W/yt-dlp"
  check "$W/yt-dlp" "$(curl -fsSL $R/SHA2-256SUMS | awk '$2 == "yt-dlp_macos" {print $1}')"
  chmod +x "$W/yt-dlp"; mv "$W/yt-dlp" "$T/"
fi
for n in ffmpeg ffprobe; do
  if [ ! -f "$T/$n" ]; then
    U=$(curl -fsSL -r 0-0 -o /dev/null -w '%{url_effective}' "https://ffmpeg.martin-riedl.de/redirect/latest/macos/$FF/release/$n.zip")
    get "$U" "$W/$n.zip"
    check "$W/$n.zip" "$(curl -fsSL "$U.sha256" | grep -oE '[0-9a-f]{64}' | sed -n 1p)"
    unzip -oq "$W/$n.zip" -d "$W/$n-zip"
    chmod +x "$W/$n-zip/$n"; mv "$W/$n-zip/$n" "$T/"
  fi
done
if [ ! -f "$T/node" ]; then
  R=https://nodejs.org/dist/latest-v24.x
  read -r SUM NAME <<< "$(curl -fsSL $R/SHASUMS256.txt | grep "darwin-$NODE.tar.gz")"
  get "$R/$NAME" "$W/$NAME"
  check "$W/$NAME" "$SUM"
  tar -xzf "$W/$NAME" -C "$W"
  mv "$W/${NAME%.tar.gz}/bin/node" "$T/"
fi
"$T/ffmpeg" -version | sed -n 1p
"$T/ffprobe" -version | sed -n 1p
echo "node $("$T/node" --version)"
echo "yt-dlp $("$T/yt-dlp" --version)"

say_step "Mengompilasi (pertama kali bisa beberapa menit)"
export MACOSX_DEPLOYMENT_TARGET=13.5
(cd src-tauri && cargo build --release --locked --target "$TARGET")
(cd suno-engine && cargo build --release --locked --target "$TARGET")

say_step "Menyusun Evo Download.app"
APP="dist-mac/Evo Download.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/tools"
cp src-tauri/Info.plist "$APP/Contents/"
cp "src-tauri/target/$TARGET/release/evo-download" "$APP/Contents/MacOS/"
cp "suno-engine/target/$TARGET/release/suno-engine" "dist-mac/suno-engine"
chmod +x "dist-mac/suno-engine"
cp src-tauri/icons/icon.icns "$APP/Contents/Resources/"
cp "$T"/{yt-dlp,ffmpeg,ffprobe,node} "$APP/Contents/Resources/tools/"
# Tanda tangan lokal: wajib agar aplikasi bisa jalan di chip Apple.
codesign --force --sign - "$APP"
codesign --verify --strict "$APP"

say_step "Selesai"
echo "Aplikasi   : $PWD/$APP"
echo "Suno Engine: $PWD/dist-mac/suno-engine"
echo "Seret ke folder Applications, lalu buka."
open -R "$APP"
