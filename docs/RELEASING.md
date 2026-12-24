# Releasing

A release is a `v*` tag. The release workflow (`.github/workflows/release.yml`, which the owner maintains) builds the installers on Linux, macOS and Windows with `scripts/release/package.sh` and publishes them as a GitHub pre-release.

## Cut a release

1. Set the new version in `[workspace.package]` in `Cargo.toml`. Every crate takes it (`version.workspace = true`), and the installers are named after it. Run `cargo update --workspace --offline` so `Cargo.lock` follows.
   In the same PR, write `docs/releases/v<version>.md`: what changed for someone using Merle, in a few bullets, and the known gaps. The release notes are that file followed by the list of merged PRs, and the workflow fails without it. Land the PR.
2. Tag the merged commit on `main` with the same version, and push the tag:

   ```sh
   git switch main && git pull
   git tag -a v0.2.0 -m "Merle 0.2.0"
   git push origin v0.2.0
   ```

3. The tag starts the release workflow. To rebuild an existing tag, run it on the tag: `gh workflow run release.yml --ref v0.2.0`.

## Channels and versions

Merle follows semver and has two channels:

| Channel | Tag | When | On GitHub |
|---|---|---|---|
| Alpha | `vX.Y.Z-alpha.N` | after each harness run that merged something, when `main` is green | a pre-release |
| Stable | `vX.Y.Z` | when the milestone for X.Y is done: no open `must` issues in it, `main` green, and the last alpha used daily for at least 3 days with no new data-loss or security bug | the latest release |

- Alphas count up within a version: `0.2.0-alpha.1`, `0.2.0-alpha.2`, and so on. Each one gets its own `docs/releases/<tag>.md`.
- The stable release of that version is the plain `0.2.0`. After it, the next alpha is `0.3.0-alpha.1`, or `0.2.1-alpha.1` for a fix-only release.
- The workflow decides the channel from the tag: a tag with a `-` part is published as a pre-release, a plain tag as the latest release. The updater follows the same split (see "What the release publishes"). Both are built, signed and notarised the same way.
- Every release ships the macOS `.dmg`, the Linux AppImage and `.deb`, and the Windows setup. If one build fails, nothing is published: choose **Re-run failed jobs** on the workflow run, and the full release is published once every build has succeeded.

The tag must match the workspace version. The installers are named from the version and the release from the tag, so a mismatch publishes `merle_0.1.0_amd64.deb` under "Merle 0.2.0".

## Build the installers

`scripts/release/package.sh [out-dir]` builds `merle` and `merle-mcp` in release and packages them for the host OS into `out-dir` (default `dist/`):

| OS | Formats | Files |
|---|---|---|
| Linux | AppImage, .deb | `merle_<version>_x86_64.AppImage`, `merle_<version>_amd64.deb` |
| macOS | .app, .dmg | `Merle.app`, `Merle_<version>_aarch64.dmg` |
| Windows | NSIS installer | `merle_<version>_x64-setup.exe` |

