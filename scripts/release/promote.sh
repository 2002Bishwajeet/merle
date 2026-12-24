#!/usr/bin/env bash
# Releases the commit of a published alpha as a beta, or that of the newest beta as stable. The channels workflow runs
# it when a person starts it with a tag (docs/RELEASING.md, "Beta" and "Stable").
#   scripts/release/promote.sh <tag>
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
. scripts/release/versions.sh
from=${1:-}
die() { echo "::error::$*" >&2; exit 1; }
[[ $from =~ $release_tag && $from == *-* ]] || die "give the tag of an alpha or a beta, such as v0.2.0-alpha.7"
[ -n "$(published "^${from//./\\.}$")" ] || die "$from is not a published release"
buildable "$from" || die "$from is from before release.yml could build it under another version; choose a later one"

stable=$(release_tags | { grep -v -- - || true; } | newest)
beta=$(release_tags | { grep -- -beta || true; } | newest)
if [[ $from == *-beta.* ]]; then
  [ "$from" = "$beta" ] || die "$beta is newer than $from"
  to=$(base "$from")
else
  for released in $stable $beta; do
    git merge-base --is-ancestor "$released" "$from" || die "$from doesn't have everything $released has"
  done
  # Betas count up until their version is stable, whatever version the alpha has by then.
  to=$(base "$from")
  if [ -n "$beta" ] && later "$(base "$beta")" "${stable:-v0.0.0}"; then to=$(base "$beta"); fi
  if [ -n "$beta" ] && [ "$(git rev-parse "$beta^{commit}")" = "$(git rev-parse "$from^{commit}")" ]; then
    die "$from is already $beta; if its release failed, re-run that"
  fi
  to=$(next "$to" beta)
fi
[ -z "$stable" ] || later "$to" "$stable" || die "$stable is already out; choose a release of a later version"
[ -s "docs/releases/$to.md" ] || die "write docs/releases/$to.md on main first: $from becomes $to"
start "$to" "$from^{commit}"
