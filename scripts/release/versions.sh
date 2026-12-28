# Sourced by alpha.sh, promote.sh and notes.sh: the order of release tags, and how a release starts.
repo=${GITHUB_REPOSITORY:-2002Bishwajeet/merle}
number='(0|[1-9][0-9]*)'
release_tag="^v$number\.$number\.$number(-(alpha|beta)\.$number)?$"

# by_version: the tags on stdin in semver's order. sort -V puts ~ before the end of a line, so v0.2.0~beta.1 < v0.2.0.
by_version() { tr - '~' | sort -V | tr '~' -; }
newest() { by_version | tail -n 1; }
base() { echo "${1%%-*}"; }
later() { [ "$1" != "$2" ] && [ "$(printf '%s\n' "$1" "$2" | newest)" = "$1" ]; }

release_tags() { git tag -l 'v*' | grep -E "$release_tag" || true; }
# next <base> <alpha|beta>: the first unused number, counting tags whose release failed.
next() {
  local last
  last=$(release_tags | sed -n "s/^$1-$2\.//p" | sort -n | tail -n 1)
  echo "$1-$2.$((${last:-0} + 1))"
}
# published <regex>: the tags of published releases that match it.
published() {
  local tags
  tags=$(gh api "repos/$repo/releases" --paginate --jq '.[] | select(.draft | not) | .tag_name') || return 1
  grep -E "$release_tag" <<<"$tags" | grep -E -- "$1" || true
}

# A release runs the workflow of its own commit, so one from before release.yml set the version can't be built.
buildable() { git grep -q scripts/release/set-version.sh "$1" -- .github/workflows/release.yml; }
# start <tag> <commit>: a tag made with GITHUB_TOKEN starts no workflow, but a dispatch with it does. The tag goes
# through the API, as GitHub can refuse that token's git push of a tag on a commit whose workflows have changed since.
start() {
  local commit object
  commit=$(git rev-parse "$2^{commit}")
  object=$(gh api "repos/$repo/git/tags" -f tag="$1" -f message="Merle ${1#v}" -f object="$commit" -f type=commit \
    -f "tagger[name]=github-actions[bot]" -f "tagger[email]=41898282+github-actions[bot]@users.noreply.github.com" \
    -f "tagger[date]=$(date -u +%Y-%m-%dT%H:%M:%SZ)" --jq .sha)
  gh api "repos/$repo/git/refs" -f ref="refs/tags/$1" -f sha="$object" >/dev/null
  gh workflow run release.yml -R "$repo" --ref "$1"
  echo "::notice::releasing $1 from $commit"
}
