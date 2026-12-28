# #545

Done: all seven criteria of the issue (green in CI at a0af8d9b) and review finding 5 (filing signed in to a server
that sync left alone). main is merged in.

Next: read the CI run started for this commit; nothing else is open.

Note: the branch is checked out in an older worktree of the same run, which this attempt could not remove, so it
worked on a local branch under another name and pushed to this branch, its trail and CI by hand. ci-gate.sh was not
run: it would have pushed the local name as a second branch. Its fmt, main-sync, migrations, boundaries and contract
checks were run one by one and pass.
