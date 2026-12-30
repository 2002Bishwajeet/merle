//! Filing Inbox mail under categories (#175), from the engine's fake server into a real store.

mod common;

use std::time::{Duration, UNIX_EPOCH};

use common::{account, database, key, median_under, open};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    AccountId, Category, CategoryStore as _, Flags, ImapSession, Lacking, MAX_TAB_RULES, Mailbox, MailboxId,
    MailboxRole, MessageId, Settings, StoreMode, TabRefused, TabRule, Uid, file_lacking, header_fields,
    replay, sync_account,
};
use mail_store::{Error, Store, StoredMessage, TakenBy};

const ACCOUNT: AccountId = AccountId(1);

const LIST: &str = "List-Id: Rust users <users.lists.example>\r\n";
const CAMPAIGN: &str = "List-Unsubscribe: <https://shop.example/u/1>\r\nPrecedence: bulk\r\n";

/// What no rule tells: one kind for each of two categories.
const OFFER: &str = "Save on shoes this weekend only, shop the sale now, free shipping";
const THREAD: &str = "The parser panics in the release branch, a patch is attached, please review";

fn raw(id: &str, from: &str, headers: &str, text: &str) -> Vec<u8> {
    format!(
        "{headers}From: <{from}>\r\nTo: <alice1@example.com>\r\nSubject: Hello {id}\r\n\
         Message-ID: <{id}@example.org>\r\n\r\n{text}\r\n"
    )
    .into_bytes()
}

async fn session(server: &FakeServer) -> FakeSession {
    let mut session = server.session();
    session.login("ada", "secret").await.unwrap();
    session
}

async fn sync(server: &FakeServer, store: &mut Store) {
    let mut imap = session(server).await;
    let replayed = replay(&mut imap, store, ACCOUNT).await;
    assert_eq!((replayed.refused, replayed.stopped), (vec![], None));
    sync_account(&mut imap, store, ACCOUNT, |_| {}).await.unwrap();
}

/// Files all that is due, fetching what the store lacks for it.
async fn file(server: &FakeServer, store: &mut Store) {
    loop {
        let round = store.file_due(ACCOUNT, 100).unwrap();
        if round.filed == 0 && round.lacking.is_empty() {
            return;
        }
        let mut imap = session(server).await;
        file_lacking(&mut imap, store, round.lacking, &mut 0)
            .await
            .unwrap();
    }
}

fn mailbox(store: &Store, name: &str) -> (MailboxId, Mailbox) {
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    mailboxes.into_iter().find(|(_, m)| m.name == name).unwrap()
}

fn messages(store: &Store) -> Vec<StoredMessage> {
    let inbox = mailbox(store, "INBOX").0;
    let uids = store.uids(inbox).unwrap();
    uids.into_iter()
        .map(|uid| store.message_at(inbox, uid).unwrap().unwrap())
        .collect()
}

/// The category of each message in the Inbox, oldest first.
fn categories(store: &Store) -> Vec<Category> {
    messages(store)
        .into_iter()
        .map(|message| store.category(message.id).unwrap().unwrap())
        .collect()
}

fn newest(store: &Store) -> MessageId {
    messages(store).last().unwrap().id
}

/// Delivers a message, syncs and files it: its category.
async fn arrives(server: &FakeServer, store: &mut Store, raw: &[u8]) -> Category {
    server.deliver("INBOX", raw).unwrap();
    sync(server, store).await;
    file(server, store).await;
    *categories(store).last().unwrap()
}

/// A server and a store that synced with it once, so later mail is new to it.
async fn synced() -> (FakeServer, common::Fixture) {
    let server = FakeServer::new("ada", "secret");
    server
        .deliver("INBOX", &raw("first", "zoe@example.org", "", "Hi"))
        .unwrap();
    let mut fixture = open();
    sync(&server, &mut fixture.store).await;
    file(&server, &mut fixture.store).await;
    (server, fixture)
}

/// [`synced`], with five messages like `OFFER` moved to Promotions and five like `THREAD` to
/// Forums, and where they were.
async fn trained() -> (FakeServer, common::Fixture, Vec<Vec<mail_store::FormerCategory>>) {
    let (server, mut fixture) = synced().await;
    let mut moves = Vec::new();
    for (kind, text, category) in [
        ("offer", OFFER, Category::Promotions),
        ("thread", THREAD, Category::Forums),
    ] {
        for n in 0..5 {
            let mail = raw(&format!("{kind}{n}"), &format!("{kind}{n}@example.org"), "", text);
            arrives(&server, &mut fixture.store, &mail).await;
            let message = newest(&fixture.store);
            moves.push(fixture.store.move_to_category(&[message], category).unwrap());
        }
    }
    (server, fixture, moves)
}

#[tokio::test]
async fn every_new_message_gets_one_category_of_the_fixed_list() {
    let (server, mut fixture) = synced().await;
    let mails = [
        raw("a", "zoe@example.org", "", "Lunch?"),
        raw("b", "no-reply@bank.example", "", "Your balance"),
        raw("c", "news@shop.example", CAMPAIGN, "Sale"),
        raw("d", "hi@facebookmail.com", CAMPAIGN, "Ann replied"),
        raw("e", "ann@lists.example", LIST, "Async traits"),
    ];
    for mail in &mails {
        server.deliver("INBOX", mail).unwrap();
    }
    sync(&server, &mut fixture.store).await;
    let newest = messages(&fixture.store).last().unwrap().id;
    assert_eq!(fixture.store.filed_under(newest).unwrap(), None, "before filing");
    file(&server, &mut fixture.store).await;
    let inbox = [mailbox(&fixture.store, "INBOX").0];
    let listed = |category| fixture.store.threads_filed(&inbox, &[category]).unwrap().len();
    assert_eq!(
        (
            &categories(&fixture.store)[1..],
            Category::BUILT_IN
                .iter()
                .map(|&category| listed(category))
                .collect::<Vec<_>>(),
            fixture.store.threads_filed(&inbox, &Category::BUILT_IN).unwrap(),
            fixture
                .store
                .unread_uids_filed(inbox[0], Category::Promotions)
                .unwrap(),
        ),
        (
            &Category::BUILT_IN[..],
            vec![2, 1, 1, 1, 1],
            fixture.store.dated_threads_in(&inbox).unwrap(),
            vec![Uid::new(4).unwrap()],
        )
    );
}

#[tokio::test]
async fn the_store_keeps_that_a_message_is_encrypted() {
    let (server, mut fixture) = synced().await;
    for (id, kind) in [("a", "multipart/encrypted; boundary=b"), ("b", "text/plain")] {
        let mail = raw(id, "ann@example.org", &format!("Content-Type: {kind}\r\n"), "Hi");
        server.deliver("INBOX", &mail).unwrap();
    }
    sync(&server, &mut fixture.store).await;
    let marks: Vec<bool> = messages(&fixture.store)[1..]
        .iter()
        .map(|message| message.envelope.marks.encrypted)
        .collect();
    assert_eq!(marks, [true, false]);
}

