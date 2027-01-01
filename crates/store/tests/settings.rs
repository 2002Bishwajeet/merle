mod common;

use common::{Fixture, account, message, open};
use engine::{
    Accent, Acceptance, AccountAccess, AccountId, Action, AgentAccess, AgentTool, Agents, Appearance,
    Categories, Category, ComposeCorner, ComposePlace, DEFAULT_LIST_WIDTH, Density, IconNumber, Junk,
    KeyOrigin, MAX_LIST_WIDTH, MIN_LIST_WIDTH, Mailbox, MailboxAccess, MailboxRole, Messages, NotifyAccounts,
    NotifyMail, NotifyShows, NotifySound, ReplyPlace, SenderPhotos, Settings, SpellCheck, SyncState,
    TextSize, ToolAccess, Uid, UidValidity, UpdateChannel,
};
use mail_store::{KeptKey, Store};

fn changed() -> Settings {
    Settings {
        appearance: Appearance::Dark,
        density: Density::Compact,
        accent: Accent::Green,
        auto_encrypt: false,
        find_keys: false,
        compose_plain: true,
        spell_check: SpellCheck::Off,
        max_body: 10 * 1024 * 1024,
        check_updates: false,
        update_channel: Some(UpdateChannel::Stable),
        language: Some("pt-BR".into()),
        list_width: 400,
        show_keys: true,
        text_size: TextSize::Largest,
        compose_place: ComposePlace::InReader,
        compose_corner: ComposeCorner::Right,
        reply_place: ReplyPlace::Panel,
        notify_shows: NotifyShows::OnlyThatMailCame,
        notify_accounts: NotifyAccounts {
            primary_only: vec![AccountId(1)],
            nothing: vec![AccountId(2)],
        },
        notify_sound: NotifySound::Never,
        icon_number: IconNumber::None,
        quiet_hours: true,
        quiet_from: 0,
        quiet_to: 1439,
        quiet_weekends: true,
        load_pictures: true,
        sender_photos: SenderPhotos::Everyone,
        company_logos: true,
        junk: Junk {
            unfiltered_accounts: vec![AccountId(1)],
            trusting_accounts: vec![AccountId(2)],
        },
        categories: {
            let mut categories = Categories {
                on_server: true,
                ..Categories::default()
            };
            categories.turn_on(Category::Social, false);
            categories.learn(Category::Promotions, false);
            categories.rename(Category::Forums, "Lists").unwrap();
            categories
        },
        agents: Agents {
            enabled: true,
            executable_attachments: true,
            accounts: vec![AccountAccess {
                account: AccountId(1),
                access: AgentAccess::Send,
            }],
            agreed_accounts: vec![AccountId(1), AccountId(2)],
            decrypt_accounts: vec![AccountId(1)],
            mailboxes: vec![MailboxAccess {
                account: AccountId(1),
                mailbox: "Spam".into(),
                visible: true,
            }],
            recipients: vec!["bob@example.com".into(), "carol@example.com".into()],
            tools: vec![ToolAccess {
                account: AccountId(1),
                tool: AgentTool::MarkRead,
            }],
        },
    }
}

#[test]
fn every_update_channel_is_kept_under_the_name_installed_versions_saved() {
    let mut fixture = open();
    for (name, channel) in [
        ("stable", UpdateChannel::Stable),
        ("beta", UpdateChannel::Beta),
        ("alpha", UpdateChannel::Alpha),
    ] {
        assert_eq!(UpdateChannel::from_key(name), Some(channel));
        let chosen = Settings {
            update_channel: Some(channel),
            ..Settings::default()
        };
        fixture.store.save_settings(&chosen).unwrap();
        let store = Store::open(&fixture.path, &common::key()).unwrap();
        assert_eq!(store.settings().unwrap().update_channel, Some(channel));
    }
}

#[test]
fn a_new_store_has_the_default_settings() {
    assert_eq!(open().store.settings().unwrap(), Settings::default());
}

#[test]
fn settings_survive_reopening_the_store() {
    let mut fixture = open();
    fixture.store.save_account(&account(2)).unwrap();
    fixture.store.save_settings(&changed()).unwrap();
    drop(fixture.store);
    let store = Store::open(&fixture.path, &common::key()).unwrap();
    assert_eq!(store.settings().unwrap(), changed());
}

#[test]
fn category_names_and_the_ones_turned_off_are_kept() {
    let mut fixture = open();
    let mut settings = Settings::default();
    settings.categories.turn_on(Category::Social, false);
    settings.categories.rename(Category::Forums, "Lists").unwrap();
    settings.categories.rename(Category::Updates, "News").unwrap();
    fixture.store.save_settings(&settings).unwrap();
    settings.categories.rename(Category::Updates, "Updates").unwrap();
    fixture.store.save_settings(&settings).unwrap();
    drop(fixture.store);
    let store = Store::open(&fixture.path, &common::key()).unwrap();
    let kept = store.settings().unwrap().categories;
    assert_eq!(kept, settings.categories);
    assert_eq!(
        (
            kept.is_on(Category::Social),
            Category::BUILT_IN.map(|category| kept.name(category))
        ),
        (false, ["Primary", "Updates", "Promotions", "Social", "Lists"])
    );
}

/// As a window that read the settings before the change would save them.
#[test]
fn saving_older_settings_brings_no_deleted_tab_back_and_takes_none_away() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let gone = store.add_tab("Choir").unwrap();
    let old = store.settings().unwrap();
    store.delete_tab(gone).unwrap();
    let new = store.add_tab("Family").unwrap();
    store.move_tab(new, 2).unwrap();
    let before = store.settings().unwrap();
    store.save_settings(&old).unwrap();
    assert_eq!((store.settings().unwrap(), new == gone), (before, false));
}

#[test]
fn saving_settings_again_replaces_them() {
    let mut fixture = open();
    fixture.store.save_account(&account(2)).unwrap();
    fixture.store.save_settings(&changed()).unwrap();
    fixture.store.save_settings(&Settings::default()).unwrap();
    assert_eq!(fixture.store.settings().unwrap(), Settings::default());
}

