use std::sync::Arc;
use std::time::Duration;

use engine::autoconfig::{ISPDB, Net, Unanswered};
use engine::oauth::Client;
use engine::testing::{FakeServer, TokenEndpoint, test_client};
use engine::{Error, SyncEvent};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ElementId, Entity, TestAppContext, Window, WindowOptions,
};

use crate::account_page::AccountPage;
use crate::fake_homebase::{DECLINES, FRODO, FakeHomebase, NO_EMAIL, OFFLINE, STANDARD, WAITS};
use crate::inbox::{AddAccount, Inbox, Place};
use crate::mail::{Mail, Status};

const BEA: &str = "bea@example.net";
const DEMO: &str = "demo1@example.org";

/// The provider database knows gmail.com, outlook.com and example.net, whose server is `127.0.0.1`.
struct KnownProviders;

impl Net for KnownProviders {
    fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
        let host = match url.strip_prefix(ISPDB) {
            Some("gmail.com") => "imap.gmail.com",
            Some("outlook.com") => "outlook.office365.com",
            Some("example.net") => "127.0.0.1",
            _ => return Ok(None),
        };
        Ok(Some(format!(
            "<clientConfig version=\"1.1\"><emailProvider id=\"p\"><incomingServer type=\"imap\">\
             <hostname>{host}</hostname><port>993</port><socketType>SSL</socketType>\
             <username>%EMAILADDRESS%</username></incomingServer></emailProvider></clientConfig>"
        )))
    }

    fn mx(&self, _: &str) -> Option<String> {
        None
    }
}

/// The main window over one demo account that has no password, with a server that knows one login.
struct Opened {
    directory: tempfile::TempDir,
    mail: Entity<Mail>,
    server: FakeServer,
    homebase: Arc<FakeHomebase>,
    window: AnyWindowHandle,
    inbox: Entity<Inbox>,
}

async fn open(cx: &mut TestAppContext, login: &str, oauth: Option<Client>) -> Opened {
    open_with(cx, login, oauth, |_, _| {}).await
}

/// [`open`] on a store and passwords that `prepare` changed.
async fn open_with(
    cx: &mut TestAppContext,
    login: &str,
    oauth: Option<Client>,
    prepare: impl FnOnce(&mut mail_store::Store, &crate::Profile),
) -> Opened {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::init(cx);
    });
    let directory = tempfile::tempdir().unwrap();
    let mut profile = crate::Profile::scratch(directory.path());
    profile.autoconfig = Arc::new(KnownProviders);
    let homebase = Arc::new(FakeHomebase::new(BEA, "secret"));
    profile.homebase = homebase.clone();
    profile.oauth = Arc::new(move |_| oauth.clone());
    let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
    crate::demo::seed(&mut store, 1).unwrap();
    prepare(&mut store, &profile);
    drop(store);
    let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
    let server = FakeServer::new(login, "secret");
    mail.update(cx, |mail, _| mail.fake_imap = Some(server.clone()));
    let shared = mail.clone();
    let opening = cx.update(|cx| {
        gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Inbox::new(shared, window, cx))
        })
    });
    let (window, inbox) = opening.await.expect("open the inbox window");
    cx.simulate_window_resize(window, crate::theme::window_size());
    Opened {
        directory,
        mail,
        server,
        homebase,
        window,
        inbox,
    }
}

