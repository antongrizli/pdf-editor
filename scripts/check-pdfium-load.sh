#!/usr/bin/env bash
# Checks that macOS lets a process signed like the app load the bundled PDFium.
# A small host is signed with the app's own flags and entitlements, then dlopens the library.
# usage: check-pdfium-load.sh "path/to/PDF Editor.app"
set -euo pipefail
app=$(cd "$1" && pwd) # hardened programs reject relative library paths
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

cat > "$tmp/host.c" <<'C'
#include <dlfcn.h>
#include <stdio.h>
int main(int argc, char **argv) {
  if (argc == 2 && dlopen(argv[1], RTLD_NOW)) return 0;
  fprintf(stderr, "%s\n", dlerror());
  return 1;
}
C
cc "$tmp/host.c" -o "$tmp/host"

args=(--force --sign -)
info=$(codesign -dv "$app" 2>&1) # not piped: grep -q under pipefail can hide a match
if grep -q 'flags=.*runtime' <<<"$info"; then args+=(--options runtime); fi
codesign -d --entitlements - --xml "$app" > "$tmp/entitlements.plist" 2>/dev/null
if [ -s "$tmp/entitlements.plist" ]; then args+=(--entitlements "$tmp/entitlements.plist"); fi
codesign "${args[@]}" "$tmp/host"

"$tmp/host" "$app/Contents/Resources/libpdfium.dylib"
echo "PDFium loads under the app's signing settings"
