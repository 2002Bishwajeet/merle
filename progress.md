# Progress on #28

All units are done: benches, memory release points, scripts/bench/rss.sh, docs/BENCHMARKS.md with Merle's row.
Thunderbird's row in the docs stays empty on purpose (decisions.tsv, plan).

Next: read the result of the gate's CI run. The clippy run after merging origin/main passed.

Fix stage: scripts/bench/rss.sh now fails when a reading was swapped out (new `scripts/rss.sh row`, tested by rss-test.sh).
To run it on this laptop, give it a prebuilt driver build: MERLE=<path>. Its own release build doesn't fit the build slot's 3 GB;
CI built and ran it as written (run 52436238579). An exit 1 with "swapped out in part" is the new check, when memory is short.

Second fix stage: no code change. scripts/bench/rss.sh can't pass here while other lanes build (they page the idle app out, and the
guard fails the run). It runs in full on CI instead: Actions run 52475754449, at 3ac6a136, whose workflow change is already reverted.
Green: the script exits 0 with the row step; compare its row with the one in docs/BENCHMARKS.md (130 MB PSS). Nothing else is left.

Third fix stage: no code change. Run 52475754449 was the one-off benchmark run, not a gate run: its workflow had only the ui job, so
no contract. Its result: 130 MB PSS, the same as docs/BENCHMARKS.md. The gate's run for HEAD is 52475984119. Don't push another
one-off workflow run for this issue: nothing is left to measure.

Second attempt: scripts/bench/rss.sh starts from any directory now, with a test (`scripts/rss-test.sh bench`). Nothing else is open;
only the CI result of the gate is left to read.

Third attempt, fix stage: the docs name the memory the benchmark build needs and the thin-LTO way, which was built here (exit 0). Only the checker's CI gate is left.

Fourth attempt, fix stage: origin/main merged (print dialog, #877), both sides kept. Only the CI gate on the merged head is left.

Fifth fix stage: docs only, the queue command in docs/HARNESS.md. origin/main now conflicts in crates/app/src/desktop/linux.rs (quiet hours, #879); not merged here.

Sixth fix stage: origin/main merged (quiet hours, #879), clippy passes. The driver build with thin LTO passes here with HEAVY_EXCLUSIVE=1. The throttle refuses scripts/bench/rss.sh in this lane for the rest of the wave (one cap kill), so it has no reading on the merged head. Only the CI gate is left.

Seventh fix stage: no code change. CI is green on 62f4e6a (run 52552187965) and origin/main merges cleanly. The throttle still refuses scripts/bench/rss.sh for this wave, so that head has no reading. Harness stop: the command needs a wave with a higher cap, or a person running it outside a lane (docs/HARNESS.md).

Next attempt: origin/main merged; the open docs finding is fixed in docs/HARNESS.md (docs only). scripts/bench/rss.sh was not run here, so no head after 3ac6a136 has a full default reading. Only the CI gate is left.

Eighth fix stage: no code change. The CI gate passes on ea5b88da. scripts/bench/rss.sh has no reading on it: not allowed in a lane, and .github/workflows is protected, so no more one-off CI runs. A person has to run it outside a lane, or the check has to be waived.
