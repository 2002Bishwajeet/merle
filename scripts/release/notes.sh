#!/usr/bin/env bash
# Prints the release notes of a tag: the merged PRs since the last release of its channel, grouped by label
# (.github/release.yml), after docs/releases/<tag>.md for a beta or a stable release. That file comes from main, as the
# commit was an alpha before it was written.
#   scripts/release/notes.sh <tag>
set -euo pipefail
. "$(dirname "$0")/versions.sh"
tag=$1
case $tag in
  *-alpha.*) channel=-alpha ;;
  *-beta.*) channel='-beta|^[^-]*$' ;;
  *) channel='^[^-]*$' ;;
esac
if [[ $tag != *-alpha.* ]]; then
  gh api "repos/$repo/contents/docs/releases/$tag.md?ref=main" -H 'Accept: application/vnd.github.raw+json'
  echo
fi
releases=$(published "$channel")
previous=$(printf '%s\n' "$releases" "$tag" | sort -u | by_version | grep -xF -B1 "$tag" | grep -vxF "$tag" || true)
gh api "repos/$repo/releases/generate-notes" -f tag_name="$tag" ${previous:+-f previous_tag_name="$previous"} -q .body
