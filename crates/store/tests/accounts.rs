mod common;

use std::time::{Duration, UNIX_EPOCH};

use common::{Fixture, account, key, open};
use engine::AccountId;
use mail_store::{GravatarAnswer, Store};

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
fn what_gravatar_answered_is_kept_when_the_account_is_saved_again_and_goes_with_it() {
    let Fixture {
        mut store,
        path,
        dir: _dir,
        ..
    } = open();
    let answered = |png: Option<&[u8]>| GravatarAnswer {
        address: "ada@example.org".into(),
        png: png.map(<[u8]>::to_vec),
    };
    let mut kept = vec![store.gravatar_answer(ACCOUNT).unwrap()];
    for png in [Some(&b"png"[..]), None] {
        store.set_gravatar_answer(ACCOUNT, &answered(png)).unwrap();
        store.save_account(&account(1)).unwrap();
        drop(store);
        store = Store::open(&path, &key()).unwrap();
        kept.push(store.gravatar_answer(ACCOUNT).unwrap());
    }
    store.remove_account(ACCOUNT).unwrap();
    store.save_account(&account(1)).unwrap();
    kept.push(store.gravatar_answer(ACCOUNT).unwrap());
    assert_eq!(
        kept,
        [None, Some(answered(Some(b"png"))), Some(answered(None)), None]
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

#[test]
fn googles_photo_never_takes_the_place_of_a_chosen_or_removed_one() {
    let mut store = open().store;
    let kept = |store: &mut Store, png: &[u8], instead| {
        let kept = store.set_google_photo(ACCOUNT, png, instead).unwrap();
        let chosen = store.photo_is_chosen(ACCOUNT).unwrap();
        (
            kept,
            store.account_photo(ACCOUNT).unwrap().unwrap_or_default(),
            chosen,
        )
    };
    let first = kept(&mut store, b"google", false);
    let newer = kept(&mut store, b"newer", false);
    store.set_account_photo(ACCOUNT, Some(b"chosen")).unwrap();
    let chosen = kept(&mut store, b"google", false);
    store.set_account_photo(ACCOUNT, None).unwrap();
    let removed = kept(&mut store, b"google", false);
    let wanted = kept(&mut store, b"google", true);
    assert_eq!(
        [first, newer, chosen, removed, wanted],
        [
            (true, b"google".to_vec(), false),
            (true, b"newer".to_vec(), false),
            (false, b"chosen".to_vec(), true),
            (false, Vec::new(), true),
            (true, b"google".to_vec(), false),
        ]
    );
}

#[test]
fn googles_photo_is_due_again_a_day_after_it_was_asked_for() {
    const HOUR: Duration = Duration::from_secs(60 * 60);
    let mut store = open().store;
    let asked = UNIX_EPOCH + Duration::from_secs(1_796_925_600);
    let due = |store: &Store, hours: u32| store.google_photo_is_due(ACCOUNT, asked + HOUR * hours).unwrap();
    let never_asked = (due(&store, 48), store.may_ask_google(ACCOUNT).unwrap());
    store.set_google_asked(ACCOUNT, Some(asked)).unwrap();
    let once_asked = (
        [0, 23, 24].map(|hours| due(&store, hours)),
        store.may_ask_google(ACCOUNT).unwrap(),
    );
    store.set_account_photo(ACCOUNT, None).unwrap();
    let removed = due(&store, 48);
    store.set_google_photo(ACCOUNT, b"google", true).unwrap();
    store.set_google_asked(ACCOUNT, None).unwrap();
    let refused = (due(&store, 48), store.may_ask_google(ACCOUNT).unwrap());
    assert_eq!(
        (never_asked, once_asked, removed, refused),
        (
            (false, false),
            ([false, false, true], true),
            false,
            (false, false)
        )
    );
}
