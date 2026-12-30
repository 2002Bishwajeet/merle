# Contributing

Start with [Build and run](README.md#build-and-run) in the README. Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report security issues [privately](SECURITY.md), not in public issues.

## The gate

A change is done when the gate passes:

```sh
scripts/gate.sh --changed
```

It checks formatting, Clippy, tests, `cargo deny` and the repository's own rules, limiting Clippy and tests to the crates your change affects. [docs/HARNESS.md](docs/HARNESS.md#checks) lists every check. Outside CI it skips the tests of the GUI crates (`app`, `mail-render`) and the timing tests named `perf_*`; CI runs both on your pull request.

## The mail fixture

End-to-end tests run against a local [Stalwart](https://stalw.art) server in rootless podman, never a real mailbox. Install `podman` and `curl` (podman is not in the package list CI installs), then:

```sh
scripts/fixture/up.sh     # start
scripts/fixture/seed.sh   # reset the accounts and load the test mail
scripts/fixture/down.sh   # stop and delete
```

Without podman the fixture tests print `SKIP` and pass, so check for that before relying on them. [scripts/fixture/README.md](scripts/fixture/README.md) has the accounts, ports and how to write such a test.

## Pull requests from forks

GitHub gives fork pull requests no secrets and a read-only token, so CI skips:

- main sync and the diff guard, which come from the maintainer's private automation. You don't need it: `gate.sh` says when it skips them.
- the comment that shows the UI screenshots. The UI checks still run when your change touches the UI, and upload the screenshots as the `evidence` artifact.

## Code and commits

- Write tests first for logic. A bug fix comes with the test that would have caught it.
- Use [Conventional commits](https://www.conventionalcommits.org) that reference the issue: `feat(engine): … (#12)`.
- State your assumptions in the pull request, as the template asks.
- Never commit credentials or real mail.
- Dependencies must be permissively licensed (see [docs/LICENSING.md](docs/LICENSING.md) and `deny.toml`), and no code may be copied from GPL/AGPL/LGPL projects.

## Contributor License Agreement

Merle is AGPL-3.0-or-later and is also offered under commercial licences. To keep that possible, every contribution needs the author's right to relicense it.

Before your first pull request can be merged, sign the [Contributor License Agreement](CLA.md). The CLA bot comments on your pull request with the exact sentence to post:

> I have read the CLA Document and I hereby sign the CLA

Comment `recheck` to run the check again. Signing once covers all your future contributions. In short, you confirm you wrote the contribution, and you license it to the project owner (GitHub: 2002Bishwajeet) so it can be distributed under AGPL-3.0-or-later and under commercial licences. You keep your copyright.
