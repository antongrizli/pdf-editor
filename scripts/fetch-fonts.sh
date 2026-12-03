#!/usr/bin/env bash
# Reproduce the bundled metric-compatible fonts from their pinned upstream sources:
#   Carlito (Calibri), Caladea (Cambria), Liberation (Arial, Times New Roman, Courier New),
#   Selawik (Segoe UI). All are SIL OFL 1.1 and are shipped unmodified.
# Every downloaded archive and every resulting file is checked against pinned SHA-256 sums.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
GOOGLE_FONTS=869789e84da92782c144d83d69b64cec54905b5f      # google/fonts: ofl/carlito
CALADEA=336a529cfad3d103d6527752686f8331d13e820a           # huertatipografica/Caladea
SELAWIK=89362e84731d1f5777fa078fd4d5ebbd339e4378           # microsoft/Selawik
LIBERATION_URL="https://github.com/liberationfonts/liberation-fonts/files/7261482/liberation-fonts-ttf-2.1.5.tar.gz"
SELAWIK_ZIP_URL="https://github.com/microsoft/Selawik/releases/download/1.01/Selawik_Release.zip"
ASSETS="$ROOT/crates/fonts/assets"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fetch() { curl --fail --silent --show-error --location --max-time 300 "$1" -o "$2"; }

cd "$TMP"
mkdir carlito caladea liberation selawik
for style in Regular Bold Italic BoldItalic; do
  fetch "https://raw.githubusercontent.com/google/fonts/$GOOGLE_FONTS/ofl/carlito/Carlito-$style.ttf" "carlito/Carlito-$style.ttf"
  fetch "https://raw.githubusercontent.com/huertatipografica/Caladea/$CALADEA/fonts/ttf/Caladea-$style.ttf" "caladea/Caladea-$style.ttf"
done
fetch "https://raw.githubusercontent.com/google/fonts/$GOOGLE_FONTS/ofl/carlito/OFL.txt" carlito/OFL.txt
fetch "https://raw.githubusercontent.com/huertatipografica/Caladea/$CALADEA/OFL.txt" caladea/OFL.txt
fetch "https://raw.githubusercontent.com/microsoft/Selawik/$SELAWIK/LICENSE.txt" selawik/LICENSE.txt

fetch "$LIBERATION_URL" liberation-fonts-ttf-2.1.5.tar.gz
fetch "$SELAWIK_ZIP_URL" Selawik_Release.zip
shasum -a 256 -c "$ROOT/scripts/fonts-archives.sha256"
mkdir lib sel
tar -xzf liberation-fonts-ttf-2.1.5.tar.gz -C lib
unzip -q Selawik_Release.zip -d sel
cp lib/liberation-fonts-ttf-2.1.5/Liberation*.ttf lib/liberation-fonts-ttf-2.1.5/LICENSE lib/liberation-fonts-ttf-2.1.5/AUTHORS liberation/
cp sel/selawk.ttf selawik/Selawik-Regular.ttf
cp sel/selawkb.ttf selawik/Selawik-Bold.ttf

# Check the assembled files before they replace anything.
(cd "$TMP" && shasum -a 256 -c "$ROOT/scripts/fonts.sha256")
for dir in carlito caladea liberation selawik; do
  mkdir -p "$ASSETS/$dir"
  cp "$dir"/* "$ASSETS/$dir/"
done
echo "Fonts written to $ASSETS"