#[test]
fn agent_tool_switches_are_kept_per_account() {
    let mut fixture = open();
    fixture.store.save_account(&account(2)).unwrap();
    let off = fixture.store.settings().unwrap().agents.tools;
    let mut settings = Settings::default();
    settings.agents.enabled = true;
    settings.agents.set_access(AccountId(1), AgentAccess::Read);
    settings.agents.set_access(AccountId(2), AgentAccess::Send);
    settings.agents.allow_tool(AccountId(1), AgentTool::Move, true);
    settings.agents.allow_tool(AccountId(2), AgentTool::Trash, true);
    fixture.store.save_settings(&settings).unwrap();
    drop(fixture.store);
    let agents = Store::open(&fixture.path, &common::key())
        .unwrap()
        .settings()
        .unwrap()
        .agents;
    assert_eq!(
        (
            off.is_empty(),
            agents.allows_tool(AccountId(1), AgentTool::Move),
            agents.allows_tool(AccountId(1), AgentTool::Trash),
            agents.allows_tool(AccountId(2), AgentTool::Trash)
        ),
        (true, true, false, true)
    );
}

#[test]
fn the_recipient_allowlist_is_empty_until_saved_and_survives_reopening() {
    let mut fixture = open();
    let empty = fixture.store.settings().unwrap().agents.recipients;
    let mut settings = Settings::default();
    settings.agents.allow_recipient("Bob@Example.com", true);
    fixture.store.save_settings(&settings).unwrap();
    drop(fixture.store);
    let store = Store::open(&fixture.path, &common::key()).unwrap();
    assert_eq!(
        (empty, store.settings().unwrap().agents.recipients),
        (Vec::<String>::new(), vec!["bob@example.com".to_owned()])
    );
}

#[test]
fn a_contact_never_joins_the_recipient_allowlist() {
    let mut fixture = open();
    let bob = engine::Address {
        name: None,
        email: "bob@example.com".into(),
    };
    fixture
        .store
        .record_sent("<sent@example.com>", &[bob], std::time::SystemTime::now())
        .unwrap();
    fixture
        .store
        .add_messages(fixture.inbox, &[message(1, "Hello")])
        .unwrap();
    assert_eq!(
        (
            fixture.store.suggest("bob", 5).unwrap().len(),
            fixture.store.settings().unwrap().agents.recipients
        ),
        (1, Vec::<String>::new())
    );
}

#[test]
fn saving_settings_keeps_the_undo_send_window() {
    let mut fixture = open();
    fixture.store.set_undo_send_seconds(30).unwrap();
    fixture.store.save_settings(&Settings::default()).unwrap();
    assert_eq!(fixture.store.undo_send_seconds().unwrap(), 30);
}

#[test]
fn removing_an_account_removes_its_mail_and_what_agents_may_see_of_it() {
    let mut fixture = open();
    fixture.store.save_account(&account(2)).unwrap();
    fixture
        .store
        .add_messages(fixture.inbox, &[message(1, "Hello")])
        .unwrap();
    let mut settings = changed();
    settings.agents.set_access(AccountId(2), AgentAccess::Read);
    fixture.store.save_settings(&settings).unwrap();
    fixture.store.remove_account(AccountId(1)).unwrap();
    let accounts: Vec<AccountId> = fixture.store.accounts().unwrap().iter().map(|a| a.id).collect();
    let agents = fixture.store.settings().unwrap().agents;
    assert_eq!(
        (
            accounts,
            fixture.store.mailboxes(AccountId(1)).unwrap().len(),
            agents.decrypt_accounts,
            agents.mailboxes,
            agents.accounts
        ),
        (
            vec![AccountId(2)],
            0,
            vec![],
            vec![],
            vec![AccountAccess {
                account: AccountId(2),
                access: AgentAccess::Read
            }]
        )
    );
}

#[test]
fn forgetting_the_server_keeps_the_account_but_not_its_mail_or_queued_actions() {
    let mut fixture = open();
    let synced = Mailbox {
        sync: Some(SyncState {
            uid_validity: UidValidity::new(1).unwrap(),
            uid_next: Uid::new(2).unwrap(),
            message_count: 1,
            highest_modseq: None,
        }),
        ..common::mailbox("INBOX")
    };
    let inbox = fixture.store.save_mailbox(AccountId(1), &synced).unwrap();
    fixture.store.add_messages(inbox, &[message(1, "Hello")]).unwrap();
    let delete = Action::Delete {
        messages: Messages {
            mailbox: "INBOX".into(),
            uid_validity: UidValidity::new(1).unwrap(),
            uids: vec![Uid::new(1).unwrap()],
        },
    };
    fixture.store.queue(AccountId(1), &delete).unwrap();
    fixture.store.forget_server(AccountId(1)).unwrap();
    let accounts: Vec<AccountId> = fixture.store.accounts().unwrap().iter().map(|a| a.id).collect();
    assert_eq!(
        (
            accounts,
            fixture.store.mailboxes(AccountId(1)).unwrap().len(),
            fixture.store.next_action(AccountId(1)).unwrap().is_none(),
            common::search(&fixture.store, "Hello", 10).len()
        ),
        (vec![AccountId(1)], 0, true, 0)
    );
}

#[test]
fn secret_keys_are_kept_once_per_fingerprint() {
    let mut fixture = open();
    fixture.store.save_secret_key("AB12", b"first").unwrap();
    fixture.store.save_secret_key("CD34", b"other").unwrap();
    fixture.store.save_secret_key("AB12", b"second").unwrap();
    assert_eq!(
        fixture.store.secret_keys().unwrap(),
        vec![b"second".to_vec(), b"other".to_vec()]
    );
}

#[test]
fn a_secret_key_put_first_stays_first() {
    let mut fixture = open();
    for (fingerprint, key) in [("AB12", b"one"), ("CD34", b"two"), ("EF56", b"six")] {
        fixture.store.save_secret_key(fingerprint, key).unwrap();
    }
    fixture.store.put_secret_key_first("EF56").unwrap();
    fixture.store.put_secret_key_first("CD34").unwrap();
    fixture.store.save_secret_key("AB12", b"new").unwrap();
    assert_eq!(
        fixture.store.secret_keys().unwrap(),
        [b"two", b"six", b"new"].map(|key| key.to_vec())
    );
}

