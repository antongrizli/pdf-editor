#!/usr/bin/env bash
# Tests publish-release.sh against a temporary git repository and a fake gh.
set -euo pipefail
script="$(cd "$(dirname "$0")" && pwd)/publish-release.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

mkdir "$tmp/bin" "$tmp/repo" "$tmp/files"
cat > "$tmp/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "$*" >> "$GH_LOG"
if [ "$1 $2" = "release view" ]; then [ "${GH_EXISTS:-0}" = 1 ]; fi
GH
chmod +x "$tmp/bin/gh"
touch "$tmp/files/app.dmg"
export PATH="$tmp/bin:$PATH" GH_LOG="$tmp/gh.log" GITHUB_REPOSITORY=o/r

cd "$tmp/repo"
git init -q
git config user.name t
git config user.email t@example.com
commit() { echo "$RANDOM$RANDOM" >> "$1"; git add "$1"; git commit -qm "$1"; git rev-parse HEAD; }
first=$(commit code.rs)
code=$(commit code.rs)
docs=$(commit README.md)

fail() { echo "FAIL: $*" >&2; cat "$GH_LOG" >&2; exit 1; }
publish() { : > "$GH_LOG"; GITHUB_REF=$1 GITHUB_SHA=$2 bash "$script" publish "$tmp/files" >/dev/null; }
called() { grep -q -- "$1" "$GH_LOG" || fail "expected: $1"; }
unchanged() { ! grep -qE 'release (create|upload|edit)|PATCH' "$GH_LOG" || fail "expected no changes"; }

[ "$(bash "$script" version refs/tags/v1.2.3)" = 1.2.3 ] || fail "version"
for bad in v1.2 v1.2.3-rc1 vnext v01.2.3; do
  ! bash "$script" version "refs/tags/$bad" >/dev/null 2>&1 || fail "accepted $bad"
done

# First nightly: no tag yet.
publish refs/heads/main "$first"
called 'release create nightly'
called "--target $first"
called '--prerelease'

git tag nightly "$first"
export GH_EXISTS=1
publish refs/heads/main "$code"
called 'release upload nightly .*--clobber'
called "sha=$code"
called 'release edit nightly'

# A later docs-only commit must not hide the unreleased code change before it.
publish refs/heads/main "$docs"
called "sha=$docs"

# Only *.md changed since the nightly.
git tag -f nightly "$code" >/dev/null
publish refs/heads/main "$docs"
unchanged

# An older run that finishes late.
publish refs/heads/main "$first"
unchanged

GH_EXISTS=0 publish refs/tags/v1.2.3 "$code"
called 'release create v1.2.3 .*--verify-tag'
called '--generate-notes'

publish refs/tags/v1.2.3 "$code"
called 'release upload v1.2.3 .*--clobber'
echo "publish-release: all cases passed"
