#!/usr/bin/env bash
# Copies the newest alpha's manifest and its signature to the release tagged `alpha`, creating it when missing. Alpha
# builds read the manifest there (crates/app/src/update.rs), as GitHub's "latest" skips pre-releases. The newest is by
# version, not by date, among the alphas published with a signed manifest, so running this again is always safe.
#   scripts/release/alpha-channel.sh
set -euo pipefail
repo=${GITHUB_REPOSITORY:-2002Bishwajeet/merle}
tags=$(gh api "repos/$repo/releases" --paginate --jq '.[] | select(.draft | not) | select(.tag_name | test("^v.*-"))
  | select([.assets[].name] | contains(["latest-alpha.json", "latest-alpha.json.sig"])) | .tag_name')
newest=$(sort -V <<<"$tags" | tail -n 1)
[ -n "$newest" ] || { echo "::warning::no alpha has a signed manifest: alpha builds find no updates"; exit 0; }
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
gh release download "$newest" -R "$repo" -D "$dir" -p latest-alpha.json -p latest-alpha.json.sig
gh release view alpha -R "$repo" >/dev/null 2>&1 ||
  gh release create alpha -R "$repo" --prerelease --latest=false --title "Alpha channel" \
    --notes "Merle's alpha builds look here for updates. To install Merle, pick a numbered release."
gh release upload alpha "$dir/latest-alpha.json" "$dir/latest-alpha.json.sig" -R "$repo" --clobber
echo "alpha builds are offered $newest"
