use std::time::{Duration, SystemTime, UNIX_EPOCH};

use engine::{
    Accent, Acceptance, AccountAccess, AccountId, AgentAccess, AgentTool, Agents, Appearance, Categories,
    ComposeCorner, ComposePlace, Density, IconNumber, Junk, KeyOrigin, MAX_LIST_WIDTH, MIN_LIST_WIDTH,
    MailboxAccess, NotifyAccounts, NotifyMail, NotifyShows, NotifySound, ReplyPlace, SenderPhotos, Settings,
    SpellCheck, TextSize, ToolAccess, UpdateChannel,
};
use rusqlite::{Connection, OptionalExtension as _, params};
use zeroize::Zeroizing;

use crate::address_book::end_sync_of_removed;
use crate::messages::unix_seconds;
use crate::sealed::{SECRET_KEYS, SMIME_KEYS};
use crate::{Result, Store, sender_photos, tabs};

const APPEARANCE: &str = "appearance";
const DENSITY: &str = "density";
const ACCENT: &str = "accent";
const AUTO_ENCRYPT: &str = "auto_encrypt";
const FIND_KEYS: &str = "find_keys";
/// An address's key is looked up online at most this often, in seconds.
const LOOKUP_EVERY: u64 = 24 * 60 * 60;
const COMPOSE_PLAIN: &str = "compose_plain";
const SPELL_CHECK: &str = "spell_check";
/// The words the user added to the dictionary, one a line. Kept apart from `Settings`: only a message
/// being written needs them.
const OWN_WORDS: &str = "own_words";
const RECENT_SEARCHES: &str = "recent_searches";
/// How many of them are kept.
const RECENT_SEARCHES_KEPT: usize = 5;
const MAX_BODY: &str = "max_body";
const CHECK_UPDATES: &str = "check_updates";
const UPDATE_CHANNEL: &str = "update_channel";
const LANGUAGE: &str = "language";
const LIST_WIDTH: &str = "list_width";
const SHOW_KEYS: &str = "show_keys";
const TEXT_SIZE: &str = "text_size";
const COMPOSE_PLACE: &str = "compose_place";
const COMPOSE_CORNER: &str = "compose_corner";
const REPLY_PLACE: &str = "reply_place";
const NOTIFY_SHOWS: &str = "notify_shows";
const NOTIFY_MAIL: &str = "notify_mail:";
const NOTIFY_SOUND: &str = "notify_sound";
const ICON_NUMBER: &str = "icon_number";
const QUIET_HOURS: &str = "quiet_hours";
const QUIET_FROM: &str = "quiet_from";
const QUIET_TO: &str = "quiet_to";
const QUIET_WEEKENDS: &str = "quiet_weekends";
const LOAD_PICTURES: &str = "load_pictures";
const SENDER_PHOTOS: &str = "sender_photos";
const SENDER_PHOTOS_ASKED: &str = "sender_photos_asked";
const COMPANY_LOGOS: &str = "company_logos";
pub(crate) const CATEGORIES_ON_SERVER: &str = "categories_on_server";
/// Not "agents", which a build from before the levels per account reads as every account open.
const AGENTS: &str = "agents_enabled";
const AGENTS_EXECUTABLES: &str = "agents_executables";

/// A contact's OpenPGP public key as the store keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptKey {
    pub key: Vec<u8>,
    pub origin: KeyOrigin,
    pub acceptance: Acceptance,
    /// When the user marked `key` verified; `None` when they didn't, imported it so, or did it
    /// before Merle kept the date.
    pub checked_at: Option<SystemTime>,
    /// A different key Autocrypt offered after the user decided on `key`, until they review it.
    pub pending: Option<Vec<u8>>,
}

/// The last backup of a secret key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyBackup {
    /// When its file was written.
    pub at: SystemTime,
    /// The public key as the file held it: extending the key since changes the one kept, not this.
    pub held: Vec<u8>,
}

const KEPT_KEY: &str = "SELECT address, key, origin, acceptance, pending_key, checked_at FROM public_keys";

fn kept_key(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, KeptKey)> {
    let (origin, acceptance): (String, String) = (row.get(2)?, row.get(3)?);
    Ok((
        row.get(0)?,
        KeptKey {
            key: row.get(1)?,
            origin: KeyOrigin::from_key(&origin).unwrap_or(KeyOrigin::Imported),
            acceptance: Acceptance::from_key(&acceptance).unwrap_or_default(),
            pending: row.get(4)?,
            checked_at: row
                .get::<_, Option<u64>>(5)?
                .map(|secs| UNIX_EPOCH + Duration::from_secs(secs)),
        },
    ))
}