#[test]
fn a_secret_key_put_last_stays_last() {
    let mut fixture = open();
    for (fingerprint, key) in [("AB12", b"one"), ("CD34", b"two"), ("EF56", b"six")] {
        fixture.store.save_secret_key(fingerprint, key).unwrap();
    }
    fixture.store.put_secret_key_last("AB12").unwrap();
    fixture.store.save_secret_key("AB12", b"new").unwrap();
    assert_eq!(
        fixture.store.secret_keys().unwrap(),
        [b"two", b"six", b"new"].map(|key| key.to_vec())
    );
}

fn kept(key: &[u8], origin: KeyOrigin, acceptance: Acceptance) -> KeptKey {
    KeptKey {
        key: key.to_vec(),
        origin,
        acceptance,
        checked_at: None,
        pending: None,
    }
}

fn imported(key: &[u8]) -> KeptKey {
    kept(key, KeyOrigin::Imported, Acceptance::Verified)
}

fn at(secs: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)
}

#[test]
fn an_imported_public_key_replaces_the_one_before_and_is_found_in_any_case() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store.import_public_key("Bob@Example.org", b"old").unwrap();
    store.import_public_key("bob@example.org", b"new").unwrap();
    assert_eq!(
        store.public_keys().unwrap(),
        vec![("bob@example.org".to_owned(), imported(b"new"))]
    );
    assert_eq!(
        store.public_key("bob@EXAMPLE.org").unwrap(),
        Some(imported(b"new"))
    );
    assert_eq!(store.public_key("nobody@example.org").unwrap(), None);
}

/// Steps that keep keys for Bob in his store, and the key it has after them.
type KeySteps = (&'static str, fn(&mut Store) -> mail_store::Result<()>, KeptKey);

#[test]
fn mail_replaces_no_other_key_and_a_lookup_only_one_found_online_and_undecided() {
    const BOB: &str = "bob@example.org";
    let pending = |kept: KeptKey| KeptKey {
        pending: Some(b"offered".to_vec()),
        ..kept
    };
    let found = |key: &[u8], origin| kept(key, origin, Acceptance::Undecided);
    let steps: [KeySteps; 11] = [
        (
            "newer mail, then older",
            |store| {
                store.collect_autocrypt_key(BOB, b"first", at(100))?;
                store.collect_autocrypt_key(BOB, b"offered", at(200))?;
                store.collect_autocrypt_key(BOB, b"older", at(150))
            },
            pending(found(b"first", KeyOrigin::Autocrypt)),
        ),
        (
            "mail after an import",
            |store| {
                store.import_public_key(BOB, b"imported")?;
                store.collect_autocrypt_key(BOB, b"offered", at(200))
            },
            pending(imported(b"imported")),
        ),
        (
            "a lookup",
            |store| {
                assert!(store.keep_found_key("Bob@example.org", b"found", KeyOrigin::Wkd)?);
                Ok(())
            },
            found(b"found", KeyOrigin::Wkd),
        ),
        (
            "a lookup after another",
            |store| {
                store.keep_found_key(BOB, b"old", KeyOrigin::Wkd)?;
                store.keep_found_key(BOB, b"new", KeyOrigin::Keyserver)?;
                Ok(())
            },
            found(b"new", KeyOrigin::Keyserver),
        ),
        (
            "a lookup after a rejection",
            |store| {
                store.keep_found_key(BOB, b"first", KeyOrigin::Wkd)?;
                store.set_acceptance(BOB, b"first", Acceptance::Rejected)?;
                assert!(!store.keep_found_key(BOB, b"second", KeyOrigin::Keyserver)?);
                Ok(())
            },
            kept(b"first", KeyOrigin::Wkd, Acceptance::Rejected),
        ),
        (
            "a lookup after mail",
            |store| {
                store.collect_autocrypt_key(BOB, b"offered", at(100))?;
                store.keep_found_key(BOB, b"found", KeyOrigin::Wkd)?;
                Ok(())
            },
            found(b"offered", KeyOrigin::Autocrypt),
        ),
        (
            "mail after a lookup",
            |store| {
                store.keep_found_key(BOB, b"found", KeyOrigin::Keyserver)?;
                store.collect_autocrypt_key(BOB, b"offered", at(100))
            },
            pending(found(b"found", KeyOrigin::Keyserver)),
        ),
        (
            "mail with the key of the lookup before",
            |store| {
                store.keep_found_key(BOB, b"found", KeyOrigin::Keyserver)?;
                store.collect_autocrypt_key(BOB, b"found", at(100))
            },
            found(b"found", KeyOrigin::Autocrypt),
        ),
        (
            "a lookup while a key from mail waits",
            |store| {
                store.keep_found_key(BOB, b"found", KeyOrigin::Wkd)?;
                store.collect_autocrypt_key(BOB, b"offered", at(100))?;
                assert!(!store.keep_found_key(BOB, b"offered", KeyOrigin::Wkd)?);
                Ok(())
            },
            pending(found(b"found", KeyOrigin::Wkd)),
        ),
        (
            "mail after a rejected lookup",
            |store| {
                store.keep_found_key(BOB, b"found", KeyOrigin::Keyserver)?;
                store.set_acceptance(BOB, b"found", Acceptance::Rejected)?;
                store.collect_autocrypt_key(BOB, b"offered", at(100))
            },
            pending(kept(b"found", KeyOrigin::Keyserver, Acceptance::Rejected)),
        ),
        (
            "mail after an accepted lookup",
            |store| {
                store.keep_found_key(BOB, b"found", KeyOrigin::Wkd)?;
                store.set_acceptance(BOB, b"found", Acceptance::Accepted)?;
                store.collect_autocrypt_key(BOB, b"offered", at(100))
            },
            pending(kept(b"found", KeyOrigin::Wkd, Acceptance::Accepted)),
        ),
    ];
    for (what, steps, expected) in steps {
        let mut fixture = open();
        steps(&mut fixture.store).unwrap();
        assert_eq!(fixture.store.public_key(BOB).unwrap(), Some(expected), "{what}");
    }
}

#[test]
fn an_accepted_autocrypt_key_stays_accepted_when_mail_offers_it_again() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store
        .collect_autocrypt_key("bob@example.org", b"key", at(100))
        .unwrap();
    store
        .set_acceptance("bob@example.org", b"key", Acceptance::Accepted)
        .unwrap();
    store
        .collect_autocrypt_key("bob@example.org", b"key", at(200))
        .unwrap();
    assert_eq!(
        store
            .public_key("bob@example.org")
            .unwrap()
            .map(|kept| kept.acceptance),
        Some(Acceptance::Accepted)
    );
}

