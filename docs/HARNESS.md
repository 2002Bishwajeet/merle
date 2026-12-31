# Checks, CI and unattended runs

## Checks

`scripts/gate.sh` is the definition of done. It runs:
- migrations (`scripts/harness/migrations.sh`), first because it is cheap: no two store migrations share a number, in the tree or with one `origin/main` added meanwhile. `ergane ci-gate` also runs it before pushing. `scripts/harness/migrations-test.sh` checks it against throwaway repos;
- the memory report (`scripts/rss-test.sh`): `scripts/rss.sh` against a made-up `/proc`;
- the affected crates (`scripts/affected-test.sh`): `scripts/affected.sh` against a throwaway workspace;
- patched copies (`scripts/harness/patches.sh`): Cargo uses every crate in `third_party/`, and no published version of one next to it, so an upgrade can't drop our fix. `scripts/harness/patches-test.sh` checks it against made-up lockfiles;
- `cargo fmt --check`;
- `cargo clippy --all-targets -- -D warnings`;
- `cargo nextest run`, with the tests of the patched copies when everything is checked. On CI it uses the `ci` profile (`.config/nextest.toml`), which ends a hung test and writes JUnit to `target/nextest/ci/junit.xml`;
- `cargo deny check`;
- the diff guard: no new `#[ignore]`, `todo!()`, `unimplemented!()`, `dbg!`, `allow(clippy::…)` or deleted tests, unless the PR says why. The escape hatch is `// guard: <reason>`.
- crate boundaries (`scripts/harness/boundaries.sh`): which workspace crates each crate may depend on, and that only `app` and `mail-render` use UI crates. A new edge needs a reason and an edit to its `ALLOWED` table;
- pinned actions (`scripts/harness/pinned-actions.sh`): every `uses:` in `.github/workflows` names a full 40-hex commit SHA (with `# vX.Y.Z`), local `./` actions excepted. Dependabot bumps the pins;
- main sync (Ergane's `main-sync.sh`): the branch merges cleanly into `origin/main`;
- red/green (in the diff guard, off `main`): every test function the branch adds or changes must fail on the base commit and pass on the branch. It builds only the crates in the gate's scope, on both commits;
- on `agent/*` branches, the diff guard also fails on edits to accepted decisions (`docs/adr/*`, `docs/SPEC.md`). They change in owner-approved docs PRs.

**Every repeated review finding becomes a check.** When the same kind of problem sends two fix rounds back, add a lint, test or gate script that catches it, with a message that says what to do instead. A rule in prose is the last resort, for judgement calls only. The run report counts fix rounds by cause to show where.

Tests named `perf_*` assert wall-clock budgets. The local gate skips them (a busy machine fails them with no regression); CI runs them.

It writes its result to `.harness/gate.json`.

- Agents run it on GitHub, not on the G14: `ergane ci-gate` runs `cargo fmt --all` and commits what it changes (so formatting never costs a fix round), pushes the branch, dispatches CI (gate + ui jobs, GUI tests included) and waits; exit 75 means still running, so run it again. Locally they only run the tests they are working on. A person can still run `scripts/harness/serial.sh scripts/gate.sh --changed`.
- `--changed` checks the crates `scripts/affected.sh` lists: the touched crates plus their dependents. A change under `scripts/fixture/` counts as one to the `fixture` crate. It checks everything when a workspace-wide file changes, and runs no clippy or tests for docs-only changes.
- Locally the gate skips the tests of the GUI crates (`app`, `mail-render`); clippy still checks them. Linking their debug test binaries swapped the 16 GB G14 until the OOM killer took the desktop session (2026-12-10). The PR's CI runs those tests, and the lander reports failures. Don't run `cargo test`/`nextest` on those crates by hand.
- CI (GitHub-hosted, `.github/workflows/ci.yml`) runs the same selection on PRs, plus the `ui` job when the app is affected. On `main` it runs everything.
- On a PR or a harness run, CI's `test` job also runs the branch's acceptance contract after the suite, as the check `verify`: `verify.sh` from the branch's trail ref, `refs/ergane/trail/<branch>`.
- Run heavy commands (cargo build, test, clippy) only through `scripts/harness/serial.sh <cmd>`. It's a machine-wide lock: the G14 has 16 GB, and parallel builds run out of memory. A second slot takes clippy and non-GUI test runs when 9 GB or more is free, so iterate with those (`cargo nextest run -p <crate> -E 'test(<name>)'`) and run the full gate once, at the end.

## Fuzzing

`scripts/fuzz.sh [seconds] [target…]` fuzzes the parsers that read what strangers wrote, 60 seconds each by default:
- `attachments`: a file through the readers agents are given attachments by: text, HTML, PDF, DOCX, ODT and images;
- `authorization`: what an agent's client and a browser hand the sign-in of `merle-server`: an authorization request with the client's document, a token request, and a passkey's answer;
- `calendar`: a calendar's text through the reading of its events and the expansion of its series;
- `imap`: a server's bytes through the IMAP session, with literals, IDLE updates and reads cut anywhere;
- `mime`: a raw message through `crates/mime`'s parser and decoders;
- `oauth`: the address pasted to end a sign-in on a server;
- `pgp`: a raw message through `crates/pgp`, as a protected message and as each form of key;
- `sanitize`: HTML through the sanitiser. Its output, parsed again, must hold no script, event handler or fetchable URL.

It starts from the fixture corpus, the MIME test corpus, the OpenPGP fixtures and `fuzz/seeds/`. A crash fails the run and leaves its input in `fuzz/artifacts/<target>/`; replay it with `cargo +nightly fuzz run <target> <file>`, fix it, and add the input to a regression test.

It needs nightly Rust and cargo-fuzz: `rustup toolchain install nightly --profile minimal` and `cargo install cargo-fuzz --locked`. `fuzz/` is outside the workspace, so the gate and `cargo deny` don't see it, and the pinned toolchain stays as it is. Locally, run it as `scripts/harness/serial.sh scripts/fuzz.sh`. No workflow runs it yet: to schedule it, add a job on a GitHub-hosted runner with the two installs and `scripts/fuzz.sh 600`, uploading `fuzz/artifacts` when it fails.

## UI verification

UI changes are verified headlessly:
- GPUI test contexts for interaction;
- the app's driver under `xvfb-run` for scripted flows that end in screenshots (`scripts/ui-check.sh`, `scripts/ui/*.txt`);
- `scripts/ui/memory.sh` for memory, CPU time and wake-ups at rest, which it reads with `scripts/rss.sh` (below);
- `merle --reopen <times>` (driver builds) for the real window closed and opened again that often: the time each took, what the list then showed, and the memory held with it closed.

On Linux, a Merle that closed to the tray tells the kernel it doesn't need the pages of its own program file (#739), and so does one whose window is open but has had no key, pointer or scroll for a minute while its mail is quiet, once per rest (#834). Its PSS then is lower by code that is read again from disk when used, and which the kernel would have taken back by itself when short of memory. Read private dirty memory (the "written" column of `scripts/rss.sh`) next to that number: the call doesn't touch it, so growth in the app's own memory can't hide behind the drop.

At the same two moments Merle also releases SQLite's page caches and what the allocator kept of freed memory. It also does so once a sync went quiet, and when the desktop portal on Linux warns of low memory, but neither of those gives program code back (#28). Unlike the kernel call, this release lowers private dirty memory, by what Merle had freed or can read from disk again; what it still uses stays in the number. So compare the "written" column of two builds only when both were read after the same kind of rest.

On every system, a window that was minimised for 10 seconds gives back its drawing buffers, the images on the GPU, the painted message and the list rows it read, as soon as no sync, send or import runs (#843). The first frame after it is back makes them again. No check in CI reads the memory of a minimised window: the numbers are in that PR.

### Memory

`scripts/ui-check.sh` ends with the memory of the real window. `scripts/ui/memory.sh` goes through a first launch, with bob's account and 10,000 messages from the fixture, and reads it four times. Each reading waits until the app has been idle for 10 seconds, prints PSS and private memory with a split of who holds them, and has a PSS budget of its own:

| Reading | What its budget is for |
|---|---|
| after a first sync | what the onboarding and the sync leave behind, and growth of the open window |
| the same process, its window closed to the tray | what has to go with the window |
| after a restart, with the same mail | what a start loads; a first sync is told against it |
| the same process, a minute later | what an open window nobody uses keeps |

The check also fails when the first sync leaves over 25 MB more private memory than a restart holds: the window shows the same mail, so that is memory the app didn't give back.

CI draws in software, so these budgets catch regressions and say nothing about what users see. The software renderer alone uses more heap than Merle does (the split shows both), and its code comes on top. The targets in `docs/SPEC.md` are for a computer with a GPU: there, run `scripts/rss.sh <pid> <budget-MB> <what>` on an installed Merle. A number to publish is taken as below.

CI holds Merle to those targets too: under 100 MB with the window open and at rest, and under 50 MB with it closed. `scripts/rss.sh spec` leaves out the software renderer's code and heap and adds the code of a real driver, as measured in `docs/BENCHMARKS.md`: 31 MB with the window open and 16 MB with it closed. The software renderer's drawing buffers stay in the sum, so with the window open it comes out higher than a computer with a GPU does.

Each budget is about 10% over what CI's build measured when it was set. That is the `ci` profile: release without link-time optimisation, whose build takes minutes longer and whose code is a few MB smaller. The budgets only go down, unless the PR gives a reason. A change that brings a reading down lowers its budget in the same PR.

Open every screenshot you produce. Blank, clipped or overlapping output is a failure.

#### A public number

`scripts/rss.sh --gpu <pid>` reads an installed Merle on a computer with a GPU. It prints the split above, the GPU memory, the graphics driver files, whether the software renderer is in use, and the CPU time and wake-ups of the following minute, as in "CPU at rest" below.

1. Install a release build.
2. Give it an account with 10,000 messages (the fixture's bob, after `scripts/fixture/seed.sh` and `scripts/fixture/fill.sh 10000`) and let the first sync end.
3. Restart Merle, then leave it for five minutes of rest, with nobody using it.
4. Run the script. Run it again from step 3 until there are five runs.
5. Give the median and the range of the five: PSS, private memory and GPU memory.

`scripts/bench/rss.sh` does steps 2 to 5 with a build of its own, and the same for Thunderbird: `docs/BENCHMARKS.md`.

On the G14, builds next to it push Merle into swap. Run it there in the build queue, on a build made before: `HEAVY_EXCLUSIVE=1 HEAVY_ALONE=1 HEAVY_TIMEOUT=2h MERLE=<path> scripts/harness/serial.sh scripts/bench/rss.sh`.

- Make that build with `HEAVY_EXCLUSIVE=1 CARGO_PROFILE_RELEASE_LTO=thin scripts/harness/serial.sh cargo build --release -p app --features driver --locked`. Without `HEAVY_EXCLUSIVE` the queue may cap it at 3 GB, which kills it.
- `HEAVY_ALONE` keeps nearly all free memory for the job, so another one starts next to it only when more memory comes free. Jobs that started earlier still run on, so the script can fail for swap all the same. Run it again then.
- Without `HEAVY_TIMEOUT` the queue stops a job after 45 minutes. Both clients take about an hour and a half, and the table comes only at the end. Merle alone (`scripts/bench/rss.sh merle`) takes about 35 minutes.
- Run it outside a harness lane: a lane stops every job after 45 minutes, whatever `HEAVY_TIMEOUT` says.

A run that warns about swap doesn't count, nor does one with the window open that says the software renderer is in use. With the window closed Merle may hold no GPU, and the line then says so.

AMD, Intel and NVIDIA graphics each get numbers of their own, as the driver alone makes a difference of more than 20 MB. GPU memory is what the driver reports in `/proc/<pid>/fdinfo`: Intel's drivers report only what is resident, and NVIDIA's own driver reports none. On a computer with two cards, the graphics driver files are those of the card the display draws on; another card's among them mean that Merle left the drivers to the Vulkan loader, which starts every one it finds. If it did so because the card's own driver failed, a Merle restarted with `RUST_LOG=info` writes the error to its log.

On a Mac with Apple silicon, `scripts/rss-mac.sh <pid>` reads the same kind of thing with tools that come with macOS and needs no administrator rights: the physical footprint (what Activity Monitor shows, graphics memory included) now and at its peak, the graphics memory (IOSurface, IOAccelerator) and malloc's heap in it, and over the following minute the CPU time and the idle wake-ups. It reads the process alone, not its children, and prints nothing about the computer but the chip and the macOS version. A footprint is not a PSS, so the two are never compared as if they were.

Before a number is public, each of these has to be measured. In the background means the window is closed.

| Computer | Window open | In the background | CPU at rest |
|---|---|---|---|
| Linux on AMD | not measured | not measured | not measured |
| Linux on Intel | not measured | not measured | not measured |
| Linux on NVIDIA | not measured | not measured | not measured |
| Linux without a GPU | not measured | not measured | not measured |
| macOS on Apple silicon | not measured | not measured | not measured |
| Windows | not measured | not measured | not measured |

### CPU at rest

`scripts/ui/memory.sh` also watches the app for 60 seconds twice, when all mail is synced and nothing is focused, with `scripts/rss.sh --idle`. That prints the CPU time used, the wake-ups a second in all and for each thread, and the bytes read and written outside sockets. A thread wakes once for each time it waited. After each reading a message arrives, and has to show within seconds: so the account was connected and in IDLE all along.

| Reading | Budget | Goal |
|---|---|---|
| the window closed to the tray | 0.0042% of one core, 0.6 wake-ups a second | under 0.1% of one core and under 2 wake-ups a second |
| the window open, after a restart | 0.2% of one core, 12 wake-ups a second | under 0.2% of one core |

The budgets with the window closed are what CI's build measured plus 20%, and change like the memory ones. The CPU one is the highest reading, 0.0035%, plus 20%: CI's runners read from 0.0024% up to it for the same 0.5 wake-ups a second. With the window open, the CPU budget is the spec's goal, as CI's runners differ too much for a closer one: they read from 0.14% to 0.37% for the same 63 wake-ups a second. Under X11, the published GPUI wakes the main thread at the display's refresh rate for as long as a window shows; our copy of `gpui-pre-linux` looks at a resting window 4 times a second (`third_party/README.md`), and the wake-up budget fails when that stops working.

On an installed Merle, `scripts/rss.sh --idle <pid>` prints the same without a budget, and `--gpu` ends with it.

## Landing

Agents never wait on CI. They open the PR and move on to the next issue. Ergane's lander, a systemd timer every 2 minutes:
- merges green harness PRs;
- updates branches that are behind main;
- labels red or conflicting PRs `ci-failed` and comments with the failing log, so the next wave sends a fix agent;
- labels a PR `blocked` after 2 fix rounds;
- stops merging while `main` is red.

`/ergane:implement --loop` waits on `ergane wait-prs` when only in-flight PRs are holding things up.

## Fix rounds

After checks and review, an agent fixes what failed, and the round repeats while each round leaves fewer open problems. There are at most 5 rounds. If two rounds pass with no progress, or the cap is hit, the issue gets `needs-fix` (not `blocked`), and the next wave gives a fresh agent the pushed branch to continue from the listed problems. After three needs-fix attempts the issue is `blocked` for the owner.

## Unattended runs

Nobody may be watching. `ergane clock` prints how much of the run is left, so size your work to fit it.

Don't stop for any of these reasons:
- to ask whether to continue;
- after the first passing test;
- to write hand-off notes;
- because the task is large.

Keep going until the acceptance criteria are met or a real STOP condition applies.

Real STOP conditions (stop and report, don't improvise):
- a licence `docs/LICENSING.md` says to stop on;
- an unfixed security advisory that our code actually reaches;
- a change that contradicts an ADR;
- needing credentials or a real mailbox;
- scope that turns into a separate feature;
- an environment problem you can't fix.

For environment problems, run `ergane report-problem "<what is wrong>"`.

The harness itself is the Ergane plugin (`/ergane:implement`, `/ergane:harness-status`, `ergane <helper>`), configured by `.harness/config.toml`. `ergane metrics` prints the last runs' rounds, stalls and idle lanes. Ergane is private, so none of its code is committed here (`ci.public = true`; `config.mjs check` fails if `.harness/bin/` holds files). Its CI helpers (`main-sync.sh`, `diff-guard.sh` with `red-green.mjs`) are fetched at run time: the gate job's "Ergane helpers" step shallow-clones the Ergane release pinned in `.claude/settings.json` into the runner's temp dir with the `ERGANE_DEPLOY_KEY` secret (a read-only deploy key on the Ergane repo) and passes the bin dir to `scripts/gate.sh` as `ERGANE_BIN`. The helpers are never uploaded. Because that job holds the key, it runs only GitHub-owned actions pinned by SHA and this repo's scripts, never a third-party action (#402): mold comes from apt, the cache from `actions/cache` (trimmed by `scripts/ci-cache-prune.sh`), and cargo-nextest and cargo-deny from `scripts/ci-tools.sh`, which downloads their release binaries and checks pinned SHA-256s. Bumping the pin's `ref` moves CI too. Without `ERGANE_BIN`, `gate.sh` runs them through the installed plugin (`~/.local/share/ergane/bin/ergane-run`, else `ergane` on PATH), and with neither, as on fork PRs (no secrets), it skips main sync and the diff guard and says so.

rust-mail keeps its own checks in `scripts/harness/`:
- `migrations.sh` (+ `migrations-test.sh`): migration numbers;
- `boundaries.sh`: crate edges;
- `pinned-actions.sh`: workflow actions pinned to commit SHAs;
- `serial.sh`: the machine-wide build lock (Ergane's `throttle.command`); called in a lane, it hands over to the lane's Ergane, which builds in the slot with the dependencies other lanes have compiled.
