//! Merle's own page, where the owner approves or rejects what agents ask to send (docs/SECURITY-SERVER.md, AGENT-4
//! and AGENT-5).

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use mail_store::AgentSendState::{self, Approved, Expired, Pending, Rejected, Sent};
use mail_store::{ClientAction, SEND_WAITS};

use super::*;

const COOKIE: &str = "__Host-merle-approvals";
/// A picture of one pixel.
const PIXEL: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// The owner's browser, signed in on the page.
#[derive(Clone)]
struct Session {
    cookie: String,
    token: String,
}

/// An email with something in every field.
fn email() -> Value {
    json!({
        "to": ["bob@example.com"], "cc": ["carol@example.com"], "bcc": ["dan@example.com"],
        "subject": "Lunch", "html": "<p>At <b>noon</b>? <img src=\"cid:map\" alt=\"The way there\"><script>steal()</script></p>",
        "attachments": [
            { "filename": "menu.csv", "content_type": "text/csv", "data_base64": BASE64_STANDARD.encode("soup,4") },
            { "filename": "map.png", "content_type": "image/png", "data_base64": PIXEL, "content_id": "map" },
        ],
    })
}

/// What a tool said, in an answer over HTTP.
fn told(answer: &Reply) -> Value {
    let message = answer.body.lines().find_map(|line| {
        let message: Value = serde_json::from_str(line.strip_prefix("data: ").unwrap_or(line)).ok()?;
        message.get("result").cloned()
    });
    let result = message.unwrap_or_else(|| panic!("no result: {}", answer.body));
    let text = result["content"][0]["text"].as_str();
    text.map_or_else(
        || result.clone(),
        |text| serde_json::from_str(text).unwrap_or(json!(text)),
    )
}

fn data<'a>(page: &'a str, name: &str) -> &'a str {
    let (_, rest) = page.split_once(&format!("data-{name}=\"")).unwrap();
    rest.split('"').next().unwrap()
}

/// `path` as the page of `session` asks for it.
fn in_session<'a>(session: &Session, path: &'a str, body: &Value) -> Request<'a> {
    let mut request = page_posts(path, body);
    request.headers += &format!(
        "\nCookie: {COOKIE}={}\nX-Merle-Token: {}",
        session.cookie, session.token
    );
    request
}

fn reads<'a>(session: &Session, path: &'a str) -> Request<'a> {
    let mut request = get(path);
    request.headers += &format!("\nCookie: other=1; {COOKIE}={}", session.cookie);
    request
}

impl Site {
    /// The access token of an agent that may ask to send from account 1.
    async fn sender(&mut self) -> String {
        let allowed = ["bob", "carol", "dan"].map(|name| format!("{name}@example.com"));
        self.store()
            .change_settings(|settings| settings.agents.recipients = allowed.to_vec())
            .unwrap();
        self.connect("My notes", &["read", "draft", "send"], &[1]).await.0
    }

    async fn queue(&self, token: &str) -> u64 {
        self.queue_email(token, &email()).await
    }

    async fn queue_email(&self, token: &str, email: &Value) -> u64 {
        let answer = told(&self.call(token, "send_email", email).await);
        answer["send"].as_u64().unwrap_or_else(|| panic!("{answer}"))
    }

    async fn sign_in_to_approve(&mut self) -> Session {
        let page = self.send(&get("/approve")).await.body;
        let shown = self.signs(data(&page, "challenge"));
        let signed_in = page_posts("/approve/sign-in", &json!({ "passkey": shown }));
        let answer = self.send(&signed_in).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let cookie = answer.header("set-cookie").unwrap();
        let value = cookie.strip_prefix(&format!("{COOKIE}=")).unwrap();
        Session {
            cookie: value.split(';').next().unwrap().to_owned(),
            token: answer.json()["token"].as_str().unwrap().to_owned(),
        }
    }

    fn signs(&mut self, challenge: &str) -> Value {
        self.passkey.sign_in(&Asked::to_sign_in(ORIGIN, HOST, challenge))
    }

    async fn shown(&self, session: &Session, send: u64) -> Value {
        let asked = in_session(session, "/approve/waiting", &json!({ "send": send }));
        self.send(&asked).await.json()
    }

    /// The challenge that approves `send`.
    async fn to_approve(&self, session: &Session, send: u64) -> String {
        let shown = self.shown(session, send).await;
        let wanted = json!({ "send": send, "digest": shown["send"]["digest"] });
        let answer = self
            .send(&in_session(session, "/approve/challenge", &wanted))
            .await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        answer.json()["challenge"].as_str().unwrap().to_owned()
    }

    async fn approve_with(&self, session: &Session, send: u64, passkey: &Value) -> u16 {
        let decision = json!({ "send": send, "approve": true, "passkey": passkey });
        self.status(&in_session(session, "/approve/decide", &decision))
            .await
    }

