#!/usr/bin/env bash
# Runs alpha.sh, promote.sh, notes.sh and set-version.sh in throwaway repositories, with a stand-in for gh: published
# releases, green commits and running releases are files, and what it dispatches is written down.
set -uo pipefail
scripts=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0
export STATE=$tmp/state GITHUB_REPOSITORY=someone/merle
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE
mkdir "$tmp/bin"
cat >"$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
[ ! -e "$STATE/down" ] || { echo "gh: HTTP 502" >&2; exit 1; }
case "$1 $2" in
  "api repos/someone/merle/releases") jq -Rn '[inputs | {tag_name: ., draft: false}] + [{tag_name: "v9.0.0-alpha.1", draft: true}]' <"$STATE/published" | jq -r "$5" ;;
  "api repos/someone/merle/actions/workflows/release.yml/runs?per_page=100") jq -r "$4" "$STATE/runs" ;;
  "api repos/someone/merle/actions/workflows/ci.yml/runs?branch=main&event=push&status=success&per_page=100")
    jq -Rn '{workflow_runs: [inputs | {head_sha: .}]}' <"$STATE/green" | jq -r "$4" ;;
  "api repos/someone/merle/contents/docs/releases/"*) echo "written for ${2##*/}" ;;
  "api repos/someone/merle/releases/generate-notes") shift 2; echo "generated $*" ;;
  "api repos/someone/merle/git/tags")
    shift 2; declare -A field
    while [ "$1" = -f ]; do field[${2%%=*}]=${2#*=}; shift 2; done
    printf 'object %s\ntype commit\ntag %s\ntagger %s <%s> %s +0000\n\n%s\n' "${field[object]}" "${field[tag]}" \
      "${field[tagger[name]]}" "${field[tagger[email]]}" "$(date -d "${field[tagger[date]]}" +%s)" "${field[message]}" | git mktag ;;
  "api repos/someone/merle/git/refs") git update-ref "${4#ref=}" "${6#sha=}" "" ;;
  "workflow run") echo "$3 $7" >>"$STATE/dispatched" ;;
  *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
STUB
chmod +x "$tmp/bin/gh"
export PATH="$tmp/bin:$PATH"

# start <name>: a repository at version 0.2.0-alpha.1 whose main has one green commit.
start() {
  name=$1
  cd "$tmp" && rm -rf repo "$STATE" && mkdir "$STATE"
  touch "$STATE"/{published,green,dispatched}; echo '{"workflow_runs": []}' >"$STATE/runs"
  git init -q -b main repo && cd repo
  mkdir -p scripts/release .github/workflows
  cp "$scripts"/{versions,alpha,promote,notes,set-version}.sh scripts/release
  echo "run: scripts/release/set-version.sh" >.github/workflows/release.yml
  printf '[workspace.package]\nversion = "0.2.0-alpha.1"\n' >Cargo.toml
  commit crates/app/src/main.rs
}
red() { mkdir -p "$(dirname "$1")"; echo "$RANDOM" >>"$1"; git add -A; git commit -qm "$1"; }
commit() { red "$1"; git rev-parse HEAD >>"$STATE/green"; }
# tagged <tag> [hours ago] [commit]: a tag whose release failed. released: one that was published.
tagged() { GIT_COMMITTER_DATE="@$(($(date +%s) - ${2:-9} * 3600)) +0000" git tag -a "$1" -m "$1" "${3:-HEAD}"; }
released() { tagged "$@"; echo "$1" >>"$STATE/published"; }
running() { echo "{\"workflow_runs\": [{\"event\": \"$1\", \"status\": \"$2\"}]}" >"$STATE/runs"; }
ok() { echo "ok $name: $1"; }
bad() { echo "FAIL $name: $1"; sed 's/^/    /' "$STATE/out"; fail=1; }
# expect <tag> <commit> <script...>: the script tags that commit and dispatches the release once.
expect() {
  local tag=$1 at; at=$(git rev-parse "$2^{commit}"); shift 2
  : >"$STATE/dispatched"
  if scripts/release/"$@" >"$STATE/out" 2>&1 && [ "$(cat "$STATE/dispatched")" = "release.yml $tag" ] &&
    [ "$(git rev-parse -q --verify "$tag^{commit}")" = "$at" ]; then ok "$tag"
  else bad "want $tag, dispatched '$(cat "$STATE/dispatched")'"; fi
}
# nothing <words> <script...>: the script says why and starts nothing.
nothing() {
  local words=$1 tags; shift
  tags=$(git tag)
  : >"$STATE/dispatched"
  scripts/release/"$@" >"$STATE/out" 2>&1
  if grep -qF -- "$words" "$STATE/out" && [ ! -s "$STATE/dispatched" ] && [ "$tags" = "$(git tag)" ]
  then ok "$words"; else bad "want nothing: $words"; fi
}