impl Opened {
    fn with_window<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        cx.update_window(self.window, |_, window, cx| {
            window.render_frame(cx);
            f(window, cx)
        })
        .unwrap()
    }

    /// Waits until the page neither looks up nor checks, unless it waits for the browser.
    fn settle(&self, cx: &mut TestAppContext) {
        self.wait_until(cx, |page, cx| {
            page.settled(cx) || page.setup().read(cx).signing_in()
        });
    }

    fn wait_until(&self, cx: &mut TestAppContext, settled: impl Fn(&AccountPage, &App) -> bool) {
        for _ in 0..1000 {
            cx.run_until_parked();
            let settled = cx.update(|cx| {
                let page = self.inbox.read(cx).setup();
                page.is_none_or(|page| settled(page.read(cx), cx))
            });
            if settled {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the page never settled");
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        self.with_window(cx, |window, cx| window.press(key, cx));
        self.settle(cx);
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        self.with_window(cx, |window, cx| window.click(id, cx));
        self.settle(cx);
    }

    /// Types `text` over what the field in use holds, then presses Return.
    fn answer(&self, cx: &mut TestAppContext, text: &str) {
        self.with_window(cx, |window, cx| {
            window.press("ctrl-a", cx);
            window.input(text, cx);
        });
        self.press(cx, "enter");
    }

    fn add_account(&self, cx: &mut TestAppContext) {
        self.with_window(cx, |window, cx| window.dispatch_action(Box::new(AddAccount), cx));
        cx.run_until_parked();
    }

    /// The page's title, or `None` once it is closed.
    fn title(&self, cx: &mut TestAppContext) -> Option<String> {
        self.label(cx, "page-title")
    }

    fn label(&self, cx: &mut TestAppContext, id: &'static str) -> Option<String> {
        self.with_window(cx, |window, _| window.try_find(id)?.label().map(str::to_owned))
    }

    fn shows(&self, cx: &mut TestAppContext, id: &'static str) -> bool {
        self.with_window(cx, |window, _| window.try_find(id).is_some())
    }

    /// The error the page shows, and the password typed in it.
    fn shown_error(&self, cx: &mut TestAppContext) -> (Option<String>, String) {
        cx.update(|cx| {
            let page = self.inbox.read(cx).setup().expect("the page is open").read(cx);
            let setup = page.setup().read(cx);
            (
                setup.error().map(|error| error.message.clone()),
                setup.form(cx).password,
            )
        })
    }

    fn accounts(&self, cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            let accounts = self.mail.read(cx).accounts();
            accounts.iter().map(crate::mail::AccountState::email).collect()
        })
    }

    fn in_settings(&self, cx: &mut TestAppContext) -> bool {
        cx.update(|cx| self.inbox.read(cx).settings().is_some())
    }
}

#[gpui_kit::test]
async fn a_provider_s_logo_shows_only_with_the_label_it_approves(cx: &mut TestAppContext) {
    let endpoint = TokenEndpoint::start(Vec::new());
    let opened = open(cx, BEA, Some(test_client(&endpoint))).await;
    let button =
        |cx: &mut TestAppContext| (opened.label(cx, "add-account"), opened.shows(cx, "provider-logo"));
    let mut seen = Vec::new();
    opened.add_account(cx);
    for address in ["ada@outlook.com", "ada@gmail.com"] {
        opened.answer(cx, address);
        seen.push(button(cx));
        opened.click(cx, "add-account");
        seen.push(button(cx));
        opened.click(cx, "setup-cancel");
        opened.press(cx, "escape");
    }
    let expected = [
        ("Sign in with Microsoft", true),
        ("Waiting for Microsoft…", false),
        ("Sign in with Google", true),
        ("Waiting for Google…", false),
    ]
    .map(|(label, logo)| (Some(label.to_owned()), logo));
    assert_eq!(seen, expected);
}

#[gpui_kit::test]
async fn adding_asks_for_the_address_then_the_password_and_ends_in_the_new_inbox(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    let mut titles = vec![opened.title(cx)];
    opened.answer(cx, BEA);
    titles.push(opened.title(cx));
    opened.press(cx, "escape");
    titles.push(opened.title(cx));
    opened.press(cx, "enter");
    opened.answer(cx, "secret");
    titles.push(opened.title(cx));
    opened.press(cx, "enter");
    titles.push(opened.title(cx));
    // The server lists the Inbox after the page asked for it.
    let inbox = opened.mail.update(cx, |mail, cx| {
        let account = mail.accounts().last().unwrap().account.id;
        let inbox = engine::Mailbox {
            name: "INBOX".into(),
            delimiter: None,
            role: Some(engine::MailboxRole::Inbox),
            spare_role: None,
            sync: None,
        };
        let inbox = mail.store_mut().save_mailbox(account, &inbox).unwrap();
        mail.reload(cx);
        inbox
    });
    cx.run_until_parked();
    let shown = cx.update(|cx| opened.inbox.read(cx).current_mailbox());
    assert_eq!(
        (titles, opened.accounts(cx), shown),
        (
            vec![
                Some("Which address?".to_owned()),
                Some("Sign in to example.net".to_owned()),
                Some("Which address?".to_owned()),
                Some(format!("{BEA} is in Merle")),
                None
            ],
            vec![DEMO.to_owned(), BEA.to_owned()],
            Some(inbox)
        )
    );
}