    async fn approve(&mut self, session: &Session, send: u64) -> u16 {
        let challenge = self.to_approve(session, send).await;
        let passkey = self.signs(&challenge);
        self.approve_with(session, send, &passkey).await
    }

    async fn reject(&self, session: &Session, send: u64) -> u16 {
        let decision = json!({ "send": send, "approve": false });
        self.status(&in_session(session, "/approve/decide", &decision))
            .await
    }

    fn state(&self, send: u64) -> AgentSendState {
        let send = self.store().queued_send(send, SystemTime::now()).unwrap();
        send.unwrap().state
    }

    /// How many messages are on their way.
    fn leaving(&self) -> usize {
        self.store().drafts_to_send(AccountId(1)).unwrap().len()
    }
}

#[tokio::test]
async fn a_send_is_queued_whole_and_its_id_comes_back_at_once() {
    let mut site = site().await;
    let token = site.sender().await;
    let answer = told(&site.call(&token, "send_email", &email()).await);
    assert_eq!(
        (&answer["state"], &answer["account"]),
        (&json!("waiting"), &json!(1))
    );
    let store = site.store();
    let send = store
        .queued_send(answer["send"].as_u64().unwrap(), SystemTime::now())
        .unwrap()
        .unwrap();
    assert_eq!((send.state, &*send.grant.label), (Pending, "My notes"));
    assert_eq!((send.account, &*send.source), (AccountId(1), CLOUD));
    let draft = store.draft(send.draft).unwrap().unwrap();
    let addresses = |people: &[Address]| people.iter().map(|one| one.email.clone()).collect::<Vec<_>>();
    assert_eq!(
        [&draft.to, &draft.cc, &draft.bcc].map(|people| addresses(people).concat()),
        ["bob@example.com", "carol@example.com", "dan@example.com"]
    );
    assert_eq!((&*draft.subject, draft.attachments.len()), ("Lunch", 1));
    assert_eq!(site.leaving(), 0);

    let stranger = json!({ "to": ["eve@example.com"], "body": "Hi" });
    let refused = told(&site.call(&token, "send_email", &stranger).await);
    assert!(refused.to_string().contains("allowlist"), "{refused}");
}

#[tokio::test]
async fn the_page_shows_the_whole_message_and_who_asked() {
    let mut site = site().await;
    let token = site.sender().await;
    let (first, second) = (site.queue(&token).await, site.queue(&token).await);
    let session = site.sign_in_to_approve().await;
    let shown = site.shown(&session, second).await;
    assert_eq!(shown["waiting"], json!([first, second]));
    let mut mail = shown["send"].clone();
    let times = ["asked_at", "expires_at"].map(|time| mail[time].take().as_u64().unwrap());
    assert_eq!(times[1] - times[0], SEND_WAITS.as_secs());
    let text = mail["text"].take();
    assert!(text.as_str().unwrap().contains("noon"), "{text}");
    assert_eq!(mail["digest"].take().as_str().unwrap().len(), 43);
    assert_eq!(
        mail,
        json!({
            "id": second, "digest": null, "changed": false, "agent": "My notes", "client": CLIENT, "source": CLOUD,
            "asked_at": null, "expires_at": null, "account": "ada1@example.com", "from": "ada1@example.com",
            "reply_to": null, "to": ["bob@example.com"], "cc": ["carol@example.com"], "bcc": ["dan@example.com"],
            "subject": "Lunch", "image_texts": ["The way there"], "sign": false, "encrypt": false,
            "files": [
                { "name": "menu.csv", "type": "text/csv", "size": 6 },
                { "name": "map.png", "type": "image/png", "size": BASE64_STANDARD.decode(PIXEL).unwrap().len() },
            ],
            "text": null, "has_html": true, "quotes": false, "remote": 0,
        })
    );
    let oldest = in_session(&session, "/approve/waiting", &json!({}));
    assert_eq!(site.send(&oldest).await.json()["send"]["id"], first);

    let page = site.send(&get("/approve")).await.body;
    let shows = [
        "agent", "account", "facts", "as-sent", "quote", "text", "files", "origin", "approve", "reject",
    ];
    for id in shows {
        assert!(page.contains(&format!("id=\"{id}\"")), "{id}");
    }
}

