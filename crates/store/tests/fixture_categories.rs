//! Filing mail under categories (#175) against the local Stalwart fixture (scripts/fixture/),
//! through `imap::Session` into a real store.

mod common;

use common::open;
use engine::{
    AccountId, Category, CategoryStore as _, Flags, ImapSession, MailboxRole, Uid, UidRange, file_lacking,
    replay, sync_account,
};
use fixture::ALICE;
use imap::Session;
use mail_store::Store;

const ACCOUNT: AccountId = AccountId(1);

async fn login() -> Session {
    let mut session = Session::connect(fixture::HOST, fixture::IMAPS_PORT, fixture::tls_config())
        .await
        .unwrap();
    session.login(ALICE.email, ALICE.password).await.unwrap();
    session
}

async fn sync(imap: &mut Session, store: &mut Store) {
    let replayed = replay(imap, store, ACCOUNT).await;
    assert_eq!((replayed.refused, replayed.stopped), (vec![], None));
    sync_account(imap, store, ACCOUNT, |_| {}).await.unwrap();
}

async fn file(imap: &mut Session, store: &mut Store) {
    loop {
        let round = store.file_due(ACCOUNT, 100).unwrap();
        if round.filed == 0 && round.lacking.is_empty() {
            return;
        }
        file_lacking(imap, store, round.lacking, &mut 0).await.unwrap();
    }
}

/// The category keywords the server holds, by Message-ID, for the mail of this test. Their case
/// means nothing (RFC 9051, section 2.3.2), and Stalwart keeps none.
async fn on_server() -> Vec<(String, Vec<String>)> {
    let mut session = login().await;
    session.select("INBOX").await.unwrap();
    let all = UidRange::new(Uid::new(1).unwrap(), Uid::new(u32::MAX).unwrap()).unwrap();
    let summaries = session.fetch_summaries(all).await.unwrap();
    summaries
        .into_iter()
        .filter_map(|message| {
            let id = message.envelope.message_id?.trim_matches(['<', '>']).to_owned();
            let mut keywords = message.flags.keywords;
            keywords.retain(|keyword| keyword.to_lowercase().starts_with("$rm-"));
            Some((
                id,
                keywords.iter().map(|keyword| keyword.to_lowercase()).collect(),
            ))
        })
        .filter(|(id, _)| id.ends_with("@categories.test"))
        .collect()
}

#[tokio::test]
async fn new_mail_is_filed_by_the_headers_and_markup_the_server_holds() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let mut store = open().store;
    let mut imap = login().await;
    sync(&mut imap, &mut store).await;
    file(&mut imap, &mut store).await;
    let mut settings = store.settings().unwrap();
    settings.categories.on_server = true;
    store.save_settings(&settings).unwrap();
    let campaign = "List-Unsubscribe: <https://shop.example/u/1>\r\nFeedback-ID: 1:2:3:shop\r\n";
    let html = "MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n";
    let order = "<p>Thank you</p><script type=\"application/ld+json\">{\"@type\":\"Order\"}</script>";
    let mails = [
        ("primary", String::new(), "Lunch?"),
        ("updates", format!("{campaign}{html}"), order),
        ("promotions", campaign.to_owned(), "Winter sale"),
        (
            "forums",
            "List-Id: <users.lists.example>\r\n".to_owned(),
            "A patch",
        ),
    ];
    for (id, headers, text) in &mails {
        let raw = format!(
            "{headers}From: <{id}@categories.test>\r\nTo: <{}>\r\nSubject: Hello\r\n\
             Message-ID: <{id}@categories.test>\r\n\r\n{text}\r\n",
            ALICE.email
        );
        imap.append("INBOX", raw.as_bytes(), &Flags::default())
            .await
            .unwrap();
    }
    sync(&mut imap, &mut store).await;
    file(&mut imap, &mut store).await;
    sync(&mut imap, &mut store).await;
    let mailboxes = store.mailboxes(ACCOUNT).unwrap();
    let (inbox, _) = mailboxes
        .into_iter()
        .find(|(_, m)| m.role == Some(MailboxRole::Inbox))
        .unwrap();
    let uids = store.uids(inbox).unwrap();
    let filed: Vec<Category> = uids[uids.len() - mails.len()..]
        .iter()
        .map(|&uid| store.message_at(inbox, uid).unwrap().unwrap().id)
        .map(|message| store.category(message).unwrap().unwrap())
        .collect();
    let keyword = |id: &str, keywords: &[&str]| {
        let keywords = keywords.iter().map(|&keyword| keyword.to_owned()).collect();
        (format!("{id}@categories.test"), keywords)
    };
    assert_eq!(
        (filed, on_server().await),
        (
            vec![
                Category::Primary,
                Category::Updates,
                Category::Promotions,
                Category::Forums
            ],
            vec![
                keyword("primary", &[]),
                keyword("updates", &["$rm-updates"]),
                keyword("promotions", &["$rm-promotions"]),
                keyword("forums", &["$rm-forums"]),
            ]
        )
    );
}