#[gpui_kit::test]
async fn a_refused_password_or_server_can_be_changed_and_tried_again(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    opened.answer(cx, BEA);
    opened.answer(cx, "wrong");
    let refused = "127.0.0.1 refused this password. Make a new app password and enter it here.";
    assert_eq!(
        (
            opened.shown_error(cx),
            opened.accounts(cx),
            opened.shows(cx, "setup-host")
        ),
        (
            (Some(refused.to_owned()), "wrong".to_owned()),
            vec![DEMO.to_owned()],
            false
        )
    );
    opened.with_window(cx, |window, cx| {
        window.press("ctrl-a", cx);
        window.input("secret", cx);
    });
    let mut seen = Vec::new();
    for (error, card) in [
        (
            Error::Network("connection refused".into()),
            "setup-error-imap-host",
        ),
        (Error::Certificate("expired".into()), "setup-error-certificate"),
    ] {
        opened.server.fail_next("login", error);
        opened.press(cx, "enter");
        // Try again is in use, and mail shortcuts must not reach past the page.
        opened.press(cx, "c");
        let button = opened.label(cx, "add-account");
        seen.push((opened.shows(cx, card), button, opened.shows(cx, "setup-host")));
    }
    opened.click(cx, "setup-error-details");
    let details = opened.shows(cx, "setup-error-detail");
    opened.click(cx, "setup-edit-servers");
    let changing = opened.shows(cx, "setup-host");
    opened.click(cx, "add-account");
    let again = Some("Try again".to_owned());
    assert_eq!(
        (seen, details, changing, opened.title(cx)),
        (
            vec![(true, again.clone(), false), (true, again, false)],
            true,
            true,
            Some(format!("{BEA} is in Merle"))
        )
    );
}

#[gpui_kit::test]
async fn a_failure_of_the_outgoing_server_shows_under_its_fields_and_opens_them(cx: &mut TestAppContext) {
    let (refuses, _) = crate::fake_smtp::serve("535 5.7.8 not for sending");
    let opened = open_with(cx, DEMO, None, |store, _| {
        let mut demo = store.accounts().unwrap().remove(0);
        demo.smtp.port = refuses;
        store.save_account(&demo).unwrap();
    })
    .await;
    let demo = cx.update(|cx| opened.mail.read(cx).accounts()[0].account.id);
    opened.mail.update(cx, |mail, cx| {
        mail.set_status(demo, Status::LoginRefused);
        cx.notify();
    });
    opened.press(cx, "ctrl-,");
    opened.click(cx, "fix-account-1");
    let before = opened.shows(cx, "setup-smtp-host");
    opened.answer(cx, "secret");
    let (message, _) = opened.shown_error(cx);
    let under = opened.with_window(cx, |window, _| {
        let field = window.find("setup-smtp-username").bounds();
        window.find("setup-error-smtp-username").bounds().origin.y >= field.bottom()
    });
    assert_eq!(
        (before, message.as_deref(), under),
        (
            false,
            Some(
                "smtp.example.org refused the login for sending mail. Check the SMTP username, and that the \
                 app password may send mail."
            ),
            true
        )
    );
}