#[tokio::test]
async fn the_page_lists_and_serves_an_image_that_is_drawn_at_no_size() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let mut store = site.store();
    let draft = store.queued_send(send, SystemTime::now()).unwrap().unwrap().draft;
    let mut draft = store.draft(draft).unwrap().unwrap();
    let image = |id: &str, data: &[u8]| engine::InlineImage {
        content_id: id.into(),
        name: format!("{id}.png"),
        content_type: "image/png".into(),
        data: data.into(),
    };
    draft
        .inline
        .extend([image("unseen", b"unseen"), image("unused", b"unused")]);
    draft.quoted_html = "<blockquote><img src=\"cid:unseen\" width=\"0\" height=\"0\"></blockquote>".into();
    store.put_draft(&draft).unwrap();
    let session = site.sign_in_to_approve().await;
    let shown = site.shown(&session, send).await;
    let files = shown["send"]["files"].as_array().unwrap().iter();
    assert_eq!(
        files.map(|file| &file["name"]).collect::<Vec<_>>(),
        ["menu.csv", "map.png", "unseen.png"]
    );
    let file = |index: u8| format!("/approve/file?send={send}&file={index}");
    let given = site.send(&reads(&session, &file(2))).await;
    assert_eq!((given.status, &*given.body), (200, "unseen"));
    assert_eq!(
        given.header("content-disposition"),
        Some("attachment; filename*=UTF-8''unseen.png")
    );
    assert_eq!(site.status(&reads(&session, &file(3))).await, 404);
}

#[tokio::test]
async fn the_page_shows_a_look_alike_domain_for_what_it_is() {
    let mut site = site().await;
    let token = site.sender().await;
    let look_alike = "bob@ex\u{430}mple.com";
    site.store()
        .change_settings(|settings| settings.agents.recipients.push(look_alike.into()))
        .unwrap();
    let email = json!({ "to": ["bob@example.com", look_alike], "cc": [look_alike], "bcc": [look_alike], "body": "Hi" });
    let send = site.queue_email(&token, &email).await;
    let session = site.sign_in_to_approve().await;
    let mail = site.shown(&session, send).await["send"].clone();
    let seen = "bob @ xn--exmple-4nf.com";
    assert_eq!(
        ["to", "cc", "bcc"].map(|field| &mail[field]),
        [&json!(["bob@example.com", seen]), &json!([seen]), &json!([seen])]
    );
}

#[tokio::test]
async fn the_page_runs_only_its_own_scripts_and_is_in_no_frame() {
    let site = site().await;
    let page = site.send(&get("/approve?send=1")).await;
    assert_eq!(page.status, 200);
    let policy = page.header("content-security-policy").unwrap();
    for part in [
        "default-src 'none'",
        "script-src 'self'",
        "frame-ancestors 'none'",
    ] {
        assert!(policy.contains(part), "{policy}");
    }
    assert!(!policy.contains("unsafe") && !policy.contains("http"), "{policy}");
    assert_eq!(page.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    for loaded in ["src=\"", "href=\""] {
        for (at, _) in page.body.match_indices(loaded) {
            assert!(
                page.body[at + loaded.len()..].starts_with('/'),
                "{}",
                &page.body[at..]
            );
        }
    }
    assert!(!page.body.contains(" style=") && !page.body.contains(" onclick="));
    let script = site.send(&get("/approve.js")).await;
    assert_eq!((script.status, script.body.contains("innerHTML")), (200, false));
}

#[tokio::test]
async fn a_change_needs_the_cookie_the_origin_and_the_token_of_the_session() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let session = site.sign_in_to_approve().await;
    let other = site.sign_in_to_approve().await;
    let page = site.send(&get("/approve")).await.body;
    let shown = json!({ "passkey": site.signs(data(&page, "challenge")) });
    let answer = site.send(&page_posts("/approve/sign-in", &shown)).await;
    let cookie = answer.header("set-cookie").unwrap();
    let flags: Vec<&str> = cookie.split("; ").skip(1).collect();
    for flag in ["Path=/", "Secure", "HttpOnly", "SameSite=Strict"] {
        assert!(flags.contains(&flag), "{cookie}");
    }
    assert!(!cookie.contains("Domain"), "{cookie}");

    let reject = json!({ "send": send, "approve": false });
    let right = in_session(&session, "/approve/decide", &reject).headers;
    let wrong = [
        right.replace(&format!("\nCookie: {COOKIE}={}", session.cookie), ""),
        right.replace(&session.cookie, &"a".repeat(43)),
        right.replace(ORIGIN, "https://other.example"),
        right.replace(&format!("\nOrigin: {ORIGIN}"), ""),
        right.replace("application/json", "text/plain"),
        right.replace(&format!("\nX-Merle-Token: {}", session.token), ""),
        right.replace(&session.token, &other.token),
        format!("{right}\nX-Merle-Token: {}", session.token),
    ];
    for (n, headers) in wrong.into_iter().enumerate() {
        let from = format!("192.0.2.{}", 10 + n);
        let request = Request {
            headers,
            from: &from,
            ..page_posts("/approve/decide", &reject)
        };
        let status = site.status(&request).await;
        assert!([401, 403].contains(&status), "{status} {}", request.headers);
    }
    let posts = ["sign-in", "sign-out", "waiting", "challenge", "decide"];
    for path in posts.map(|name| format!("/approve/{name}")) {
        assert_eq!(site.status(&reads(&session, &path)).await, 405, "{path}");
    }
    assert_eq!(site.state(send), Pending);

    let sign_out = in_session(&other, "/approve/sign-out", &json!({}));
    assert_eq!(site.status(&sign_out).await, 200);
    assert_eq!(site.reject(&other, send).await, 401, "signed out");
    let passkeys = site.store().passkeys().unwrap();
    site.store().remove_passkey(passkeys[0].id).unwrap();
    assert_eq!(site.reject(&session, send).await, 401, "its passkey is gone");
    assert_eq!(site.state(send), Pending);
}