/// The seconds `time` falls in or after, as the store keeps dates.
fn seconds(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[test]
fn a_backup_keeps_its_date_and_form_when_the_key_is_extended() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store.save_secret_key("AB12", b"key").unwrap();
    let before = seconds(std::time::SystemTime::now());
    store.record_key_backup("AB12", b"public").unwrap();
    let after = seconds(std::time::SystemTime::now());

    store.save_secret_key("AB12", b"extended").unwrap();
    store.save_secret_key("CD34", b"new").unwrap();

    let backup = store.key_backup("AB12").unwrap().unwrap();
    assert!((before..=after).contains(&seconds(backup.at)), "{backup:?}");
    assert_eq!(
        (backup.held, store.key_backup("CD34").unwrap()),
        (b"public".to_vec(), None)
    );
}

#[test]
fn a_key_is_dated_when_the_user_verifies_it_and_loses_the_date_with_that_decision() {
    let checked_at = |change: fn(&mut Store) -> mail_store::Result<()>| {
        let mut fixture = decided(Acceptance::Verified);
        change(&mut fixture.store).unwrap();
        let kept = fixture.store.public_key("bob@example.org").unwrap();
        kept.unwrap().checked_at.map(seconds)
    };
    let before = seconds(std::time::SystemTime::now());
    let verified = checked_at(|_| Ok(()));
    let offered_again = checked_at(|store| store.collect_autocrypt_key("bob@example.org", b"key", at(200)));
    let another = checked_at(|store| {
        store.set_acceptance("bob@example.org", b"key", Acceptance::Accepted)?;
        store.collect_autocrypt_key("bob@example.org", b"other key", at(200))?;
        store.use_pending_key("bob@example.org", b"other key")?;
        Ok(())
    });
    let after = seconds(std::time::SystemTime::now());

    for checked in [verified, offered_again, another] {
        assert!(
            checked.is_some_and(|at| (before..=after).contains(&at)),
            "{checked:?}"
        );
    }
    assert_eq!(
        [
            checked_at(|store| {
                store.set_acceptance("bob@example.org", b"key", Acceptance::Accepted)?;
                Ok(())
            }),
            checked_at(|store| store.import_public_key("bob@example.org", b"imported")),
        ],
        [None; 2]
    );
}

/// The key kept for Bob, without the date it was checked on.
fn undated(store: &Store) -> Option<KeptKey> {
    let kept = store.public_key("bob@example.org").unwrap()?;
    Some(KeptKey {
        checked_at: None,
        ..kept
    })
}

/// Bob's store with the Autocrypt key `key` from mail sent at 100, decided as `acceptance`.
fn decided(acceptance: Acceptance) -> Fixture {
    let mut fixture = open();
    fixture
        .store
        .collect_autocrypt_key("bob@example.org", b"key", at(100))
        .unwrap();
    fixture
        .store
        .set_acceptance("bob@example.org", b"key", acceptance)
        .unwrap();
    fixture
}

#[test]
fn a_kept_key_keeps_a_different_autocrypt_key_pending() {
    for acceptance in [
        Acceptance::Undecided,
        Acceptance::Accepted,
        Acceptance::Verified,
        Acceptance::Rejected,
    ] {
        let mut fixture = decided(acceptance);
        let store = &mut fixture.store;
        store
            .collect_autocrypt_key("bob@example.org", b"other key", at(200))
            .unwrap();
        assert_eq!(
            undated(store),
            Some(KeptKey {
                pending: Some(b"other key".to_vec()),
                ..kept(b"key", KeyOrigin::Autocrypt, acceptance)
            }),
            "{acceptance:?}"
        );
    }
}

#[test]
fn each_key_has_the_date_of_the_latest_mail_that_offered_it() {
    let mut fixture = decided(Acceptance::Accepted);
    let store = &mut fixture.store;
    let offer = |store: &mut Store, key: &[u8], secs| {
        store
            .collect_autocrypt_key("bob@example.org", key, at(secs))
            .unwrap();
        store.keys_offered_at("Bob@example.org").unwrap()
    };
    assert_eq!(offer(store, b"key", 150), (Some(at(150)), None));
    assert_eq!(offer(store, b"other key", 200), (Some(at(150)), Some(at(200))));
    assert!(
        store
            .dismiss_pending_key("bob@example.org", b"other key")
            .unwrap()
    );
    assert_eq!(
        store.keys_offered_at("bob@example.org").unwrap(),
        (Some(at(150)), None)
    );
    store.import_public_key("bob@example.org", b"imported").unwrap();
    for unknown in ["bob@example.org", "ann@example.org"] {
        assert_eq!(store.keys_offered_at(unknown).unwrap(), (None, None));
    }
}

#[test]
fn older_mail_offering_another_key_leaves_no_pending_key() {
    let mut fixture = decided(Acceptance::Accepted);
    let store = &mut fixture.store;
    store
        .collect_autocrypt_key("bob@example.org", b"other key", at(50))
        .unwrap();
    assert_eq!(
        store.public_key("bob@example.org").unwrap(),
        Some(kept(b"key", KeyOrigin::Autocrypt, Acceptance::Accepted))
    );
}

#[test]
fn updating_a_kept_key_leaves_all_but_its_bytes() {
    let mut fixture = decided(Acceptance::Verified);
    let store = &mut fixture.store;
    store
        .collect_autocrypt_key("bob@example.org", b"other key", at(200))
        .unwrap();
    let before = store.public_key("bob@example.org").unwrap().unwrap();

    let updated = [b"stale".as_slice(), b"key"].map(|kept| {
        store
            .update_public_key("Bob@example.org", kept, b"renewed")
            .unwrap()
    });

    assert_eq!(updated, [false, true]);
    assert_eq!(
        store.public_key("bob@example.org").unwrap(),
        Some(KeptKey {
            key: b"renewed".to_vec(),
            ..before
        })
    );
}