#[tokio::test]
async fn a_thread_is_listed_under_the_category_of_its_newest_message() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let first = messages(store)[0].id;
    let dated = |id: &str, day: u32| {
        let headers = format!("Date: {day} Dec 2026 10:00:00 +0000\r\nReferences: <first@example.org>\r\n");
        raw(id, "no-reply@bank.example", &headers, "Hi")
    };
    arrives(&server, store, &dated("second", 2)).await;
    let inbox = [mailbox(store, "INBOX").0];
    let listed =
        |store: &Store, categories: &[Category]| store.threads_filed(&inbox, categories).unwrap().len();
    let before = [Category::Primary, Category::Updates].map(|category| listed(store, &[category]));
    store.move_to_category(&[first], Category::Social).unwrap();
    assert_eq!(
        (
            before,
            listed(store, &[Category::Social]),
            listed(store, &Category::BUILT_IN)
        ),
        ([0, 1], 0, 1)
    );
}

#[tokio::test]
async fn moving_mail_trains_the_model_and_moving_it_back_untrains_it() {
    let (server, mut fixture, moves) = trained().await;
    let store = &mut fixture.store;
    let offer = arrives(&server, store, &raw("new1", "new1@example.org", "", OFFER)).await;
    let thread = arrives(&server, store, &raw("new2", "new2@example.org", "", THREAD)).await;
    store.undo_category_move(&moves[0]).unwrap();
    let after = arrives(&server, store, &raw("new3", "new3@example.org", "", OFFER)).await;
    assert_eq!(
        (offer, thread, after),
        (Category::Promotions, Category::Forums, Category::Primary)
    );
}

#[tokio::test]
async fn moved_mail_stays_where_the_user_put_it() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    server
        .deliver("INBOX", &raw("a", "ann@lists.example", LIST, "Hi"))
        .unwrap();
    sync(&server, store).await;
    let message = newest(store);
    store.move_to_category(&[message], Category::Primary).unwrap();
    store.file(message, None).unwrap();
    file(&server, store).await;
    assert_eq!(store.category(message).unwrap(), Some(Category::Primary));
}

#[tokio::test]
async fn moved_mail_stays_put_when_the_server_renumbers_the_inbox() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let ruled = arrives(&server, store, &raw("a", "news@shop.example", CAMPAIGN, "Sale")).await;
    store
        .move_to_category(&[newest(store)], Category::Social)
        .unwrap();
    server.change_uid_validity("INBOX").unwrap();
    sync(&server, store).await;
    file(&server, store).await;
    assert_eq!(
        (ruled, categories(store)),
        (Category::Promotions, vec![Category::Primary, Category::Social])
    );
}

#[tokio::test]
async fn moved_mail_stays_put_when_another_client_takes_it_out_and_back() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let mail = raw("a", "news@shop.example", CAMPAIGN, "Sale");
    arrives(&server, store, &mail).await;
    let uid = messages(store)[1].uid.unwrap();
    store
        .move_to_category(&[newest(store)], Category::Social)
        .unwrap();
    server.expunge("INBOX", uid).unwrap();
    sync(&server, store).await;
    let gone = messages(store).len();
    assert_eq!(
        (gone, arrives(&server, store, &mail).await),
        (1, Category::Social)
    );
}

#[tokio::test]
async fn always_from_a_sender_wins_over_the_rules_until_it_is_taken_back() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let from_shop = |id: &str| raw(id, "News@Shop.example", CAMPAIGN, "Sale");
    let before = store
        .always_file("news@shop.example", Some(Category::Primary))
        .unwrap();
    let ruled = arrives(&server, store, &from_shop("a")).await;
    let set = store.always_file("NEWS@shop.example ", before).unwrap();
    let after = arrives(&server, store, &from_shop("b")).await;
    assert_eq!(
        (before, ruled, set, after),
        (
            None,
            Category::Primary,
            Some(Category::Primary),
            Category::Promotions
        )
    );
}

async fn server_keywords(server: &FakeServer, store: &mut Store) -> Vec<Vec<String>> {
    sync(server, store).await;
    let mut imap = session(server).await;
    imap.select("INBOX").await.unwrap();
    let uids: Vec<_> = messages(store).iter().filter_map(|message| message.uid).collect();
    let mut summaries = imap.fetch_summaries_of(&uids).await.unwrap();
    summaries.sort_by_key(|summary| summary.uid);
    summaries
        .into_iter()
        .map(|summary| summary.flags.keywords)
        .collect()
}

fn opt_in(store: &mut Store) {
    let mut settings = Settings::default();
    settings.categories.on_server = true;
    store.save_settings(&settings).unwrap();
}

#[tokio::test]
async fn categories_stay_off_the_server_until_the_user_opts_in() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    arrives(&server, store, &raw("a", "news@shop.example", CAMPAIGN, "Sale")).await;
    let message = messages(store)[0].id;
    store.move_to_category(&[message], Category::Social).unwrap();
    assert!(store.next_action(ACCOUNT).unwrap().is_none());
    assert!(server_keywords(&server, store).await.iter().all(Vec::is_empty));
}

#[tokio::test]
async fn opted_in_a_category_is_a_keyword_on_the_server() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    opt_in(store);
    arrives(&server, store, &raw("a", "news@shop.example", CAMPAIGN, "Sale")).await;
    let message = newest(store);
    let filed = server_keywords(&server, store).await;
    let former = store.move_to_category(&[message], Category::Social).unwrap();
    let moved = server_keywords(&server, store).await;
    store.undo_category_move(&former).unwrap();
    let undone = server_keywords(&server, store).await;
    let only = |keyword: &str| vec![vec![], vec![keyword.to_owned()]];
    assert_eq!(
        (filed, moved, undone),
        (only("$RM-Promotions"), only("$RM-Social"), only("$RM-Promotions"))
    );
}

#[tokio::test]
async fn opted_in_the_keyword_of_an_earlier_category_leaves_the_server() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    opt_in(store);
    server
        .deliver("INBOX", &raw("a", "news@shop.example", CAMPAIGN, "Sale"))
        .unwrap();
    let earlier = Flags {
        keywords: vec!["$rm-social".to_owned(), "work".to_owned()],
        ..Flags::default()
    };
    let mut other = session(&server).await;
    other.select("INBOX").await.unwrap();
    other
        .store_flags(&[Uid::new(2).unwrap()], StoreMode::Add, &earlier)
        .await
        .unwrap();
    sync(&server, store).await;
    file(&server, store).await;
    let kept = vec![vec![], vec!["work".to_owned(), "$RM-Promotions".to_owned()]];
    assert_eq!(server_keywords(&server, store).await, kept);
}

