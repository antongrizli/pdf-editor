#!/usr/bin/env bash
# Regenerates THIRD_PARTY_NOTICES.md (Rust crates + npm production deps + icons + PDFium).
# Requires: cargo-about (brew install cargo-about), Node/npm, network (npm + PDFium archive).
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT/scripts/pdfium.env"
URL="$PDFIUM_URL"
SHA_FILE="$ROOT/scripts/pdfium.sha256"
FINAL="$ROOT/THIRD_PARTY_NOTICES.md"
TMP="$(mktemp -d)"
OUT="$TMP/notices.md"
trap 'rm -rf "$TMP"' EXIT

cd "$ROOT"
cargo about generate about.hbs > "$OUT"

{
  echo
  echo "## npm production dependencies"
  echo
  (cd ui && npx --yes license-checker-rseidelsohn@4.4.2 --production --markdown \
     --excludePackages "pdf-editor-ui@0.0.0")
  echo
  echo "## Icons (Lucide, ISC)"
  echo
  echo '```'
  cat "$ROOT/ui/src/shell/LUCIDE-LICENSE.txt"
  echo
  echo '```'
  echo
  echo "## Bundled fonts (OFL-1.1)"
  echo
  echo "Noto Sans, Noto Serif, and Noto Sans Mono from the pinned notofonts/noto-fonts archive. The"
  echo "fonts below stand in, with the same letter widths, for popular fonts that may be missing; they are"
  echo "shipped unmodified (reproduce them with scripts/fetch-fonts.sh)."
  echo
  echo '```'
  cat "$ROOT/crates/fonts/assets/noto/OFL.txt"
  echo
  echo '```'
  echo
  echo "Carlito (the metric-compatible stand-in for Calibri), from the pinned google/fonts repository."
  echo
  echo '```'
  cat "$ROOT/crates/fonts/assets/carlito/OFL.txt"
  echo
  echo '```'
  echo
  echo "Caladea (Cambria), from the pinned huertatipografica/Caladea repository."
  echo
  echo '```'
  cat "$ROOT/crates/fonts/assets/caladea/OFL.txt"
  echo
  echo '```'
  echo
  echo "Liberation Sans, Liberation Serif and Liberation Mono (Arial, Times New Roman, Courier New), from the official Liberation Fonts 2.1.5 release."
  echo
  echo '```'
  cat "$ROOT/crates/fonts/assets/liberation/LICENSE"
  echo
  echo '```'
  echo
  echo "Selawik (Segoe UI), from the pinned microsoft/Selawik repository."
  echo
  echo '```'
  cat "$ROOT/crates/fonts/assets/selawik/LICENSE.txt"
  echo
  echo '```'
  echo
  echo "## Standard PDF font metrics (Apache-2.0)"
  echo
  echo "From PDF.js, copyright 2012 Mozilla Foundation. See the bundled license in"
  echo '`crates/pdf-core/assets/pdfjs-font-metrics.LICENSE`.'
  echo "Modified: the glyph advances were converted to per-character tables in"
  echo '`crates/pdf-core/src/text/standard_widths.rs`. The advances originate in the'
  echo "Core 14 AFM metrics published by Adobe Systems Incorporated, which permit use,"
  echo "copying and distribution for any purpose; no AFM file is redistributed."
  echo
  echo "## PDFium (BSD-3-Clause and bundled libraries)"
  echo
  echo "The app bundles \`libpdfium.dylib\` from pdfium-binaries ($URL)."
  echo "The texts below are taken from \`licenses/\` inside that archive."
  echo
} >> "$OUT"

# PDFIUM_ARCHIVE (local file) is a test hook; normally the archive is downloaded.
if [[ -n "${PDFIUM_ARCHIVE:-}" ]]; then cp "$PDFIUM_ARCHIVE" "$TMP/pdfium.tgz"; else curl -fsSL "$URL" -o "$TMP/pdfium.tgz"; fi
ACTUAL="$(shasum -a 256 "$TMP/pdfium.tgz" | cut -d' ' -f1)"
EXPECTED="$(cut -d' ' -f1 "$SHA_FILE")"
if [[ "$ACTUAL" != "$EXPECTED" ]]; then
  echo "SHA-256 mismatch for PDFium archive: expected $EXPECTED, got $ACTUAL" >&2
  exit 1
fi
tar -xzf "$TMP/pdfium.tgz" -C "$TMP" licenses LICENSE
for f in "$TMP"/licenses/*; do
  {
    echo "### $(basename "$f")"
    echo
    echo '```'
    cat "$f"
    echo
    echo '```'
    echo
  } >> "$OUT"
done
{
  echo "### pdfium-binaries packaging (LICENSE)"
  echo
  echo '```'
  cat "$TMP/LICENSE"
  echo
  echo '```'
} >> "$OUT"

{
  echo
  echo "## Dancing Script"
  echo
  echo "The typed-signature editor bundles Dancing Script under the SIL Open Font License 1.1."
  echo "[Font source](https://github.com/googlefonts/DancingScript/tree/291f87c05206179b6bfd53735a5638b5cc84e3b3)"
  echo
  echo '```'
  cat "$ROOT/ui/src/sign/assets/OFL.txt"
  echo
  echo '```'
} >> "$OUT"

mv "$OUT" "$FINAL"
