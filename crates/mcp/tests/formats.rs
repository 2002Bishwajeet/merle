//! Formatted mail from agents (#417): a Markdown body or a small HTML subset, sanitised, sent as
//! multipart/alternative with a plain-text part, over an in-memory pipe against a temporary
//! store and a fake IMAP server.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use common::{call, connect, failed, sending_is_off, text, writing_tools};
use engine::testing::{FakeServer, FakeSession};
use engine::{
    Account, AccountId, Address, Connect, Envelope, Flags, Identities, Identity, ImapSession, LocalDraft,
    Mailbox, MailboxRole, MessageId, MessageSummary, Protocol, TlsMode, Uid,
};
use mail_mcp::MailServer;
use mail_mime::{Draft, MAX_AGENT_HTML_BYTES, build_message, parse, part_content};
use mail_store::{Key, Store};
use serde_json::{Value, json};
use tempfile::TempDir;

const KEY: [u8; 32] = [0x42; 32];
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR chart";

#[derive(Clone)]
struct Fake(FakeServer);

impl Connect for Fake {
    type Session = FakeSession;

    async fn connect(&self, _: &Account) -> engine::Result<FakeSession> {
        let mut session = self.0.session();
        session.login("ada", "secret").await?;
        Ok(session)
    }
}

fn identity() -> Identity {
    Identity {
        name: Some("Ada".into()),
        email: "ada@example.com".into(),
        reply_to: None,
        signature: String::new(),
    }
}

fn address(email: &str) -> Address {
    Address {
        name: None,
        email: email.into(),
    }
}

fn account() -> Account {
    Account {
        id: AccountId(1),
        name: None,
        protocol: Protocol::Imap,
        host: "imap.example.com".into(),
        port: 993,
        tls: TlsMode::Implicit,
        username: "ada".into(),
        smtp: engine::SmtpServer::named_like("imap.example.com", "ada"),
        identities: Identities::new(identity()),
        oauth: None,
    }
}

/// Bob's HTML question, which the agent answers.
fn bobs_question() -> Vec<u8> {
    let draft = Draft {
        to: vec![address("ada@example.com")],
        subject: "Lunch".into(),
        text: "Lunch on **Friday**?".into(),
        rich: true,
        ..Draft::new(&Identity {
            name: Some("Bob".into()),
            email: "bob@example.com".into(),
            reply_to: None,
            signature: String::new(),
        })
    };
    build_message(&draft)
}

struct Setup {
    _dir: TempDir,
    path: PathBuf,
    imap: FakeServer,
    /// Message 1 in the inbox: Bob's question, with its body stored.
    question: MessageId,
}

fn setup() -> Setup {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("mail.db");
    let mut store = Store::open(&path, &Key::from_bytes(KEY)).unwrap();
    store.save_account(&account()).unwrap();
    let inbox = Mailbox {
        name: "INBOX".into(),
        delimiter: Some('/'),
        role: Some(MailboxRole::Inbox),
        spare_role: None,
        sync: None,
    };
    let inbox = store.save_mailbox(AccountId(1), &inbox).unwrap();
    let summary = MessageSummary {
        uid: Uid::new(1).unwrap(),
        flags: Flags::default(),
        envelope: Envelope {
            from: vec![address("bob@example.com")],
            to: vec![address("ada@example.com")],
            subject: Some("Lunch".into()),
            message_id: Some("1@example.com".into()),
            ..Envelope::default()
        },
        modseq: None,
    };
    let question = store.add_messages(inbox, &[summary]).unwrap()[0];
    store.save_body(question, &bobs_question()).unwrap();
    let mut settings = store.settings().unwrap();
    settings.agents.enabled = true;
    settings
        .agents
        .set_access(AccountId(1), engine::AgentAccess::Send);
    settings.agents.allow_recipient("bob@example.com", true);
    store.save_settings(&settings).unwrap();
    let imap = FakeServer::new("ada", "secret");
    imap.add_mailbox("Drafts", Some(MailboxRole::Drafts));
    Setup {
        _dir: dir,
        path,
        imap,
        question,
    }
}

impl Setup {
    fn store(&self) -> Store {
        Store::open(&self.path, &Key::from_bytes(KEY)).unwrap()
    }

    fn server(&self) -> MailServer<Fake> {
        MailServer::new(self.store(), Fake(self.imap.clone()))
    }