#[tokio::test]
async fn opted_in_a_server_without_keywords_is_told_nothing() {
    let server = FakeServer::new("ada", "secret");
    server.without_keywords();
    let mut store = open().store;
    opt_in(&mut store);
    sync(&server, &mut store).await;
    arrives(
        &server,
        &mut store,
        &raw("a", "news@shop.example", CAMPAIGN, "Sale"),
    )
    .await;
    assert!(store.next_action(ACCOUNT).unwrap().is_none());
}

#[tokio::test]
async fn filing_changes_nothing_but_the_category() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    server.add_mailbox("Spam", Some(MailboxRole::Junk));
    for (id, header) in [("a", LIST), ("b", CAMPAIGN), ("c", "")] {
        server
            .deliver("INBOX", &raw(id, "zoe@example.org", header, "Buy pills"))
            .unwrap();
    }
    sync(&server, store).await;
    for message in messages(store) {
        let mut imap = session(&server).await;
        engine::fetch_body(&mut imap, store, message.id).await.unwrap();
    }
    let state = |store: &Store| {
        let mailboxes: Vec<_> = store.mailboxes(ACCOUNT).unwrap();
        let copies: Vec<_> = mailboxes.iter().map(|&(id, _)| store.uids(id).unwrap()).collect();
        (
            messages(store),
            mailboxes,
            copies,
            store.settings().unwrap(),
            store.suggest("", 50).unwrap(),
            store.loads_remote_content("zoe@example.org").unwrap(),
            store.next_action(ACCOUNT).unwrap().is_none(),
        )
    };
    let before = state(store);
    file(&server, store).await;
    let moved: Vec<MessageId> = before.0.iter().map(|message| message.id).collect();
    store.move_to_category(&moved, Category::Primary).unwrap();
    store
        .always_file("zoe@example.org", Some(Category::Primary))
        .unwrap();
    assert_eq!(state(store), before);
}

#[tokio::test]
async fn a_category_move_can_be_undone() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    arrives(&server, store, &raw("a", "news@shop.example", CAMPAIGN, "Sale")).await;
    let all: Vec<MessageId> = messages(store).iter().map(|message| message.id).collect();
    let first = store.move_to_category(&all, Category::Social).unwrap();
    let second = store.move_to_category(&all, Category::Forums).unwrap();
    let mut seen = vec![categories(store)];
    for former in [&second, &first] {
        store.undo_category_move(former).unwrap();
        seen.push(categories(store));
    }
    assert_eq!(
        seen,
        [
            vec![Category::Forums; 2],
            vec![Category::Social; 2],
            vec![Category::Primary, Category::Promotions]
        ]
    );
}

#[tokio::test]
async fn a_move_undone_before_the_mail_was_filed_leaves_it_to_be_filed() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    server
        .deliver("INBOX", &raw("a", "news@shop.example", CAMPAIGN, "Sale"))
        .unwrap();
    sync(&server, store).await;
    let former = store
        .move_to_category(&[newest(store)], Category::Social)
        .unwrap();
    store.undo_category_move(&former).unwrap();
    let undone = categories(store);
    file(&server, store).await;
    assert_eq!(
        (undone, categories(store)),
        (
            vec![Category::Primary; 2],
            vec![Category::Primary, Category::Promotions]
        )
    );
}

#[tokio::test]
async fn mail_that_names_a_category_is_filed_as_if_it_did_not() {
    let (server, mut fixture, _) = trained().await;
    let store = &mut fixture.store;
    for (kind, (headers, text)) in [
        ("", OFFER),
        ("", THREAD),
        (CAMPAIGN, "Sale"),
        (LIST, "Hi"),
        ("", "Hi"),
    ]
    .into_iter()
    .enumerate()
    {
        let honest = raw(&format!("h{kind}"), "sam@example.org", headers, text);
        let honest = arrives(&server, store, &honest).await;
        for name in Category::BUILT_IN.map(Category::label) {
            let headers =
                format!("X-Category: {name}\r\nX-Gmail-Labels: {name}\r\nKeywords: $RM-{name}\r\n{headers}");
            let text = format!("Category: {name}\r\n{text}\r\n$RM-{name} {name} {name}");
            let named = raw(&format!("n{kind}{name}"), "sam@example.org", &headers, &text);
            assert_eq!(arrives(&server, store, &named).await, honest, "{name}: {text}");
        }
    }
}

#[tokio::test]
async fn older_mail_is_filed_in_batches() {
    let server = FakeServer::new("ada", "secret");
    for n in 0..25 {
        let mail = raw(&n.to_string(), "ann@lists.example", LIST, "Hi");
        server.deliver("INBOX", &mail).unwrap();
    }
    let mut store = open().store;
    sync(&server, &mut store).await;
    let mut batches = Vec::new();
    loop {
        let batch = store.file_due(ACCOUNT, 10).unwrap();
        assert_eq!(batch.lacking, []);
        if batch.filed == 0 {
            break;
        }
        let waiting = categories(&store)
            .iter()
            .take_while(|&&category| category == Category::Primary)
            .count();
        batches.push((batch.filed, waiting));
    }
    assert_eq!(batches, [(10, 15), (10, 5), (5, 0)], "the newest first");
}

#[tokio::test]
async fn only_new_mail_has_its_body_fetched_to_tell_its_category() {
    let (server, mut fixture) = synced().await;
    let old = fixture
        .store
        .message(messages(&fixture.store)[0].id)
        .unwrap()
        .unwrap();
    server
        .deliver("INBOX", &raw("a", "ann@example.org", "", "Hi"))
        .unwrap();
    sync(&server, &mut fixture.store).await;
    let round = fixture.store.file_due(ACCOUNT, 10).unwrap();
    assert_eq!(
        (old.body_fetched, round.lacking),
        (false, vec![Lacking::Body(newest(&fixture.store))])
    );
}

#[tokio::test]
async fn mail_outside_the_inbox_is_not_sorted() {
    let server = FakeServer::new("ada", "secret");
    server.add_mailbox("Lists", None);
    server
        .deliver("Lists", &raw("a", "ann@lists.example", LIST, "Hi"))
        .unwrap();
    let mut store = open().store;
    sync(&server, &mut store).await;
    assert_eq!(store.file_due(ACCOUNT, 10).unwrap(), engine::Filed::default());
}

#[test]
fn categories_survive_reopening_the_store() {
    let mut fixture = open();
    let store = &mut fixture.store;
    let message = store
        .add_messages(fixture.inbox, &[common::message(1, "Hello")])
        .unwrap()[0];
    store.move_to_category(&[message], Category::Social).unwrap();
    drop(fixture.store);
    let store = Store::open(&fixture.path, &key()).unwrap();
    assert_eq!(store.category(message).unwrap(), Some(Category::Social));
}