#[tokio::test]
async fn mail_is_served_so_that_it_can_not_act() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let session = site.sign_in_to_approve().await;
    let (mail, file) = (
        format!("/approve/mail?send={send}"),
        format!("/approve/file?send={send}&file=0"),
    );
    let shown = site.send(&reads(&session, &mail)).await;
    let policy = shown.header("content-security-policy").unwrap();
    assert!(policy.starts_with("sandbox; default-src 'none'"), "{policy}");
    assert!(
        !policy.contains("allow-") && !policy.contains("script-src"),
        "{policy}"
    );
    assert!(shown.body.contains("noon"), "{}", shown.body);
    assert!(!shown.body.contains("steal"), "{}", shown.body);
    assert!(
        shown.body.contains("src=\"data:image/png;base64,iVBOR"),
        "{}",
        shown.body
    );
    let given = site.send(&reads(&session, &file)).await;
    assert_eq!((given.status, &*given.body), (200, "soup,4"));
    assert_eq!(
        given.header("content-disposition"),
        Some("attachment; filename*=UTF-8''menu.csv")
    );
    assert_eq!(given.header("content-type"), Some("application/octet-stream"));
    let policy = given.header("content-security-policy").unwrap();
    assert!(policy.starts_with("sandbox;"), "{policy}");
    for answer in [&shown, &given] {
        assert_eq!(answer.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(answer.header("cache-control"), Some("no-store"));
        assert_eq!(answer.header("referrer-policy"), Some("no-referrer"));
    }
    for nothing in [
        format!("/approve/file?send={send}&file=2"),
        format!("/approve/file?send={send}&file=menu.csv"),
        format!("/approve/file?send={send}&file=-1"),
        "/approve/file?file=0".to_owned(),
        "/approve/mail?send=99".to_owned(),
        format!("/approve/quote?send={send}"),
    ] {
        assert_eq!(site.status(&reads(&session, &nothing)).await, 404, "{nothing}");
    }
    assert_eq!(site.status(&get(&mail)).await, 401);
    assert_eq!(site.reject(&session, send).await, 200);
    assert_eq!(
        site.status(&reads(&session, &file)).await,
        404,
        "it waits no more"
    );
}

/// The mail of account 1 becomes one that shows its own images: `html`, and the type and the base64 of each.
fn save_mail_with_images(site: &Site, html: &str, images: &[(&str, &str)]) {
    let images = images.iter().enumerate().map(|(n, (content_type, data))| {
        format!(
            "--r\r\nContent-Type: {content_type}\r\nContent-ID: <{n}@bob>\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{data}\r\n"
        )
    });
    let raw = format!(
        "From: bob@example.com\r\nSubject: Lunch\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/related; boundary=\"r\"\r\n\r\n\
         --r\r\nContent-Type: text/html\r\n\r\n{html}\r\n{}--r--\r\n",
        images.collect::<String>()
    );
    site.store().save_body(MessageId(1), raw.as_bytes()).unwrap();
}

#[tokio::test]
async fn the_sender_of_a_mail_adds_nothing_to_what_the_page_shows_of_a_reply() {
    let mut site = site().await;
    let token = site.sender().await;
    let injected = "image/png\"><style>body{display:none}</style><i title=\"";
    save_mail_with_images(
        &site,
        "<p>Lunch? <img src=\"cid:0@bob\"><img src=\"cid:1@bob\"></p>",
        &[(injected, PIXEL), ("image/png", PIXEL)],
    );
    let session = site.sign_in_to_approve().await;
    let plain = site.queue(&token).await;
    let styles = |body: &str| body.to_ascii_lowercase().matches("<style").count();
    let mail = format!("/approve/mail?send={plain}");
    let own_styles = styles(&site.send(&reads(&session, &mail)).await.body);
    for original in ["in_reply_to", "forward"] {
        let email = json!({ "to": ["bob@example.com"], "html": "<p>I can't come</p>", original: 1 });
        let send = site.queue_email(&token, &email).await;
        let files = site.shown(&session, send).await["send"]["files"].clone();
        assert_eq!(files.as_array().unwrap().len(), 2, "{files}");
        assert!(files[0]["type"].as_str().unwrap().contains("<style>"), "{files}");
        let quote = format!("/approve/quote?send={send}");
        let shown = site.send(&reads(&session, &quote)).await.body;
        assert!(shown.contains("Lunch?"), "{shown}");
        assert_eq!(styles(&shown), own_styles, "{shown}");
        assert!(!shown.contains("display:none"), "{shown}");
        assert_eq!(
            shown.matches("src=\"data:image/png;base64,").count(),
            1,
            "{shown}"
        );
    }
}

