use std::time::Duration;

use engine::{Acceptance, AccountId, Address, BookContact};
use fixture::HttpServer;
use gpui_kit::test::{ElementSnapshot, TestWindowExt as _};
use gpui_kit::{ElementId, SharedString, TestAppContext};
use mail_pgp::testing::{TestKey, day};
use mail_store::Store;

use super::*;
use crate::inbox::tests::{Demo, click};
use crate::inbox::{NewMessage, OpenContacts};
use crate::{demo, keys};

fn contact(name: &str, emails: &[&str]) -> BookContact {
    BookContact {
        name: name.to_owned(),
        emails: emails.iter().map(|&email| email.to_owned()).collect(),
        ..BookContact::default()
    }
}

/// The window with the address book open, after `seed` filled the store with the demo account.
async fn open(cx: &mut TestAppContext, seed: impl FnOnce(&mut Store)) -> Demo {
    let demo = Demo::open_on(cx, |store| {
        demo::seed(store, 2).unwrap();
        seed(store);
    })
    .await;
    go_to_contacts(&demo, cx);
    demo
}

fn go_to_contacts(demo: &Demo, cx: &mut TestAppContext) {
    cx.update_window(demo.window, |_, window, cx| {
        window.dispatch_action(Box::new(OpenContacts), cx);
    })
    .unwrap();
    draw(demo, cx);
}