/// The rules leave these messages to a trained model, which reads some 300 words of each.
#[test]
fn perf_filing_a_message_takes_under_2_ms() {
    const BATCH: u32 = 20;
    let mut fixture = open();
    let store = &mut fixture.store;
    store.save_account(&account(1)).unwrap();
    let words: Vec<String> = (0..3000).map(|n| format!("word{n}")).collect();
    let text = |n: u32| -> String {
        let from = usize::try_from(n).unwrap() * 7 % 2700;
        words[from..from + 300].join(" ")
    };
    let add = |store: &mut Store, n: u32| {
        let message = common::message(n, &format!("Hello {n}"));
        let id = store.add_messages(fixture.inbox, &[message]).unwrap()[0];
        let body = raw(&n.to_string(), "bob@example.com", "", &text(n));
        store.save_body(id, &body).unwrap();
        id
    };
    for n in 1..=100 {
        let id = add(store, n);
        let category = Category::BUILT_IN[usize::try_from(n).unwrap() % 5];
        store.move_to_category(&[id], category).unwrap();
    }
    for n in 101..=100 + 11 * BATCH {
        add(store, n);
    }
    let batch = usize::try_from(BATCH).unwrap();
    store.file_due(ACCOUNT, batch).unwrap();
    let typical = median_under("filing 20 messages", Duration::from_millis(2) * BATCH, || {
        assert_eq!(store.file_due(ACCOUNT, batch).unwrap().filed, batch);
    });
    println!("median {:?} per message", typical / BATCH);
}

#[test]
fn header_marks_survive_the_store() {
    let mut fixture = open();
    let mut message = common::message(1, "Hello");
    let fields = format!("{CAMPAIGN}Feedback-ID: 1:2:3:shop");
    message.envelope.marks = engine::HeaderMarks::of(&header_fields(fields.as_bytes()));
    let id = fixture
        .store
        .add_messages(fixture.inbox, &[message.clone()])
        .unwrap()[0];
    let stored = fixture.store.message(id).unwrap().unwrap();
    assert_eq!(stored.envelope.marks, message.envelope.marks);
}

fn subject(words: &str) -> TabRule {
    TabRule::Subject(words.into())
}

fn from(address: &str) -> TabRule {
    TabRule::From(address.into())
}

/// A tab with `rules`, right under Primary.
fn tab(store: &mut Store, name: &str, rules: &[TabRule]) -> Category {
    let tab = store.add_tab(name).unwrap();
    store.set_tab_rules(tab, rules).unwrap();
    tab
}

#[tokio::test]
async fn mail_two_tabs_would_take_goes_to_the_upper_one_and_follows_a_new_order() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = tab(store, "Choir", &[subject("rehearsal")]);
    let bank = tab(store, "Bank", &[from("bank.example")]);
    let mail = raw("rehearsal", "no-reply@bank.example", "", "At eight");
    let mut seen = vec![arrives(&server, store, &mail).await];
    for (moved, place) in [(choir, 1), (choir, 3), (bank, 3)] {
        store.move_tab(moved, place).unwrap();
        file(&server, store).await;
        seen.push(categories(store)[1]);
    }
    let order = store.settings().unwrap().categories.shown();
    assert_eq!(
        (seen, &order[..4]),
        (
            vec![bank, choir, bank, Category::Updates],
            &[Category::Primary, Category::Updates, choir, bank][..]
        )
    );
}

#[tokio::test]
async fn a_rule_takes_mail_from_someone_the_user_wrote_to() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let sent = Mailbox {
        name: "Sent".into(),
        role: Some(MailboxRole::Sent),
        ..mailbox(store, "INBOX").1
    };
    let sent = store.save_mailbox(ACCOUNT, &sent).unwrap();
    let mut written = common::message(1, "Hello");
    written.envelope.to = vec![common::address("theo@example.org")];
    store.add_messages(sent, &[written]).unwrap();
    let family = tab(store, "Family", &[from("theo@example.org")]);
    let theirs = arrives(&server, store, &raw("a", "theo@example.org", "", "Hi")).await;
    assert_eq!(theirs, family);
}

/// A message with a date of its own: storing one looks through all mail of its subject and date for the
/// one before it, which takes minutes for tens of thousands without a date.
fn dated(uid: u32, subject: &str) -> engine::MessageSummary {
    let mut message = common::message(uid, subject);
    message.envelope.date = Some(UNIX_EPOCH + Duration::from_secs(uid.into()));
    message
}

#[test]
fn a_changed_rule_files_20000_messages_again_in_steps_and_leaves_the_moved_ones() {
    const STEP: usize = 1000;
    let mut fixture = open();
    let mail: Vec<_> = (1..=20_000)
        .map(|n| {
            let mut message = dated(n, if n % 2 == 0 { "Rehearsal" } else { "Lunch" });
            message.flags.seen = true;
            message
        })
        .collect();
    let ids = fixture.store.add_messages(fixture.inbox, &mail).unwrap();
    let steps = |store: &mut Store| -> Vec<usize> {
        std::iter::repeat_with(|| store.file_due(ACCOUNT, STEP).unwrap())
            .inspect(|step| assert_eq!(step.lacking, []))
            .map(|step| step.filed)
            .take_while(|&filed| filed > 0)
            .collect()
    };
    let database = database(&fixture);
    let filed_under = |category: Category| -> usize {
        let count = "SELECT count(*) FROM messages WHERE category = ?1";
        database
            .query_row(count, [category.key()], |row| row.get(0))
            .unwrap()
    };
    database
        .execute("UPDATE messages SET category_due = 0", [])
        .unwrap();
    let store = &mut fixture.store;
    store.move_to_category(&ids[..100], Category::Social).unwrap();

    let choir = tab(store, "Choir", &[subject("rehearsal")]);
    let untouched = filed_under(choir);
    let newest = store.file_due(ACCOUNT, STEP).unwrap().filed;
    let after_one = (filed_under(choir), store.category(ids[19_999]).unwrap());
    let rest = steps(store);
    let taken = (filed_under(choir), filed_under(Category::Social));

    assert_eq!(untouched, 0, "the change itself files nothing");
    assert_eq!((newest, after_one), (STEP, (STEP / 2, Some(choir))));
    assert_eq!(rest.iter().sum::<usize>(), 19_000 - 100);
    assert!(rest.iter().all(|&filed| filed <= STEP));
    assert_eq!(taken, (9_950, 100));
}

#[tokio::test]
async fn a_rule_changed_while_the_inbox_is_filed_again_starts_it_over() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    for id in ["choir", "band"] {
        arrives(&server, store, &raw(id, "zoe@example.org", "", "Hi")).await;
    }
    let music = tab(store, "Music", &[subject("choir")]);
    store.file_due(ACCOUNT, 1).unwrap();
    store.set_tab_rules(music, &[subject("band")]).unwrap();
    file(&server, store).await;
    assert_eq!(categories(store), [Category::Primary, Category::Primary, music]);
}

/// The rows of `table`, one that holds what the user's own tabs have.
fn rows(fixture: &common::Fixture, table: &str) -> usize {
    database(fixture)
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))
        .unwrap()
}

