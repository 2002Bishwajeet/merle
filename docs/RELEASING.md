# Releasing

A release is a `v*` tag, which names its version. The release workflow (`.github/workflows/release.yml`) builds the installers on Linux, macOS and Windows with `scripts/release/package.sh`, then signs and publishes them on GitHub. The channels workflow (`.github/workflows/channels.yml`) makes the tags and starts the release workflow on them. The owner maintains both.

## Channels and versions

Merle follows semver and has three channels:

| Channel | Tag | When | On GitHub |
|---|---|---|---|
| Alpha | `vX.Y.Z-alpha.N` | by itself, when `main` has something new and is green | a pre-release |
| Beta | `vX.Y.Z-beta.N` | when a person promotes an alpha, for a small group of testers | a pre-release |
| Stable | `vX.Y.Z` | when a person promotes the newest beta, once the milestone for X.Y is done: no open `must` issues in it, and the beta used daily for at least 3 days with no new data-loss or security bug | the latest release |

Every channel ships the same installers, built, signed and notarised the same way: the macOS `.dmg`, the Linux AppImage and `.deb`, and the Windows setup.

### Alpha

Every 30 minutes, `scripts/release/alpha.sh` looks for the newest commit on `main` whose CI passed and releases it, skipping the commits before it. It starts nothing when:
- a release is still running;
- the last alpha started less than 3 hours ago;
- nothing that changed since the last published alpha is in the installed app: docs, tests, CI and scripts don't count.

The notes are the PRs merged since the last alpha, grouped by label (`.github/release.yml`).

To release one now, run `gh workflow run channels.yml`. It skips the 3 hours and releases a docs-only change too, but still waits for a running release and for green CI.

### Beta

1. On `main`, write `docs/releases/<tag>.md` for the beta: what changed for someone using Merle, in a few bullets, and the known gaps. If you don't know which tag comes next, step 2 names it.
2. Promote a published alpha:

   ```sh
   gh workflow run channels.yml -f promote=v0.2.0-alpha.7
   ```

`scripts/release/promote.sh` tags the alpha's commit and builds it again as the beta. The notes are the written file, then the PRs merged since the last beta or stable release. It refuses an alpha that lacks something the last beta or stable release has.

### Stable

The same, with the newest beta and `docs/releases/v0.2.0.md`:

```sh
gh workflow run channels.yml -f promote=v0.2.0-beta.2
```

### How versions are chosen

The scripts take the next number from the tags, and never use a tag again.
- Alphas count up within a version. Semver puts every alpha of a version below its betas, so once 0.2.0-beta.1 exists, the next alpha is 0.3.0-alpha.1.
- Betas count up until their version is stable. With 0.2.0-beta.1 out, promoting 0.3.0-alpha.4 makes 0.2.0-beta.2, which has everything that alpha has.
- After a stable release, the next alpha to be promoted starts the betas of its own version.
- To go to another version than the next minor one, set a later one in `[workspace.package]` in `Cargo.toml`, and run `cargo update --workspace --offline`. The next alpha takes it. Otherwise that version is only what local builds call themselves: the release workflow sets the tag's version in its checkout with `scripts/release/set-version.sh`.

### When a release fails

If one build fails, nothing is published. Its tag stays, without a release, and its number isn't used again.
- **Alpha:** the next one starts by itself, from the newest green commit, 3 hours after the failed one started. A person can start it sooner.
- **Beta and stable:** choose **Re-run failed jobs** on the workflow run. The full release is published once every build has succeeded. If the release workflow never started, start it on the tag: `gh workflow run release.yml --ref v0.2.0-beta.1`.

### Permissions

The channels workflow has no access to the signing secrets. It has the job's own `GITHUB_TOKEN`, with `contents: write` to make the tag and `actions: write` to start the release workflow. A tag made with that token starts no workflow, but a `workflow_dispatch` does. The release workflow then runs on the tag, and only `v*` tags can use the `release` environment, which holds the secrets. The channels workflow runs on a schedule or when someone with write access starts it, never for a pull request or a fork.

## Build the installers

`scripts/release/package.sh [out-dir]` builds `merle` and `merle-mcp` in release and packages them for the host OS into `out-dir` (default `dist/`):

