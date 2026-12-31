use engine::{Account, AccountId, Identities, Identity, Listed, Protocol, Uid};
use mail_store::Store;

use super::{handed_over, synced_with};
use crate::account::{NotKept, label, remove_identity, rename, replace, save_identity, set_default_identity};

const LUNCH: &[u8] = b"From: grace@example.org\r\nSubject: Lunch\r\n\r\nAt one?\r\n";

fn sending_as(email: &str) -> Identity {
    Identity {
        name: None,
        email: email.into(),
        reply_to: None,
        signature: String::new(),
    }
}

fn account() -> Account {
    let (_directory, _profile, store, _submission) = handed_over();
    store.accounts().unwrap().remove(0)
}

fn addresses(account: &Account) -> Vec<String> {
    let all = account.identities.all().into_iter();
    all.map(|identity| identity.email).collect()
}

#[test]
fn a_new_name_goes_on_the_mail_and_the_address_stays_in_the_lists() {
    let mut account = account();
    account.name = Some("Work".into());
    rename(&mut account, "  Ada King ");
    let named = account.identities.default_identity().name;
    rename(&mut account, " ");
    let unnamed = account.identities.default_identity().name;
    assert_eq!(
        (named.as_deref(), unnamed, label(&account).as_str()),
        (Some("Ada King"), None, "demo1@example.org")
    );
}

#[test]
fn an_address_is_kept_once_and_the_last_one_stays() {
    let mut account = account();
    let refused = [
        save_identity(&mut account, None, sending_as("nobody")),
        save_identity(&mut account, None, sending_as("Demo1@example.org")),
        set_default_identity(&mut account, "ada@example.org"),
        remove_identity(&mut account, "demo1@example.org"),
    ]
    .map(|kept| kept.unwrap_err().to_string());
    assert_eq!(
        refused,
        [
            "Enter an email address, such as name@example.org.",
            "The account already sends from Demo1@example.org.",
            "The account no longer sends from ada@example.org.",
            "An account needs an address to send from.",
        ]
    );
    save_identity(&mut account, None, sending_as("ada@example.org")).unwrap();
    let taken = save_identity(
        &mut account,
        Some("ada@example.org"),
        sending_as("demo1@example.org"),
    );
    assert!(matches!(taken, Err(NotKept::AlreadySends(_))), "{taken:?}");
    save_identity(
        &mut account,
        Some("ada@example.org"),
        sending_as("king@example.org"),
    )
    .unwrap();
    set_default_identity(&mut account, "king@example.org").unwrap();
    remove_identity(&mut account, "demo1@example.org").unwrap();
    assert_eq!(addresses(&account), ["king@example.org"]);
}

/// How many folders `store` still has of its account once `change` was made to it.
fn left_after(store: &mut Store, change: impl FnOnce(&mut Account)) -> usize {
    let before = store.accounts().unwrap().remove(0);
    let mut account = before.clone();
    change(&mut account);
    replace(store, &before, &mut account).unwrap();
    assert_eq!(store.accounts().unwrap(), [account]);
    store.mailboxes(before.id).unwrap().len()
}

#[test]
fn mail_from_the_server_is_forgotten_only_with_another_login() {
    let (_directory, _profile, mut store, _server, _message) = synced_with(LUNCH);
    let had = store.mailboxes(AccountId(1)).unwrap().len();
    let another_port = left_after(&mut store, |account| account.port = 1993);
    let another_user = left_after(&mut store, |account| account.username = "grace".into());
    assert!(had > 0);
    assert_eq!((another_port, another_user), (had, 0));
}

#[test]
fn a_maildrop_of_another_user_is_downloaded_from_the_start_and_keeps_the_mail_here() {
    let (_directory, _profile, mut store, _submission) = handed_over();
    let mut account = store.accounts().unwrap().remove(0);
    account.id = AccountId(2);
    account.protocol = Protocol::Pop3 {
        delete_after_days: None,
    };
    store.save_account(&account).unwrap();
    let listed = Listed {
        number: 1,
        uidl: "lunch".into(),
        size: 100,
    };
    store.save_download(account.id, &listed, LUNCH).unwrap();
    let known = |store: &Store| store.downloads(AccountId(2)).unwrap().len();
    let mut moved = Account {
        host: "pop.example.net".into(),
        ..account.clone()
    };
    replace(&mut store, &account, &mut moved).unwrap();
    let another_host = known(&store);
    let before = moved.clone();
    moved.username = "grace".into();
    replace(&mut store, &before, &mut moved).unwrap();
    let mailboxes = store.mailboxes(AccountId(2)).unwrap();
    let is_here = |&(id, _): &(_, _)| store.message_at(id, Uid::new(1).unwrap()).unwrap().is_some();
    let here = mailboxes.iter().any(is_here);
    assert_eq!((another_host, known(&store), here), (1, 0, true));
}

#[test]
fn an_account_added_again_keeps_who_it_sends_as_from_its_new_address() {
    let (_directory, _profile, mut store, _submission) = handed_over();
    let mut before = store.accounts().unwrap().remove(0);
    before.name = Some("Work".into());
    save_identity(&mut before, None, sending_as("ada@example.org")).unwrap();
    store.save_account(&before).unwrap();
    let mut again = Account {
        id: AccountId(9),
        name: None,
        identities: Identities::new(sending_as("king@example.org")),
        ..before.clone()
    };
    replace(&mut store, &before, &mut again).unwrap();
    assert_eq!(
        (again.id, label(&again).as_str(), addresses(&again)),
        (
            AccountId(1),
            "Work",
            vec!["king@example.org".to_owned(), "ada@example.org".to_owned()]
        )
    );
    assert_eq!(
        again.identities.default_identity().name.as_deref(),
        Some("Ada Lovelace")
    );
}