#[tokio::test]
async fn a_deleted_tab_gives_its_mail_back_and_forgets_its_rules_and_lessons() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = tab(store, "Choir", &[TabRule::List("users@lists.example".into())]);
    let list = arrives(&server, store, &raw("a", "ann@lists.example", LIST, "Hi")).await;
    store.always_file("zoe@example.org", Some(choir)).unwrap();
    let always = arrives(&server, store, &raw("b", "zoe@example.org", "", "Hi")).await;
    arrives(&server, store, &raw("c", "news@shop.example", CAMPAIGN, "Sale")).await;
    let former = store.move_to_category(&[newest(store)], choir).unwrap();
    store.file_due(ACCOUNT, 10).unwrap();
    let again = store.move_to_category(&[newest(store)], choir).unwrap();
    let learned = rows(&fixture, "category_words");

    let store = &mut fixture.store;
    store.delete_tab(choir).unwrap();
    let inbox = [mailbox(store, "INBOX").0];
    let listed = store.threads_filed(&inbox, &Category::BUILT_IN).unwrap().len();
    file(&server, store).await;
    let after = categories(store);
    let refused = store.move_to_category(&[newest(store)], choir);
    let always_after = store.always_file("zoe@example.org", None).unwrap();
    store.undo_category_move(&again).unwrap();
    file(&server, store).await;
    let undone = categories(store);

    assert_eq!((list, always, former.len()), (choir, choir, 1));
    assert!(learned > 0);
    assert_eq!(listed, 4, "no message is out of sight before it is filed again");
    assert_eq!(
        after,
        [
            Category::Primary,
            Category::Forums,
            Category::Primary,
            Category::Promotions
        ]
    );
    assert_eq!(refused.err(), Some(Error::Tab(TabRefused::Deleted)));
    assert_eq!((always_after, undone), (None, after));
    for table in [
        "category_rules",
        "category_words",
        "category_marks",
        "category_senders",
    ] {
        assert_eq!(rows(&fixture, table), 0, "{table}");
    }
}

#[tokio::test]
async fn a_deleted_tab_comes_back_with_its_rules_its_mail_and_what_was_moved_there() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let rules = [TabRule::List("users@lists.example".into()), subject("rehearsal")];
    let choir = tab(store, "Choir", &rules);
    store.move_tab(choir, 2).unwrap();
    store
        .change_settings(|settings| settings.categories.learn(choir, false))
        .unwrap();
    store.always_file("theo@example.org", Some(choir)).unwrap();
    for (id, sender, headers) in [
        ("a", "ann@lists.example", LIST),
        ("b", "theo@example.org", ""),
        ("c", "news@shop.example", CAMPAIGN),
        ("d", "news@shop.example", CAMPAIGN),
    ] {
        arrives(&server, store, &raw(id, sender, headers, "Sale")).await;
    }
    let all: Vec<_> = messages(store).iter().map(|message| message.id).collect();
    store.move_to_category(&all[3..], choir).unwrap();
    let before = (store.settings().unwrap().categories, categories(store));

    let deleted = store.delete_tab(choir).unwrap();
    file(&server, store).await;
    let without = categories(store);
    store.move_to_category(&all[4..], Category::Social).unwrap();
    arrives(&server, store, &raw("rehearsal", "zoe@example.org", "", "Hi")).await;
    store.restore_tab(&deleted).unwrap();
    let restored = (store.settings().unwrap().categories, categories(store));
    file(&server, store).await;
    let after = categories(store);

    assert_eq!(before.1[1..], [choir; 4]);
    assert!(!without.contains(&choir));
    assert_eq!(restored.0, before.0);
    assert_eq!(
        restored.1[1..4],
        [choir; 3],
        "at once, and not only once it is filed again"
    );
    assert_eq!(after[1..], [choir, choir, choir, Category::Social, choir]);
    assert_eq!(store.tab_rules(choir).unwrap(), rules);
    assert_eq!(store.always_file("theo@example.org", None).unwrap(), Some(choir));
}

#[tokio::test]
async fn a_deleted_tab_does_not_come_back_once_its_name_is_taken() {
    let mut store = open().store;
    let choir = store.add_tab("Choir").unwrap();
    let deleted = store.delete_tab(choir).unwrap();
    let other = store.add_tab("choir").unwrap();
    let refused = store.restore_tab(&deleted).unwrap_err();
    assert_eq!(refused, Error::Tab(TabRefused::NameUsed("choir".into())));
    assert_eq!(store.settings().unwrap().categories.shown()[1], other);
}

#[test]
fn a_deleted_tab_with_the_english_name_of_a_built_in_one_comes_back() {
    let mut store = open().store;
    let tab = store.add_tab("Choir").unwrap();
    // As the app keeps it while the built-in tab shows its name in another language.
    store
        .change_settings(|settings| {
            let tabs = &mut settings.categories.tabs;
            tabs.iter_mut().find(|own| own.category == tab).unwrap().name = "Updates".into();
        })
        .unwrap();
    let before = store.settings().unwrap().categories;
    let deleted = store.delete_tab(tab).unwrap();
    store.restore_tab(&deleted).unwrap();
    assert_eq!(store.settings().unwrap().categories, before);
}

#[test]
fn a_tab_named_tab_is_deleted_and_comes_back() {
    let mut store = open().store;
    let tab = store.add_tab("Tab").unwrap();
    store.change_settings(|_| {}).unwrap();
    let before = store.settings().unwrap().categories;
    let deleted = store.delete_tab(tab).unwrap();
    let without = store.settings().unwrap().categories;
    store.restore_tab(&deleted).unwrap();
    assert!(!without.shown().contains(&tab));
    assert_eq!(store.settings().unwrap().categories, before);
}

#[test]
fn a_built_in_tab_is_not_deleted_and_primary_stays_first() {
    let mut store = open().store;
    let choir = store.add_tab("Choir").unwrap();
    let refused = [
        store.delete_tab(Category::Forums).map(drop),
        store.set_tab_rules(Category::Forums, &[subject("hi")]),
        store.move_tab(Category::Primary, 2),
        store.move_tab(choir, 0),
    ];
    assert_eq!(
        refused.map(Result::unwrap_err),
        [
            TabRefused::BuiltIn,
            TabRefused::BuiltIn,
            TabRefused::PrimaryIsFirst,
            TabRefused::PrimaryIsFirst
        ]
        .map(Error::Tab)
    );
}

#[test]
fn an_empty_or_used_name_and_a_201st_rule_are_refused_with_a_reason() {
    let mut store = open().store;
    let choir = store.add_tab(" Chor Übung ").unwrap();
    let names = ["  ", "CHOR übung", "updates"].map(|name| store.add_tab(name).unwrap_err().to_string());
    assert_eq!(
        names,
        [
            "A tab needs a name.",
            "There is a tab called Chor Übung already.",
            "There is a tab called Updates already."
        ]
    );

    let people = |n: usize| -> Vec<TabRule> { (0..n).map(|n| from(&format!("p{n}@example.org"))).collect() };
    store.set_tab_rules(choir, &people(MAX_TAB_RULES - 1)).unwrap();
    let family = tab(&mut store, "Family", &people(1));
    let refused = store.set_tab_rules(family, &people(2)).unwrap_err();
    assert_eq!(refused.to_string(), "All tabs together can have 200 rules.");
    assert_eq!(
        store.tab_rules(family).unwrap(),
        people(1),
        "the old rules are kept"
    );
    let nothing = store.set_tab_rules(family, &[subject("?")]).unwrap_err();
    assert_eq!(nothing.to_string(), "No message can be found by \"?\".");
}