#[gpui_kit::test]
async fn an_outgoing_server_out_of_reach_is_said_before_the_account_is_added_anyway(cx: &mut TestAppContext) {
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    opened.answer(cx, BEA);
    opened.click(cx, "setup-edit-servers");
    let retype = |cx: &mut TestAppContext, id: &'static str, text: &str| {
        opened.with_window(cx, |window, cx| {
            window.click(id, cx);
            window.press("ctrl-a", cx);
            window.input(text, cx);
        });
        opened.shows(cx, "setup-smtp-anyway")
    };
    retype(cx, "setup-smtp-port", &port.to_string());
    retype(cx, "setup-password", "secret");
    opened.press(cx, "enter");
    let (message, _) = opened.shown_error(cx);
    let offered = opened.shows(cx, "setup-smtp-anyway");
    let accounts = opened.accounts(cx);
    let once_changed = retype(cx, "setup-smtp-host", "smtp.example.net");
    let as_checked = retype(cx, "setup-smtp-host", "127.0.0.1");
    opened.click(cx, "setup-smtp-anyway");
    let saved = cx.update(|cx| {
        let accounts = opened.mail.read(cx).store().accounts().unwrap();
        accounts.last().unwrap().smtp.port
    });
    assert_eq!(
        (
            (message, offered, accounts),
            (once_changed, as_checked),
            (opened.title(cx), saved)
        ),
        (
            (
                Some(format!(
                    "Can't reach 127.0.0.1:{port}, so mail can't be sent for now. Check the server and port."
                )),
                true,
                vec![DEMO.to_owned()]
            ),
            (false, true),
            (Some(format!("{BEA} is in Merle")), port)
        )
    );
}

#[gpui_kit::test]
async fn an_address_nobody_knows_asks_for_its_servers(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    opened.answer(cx, "bea");
    let (incomplete, _) = opened.shown_error(cx);
    let still_there = opened.title(cx);
    opened.answer(cx, "bea@post.example");
    let host = opened.with_window(cx, |window, _| window.try_find("setup-host").is_some());
    assert_eq!(
        (incomplete, still_there, opened.title(cx), host),
        (
            Some("Enter the whole address, like ada@example.org.".to_owned()),
            Some("Which address?".to_owned()),
            Some("Sign in to post.example".to_owned()),
            true
        )
    );
}

#[gpui_kit::test]
async fn leaving_a_browser_sign_in_that_waits_frees_its_port(cx: &mut TestAppContext) {
    let endpoint = TokenEndpoint::start(Vec::new());
    let opened = open(cx, BEA, Some(test_client(&endpoint))).await;
    opened.add_account(cx);
    opened.answer(cx, "ada@gmail.com");
    let title = opened.title(cx);
    opened.click(cx, "add-account");
    let url = cx.opened_url().unwrap_or_default();
    let port: u16 = url
        .split("127.0.0.1%3A")
        .nth(1)
        .and_then(|rest| rest.split("%2F").next())
        .and_then(|port| port.parse().ok())
        .expect("the redirect names a loopback port");
    let free = || std::net::TcpListener::bind(("127.0.0.1", port)).is_ok();
    let (offered, held) = (opened.shows(cx, "setup-cancel"), !free());
    opened.press(cx, "escape");
    for _ in 0..500 {
        cx.run_until_parked();
        if free() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        (title, offered, held, free(), opened.title(cx)),
        (
            Some("Sign in with Google".to_owned()),
            true,
            true,
            true,
            Some("Which address?".to_owned())
        )
    );
}

#[gpui_kit::test]
async fn a_trouble_rows_fix_asks_for_the_password_and_a_new_one_ends_it(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let demo = cx.update(|cx| opened.mail.read(cx).accounts()[0].account.id);
    opened.mail.update(cx, |mail, cx| {
        mail.set_status(demo, Status::LoginRefused);
        cx.notify();
    });
    opened.press(cx, "ctrl-,");
    opened.click(cx, "fix-account-1");
    let page = (
        opened.title(cx),
        opened.shows(cx, "setup-host"),
        opened.label(cx, "page-back"),
    );
    opened.press(cx, "enter");
    let (empty, _) = opened.shown_error(cx);
    opened.answer(cx, "secret");
    let status = cx.update(|cx| opened.mail.read(cx).accounts()[0].status.clone());
    assert_eq!(
        (page, empty, opened.title(cx), opened.in_settings(cx)),
        (
            (
                Some("Update the password".to_owned()),
                false,
                Some("Accounts".to_owned())
            ),
            Some("Enter the app password.".to_owned()),
            None,
            true
        )
    );
    assert_ne!(status, Status::LoginRefused);
}

