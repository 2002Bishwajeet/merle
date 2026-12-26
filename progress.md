# #737

Done: the GPU context goes with the last window on Wayland and X11; the reopen check in scripts/ui-check.sh; README, notices, HARNESS.md. Checks round 1 fixed. CI passed on 390ee22b. Checks round 2: the numbers are now in the PR body; no code changed.

Merge round (8e44a102): main with #807 merged. `scripts/ui-check.sh` keeps main's `memory.sh` step, and `--reopen 10` runs before it, because `memory.sh` resets the fixture.

Next, when CI run 51917099582 is done:
1. In its ui job's log read "memory with the window closed: N MB PSS". Main without this change: 129 MB (run 51915911498), budget 138.
2. If N is lower, set `closed_budget` in `scripts/ui/memory.sh` to about N x 1.1, commit, and start CI again. Lower the other two budgets only if their readings dropped too.
3. Add that run's `--reopen 10` figures and N to the PR body's CI table, and drop "(current head)" from run 51914324609, which measured 390ee22b.

The PR body's section "Memory with the window closed" holds the numbers two acceptance criteria ask for. Whoever rewrites the body must keep it word for word; the copy is below.

## Memory with the window closed

Both sides were measured the same way: `merle --reopen <times>`, an optimised (`ui` profile) build, a 10,000-message demo mailbox, swap off for the process, on an AMD laptop GPU under Wayland (a virtual KWin). "Before" is the same code without the release call. Values are in MB (1000 kB), three interleaved runs each. "Private" is private clean plus private dirty.

| Window closed | PSS before | PSS after | Private before | Private after | Private dirty before | Private dirty after |
|---|---|---|---|---|---|---|
| first time | 39.6 / 43.0 / 48.6 | 28.4 / 33.9 / 39.4 | 28.7 / 29.4 / 30.5 | 22.0 / 23.4 / 24.3 | 23.6 / 24.0 / 24.8 | 18.7 / 18.7 / 19.6 |
| after 10 more openings | 48.9 / 42.2 / 53.9 | 28.1 / 36.5 / 30.7 | 40.5 / 38.5 / 42.6 | 25.3 / 26.7 / 27.4 | 36.4 / 35.8 / 38.4 | 23.5 / 23.3 / 25.1 |

A separate run of forty openings each:

| Window closed | PSS before | PSS after | Private before | Private after | Private dirty before | Private dirty after |
|---|---|---|---|---|---|---|
| first time | 45.6 | 37.7 | 30.2 | 24.7 | 24.5 | 19.8 |
| after 40 more openings | 51.7 | 33.0 | 45.2 | 28.5 | 40.3 | 25.3 |

- **Target of under 50 MB PSS:** met on the AMD GPU, 28 to 39 MB in every run. Not met with software rendering, see below.
- **Graphics memory at rest** (`drm-memory-*`): 29.0 MB of video memory and 10.4 MB of shared memory before. After, the process has no GPU connection and no Vulkan driver loaded.
- **Growth over ten openings on the GPU:** private memory rises 3 to 4 MB (before: 9 to 12 MB). Over forty openings it rises 3.8 MB, so it levels off. It is not zero.

### Ten openings on CI

The `ui` job runs `merle --reopen 10` on Ubuntu 24.04 with software rendering (lavapipe). No run without the release was made on CI, so these are "after" figures only. Values are in MB, for the first close, after 5 and after 10 more openings.

| CI run | PSS | Private | Private dirty | Swap | Slowest reopening |
|---|---|---|---|---|---|
| 51909361920 | 92.7 / 99.9 / 100.3 | 91.5 / 98.6 / 99.0 | 27.7 / 34.9 / 35.3 | 0 | 196 ms |
| 51911345297 | 92.2 / 98.1 / 100.5 | 91.1 / 96.8 / 99.2 | 27.6 / 33.3 / 35.7 | 0 | 201 ms |
| 51914324609 (current head) | 92.1 / 99.3 / 100.5 | 91.0 / 98.2 / 99.2 | 27.7 / 34.9 / 35.9 | 0 | 199 ms |

Private dirty memory grows by 7.6 to 8.2 MB over the ten openings: 5.7 to 7.2 MB in the first five and 0.4 to 2.4 MB in the last five. The check's 12 MB limit is on the last five.

PSS stays above 50 MB there because Ubuntu's lavapipe and LLVM stay loaded after the last Vulkan instance is gone. On the laptop with lavapipe (X11), PSS at the first close was 163 / 181 MB before and 119 / 124 MB after. Private dirty memory after ten more openings rose from 78.5 / 78.4 to 90.0 / 86.9 MB before, and from 31.8 / 33.8 to 42.2 / 46.8 MB after.

X11 was measured with software rendering only.

## More measurements (not all in the PR)

`merle --reopen <times>`, optimised (`ui` profile) driver build, 10,000-message demo mailbox, swap off for the process, AMD laptop GPU under a virtual KWin (Wayland). "Before" is the same code without the release call. In 1000 kB; three interleaved runs each.

| Window closed | PSS before | PSS after | Private before | Private after |
|---|---|---|---|---|
| first time | 39.6 / 43.0 / 48.6 | 28.4 / 33.9 / 39.4 | 28.7 / 29.4 / 30.5 | 22.0 / 23.4 / 24.3 |
| after 10 more openings | 48.9 / 42.2 / 53.9 | 28.1 / 36.5 / 30.7 | 40.5 / 38.5 / 42.6 | 25.3 / 26.7 / 27.4 |
| after 40 more (one run) | 51.7 | 33.0 | 45.2 | 28.5 |

GPU memory at rest (drm-memory-*): 29.0 MB video and 10.4 MB shared before; after, the process has no GPU connection and no Vulkan driver loaded.

Private memory still rises 3 to 4 MB over the first ten openings (before: 9 to 12), and 3.8 over forty, so it levels off.

Reopening, until the first frame was handed to the display, forty times on a quiet machine: 114-217 ms before, 125-216 ms after. With other builds running it went over 500 ms at times, before and after. Software rendering (lavapipe, Xvfb, as CI): first close PSS 163 / 181 before, 119 / 124 after; reopening mostly 240-350 ms.

X11 was measured with lavapipe only, Wayland with AMD (and NVIDIA in an earlier round, first close PSS 95 before, 33 after).

CI (Ubuntu 24.04, lavapipe, release build), run 51903715082: reopening 183-202 ms; closed PSS 92.5 MB first, 100.0 MB after ten more; private dirty 27.6 and 35.1 MB.

Ubuntu's lavapipe stays loaded after the device and instance are gone: its unique symbols make glibc pin it (LD_DEBUG: "marking libvulkan_lvp.so as NODELETE due to unique symbol"; a small C program that only makes and destroys an instance shows the same). LLVM stays too. In the same container Ubuntu's AMD driver does unload, LLVM doesn't. So the check now looks for the Vulkan loader (libvulkan.so), which goes with the last instance: false with the release, true without it.

Growth over the last five of ten openings, lavapipe on a busy laptop, nine runs, private dirty plus swap: -18 to +8.7 MB, no trend. Budget 12 MB.

## For the reviewer

- scripts/gate.sh: red/green's scope leaves out a third_party copy without a test target of ours. The copy's 42 published tests are new lines in the diff but pass on the base, which takes the crate from crates.io. The gate still runs them.
- Seen once in dozens of runs: a crash in SQLite while Merle quits (main in exit() while a worker closes the agent watcher's store). Not from this change; left alone.
