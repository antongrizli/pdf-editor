#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

root=vendor/inpainting
base=https://huggingface.co/gumka/lama-coreml/resolve/201e8419315fdf26a822cfd1d15c94bc9d48d258
mkdir -p "$root"
stage=$(mktemp -d "$root/.build.XXXXXX")
trap 'rm -r "$stage"' EXIT

fetch() {
    local file=$1 hash=$2
    mkdir -p "$stage/$(dirname "$file")"
    if [[ -f "$root/$file" ]] && printf '%s  %s\n' "$hash" "$root/$file" | shasum -a 256 -c --status; then
        cp "$root/$file" "$stage/$file"
    else
        curl --fail --silent --show-error --location --retry 2 "$base/$file" -o "$stage/$file"
    fi
    printf '%s  %s\n' "$hash" "$stage/$file" | shasum -a 256 -c --status
}

fetch LaMa.mlpackage/Manifest.json c814fff3cedf827c044094545ef80b0280b6cb8dd0e5c0bcf69fd31921191e58
fetch LaMa.mlpackage/Data/com.apple.CoreML/model.mlmodel 06a100ef99e0fd16326a3a8c4a687d13f7b26f544ea906a75338932d8554f953
fetch LaMa.mlpackage/Data/com.apple.CoreML/weights/weight.bin d0541f6044a94cd4982bfdac074fc1ccfe11d8f1f590c299d6b5071b501fc184
fetch LICENSE 62c7a1e35f56406896d7aa7ca52d0cc0d272ac022b5d2796e7d6905db8a3636a

swiftc -O -target arm64-apple-macos14.0 crates/ocr/native/Inpaint.swift -o "$stage/inpaint"
"$stage/inpaint" compile "$stage/LaMa.mlpackage" "$stage/LaMa.mlmodelc"
mkdir -p "$root/LaMa.mlmodelc"
cp -R "$stage/LaMa.mlmodelc/." "$root/LaMa.mlmodelc/"
cp "$stage/inpaint" "$stage/LICENSE" "$root/"
