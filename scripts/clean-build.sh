#!/usr/bin/env bash
# Keeps the build folder bounded: runs `cargo clean` once target/ passes a limit.
# Usage: scripts/clean-build.sh [max-GB]   (default 10)
set -euo pipefail

limit="${1:-10}"
if [ "$#" -gt 1 ] || ! [[ "$limit" =~ ^[0-9]+$ ]]; then
  echo "usage: $0 [max-GB]" >&2
  exit 2
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
target="$root/target"
if [ ! -d "$target" ]; then
  echo "$target does not exist; nothing to clean."
  exit 0
fi

kb="$(du -sk "$target" | cut -f1)"
echo "$target: $((kb / 1048576)) GB (limit ${limit} GB)"
if [ "$kb" -le $((limit * 1048576)) ]; then
  exit 0
fi
cargo clean --manifest-path "$root/Cargo.toml" --target-dir "$target"