fn draw(demo: &Demo, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(demo.window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn press(demo: &Demo, cx: &mut TestAppContext, key: &str) {
    demo.press(cx, key);
    draw(demo, cx);
}

fn type_text(demo: &Demo, cx: &mut TestAppContext, text: &str) {
    cx.update_window(demo.window, |_, window, cx| window.input(text, cx))
        .unwrap();
    draw(demo, cx);
}

fn press_button(demo: &Demo, cx: &mut TestAppContext, id: impl Into<SharedString>) {
    click(demo, cx, id.into());
    draw(demo, cx);
}

fn find(demo: &Demo, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<ElementSnapshot> {
    let id = id.into();
    cx.update_window(demo.window, |_, window, _| window.try_find(id))
        .unwrap()
}

fn says(demo: &Demo, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<String> {
    find(demo, cx, id)?.label().map(str::to_owned)
}

/// Every contact as the store has it, by name.
fn kept(demo: &Demo, cx: &mut TestAppContext) -> Vec<BookContact> {
    cx.update(|cx| {
        let store = demo.mail.read(cx).store();
        let rows = store.book("").unwrap();
        let contacts = rows.iter().map(|row| store.book_contact(row.id).unwrap());
        contacts.map(|kept| kept.unwrap().contact).collect()
    })
}

fn names(demo: &Demo, cx: &mut TestAppContext) -> Vec<String> {
    kept(demo, cx).into_iter().map(|contact| contact.name).collect()
}

#[gpui_kit::test]
async fn a_contact_is_added_found_edited_and_deleted(cx: &mut TestAppContext) {
    let demo = open(cx, |store| {
        store
            .add_to_book(&contact("Zoe Marsh", &["zoe@example.org"]))
            .unwrap();
    })
    .await;
    press_button(&demo, cx, "new-contact");
    type_text(&demo, cx, "Maya Chen");
    press(&demo, cx, "tab");
    type_text(&demo, cx, "maya.northstar.example");
    press(&demo, cx, "enter");
    assert_eq!(
        says(&demo, cx, "contact-failed").as_deref(),
        Some("maya.northstar.example isn't an email address.")
    );
    assert_eq!(names(&demo, cx), ["Zoe Marsh"]);
    press(&demo, cx, keys::SELECT_ALL);
    type_text(&demo, cx, "maya@northstar.example");
    press_button(&demo, cx, "another-address");
    type_text(&demo, cx, "maya@home.example");
    press_button(&demo, cx, "contact-field-organisation");
    type_text(&demo, cx, "Northstar");
    press(&demo, cx, "enter");
    let maya = BookContact {
        organisation: "Northstar".to_owned(),
        ..contact("Maya Chen", &["maya@northstar.example", "maya@home.example"])
    };
    assert_eq!(kept(&demo, cx)[0], maya);
    assert_eq!(says(&demo, cx, "contact-name").as_deref(), Some("Maya Chen"));

    press(&demo, cx, "/");
    type_text(&demo, cx, "northst may");
    assert_eq!(says(&demo, cx, "contacts-status").as_deref(), Some("1 person"));
    press_button(&demo, cx, "edit-contact");
    press_button(&demo, cx, "contact-field-phone");
    type_text(&demo, cx, "+44 20 7946 0000");
    press_button(&demo, cx, "save-contact");
    assert_eq!(
        kept(&demo, cx)[0],
        BookContact {
            phone: "+44 20 7946 0000".to_owned(),
            ..maya
        }
    );

    press_button(&demo, cx, "delete-contact");
    assert_eq!(names(&demo, cx), ["Maya Chen", "Zoe Marsh"], "it asks first");
    press(&demo, cx, "enter");
    assert_eq!(names(&demo, cx), ["Zoe Marsh"]);
}

#[gpui_kit::test]
async fn whoever_the_user_adds_by_hand_is_a_sender_they_know(cx: &mut TestAppContext) {
    const ZOE: &str = "zoe@example.org";
    const HOME: &str = "zoe@home.example";
    let demo = open(cx, |store| {
        store
            .import_cards("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Ann\r\nEMAIL:ann@example.org\r\nEND:VCARD\r\n")
            .unwrap();
    })
    .await;
    let knows = |cx: &mut TestAppContext| {
        [ZOE, HOME, "ann@example.org"]
            .map(|email| cx.update(|cx| demo.mail.read(cx).store().knows(email).unwrap()))
    };
    let save = |edited: Option<&mail_store::KeptContact>, emails: &[&str], cx: &mut TestAppContext| {
        let zoe = contact("Zoe Marsh", emails);
        let id = demo
            .mail
            .update(cx, |mail, cx| mail.save_contact(edited, &zoe, cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|cx| demo.mail.read(cx).store().book_contact(id).unwrap().unwrap())
    };
    let added = save(None, &[ZOE], cx);
    assert_eq!(
        knows(cx),
        [true, false, false],
        "a file says nothing of whom the user knows"
    );
    let removing = cx.update(|cx| demo.mail.read(cx).remove_known_sender(ZOE.into(), cx));
    removing.await.unwrap();
    save(Some(&added), &[ZOE, HOME], cx);
    assert_eq!(knows(cx), [false, true, false], "only the new address is added");
}

#[gpui_kit::test]
async fn what_is_wrong_with_a_contact_is_in_view_in_a_low_window(cx: &mut TestAppContext) {
    let demo = open(cx, |_| {}).await;
    cx.simulate_window_resize(demo.window, theme::narrow_window_size());
    press_button(&demo, cx, "new-contact");
    type_text(&demo, cx, "Maya Chen");
    press(&demo, cx, "tab");
    type_text(&demo, cx, "maya.northstar.example");
    press(&demo, cx, "enter");
    for id in ["contact-field-email-0", "contact-failed", "save-contact"] {
        let shown = find(&demo, cx, id).is_some_and(|found| found.visible());
        assert!(shown, "{id}");
    }
}

#[gpui_kit::test]
async fn the_keyboard_alone_goes_through_the_contacts(cx: &mut TestAppContext) {
    let demo = open(cx, |store| {
        for name in ["Ada", "Bea", "Cleo"] {
            store.add_to_book(&contact(name, &[])).unwrap();
        }
    })
    .await;
    let mut shown = vec![says(&demo, cx, "contact-name")];
    for key in ["j", "j", "k"] {
        press(&demo, cx, key);
        shown.push(says(&demo, cx, "contact-name"));
    }
    assert_eq!(
        shown.iter().map(Option::as_deref).collect::<Vec<_>>(),
        [Some("Ada"), Some("Bea"), Some("Cleo"), Some("Bea")]
    );

    press(&demo, cx, "/");
    type_text(&demo, cx, "cl");
    let found = says(&demo, cx, "contact-name");
    press(&demo, cx, "escape");
    let everyone = says(&demo, cx, "contacts-status");
    press_button(&demo, cx, "new-contact");
    press(&demo, cx, "escape");
    let back = (
        find(&demo, cx, "contact-form-title").is_some(),
        says(&demo, cx, "contact-name"),
    );
    press(&demo, cx, "escape");
    assert_eq!(
        (found.as_deref(), everyone.as_deref()),
        (Some("Cleo"), Some("3 people"))
    );
    assert_eq!(back, (false, Some("Cleo".to_owned())));
    assert!(
        find(&demo, cx, "contacts").is_none(),
        "Esc leads back to the mail"
    );
}

#[gpui_kit::test]
async fn the_sender_of_a_message_is_added_from_the_reader(cx: &mut TestAppContext) {
    let demo = Demo::open_on(cx, |store| {
        demo::seed(store, 0).unwrap();
        demo::deliver(store, demo::PHOTOS).unwrap();
    })
    .await;
    draw(&demo, cx);
    press_button(&demo, cx, "reader-avatar");
    press_button(&demo, cx, "add-to-contacts");
    let said = says(&demo, cx, "sender-kept");
    let offered = find(&demo, cx, "add-to-contacts").is_some();
    assert_eq!((said.as_deref(), offered), (Some("In your contacts"), false));
    assert_eq!(kept(&demo, cx), [contact("Grace Hopper", &["grace@example.org"])]);
}

#[gpui_kit::test]
async fn write_opens_a_message_to_the_contact_that_stays_theirs_beside_a_new_one(cx: &mut TestAppContext) {
    let demo = Demo::open_on(cx, |store| {
        demo::seed(store, 2).unwrap();
        store
            .add_to_book(&contact("Zoe Marsh", &["zoe@example.org"]))
            .unwrap();
    })
    .await;
    let new_message = |cx: &mut TestAppContext| {
        demo.run(cx, &|inbox, window, cx| {
            inbox.new_message(&NewMessage, window, cx);
        });
        draw(&demo, cx);
    };
    let front = |cx: &mut TestAppContext| {
        let draft = cx.update(|cx| {
            let open = demo.inbox.read(cx).compose().expect("a message is open");
            open.read(cx).draft(cx)
        });
        (draft.id, draft.to)
    };
    new_message(cx);
    let blank = front(cx);
    press(&demo, cx, "escape");
    go_to_contacts(&demo, cx);
    press_button(&demo, cx, "write-zoe@example.org");
    let theirs = front(cx);
    let zoe = Address {
        name: Some("Zoe Marsh".to_owned()),
        email: "zoe@example.org".to_owned(),
    };
    assert_eq!((&blank.1, &theirs.1), (&vec![], &vec![zoe]));
    assert_ne!(blank.0, theirs.0);

    new_message(cx);
    assert_eq!(front(cx), blank, "a new message is still to nobody");
    press(&demo, cx, keys::NEXT_DRAFT);
    assert_eq!(front(cx), theirs, "nobody wrote in it, and it is still to them");
}

#[gpui_kit::test]
async fn a_file_of_contacts_is_imported_and_exported(cx: &mut TestAppContext) {
    let demo = open(cx, |_| ()).await;
    let directory = tempfile::tempdir().unwrap();
    let [from, all, one] = ["from.vcf", "all.vcf", "one.vcf"].map(|name| directory.path().join(name));
    std::fs::write(&from, demo::CONTACTS).unwrap();
    press_button(&demo, cx, "first-import");
    cx.simulate_path_prompt_response(move |_| Some(vec![from]));
    draw(&demo, cx);
    assert_eq!(says(&demo, cx, "contacts-status").as_deref(), Some("9 people"));

    let screen = cx.update(|cx| demo.inbox.read(cx).contacts().cloned()).unwrap();
    for (one_only, to) in [(false, &all), (true, &one)] {
        cx.update_window(demo.window, |_, window, cx| {
            screen.update(cx, |screen, cx| {
                let shown = screen.shown.as_ref().map(|shown| shown.kept.clone());
                screen.export(shown.filter(|_| one_only).as_ref(), window, cx);
            });
        })
        .unwrap();
        let to = to.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        cx.run_until_parked();
    }
    let cards = |path| mail_mime::vcard::cards(&std::fs::read_to_string(path).unwrap()).len();
    assert_eq!((cards(&all), cards(&one)), (9, 1));
}

#[gpui_kit::test]
async fn contacts_sync_is_turned_on_and_off_in_settings(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let book = r#"<multistatus xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><response><href>/book/</href>
        <propstat><prop><resourcetype><collection/><C:addressbook/></resourcetype></prop>
        <status>HTTP/1.1 200 OK</status></propstat></response></multistatus>"#;
    let server = HttpServer::start(vec![("/book/".to_owned(), 207, book.as_bytes().to_vec())]);
    let demo = Demo::open_on(cx, |store| {
        demo::seed(store, 2).unwrap();
        let mut account = store.accounts().unwrap().remove(0);
        "127.0.0.1".clone_into(&mut account.host);
        store.save_account(&account).unwrap();
    })
    .await;
    let account = demo.mail.update(cx, |mail, _| {
        let account = mail.accounts()[0].account.clone();
        let passwords = &mail.profile.passwords;
        passwords
            .set(&account.host, &account.username, "correct horse")
            .unwrap();
        account.id
    });
    let id = |what: &str| SharedString::from(format!("{what}-{}", account.0));
    press(&demo, cx, keys::SETTINGS);
    press_button(&demo, cx, id("account"));
    press_button(&demo, cx, id("sync-contacts"));
    wait_for(&demo, cx, |demo, cx| find(demo, cx, "contacts-server").is_some());
    assert_eq!(
        says(&demo, cx, id("contacts-failed")).as_deref(),
        Some("The server can't be reached.")
    );
    press(&demo, cx, keys::SELECT_ALL);
    type_text(&demo, cx, &format!("{}/book/", server.base()));
    cx.update_window(demo.window, |_, window, cx| {
        window.press("enter", cx);
        window.press("enter", cx);
    })
    .unwrap();
    wait_for(&demo, cx, |demo, cx| {
        says(demo, cx, id("contacts-sync")).is_some_and(|line| line.contains("Last synced"))
    });
    assert_eq!(
        server.requested(),
        ["/book/"; 2],
        "one search and one sync, though Enter was pressed twice"
    );

    let add = |demo: &Demo, cx: &mut TestAppContext, name: &str| {
        demo.mail
            .update(cx, |mail, cx| mail.save_contact(None, &contact(name, &[]), cx))
            .unwrap();
    };
    let sent = |server: &HttpServer| {
        let asked = server.requested();
        asked.iter().filter(|path| path.ends_with(".vcf")).count()
    };
    add(&demo, cx, "Ada");
    wait_for(&demo, cx, |_, _| sent(&server) > 0);
    wait_for(&demo, cx, |demo, cx| !syncing(demo, account, cx));

    press_button(&demo, cx, id("stop-contacts"));
    let before = server.requested().len();
    add(&demo, cx, "Bea");
    cx.run_until_parked();
    assert_eq!(server.requested().len(), before, "it asks the server no more");
    assert_eq!(names(&demo, cx), ["Ada", "Bea"], "the contacts stay");
    assert_eq!(
        says(&demo, cx, id("contacts-sync")).as_deref(),
        Some("Keep your contacts in step with this account's address book.")
    );
}

#[gpui_kit::test]
async fn a_sync_stopped_while_it_runs_reports_no_failure(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let demo = open(cx, |_| ()).await;
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let book = format!("http://{}/book/", silent.local_addr().unwrap());
    let account = demo.mail.update(cx, |mail, cx| {
        let account = mail.accounts()[0].account.clone();
        let passwords = &mail.profile.passwords;
        passwords
            .set(&account.host, &account.username, "correct horse")
            .unwrap();
        mail.store_mut()
            .set_contacts_server(account.id, Some(&book))
            .unwrap();
        mail.sync_contacts(cx);
        account.id
    });
    assert!(syncing(&demo, account, cx));
    demo.mail
        .update(cx, |mail, cx| mail.stop_contacts_sync(account, cx))
        .unwrap();
    drop(silent);
    wait_for(&demo, cx, |demo, cx| !syncing(demo, account, cx));
    let failed = cx.update(|cx| demo.mail.read(cx).contacts_sync().failed(account).cloned());
    assert_eq!(failed, None);
}

#[gpui_kit::test]
async fn a_refused_password_is_not_sent_again_until_the_user_says_so(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let server = HttpServer::answering(|_, _| (401, Vec::new()));
    let demo = open(cx, |_| ()).await;
    let account = demo.mail.update(cx, |mail, cx| {
        let account = mail.accounts()[0].account.clone();
        let passwords = &mail.profile.passwords;
        passwords
            .set(&account.host, &account.username, "correct horse")
            .unwrap();
        mail.store_mut()
            .set_contacts_server(account.id, Some(&format!("{}/book/", server.base())))
            .unwrap();
        mail.sync_contacts(cx);
        // An edit while the first sync runs.
        mail.save_contact(None, &contact("Bea", &[]), cx).unwrap();
        account.id
    });
    wait_for(&demo, cx, |demo, cx| !syncing(demo, account, cx));
    let failed = cx.update(|cx| demo.mail.read(cx).contacts_sync().failed(account).cloned());
    assert_eq!(failed, Some(mail_service::contacts::Error::SignIn));
    let asked = server.requested().len();
    assert_eq!(asked, 1);

    demo.mail.update(cx, |mail, cx| {
        mail.sync_contacts(cx);
        mail.save_contact(None, &contact("Ada", &[]), cx).unwrap();
    });
    assert!(!syncing(&demo, account, cx));
    cx.run_until_parked();
    assert_eq!(server.requested().len(), asked);

    demo.mail
        .update(cx, |mail, cx| mail.sync_contacts_of(account, cx));
    wait_for(&demo, cx, |demo, cx| !syncing(demo, account, cx));
    assert!(server.requested().len() > asked);
}

#[gpui_kit::test]
async fn a_keyring_that_fails_to_answer_is_named_and_the_next_sync_asks_it_again(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let server = HttpServer::answering(|_, _| (401, Vec::new()));
    let demo = open(cx, |_| ()).await;
    let account = demo.mail.update(cx, |mail, cx| {
        let account = mail.accounts()[0].account.clone();
        let passwords = &mail.profile.passwords;
        passwords
            .set(&account.host, &account.username, "correct horse")
            .unwrap();
        passwords.fail_next(&account.host, &account.username);
        mail.store_mut()
            .set_contacts_server(account.id, Some(&format!("{}/book/", server.base())))
            .unwrap();
        mail.sync_contacts(cx);
        account.id
    });
    let failed = |demo: &Demo, cx: &mut TestAppContext| {
        wait_for(demo, cx, |demo, cx| !syncing(demo, account, cx));
        let failed = cx.update(|cx| demo.mail.read(cx).contacts_sync().failed(account).cloned());
        reason(&failed.expect("the sync failed")).to_string()
    };
    assert_eq!(
        failed(&demo, cx),
        "The keyring didn't read the password: Platform failure: locked"
    );
    assert!(server.requested().is_empty());

    demo.mail
        .update(cx, |mail, cx| mail.save_contact(None, &contact("Ada", &[]), cx))
        .unwrap();
    assert_eq!(
        failed(&demo, cx),
        "The server didn't accept the account's password."
    );
    assert_eq!(server.requested().len(), 1);
}

fn syncing(demo: &Demo, account: AccountId, cx: &mut TestAppContext) -> bool {
    cx.update(|cx| demo.mail.read(cx).contacts_sync().running(account))
}

/// Waits, in real time, for the requests on a background thread to have led to `done`.
fn wait_for(demo: &Demo, cx: &mut TestAppContext, done: impl Fn(&Demo, &mut TestAppContext) -> bool) {
    for _ in 0..500 {
        draw(demo, cx);
        if done(demo, cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("it never came");
}

#[gpui_kit::test]
async fn an_address_shows_how_it_stands_with_its_key(cx: &mut TestAppContext) {
    let demo = open(cx, |store| {
        let emails = ["checked@example.org", "collected@example.org", "none@example.org"];
        for email in &emails[..2] {
            let key = TestKey::new(&[email]).public_key().to_bytes().unwrap();
            store.collect_autocrypt_key(email, &key, day(2_000)).unwrap();
            if *email == emails[0] {
                store.set_acceptance(email, &key, Acceptance::Verified).unwrap();
            }
        }
        store.add_to_book(&contact("Ada", &emails)).unwrap();
    })
    .await;
    let said = [0_usize, 1, 2].map(|at| says(&demo, cx, ("contact-key", at)));
    assert_eq!(
        said.each_ref().map(Option::as_deref),
        [
            Some("Encryption key: Checked"),
            Some("Encryption key: Not checked"),
            None
        ]
    );
}