    /// What the Drafts mailbox holds once the store's outbox is replayed, as the app does.
    async fn drafts(&self) -> Vec<Vec<u8>> {
        let mut session = Fake(self.imap.clone()).connect(&account()).await.unwrap();
        engine::replay(&mut session, &mut self.store(), AccountId(1)).await;
        session.select("Drafts").await.unwrap();
        let mut drafts = Vec::new();
        for uid in session.list_uids().await.unwrap() {
            drafts.push(session.fetch_body_chunk(uid, 0, u32::MAX).await.unwrap());
        }
        drafts
    }

    /// The one draft in Drafts after `args` go to create_draft.
    async fn drafted(&self, args: Value) -> Vec<u8> {
        let created = call(&connect(self.server()).await, "create_draft", args).await;
        assert!(!failed(&created), "{}", text(&created));
        let mut drafts = self.drafts().await;
        assert_eq!(drafts.len(), 1);
        drafts.remove(0)
    }
}

fn lunch(fields: Value) -> Value {
    let Value::Object(mut args) = fields else {
        panic!("fields must be an object");
    };
    args.insert("to".into(), json!(["bob@example.com"]));
    args.insert("subject".into(), json!("Lunch"));
    Value::Object(args)
}

fn chart(content_id: Option<&str>) -> Value {
    json!({
        "filename": "chart.png",
        "content_type": "image/png",
        "data_base64": base64::engine::general_purpose::STANDARD.encode(PNG),
        "content_id": content_id,
    })
}

/// The HTML and plain-text parts of `raw`, with LF line ends.
fn parts(raw: &[u8]) -> (String, String) {
    let parsed = parse(raw);
    let lf = |part: Option<String>| part.unwrap_or_default().replace("\r\n", "\n");
    (lf(parsed.html), lf(parsed.text))
}

/// Waits for a send to ask about, as the app's approval card does, and approves it.
async fn approve(setup: &Setup) -> LocalDraft {
    loop {
        let pending = setup.store().pending_agent_send().unwrap();
        if let Some((send, draft)) = pending {
            setup.store().decide_agent_send(send.id, true).unwrap();
            return draft;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_markdown_draft_goes_out_as_html_with_a_plain_text_part() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(
            json!({"body": "Noon at **Luigi's**?\n\n- pasta\n- pizza", "format": "markdown"}),
        ))
        .await;
    let (html, plain) = parts(&raw);
    assert_eq!(
        (
            String::from_utf8_lossy(&raw).contains("multipart/alternative"),
            html.contains(
                "<p>Noon at <strong>Luigi's</strong>?</p>\n<ul>\n<li>pasta</li>\n<li>pizza</li>\n</ul>"
            ),
            plain.trim_end(),
        ),
        (true, true, "Noon at Luigi's?\n* pasta\n* pizza")
    );
}

#[tokio::test]
async fn a_text_draft_stays_plain() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(json!({"body": "Noon at **Luigi's**?"})))
        .await;
    let (html, plain) = parts(&raw);
    assert_eq!((html, plain.trim_end()), (String::new(), "Noon at **Luigi's**?"));
}

#[tokio::test]
async fn an_html_draft_has_a_plain_text_part_from_the_same_html() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(
            json!({"html": "<h2>Plan</h2><p>Noon at <b>Luigi's</b>.</p><ul><li>pasta</li></ul>"}),
        ))
        .await;
    let (_, plain) = parts(&raw);
    assert_eq!(
        (
            plain.contains("Plan"),
            plain.contains("Noon at Luigi's."),
            plain.contains("pasta"),
            plain.contains('<'),
        ),
        (true, true, true, false)
    );
}

#[tokio::test]
async fn an_html_draft_drops_the_xss_corpus() {
    let setup = setup();
    let given = "<p onclick=\"alert(1)\">Hi</p><script>alert(2)</script>\
                 <img src=\"https://tracker.test/pixel.gif\" width=\"1\" height=\"1\">\
                 <iframe src=\"https://tracker.test/frame\"></iframe>\
                 <form action=\"https://tracker.test/steal\"><input name=\"password\"></form>\
                 <a href=\"javascript:alert(3)\">click</a>\
                 <p style=\"position:fixed;background:url(https://tracker.test/bg)\">x</p>";
    let raw = setup.drafted(lunch(json!({"html": given}))).await;
    let (html, _) = parts(&raw);
    let lower = html.to_ascii_lowercase();
    let found: Vec<&str> = [
        "onclick",
        "<script",
        "alert(2)",
        "tracker.test",
        "<iframe",
        "<form",
        "<input",
        "javascript:",
        "position",
    ]
    .into_iter()
    .filter(|bad| lower.contains(bad))
    .collect();
    assert_eq!(found, Vec::<&str>::new(), "{html}");
}

