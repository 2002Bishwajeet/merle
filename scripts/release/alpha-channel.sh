#!/usr/bin/env bash
# Copies the newest alpha's manifest and its signature to the release tagged `alpha`, and the newest beta's to the one
# tagged `beta`, creating them when missing. Alpha and beta builds read the manifests there (crates/app/src/update.rs),
# as GitHub's "latest" skips pre-releases. The newest is by version, not by date, among those published with a signed
# manifest, so running this again is always safe.
#   scripts/release/alpha-channel.sh
set -euo pipefail
repo=${GITHUB_REPOSITORY:-2002Bishwajeet/merle}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for channel in alpha beta; do
  manifest=latest-$channel.json
  tags=$(gh api "repos/$repo/releases" --paginate --jq '.[] | select(.draft | not) | select(.tag_name | test("^v.*-"))
    | select((["'"$manifest"'", "'"$manifest"'.sig"] - [.assets[].name]) == []) | .tag_name')
  newest=$(sort -V <<<"$tags" | tail -n 1)
  [ -n "$newest" ] || { echo "::notice::no $channel has a signed manifest: $channel builds find no updates of their own"; continue; }
  gh release download "$newest" -R "$repo" -D "$tmp" -p "$manifest" -p "$manifest.sig"
  gh release view "$channel" -R "$repo" >/dev/null 2>&1 ||
    gh release create "$channel" -R "$repo" --prerelease --latest=false --title "${channel^} channel" \
      --notes "Merle's $channel builds look here for updates. To install Merle, pick a numbered release."
  gh release upload "$channel" "$tmp/$manifest" "$tmp/$manifest.sig" -R "$repo" --clobber
  echo "$channel builds are offered $newest"
done