| OS | Formats | Files |
|---|---|---|
| Linux | AppImage, .deb | `merle_<version>_x86_64.AppImage`, `merle_<version>_amd64.deb` |
| Linux, the [server](#the-server) | .deb, archive | `merle-server_<version>_amd64.deb`, `merle-server_<version>_x86_64.tar.gz` |
| macOS | .app, .dmg | `Merle.app`, `Merle_<version>_aarch64.dmg` |
| Windows | NSIS installer | `merle_<version>_x64-setup.exe` |

It needs:
- [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) (MIT or Apache-2.0, a build tool, not a dependency): `cargo install cargo-packager --locked --version 0.11.8`;
- `jq`;
- on Linux, `dpkg-deb` (in Debian's and Ubuntu's own `dpkg`) and `readelf` (binutils);
- on macOS, Python 3.11 or later and the Xcode command line tools. The script installs [dmgbuild](https://github.com/dmgbuild/dmgbuild) (MIT, a build tool), pinned by hash in `scripts/release/dmg-requirements.txt`, into a temporary environment;
- on Linux, GPUI's system libraries (the list in "What the release workflow runs", below).

The packaging config is `[package.metadata.packager]` in `crates/app/Cargo.toml`:
- product name `Merle`;
- bundle id `io.github.2002bishwajeet.merle`;
- binaries `merle` (the main one) and `merle-mcp`, so agents find the MCP server wherever Merle is installed: `/usr/bin/merle-mcp` from the .deb, `Merle.app/Contents/MacOS/merle-mcp` on macOS, and beside `merle.exe` on Windows;
- the Linux desktop entry `packaging/linux/merle.desktop`;
- the icons in `packaging/icons/`.

On Linux, `merle` and `merle-mcp` are linked with packed relative relocations (`-z pack-relative-relocs`, DT_RELR, read by glibc 2.36 and later), and the script stops when they aren't.

`scripts/release/package-app-test.sh <dir>` starts the app from the .deb and the AppImage in a clean Ubuntu 24.04 container (it needs podman). The release workflow runs it on the Linux installers.

On first use, cargo-packager downloads the tools it packages with into the user's cache directory: linuxdeploy and AppRun for the AppImage, and NSIS on Windows. The AppImage builds without FUSE.

### The server

`scripts/release/package-server.sh [out-dir]` builds `merle-server` and packages it. `package.sh` runs it on Linux. It also runs on its own, without cargo-packager and GPUI's system libraries, and needs only `dpkg-deb` and `jq`. The .deb and the archive have the same files, from `packaging/linux/`, at the paths the unit names. The drop-in for a passphrase is in `/usr/share/merle-server`, because beside the unit it would be in force.

- `scripts/release/check-server.sh` stops the packaging when the binary was built with the `testing` feature, or links more than glibc and libgcc.
- `packaging/linux/deb/` has the package's own scripts: they make the `merle` user, start a running server again after an upgrade, and stop it before a removal.
- `scripts/release/package-server-test.sh <dir>` tests the result with podman, in a clean Ubuntu 24.04 container: it installs, runs and removes the package, and installs it beside the app's. `package.sh` runs it on CI, so a release whose server doesn't install isn't published.

The server has no updater, so its files have no `.sig`. `release.yml` names them twice: `dist/merle-server_*` in the paths it uploads, and `merle-server_*` in the publish step's `files`, which go into the release and its `SHA256SUMS`.

### The macOS disk image

`packaging/macos/dmg.py` lays out the window the `.dmg` opens: its size, and Merle and Applications side by side. dmgbuild writes that layout into the image itself, since cargo-packager's way scripts Finder, which it skips on CI. `scripts/release/dmg-background.py` draws the picture behind the icons from those positions, at 1x and 2x: the bridge of the welcome etching, and an arrow from Merle to Applications. It needs `python3` with Pillow. When the layout changes, run it again and commit the output.

### Icons

`scripts/release/icons.sh` generates `packaging/icons/` from the brand marks: PNGs from 16 to 512 px for Linux, `merle.icns` for macOS (on Apple's icon grid) and `merle.ico` for Windows. Following `docs/brand/BRAND.md`, the 16 and 32 px sizes use `mark-small.svg` and every larger size uses `merle-mark.svg`. It needs `rsvg-convert` (librsvg) and `python3` with Pillow. When a mark changes, run it again and commit the output. Never edit the icons by hand.

## What the release workflow runs

Every OS runs the same steps:
1. Check out the tag.
2. Install the pinned toolchain (`rustup show active-toolchain || rustup toolchain install`).
3. Set the tag's version with `scripts/release/set-version.sh`, which changes `Cargo.toml` and `Cargo.lock` in the checkout only.
4. Install cargo-packager (`cargo install cargo-packager --locked --version 0.11.8`).
5. Run `scripts/release/package.sh dist` in `bash`.
6. Upload the installers below as the job's artifact.

The publish job then downloads every artifact, writes `SHA256SUMS` (over the installers, the server's files, `Merle.app.tar.gz` and the `.sig` files), takes the notes from `scripts/release/notes.sh <tag>` and runs `gh release create`. The installers are named `merle_*` and `Merle_*`, and the server's files `merle-server_*`, so the upload and publish globs change with them.

Every OS's Package step also gets the two update-signing secrets as environment variables, and the jobs upload the signed update packages beside the installers (see "Signing updates"):

```yaml
env:
  CARGO_PACKAGER_SIGN_PRIVATE_KEY: ${{ secrets.CARGO_PACKAGER_SIGN_PRIVATE_KEY }}
  CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD: ${{ secrets.CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD }}
```

The publish job installs cargo-packager, runs `scripts/release/manifest.sh <artifact-dir> <tag>` with the same two secrets before `gh release create`, and attaches the manifest it writes for the tag's channel (`latest-alpha.json`, `latest-beta.json` or `latest.json`) and its `.sig`. It runs in the `release` environment, which holds the secrets.

### Linux

On `ubuntu-24.04`, install the system libraries first:

```sh
scripts/ci-apt.sh libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libfreetype-dev libxcb1-dev libx11-xcb-dev libasound2-dev libssl-dev pkg-config
scripts/release/package.sh dist
```

Upload `dist/merle_*.AppImage`, `dist/merle_*.deb` and `dist/merle-server_*`.

### macOS

On `macos-15`, pass the six signing secrets as environment variables (see "Signing and notarising on macOS"). The API key's `.p8` file is written to the runner's temp directory first, because `APPLE_API_KEY_PATH` is a path:

```yaml
- name: Package
  shell: bash
  env:
    APPLE_CERTIFICATE: ${{ secrets.APPLE_CERTIFICATE }}
    APPLE_CERTIFICATE_PASSWORD: ${{ secrets.APPLE_CERTIFICATE_PASSWORD }}
    APPLE_SIGNING_IDENTITY: ${{ secrets.APPLE_SIGNING_IDENTITY }}
    APPLE_API_KEY: ${{ secrets.APPLE_API_KEY }}
    APPLE_API_ISSUER: ${{ secrets.APPLE_API_ISSUER }}
    APPLE_API_KEY_P8: ${{ secrets.APPLE_API_KEY_P8 }}
  run: |
    export APPLE_API_KEY_PATH="$RUNNER_TEMP/AuthKey_$APPLE_API_KEY.p8"
    printf '%s\n' "$APPLE_API_KEY_P8" > "$APPLE_API_KEY_PATH"
    scripts/release/package.sh dist
    rm -f "$APPLE_API_KEY_PATH"
```

Upload `dist/Merle_*.dmg`.

### Windows

On `windows-2025`, run `scripts/release/package.sh dist` with `shell: bash` (Git Bash). The script builds OpenSSL with Strawberry Perl from `C:\Strawberry`, since Git Bash's own perl lacks modules it needs; set `OPENSSL_SRC_PERL` when yours is elsewhere. cargo-packager fetches NSIS itself. Upload `dist/merle_*-setup.exe`.

## Signing and notarising on macOS

`package.sh` signs and notarises when these variables are set, and builds unsigned when they are not. PRs and local runs have none, so they build unsigned.

| Variable | What it holds |
|---|---|
| `APPLE_CERTIFICATE` | The Developer ID Application certificate and its private key, exported from Keychain Access as a `.p12` and base64-encoded (`base64 -i certificate.p12`). |
| `APPLE_CERTIFICATE_PASSWORD` | The password set when exporting the `.p12`. |
| `APPLE_SIGNING_IDENTITY` | The certificate's name, `Developer ID Application: <name> (<team id>)`, as `security find-identity -v -p codesigning` prints it. |
| `APPLE_API_KEY` | The key ID of an App Store Connect API key, for notarisation. |
| `APPLE_API_ISSUER` | That key's issuer ID (App Store Connect, Users and Access, Integrations). |
| `APPLE_API_KEY_PATH` | The path to that key's `AuthKey_<key id>.p8` file. In the workflow, the file comes from a secret (`APPLE_API_KEY_P8` above). |

`APPLE_SIGNING_IDENTITY` turns signing on: `package.sh` passes it to cargo-packager as `macos.signingIdentity`, because cargo-packager reads no environment variable for it. cargo-packager reads the other five itself:
- It imports the certificate into a temporary keychain.
- It signs `Merle.app` with the hardened runtime, then notarises it with `notarytool` and staples the ticket.

`package.sh` then signs the `.dmg` with the same identity, which has to be in a keychain `codesign` searches; the release workflow sets one up.

With the identity set and no API key variables, the app is signed but not notarised, and cargo-packager logs a warning.

The secrets live only in the repository's Actions secrets. They never go in the repo, a log or a test fixture. `package.sh` never prints them, and GitHub masks them in workflow logs.

## Signing in to Google and Microsoft

The app signs in to Gmail and Outlook with OAuth clients registered by the owner, compiled in at build time from three secrets of the `release` environment. A build without them, such as a PR's, offers app passwords only.

| Secret | Where it comes from |
|---|---|
| `MERLE_GOOGLE_CLIENT_ID`, `MERLE_GOOGLE_CLIENT_SECRET` | Google Cloud, Google Auth Platform, Clients: a "Desktop app" client. Google says an installed app can't keep this secret confidential; PKCE protects the sign-in. |
| `MERLE_MICROSOFT_CLIENT_ID` | Microsoft Entra, App registrations: the Application (client) ID of an app for any tenant plus personal accounts, with the "Mobile and desktop applications" redirect `http://localhost`. It has no secret. "Allow public client flows" (Authentication, Advanced settings) has to be on for the sign-in by code on a server. |

A server signs in on another device ([SERVER.md](SERVER.md#gmail-and-outlook)): by code with Microsoft, and with a pasted address with Google, whose [device flow](https://developers.google.com/identity/protocols/oauth2/limited-input-device#allowedscopes) takes no mail scope.

Google's scopes are `https://mail.google.com/` and `https://www.googleapis.com/auth/userinfo.profile` (the account's name and photo): list both on the Google app's Data Access page. Microsoft's are `IMAP.AccessAsUser.All`, `SMTP.Send` and `offline_access` (`crates/engine/src/oauth.rs`). While the Google app's publishing status is Testing, sign-ins expire after 7 days. In production without Google's verification it shows a warning and takes 100 new users in all.

## Signing updates

Merle keeps itself up to date from GitHub Releases (`crates/app/src/update.rs`). At start and once a day, unless Settings → About turns it off, it reads its channel's manifest, downloads the package for how it was installed in the background, and installs it when the user chooses **Restart to update**. Nothing restarts without the user.

Every update package is signed with one minisign key, and so is the manifest that names them. The app checks the manifest's signature with the public key compiled into it before it reads the version, and offers only a release whose signed version is newer than the running one, so a changed manifest can't pair a higher version with an older package. It checks the package's signature once when the package downloads and again just before installing it, and installs nothing that fails. A tampered package or manifest, or one signed with another key, is rejected.

### Make the key

Once, on the owner's machine:

```sh
cargo packager signer generate --path ~/merle-signing/updater.key
```

It asks for a password and writes two files: `updater.key`, the private key encrypted with that password, and `updater.key.pub`, the public key.

- **The public half** goes in `packaging/updater.pub`, as the one line `updater.key.pub` holds. Land it through a PR. The app compiles it in, so every build from then on checks against it. While the file is empty, Merle never checks for updates.
- **The private half** is a repository secret, never in the repo, a log or a test fixture. Add two Actions secrets: `CARGO_PACKAGER_SIGN_PRIVATE_KEY`, the contents of `updater.key`, and `CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD`, its password. The release workflow passes them to `scripts/release/package.sh`, and cargo-packager reads them itself. Until they are added, the workflow publishes the installers without a manifest, so no copy is offered an update. Keep an offline backup of the key and its password: without them, installed copies can't be updated until their users reinstall.

The tests sign with a key pair they make in memory and never write down, served from a local HTTP server.

### What the release publishes

With the key set, cargo-packager writes a `<package>.sig` beside every package it builds and, on macOS, packs `Merle.app` as `Merle.app.tar.gz`, the package the updater installs there. Upload these with the installers:

| OS | Update package | Signature |
|---|---|---|
| Linux | `merle_<version>_x86_64.AppImage` | `merle_<version>_x86_64.AppImage.sig` |
| macOS | `Merle.app.tar.gz` | `Merle.app.tar.gz.sig` |
| Windows | `merle_<version>_x64-setup.exe` | `merle_<version>_x64-setup.exe.sig` |

`scripts/release/manifest.sh <dir> <tag>` writes the channel's manifest from them, `latest-alpha.json` for an alpha, `latest-beta.json` for a beta and `latest.json` for a stable release: the version, and for each platform the package's URL on the release, its signature and its format. It fails on a package without a signature. It then signs the manifest with the same key (`cargo packager signer sign`, which reads the two secrets), writing `<manifest>.sig`; attach both to the release.

The app reads the manifest of its channel, and the `.sig` beside it. A build follows the channel it was released on, unless the user chose another in Settings → About:

| Channel | Reads |
|---|---|
| Stable | `releases/latest/download/latest.json`. GitHub's `latest` is the newest release that isn't a pre-release. |
| Beta | `releases/download/beta/latest-beta.json` and the stable manifest. It offers the newer of the two. |
| Alpha | `releases/download/alpha/latest-alpha.json`, the beta manifest and the stable one. It offers the newest of the three. |

GitHub has no such link to the newest pre-release, so the workflow keeps one per channel: its `alpha-channel` job copies the newest alpha's manifest to a pre-release tagged `alpha`, and the newest beta's to one tagged `beta`, creating them when missing. Installed copies read these addresses, so neither they nor the manifest's format can change. Keep immutable releases off for the repository, as these files are replaced. If alpha or beta builds say "Couldn't check for updates", re-run that job, or run `scripts/release/alpha-channel.sh` with `gh` signed in. Until the first beta is out, Beta says that too, as Stable does until the first stable release.

A channel refuses a version of a less stable one, even one signed by the key: Stable takes only stable versions, and Beta takes no alphas. No channel offers a version older than the running one, so an alpha switched to Beta or Stable waits for a newer release there. 0.2.0-alpha.3 knows only Alpha and Stable, and keeps updating from the alpha manifest. `0.2.0-alpha.2` and earlier know nothing of channels: 0.2.0-alpha.2 reads only the stable manifest, and the earlier builds never check.

### What updates itself

- **AppImage:** the new AppImage replaces the old file, and Merle starts again from it.
- **macOS `.app`:** the new bundle replaces `Merle.app`. macOS asks for an administrator's password when the user can't write to its folder.
- **Windows:** the new NSIS installer runs with a progress bar and starts Merle again.
- **.deb:** the package manager owns these files, so About and a toast say **Update with your package manager** when a newer release is out, and Merle downloads nothing.

The check is a plain GET of the manifest and of its signature, with no version, platform or other identifier in them; when a newer release is out, the updater reads the manifest once more and refuses it unless it is the release that was signed. The download is a plain GET of the package, kept in the user's cache directory (`~/.cache/merle/updates` on Linux) rather than the system's temporary directory, which can be in memory, and removed when it installs.

## Opening an unsigned build

Builds from PRs and local runs are unsigned, and so are the Windows installers: the update signature above is Merle's own check, not Authenticode, so SmartScreen still warns.

- **macOS.** Gatekeeper refuses to open an unsigned app with a double-click. Open the `.dmg` and drag Merle to Applications. Then, in Applications, right-click (or Control-click) Merle, choose **Open**, and choose **Open** again in the dialog. macOS remembers the choice. On macOS 15 and later, that dialog has no **Open** button. Instead, try to open Merle once, then go to System Settings → Privacy & Security and choose **Open Anyway** next to the message about Merle.
- **Windows.** SmartScreen shows "Windows protected your PC" for an unsigned installer. Choose **More info**, then **Run anyway**.
- **Linux.** Nothing is signed. Make the AppImage executable (`chmod +x merle_*.AppImage`) and run it, or install the package with `sudo apt install ./merle_<version>_amd64.deb`.