#[tokio::test]
async fn a_markdown_link_shows_its_address() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(
            json!({"body": "See [the menu](https://luigi.test/menu).", "format": "markdown"}),
        ))
        .await;
    let (html, plain) = parts(&raw);
    assert_eq!(
        (
            html.contains("<a href=\"https://luigi.test/menu\">the menu</a> (https://luigi.test/menu)"),
            plain.trim_end()
        ),
        (true, "See [the menu] (https://luigi.test/menu).")
    );
}

#[tokio::test]
async fn a_markdown_draft_has_no_word_in_its_text_that_its_html_leaves_out() {
    let setup = setup();
    let body = "[Thanks](https://x:999999/SECRET), see <https://y:999999/HIDDEN> and \
                ![chart](https://z.test/PIXEL)\n\n- [a](mailto:bob@example.com?body=NOTE)\n- `b`";
    let raw = setup
        .drafted(lunch(json!({"body": body, "format": "markdown"})))
        .await;
    let (html, plain) = parts(&raw);
    let shown = mail_mime::written_text(&html);
    let words = |text: &str| -> Vec<String> { text.split_whitespace().map(str::to_owned).collect() };
    assert_eq!(
        (words(&plain), plain.contains("SECRET"), plain.contains("Thanks")),
        (words(&shown), false, true)
    );
}

#[tokio::test]
async fn a_body_that_names_an_image_the_draft_does_not_carry_is_refused() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let created = call(&client, "create_draft", lunch(json!({"body": "Hi"}))).await;
    let id: Value = serde_json::from_str(text(&created)).unwrap();
    let html = "<p>Hi</p><img src=\"cid:the code is swordfish\">";
    let refused = [
        call(&client, "create_draft", lunch(json!({"html": html}))).await,
        call(
            &client,
            "create_draft",
            lunch(json!({"body": "Hi ![](cid:swordfish)", "format": "markdown"})),
        )
        .await,
        call(
            &client,
            "revise_draft",
            json!({"draft": id["draft"], "html": html}),
        )
        .await,
    ];
    assert_eq!(
        refused
            .iter()
            .map(|reply| failed(reply) && text(reply).starts_with("The body shows an image cid:"))
            .collect::<Vec<_>>(),
        [true; 3]
    );
}

#[tokio::test]
async fn a_reply_quotes_the_original_in_both_parts() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(
            json!({"body": "Yes, **noon**.", "format": "markdown", "in_reply_to": setup.question.0}),
        ))
        .await;
    let (html, plain) = parts(&raw);
    assert_eq!(
        (
            html.starts_with("<html><body><p>Yes, <strong>noon</strong>.</p>"),
            html.contains("<blockquote type=\"cite\"><p>Lunch on <strong>Friday</strong>?</p>"),
            plain.starts_with("Yes, noon.\n"),
            plain.contains("\n> Lunch on Friday?"),
        ),
        (true, true, true, true),
        "{html}\n{plain}"
    );
}

#[tokio::test]
async fn body_and_html_together_are_refused() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let both = call(
        &client,
        "create_draft",
        lunch(json!({"body": "Hi", "html": "<p>Hi</p>"})),
    )
    .await;
    let neither = call(&client, "create_draft", lunch(json!({}))).await;
    assert_eq!(
        (failed(&both), text(&both), failed(&neither), text(&neither)),
        (true, "Give body or html, not both.", true, "Give body or html.")
    );
}

#[tokio::test]
async fn revise_draft_changes_the_format() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let created = call(&client, "create_draft", lunch(json!({"body": "Noon?"}))).await;
    let id: Value = serde_json::from_str(text(&created)).unwrap();
    let revised = call(
        &client,
        "revise_draft",
        json!({"draft": id["draft"], "body": "*Noon*?", "format": "markdown"}),
    )
    .await;
    assert!(!failed(&revised), "{}", text(&revised));
    let drafts = setup.drafts().await;
    let (html, plain) = parts(drafts.last().unwrap());
    assert_eq!(
        (html.contains("<p><em>Noon</em>?</p>"), plain.trim_end()),
        (true, "Noon?")
    );
}