#[tokio::test]
async fn an_own_tab_writes_no_keyword_to_the_server_and_a_built_in_one_does() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    opt_in(store);
    arrives(
        &server,
        store,
        &raw("rehearsal", "news@shop.example", CAMPAIGN, "Sale"),
    )
    .await;
    let built_in = server_keywords(&server, store).await;
    let choir = tab(store, "Choir", &[subject("rehearsal")]);
    file(&server, store).await;
    let caught = server_keywords(&server, store).await;
    let all: Vec<_> = messages(store).iter().map(|message| message.id).collect();
    store.move_to_category(&all, choir).unwrap();
    let moved = server_keywords(&server, store).await;
    let none = vec![Vec::<String>::new(); 2];
    assert_eq!(
        (built_in, caught, moved),
        (
            vec![vec![], vec!["$RM-Promotions".to_owned()]],
            none.clone(),
            none
        )
    );
}

#[tokio::test]
async fn the_rule_that_caught_a_message_can_be_asked_for() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    for (id, sender, headers) in [
        ("rehearsal", "zoe@example.org", ""),
        ("b", "ann@lists.example", LIST),
        ("c", "ann@mail.choir.example", ""),
        ("d", "no-reply@bank.example", ""),
        ("rehearsal-moved", "zoe@example.org", ""),
    ] {
        arrives(&server, store, &raw(id, sender, headers, "Hi")).await;
    }
    store
        .move_to_category(&[newest(store)], Category::Social)
        .unwrap();
    let list = TabRule::List("users.lists.example".into());
    let rules = [from("choir.example"), subject("rehearsal"), list.clone()];
    let choir = tab(store, "Choir", &rules);
    let bank = tab(store, "Bank", &[from("bank.example")]);
    store.move_tab(bank, 3).unwrap();
    let caught: Vec<_> = messages(store)
        .iter()
        .map(|message| store.caught_by(message.id).unwrap())
        .collect();
    assert_eq!(
        caught,
        [
            None,
            Some((choir, subject("rehearsal"))),
            Some((choir, list)),
            Some((choir, from("choir.example"))),
            None,
            None
        ]
    );
}

/// What `tab` with `rules` would list of the Inbox: each thread's subject, and what took it.
fn previewed(store: &Store, tab: Category, rules: &[TabRule]) -> Vec<(String, Option<TakenBy>)> {
    let inbox = mailbox(store, "INBOX").0;
    let preview = store.preview_tab(tab, rules, &[inbox], || true).unwrap().unwrap();
    let listed = preview.threads.iter().map(|(thread, _)| {
        let row = store.thread_rows(thread.0, &[thread.1]).unwrap().remove(0);
        (row.subject.unwrap(), preview.caught.get(thread).cloned())
    });
    listed.collect()
}

#[tokio::test]
async fn a_tab_lists_what_its_rules_would_take_and_the_rule_that_caught_it() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    for (id, sender, headers) in [
        ("rehearsal", "zoe@example.org", ""),
        ("list", "ann@lists.example", LIST),
        ("domain", "ann@mail.choir.example", ""),
        ("other", "no-reply@bank.example", ""),
        ("rehearsal away", "zoe@example.org", ""),
        ("moved here", "no-reply@bank.example", ""),
    ] {
        arrives(&server, store, &raw(id, sender, headers, "Hi")).await;
    }
    let choir = tab(store, "Choir", &[subject("other")]);
    file(&server, store).await;
    let all: Vec<_> = messages(store).iter().map(|message| message.id).collect();
    store.move_to_category(&all[5..6], Category::Social).unwrap();
    store.move_to_category(&all[6..], choir).unwrap();

    let list = TabRule::List("users@lists.example".into());
    let rules = [from("@Choir.example"), subject("Rehearsal"), list, from(" ")];
    let caught = |rule| {
        Some(TakenBy {
            tab: choir,
            rule: Some(rule),
        })
    };
    let filed = store.filed_counts(&[mailbox(store, "INBOX").0]).unwrap();

    assert_eq!(
        previewed(store, choir, &rules),
        [
            ("Hello moved here".to_owned(), None),
            ("Hello domain".to_owned(), caught(from("choir.example"))),
            (
                "Hello list".to_owned(),
                caught(TabRule::List("users@lists.example".into()))
            ),
            ("Hello rehearsal".to_owned(), caught(subject("Rehearsal"))),
        ]
    );
    assert_eq!(store.tab_rules(choir).unwrap(), [subject("other")]);
    assert_eq!((filed[&choir], filed[&Category::Social]), (2, 1));
    let stopped = store.preview_tab(choir, &rules, &[mailbox(store, "INBOX").0], || false);
    assert_eq!(stopped.unwrap(), None);
}

#[tokio::test]
async fn what_an_upper_tab_takes_first_is_listed_with_that_tabs_rule() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    for (id, sender, headers) in [
        ("rehearsal", "zoe@example.org", ""),
        ("rehearsal bus", "zoe@example.org", ""),
        ("rehearsal list", "ann@lists.example", LIST),
    ] {
        arrives(&server, store, &raw(id, sender, headers, "Hi")).await;
    }
    let choir = tab(store, "Choir", &[]);
    tab(store, "Bus", &[subject("bus")]);
    let bus = store.settings().unwrap().categories.tabs[1].category;
    store.move_tab(choir, 6).unwrap();
    let rules = [subject("rehearsal")];
    let took = |tab, rule| Some(TakenBy { tab, rule });
    assert_eq!(
        previewed(store, choir, &rules),
        [
            ("Hello rehearsal list".to_owned(), took(Category::Forums, None)),
            ("Hello rehearsal bus".to_owned(), took(bus, Some(subject("bus")))),
            (
                "Hello rehearsal".to_owned(),
                took(choir, Some(subject("rehearsal")))
            ),
        ]
    );
}

