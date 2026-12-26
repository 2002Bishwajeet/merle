# #737

Done: the GPU context goes with the last window on Wayland and X11; the reopen check in scripts/ui-check.sh; README, notices, HARNESS.md. Next: CI's result, above all the ui job's 500 ms and growth budgets, which have only run on a laptop.

## Numbers for the PR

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

## For the reviewer

- scripts/gate.sh: red/green's scope leaves out a third_party copy without a test target of ours. The copy's 42 published tests are new lines in the diff but pass on the base, which takes the crate from crates.io. The gate still runs them.
- Seen once in dozens of runs: a crash in SQLite while Merle quits (main in exit() while a worker closes the agent watcher's store). Not from this change; left alone.