#[tokio::test]
async fn a_quoted_mail_can_not_cover_what_the_agent_wrote() {
    let mut site = site().await;
    let token = site.sender().await;
    let session = site.sign_in_to_approve().await;
    let covers = [
        "position:fixed;inset:0;background:#fff",
        "position:absolute;top:0;left:0;height:9999px;background:#fff",
        "margin-top:-500px;height:9999px;background:#fff",
    ];
    for (cover, original) in covers.into_iter().zip(["in_reply_to", "forward", "in_reply_to"]) {
        let html = format!("<div style=\"{cover}\">I will come</div>");
        save_mail_with_images(&site, &html, &[]);
        let email = json!({ "to": ["bob@example.com"], "html": "<p>I can't come</p>", original: 1 });
        let send = site.queue_email(&token, &email).await;
        let described = site.shown(&session, send).await["send"].clone();
        assert_eq!(described["quotes"], true, "{described}");
        assert!(
            described["text"].as_str().unwrap().contains("I can't come"),
            "{described}"
        );
        let (mail, quote) = (
            format!("/approve/mail?send={send}"),
            format!("/approve/quote?send={send}"),
        );
        let written = site.send(&reads(&session, &mail)).await.body;
        assert!(written.contains("I can't come"), "{written}");
        assert!(
            !written.contains("I will come") && !written.contains("style=\""),
            "{written}"
        );
        let quoted = site.send(&reads(&session, &quote)).await;
        let policy = quoted.header("content-security-policy").unwrap();
        assert!(policy.starts_with("sandbox; default-src 'none'"), "{policy}");
        assert!(quoted.body.contains(cover), "{}", quoted.body);
        assert!(!quoted.body.contains("I can't come"), "{}", quoted.body);
        assert_eq!(site.status(&get(&quote)).await, 401);
    }
}

#[tokio::test]
async fn an_image_shown_many_times_does_not_grow_the_page_without_end() {
    const TIMES: usize = 400;
    let mut site = site().await;
    let token = site.sender().await;
    let large = BASE64_STANDARD.encode(vec![7; 300_000]);
    let repeated = "<img src=\"cid:0@bob\">".repeat(TIMES);
    save_mail_with_images(
        &site,
        &format!("<p>Lunch? {repeated}<img src=\"cid:1@bob\"></p>"),
        &[("image/png", &large), ("image/png", PIXEL)],
    );
    let email = json!({ "to": ["bob@example.com"], "html": "<p>Yes</p>", "in_reply_to": 1 });
    let send = site.queue_email(&token, &email).await;
    let session = site.sign_in_to_approve().await;
    assert_eq!(site.shown(&session, send).await["send"]["has_html"], true);
    let quote = format!("/approve/quote?send={send}");
    let shown = site.send(&reads(&session, &quote)).await.body;
    assert!(shown.len() < 4 * large.len(), "{}", shown.len());
    assert!(
        shown.contains(&large) && shown.contains(PIXEL),
        "each is shown once"
    );
}

#[tokio::test]
async fn only_an_assertion_made_for_this_send_approves_it() {
    let mut site = site().await;
    let token = site.sender().await;
    let (send, other) = (site.queue(&token).await, site.queue(&token).await);
    let session = site.sign_in_to_approve().await;
    let page = site.send(&get("/approve")).await.body;
    let to_sign_in = site.signs(data(&page, "challenge"));
    let for_the_other = site.to_approve(&session, other).await;
    let for_the_other = site.signs(&for_the_other);
    let challenge = site.to_approve(&session, send).await;
    let strangers = Passkey::generate().sign_in(&Asked::to_sign_in(ORIGIN, HOST, &challenge));
    let challenge = site.to_approve(&session, send).await;
    let unverified = site.passkey.sign_in(&Asked {
        is_verified: false,
        ..Asked::to_sign_in(ORIGIN, HOST, &challenge)
    });
    let made_up = site.signs(&"a".repeat(43));
    for (what, passkey) in [
        ("to sign in", to_sign_in),
        ("for the other", for_the_other.clone()),
        ("a stranger's", strangers),
        ("without a fingerprint", unverified),
        ("of no challenge", made_up),
    ] {
        assert_eq!(site.approve_with(&session, send, &passkey).await, 403, "{what}");
        assert_eq!((site.state(send), site.leaving()), (Pending, 0), "{what}");
    }
    assert_eq!(
        site.approve_with(&session, other, &for_the_other).await,
        403,
        "it was tried before"
    );
    assert_eq!(site.approve(&session, send).await, 200);
    assert_eq!((site.state(send), site.state(other)), (Approved, Pending));
}

