# Mail fixture

A local [Stalwart](https://stalw.art) server (IMAP with IDLE, CONDSTORE and QRESYNC; POP3; SMTP) in rootless podman, so e2e tests never touch a real mailbox (ADR-0007).

Needs `podman` and `curl`, and `openssl` for `fill.sh`. `python3` is only needed to regenerate the corpus.

```sh
scripts/fixture/up.sh     # start (pulls the image the first time; ~40 s cold, instant when running)
scripts/fixture/seed.sh   # reset accounts and load the corpus (~1 s)
scripts/fixture/account.sh carol <password>   # add an account until the next reset
scripts/fixture/fill.sh 10000   # append that many generated messages to bob's Inbox until the next reset (~10 s)
scripts/fixture/stop.sh   # stop but keep the data, as an outage would (up.sh resumes, ~2 s)
scripts/fixture/down.sh   # stop and delete all data
```

`up.sh` is idempotent; it recreates a container made before the POP3 ports were published. `seed.sh` deletes every account and starts over, so run it whenever you want the known state back.

| What | Value |
|---|---|
| IMAP, implicit TLS | `127.0.0.1:31993` |
| SMTP submission, implicit TLS | `127.0.0.1:31465` |
| POP3, implicit TLS | `127.0.0.1:31995` |
| POP3, STLS | `127.0.0.1:31110` |
| Management API (JMAP) | `http://127.0.0.1:31080`, `admin` / `fixture-admin` |
| Accounts | `alice@rust-mail.test` / `alice-fixture-pw`, `bob@rust-mail.test` / `bob-fixture-pw` |

The TLS certificate is self-signed (`CN=rcgen self signed cert`, SAN `localhost`): accept it in tests only, e.g. `curl --insecure` or `fixture::tls_config()`.

## Corpus

`seed.sh` appends `corpus/<mailbox>/*.eml` to alice's mailboxes: 39 in `INBOX`, 12 in `Archive` (special-use `\Archive`), 8 in `Sent` (Stalwart's `Sent Items`). Bob starts empty. The corpus has plain text, HTML (with and without a text alternative), multipart with PDF/PNG/CSV attachments, a five-message thread across INBOX and Sent, a three-message thread whose replies quote the message before (the last in HTML with a Gmail quote), a newsletter with a remote image and one-click List-Unsubscribe, non-ASCII subjects (including Arabic, Hebrew and Devanagari), a PGP/MIME encrypted message (RFC 3156 structure; the ciphertext is filler, not decryptable), a PGP/MIME signed message from Carol whose Autocrypt header offers the key it verifies with, and an S/MIME signed message from Dave whose certificate a test authority issued.

The `.eml` files are generated; edit `gen-corpus.py` and rerun it, don't edit them by hand:

```sh
python3 scripts/fixture/gen-corpus.py
```

## Tests

Use the `fixture` crate (`crates/fixture`): `fixture::start()` runs `up.sh` and returns `false` with a `SKIP` message when podman isn't installed (on CI, where `CI` is set, it panics unless `FIXTURE_OPTIONAL=1`); `fixture::reset()` runs `seed.sh`; `fixture::add_account` runs `account.sh`; `fixture::stop()` runs `stop.sh`; `fixture::seeded("INBOX")` is the expected count; `HOST`, `IMAPS_PORT`, `SMTPS_PORT`, `POP3S_PORT`, `POP3_PORT`, `ALICE` and `BOB` are the connection settings; `fixture::Imap` is a blocking IMAP client for checking what a mailbox holds; `fixture::multiappend` fills an INBOX in a single MULTIAPPEND.

```rust
#[test]
fn fixture_example() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    // connect to fixture::HOST:fixture::IMAPS_PORT as fixture::ALICE
}
```

Put such tests in an integration test file named `fixture_*.rs`. nextest runs those binaries in the `fixture` test group, one test at a time, because `reset()` wipes the server for everyone (`.config/nextest.toml`). Use `cargo nextest run`, not `cargo test`, which would run them in parallel.