/// Whose photos are shown, by the saved settings.
pub(crate) fn sender_photos_on(conn: &Connection) -> Result<SenderPhotos> {
    let saved: Option<String> = conn
        .prepare_cached("SELECT value FROM settings WHERE name = ?1")?
        .query_row([SENDER_PHOTOS], |row| row.get(0))
        .optional()?;
    Ok(saved
        .as_deref()
        .and_then(SenderPhotos::from_key)
        .unwrap_or_default())
}

fn notify_mail_setting(account: AccountId) -> String {
    format!("{NOTIFY_MAIL}{}", account.0)
}

impl Store {
    /// The saved settings; the default for any never saved, or saved by a newer version.
    pub fn settings(&self) -> Result<Settings> {
        Self::settings_on(&self.conn)
    }

    fn settings_on(conn: &Connection) -> Result<Settings> {
        let mut values = conn.prepare("SELECT name, value FROM settings")?;
        let values: Vec<(String, String)> = values
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let value = |name: &str| {
            values
                .iter()
                .find(|(saved, _)| saved == name)
                .map(|(_, value)| value.as_str())
        };
        let flag = |name: &str, default: bool| value(name).map_or(default, |value| value == "1");
        let defaults = Settings::default();
        let minutes = |name: &str, default: u16| {
            value(name)
                .and_then(|value| value.parse().ok())
                .filter(|&minutes: &u16| minutes < 24 * 60)
                .unwrap_or(default)
        };
        let mut notify_accounts = NotifyAccounts::default();
        for (name, mail) in &values {
            let account = name.strip_prefix(NOTIFY_MAIL).and_then(|id| id.parse().ok());
            if let (Some(account), Some(mail)) = (account, NotifyMail::from_key(mail)) {
                notify_accounts.set(AccountId(account), mail);
            }
        }
        let mut agents = Agents {
            enabled: flag(AGENTS, defaults.agents.enabled),
            executable_attachments: flag(AGENTS_EXECUTABLES, defaults.agents.executable_attachments),
            ..Agents::default()
        };
        let mut accounts = conn
            .prepare("SELECT account_id, access, decrypt, agreed FROM agent_accounts ORDER BY account_id")?;
        for row in accounts.query_map([], |row| {
            Ok((AccountId(row.get(0)?), row.get(1)?, row.get(2)?, row.get(3)?))
        })? {
            let (account, access, decrypt, agreed): (AccountId, String, bool, bool) = row?;
            if agreed {
                agents.agreed_accounts.push(account);
            }
            let access = AgentAccess::from_key(&access).unwrap_or_default();
            if access > AgentAccess::Nothing {
                agents.accounts.push(AccountAccess { account, access });
            }
            if decrypt {
                agents.decrypt_accounts.push(account);
            }
        }
        let mut junk = Junk::default();
        let mut accounts =
            conn.prepare("SELECT account_id, filter, trust_server FROM junk_accounts ORDER BY account_id")?;
        for row in accounts.query_map([], |row| Ok((AccountId(row.get(0)?), row.get(1)?, row.get(2)?)))? {
            let (account, filter, trusted) = row?;
            junk.set_filter(account, filter);
            junk.trust_server(account, trusted);
        }
        let categories = Categories {
            tabs: tabs::kept(conn)?,
            on_server: flag(CATEGORIES_ON_SERVER, defaults.categories.on_server),
        };
        let mut mailboxes = conn.prepare(
            "SELECT account_id, mailbox, visible FROM agent_mailboxes ORDER BY account_id, mailbox",
        )?;
        agents.mailboxes = mailboxes
            .query_map([], |row| {
                Ok(MailboxAccess {
                    account: AccountId(row.get(0)?),
                    mailbox: row.get(1)?,
                    visible: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut recipients = conn.prepare("SELECT address FROM agent_recipients ORDER BY address")?;
        agents.recipients = recipients
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut tools = conn.prepare("SELECT account_id, tool FROM agent_tools ORDER BY account_id, tool")?;
        for row in tools.query_map([], |row| Ok((AccountId(row.get(0)?), row.get::<_, String>(1)?)))? {
            let (account, tool) = row?;
            agents
                .tools
                .extend(AgentTool::from_key(&tool).map(|tool| ToolAccess { account, tool }));
        }
        Ok(Settings {
            appearance: value(APPEARANCE)
                .and_then(Appearance::from_key)
                .unwrap_or(defaults.appearance),
            density: value(DENSITY)
                .and_then(Density::from_key)
                .unwrap_or(defaults.density),
            accent: value(ACCENT)
                .and_then(Accent::from_key)
                .unwrap_or(defaults.accent),
            auto_encrypt: flag(AUTO_ENCRYPT, defaults.auto_encrypt),
            find_keys: flag(FIND_KEYS, defaults.find_keys),
            compose_plain: flag(COMPOSE_PLAIN, defaults.compose_plain),
            spell_check: value(SPELL_CHECK).map_or(defaults.spell_check, SpellCheck::from_key),
            max_body: value(MAX_BODY)
                .and_then(|value| value.parse().ok())
                .unwrap_or(defaults.max_body),
            check_updates: flag(CHECK_UPDATES, defaults.check_updates),
            language: value(LANGUAGE).filter(|tag| !tag.is_empty()).map(str::to_owned),
            update_channel: value(UPDATE_CHANNEL).and_then(UpdateChannel::from_key),
            list_width: value(LIST_WIDTH)
                .and_then(|value| value.parse().ok())
                .map_or(defaults.list_width, |width: u32| {
                    width.clamp(MIN_LIST_WIDTH, MAX_LIST_WIDTH)
                }),
            show_keys: flag(SHOW_KEYS, defaults.show_keys),
            text_size: value(TEXT_SIZE)
                .and_then(TextSize::from_key)
                .unwrap_or(defaults.text_size),
            compose_place: value(COMPOSE_PLACE)
                .and_then(ComposePlace::from_key)
                .unwrap_or(defaults.compose_place),
            compose_corner: value(COMPOSE_CORNER)
                .and_then(ComposeCorner::from_key)
                .unwrap_or(defaults.compose_corner),
            reply_place: value(REPLY_PLACE)
                .and_then(ReplyPlace::from_key)
                .unwrap_or(defaults.reply_place),
            notify_shows: value(NOTIFY_SHOWS)
                .and_then(NotifyShows::from_key)
                .unwrap_or(defaults.notify_shows),
            notify_accounts,
            notify_sound: value(NOTIFY_SOUND)
                .and_then(NotifySound::from_key)
                .unwrap_or(defaults.notify_sound),
            icon_number: value(ICON_NUMBER)
                .and_then(IconNumber::from_key)
                .unwrap_or(defaults.icon_number),
            quiet_hours: flag(QUIET_HOURS, defaults.quiet_hours),
            quiet_from: minutes(QUIET_FROM, defaults.quiet_from),
            quiet_to: minutes(QUIET_TO, defaults.quiet_to),
            quiet_weekends: flag(QUIET_WEEKENDS, defaults.quiet_weekends),
            load_pictures: flag(LOAD_PICTURES, defaults.load_pictures),
            sender_photos: value(SENDER_PHOTOS)
                .and_then(SenderPhotos::from_key)
                .unwrap_or(defaults.sender_photos),
            company_logos: flag(COMPANY_LOGOS, defaults.company_logos),
            junk,
            categories,
            agents,
        })
    }

    /// Replaces the saved settings with `settings`. To change the saved ones, use
    /// [`change_settings`](Self::change_settings): a copy read earlier would undo what another
    /// process changed since, such as a level the user lowered.
    pub fn save_settings(&mut self, settings: &Settings) -> Result<()> {
        let tx = self.write()?;
        Self::save_settings_on(&tx, settings)?;
        tx.commit()?;
        Ok(())
    }

    /// True once per profile, over restarts too: whoever gets it asks whose photos show.
    pub fn take_sender_photos_question(&mut self) -> Result<bool> {
        let taken = self.conn.execute(
            "INSERT INTO settings (name, value) VALUES (?1, '1') ON CONFLICT (name) DO NOTHING",
            [SENDER_PHOTOS_ASKED],
        )?;
        Ok(taken == 1)
    }

    /// The words the user added to the dictionary.
    pub fn own_words(&self) -> Result<Vec<String>> {
        let words: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE name = ?1", [OWN_WORDS], |row| {
                row.get(0)
            })
            .optional()?;
        Ok(words.unwrap_or_default().lines().map(str::to_owned).collect())
    }

    /// Adds `word` to them, once.
    pub fn add_own_word(&mut self, word: &str) -> Result<()> {
        if !self.own_words()?.iter().any(|own| own == word) {
            self.conn.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = value || char(10) || excluded.value",
                [OWN_WORDS, word],
            )?;
        }
        Ok(())
    }

    /// The last searches a phone app was asked to remember, the latest first.
    pub fn recent_searches(&self) -> Result<Vec<String>> {
        let searches: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE name = ?1",
                [RECENT_SEARCHES],
                |row| row.get(0),
            )
            .optional()?;
        Ok(searches.unwrap_or_default().lines().map(str::to_owned).collect())
    }

