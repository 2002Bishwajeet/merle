#!/usr/bin/env bash
# Starts an alpha of the newest commit on main whose CI passed, when there is something new to release. The channels
# workflow runs it on a schedule (docs/RELEASING.md, "Alpha").
#   scripts/release/alpha.sh          at least 3 hours after the last alpha, and only for a change to the installed app
#   scripts/release/alpha.sh --now    at once, for any new commit
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
. scripts/release/versions.sh
now=${1:-}
skip() { echo "::notice::no alpha: $*"; exit 0; }
# Paths that can't change what is installed. The app embeds icons from docs/brand.
unshipped='\.md$|^(docs/(?!brand/)|scripts/(?!release/(package\.sh|dmg-requirements\.txt)$)|crates/fixture/)'
unshipped+='|^crates/[^/]+/(tests|examples)/|^(\.github|\.harness|\.claude|\.config|fuzz|tools)/'
unshipped+='|^(deny\.toml|clippy\.toml|rustfmt\.toml|skills-lock\.json|\.gitignore)$'

running=$(gh api "repos/$repo/actions/workflows/release.yml/runs?per_page=100" \
  --jq '[.workflow_runs[] | select(.event != "pull_request" and .status != "completed")] | length')
[ "$running" = 0 ] || skip "a release is running"

# By tag, so a release that failed also waits, and a build that keeps failing doesn't run all day.
tried=$(git for-each-ref --sort=-creatordate --count=1 --format='%(creatordate:unix)' 'refs/tags/v*-alpha.*')
[ -n "$now" ] || [ $(($(date +%s) - ${tried:-0})) -ge $((3 * 60 * 60)) ] || skip "the last one started less than 3 hours ago"

last=$(published -alpha | newest)
green=$(gh api "repos/$repo/actions/workflows/ci.yml/runs?branch=main&event=push&status=success&per_page=100" \
  --jq '.workflow_runs[].head_sha')
commit=$(git rev-list --first-parent ${last:+"^$last"} HEAD | grep -m1 -xF "${green:-none}" || true)
[ -n "$commit" ] || skip "no commit since ${last:-the start} has passed CI"
buildable "$commit" || skip "release.yml at $commit doesn't set the version"
if [ -z "$now" ] && [ -n "$last" ]; then
  shipped=$(git diff --name-only --no-renames "$last" "$commit" | grep -vP "$unshipped" || true)
  [ -n "$shipped" ] || skip "nothing since $last changes the installed app"
fi

# A beta or stable release closes its version, as semver puts every alpha of it below them. Cargo.toml can ask for a
# later version than the tags do, for a new major version say.
newest_base=$(base "$(release_tags | newest)")
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([0-9.]*\).*/v\1/p' Cargo.toml)
if ! later "$version" "${newest_base:-v0.0.0}"; then
  version=$newest_base
  if release_tags | grep -qE "^$version(-beta\..*)?$"; then
    IFS=. read -r major minor _ <<<"$version"
    version=$major.$((minor + 1)).0
  fi
fi
start "$(next "$version" alpha)" "$commit"