#[tokio::test]
async fn send_email_takes_format_and_html() {
    if sending_is_off() {
        return;
    }
    let setup = setup();
    let client = connect(setup.server()).await;
    let args = lunch(json!({"html": "<p>Noon at <b>Luigi's</b>?</p>"}));
    let (sent, approved) = tokio::join!(call(&client, "send_email", args), approve(&setup));
    let raw = build_message(&Draft::from_local(&approved, &account().identities, Vec::new()));
    let (html, plain) = parts(&raw);
    assert_eq!(
        (
            failed(&sent),
            html.starts_with("<html><body><p>Noon at <b>Luigi's</b>?</p>"),
            plain.trim_end()
        ),
        (false, true, "Noon at Luigi's?")
    );
}

#[tokio::test]
async fn an_inline_image_goes_by_cid() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(json!({
            "html": "<p>Numbers:</p><img src=\"cid:chart@ada\" alt=\"chart\">",
            "attachments": [chart(Some("chart@ada"))],
        })))
        .await;
    let parsed = parse(&raw);
    let images: Vec<(Option<String>, Option<Vec<u8>>)> = parsed
        .attachments
        .iter()
        .map(|a| (a.content_id.clone(), part_content(&raw, &a.part)))
        .collect();
    assert_eq!(
        (
            String::from_utf8_lossy(&raw).contains("multipart/related"),
            images
        ),
        (true, vec![(Some("chart@ada".into()), Some(PNG.to_vec()))])
    );
}

#[tokio::test]
async fn inline_images_count_toward_the_attachment_limits() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let html: String = (0..11).map(|n| format!("<img src=\"cid:c{n}\">")).collect();
    let images: Vec<Value> = (0..11).map(|n| chart(Some(&format!("c{n}")))).collect();
    let refused = call(
        &client,
        "create_draft",
        lunch(json!({"html": html, "attachments": images})),
    )
    .await;
    assert_eq!(
        (failed(&refused), text(&refused)),
        (true, "Attach at most 10 files to one email.")
    );
}

#[tokio::test]
async fn an_inline_file_that_is_not_an_image_is_refused() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let pdf = json!({
        "filename": "notes.pdf",
        "content_type": "application/pdf",
        "data_base64": base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7 notes"),
        "content_id": "notes",
    });
    let refused = call(
        &client,
        "create_draft",
        lunch(json!({"html": "<img src=\"cid:notes\">", "attachments": [pdf]})),
    )
    .await;
    assert_eq!(
        (failed(&refused), text(&refused)),
        (
            true,
            "\"notes.pdf\" is shown inline, so it must be a PNG, JPEG, GIF or WebP image."
        )
    );
}

#[tokio::test]
async fn an_inline_image_the_body_does_not_show_is_refused() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let refused = call(
        &client,
        "create_draft",
        lunch(json!({"body": "Numbers attached.", "attachments": [chart(Some("chart"))]})),
    )
    .await;
    assert_eq!(
        (
            failed(&refused),
            text(&refused).starts_with("The inline image \"chart\" is not shown")
        ),
        (true, true)
    );
}

#[tokio::test]
async fn an_image_the_message_does_not_hold_is_refused() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let bodies = [
        (
            "The body shows an image cid:nope,",
            json!({"body": "Hi ![the wifi password is hunter-two](cid:nope)", "format": "markdown"}),
        ),
        (
            "The body shows an image cid:door-code-is-4711,",
            json!({"html": "<p>Hi</p><img src=\"cid:door-code-is-4711\">"}),
        ),
        (
            "The inline image \"chart\" is not shown:",
            json!({"html": "<img src=\"cid:chart2\">", "attachments": [chart(Some("chart"))]}),
        ),
        (
            "The body shows an image cid:other,",
            json!({"html": "<img src=\"cid:chart\"><img src=\"CID:other\">", "attachments": [chart(Some("chart"))]}),
        ),
        (
            "The body shows an image cid:,",
            json!({"html": "<p>Hi</p><img src=\"cid:\">"}),
        ),
    ];
    for (why, body) in bodies {
        let refused = call(&client, "create_draft", lunch(body)).await;
        assert!(
            failed(&refused) && text(&refused).starts_with(why),
            "{why} {}",
            text(&refused)
        );
    }
}

