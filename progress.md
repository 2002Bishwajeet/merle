# 952: state

No code change yet. The flake is not reproduced or explained; do not treat a green run as a fix.

## Waiting on
CI run 52949485090 (f30a76e2): verify.sh there runs the test 400 times, 8 at once, with RUST_BACKTRACE=0.
The verify log (between contract-log-begin and contract-log-end) then holds the failing flow line and its error.

## Next
- Red: read the `panicked at` message, fix what it names, add the test that catches it.
- Green: 400 passes under load. Decide whether to release from quarantine with that evidence
  (there is no code to merge) or to stop with "not reproduced".
- Either way, put verify.sh back to the contract: replace the diagnostic block with
  `for run in $(seq 20); do cargo nextest run -p app --lib -E 'test(=driver::tests::no_screen_shows_english_in_the_test_language)'; done`

## Already ruled out
- 45 runs of the flow through the driver binary pass (3 side by side, load about 17).
- Delays of 15 ms to 30 s in the Homebase, key lookup and autoconfig threads: all pass.
- 12 local times of day on 30 and 31 Dec (TZ): all pass.
- GPUI animations run on the executor's virtual clock, not real time.
- Only one flaky failure found in recent CI (run 52801079489 attempt 1, 7.9 s, message cut off).
  Runs 52800672489 and 52813531392 failed this test too, but from real bugs on their branches.
