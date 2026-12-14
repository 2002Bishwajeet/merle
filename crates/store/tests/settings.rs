mod common;

use common::{account, message, open};
use engine::{
    Accent, AccountId, Action, Agents, Appearance, Density, Mailbox, MailboxAccess, Messages, Settings,
    SyncState, Uid, UidValidity,
};
use mail_store::Store;

fn changed() -> Settings {
    Settings {
        appearance: Appearance::Dark,
        density: Density::Compact,
        accent: Accent::Green,
        auto_encrypt: false,
        agents: Agents {
            enabled: true,
            send_with_approval: true,
            hidden_accounts: vec![AccountId(2)],
            decrypt_accounts: vec![AccountId(1)],
            mailboxes: vec![MailboxAccess {
                account: AccountId(1),
                mailbox: "Spam".into(),
                visible: true,
            }],
        },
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
fn saving_settings_again_replaces_them() {
    let mut fixture = open();
    fixture.store.save_account(&account(2)).unwrap();
    fixture.store.save_settings(&changed()).unwrap();
    fixture.store.save_settings(&Settings::default()).unwrap();
    assert_eq!(fixture.store.settings().unwrap(), Settings::default());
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
    fixture.store.save_settings(&changed()).unwrap();
    fixture.store.remove_account(AccountId(1)).unwrap();
    let accounts: Vec<AccountId> = fixture.store.accounts().unwrap().iter().map(|a| a.id).collect();
    let agents = fixture.store.settings().unwrap().agents;
    assert_eq!(
        (
            accounts,
            fixture.store.mailboxes(AccountId(1)).unwrap().len(),
            agents.decrypt_accounts,
            agents.mailboxes,
            agents.hidden_accounts
        ),
        (vec![AccountId(2)], 0, vec![], vec![], vec![AccountId(2)])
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
