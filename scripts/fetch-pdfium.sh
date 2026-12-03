#!/usr/bin/env bash
# Downloads and verifies libpdfium.dylib into vendor/pdfium/lib/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/pdfium.env"
URL="$PDFIUM_URL"
SHA_FILE="$ROOT/scripts/pdfium.sha256"
LIB_DIR="$ROOT/vendor/pdfium/lib"
LIB="$LIB_DIR/libpdfium.dylib"
STAMP="$LIB_DIR/.archive.sha256"

sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }

if [[ -f "$LIB" && -f "$STAMP" && -f "$SHA_FILE" ]] \
   && [[ "$(cat "$STAMP")" == "$(cut -d' ' -f1 "$SHA_FILE")" ]]; then
  echo "pdfium already present"
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "Downloading $URL"
curl -fsSL "$URL" -o "$TMP/pdfium.tgz"
ACTUAL="$(sha256 "$TMP/pdfium.tgz")"

if [[ ! -f "$SHA_FILE" ]]; then
  echo "$ACTUAL  pdfium-mac-arm64.tgz" > "$SHA_FILE"
  echo "NOTICE: wrote $SHA_FILE (first run); commit it."
fi

EXPECTED="$(cut -d' ' -f1 "$SHA_FILE")"
if [[ "$ACTUAL" != "$EXPECTED" ]]; then
  echo "SHA-256 mismatch: expected $EXPECTED, got $ACTUAL" >&2
  exit 1
fi

mkdir -p "$LIB_DIR"
tar -xzf "$TMP/pdfium.tgz" -C "$TMP" lib/libpdfium.dylib
mv "$TMP/lib/libpdfium.dylib" "$LIB"
echo "$ACTUAL" > "$STAMP"
echo "$LIB"