/// The body of an order goes by its markup, which only Updates looks at.
#[tokio::test]
async fn an_order_goes_to_updates_when_that_stands_above_the_previewed_tab() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let order = "<script type=\"application/ld+json\">{\"@type\":\"Order\"}</script>";
    arrives(&server, store, &raw("lunch", "zoe@example.org", "", "Hi")).await;
    let html = "Content-Type: text/html\r\n";
    arrives(&server, store, &raw("shoes", "zoe@shop.example", html, order)).await;
    let choir = store.add_tab("Choir").unwrap();
    let rules = [subject("hello")];
    let taken_by = |store: &Store| {
        let listed = previewed(store, choir, &rules).into_iter();
        listed
            .map(|(_, taken)| taken.map(|taken| taken.tab))
            .collect::<Vec<_>>()
    };
    let above = taken_by(store);
    store.move_tab(choir, 5).unwrap();
    let loaded = mail_store::bodies_loaded();
    let below = taken_by(store);
    let loaded = mail_store::bodies_loaded() - loaded;
    assert_eq!(above, [Some(choir); 3]);
    assert_eq!(below, [Some(Category::Updates), Some(choir), Some(choir)]);
    assert_eq!(loaded, 1, "only what is filed under Updates may be an order");
}

/// An Inbox of 20,000 messages with bodies, and a tab. 400 have "rehearsal" in the subject, 4,800 "at".
fn large_inbox() -> (common::Fixture, Category) {
    let mut fixture = open();
    let mail: Vec<_> = (1..=20_000)
        .map(|n| match n % 50 {
            0 => dated(n, "Rehearsal tonight"),
            _ if n % 4 == 0 => dated(n, "Lunch at noon"),
            _ => dated(n, "Lunch tomorrow"),
        })
        .collect();
    fixture.store.add_messages(fixture.inbox, &mail).unwrap();
    let first = messages(&fixture.store)[0].id;
    fixture
        .store
        .save_body(first, &raw("a", "bob@example.com", "", &"word ".repeat(2000)))
        .unwrap();
    database(&fixture)
        .execute_batch(
            "INSERT INTO bodies (message_id, raw, complete)
                 SELECT m.id, b.raw, 1 FROM messages m JOIN bodies b WHERE m.id != b.message_id;
             UPDATE messages SET body_fetched = 1, header_marks = 0, list_id = '', category_due = 0;",
        )
        .unwrap();
    let choir = fixture.store.add_tab("Choir").unwrap();
    (fixture, choir)
}

#[test]
fn perf_a_tab_over_20000_messages_is_previewed_in_under_300_ms() {
    let (fixture, choir) = large_inbox();
    let rules = [subject("rehearsal"), from("choir.example")];
    let preview = || {
        let store = &fixture.store;
        store
            .preview_tab(choir, &rules, &[fixture.inbox], || true)
            .unwrap()
    };
    assert_eq!(preview().unwrap().threads.len(), 400);
    median_under("preview", Duration::from_millis(300), preview);
}

#[test]
fn perf_the_last_tab_with_a_broad_rule_is_previewed_in_under_300_ms() {
    let (mut fixture, choir) = large_inbox();
    fixture.store.move_tab(choir, 5).unwrap();
    let rules = [subject("at")];
    let preview = || {
        let store = &fixture.store;
        store
            .preview_tab(choir, &rules, &[fixture.inbox], || true)
            .unwrap()
    };
    assert_eq!(preview().unwrap().threads.len(), 4_800);
    median_under("preview", Duration::from_millis(300), preview);
}

/// A mail of a kind no rule knows: of [`OFFER`] or of [`THREAD`].
fn of_kind(id: &str, text: &str) -> Vec<u8> {
    raw(id, &format!("{id}@example.net"), "", text)
}

/// Delivers `count` mails like `text` and moves each to `category`: the messages.
async fn teach(
    server: &FakeServer,
    store: &mut Store,
    (kind, text, category): (&str, &str, Category),
    count: usize,
) -> Vec<MessageId> {
    let mut moved = Vec::with_capacity(count);
    for n in 0..count {
        arrives(server, store, &of_kind(&format!("{kind}{n}"), text)).await;
        moved.push(newest(store));
        store.move_to_category(&moved[n..], category).unwrap();
    }
    store.file_due(ACCOUNT, 0).unwrap();
    moved
}