start "alphas count up, on the newest green commit"
released v0.2.0-alpha.9; commit a.rs; commit b.rs; green=$(git rev-parse HEAD); red c.rs
expect v0.2.0-alpha.10 "$green" alpha.sh

start "a commit that has its alpha isn't released again"
released v0.2.0-alpha.1
nothing "no commit since v0.2.0-alpha.1 has passed CI" alpha.sh
nothing "no commit since v0.2.0-alpha.1 has passed CI" alpha.sh --now

start "three hours between alphas, but not for a person"
released v0.2.0-alpha.1 2; commit a.rs
nothing "less than 3 hours ago" alpha.sh
expect v0.2.0-alpha.2 HEAD alpha.sh --now
commit b.rs
nothing "less than 3 hours ago" alpha.sh

start "one release at a time"
released v0.2.0-alpha.1; commit a.rs
for status in queued in_progress waiting; do running workflow_dispatch $status; nothing "a release is running" alpha.sh --now; done
running pull_request in_progress
expect v0.2.0-alpha.2 HEAD alpha.sh

start "docs, tests and CI alone cause no alpha, but a person can release them"
released v0.2.0-alpha.1
for path in docs/SPEC.md README.md docs/brand/BRAND.md .github/workflows/ci.yml crates/app/tests/ui.rs scripts/gate.sh scripts/release/notes.sh; do commit $path; done
nothing "nothing since v0.2.0-alpha.1 changes the installed app" alpha.sh
expect v0.2.0-alpha.2 HEAD alpha.sh --now

for path in Cargo.lock crates/engine/src/lib.rs crates/app/assets/tests/a.svg docs/brand/icons/merle-32.png packaging/merle.ico scripts/release/package.sh rust-toolchain.toml; do
  start "$path is in the installed app"
  released v0.2.0-alpha.1; commit docs/SPEC.md; commit "$path"
  expect v0.2.0-alpha.2 HEAD alpha.sh
done

start "a failed release leaves its number unused, and the next one takes the newest commit"
released v0.2.0-alpha.1; commit a.rs; tagged v0.2.0-alpha.2 1
nothing "less than 3 hours ago" alpha.sh
git tag -d v0.2.0-alpha.2 >/dev/null; tagged v0.2.0-alpha.2 4
expect v0.2.0-alpha.3 HEAD alpha.sh

start "once a beta exists, alphas belong to the next version"
released v0.2.0-alpha.7; released v0.2.0-beta.1; commit a.rs
expect v0.3.0-alpha.1 HEAD alpha.sh

start "alphas of the next version go on after a later beta and the stable release"
released v0.2.0-alpha.7; released v0.2.0-beta.1; released v0.3.0-alpha.1; released v0.2.0-beta.2; released v0.2.0; commit a.rs
expect v0.3.0-alpha.2 HEAD alpha.sh

start "after a stable release, alphas belong to the next version"
released v0.9.0; released v0.9.0-alpha.1; commit a.rs
expect v0.10.0-alpha.1 HEAD alpha.sh

start "Cargo.toml can ask for a later version, never an earlier one"
released v0.2.0-alpha.7; sed -i s/0.2.0-alpha.1/1.0.0/ Cargo.toml; commit a.rs
expect v1.0.0-alpha.1 HEAD alpha.sh
start "$name"
released v0.3.0-alpha.7; commit a.rs
expect v0.3.0-alpha.8 HEAD alpha.sh

start "GitHub is down"
released v0.2.0-alpha.1; commit a.rs; touch "$STATE/down"
nothing "HTTP 502" alpha.sh
nothing "HTTP 502" promote.sh v0.2.0-alpha.1

start "the release workflow doesn't set the version yet"
echo "on: push" >.github/workflows/release.yml; commit a.rs
nothing "doesn't set the version" alpha.sh

# written <version>: its hand-written notes, on main.
written() { mkdir -p docs/releases; echo notes >"docs/releases/v$1.md"; commit docs/SPEC.md; }

