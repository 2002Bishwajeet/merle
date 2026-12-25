mod common;

use std::time::{Duration, UNIX_EPOCH};

use common::{Fixture, account, key, open};
use engine::AccountId;
use mail_store::Store;

const ACCOUNT: AccountId = AccountId(1);

#[test]
fn an_account_keeps_its_photo_and_start_of_trouble_when_it_is_saved_again() {
    let Fixture {
        mut store,
        path,
        dir: _dir,
        ..
    } = open();
    let since = UNIX_EPOCH + Duration::from_secs(1_796_925_600);
    store.set_account_photo(ACCOUNT, Some(b"png")).unwrap();
    store.set_failing_since(ACCOUNT, Some(since)).unwrap();
    store.save_account(&account(1)).unwrap();
    drop(store);
    let mut store = Store::open(&path, &key()).unwrap();
    let kept = (
        store.account_photo(ACCOUNT).unwrap(),
        store.failing_since(ACCOUNT).unwrap(),
    );
    store.set_account_photo(ACCOUNT, None).unwrap();
    store.set_failing_since(ACCOUNT, None).unwrap();
    let cleared = (
        store.account_photo(ACCOUNT).unwrap(),
        store.failing_since(ACCOUNT).unwrap(),
    );
    assert_eq!(
        (kept, cleared),
        ((Some(b"png".to_vec()), Some(since)), (None, None))
    );
}

#[test]
fn a_refused_sign_in_is_forgotten_once_the_account_works() {
    let mut store = open().store;
    let since = |seconds| Some(UNIX_EPOCH + Duration::from_secs(seconds));
    let mut refused = vec![store.login_refused(ACCOUNT).unwrap()];
    store.set_failing_since(ACCOUNT, since(1)).unwrap();
    store.set_login_refused(ACCOUNT).unwrap();
    for failing in [since(2), None, since(3)] {
        store.save_account(&account(1)).unwrap();
        refused.push(store.login_refused(ACCOUNT).unwrap());
        store.set_failing_since(ACCOUNT, failing).unwrap();
    }
    refused.push(store.login_refused(ACCOUNT).unwrap());
    assert_eq!(refused, [false, true, true, false, false]);
}

#[test]
fn a_removed_account_leaves_no_photo_to_the_next_with_its_number() {
    let mut store = open().store;
    store.set_account_photo(ACCOUNT, Some(b"png")).unwrap();
    store.remove_account(ACCOUNT).unwrap();
    let removed = store.account_photo(ACCOUNT).unwrap();
    store.save_account(&account(1)).unwrap();
    assert_eq!((removed, store.account_photo(ACCOUNT).unwrap()), (None, None));
}