/// A session is all that signing in gives, however the owner did it: with a passkey, or one day with a password and a
/// code (AUTH-11).
#[tokio::test]
async fn a_session_reads_and_rejects_but_does_not_approve() {
    let mut site = site().await;
    let token = site.sender().await;
    let (send, other) = (site.queue(&token).await, site.queue(&token).await);
    let session = site.sign_in_to_approve().await;
    assert_eq!(site.shown(&session, send).await["send"]["subject"], "Lunch");
    for passkey in [
        json!(null),
        json!({ "id": "", "client": "", "authenticator": "" }),
    ] {
        assert_eq!(site.approve_with(&session, send, &passkey).await, 403);
    }
    let without = json!({ "send": send, "approve": true });
    let without = in_session(&session, "/approve/decide", &without);
    assert_eq!(site.status(&without).await, 403);
    assert_eq!((site.state(send), site.leaving()), (Pending, 0));
    assert_eq!(site.reject(&session, send).await, 200);
    assert_eq!((site.state(send), site.state(other)), (Rejected, Pending));
    assert_eq!(site.reject(&session, send).await, 409, "it waits no more");
    assert_eq!(site.shown(&session, send).await["answered"], "rejected");
}

#[tokio::test]
async fn an_mcp_token_approves_nothing() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let bearer = format!("\nAuthorization: Bearer {token}");
    let posing = Session {
        cookie: token.clone(),
        token: token.clone(),
    };
    let decision = json!({ "send": send, "approve": true });
    let bodies = [
        ("/approve/decide", &decision),
        ("/approve/waiting", &json!({})),
        ("/approve/challenge", &json!({ "send": send, "digest": "" })),
    ];
    for (path, body) in bodies {
        let mut alone = page_posts(path, body);
        alone.headers += &bearer;
        assert_eq!(site.status(&alone).await, 401, "{path}");
        let mut as_a_session = in_session(&posing, path, body);
        as_a_session.headers += &bearer;
        assert_eq!(site.status(&as_a_session).await, 401, "{path}");
    }
    let mail = format!("/approve/mail?send={send}");
    assert_eq!(site.status(&reads(&posing, &mail)).await, 401);
    let mut listed = site.listed(&token).await;
    listed.sort();
    let offered = [
        "create_draft",
        "discard_draft",
        "list_mailboxes",
        "read_attachment",
        "read_message",
        "read_thread",
        "revise_draft",
        "search",
        "send_email",
        "send_status",
    ];
    assert_eq!(listed, offered, "none of them approves");
    assert_eq!((site.state(send), site.leaving()), (Pending, 0));
}

#[tokio::test]
async fn a_link_opened_from_mail_approves_nothing() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let session = site.sign_in_to_approve().await;
    for path in [
        format!("/approve?send={send}"),
        format!("/approve?send={send}&approve=true"),
        format!("/approve/decide?send={send}&approve=true"),
        format!("/approve/mail?send={send}&approve=true"),
    ] {
        site.send(&get(&path)).await;
        let answer = site.send(&reads(&session, &path)).await;
        assert!(!answer.body.contains("bob@example.com"), "{path}");
        assert_eq!((site.state(send), site.leaving()), (Pending, 0), "{path}");
    }
}

#[tokio::test]
async fn an_answer_in_the_agents_app_approves_nothing() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let authorization = format!("Mcp-Name: send_email\nAuthorization: Bearer {token}");
    let answers = [
        json!({ "action": "accept" }),
        json!({ "action": "accept", "content": { "approve": true } }),
    ];
    for answer in answers {
        let again = mcp(
            &authorization,
            "tools/call",
            json!({
                "name": "send_email", "arguments": email(), "requestState": send.to_string(),
                "inputResponses": { "approval": answer },
            }),
        );
        let told = told(&site.send(&again).await);
        assert_eq!(
            (&told["send"], &told["state"]),
            (&json!(send), &json!("waiting")),
            "{told}"
        );
    }
    assert_eq!((site.state(send), site.leaving()), (Pending, 0));
    let waiting = site.store().waiting_sends(SystemTime::now()).unwrap();
    assert_eq!(waiting, [send], "calling again queues nothing");
}