#[test]
fn a_pending_key_can_be_used_or_dismissed() {
    let pending = |decide: fn(&mut Store, &str, &[u8]) -> mail_store::Result<bool>| {
        let mut fixture = decided(Acceptance::Verified);
        let store = &mut fixture.store;
        store
            .collect_autocrypt_key("bob@example.org", b"other key", at(200))
            .unwrap();
        assert!(decide(store, "Bob@example.org", b"other key").unwrap());
        undated(store)
    };
    assert_eq!(
        (
            pending(Store::use_pending_key),
            pending(Store::dismiss_pending_key)
        ),
        (
            Some(kept(b"other key", KeyOrigin::Autocrypt, Acceptance::Verified)),
            Some(kept(b"key", KeyOrigin::Autocrypt, Acceptance::Verified))
        )
    );
}

#[test]
fn a_decision_on_a_key_that_mail_has_replaced_since_changes_nothing() {
    let mut fixture = decided(Acceptance::Accepted);
    let store = &mut fixture.store;
    for (key, sent) in [(b"other key", 200), (b"third key", 300)] {
        store
            .collect_autocrypt_key("bob@example.org", key, at(sent))
            .unwrap();
    }
    let before = store.public_key("bob@example.org").unwrap();
    let decided = [
        store.use_pending_key("bob@example.org", b"other key"),
        store.dismiss_pending_key("bob@example.org", b"other key"),
        store.set_acceptance("bob@example.org", b"other key", Acceptance::Verified),
    ];
    assert_eq!(decided.map(Result::unwrap), [false; 3]);
    assert_eq!(store.public_key("bob@example.org").unwrap(), before);
}

#[test]
fn a_removed_public_key_is_gone_until_mail_offers_it_again() {
    let mut fixture = decided(Acceptance::Verified);
    let store = &mut fixture.store;
    store.import_public_key("ann@example.org", b"hers").unwrap();
    store.remove_public_key("Bob@example.org").unwrap();
    let left: Vec<_> = store
        .public_keys()
        .unwrap()
        .into_iter()
        .map(|(email, _)| email)
        .collect();
    store
        .collect_autocrypt_key("bob@example.org", b"key", at(200))
        .unwrap();
    assert_eq!(
        (left, store.public_key("bob@example.org").unwrap()),
        (
            vec!["ann@example.org".to_owned()],
            Some(kept(b"key", KeyOrigin::Autocrypt, Acceptance::Undecided))
        )
    );
}

#[test]
fn a_dismissed_key_stays_dismissed_until_newer_mail_offers_one() {
    let mut fixture = decided(Acceptance::Accepted);
    let store = &mut fixture.store;
    store
        .collect_autocrypt_key("bob@example.org", b"other key", at(200))
        .unwrap();
    store
        .dismiss_pending_key("bob@example.org", b"other key")
        .unwrap();
    store
        .collect_autocrypt_key("bob@example.org", b"other key", at(200))
        .unwrap();
    let after_rereading = store.public_key("bob@example.org").unwrap();
    store
        .collect_autocrypt_key("bob@example.org", b"third key", at(300))
        .unwrap();
    assert_eq!(
        (
            after_rereading.and_then(|kept| kept.pending),
            store
                .public_key("bob@example.org")
                .unwrap()
                .and_then(|kept| kept.pending)
        ),
        (None, Some(b"third key".to_vec()))
    );
}

#[test]
fn newer_mail_replaces_the_pending_key_but_not_an_undecided_one() {
    let mut fixture = decided(Acceptance::Undecided);
    let store = &mut fixture.store;
    for (key, sent) in [(b"other key", 200), (b"third key", 300)] {
        store
            .collect_autocrypt_key("bob@example.org", key, at(sent))
            .unwrap();
    }
    assert_eq!(
        store.public_key("bob@example.org").unwrap(),
        Some(KeptKey {
            pending: Some(b"third key".to_vec()),
            ..kept(b"key", KeyOrigin::Autocrypt, Acceptance::Undecided)
        })
    );
}

#[test]
fn an_address_is_looked_up_at_most_once_a_day_unless_its_lookup_is_released() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let day = 24 * 60 * 60;
    let claims = [
        store.claim_key_lookup("bob@example.org", at(1000)).unwrap(),
        store
            .claim_key_lookup("BOB@example.org", at(1000 + day - 1))
            .unwrap(),
        store.claim_key_lookup("carol@example.org", at(1001)).unwrap(),
        store.claim_key_lookup("bob@example.org", at(1000 + day)).unwrap(),
    ];
    assert_eq!(claims, [true, false, true, true]);
    store.release_key_lookup("Bob@example.org").unwrap();
    assert!(store.claim_key_lookup("bob@example.org", at(1001 + day)).unwrap());
}

#[test]
fn an_smime_identity_is_kept_once_per_fingerprint_until_removed() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store.save_smime_identity("AB12", b"key", b"first").unwrap();
    store.save_smime_identity("CD34", b"other", b"chain").unwrap();
    store.save_smime_identity("AB12", b"key", b"second").unwrap();
    store.remove_smime_identity("CD34").unwrap();
    assert_eq!(
        store.smime_identities().unwrap(),
        vec![(b"key".to_vec(), b"second".to_vec())]
    );
}

#[test]
fn an_smime_certificate_is_kept_per_address_in_any_case_until_removed() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store
        .save_smime_certificate("Bob@Example.org", b"old", 1)
        .unwrap();
    store
        .save_smime_certificate("bob@example.org", b"new", 2)
        .unwrap();
    store.save_smime_certificate("cy@example.org", b"cy", 1).unwrap();
    store.remove_smime_certificate("CY@example.org").unwrap();
    assert_eq!(
        (
            store.smime_certificate("BOB@example.org").unwrap(),
            store.smime_certificates().unwrap()
        ),
        (
            Some(b"new".to_vec()),
            vec![("bob@example.org".to_owned(), b"new".to_vec())]
        )
    );
    for (certificate, age) in [(&b"older"[..], 1), (&b"same age"[..], 2)] {
        store
            .save_smime_certificate("bob@example.org", certificate, age)
            .unwrap();
        assert_eq!(
            store.smime_certificate("bob@example.org").unwrap(),
            Some(b"new".to_vec())
        );
    }
}

