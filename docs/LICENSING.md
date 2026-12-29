# Licensing

rust-mail is AGPL-3.0-or-later. The owner keeps the right to sell commercial licences (dual licensing). That works only if we own, or may relicense, every line of code.

- **Dependencies** stay permissive: MIT, Apache-2.0, BSD, ISC, Zlib, Unicode, MPL-2.0, 0BSD, CC0 and others. The allow-list is in `deny.toml`.
- **A licence with no conditions beyond attribution** (public domain, 0BSD, Unlicense, WTFPL, CC0 and similar): add it to `deny.toml` in the same PR, scoped to the crate when only one crate needs it, with a one-line reason. Mention it in the PR body. Don't stop for it.
- **An "unmaintained" advisory on a transitive crate with no fix:** add an ignore entry with a reason. Don't stop for it.
- **Stop and report** for a dependency under a copyleft licence (GPL, AGPL, LGPL, EUPL, SSPL), a proprietary licence, or an unknown licence.
- **Copying code** from MIT or Apache projects (Overlook, Aviary, Spool, himalaya) is fine. Keep their licence header and credit them in `THIRD_PARTY_NOTICES.md`. Never copy from GPL, AGPL or LGPL projects such as meli.
- **Homebase Filesync is the one exception.** The owner, who holds the copyright to Homebase, gave Merle permission on 22 December 2026 to reuse the code of [Homebase Filesync](https://github.com/homebase-id/filesync) (#372). Credit it in each file and in `THIRD_PARTY_NOTICES.md`.
- **A patched copy of a dependency** goes in `third_party/` when a fix can't wait for a release: the crate as published in one commit, our change in the next, its licence file kept, and every changed file saying that it was changed. `third_party/README.md` lists the changes and how to upgrade; `[patch.crates-io]` in `Cargo.toml` puts the copy in place, and the gate fails when Cargo no longer uses it. Only for the licences we may copy from.
- Contributors sign the CLA (`CONTRIBUTING.md`).