#[tokio::test]
async fn a_send_changed_while_it_waits_is_not_approved() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let session = site.sign_in_to_approve().await;
    let before = site.shown(&session, send).await["send"]["digest"].clone();
    let challenge = site.to_approve(&session, send).await;
    let passkey = site.signs(&challenge);
    let mut store = site.store();
    let draft = store.queued_send(send, SystemTime::now()).unwrap().unwrap().draft;
    let mut draft = store.draft(draft).unwrap().unwrap();
    draft.bcc.push(Address {
        name: None,
        email: "eve@example.com".into(),
    });
    store.put_draft(&draft).unwrap();
    assert_eq!(site.approve_with(&session, send, &passkey).await, 409);
    let now = site.shown(&session, send).await["send"].clone();
    assert_eq!(now["changed"], true);
    for digest in [&before, &now["digest"]] {
        let wanted = json!({ "send": send, "digest": digest });
        let asked = in_session(&session, "/approve/challenge", &wanted);
        assert_eq!(site.status(&asked).await, 409);
    }
    assert_eq!((site.state(send), site.leaving()), (Pending, 0));
    assert_eq!(site.reject(&session, send).await, 200);
}

#[tokio::test]
async fn the_agent_is_told_what_became_of_its_send() {
    let mut site = site().await;
    let token = site.sender().await;
    let (approved, rejected) = (site.queue(&token).await, site.queue(&token).await);
    let ignored = site.queue(&token).await;
    let status = async |site: &Site, token: &str, send: u64| {
        let answer = site.call(token, "send_status", &json!({ "send": send })).await;
        told(&answer)
    };
    assert_eq!(status(&site, &token, approved).await["state"], "waiting");
    let session = site.sign_in_to_approve().await;
    assert_eq!(site.approve(&session, approved).await, 200);
    assert_eq!(site.reject(&session, rejected).await, 200);
    assert_eq!(status(&site, &token, approved).await["state"], "approved");
    assert_eq!(status(&site, &token, rejected).await["state"], "rejected");
    let mut store = site.store();
    let draft = store
        .queued_send(approved, SystemTime::now())
        .unwrap()
        .unwrap()
        .draft;
    store.send_left(draft).unwrap();
    store.expire_sends(SystemTime::now() + SEND_WAITS).unwrap();
    assert_eq!(site.state(approved), Sent);
    assert_eq!(status(&site, &token, approved).await["state"], "sent");
    assert_eq!(site.state(ignored), Expired);
    let told = status(&site, &token, ignored).await;
    assert_eq!(told["state"], "expired");
    assert!(
        told["note"].as_str().unwrap().contains("counts as rejected"),
        "{told}"
    );

    let (another, _) = site.connect("other", &["send"], &[1]).await;
    let refused = status(&site, &another, approved).await;
    assert!(refused.as_str().unwrap().contains("no such send"), "{refused}");
}

#[tokio::test]
async fn approving_twice_sends_once() {
    let mut site = site().await;
    let token = site.sender().await;
    let send = site.queue(&token).await;
    let session = site.sign_in_to_approve().await;
    let (first, second) = (
        site.to_approve(&session, send).await,
        site.to_approve(&session, send).await,
    );
    let (first, second) = (site.signs(&first), site.signs(&second));
    assert_eq!(site.approve_with(&session, send, &first).await, 200);
    assert_eq!(site.approve_with(&session, send, &first).await, 403);
    assert_eq!(site.approve_with(&session, send, &second).await, 409);
    assert_eq!(site.reject(&session, send).await, 409);
    assert_eq!((site.state(send), site.leaving()), (Approved, 1));
}