    /// Puts `text` first among them, on one line, and forgets those past the fifth.
    pub fn remember_search(&mut self, text: &str) -> Result<()> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut searches = self.recent_searches()?;
        searches.retain(|search| *search != text);
        searches.insert(0, text);
        searches.truncate(RECENT_SEARCHES_KEPT);
        self.save_recent_searches(&searches)
    }

    pub fn forget_search(&mut self, text: &str) -> Result<()> {
        let mut searches = self.recent_searches()?;
        searches.retain(|search| search != text);
        self.save_recent_searches(&searches)
    }

    pub fn forget_searches(&mut self) -> Result<()> {
        self.save_recent_searches(&[])
    }

    fn save_recent_searches(&mut self, searches: &[String]) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (name, value) VALUES (?1, ?2)
             ON CONFLICT (name) DO UPDATE SET value = excluded.value",
            [RECENT_SEARCHES, &searches.join("\n")],
        )?;
        Ok(())
    }

    /// Changes the saved settings and returns them, with no other connection writing in between.
    pub fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let tx = self.write()?;
        let mut settings = Self::settings_on(&tx)?;
        change(&mut settings);
        Self::save_settings_on(&tx, &settings)?;
        tx.commit()?;
        Ok(settings)
    }

    fn save_settings_on(tx: &Connection, settings: &Settings) -> Result<()> {
        let flag = |on: bool| if on { "1" } else { "0" };
        let agents = &settings.agents;
        let max_body = settings.max_body.to_string();
        let list_width = settings
            .list_width
            .clamp(MIN_LIST_WIDTH, MAX_LIST_WIDTH)
            .to_string();
        let quiet_from = settings.quiet_from.to_string();
        let quiet_to = settings.quiet_to.to_string();
        let values = [
            (APPEARANCE, settings.appearance.key()),
            (DENSITY, settings.density.key()),
            (ACCENT, settings.accent.key()),
            (AUTO_ENCRYPT, flag(settings.auto_encrypt)),
            (FIND_KEYS, flag(settings.find_keys)),
            (COMPOSE_PLAIN, flag(settings.compose_plain)),
            (SPELL_CHECK, settings.spell_check.key()),
            (MAX_BODY, max_body.as_str()),
            (CHECK_UPDATES, flag(settings.check_updates)),
            (
                UPDATE_CHANNEL,
                settings.update_channel.map_or("", UpdateChannel::key),
            ),
            (LANGUAGE, settings.language.as_deref().unwrap_or_default()),
            (LIST_WIDTH, list_width.as_str()),
            (SHOW_KEYS, flag(settings.show_keys)),
            (TEXT_SIZE, settings.text_size.key()),
            (COMPOSE_PLACE, settings.compose_place.key()),
            (COMPOSE_CORNER, settings.compose_corner.key()),
            (REPLY_PLACE, settings.reply_place.key()),
            (NOTIFY_SHOWS, settings.notify_shows.key()),
            (NOTIFY_SOUND, settings.notify_sound.key()),
            (ICON_NUMBER, settings.icon_number.key()),
            (QUIET_HOURS, flag(settings.quiet_hours)),
            (QUIET_FROM, quiet_from.as_str()),
            (QUIET_TO, quiet_to.as_str()),
            (QUIET_WEEKENDS, flag(settings.quiet_weekends)),
            (LOAD_PICTURES, flag(settings.load_pictures)),
            (SENDER_PHOTOS, settings.sender_photos.key()),
            (COMPANY_LOGOS, flag(settings.company_logos)),
            (AGENTS, flag(agents.enabled)),
            (AGENTS_EXECUTABLES, flag(agents.executable_attachments)),
            (CATEGORIES_ON_SERVER, flag(settings.categories.on_server)),
        ];
        let values = values.map(|(name, value)| (name.to_owned(), value));
        let notify = &settings.notify_accounts;
        let by_account = notify.primary_only.iter().chain(&notify.nothing);
        let by_account =
            by_account.map(|&account| (notify_mail_setting(account), notify.mail(account).key()));
        tx.execute(
            "DELETE FROM settings WHERE name GLOB ?1",
            [format!("{NOTIFY_MAIL}*")],
        )?;
        for (name, value) in values.into_iter().chain(by_account) {
            tx.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = ?2",
                params![name, value],
            )?;
        }
        sender_photos::forget_disallowed(tx, settings.sender_photos)?;
        tabs::keep(tx, &settings.categories.tabs)?;
        tx.execute("DELETE FROM junk_accounts", [])?;
        let mut accounts = settings.junk.unfiltered_accounts.clone();
        accounts.extend(&settings.junk.trusting_accounts);
        accounts.sort();
        accounts.dedup();
        for account in accounts {
            tx.execute(
                "INSERT INTO junk_accounts (account_id, filter, trust_server) VALUES (?1, ?2, ?3)",
                params![
                    account.0,
                    settings.junk.filters(account),
                    settings.junk.trusts_server(account)
                ],
            )?;
        }
        tx.execute("DELETE FROM agent_accounts", [])?;
        let mut accounts: Vec<_> = agents.accounts.iter().map(|given| given.account).collect();
        accounts.extend(&agents.decrypt_accounts);
        accounts.extend(&agents.agreed_accounts);
        accounts.sort();
        accounts.dedup();
        for account in accounts {
            tx.execute(
                "INSERT INTO agent_accounts (account_id, access, decrypt, agreed) VALUES (?1, ?2, ?3, ?4)",
                params![
                    account.0,
                    agents.access(account).key(),
                    agents.decrypt_accounts.contains(&account),
                    agents.agreed_accounts.contains(&account)
                ],
            )?;
        }
        tx.execute("DELETE FROM agent_mailboxes", [])?;
        for access in &agents.mailboxes {
            tx.execute(
                "INSERT INTO agent_mailboxes (account_id, mailbox, visible) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account_id, mailbox) DO UPDATE SET visible = ?3",
                params![access.account.0, access.mailbox, access.visible],
            )?;
        }
        tx.execute("DELETE FROM agent_recipients", [])?;
        for address in &agents.recipients {
            tx.execute(
                "INSERT OR IGNORE INTO agent_recipients (address) VALUES (?1)",
                [address],
            )?;
        }
        tx.execute("DELETE FROM agent_tools", [])?;
        for access in &agents.tools {
            tx.execute(
                "INSERT OR IGNORE INTO agent_tools (account_id, tool) VALUES (?1, ?2)",
                params![access.account.0, access.tool.key()],
            )?;
        }
        Ok(())
    }

    /// Removes the account with its mailboxes, messages, drafts, queued actions and what agents
    /// may see of it.
    pub fn remove_account(&mut self, account: AccountId) -> Result<()> {
        let tx = self.write()?;
        end_sync_of_removed(&tx, account)?;
        tx.execute("DELETE FROM accounts WHERE id = ?1", [account.0])?;
        tx.execute(
            "DELETE FROM settings WHERE name = ?1",
            [notify_mail_setting(account)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets what the account synced from its server and queued for it: mailboxes, messages,
    /// queued actions and the draft copies left there. The account, its identities and drafts
    /// stay. For an account now logging in elsewhere, whose UIDs mean other messages.
    pub fn forget_server(&mut self, account: AccountId) -> Result<()> {
        let tx = self.conn.transaction()?;
        for table in ["outbox", "draft_versions", "mailboxes", "messages"] {
            tx.execute(&format!("DELETE FROM {table} WHERE account_id = ?1"), [account.0])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Keeps an OpenPGP secret key, replacing the one with the same fingerprint.
    pub fn save_secret_key(&mut self, fingerprint: &str, key: &[u8]) -> Result<()> {
        let root = self.root.clone();
        let change = self.write()?;
        let (key, sealed) = SECRET_KEYS.kept(root.as_deref(), fingerprint, key)?;
        change.execute(
            "INSERT INTO secret_keys (fingerprint, key, sealed) VALUES (?1, ?2, ?3)
             ON CONFLICT (fingerprint) DO UPDATE SET key = ?2, sealed = ?3",
            params![fingerprint, key, sealed],
        )?;
        change.commit()?;
        Ok(())
    }

    /// Puts the secret key with `fingerprint` before the others of its address, which mail uses the
    /// first of.
    pub fn put_secret_key_first(&mut self, fingerprint: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE secret_keys SET rowid = (SELECT min(rowid) - 1 FROM secret_keys) WHERE fingerprint = ?1",
            [fingerprint],
        )?;
        Ok(())
    }

    /// Puts the secret key with `fingerprint` after all others, so mail uses it only for addresses
    /// without another that works.
    pub fn put_secret_key_last(&mut self, fingerprint: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE secret_keys SET rowid = (SELECT max(rowid) + 1 FROM secret_keys) WHERE fingerprint = ?1",
            [fingerprint],
        )?;
        Ok(())
    }

    /// Every secret key, oldest first but for those put [first](Self::put_secret_key_first) or
    /// [last](Self::put_secret_key_last). The caller wipes them.
    pub fn secret_keys(&self) -> Result<Vec<Vec<u8>>> {
        let mut select = self
            .conn
            .prepare("SELECT fingerprint, key, sealed FROM secret_keys ORDER BY rowid")?;
        let mut keys: Vec<Zeroizing<Vec<u8>>> = Vec::new();
        let mut rows = select.query([])?;
        while let Some(row) = rows.next()? {
            keys.push(SECRET_KEYS.opened(self.root.as_deref(), row)?);
        }
        Ok(keys.iter_mut().map(|key| std::mem::take(&mut **key)).collect())
    }

    /// Whether the secret key with `fingerprint` was there to remove.
    pub fn remove_secret_key(&mut self, fingerprint: &str) -> Result<bool> {
        let delete = "DELETE FROM secret_keys WHERE fingerprint = ?1";
        Ok(self.conn.execute(delete, [fingerprint])? > 0)
    }

    /// Copies every row that holds a secret key to `fingerprint` as it is, for tests.
    #[cfg(any(test, feature = "testing"))]
    pub fn copy_secret_keys(&self, fingerprint: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO secret_keys (fingerprint, key, sealed) SELECT ?1, key, sealed FROM secret_keys",
            [fingerprint],
        )?;
        Ok(())
    }

    /// Records that a backup file of the secret key with `fingerprint` was just written, which held
    /// it as the public key `held`.
    pub fn record_key_backup(&mut self, fingerprint: &str, held: &[u8]) -> Result<()> {
        self.conn.execute(
            "UPDATE secret_keys SET backup_at = ?2, backup_key = ?3 WHERE fingerprint = ?1",
            params![fingerprint, unix_seconds(SystemTime::now()), held],
        )?;
        Ok(())
    }

    /// The last backup of the secret key with `fingerprint`, if one was written.
    pub fn key_backup(&self, fingerprint: &str) -> Result<Option<KeyBackup>> {
        Ok(self
            .conn
            .query_row(
                "SELECT backup_at, backup_key FROM secret_keys
                 WHERE fingerprint = ?1 AND backup_at IS NOT NULL",
                [fingerprint],
                |row| {
                    Ok(KeyBackup {
                        at: UNIX_EPOCH + Duration::from_secs(row.get(0)?),
                        held: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Keeps `key` as the OpenPGP public key of `address`, as the user imported it, verified: it
    /// replaces any key the address had.
    pub fn import_public_key(&mut self, address: &str, key: &[u8]) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO public_keys (address, key, autocrypt_at, origin, acceptance)
             VALUES (?1, ?2, NULL, 'imported', 'verified')",
            params![address.to_lowercase(), key],
        )?;
        Ok(())
    }

    /// Keeps `key`, which the Autocrypt header of mail from `address` sent at `at` offered, in
    /// place of an undecided key from older mail or found online. A key the user decided on stays:
    /// a different `key` from newer mail waits beside it as pending, for the user to review.
    pub fn collect_autocrypt_key(&mut self, address: &str, key: &[u8], at: SystemTime) -> Result<()> {
        let (address, at) = (address.to_lowercase(), unix_seconds(at));
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO public_keys (address, key, autocrypt_at, origin, acceptance)
             VALUES (?1, ?2, ?3, 'autocrypt', 'undecided')
             ON CONFLICT (address) DO UPDATE SET key = ?2, autocrypt_at = ?3, origin = 'autocrypt',
                 pending_key = iif(key = ?2, pending_key, NULL),
                 pending_at = iif(key = ?2, pending_at, NULL)
             WHERE (autocrypt_at < ?3 AND (key = ?2 OR acceptance = 'undecided'))
                 OR (origin IN ('wkd', 'keyserver') AND acceptance = 'undecided')",
            params![address, key, at],
        )?;
        tx.execute(
            "UPDATE public_keys SET pending_key = ?2, pending_at = ?3
             WHERE address = ?1 AND key != ?2 AND acceptance != 'undecided'
                 AND coalesce(autocrypt_at < ?3, TRUE) AND coalesce(pending_at < ?3, TRUE)",
            params![address, key, at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// When the latest mail was sent that offered the key kept for `address`, and the pending one. `None` for a key
    /// no mail offered.
    pub fn keys_offered_at(&self, address: &str) -> Result<(Option<SystemTime>, Option<SystemTime>)> {
        let time = |secs: Option<u64>| secs.map(|secs| UNIX_EPOCH + Duration::from_secs(secs));
        let offered = self.conn.query_row(
            "SELECT autocrypt_at, iif(pending_key IS NULL, NULL, pending_at) FROM public_keys WHERE address = ?1",
            [address.to_lowercase()],
            |row| Ok((time(row.get(0)?), time(row.get(1)?))),
        );
        Ok(offered.optional()?.unwrap_or_default())
    }

    /// Keeps `renewed`, a later state of the key `kept` for `address`, in its place: what the user decided
    /// about it stays, and so does the key pending. Says whether it did: not when another key is kept by
    /// now, or none.
    pub fn update_public_key(&mut self, address: &str, kept: &[u8], renewed: &[u8]) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE public_keys SET key = ?3 WHERE address = ?1 AND key = ?2",
            params![address.to_lowercase(), kept, renewed],
        )?;
        Ok(changed == 1)
    }

    /// Uses `pending` in place of the key kept for `address`, verified now: the user compared it. Says
    /// whether it did: not when another key is pending by now, or none.
    pub fn use_pending_key(&mut self, address: &str, pending: &[u8]) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE public_keys SET key = pending_key, autocrypt_at = pending_at,
                 origin = 'autocrypt', acceptance = 'verified', checked_at = ?3,
                 pending_key = NULL, pending_at = NULL
             WHERE address = ?1 AND pending_key = ?2",
            params![address.to_lowercase(), pending, unix_seconds(SystemTime::now())],
        )?;
        Ok(changed == 1)
    }

    /// Keeps the key kept for `address` and drops `pending`; only mail sent later than the mail that
    /// offered it can offer another. Says whether it did: not when another key is pending by now, or
    /// none.
    pub fn dismiss_pending_key(&mut self, address: &str, pending: &[u8]) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE public_keys SET pending_key = NULL WHERE address = ?1 AND pending_key = ?2",
            params![address.to_lowercase(), pending],
        )?;
        Ok(changed == 1)
    }

    /// Keeps `key`, found online for `address`, undecided until the user accepts it. It replaces
    /// only another key found online that the user hasn't decided on. Says whether it was kept.
    pub fn keep_found_key(&mut self, address: &str, key: &[u8], origin: KeyOrigin) -> Result<bool> {
        let changed = self.conn.execute(
            "INSERT INTO public_keys (address, key, autocrypt_at, origin, acceptance)
             VALUES (?1, ?2, NULL, ?3, 'undecided')
             ON CONFLICT (address) DO UPDATE SET key = ?2, origin = ?3
             WHERE origin IN ('wkd', 'keyserver') AND acceptance = 'undecided'",
            params![address.to_lowercase(), key, origin.key()],
        )?;
        Ok(changed == 1)
    }

    /// Records what the user decided about `key`, kept for `address`, and when if they verified it.
    /// Says whether it did: not when another key is kept by now, or none.
    pub fn set_acceptance(&mut self, address: &str, key: &[u8], acceptance: Acceptance) -> Result<bool> {
        let checked_at = (acceptance == Acceptance::Verified).then(|| unix_seconds(SystemTime::now()));
        let changed = self.conn.execute(
            "UPDATE public_keys SET acceptance = ?3, checked_at = ?4 WHERE address = ?1 AND key = ?2",
            params![address.to_lowercase(), key, acceptance.key(), checked_at],
        )?;
        Ok(changed == 1)
    }

    /// Forgets the key kept for `address`, and the one pending; mail that offers one brings it back,
    /// undecided.
    pub fn remove_public_key(&mut self, address: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM public_keys WHERE address = ?1",
            [address.to_lowercase()],
        )?;
        Ok(())
    }

    /// Whether `address` may be looked up online `now`, recording that it is: not when it was in
    /// the day before, whether a key was found or not.
    pub fn claim_key_lookup(&mut self, address: &str, now: SystemTime) -> Result<bool> {
        let changed = self.conn.execute(
            "INSERT INTO key_lookups (address, at) VALUES (?1, ?2)
             ON CONFLICT (address) DO UPDATE SET at = ?2 WHERE at + ?3 <= ?2",
            params![address.to_lowercase(), unix_seconds(now), LOOKUP_EVERY],
        )?;
        Ok(changed == 1)
    }

    /// Forgets that `address` was looked up, as when the lookup failed and found out nothing.
    pub fn release_key_lookup(&mut self, address: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM key_lookups WHERE address = ?1",
            [address.to_lowercase()],
        )?;
        Ok(())
    }

    /// The OpenPGP public key of `address`, if one is kept.
    pub fn public_key(&self, address: &str) -> Result<Option<KeptKey>> {
        Ok(self
            .conn
            .query_row(
                &format!("{KEPT_KEY} WHERE address = ?1"),
                [address.to_lowercase()],
                kept_key,
            )
            .optional()?
            .map(|(_, kept)| kept))
    }

    /// Every public key kept, with its address, by address.
    pub fn public_keys(&self) -> Result<Vec<(String, KeptKey)>> {
        let mut keys = self.conn.prepare(&format!("{KEPT_KEY} ORDER BY address"))?;
        let keys = keys.query_map([], kept_key)?;
        Ok(keys.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps an S/MIME private key and its certificate chain, replacing the one whose
    /// certificate has the same fingerprint.
    pub fn save_smime_identity(&mut self, fingerprint: &str, key: &[u8], chain: &[u8]) -> Result<()> {
        let root = self.root.clone();
        let change = self.write()?;
        let (key, sealed) = SMIME_KEYS.kept(root.as_deref(), fingerprint, key)?;
        change.execute(
            "INSERT OR REPLACE INTO smime_identities (fingerprint, key, chain, sealed) VALUES (?1, ?2, ?3, ?4)",
            params![fingerprint, key, chain, sealed],
        )?;
        change.commit()?;
        Ok(())
    }

    /// Every S/MIME private key with its certificate chain, by fingerprint. The caller wipes the keys.
    pub fn smime_identities(&self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let mut select = self
            .conn
            .prepare("SELECT fingerprint, key, sealed, chain FROM smime_identities ORDER BY fingerprint")?;
        let mut identities: Vec<(Zeroizing<Vec<u8>>, Vec<u8>)> = Vec::new();
        let mut rows = select.query([])?;
        while let Some(row) = rows.next()? {
            identities.push((SMIME_KEYS.opened(self.root.as_deref(), row)?, row.get(3)?));
        }
        Ok(identities
            .iter_mut()
            .map(|(key, chain)| (std::mem::take(&mut **key), std::mem::take(chain)))
            .collect())
    }

    pub fn remove_smime_identity(&mut self, fingerprint: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM smime_identities WHERE fingerprint = ?1",
            [fingerprint],
        )?;
        Ok(())
    }

    /// Keeps `certificate` (DER), valid from `not_before` (Unix seconds), as the S/MIME
    /// certificate of `address`, unless the one kept is as new: reading older mail never brings
    /// back a certificate its sender has replaced.
    pub fn save_smime_certificate(
        &mut self,
        address: &str,
        certificate: &[u8],
        not_before: i64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO smime_certificates (address, certificate, not_before) VALUES (?1, ?2, ?3)
             ON CONFLICT (address) DO UPDATE SET certificate = ?2, not_before = ?3
             WHERE not_before < ?3",
            params![address.to_lowercase(), certificate, not_before],
        )?;
        Ok(())
    }

    /// The S/MIME certificate of `address`, if one is kept.
    pub fn smime_certificate(&self, address: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .conn
            .query_row(
                "SELECT certificate FROM smime_certificates WHERE address = ?1",
                [address.to_lowercase()],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Every correspondent's S/MIME certificate, with its address, by address.
    pub fn smime_certificates(&self) -> Result<Vec<(String, Vec<u8>)>> {
        let mut certs = self
            .conn
            .prepare("SELECT address, certificate FROM smime_certificates ORDER BY address")?;
        let certs = certs.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(certs.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_smime_certificate(&mut self, address: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM smime_certificates WHERE address = ?1",
            [address.to_lowercase()],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::{KeySource, TestKey};

    #[test]
    fn a_stored_violet_accent_loads_as_the_default() {
        let dir = TempDir::new().unwrap();
        let store = Store::open_new(&dir.path().join("mail.db"), &TestKey.key().unwrap()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO settings (name, value) VALUES (?1, 'violet')",
                params![ACCENT],
            )
            .unwrap();
        assert_eq!(
            (store.settings().unwrap().accent, Accent::default()),
            (Accent::Blue, Accent::Blue)
        );
    }
}
