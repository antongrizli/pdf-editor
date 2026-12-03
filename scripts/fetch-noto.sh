#!/usr/bin/env bash
# Reproduce the bundled static faces from the pinned Noto upstream archive.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
UPSTREAM="https://raw.githubusercontent.com/notofonts/noto-fonts/ffebf8c1ee449e544955a7e813c54f9b73848eac"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

cd "$TMP"
while read -r checksum file; do
  case "$file" in
    OFL.txt) path=LICENSE ;;
    NotoSans-*.ttf|NotoSansMono-*.ttf|NotoSerif-*.ttf)
      path="hinted/ttf/${file%%-*}/$file"
      ;;
    *) echo "Unexpected Noto asset: $file" >&2; exit 1 ;;
  esac
  curl --fail --silent --show-error --location "$UPSTREAM/$path" -o "$file"
done < "$ROOT/scripts/noto.sha256"
shasum -a 256 -c "$ROOT/scripts/noto.sha256"
mkdir -p "$ROOT/crates/fonts/assets/noto"
cp ./*.ttf OFL.txt "$ROOT/crates/fonts/assets/noto/"