It needs:
- [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) (MIT or Apache-2.0, a build tool, not a dependency): `cargo install cargo-packager --locked --version 0.11.8`;
- `jq`;
- on macOS, Python 3.11 or later and the Xcode command line tools. The script installs [dmgbuild](https://github.com/dmgbuild/dmgbuild) (MIT, a build tool), pinned by hash in `scripts/release/dmg-requirements.txt`, into a temporary environment;
- on Linux, GPUI's system libraries (the list in "What the release workflow runs", below).

The packaging config is `[package.metadata.packager]` in `crates/app/Cargo.toml`:
- product name `Merle`;
- bundle id `io.github.2002bishwajeet.merle`;
- binaries `merle` (the main one) and `merle-mcp`, so agents find the MCP server wherever Merle is installed: `/usr/bin/merle-mcp` from the .deb, `Merle.app/Contents/MacOS/merle-mcp` on macOS, and beside `merle.exe` on Windows;
- the Linux desktop entry `packaging/linux/merle.desktop`;
- the icons in `packaging/icons/`.

On first use, cargo-packager downloads the tools it packages with into the user's cache directory: linuxdeploy and AppRun for the AppImage, and NSIS on Windows. The AppImage builds without FUSE.

### The macOS disk image

`packaging/macos/dmg.py` lays out the window the `.dmg` opens: its size, and Merle and Applications side by side. dmgbuild writes that layout into the image itself, since cargo-packager's way scripts Finder, which it skips on CI. `scripts/release/dmg-background.py` draws the picture behind the icons from those positions, at 1x and 2x: the bridge of the welcome etching, and an arrow from Merle to Applications. It needs `python3` with Pillow. When the layout changes, run it again and commit the output.

### Icons

`scripts/release/icons.sh` generates `packaging/icons/` from the brand marks: PNGs from 16 to 512 px for Linux, `merle.icns` for macOS (on Apple's icon grid) and `merle.ico` for Windows. Following `docs/brand/BRAND.md`, the 16 and 32 px sizes use `mark-small.svg` and every larger size uses `merle-mark.svg`. It needs `rsvg-convert` (librsvg) and `python3` with Pillow. When a mark changes, run it again and commit the output. Never edit the icons by hand.

## What the release workflow runs

Every OS runs the same steps:
1. Check out the tag.
2. Install the pinned toolchain (`rustup show active-toolchain || rustup toolchain install`).
3. Install cargo-packager (`cargo install cargo-packager --locked --version 0.11.8`).
4. Run `scripts/release/package.sh dist` in `bash`.
5. Upload the installers below as the job's artifact.

The publish job then downloads every artifact, writes `SHA256SUMS` (over the installers, `Merle.app.tar.gz` and the `.sig` files) and runs `gh release create` as it does today. The installers are named `merle_*` and `Merle_*`, not `merle-*`, so the upload and publish globs change with them.

Every OS's Package step also gets the two update-signing secrets as environment variables, and the jobs upload the signed update packages beside the installers (see "Signing updates"):

```yaml
env:
  CARGO_PACKAGER_SIGN_PRIVATE_KEY: ${{ secrets.CARGO_PACKAGER_SIGN_PRIVATE_KEY }}
  CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD: ${{ secrets.CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD }}
```

The publish job installs cargo-packager, runs `scripts/release/manifest.sh <artifact-dir> <tag>` with the same two secrets before `gh release create`, and attaches the manifest it writes for the tag's channel (`latest-alpha.json` or `latest.json`) and its `.sig`. It runs in the `release` environment, which holds the secrets.

### Linux

On `ubuntu-24.04`, install the system libraries first:

```sh
scripts/ci-apt.sh libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libfontconfig-dev libfreetype-dev libxcb1-dev libx11-xcb-dev libasound2-dev libssl-dev pkg-config
scripts/release/package.sh dist
```

Upload `dist/merle_*.AppImage` and `dist/merle_*.deb`.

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
| `MERLE_MICROSOFT_CLIENT_ID` | Microsoft Entra, App registrations: the Application (client) ID of an app for any tenant plus personal accounts, with the "Mobile and desktop applications" redirect `http://localhost`. It has no secret. |

Google's scope is `https://mail.google.com/`; Microsoft's are `IMAP.AccessAsUser.All`, `SMTP.Send` and `offline_access` (`crates/engine/src/oauth.rs`). While the Google app's publishing status is Testing, sign-ins expire after 7 days. In production without Google's verification it shows a warning and takes 100 new users in all.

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

`scripts/release/manifest.sh <dir> <tag>` writes the channel's manifest from them, `latest-alpha.json` for a tag with a `-` part and `latest.json` for a plain one: the version, and for each platform the package's URL on the release, its signature and its format. It fails on a package without a signature. It then signs the manifest with the same key (`cargo packager signer sign`, which reads the two secrets), writing `<manifest>.sig`; attach both to the release.

The app reads the manifest of its channel, and the `.sig` beside it. A build with a pre-release version follows Alpha and a plain one Stable, unless the user chose the channel in Settings → About:

| Channel | Reads |
|---|---|
| Stable | `releases/latest/download/latest.json`. GitHub's `latest` is the newest release that isn't a pre-release. |
| Alpha | `releases/download/alpha/latest-alpha.json`, and the stable manifest too. It offers the newer of the two. |

GitHub has no such link to the newest pre-release, so the workflow keeps one: its `alpha-channel` job copies the newest alpha's manifest to a pre-release tagged `alpha`, which it creates when missing. Keep immutable releases off for the repository, as these files are replaced. If alpha builds say "Couldn't check for updates", re-run that job, or run `scripts/release/alpha-channel.sh` with `gh` signed in. Both work whether or not the `alpha` release exists.

Stable also refuses a pre-release version, even one signed by the key. Neither channel offers a version older than the running one, so an alpha switched to Stable waits for a newer stable release. `0.2.0-alpha.2` and earlier know nothing of channels: 0.2.0-alpha.2 reads only the stable manifest, and the earlier builds never check.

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