#[test]
fn list_width_is_kept_and_held_between_22_and_36_rem() {
    let mut fixture = open();
    assert_eq!(fixture.store.settings().unwrap().list_width, DEFAULT_LIST_WIDTH);
    for (saved, kept) in [(400, 400), (1, MIN_LIST_WIDTH), (u32::MAX, MAX_LIST_WIDTH)] {
        let settings = Settings {
            list_width: saved,
            ..Settings::default()
        };
        fixture.store.save_settings(&settings).unwrap();
        assert_eq!(fixture.store.settings().unwrap().list_width, kept);
    }
}

fn sees(store: &Store, ids: [u64; 3]) -> [bool; 3] {
    let agents = store.settings().unwrap().agents;
    ids.map(|id| agents.sees_account(AccountId(id)))
}

/// Turns agents on and gives `account` the level `access`.
fn open_to_agents(store: &mut Store, account: u64, access: AgentAccess) {
    store
        .change_settings(|settings| {
            settings.agents.enabled = true;
            settings.agents.set_access(AccountId(account), access);
        })
        .unwrap();
}

#[test]
fn an_account_added_while_agent_access_is_on_starts_closed_and_the_others_stay_as_they_were() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store.save_account(&account(2)).unwrap();
    open_to_agents(store, 1, AgentAccess::Read);
    let before = sees(store, [1, 2, 3]);
    store.save_account(&account(3)).unwrap();
    assert_eq!((before, sees(store, [1, 2, 3])), ([true, false, false], before));
}

#[test]
fn saving_an_account_again_keeps_what_agents_see_of_it() {
    let mut fixture = open();
    fixture.store.save_account(&account(2)).unwrap();
    open_to_agents(&mut fixture.store, 2, AgentAccess::Draft);
    fixture.store.save_account(&account(3)).unwrap();
    drop(fixture.store);
    let mut store = Store::open(&fixture.path, &common::key()).unwrap();
    let reopened = store.settings().unwrap().agents;
    for id in 1..=3 {
        store.save_account(&account(id)).unwrap();
    }
    assert_eq!(
        (sees(&store, [1, 2, 3]), store.settings().unwrap().agents),
        ([false, true, false], reopened)
    );
}

#[test]
fn turning_agent_access_on_opens_no_account() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store.save_account(&account(2)).unwrap();
    open_to_agents(store, 2, AgentAccess::Read);
    let first = sees(store, [1, 2, 3]);
    store
        .change_settings(|settings| settings.agents.enabled = false)
        .unwrap();
    store.save_account(&account(3)).unwrap();
    store
        .change_settings(|settings| settings.agents.enabled = true)
        .unwrap();
    assert_eq!((first, sees(store, [1, 2, 3])), ([false, true, false], first));
}

/// What the switches from before the levels said of one account.
#[derive(Debug, Clone, Copy)]
struct Before {
    on: bool,
    allowlisted: bool,
    sending: bool,
    hidden: bool,
    decrypt: bool,
    /// Junk and Trash shown to agents, and Private hidden from them.
    folders: bool,
    tools: bool,
}

impl Before {
    /// The switches all accounts share, as bits 0 to 2 of `shared`, and those of one account, as
    /// bits 0 to 3 of `own`.
    fn new(shared: u64, own: u64) -> Before {
        let on = |bits: u64, at: u64| bits >> at & 1 == 1;
        Before {
            on: on(shared, 0),
            allowlisted: on(shared, 1),
            sending: on(shared, 2),
            hidden: on(own, 0),
            decrypt: on(own, 1),
            folders: on(own, 2),
            tools: on(own, 3),
        }
    }

    /// What agents were allowed: reading INBOX, Junk, Trash and Private, decrypting, drafting,
    /// asking to send, and changing mail.
    fn allowed(self) -> [bool; 8] {
        let seen = self.on && !self.hidden;
        [
            seen,
            seen && self.folders,
            seen && self.folders,
            seen && !self.folders,
            seen && self.decrypt,
            seen && self.allowlisted,
            seen && self.allowlisted && self.sending,
            seen && self.tools,
        ]
    }

    fn level(self) -> AgentAccess {
        match self {
            Before { on: false, .. } | Before { hidden: true, .. } => AgentAccess::Nothing,
            Before {
                allowlisted: false, ..
            } => AgentAccess::Read,
            Before { sending: false, .. } => AgentAccess::Draft,
            _ => AgentAccess::Send,
        }
    }
}

/// What the settings say agents may do with `account`, as [`Before::allowed`] lists it.
fn allowed(agents: &Agents, account: AccountId) -> [bool; 8] {
    let sees = |name, role| agents.sees_mailbox(account, name, role);
    let writes = |access| agents.allows(account, access) && agents.allows_recipient("bob@example.com");
    [
        sees("INBOX", Some(MailboxRole::Inbox)),
        sees("Junk", Some(MailboxRole::Junk)),
        sees("Trash", Some(MailboxRole::Trash)),
        sees("Private", None),
        agents.decrypts(account),
        writes(AgentAccess::Draft),
        writes(AgentAccess::Send),
        agents.allows_tool(account, AgentTool::Trash),
    ]
}