#[gpui_kit::test]
async fn the_account_button_marks_only_trouble_that_needs_the_user(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let demo = cx.update(|cx| opened.mail.read(cx).accounts()[0].account.id);
    let marked = [
        Status::UpToDate,
        Status::Offline,
        Status::LoginRefused,
        Status::Untrusted,
    ]
    .map(|status| {
        opened.mail.update(cx, |mail, cx| {
            mail.set_status(demo, status);
            mail.reload(cx);
        });
        cx.run_until_parked();
        opened.shows(cx, "account-trouble")
    });
    assert_eq!(marked, [false, false, true, true]);
}

#[gpui_kit::test]
async fn a_page_opened_from_an_empty_folder_leads_back_to_it_and_its_keys(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let drafts = cx.update(|cx| {
        let store = opened.mail.read(cx).store();
        let demo = store.accounts().unwrap()[0].id;
        let mailboxes = store.mailboxes(demo).unwrap();
        let drafts = mailboxes.iter().find(|(_, mailbox)| mailbox.name == "Drafts");
        drafts.expect("the demo account has Drafts").0
    });
    opened.with_window(cx, |window, cx| {
        opened
            .inbox
            .update(cx, |inbox, cx| inbox.select(Place::Mailbox(drafts), window, cx));
    });
    let folder = opened.label(cx, "quiet");
    opened.add_account(cx);
    let page = (opened.title(cx), opened.shows(cx, "quiet"));
    opened.press(cx, "escape");
    let back = (opened.title(cx), opened.label(cx, "quiet"));
    opened.press(cx, "c");
    let empty = Some("Nothing half-written.".to_owned());
    assert_eq!(
        (&folder, page, back, opened.shows(cx, "compose")),
        (
            &empty,
            (Some("Which address?".to_owned()), false),
            (None, empty.clone()),
            true
        )
    );
}

#[gpui_kit::test]
async fn the_last_letter_leaving_under_a_page_leaves_the_field_in_use(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let mut narrow = crate::theme::window_size();
    narrow.width *= 0.7;
    cx.simulate_window_resize(opened.window, narrow);
    opened.press(cx, "enter");
    let reading = !opened.shows(cx, "list-column");
    opened.add_account(cx);
    while let Some(message) = opened.inbox.update(cx, |inbox, cx| inbox.message_at_row(0, cx)) {
        opened.mail.update(cx, |mail, cx| {
            mail.store_mut().remove_message(message).unwrap();
            mail.reload(cx);
        });
        cx.run_until_parked();
    }
    opened.with_window(cx, |window, cx| window.input(BEA, cx));
    let typed = cx.update(|cx| {
        let page = opened.inbox.read(cx).setup().expect("the page is open").read(cx);
        page.setup().read(cx).form(cx).email
    });
    assert_eq!((reading, typed.as_str()), (true, BEA));
}

#[gpui_kit::test]
async fn a_refused_certificate_keeps_its_own_words_while_it_is_tried_again(cx: &mut TestAppContext) {
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let opened = open_with(cx, DEMO, None, |store, profile| {
        let mut demo = store.accounts().unwrap()[0].clone();
        demo.host = "127.0.0.1".into();
        demo.port = port;
        store.save_account(&demo).unwrap();
        profile
            .passwords
            .set(&demo.host, &demo.username, "secret")
            .unwrap();
    })
    .await;
    opened.mail.update(cx, |mail, cx| {
        let demo = mail.accounts()[0].account.id;
        mail.set_status(demo, Status::Untrusted);
        mail.reload(cx);
    });
    cx.run_until_parked();
    let words = |cx: &mut TestAppContext| ["sync-strip", "retry-sync"].map(|id| opened.label(cx, id));
    let before = words(cx);
    opened.click(cx, "retry-sync");
    let trying = words(cx);
    drop(silent);
    let strip = Some("127.0.0.1 can't prove who it is".to_owned());
    assert_eq!(
        (before, trying),
        (
            [strip.clone(), Some("Retry".to_owned())],
            [strip, Some("Trying\u{2026}".to_owned())]
        )
    );
}