/// In how many messages the model saw each word, by tab.
fn learned(fixture: &common::Fixture) -> Vec<(Category, String, u32)> {
    database(fixture)
        .prepare(
            "SELECT coalesce(built_in, 'own-' || id), token, seen FROM category_words JOIN category_tabs ON id = tab
             WHERE seen > 0 ORDER BY tab, token",
        )
        .unwrap()
        .query_map([], |row| {
            let key: String = row.get(0)?;
            Ok((Category::from_key(&key).unwrap(), row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// How many messages the model learned from for `category`.
fn lessons(fixture: &common::Fixture, category: Category) -> u32 {
    let learned = learned(fixture);
    let mut messages = learned
        .iter()
        .filter(|(tab, word, _)| *tab == category && word.is_empty());
    messages.next().map_or(0, |&(_, _, seen)| seen)
}

#[tokio::test]
async fn ten_messages_moved_to_an_own_tab_bring_it_the_eleventh_and_no_unlike_one() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    teach(&server, store, ("offer", OFFER, Category::Promotions), 5).await;
    teach(&server, store, ("thread", THREAD, choir), 10).await;
    let mut filed = Vec::new();
    for (id, text) in [("a", THREAD), ("b", OFFER), ("c", "Lunch at noon with Zoe?")] {
        filed.push(arrives(&server, store, &of_kind(id, text)).await);
    }
    assert_eq!(filed, [choir, Category::Promotions, Category::Primary]);
}

#[tokio::test]
async fn a_tab_that_does_not_learn_neither_counts_nor_takes_mail_by_the_model() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    teach(&server, store, ("offer", OFFER, Category::Promotions), 5).await;
    teach(&server, store, ("thread", THREAD, choir), 5).await;
    let taken = arrives(&server, store, &of_kind("a", THREAD)).await;
    store
        .change_settings(|settings| settings.categories.learn(choir, false))
        .unwrap();
    let before = learned(&fixture);
    let store = &mut fixture.store;
    let moved = teach(&server, store, ("more", THREAD, choir), 5).await;
    let left = arrives(&server, store, &of_kind("b", THREAD)).await;
    let stays = store.category(moved[0]).unwrap();
    assert_eq!((taken, left, stays), (choir, Category::Primary, Some(choir)));
    assert_eq!(learned(&fixture), before);
}

#[tokio::test]
async fn the_rules_of_every_tab_come_before_the_model() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let bank = tab(store, "Bank", &[subject("statement")]);
    let choir = store.add_tab("Choir").unwrap();
    teach(&server, store, ("offer", OFFER, Category::Promotions), 5).await;
    teach(&server, store, ("thread", THREAD, choir), 10).await;
    let model = arrives(&server, store, &of_kind("a", THREAD)).await;
    let own_rule = arrives(&server, store, &of_kind("statement", THREAD)).await;
    let built_in_rule = arrives(&server, store, &raw("b", "ann@lists.example", LIST, THREAD)).await;
    assert_eq!(
        (model, own_rule, built_in_rule),
        (choir, bank, Category::Forums),
        "the tab that learned is above both"
    );
}

#[tokio::test]
async fn moving_mail_away_undoing_a_move_and_deleting_the_tab_take_back_what_was_learned() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    let band = store.add_tab("Band").unwrap();
    let mail = teach(&server, store, ("thread", THREAD, choir), 2).await;
    let of_two = learned(&fixture);

    let store = &mut fixture.store;
    let former = store.move_to_category(&mail[1..], band).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    let away = [choir, band].map(|tab| lessons(&fixture, tab));

    fixture.store.undo_category_move(&former).unwrap();
    fixture.store.file_due(ACCOUNT, 0).unwrap();
    let undone = learned(&fixture);

    fixture.store.delete_tab(choir).unwrap();
    fixture.store.file_due(ACCOUNT, 0).unwrap();
    assert_eq!(lessons(&fixture, choir), 0);
    assert_eq!(away, [1, 1]);
    assert_eq!(undone, of_two);
    assert_eq!(learned(&fixture), []);
}

#[tokio::test]
async fn a_tab_learns_from_the_last_50_messages_moved_there() {
    let (server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    let first = teach(&server, store, ("offer", OFFER, choir), 1).await[0];
    let mail: Vec<_> = (100..200).map(|uid| common::message(uid, "Rehearsal")).collect();
    let inbox = mailbox(store, "INBOX").0;
    let ids = store.add_messages(inbox, &mail).unwrap();
    store.move_to_category(&ids[..49], choir).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    let seen = |fixture: &common::Fixture| {
        let offers = learned(fixture)
            .into_iter()
            .filter(|(_, word, _)| word == "shoes");
        let offers: Vec<_> = offers.map(|(tab, _, seen)| (tab, seen)).collect();
        (offers, [choir, Category::Social].map(|tab| lessons(fixture, tab)))
    };
    let full = seen(&fixture);

    let store = &mut fixture.store;
    store.move_to_category(&ids[49..], choir).unwrap();
    store.move_to_category(&[first], Category::Social).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    assert_eq!(full, (vec![(choir, 1)], [50, 0]));
    assert_eq!(
        seen(&fixture),
        (vec![(Category::Social, 1)], [50, 1]),
        "a lesson pushed out as its message moves away is taken back once"
    );
}

#[tokio::test]
async fn lessons_pushed_out_come_back_when_the_later_ones_are_taken_back() {
    let (_server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    let mail: Vec<_> = (100..210)
        .map(|uid| common::message(uid, &format!("Rehearsal{uid}")))
        .collect();
    let inbox = mailbox(store, "INBOX").0;
    let ids = store.add_messages(inbox, &mail).unwrap();
    let (first, later) = ids.split_at(50);
    store.move_to_category(first, choir).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    let of_first = learned(&fixture);

    let store = &mut fixture.store;
    let former = store.move_to_category(later, choir).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    let of_later = learned(&fixture);
    assert_ne!(of_later, of_first);

    let store = &mut fixture.store;
    store.undo_category_move(&former).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    assert_eq!(learned(&fixture), of_first);
}

#[tokio::test]
async fn mail_moved_all_at_once_fills_the_room_its_newest_leave() {
    let (_server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    let mail: Vec<_> = (100..220).map(|uid| common::message(uid, "Rehearsal")).collect();
    let inbox = mailbox(store, "INBOX").0;
    let ids = store.add_messages(inbox, &mail).unwrap();
    store.move_to_category(&ids, choir).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    store.move_to_category(&ids[70..], Category::Social).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    let counts = |fixture: &common::Fixture| [choir, Category::Social].map(|tab| lessons(fixture, tab));
    let refilled = counts(&fixture);

    let store = &mut fixture.store;
    store
        .change_settings(|settings| settings.categories.learn(choir, false))
        .unwrap();
    store.move_to_category(&ids[20..70], Category::Social).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    assert_eq!(refilled, [50, 50]);
    assert_eq!(
        counts(&fixture),
        [0, 50],
        "a tab that no longer learns stays as it is"
    );
}

#[tokio::test]
async fn mail_moved_while_a_tab_did_not_learn_is_never_learned_from() {
    let (_server, mut fixture) = synced().await;
    let store = &mut fixture.store;
    let choir = store.add_tab("Choir").unwrap();
    let mail: Vec<_> = (100..104).map(|uid| common::message(uid, "Rehearsal")).collect();
    let inbox = mailbox(store, "INBOX").0;
    let ids = store.add_messages(inbox, &mail).unwrap();
    store.move_to_category(&ids[..1], Category::Social).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    for (learn, moved) in [(false, &ids[..2]), (true, &ids[2..])] {
        store
            .change_settings(|settings| settings.categories.learn(choir, learn))
            .unwrap();
        store.move_to_category(moved, choir).unwrap();
        store.file_due(ACCOUNT, 0).unwrap();
    }
    store.move_to_category(&ids[3..], Category::Social).unwrap();
    store.file_due(ACCOUNT, 0).unwrap();
    assert_eq!(lessons(&fixture, choir), 1);
}

/// Mails of 250 words each, the common ones in most of them. Only the newest of each round have a
/// body, more than the model reads: parsing 50,000 would take the test a minute.
#[test]
fn ten_tabs_and_50_000_moved_messages_add_less_than_5_mb() {
    const ROUND: usize = 25_000;
    let mut fixture = open();
    let mut random = 7_u32;
    let mut text = |tab: usize| -> String {
        let mut words = String::new();
        for _ in 0..250 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let rank = (f64::from(random) / f64::from(u32::MAX)).powi(3) * 20_000.0;
            let tab = if rank < 500.0 { 0 } else { tab };
            words.push_str(&format!("w{}{tab} ", rank.floor()));
        }
        words
    };
    let mail: Vec<_> = (1..=50_000).map(|n| dated(n, "Hello")).collect();
    let store = &mut fixture.store;
    let ids = store.add_messages(fixture.inbox, &mail).unwrap();
    for round in ids.chunks(ROUND) {
        for (n, &id) in round.iter().enumerate().skip(ROUND - 1_000) {
            let body = raw(&id.0.to_string(), "bob@example.com", "", &text(n % 10));
            store.save_body(id, &body).unwrap();
        }
    }
    let tabs: Vec<_> = (0..10)
        .map(|n| store.add_tab(&format!("Tab {n}")).unwrap())
        .collect();
    let database = database(&fixture);
    let size = || -> i64 {
        let bytes = "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size";
        database.query_row(bytes, [], |row| row.get(0)).unwrap()
    };
    let before = size();
    for round in ids.chunks(ROUND) {
        for (n, &tab) in tabs.iter().enumerate() {
            let moved: Vec<_> = round.iter().skip(n).step_by(10).copied().collect();
            fixture.store.move_to_category(&moved, tab).unwrap();
        }
        fixture.store.file_due(ACCOUNT, 0).unwrap();
    }
    let grown = size() - before;
    assert_eq!(lessons(&fixture, tabs[9]), 50);
    assert!(grown < 5_000_000, "{grown} bytes");
}