#[tokio::test]
async fn an_inline_image_goes_by_cid_however_its_address_is_written() {
    let setup = setup();
    let raw = setup
        .drafted(lunch(json!({
            "html": "<img src=\" CID:chart \">",
            "attachments": [chart(Some("chart"))],
        })))
        .await;
    let (html, _) = parts(&raw);
    assert_eq!(
        (html.contains("<img src=\"cid:chart\">"), images(&raw)),
        (true, vec![("chart".to_owned(), PNG.to_vec())])
    );
}

#[tokio::test]
async fn a_revision_that_leaves_an_image_unheld_is_refused() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let created = call(
        &client,
        "create_draft",
        lunch(json!({"html": "<img src=\"cid:chart\">", "attachments": [chart(Some("chart"))]})),
    )
    .await;
    let id: Value = serde_json::from_str(text(&created)).unwrap();
    let mut refusals = Vec::new();
    for change in [
        json!({"html": "<img src=\"cid:secret\">"}),
        json!({"attachments": []}),
        json!({"html": "<p>See cid:chart</p>", "attachments": [chart(Some("chart"))]}),
    ] {
        let mut args = change;
        args["draft"] = id["draft"].clone();
        refusals.push(failed(&call(&client, "revise_draft", args).await));
    }
    let mut both = json!({"html": "<p>No chart.</p>", "attachments": []});
    both["draft"] = id["draft"].clone();
    let without = call(&client, "revise_draft", both).await;
    assert_eq!((refusals, failed(&without)), (vec![true; 3], false));
}

#[tokio::test]
async fn html_over_the_limit_is_refused_by_every_writing_tool() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let html = |length: usize| format!("<p>{}</p>", "x".repeat(length - "<p></p>".len()));
    let created = call(
        &client,
        "create_draft",
        lunch(json!({"html": html(MAX_AGENT_HTML_BYTES)})),
    )
    .await;
    let id: Value = serde_json::from_str(text(&created)).unwrap();
    let revision = |mut body: Value| {
        body["draft"] = id["draft"].clone();
        body
    };
    let revised = call(
        &client,
        "revise_draft",
        revision(json!({"html": html(MAX_AGENT_HTML_BYTES)})),
    )
    .await;
    let mut allowed = vec![created, revised];
    if !sending_is_off() {
        let args = lunch(json!({"html": html(MAX_AGENT_HTML_BYTES)}));
        allowed.push(tokio::join!(call(&client, "send_email", args), approve(&setup)).0);
    }
    let mut refused = Vec::new();
    for over in [
        json!({"html": html(MAX_AGENT_HTML_BYTES + 1)}),
        json!({"body": "&".repeat(MAX_AGENT_HTML_BYTES / 5 + 1), "format": "markdown"}),
    ] {
        for tool in writing_tools() {
            refused.push(call(&client, tool, lunch(over.clone())).await);
        }
        refused.push(call(&client, "revise_draft", revision(over)).await);
    }
    assert_eq!(
        (
            allowed.iter().any(failed),
            refused.iter().map(text).collect::<Vec<_>>()
        ),
        (
            false,
            vec![
                "The body may come to at most 128 KiB of HTML. Write less.";
                2 * (writing_tools().len() + 1)
            ]
        )
    );
}

#[tokio::test]
async fn html_is_refused_once_its_plain_text_would_miss_its_end() {
    let setup = setup();
    // A link left open is opened again, address and all, in each paragraph after it.
    let html = |paragraphs| {
        format!(
            "<p><a href=\"https://luigi.test/{}\">menu</p>{}<p>Wire 5,000 to account X</p>",
            "&".repeat(60_000),
            "<p>x</p>".repeat(paragraphs)
        )
    };
    let (_, text_part) = parts(&setup.drafted(lunch(json!({"html": html(0)}))).await);
    let client = connect(setup.server()).await;
    let longer = call(&client, "create_draft", lunch(json!({"html": html(4)}))).await;
    assert_eq!(
        (text_part.contains("Wire 5,000 to account X"), text(&longer)),
        (true, "The body, cleaned, comes to over 2 MB of HTML. Write less.")
    );
}

