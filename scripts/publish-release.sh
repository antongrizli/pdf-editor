#!/usr/bin/env bash
# Publishes CI-built files to GitHub Releases.
#   publish-release.sh version refs/tags/vX.Y.Z   prints X.Y.Z, fails on any other ref
#   publish-release.sh publish <dir>              needs GITHUB_REF, GITHUB_SHA, GITHUB_REPOSITORY
# A tag makes a stable release; refs/heads/main replaces the "nightly" pre-release.
set -euo pipefail

version() {
  local n='(0|[1-9][0-9]*)'
  if [[ $1 =~ ^refs/tags/v($n\.$n\.$n)$ ]]; then
    echo "${BASH_REMATCH[1]}"
  else
    echo "error: release tags must look like v1.2.3, got $1" >&2
    return 1
  fi
}

notes() {
  cat <<NOTES
Requires an Apple Silicon Mac with macOS 14 or later.

The app is signed ad hoc and **not notarized**, so macOS blocks a downloaded copy.
Drag it to Applications, then run once:

\`\`\`
xattr -dr com.apple.quarantine "/Applications/PDF Editor.app"
\`\`\`

Built from commit $GITHUB_SHA.
NOTES
}

publish_stable() {
  local tag=${GITHUB_REF#refs/tags/} number
  number=$(version "$GITHUB_REF")
  if gh release view "$tag" >/dev/null 2>&1; then
    gh release upload "$tag" "$@" --clobber
  else
    gh release create "$tag" "$@" --verify-tag --title "PDF Editor $number" \
      --notes "$(notes)" --generate-notes
  fi
}

publish_nightly() {
  local title="PDF Editor nightly"
  if git rev-parse -q --verify refs/tags/nightly >/dev/null; then
    if [ "$(git rev-parse 'refs/tags/nightly^{commit}')" != "$GITHUB_SHA" ] &&
      git merge-base --is-ancestor "$GITHUB_SHA" refs/tags/nightly; then
      echo "nightly is already newer than $GITHUB_SHA; leaving it"
      return
    fi
    # Compared with the released commit, not the previous push, so no code change is skipped.
    local changed
    changed=$(git diff --name-only refs/tags/nightly "$GITHUB_SHA")
    if [ -n "$changed" ] && ! grep -qv '\.md$' <<<"$changed"; then
      echo "only documentation changed since nightly; leaving it"
      return
    fi
  fi
  if gh release view nightly >/dev/null 2>&1; then
    gh release upload nightly "$@" --clobber
    gh api -X PATCH "repos/$GITHUB_REPOSITORY/git/refs/tags/nightly" -f "sha=$GITHUB_SHA" -F force=true
    gh release edit nightly --title "$title" --notes "$(notes)" --prerelease
  else
    gh release create nightly "$@" --target "$GITHUB_SHA" --title "$title" \
      --notes "$(notes)" --prerelease --latest=false
  fi
}

case ${1:-} in
  version) version "$2" ;;
  publish)
    case $GITHUB_REF in
      refs/tags/*) publish_stable "$2"/* ;;
      refs/heads/main) publish_nightly "$2"/* ;;
      *) echo "error: nothing to publish for $GITHUB_REF" >&2; exit 1 ;;
    esac
    ;;
  *) echo "usage: $0 version <ref> | publish <dir>" >&2; exit 2 ;;
esac
