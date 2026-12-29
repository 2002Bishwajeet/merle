# Running the Merle server

`merle-server` is Merle without a window, for a machine that is always on. It syncs your accounts, sends their mail and gives agents the access you allow.

Don't make it reachable from outside the machine until [#378](https://github.com/2002Bishwajeet/merle/issues/378) is closed. [SECURITY-SERVER.md](SECURITY-SERVER.md) says what the server, its unit and the gateway in front of it must do, and holds the penetration test to run before you switch over.

## Install

You need a machine with an x86_64 processor and a TPM2, running Ubuntu 24.04, Debian 13 or a later version of either. Without a TPM2, use Debian 13 or later with [a passphrase](#a-passphrase-instead-of-the-tpm), which Ubuntu 24.04 is too old for.

1. Download `merle-server_<version>_amd64.deb` and `SHA256SUMS` from [Releases](https://github.com/2002Bishwajeet/merle/releases), into the same directory. Check the package and install it:

   ```sh
   sha256sum --check --ignore-missing SHA256SUMS
   sudo apt install ./merle-server_<version>_amd64.deb
   ```

   This makes the system user `merle`. It starts nothing and opens no port. The package needs no display and no graphics libraries, and can be installed beside the app.

   If the newest release doesn't have the package, build it from source with [`scripts/release/package-server.sh`](RELEASING.md#the-server) and install that.

2. Make the [root key](#the-root-key), sealed to this machine. Do this only once: a new key doesn't open what the first one closed. As root:

   ```sh
   mkdir -p -m 700 /etc/credstore.encrypted
   head -c 32 /dev/urandom | systemd-creds encrypt --with-key=host+tpm2 --name=merle-root-key \
       - /etc/credstore.encrypted/merle-root-key
   ```

3. Add an account and start the server, now and whenever the machine starts. As root:

   ```sh
   merle-ctl account add you@example.org
   systemctl enable --now merle-server
   ```

   For Gmail and Outlook, see [below](#gmail-and-outlook). `merle-server --help` lists the other commands, and `journalctl -u merle-server` shows the log.

4. [Keep an export](#keep-an-export) of the root key.

To upgrade, install the newer package. A running server starts again with it, and asks for its passphrase if it has one. `apt remove merle-server` and `apt purge merle-server` both stop the server and keep the profile in `/var/lib/merle`, the root key and the user.

### From the archive

On another distribution with systemd 254 and glibc 2.39 or later, `merle-server_<version>_x86_64.tar.gz` has the same files at the same paths. As root:

```sh
tar -xzf merle-server_<version>_x86_64.tar.gz -C /
systemd-sysusers merle-server.conf
systemctl daemon-reload
```

Then go on with step 2.

## Gmail and Outlook

The server has no browser, so you sign in on another device, such as your phone. As root on the server:

```sh
merle-ctl account add --oauth you@gmail.com
```

- **Outlook and Microsoft 365** use a code. The command prints `device`, a page and a code. Open the page on any device, type the code and sign in. The command waits, and goes on by itself.
- **Gmail** uses a link, because Google's sign-in by code doesn't cover mail. The command prints `browser` and a link. Open it on any device and sign in. The browser then goes to an address that starts with `http://127.0.0.1:` and says it can't open the page. That is expected: copy the whole address and paste it at the prompt, which doesn't show it. Each link works for one paste. If that fails, run the command again.

The server opens no port for either. It signs in to the mail servers once to check, and keeps the refresh token as it keeps passwords, sealed under the root key.

An account whose sign-in has ended, because you revoked it, changed your password or it expired, shows as `needs-sign-in` in `merle-ctl account list`, and the server's log says so. Run the same command again. The account keeps its mail, and a running server goes on within seconds.

Both need a build that was given the client ids of [RELEASING.md](RELEASING.md#signing-in-to-google-and-microsoft).

## The root key

One root key opens everything the server keeps: the mail store and the passwords of your accounts ([ADR-0009](adr/0009-merle-server.md), section 2). By default it is in `/etc/credstore.encrypted/merle-root-key`, sealed to this machine: only its TPM2 and its installation of the operating system, together, can open that file. So the key is gone when either is gone.

**Make an export before any of them happens.** Afterwards it is too late: nothing on the disk opens the store.

| | What you lose | What brings it back |
|---|---|---|
| A cleared TPM (in the firmware settings, or by a firmware update that resets it) | The root key. The profile in `/var/lib/merle` is still there, but doesn't open | The export |
| A board swap, or a new processor when the TPM is part of it | The root key, as with a cleared TPM. The profile moves with the disk | The export |
| An OS reinstall | The root key, because the host key in `/var/lib/systemd` is half of what seals it, and `/etc/credstore.encrypted`. If the disk was wiped, the profile too | The export and a backup of the profile |

Without an export you start again with an empty profile. Mail that is still on your mail servers syncs again. What was only here is lost: drafts not yet saved to a server, POP3 mail its server has deleted, settings, the log of what agents did, and the saved passwords.

A backup of the profile is `mail.db`, `mail.keys` and, if there is one, `merle.conf`, copied together while the server is stopped. It holds only ciphertext, and only the root key it was made under opens it.

### Keep an export

As root:

```sh
merle-ctl key export > merle-root-key.txt
```

It asks for a passphrase twice. Six random words are a good one: whoever has the file can try passphrases for as long as they like. Keep the file away from the server, and the passphrase apart from the file. Neither is of use without the other.

### Restore it on new hardware

1. [Install](#install) the server, step 1 only, and put the backup of the profile in `/var/lib/merle`, owned by `merle`. Don't start the server yet.

   If its `merle.conf` says `unlock = device-unlock`, don't follow steps 2 to 4, and don't run the import as root: it would leave `mail.keys` owned by root, and the server couldn't read it. Follow steps 3 and 4 of [A passphrase instead of the TPM](#a-passphrase-instead-of-the-tpm), which import as `sudo -u merle`. That import prints no command. The export's passphrase unlocks the server from then on.
2. In bash, as root:

   ```sh
   merle-server key import merle-root-key.txt --profile /var/lib/merle
   ```

   It checks the passphrase, and that the export is of this profile. Then it prints the `systemd-creds` command that seals the root key to this machine's TPM2.
3. Run that command. It asks for the passphrase again. The key goes from Merle to `systemd-creds` through a pipe and is never on the disk. Merle writes it nowhere else.
4. Start the server.

### Replace it

Do this when someone may have got hold of the root key, or of an export and its passphrase. In bash, as root:

```sh
systemctl stop merle-server
merle-ctl key rotate
```

This changes nothing yet. It prints the command to run, which puts the store key, every saved password and every OpenPGP and S/MIME private key under a new root key and seals that one. Then start the server, and make a new export: the old one no longer opens this profile.

If it is cut short at any point, the credential in `/etc` still opens everything, and running the command again finishes it. The old root key stops working once the server has started with the new one. It still opens a backup made before, together with the export from then, so keep the two together or delete both.

Every token for an agent stops working with the old root key. Make new ones, as [MCP.md](MCP.md#on-a-server-over-http) says.

## Agents on this machine

Agents that run on the server reach their mail over HTTP, on this machine only. [MCP.md](MCP.md#on-a-server-over-http) says how to open the endpoint with `mcp-port` in `merle.conf`, and how to make, list and revoke tokens. Never let a gateway forward to its port.

## Agents elsewhere

Agents on your other devices, and remote connectors, come through a gateway with a certificate and sign in at Merle's own page. [MCP.md](MCP.md#from-elsewhere-through-a-gateway) says how to set `public-host`, `public-port` and `gateway` in `merle.conf`, add your passkey, and list and end what you gave each agent. The rule at the top of this page comes first: not before #378 is closed, and on your private network to begin with.

## Encrypted mail

Agents see a placeholder for mail that is encrypted with OpenPGP, until the server has your secret key and you turn on decryption for the account.

**Make a backup of the key first**, and keep it and its passphrase away from the server. Merle doesn't give a key back from the command line, and without the [root key](#the-root-key) the server's copy is lost. If the key is in GnuPG, this writes the backup, which is also the file to import:

```sh
gpg --armor --export-secret-keys you@example.org > key.asc
```

1. Import the key. As root on the server, in the directory with the file:

   ```sh
   { cat key.asc; systemd-ask-password "Passphrase of the key:"; } | merle-ctl pgp import -
   ```

   The `-` stands for standard input: `merle-ctl` runs as the user `merle`, who can't read your files. The passphrase is the line after the key, and a key without one needs only `cat key.asc`. You can also run `merle-ctl pgp import -` alone and paste the key, which it doesn't show. Merle keeps the key without its passphrase, sealed under the root key.

2. Delete `key.asc` from the server.

3. Let agents read the account, if they can't yet, and turn on its decryption. `merle-ctl account list` prints its id:

   ```sh
   merle-ctl agents show 1
   merle-ctl agents decrypt 1 on
   ```

   Agents that can read the account then also get the text and attachments of its encrypted mail, in the mailboxes they see. What they read goes to whoever runs their model. `merle-ctl agents decrypt 1 off` ends that, and so does closing the account to them.

A running server follows each of these on the next call. `merle-ctl agents show` prints the switch of each account, and `merle-ctl pgp list` prints each key's fingerprint, addresses, and when it was made and expires. `merle-ctl pgp remove <fingerprint>` asks, and then removes a key.

Only mail to a Curve25519, P-256, P-384 or P-521 key is decrypted for agents that come over HTTP, as [MCP.md](MCP.md#on-a-server-over-http) says.

On a server that [a passphrase unlocks](#a-passphrase-instead-of-the-tpm), import from a file that `merle` can read, so that both passphrases can be typed:

```sh
install -o merle -m 600 key.asc /run/merle-key.asc
sudo -u merle merle-server pgp import /run/merle-key.asc --profile /var/lib/merle
rm /run/merle-key.asc
```

## A passphrase instead of the TPM

By default, whoever takes the whole machine can start it and read the mail. The server can instead ask for a passphrase after each start, so that no key is on the disk. Nothing syncs until you type it. A cleared TPM and a board swap then lose nothing, and after an OS reinstall a backup of the profile and the passphrase are enough.

This needs systemd 257 or later, the first with which a user other than root can be asked for a password.

1. Make an export, as above. Its passphrase becomes the one that unlocks the server.
2. Put `unlock = device-unlock` in `/var/lib/merle/merle.conf`. The directory is there once the server has started; before that, the first line makes it. As root:

   ```sh
   install -d -o merle -g merle -m 700 /var/lib/merle
   echo "unlock = device-unlock" >> /var/lib/merle/merle.conf
   chown merle:merle /var/lib/merle/merle.conf
   ```

3. Have the profile take the passphrase, as the server's user, and give the unit its drop-in:

   ```sh
   systemctl stop merle-server
   install -o merle -m 600 merle-root-key.txt /run/merle-root-key.txt
   sudo -u merle merle-server key import /run/merle-root-key.txt --profile /var/lib/merle
   rm /run/merle-root-key.txt
   cp -r /usr/share/merle-server/merle-server.service.d /etc/systemd/system/
   systemctl daemon-reload
   systemctl start merle-server
   ```

4. Unlock it, now and after each start:

   ```sh
   sudo -u merle env XDG_RUNTIME_DIR=/run/merle systemd-tty-ask-password-agent --query
   ```

5. When it runs, delete `/etc/credstore.encrypted/merle-root-key`. As long as it is there, the TPM still opens the mail.

The other commands then need no credential from systemd, which `merle-ctl` would look for in vain. Run them as `sudo -u merle merle-server <command> --profile /var/lib/merle`, and each asks for the passphrase. `key rotate` keeps the passphrase and needs nothing sealed.

A new profile needs no export. With `merle.conf` in place, the first start asks for a new passphrase, twice.