/// A profile from before the levels per account, with account 1 and on having the switches `before`
/// lists, which share those for all accounts.
fn from_before_levels(before: &[Before]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("mail.db");
    let old = common::database_at(&path);
    old.execute_batch("BEGIN").unwrap();
    let migrations = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut files: Vec<_> = std::fs::read_dir(migrations)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let before_levels = files
        .iter()
        .position(|file| file.ends_with("0049_agent_access.sql"))
        .unwrap();
    for file in &files[..before_levels] {
        old.execute_batch(&std::fs::read_to_string(file).unwrap())
            .unwrap();
    }
    old.pragma_update(None, "user_version", before_levels).unwrap();
    let shared = before[0];
    for (name, on) in [
        ("agents", shared.on),
        ("agents_send", shared.sending),
        ("agents_executables", true),
    ] {
        old.execute(
            "INSERT INTO settings (name, value) VALUES (?1, ?2)",
            [name, if on { "1" } else { "0" }],
        )
        .unwrap();
    }
    if shared.allowlisted {
        old.execute_batch("INSERT INTO agent_recipients (address) VALUES ('bob@example.com')")
            .unwrap();
    }
    for (id, account) in (1u64..).zip(before) {
        old.execute(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (?1, 'h', 993, 'implicit', 'u' || ?1)",
            [id],
        )
        .unwrap();
        // The app kept no row for an account it neither hid nor decrypted.
        if account.hidden || account.decrypt {
            old.execute(
                "INSERT INTO agent_accounts (account_id, hidden, decrypt) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, account.hidden, account.decrypt],
            )
            .unwrap();
        }
        if account.folders {
            old.execute(
                "INSERT INTO agent_mailboxes (account_id, mailbox, visible)
                 VALUES (?1, 'Junk', 1), (?1, 'Trash', 1), (?1, 'Private', 0)",
                [id],
            )
            .unwrap();
        }
        if account.tools {
            old.execute(
                "INSERT INTO agent_tools (account_id, tool) VALUES (?1, 'trash')",
                [id],
            )
            .unwrap();
        }
    }
    old.execute_batch("COMMIT").unwrap();
    (dir, path)
}

#[test]
fn the_migration_to_agent_levels_allows_nothing_that_was_refused_before() {
    for shared in 0..8 {
        let before: Vec<Before> = (0..16).map(|own| Before::new(shared, own)).collect();
        let (_dir, path) = from_before_levels(&before);
        let agents = Store::open(&path, &common::key())
            .unwrap()
            .settings()
            .unwrap()
            .agents;
        for (id, before) in (1..).map(AccountId).zip(before) {
            let after = allowed(&agents, id);
            let widened = after.iter().zip(before.allowed()).any(|(&now, was)| now && !was);
            assert!(!widened, "{before:?}: {after:?}");
            assert_eq!(
                (agents.access(id), after),
                (before.level(), before.allowed()),
                "{before:?}"
            );
        }
        assert_eq!(
            (
                agents.enabled,
                agents.recipients.len(),
                agents.executable_attachments
            ),
            (shared & 1 == 1, usize::from(shared >> 1 & 1 == 1), true)
        );
    }
}

#[test]
fn an_account_the_migration_closed_gets_nothing_back_when_opened() {
    let every_choice = |on, hidden| Before {
        on,
        allowlisted: true,
        sending: true,
        hidden,
        decrypt: true,
        folders: true,
        tools: true,
    };
    for closed in [every_choice(true, true), every_choice(false, false)] {
        let (_dir, path) = from_before_levels(&[closed]);
        let mut store = Store::open(&path, &common::key()).unwrap();
        let kept = store.settings().unwrap().agents;
        open_to_agents(&mut store, 1, AgentAccess::Read);
        assert_eq!(
            (
                kept.tools,
                kept.decrypt_accounts,
                kept.mailboxes,
                allowed(&store.settings().unwrap().agents, AccountId(1))
            ),
            (
                vec![],
                vec![],
                vec![MailboxAccess {
                    account: AccountId(1),
                    mailbox: "Private".into(),
                    visible: false
                }],
                [true, false, false, false, false, false, false, false]
            ),
            "{closed:?}"
        );
    }
}

#[test]
fn an_older_build_finds_a_migrated_store_closed_to_agents() {
    let (_dir, path) = from_before_levels(&[Before::new(0b111, 0)]);
    let mut store = Store::open(&path, &common::key()).unwrap();
    let raw = common::database_at(&path);
    let old_rows = || {
        let names: Vec<String> = raw
            .prepare("SELECT name FROM settings WHERE name IN ('agents', 'agents_send')")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let hidden = raw.prepare("SELECT account_id, hidden, decrypt FROM agent_accounts");
        (names, hidden.is_err())
    };
    let migrated = old_rows();
    store
        .change_settings(|settings| settings.density = Density::Compact)
        .unwrap();
    assert!(store.settings().unwrap().agents.enabled);
    assert_eq!([migrated, old_rows()], [(vec![], true), (vec![], true)]);
}

#[test]
fn an_account_another_process_adds_during_a_settings_change_stays_closed() {
    let mut fixture = open();
    open_to_agents(&mut fixture.store, 1, AgentAccess::Read);
    let mut other = Store::open(&fixture.path, &common::key()).unwrap();
    let (added, wait) = std::sync::mpsc::channel();
    let mut adding = None;
    fixture
        .store
        .change_settings(|settings| {
            adding = Some(std::thread::spawn(move || {
                other.save_account(&account(2)).unwrap();
                added.send(()).ok();
            }));
            wait.recv_timeout(std::time::Duration::from_millis(300)).ok();
            settings.density = Density::Compact;
        })
        .unwrap();
    adding.unwrap().join().unwrap();
    assert_eq!(sees(&fixture.store, [1, 2, 1]), [true, false, true]);
}

#[test]
fn nobody_is_asked_about_senders_until_the_user_chooses_it() {
    let settings = open().store.settings().unwrap();
    assert_eq!(
        (settings.sender_photos, settings.company_logos),
        (SenderPhotos::KeysOnly, false)
    );
}

#[test]
fn a_new_and_an_updated_profile_ask_before_loading_pictures() {
    let mut fixture = open();
    let new = fixture.store.settings().unwrap().load_pictures;
    let used = Settings {
        density: Density::Compact,
        ..Settings::default()
    };
    fixture.store.save_settings(&used).unwrap();
    common::database(&fixture)
        .execute("DELETE FROM settings WHERE name = 'load_pictures'", [])
        .unwrap();
    assert_eq!((new, fixture.store.settings().unwrap()), (false, used));
}

#[test]
fn a_new_and_an_updated_profile_ask_nobody_about_senders() {
    let mut fixture = open();
    let new = fixture.store.settings().unwrap().sender_photos;
    let used = Settings {
        density: Density::Compact,
        ..Settings::default()
    };
    fixture.store.save_settings(&used).unwrap();
    common::database(&fixture)
        .execute("DELETE FROM settings WHERE name = 'sender_photos'", [])
        .unwrap();
    let updated = fixture.store.settings().unwrap().sender_photos;
    assert_eq!([new, updated], [SenderPhotos::KeysOnly; 2]);
}

