# 827, attempt 2
Done: both needs-fix items, checked again on 44408c71. A message offers installed dictionaries only; `merle --check-spelling` passes on macOS and Windows in CI.
Open: the ui job of CI run 52507786934 (attempt 2). Attempt 1 failed only in apt, on a slow mirror; no code changed since.
- Green: open the PR, with `## Assumptions` and the memory with compose closed, before and after.
- Red in apt again: re-run the job. Red in a flow: read its log and the evidence artifact.