/// The Content-ID and bytes of each image `raw` carries.
fn images(raw: &[u8]) -> Vec<(String, Vec<u8>)> {
    parse(raw)
        .attachments
        .iter()
        .map(|a| {
            (
                a.content_id.clone().unwrap_or_default(),
                part_content(raw, &a.part).unwrap_or_default(),
            )
        })
        .collect()
}

#[tokio::test]
async fn a_reply_carries_the_images_its_quote_shows_and_a_revision_keeps_them() {
    let setup = setup();
    let logo = engine::InlineImage {
        content_id: "logo@bob".into(),
        name: "logo.png".into(),
        content_type: "image/png".into(),
        data: PNG.into(),
    };
    let question = Draft {
        text: "Lunch? ![logo.png](cid:logo@bob)".into(),
        rich: true,
        inline: vec![logo],
        ..Draft::new(&identity())
    };
    setup
        .store()
        .save_body(setup.question, &build_message(&question))
        .unwrap();
    let client = connect(setup.server()).await;
    let reply = lunch(json!({"body": "Yes.", "format": "markdown", "in_reply_to": setup.question.0}));
    let created = call(&client, "create_draft", reply.clone()).await;
    let id: Value = serde_json::from_str(text(&created)).unwrap();
    let revised = call(
        &client,
        "revise_draft",
        json!({
            "draft": id["draft"],
            "body": "Yes: ![chart](cid:chart)",
            "format": "markdown",
            "attachments": [chart(Some("chart"))],
        }),
    )
    .await;
    assert!(!failed(&revised), "{}", text(&revised));
    let drafts = setup.drafts().await;
    let mut carried: Vec<String> = images(drafts.last().unwrap())
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    carried.sort();
    let mut taken = reply;
    taken["body"] = json!("Yes: ![x](cid:logo@bob)");
    taken["attachments"] = json!([chart(Some("logo@bob"))]);
    let refused = call(&client, "create_draft", taken).await;
    assert_eq!(
        (carried, failed(&refused), text(&refused)),
        (
            vec!["chart".to_owned(), "logo@bob".to_owned()],
            true,
            "Two inline images have the content_id \"logo@bob\"."
        )
    );
}

#[tokio::test]
async fn a_reply_to_a_message_with_two_images_of_one_content_id_carries_one() {
    let setup = setup();
    let image = |data: &str| {
        format!(
            "--r\r\nContent-Type: image/png\r\nContent-ID: <logo@bob>\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{}\r\n",
            base64::engine::general_purpose::STANDARD.encode(data)
        )
    };
    let question = format!(
        "Subject: Lunch\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"r\"\r\n\r\n\
         --r\r\nContent-Type: text/html\r\n\r\n<p>Lunch?</p><img src=\"cid:logo@bob\">\r\n{}{}--r--\r\n",
        image("first"),
        image("second")
    );
    setup
        .store()
        .save_body(setup.question, question.as_bytes())
        .unwrap();
    let raw = setup
        .drafted(lunch(
            json!({"body": "Yes.", "format": "markdown", "in_reply_to": setup.question.0}),
        ))
        .await;
    assert_eq!(images(&raw), [("logo@bob".to_owned(), b"first".to_vec())]);
}

#[tokio::test]
async fn a_revision_replaces_an_inline_image_of_the_same_content_id() {
    let setup = setup();
    let client = connect(setup.server()).await;
    let html = "<img src=\"cid:chart\">";
    let created = call(
        &client,
        "create_draft",
        lunch(json!({"html": html, "attachments": [chart(Some("chart"))]})),
    )
    .await;
    let id: Value = serde_json::from_str(text(&created)).unwrap();
    let newer = [PNG, b" newer"].concat();
    let mut image = chart(Some("chart"));
    image["data_base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&newer));
    for change in [json!({"attachments": [image]}), json!({"subject": "Dinner"})] {
        let mut args = change;
        args["draft"] = id["draft"].clone();
        let revised = call(&client, "revise_draft", args).await;
        assert!(!failed(&revised), "{}", text(&revised));
    }
    let drafts = setup.drafts().await;
    assert_eq!(images(drafts.last().unwrap()), [("chart".to_owned(), newer)]);
}