#[gpui_kit::test]
async fn an_added_account_can_make_its_key_and_says_how_its_first_sync_goes(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    opened.answer(cx, BEA);
    opened.answer(cx, "secret");
    let before = opened.shows(cx, "added-key");
    opened.click(cx, "create-key");
    let made = opened.mail.update(cx, |mail, _| mail.public_keys().unwrap());
    let fingerprint = made.first().map(|key| key.fingerprint().0);
    assert!(!before && fingerprint.is_some());
    assert_eq!(opened.label(cx, "added-key"), fingerprint);

    let account = cx.update(|cx| opened.mail.read(cx).accounts().last().unwrap().account.id);
    let shown =
        |cx: &mut TestAppContext| (opened.label(cx, "added-line"), opened.shows(cx, "added-progress"));
    let said = |line: &str, progress| (Some(line.to_owned()), progress);
    opened
        .mail
        .update(cx, |mail, _| mail.set_status(account, Status::Syncing));
    assert_eq!(shown(cx), said("Signed in. Looking for your folders…", true));
    opened.mail.update(cx, |mail, cx| {
        let first = SyncEvent::Progress {
            mailbox: "INBOX".into(),
            done: 2000,
            total: 5040,
        };
        mail.report_sync(account, first, cx);
    });
    assert_eq!(
        shown(cx),
        said(
            "2,000 of 5,040 messages in Inbox are here. You can start reading.",
            true
        )
    );
    opened
        .mail
        .update(cx, |mail, _| mail.set_status(account, Status::Offline));
    assert_eq!(
        shown(cx),
        said(
            "Can't reach 127.0.0.1. Working offline; changes will sync when it's back.",
            false
        )
    );
    for status in [Status::UpToDate, Status::Offline] {
        opened.mail.update(cx, |mail, cx| {
            mail.set_status(account, status);
            mail.check_mail(cx);
        });
        assert_eq!(shown(cx), said("Checking for new mail…", true));
    }
}

/// Opens the page that asks for the Homebase name.
fn choose_homebase(opened: &Opened, cx: &mut TestAppContext) {
    opened.add_account(cx);
    opened.click(cx, "setup-homebase");
}

/// Names `identity`, and waits until its owner has answered in the browser and what follows is done.
fn approve_on(opened: &Opened, cx: &mut TestAppContext, identity: &str) {
    opened.answer(cx, identity);
    opened.wait_until(cx, AccountPage::settled);
}

