mod common;

use std::time::{Duration, SystemTime};

use common::{database, open};
use engine::AccountId;
use mail_store::{ClientAction, Store};

fn action(name: &str, days_ago: u64) -> ClientAction {
    ClientAction {
        at: SystemTime::now() - Duration::from_secs(days_ago * 24 * 60 * 60),
        action: name.into(),
        account: Some(AccountId(1)),
        mailbox: None,
        grant: None,
        outcome: "ok".into(),
        source: "cli".into(),
        count: 1,
    }
}

fn logged(store: &Store) -> Vec<String> {
    let log = store.client_log(9).unwrap();
    log.into_iter().map(|line| line.action).collect()
}

#[test]
fn a_logged_action_can_not_be_changed_or_deleted_within_a_year() {
    let mut fixture = open();
    for (name, days) in [("old", 366), ("new", 364)] {
        fixture.store.log_client_action(&action(name, days)).unwrap();
    }
    let database = database(&fixture);
    let run = |sql: &str| database.execute(sql, []).is_ok();
    assert_eq!(
        [
            run("UPDATE client_log SET outcome = 'failed'"),
            run("DELETE FROM client_log WHERE action = 'new'"),
            run("DELETE FROM client_log WHERE action = 'old'"),
        ],
        [false, false, true]
    );
    assert_eq!(logged(&fixture.store), ["new"]);
}

#[test]
fn actions_older_than_a_year_are_forgotten_and_newer_ones_kept() {
    let mut store = open().store;
    for (name, days) in [("old", 366), ("new", 364)] {
        store.log_client_action(&action(name, days)).unwrap();
    }
    assert_eq!(store.forget_old_client_actions().unwrap(), 1);
    assert_eq!(logged(&store), ["new"]);
}

#[test]
fn the_id_of_a_removed_account_is_not_given_to_another() {
    let mut store = open().store;
    let account = store.accounts().unwrap().remove(0);
    let second = store.add_account(&account).unwrap();
    store
        .log_client_action(&ClientAction {
            account: Some(second),
            ..action("account.add", 0)
        })
        .unwrap();
    store.remove_account(second).unwrap();
    let third = store.add_account(&account).unwrap();
    assert_eq!(
        (second.0 + 1, store.accounts().unwrap().pop().unwrap().id),
        (third.0, third)
    );
}