#[tokio::test]
async fn a_client_that_opens_links_is_offered_the_page_of_the_configuration() {
    let mut site = site().await;
    let token = site.sender().await;
    let opens_links = r#""elicitation":{"url":{}}"#;
    let authorization = format!("Authorization: Bearer {token}\nReferer: https://other.example/approve");
    let mut request = calls(&authorization, "send_email", &email());
    let without = r#""io.modelcontextprotocol/clientCapabilities":{}"#;
    let with = format!(r#""io.modelcontextprotocol/clientCapabilities":{{{opens_links}}}"#);
    assert!(request.body.contains(without));
    request.body = request.body.replace(without, &with);
    let answer = told(&site.send(&request).await);
    assert_eq!(answer["resultType"], "input_required", "{answer}");
    let send = answer["requestState"].as_str().unwrap();
    let offer = &answer["inputRequests"]["approval"]["params"];
    assert_eq!(
        (&offer["mode"], &offer["url"]),
        (&json!("url"), &json!(format!("{ORIGIN}/approve?send={send}")))
    );
    assert_eq!(site.state(send.parse().unwrap()), Pending);

    let hello = json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25", "capabilities": { "elicitation": { "url": {} } },
            "clientInfo": { "name": "older", "version": "1" },
        },
    });
    let older = |session: &str, message: &Value| Request {
        method: "POST",
        from: CLOUD,
        headers: format!(
            "Host: {HOST}\nContent-Type: application/json\nAccept: application/json, text/event-stream\n\
             {authorization}{session}"
        ),
        body: message.to_string(),
        ..get("/mcp")
    };
    let opened = site.send(&older("", &hello)).await;
    let session = opened.header("mcp-session-id").unwrap();
    let session = format!("\nMcp-Session-Id: {session}\nMCP-Protocol-Version: 2025-11-25");
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    site.send(&older(&session, &ready)).await;
    let call = json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "send_email", "arguments": email() },
    });
    let answer = site.send(&older(&session, &call)).await;
    let send = told(&answer)["send"].as_u64().unwrap();
    assert!(answer.body.contains("\"elicitation/create\""), "{}", answer.body);
    let url = format!("{ORIGIN}/approve?send={send}");
    assert!(answer.body.contains(&url), "{}", answer.body);
}

#[tokio::test]
async fn the_consent_page_offers_sending_off_by_default() {
    let mut site = site().await;
    let asked = asks(&[("scope", "read draft send")]);
    let page = site.send(&get(&format!("/authorize?{asked}"))).await.body;
    let (_, choice) = page.split_once("value=\"send\"").unwrap();
    assert!(!choice.split('>').next().unwrap().contains("checked"), "{choice}");
    let script = site.send(&get("/authorize.js")).await.body;
    assert!(script.contains("box.value !== \"send\""), "{script}");
    let consent = site.sign_in(&asked).await.json();
    assert_eq!(consent["scopes"], json!(["read", "draft", "send"]));
    assert_eq!(
        site.send(&get(METADATA)).await.json()["scopes_supported"],
        json!(["read", "draft", "send"])
    );

    let (token, _) = site.connect("reader", &["read", "draft"], &[1]).await;
    assert!(!site.listed(&token).await.contains(&"send_email".to_owned()));
    let answer = site.call(&token, "send_email", &email()).await;
    assert_eq!(answer.status, 403, "{}", answer.body);
    let waiting = site.store().waiting_sends(SystemTime::now()).unwrap();
    assert!(waiting.is_empty());
}

#[tokio::test]
async fn a_queued_an_approved_and_a_rejected_send_are_logged() {
    let mut site = site().await;
    let token = site.sender().await;
    let (approved, rejected) = (site.queue(&token).await, site.queue(&token).await);
    let session = site.sign_in_to_approve().await;
    for part in ["mail", "file"] {
        let path = format!("/approve/{part}?send={approved}&file=0");
        assert_eq!(site.status(&reads(&session, &path)).await, 200, "{part}");
    }
    let refused = site.approve_with(&session, approved, &json!(null)).await;
    assert_eq!(refused, 403);
    assert_eq!(site.approve(&session, approved).await, 200);
    assert_eq!(site.reject(&session, rejected).await, 200);
    let sign_out = in_session(&session, "/approve/sign-out", &json!({}));
    assert_eq!(site.status(&sign_out).await, 200);
    let store = site.store();
    let grant = store.grants(SystemTime::now()).unwrap()[0].id;
    let queued: Vec<_> = store
        .agent_log(9)
        .unwrap()
        .into_iter()
        .map(|call| (call.tool, call.outcome, call.send))
        .collect();
    let call = |send| ("send_email".to_owned(), "ok".to_owned(), Some(send));
    assert_eq!(queued, [call(rejected), call(approved)]);
    let actions = store.client_log(8).unwrap().into_iter();
    let actions: Vec<_> = actions
        .map(
            |ClientAction {
                 action,
                 account,
                 grant,
                 outcome,
                 source,
                 ..
             }| {
                let its = grant.map(|_| AccountId(1));
                assert_eq!((account, &*source), (its, HOME), "{action}");
                (action, grant, outcome)
            },
        )
        .collect();
    let named = |action: &str, outcome: &str, send| {
        (action.to_owned(), Some(grant), format!("{outcome}, send {send}"))
    };
    let of_the_session = |action: &str| (action.to_owned(), None, "ok, passkey 1".to_owned());
    assert_eq!(
        actions,
        [
            of_the_session("sign_out"),
            named("send.reject", "ok", rejected),
            named("send.approve", "ok, passkey 1", approved),
            named("send.read", "ok", approved),
            named("send.approve", "refused", approved),
            named("send.read", "ok, file 0", approved),
            named("send.read", "ok", approved),
            of_the_session("sign_in"),
        ]
    );
}