start "an alpha becomes a beta, then betas count up until stable"
released v0.2.0-alpha.1; commit a.rs; released v0.2.0-alpha.2; written 0.2.0-beta.1
nothing "is not a published release" promote.sh v0.2.0-alpha.3
expect v0.2.0-beta.1 v0.2.0-alpha.2 promote.sh v0.2.0-alpha.2
echo v0.2.0-beta.1 >>"$STATE/published"
nothing "v0.2.0-alpha.1 doesn't have everything v0.2.0-beta.1 has" promote.sh v0.2.0-alpha.1
nothing "v0.2.0-alpha.2 is already v0.2.0-beta.1" promote.sh v0.2.0-alpha.2
commit b.rs; released v0.3.0-alpha.1
nothing "write docs/releases/v0.2.0-beta.2.md" promote.sh v0.3.0-alpha.1
written 0.2.0-beta.2
expect v0.2.0-beta.2 v0.3.0-alpha.1 promote.sh v0.3.0-alpha.1
echo v0.2.0-beta.2 >>"$STATE/published"
nothing "v0.2.0-beta.2 is newer than v0.2.0-beta.1" promote.sh v0.2.0-beta.1
nothing "write docs/releases/v0.2.0.md" promote.sh v0.2.0-beta.2
written 0.2.0
expect v0.2.0 v0.2.0-beta.2 promote.sh v0.2.0-beta.2
nothing "v0.2.0 is already out" promote.sh v0.2.0-beta.2
commit c.rs; released v0.3.0-alpha.2; written 0.3.0-beta.1
expect v0.3.0-beta.1 v0.3.0-alpha.2 promote.sh v0.3.0-alpha.2

start "only a tag is taken, never something for the shell"
for from in "" main v0.2.0 'v0.2.0-alpha.1; touch pwned' '$(touch pwned)' --help; do nothing "give the tag" promote.sh "$from"; done
[ ! -e pwned ] || bad "ran its argument"

# notes <tag> <text>
notes() { if [ "$(scripts/release/notes.sh "$1" 2>&1 | tee "$STATE/out")" = "$2" ]; then ok "$1"; else bad "$1"; fi; }
start "notes list what changed since the last release of the channel"
printf '%s\n' v0.1.1 v0.2.0-alpha.9 v0.2.0-alpha.10 v0.2.0-beta.1 v0.2.0-beta.2 v0.3.0-alpha.1 >"$STATE/published"
generated() { echo "generated -f tag_name=$1 -f previous_tag_name=$2 -q .body"; }
notes v0.3.0-alpha.2 "$(generated v0.3.0-alpha.2 v0.3.0-alpha.1)"
notes v0.3.0-alpha.1 "$(generated v0.3.0-alpha.1 v0.2.0-alpha.10)"
notes v0.2.0-beta.1 "written for v0.2.0-beta.1.md?ref=main

$(generated v0.2.0-beta.1 v0.1.1)"
notes v0.2.0 "written for v0.2.0.md?ref=main

$(generated v0.2.0 v0.1.1)"

start "set-version.sh sets every crate that takes the workspace version and keeps the lockfile in step"
rm -rf crates; mkdir -p crates/{a,b}/src; touch crates/{a,b}/src/lib.rs
printf '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n\n[workspace.package]\nversion = "0.2.0-alpha.1"\nedition = "2021"\n\n[workspace.metadata]\nversion = "7"\n' >Cargo.toml
printf '[package]\nname = "a"\nversion.workspace = true\n\n[dependencies]\nb = { path = "../b" }\n' >crates/a/Cargo.toml
printf '[package]\nname = "b"\nversion = "0.1.0"\n' >crates/b/Cargo.toml
cargo generate-lockfile -q --offline
versions() { cargo metadata --format-version 1 --no-deps --locked --offline | jq -r '[.packages[].version] | join(" ")'; }
if scripts/release/set-version.sh 0.3.0-beta.1 >"$STATE/out" 2>&1 && [ "$(versions)" = "0.3.0-beta.1 0.1.0" ] && grep -qx 'version = "7"' Cargo.toml
then ok 0.3.0-beta.1; else bad "versions are $(versions)"; fi
for version in "" 1.0 v0.3.0 '0.3.0"' 0.3.0-rc.1; do
  if scripts/release/set-version.sh "$version" >"$STATE/out" 2>&1; then bad "took '$version'"; else ok "refuses '$version'"; fi
done
exit $fail