#[gpui_kit::test]
async fn the_homebase_choice_asks_for_the_name_alone_and_opens_the_browser(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    choose_homebase(&opened, cx);
    let page = (
        opened.title(cx),
        ["setup-identity", "setup-email", "setup-password", "setup-host"].map(|id| opened.shows(cx, id)),
    );
    opened.answer(cx, WAITS);
    for _ in 0..500 {
        cx.run_until_parked();
        if cx.opened_url().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let waiting = (opened.label(cx, "homebase-continue"), cx.opened_url());
    opened.click(cx, "setup-cancel");
    let cancelled = opened.label(cx, "homebase-continue");
    opened.press(cx, "escape");
    assert_eq!(
        (page, waiting, cancelled, opened.title(cx)),
        (
            (Some("Which Homebase?".to_owned()), [true, false, false, false]),
            (
                Some("Waiting for Homebase…".to_owned()),
                Some(format!("https://{WAITS}/approve"))
            ),
            Some("Continue in browser".to_owned()),
            Some("Which address?".to_owned())
        )
    );
}

#[gpui_kit::test]
async fn the_last_step_says_what_homebase_set_up(cx: &mut TestAppContext) {
    for (identity, says) in [
        (
            FRODO,
            "The mailbox is encrypted. 2 mail keys were imported, old ones included, so older encrypted mail \
             opens too.",
        ),
        (
            STANDARD,
            "The mailbox isn't encrypted. No mail keys were imported.",
        ),
    ] {
        let opened = open(cx, BEA, None).await;
        choose_homebase(&opened, cx);
        approve_on(&opened, cx, identity);
        assert_eq!(
            (
                opened.title(cx),
                opened.label(cx, "homebase-added"),
                opened.shows(cx, "create-key"),
                opened.accounts(cx)
            ),
            (
                Some(format!("{BEA} is in Merle")),
                Some(says.to_owned()),
                false,
                vec![DEMO.to_owned(), BEA.to_owned()]
            )
        );
    }
}

#[gpui_kit::test]
async fn each_way_homebase_can_fail_says_what_to_do_next(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    choose_homebase(&opened, cx);
    let mut said = std::collections::HashSet::new();
    for (identity, next) in [
        ("nobody.example.org", "Check the spelling"),
        (OFFLINE, "Check the name and your internet connection"),
        (DECLINES, "Try again and approve it in the browser"),
        (NO_EMAIL, "Set it up in the Homebase app"),
    ] {
        approve_on(&opened, cx, identity);
        let (error, _) = opened.shown_error(cx);
        let error = error.unwrap_or_default();
        assert!(error.contains(next), "{identity}: {error}");
        said.insert(error);
        opened.click(cx, "setup-identity");
    }
    assert_eq!((said.len(), opened.accounts(cx)), (4, vec![DEMO.to_owned()]));
    let made = opened
        .homebase
        .asked()
        .iter()
        .any(|asked| asked.starts_with("password"));
    assert!(!made);
}

#[gpui_kit::test]
async fn a_homebase_address_typed_by_hand_asks_for_its_app_password(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    opened.answer(cx, BEA);
    let asks = opened.shows(cx, "setup-password");
    opened.answer(cx, "secret");
    assert_eq!(
        (asks, opened.title(cx), opened.shows(cx, "homebase-added")),
        (true, Some(format!("{BEA} is in Merle")), false)
    );
    assert!(opened.homebase.asked().is_empty());
}

/// The demo accounts have no password, and that trouble comes before the offer of a photo.
fn clear_trouble(opened: &Opened, cx: &mut TestAppContext, accounts: &[engine::AccountId]) {
    opened.mail.update(cx, |mail, cx| {
        for &account in accounts {
            mail.set_status(account, Status::UpToDate);
        }
        mail.reload(cx);
    });
    cx.run_until_parked();
}

/// Whether the account button has its badge, and its menu the line and the two answers.
fn photo_offer(opened: &Opened, cx: &mut TestAppContext) -> [bool; 4] {
    let badge = opened.shows(cx, "account-photo-badge");
    opened.click(cx, "account");
    let [line, add, no] =
        ["account-photo-offer", "account-add-photo", "account-no-thanks"].map(|id| opened.shows(cx, id));
    opened.press(cx, "escape");
    [badge, line, add, no]
}

fn first_account(opened: &Opened, cx: &mut TestAppContext) -> engine::AccountId {
    cx.update(|cx| opened.mail.read(cx).accounts()[0].account.id)
}

#[gpui_kit::test]
async fn the_photo_offer_shows_only_without_a_photo_or_a_no(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let demo = first_account(&opened, cx);
    clear_trouble(&opened, cx, &[demo]);
    let none = photo_offer(&opened, cx);
    let square = image::RgbaImage::new(crate::photo::SIDE, crate::photo::SIDE);
    opened
        .mail
        .update(cx, |mail, cx| mail.choose_photo(demo, square, cx))
        .detach();
    opened.settle(cx);
    let with_one = photo_offer(&opened, cx);
    opened
        .mail
        .update(cx, |mail, cx| mail.remove_photo(demo, cx))
        .unwrap();
    let removed = photo_offer(&opened, cx);
    opened
        .mail
        .update(cx, |mail, cx| mail.decline_photo(demo, cx))
        .unwrap();
    let told_no = photo_offer(&opened, cx);
    assert_eq!(
        [none, with_one, removed, told_no],
        [[true; 4], [false; 4], [true; 4], [false; 4]]
    );
}

#[gpui_kit::test]
async fn no_thanks_ends_the_offer_for_that_account_over_restarts_and_no_other(cx: &mut TestAppContext) {
    let opened = open_with(cx, DEMO, None, |store, _| {
        crate::demo::seed(store, 0).unwrap();
    })
    .await;
    let [first, second] = cx.update(|cx| {
        let accounts = opened.mail.read(cx).accounts();
        [accounts[0].account.id, accounts[1].account.id]
    });
    clear_trouble(&opened, cx, &[first, second]);
    opened.click(cx, "account");
    opened.click(cx, "account-no-thanks");
    let declined = photo_offer(&opened, cx);
    opened.with_window(cx, |window, cx| {
        opened
            .inbox
            .update(cx, |inbox, cx| inbox.show_inbox_of(second, window, cx));
    });
    opened.settle(cx);
    let other = photo_offer(&opened, cx);
    let profile = crate::Profile::scratch(opened.directory.path());
    let store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
    let kept = [first, second].map(|id| store.photo_offer_declined(id).unwrap());
    assert_eq!((declined, other, kept), ([false; 4], [true; 4], [true, false]));
}

#[gpui_kit::test]
async fn a_launch_makes_no_photo_offer_to_an_account_told_no(cx: &mut TestAppContext) {
    let opened = open_with(cx, DEMO, None, |store, _| {
        let demo = store.accounts().unwrap()[0].id;
        store.decline_photo_offer(demo).unwrap();
    })
    .await;
    let demo = first_account(&opened, cx);
    clear_trouble(&opened, cx, &[demo]);
    assert_eq!(photo_offer(&opened, cx), [false; 4]);
}

#[gpui_kit::test]
async fn an_account_in_trouble_shows_its_dot_and_not_the_photo_badge(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let demo = first_account(&opened, cx);
    let marks = [Status::Offline, Status::LoginRefused].map(|status| {
        opened.mail.update(cx, |mail, cx| {
            mail.set_status(demo, status);
            mail.reload(cx);
        });
        cx.run_until_parked();
        ["account-trouble", "account-photo-badge"].map(|id| opened.shows(cx, id))
    });
    assert_eq!(marks, [[false, true], [true, false]]);
}

#[gpui_kit::test]
async fn the_photo_badge_is_no_tab_stop_and_the_button_says_no_photo_yet(cx: &mut TestAppContext) {
    let opened = open(cx, DEMO, None).await;
    let demo = first_account(&opened, cx);
    clear_trouble(&opened, cx, &[demo]);
    let at_button = |cx: &mut TestAppContext| {
        opened.with_window(cx, |window, _| window.find("account").focused() == Some(true))
    };
    // How many times Tab is pressed to come round to the account button again.
    let round = |cx: &mut TestAppContext| {
        let reached = (0..100).any(|_| {
            opened.press(cx, "tab");
            at_button(cx)
        });
        assert!(reached, "Tab reaches the account button");
        (1..100).find(|_| {
            opened.press(cx, "tab");
            at_button(cx)
        })
    };
    let badged = (opened.label(cx, "account"), round(cx));
    opened
        .mail
        .update(cx, |mail, cx| mail.decline_photo(demo, cx))
        .unwrap();
    let plain = (opened.label(cx, "account"), round(cx));
    assert_eq!(
        (badged.0.as_deref(), plain.0.as_deref()),
        (Some("Accounts, no photo yet"), Some("Accounts"))
    );
    assert_eq!(badged.1, plain.1);
}

#[gpui_kit::test]
async fn the_added_account_page_offers_a_photo_and_return_still_opens_the_inbox(cx: &mut TestAppContext) {
    let opened = open(cx, BEA, None).await;
    opened.add_account(cx);
    opened.answer(cx, BEA);
    opened.answer(cx, "secret");
    assert!(opened.shows(cx, "added-add-photo"));
    opened.click(cx, "added-add-photo");
    let dialog = opened.shows(cx, "photo-circle");
    opened.press(cx, "escape");
    opened.press(cx, "enter");
    assert_eq!((dialog, opened.title(cx)), (true, None));
}