#[test]
fn the_language_chosen_is_kept_until_the_system_default_is_chosen_again() {
    let store = &mut open().store;
    let kept = [Some("pt-BR"), None].map(|tag| {
        let chosen = tag.map(str::to_owned);
        store
            .change_settings(|settings| settings.language = chosen)
            .unwrap();
        store.settings().unwrap().language
    });
    assert_eq!(kept, [Some("pt-BR".to_owned()), None]);
}

#[test]
fn every_choice_of_the_new_settings_is_kept() {
    let mut fixture = open();
    macro_rules! kept {
        ($field:ident: $type:ty) => {
            for &choice in <$type>::ALL {
                fixture
                    .store
                    .change_settings(|settings| settings.$field = choice)
                    .unwrap();
                assert_eq!(fixture.store.settings().unwrap().$field, choice);
            }
        };
    }
    kept!(appearance: Appearance);
    kept!(text_size: TextSize);
    kept!(compose_place: ComposePlace);
    kept!(compose_corner: ComposeCorner);
    kept!(reply_place: ReplyPlace);
    kept!(notify_shows: NotifyShows);
    kept!(notify_sound: NotifySound);
    kept!(icon_number: IconNumber);
    kept!(sender_photos: SenderPhotos);
    for &choice in NotifyMail::ALL {
        fixture
            .store
            .change_settings(|settings| settings.notify_accounts.set(AccountId(1), choice))
            .unwrap();
        let kept = fixture.store.settings().unwrap().notify_accounts;
        assert_eq!(kept.mail(AccountId(1)), choice);
    }
}

#[test]
fn a_setting_the_store_cannot_read_falls_back_to_its_default() {
    let fixture = open();
    let database = common::database(&fixture);
    for name in [
        "text_size",
        "compose_place",
        "compose_corner",
        "reply_place",
        "notify_shows",
        "notify_mail:1",
        "notify_mail:one",
        "notify_sound",
        "icon_number",
        "sender_photos",
    ] {
        database
            .execute("INSERT INTO settings (name, value) VALUES (?1, 'newer')", [name])
            .unwrap();
    }
    for (name, minutes) in [("quiet_from", "1440"), ("quiet_to", "-1")] {
        database
            .execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)",
                [name, minutes],
            )
            .unwrap();
    }
    assert_eq!(fixture.store.settings().unwrap(), Settings::default());
}

#[test]
fn removing_an_account_removes_its_notify_mail_and_a_new_one_starts_at_all() {
    let mut fixture = open();
    let store = &mut fixture.store;
    store.save_account(&account(2)).unwrap();
    store
        .change_settings(|settings| {
            settings.notify_accounts.set(AccountId(1), NotifyMail::Nothing);
            settings.notify_accounts.set(AccountId(2), NotifyMail::Primary);
        })
        .unwrap();
    store.remove_account(AccountId(1)).unwrap();
    store.save_account(&account(1)).unwrap();
    let kept = store.settings().unwrap().notify_accounts;
    assert_eq!(
        (kept.mail(AccountId(1)), kept.mail(AccountId(2))),
        (NotifyMail::All, NotifyMail::Primary)
    );
}

#[test]
fn a_change_keeps_what_another_process_saved_before_it() {
    let mut fixture = open();
    let mut other = Store::open(&fixture.path, &common::key()).unwrap();
    other
        .change_settings(|settings| {
            settings.quiet_hours = true;
            settings.notify_accounts.set(AccountId(1), NotifyMail::Primary);
        })
        .unwrap();
    let changed = fixture
        .store
        .change_settings(|settings| settings.show_keys = true)
        .unwrap();
    assert_eq!(
        (
            changed.quiet_hours,
            changed.notify_accounts.mail(AccountId(1)),
            other.settings().unwrap()
        ),
        (true, NotifyMail::Primary, changed)
    );
}

#[test]
fn the_spelling_language_is_kept() {
    let mut fixture = open();
    let kept = [
        SpellCheck::Language("en_GB".into()),
        SpellCheck::Off,
        SpellCheck::System,
    ]
    .map(|choice| {
        let changed = |settings: &mut Settings| settings.spell_check = choice.clone();
        fixture.store.change_settings(changed).unwrap();
        fixture.store.settings().unwrap().spell_check == choice
    });
    assert_eq!(kept, [true; 3]);
}

#[test]
fn the_users_own_words_are_kept_once_each() {
    let mut fixture = open();
    for word in ["Merle", "Zürcher", "Merle"] {
        fixture.store.add_own_word(word).unwrap();
    }
    fixture
        .store
        .change_settings(|settings| settings.show_keys = true)
        .unwrap();
    let store = Store::open(&fixture.path, &common::key()).unwrap();
    assert_eq!(store.own_words().unwrap(), ["Merle", "Zürcher"]);
}

#[test]
fn the_last_five_searches_are_kept_and_forgotten_one_by_one_or_all() {
    let mut fixture = open();
    let store = &mut fixture.store;
    assert!(store.recent_searches().unwrap().is_empty());
    for search in ["a", "b", " c\r\n d ", "e", "f", "g", "b"] {
        store.remember_search(search).unwrap();
    }
    assert_eq!(store.recent_searches().unwrap(), ["b", "g", "f", "e", "c d"]);
    store.forget_search("f").unwrap();
    assert_eq!(store.recent_searches().unwrap(), ["b", "g", "e", "c d"]);
    store.forget_searches().unwrap();
    assert!(store.recent_searches().unwrap().is_empty());
}

#[test]
fn the_sender_photos_question_is_taken_once() {
    let mut fixture = open();
    let first = fixture.store.take_sender_photos_question().unwrap();
    fixture
        .store
        .change_settings(|settings| settings.show_keys = true)
        .unwrap();
    let mut reopened = Store::open(&fixture.path, &common::key()).unwrap();
    let again = reopened.take_sender_photos_question().unwrap();
    assert_eq!((first, again), (true, false));
}
