use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use engine::{Account, BookContact, Identities, Identity, Protocol, SmtpServer, TlsMode};
use fixture::HttpServer;
use mail_store::Key;
use tempfile::TempDir;

use super::*;

const ACCOUNT: AccountId = AccountId(1);

fn key() -> Key {
    Key::from_bytes([0x5a; 32])
}

fn contact(name: &str) -> BookContact {
    BookContact {
        name: name.to_owned(),
        ..BookContact::default()
    }
}

fn store() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open_new(&dir.path().join("mail.db"), &key()).unwrap();
    let server = SmtpServer {
        host: "mail.example".to_owned(),
        port: 465,
        tls: TlsMode::Implicit,
        username: "me".to_owned(),
    };
    let account = Account {
        id: ACCOUNT,
        name: None,
        protocol: Protocol::Imap,
        host: server.host.clone(),
        port: 993,
        tls: server.tls,
        username: server.username.clone(),
        smtp: server,
        identities: Identities::new(Identity {
            name: None,
            email: "me@mail.example".to_owned(),
            reply_to: None,
            signature: String::new(),
        }),
        oauth: None,
    };
    store.save_account(&account).unwrap();
    (dir, store)
}

fn multistatus(responses: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><multistatus xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav">{responses}</multistatus>"#
    )
    .into_bytes()
}

fn response(href: &str, prop: &str) -> String {
    format!(
        "<response><href>{href}</href><propstat><prop>{prop}</prop><status>HTTP/1.1 200 OK</status></propstat>
         <propstat><prop><displayname/></prop><status>HTTP/1.1 404 Not Found</status></propstat></response>"
    )
}

const BOOK: &str = "<resourcetype><collection/><C:addressbook/></resourcetype>";
const READ_ONLY: &str =
    "<current-user-privilege-set><privilege><read/></privilege></current-user-privilege-set>";

fn password() -> Secret {
    Secret::from("secret")
}

#[test]
fn the_address_book_is_found_from_the_name_of_its_server() {
    let home = "<C:addressbook-home-set><href>/dav/a%40b/</href></C:addressbook-home-set>";
    let books = [
        response("/dav/a%40b/", "<resourcetype><collection/></resourcetype>"),
        response("/dav/a%40b/system/", &format!("{BOOK}{READ_ONLY}")),
        response("/dav/a%40b/people/", BOOK),
    ];
    let principal = "<current-user-principal><href>/me/</href></current-user-principal>";
    let server = HttpServer::start(vec![
        ("/.well-known/carddav".to_owned(), 301, Vec::new()),
        (
            "/redirected".to_owned(),
            207,
            multistatus(&response("/redirected", principal)),
        ),
        ("/me/".to_owned(), 207, multistatus(&response("/me/", home))),
        ("/dav/a%40b/".to_owned(), 207, multistatus(&books.concat())),
    ]);
    let found = find_book(&server.base(), "a@b", &password());
    assert_eq!(found, Ok(format!("{}/dav/a@b/people/", server.base())));
}

#[test]
fn the_password_goes_only_to_the_server_named() {
    let other = HttpServer::start(vec![(
        "/book/".to_owned(),
        207,
        multistatus(&response("/book/", BOOK)),
    )]);
    let elsewhere = format!("{}/book/", other.base());
    let home = format!("<C:addressbook-home-set><href>{elsewhere}</href></C:addressbook-home-set>");
    let server = HttpServer::start(vec![(
        "/dav/".to_owned(),
        207,
        multistatus(&response("/dav/", &home)),
    )]);
    let start = format!("{}/dav/", server.base());
    assert_eq!(
        find_book(&start, "me", &password()),
        Err(Error::Elsewhere(elsewhere.clone()))
    );
    assert!(other.requested().is_empty());
    assert_eq!(find_book(&elsewhere, "me", &password()), Ok(elsewhere));

    for plain in [
        "http://dav.example/",
        "ftp://127.0.0.1/",
        "https://me:secret@dav.example/",
        "",
        "a b",
    ] {
        assert_eq!(
            find_book(plain, "me", &password()),
            Err(Error::Address),
            "{plain}"
        );
    }
}

#[test]
fn what_is_logged_of_an_error_leaves_out_the_url_it_was_sent_to() {
    let error = Error::Elsewhere("https://dav.example/books/alice@example.org/".to_owned());
    assert_eq!(error.to_string(), "the contacts are on another server");
}

#[test]
fn an_incomplete_answer_removes_no_contact() {
    let card = "BEGIN:VCARD\nVERSION:3.0\nUID:ada\nFN:Ada &amp; Co\nEND:VCARD\n";
    let listed = [
        response("/book/", BOOK),
        response("/book/ada.vcf", "<getetag>\"1\"</getetag>"),
    ];
    let full = response(
        "/book/ada.vcf",
        &format!("<getetag>\"1\"</getetag><C:address-data>{card}</C:address-data>"),
    );
    let (_dir, mut store) = store();
    let mut answers = |listing: Vec<u8>, status: u16| {
        // The multiget goes to the same URL as the listing, so it is answered from a server of its own.
        let server = HttpServer::start(vec![("/book/".to_owned(), status, listing)]);
        store
            .set_contacts_server(ACCOUNT, Some(&format!("{}/book/", server.base())))
            .unwrap();
        let dav = Dav::new(&format!("{}/book/", server.base()), "me", &password()).unwrap();
        (dav.versions(), sync(&mut store, ACCOUNT, "me", &password()))
    };
    let whole = multistatus(&listed.concat());
    let (versions, _) = answers(whole.clone(), 207);
    assert_eq!(versions.unwrap().len(), 1);
    let cut = whole[..whole.len() - 20].to_vec();
    let truncated =
        "<response><href>/book/</href><status>HTTP/1.1 507 Insufficient Storage</status></response>";
    for (listing, status, error) in [
        (cut, 207, Error::Incomplete),
        (multistatus(""), 207, Error::Incomplete),
        (multistatus(&listed[1]), 207, Error::Incomplete),
        (
            multistatus(&[&listed[0], &listed[1], truncated].concat()),
            207,
            Error::Incomplete,
        ),
        (
            b"<html><body>Welcome</body></html>".to_vec(),
            207,
            Error::Incomplete,
        ),
        (Vec::new(), 200, Error::Status(200)),
        (Vec::new(), 401, Error::SignIn),
        (Vec::new(), 503, Error::Status(503)),
    ] {
        assert_eq!(answers(listing, status), (Err(error.clone()), Err(error)));
    }

    let server = HttpServer::start(vec![("/book/".to_owned(), 207, multistatus(&full))]);
    let dav = Dav::new(&format!("{}/book/", server.base()), "me", &password()).unwrap();
    let answer = dav.cards(&[format!("{}/book/ada.vcf", server.base())]).unwrap();
    let Answer::Cards(cards) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(
        mail_mime::vcard::read(&cards.served[0].card).unwrap().name,
        "Ada & Co"
    );
}

#[test]
fn cards_with_large_photos_all_arrive_and_hold_up_nothing() {
    let card = |name: &str, photo: usize| {
        let photo = "A".repeat(photo);
        format!(
            "BEGIN:VCARD\nVERSION:3.0\nUID:{name}\nFN:{name}\nPHOTO;ENCODING=b;TYPE=JPEG:{photo}\nEND:VCARD\n"
        )
    };
    let mut names: Vec<String> = (10..34).map(|n| n.to_string()).collect();
    let mut cards: BTreeMap<String, String> = names
        .iter()
        .map(|name| (format!("/book/{name}.vcf"), card(name, 3 << 19)))
        .collect();
    let group = "BEGIN:VCARD\nVERSION:4.0\nKIND:group\nFN:Friends\nEND:VCARD\n";
    cards.insert("/book/15-too-long.vcf".to_owned(), card("Too long", 9 << 20));
    cards.insert("/book/16-not-kept.vcf".to_owned(), card("Not kept", 5 << 20));
    cards.insert("/book/17-group.vcf".to_owned(), group.to_owned());
    let multigets = Arc::new(AtomicUsize::new(0));
    let asked_for = multigets.clone();
    let shrunk = Arc::new(AtomicBool::new(false));
    let shrinks = shrunk.clone();
    let small = card("35", 1);
    let server = HttpServer::answering(move |path, body| {
        if path != "/book/" {
            cards.insert(path.to_owned(), body.to_owned());
            return (201, Vec::new());
        }
        if shrinks.load(Relaxed) {
            cards.insert("/book/15-too-long.vcf".to_owned(), small.clone());
        }
        let etag = |card: &str| format!("<getetag>\"{}\"</getetag>", card.len());
        let answers: String = if body.contains("addressbook-multiget") {
            asked_for.fetch_add(1, Relaxed);
            let asked = cards
                .iter()
                .filter(|(path, _)| body.contains(&format!(">{path}<")));
            asked
                .map(|(path, card)| {
                    let etag = etag(card);
                    response(path, &format!("{etag}<C:address-data>{card}</C:address-data>"))
                })
                .collect()
        } else {
            let listed = cards.iter().map(|(path, card)| response(path, &etag(card)));
            std::iter::once(response("/book/", BOOK)).chain(listed).collect()
        };
        (207, multistatus(&answers))
    });
    let (_dir, mut store) = store();
    store
        .set_contacts_server(ACCOUNT, Some(&format!("{}/book/", server.base())))
        .unwrap();
    store.add_to_book(&contact("Ada")).unwrap();

    assert_eq!(sync(&mut store, ACCOUNT, "me", &password()), Ok(()));
    let kept =
        |store: &Store| -> Vec<String> { store.book("").unwrap().into_iter().map(|row| row.name).collect() };
    names.push("Ada".to_owned());
    assert_eq!(kept(&store), names);
    assert!(store.waiting_contacts(ACCOUNT).unwrap().is_empty());

    multigets.store(0, Relaxed);
    assert_eq!(sync(&mut store, ACCOUNT, "me", &password()), Ok(()));
    assert_eq!(
        multigets.load(Relaxed),
        0,
        "nothing changed, so no card is asked for"
    );

    shrunk.store(true, Relaxed);
    assert_eq!(sync(&mut store, ACCOUNT, "me", &password()), Ok(()));
    names.insert(names.len() - 1, "35".to_owned());
    assert_eq!((multigets.load(Relaxed), kept(&store)), (1, names));
}

#[test]
fn a_card_the_server_cannot_give_holds_up_nothing_and_loses_no_contact() {
    let etag = "<getetag>\"1\"</getetag>";
    let failed =
        |path: &str| format!("<response><href>{path}</href><status>HTTP/1.1 500 Failed</status></response>");
    let refused = move |path: &str| {
        format!(
            "<response><href>{path}</href>
             <propstat><prop>{etag}</prop><status>HTTP/1.1 200 OK</status></propstat>
             <propstat><prop><C:address-data/></prop><status>HTTP/1.1 403 Forbidden</status></propstat></response>"
        )
    };
    // The server can't give back a contact written here either.
    let mut listed: Vec<String> = (10..40).map(|n| format!("/book/{n}.vcf")).collect();
    let server = HttpServer::answering(move |path, body| {
        if path != "/book/" {
            listed.push(path.to_owned());
            return (201, Vec::new());
        }
        if !body.contains("addressbook-multiget") {
            let listed = listed.iter().map(|path| response(path, etag));
            let all: String = std::iter::once(response("/book/", BOOK)).chain(listed).collect();
            return (207, multistatus(&all));
        }
        let asked = listed.iter().filter(|path| body.contains(&format!(">{path}<")));
        let answers: String = asked
            .map(|path| {
                let name = path.trim_start_matches("/book/").trim_end_matches(".vcf");
                match name {
                    "11" => refused(path),
                    _ if name == "10" || name.len() > 2 => failed(path),
                    _ => {
                        let card = format!("BEGIN:VCARD\nVERSION:3.0\nUID:{name}\nFN:{name}\nEND:VCARD\n");
                        response(path, &format!("{etag}<C:address-data>{card}</C:address-data>"))
                    }
                }
            })
            .collect();
        (207, multistatus(&answers))
    });
    let (_dir, mut store) = store();
    store
        .set_contacts_server(ACCOUNT, Some(&format!("{}/book/", server.base())))
        .unwrap();
    store.add_to_book(&contact("Ada")).unwrap();

    let names: Vec<String> = (12..40)
        .map(|n| n.to_string())
        .chain(["Ada".to_owned()])
        .collect();
    for sync_again in [false, true] {
        assert_eq!(sync(&mut store, ACCOUNT, "me", &password()), Ok(()));
        let kept: Vec<String> = store.book("").unwrap().into_iter().map(|row| row.name).collect();
        assert_eq!(kept, names, "again: {sync_again}");
        assert!(store.waiting_contacts(ACCOUNT).unwrap().is_empty());
    }
}

#[test]
fn a_card_that_cannot_be_read_holds_up_neither_the_others_nor_what_waits() {
    let mut cards: BTreeMap<String, Vec<u8>> = (10..40)
        .map(|n| {
            let name = match n {
                11 => b"11&#0;".to_vec(),
                12 => b"12\xff".to_vec(),
                n => n.to_string().into_bytes(),
            };
            let card = [b"BEGIN:VCARD\nVERSION:3.0\nFN:", &*name, b"\nEND:VCARD\n"].concat();
            (format!("/book/{n}.vcf"), card)
        })
        .collect();
    let (sent, received) = std::sync::mpsc::channel();
    let server = HttpServer::answering(move |path, body| {
        if path != "/book/" {
            // The server can't give back a contact written here either.
            cards.insert(path.to_owned(), b"&#0;".to_vec());
            sent.send(body.to_owned()).unwrap();
            return (201, Vec::new());
        }
        let etag = "<getetag>\"1\"</getetag>";
        if !body.contains("addressbook-multiget") {
            let listed = cards.keys().map(|path| response(path, etag));
            let all: String = std::iter::once(response("/book/", BOOK)).chain(listed).collect();
            return (207, multistatus(&all));
        }
        let asked = cards
            .iter()
            .filter(|(path, _)| body.contains(&format!(">{path}<")));
        let mut answer = multistatus("");
        let end = answer.split_off(answer.len() - "</multistatus>".len());
        for (path, card) in asked {
            let around = response(path, &format!("{etag}<C:address-data>|</C:address-data>"));
            let (before, after) = around.split_once('|').unwrap();
            answer.extend([before.as_bytes(), card, after.as_bytes()].concat());
        }
        answer.extend(end);
        (207, answer)
    });
    let (_dir, mut store) = store();
    store
        .set_contacts_server(ACCOUNT, Some(&format!("{}/book/", server.base())))
        .unwrap();
    store.add_to_book(&contact("Ada")).unwrap();

    let names: Vec<String> = ["10".to_owned(), "12\u{fffd}".to_owned()]
        .into_iter()
        .chain((13..40).map(|n| n.to_string()))
        .chain(["Ada".to_owned()])
        .collect();
    for _ in 0..2 {
        assert_eq!(sync(&mut store, ACCOUNT, "me", &password()), Ok(()));
        let kept: Vec<String> = store.book("").unwrap().into_iter().map(|row| row.name).collect();
        assert_eq!(kept, names);
        assert!(store.waiting_contacts(ACCOUNT).unwrap().is_empty());
    }
    let written: Vec<String> = received.try_iter().collect();
    assert_eq!(written.len(), 1);
    assert!(written[0].contains("FN:Ada"));
}

#[test]
fn a_server_that_is_gone_leaves_the_contacts_and_what_waits() {
    let (_dir, mut store) = store();
    let gone = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    store
        .set_contacts_server(ACCOUNT, Some(&format!("http://{gone}/book/")))
        .unwrap();
    store.add_to_book(&contact("Ada")).unwrap();
    assert_eq!(
        sync(&mut store, ACCOUNT, "me", &password()),
        Err(Error::Unreachable)
    );
    assert_eq!(store.waiting_contacts(ACCOUNT).unwrap().len(), 1);
}

#[test]
fn a_contact_the_server_fails_on_does_not_hold_up_the_rest() {
    for (status, sent, left) in [(500, 3, 1), (423, 3, 1), (429, 1, 3)] {
        let mut kept: Option<(String, String)> = None;
        let mut first = true;
        let server = HttpServer::answering(move |path, body| {
            if path != "/book/" {
                if std::mem::take(&mut first) {
                    return (status, Vec::new());
                }
                kept = Some((path.to_owned(), body.to_owned()));
                return (201, Vec::new());
            }
            let answers = match &kept {
                Some((path, card)) if body.contains("addressbook-multiget") => response(
                    path,
                    &format!("<getetag>\"1\"</getetag><C:address-data>{card}</C:address-data>"),
                ),
                _ => response("/book/", BOOK),
            };
            (207, multistatus(&answers))
        });
        let (_dir, mut store) = store();
        store
            .set_contacts_server(ACCOUNT, Some(&format!("{}/book/", server.base())))
            .unwrap();
        for name in ["Ada", "Bea", "Cy"] {
            store.add_to_book(&contact(name)).unwrap();
        }
        let synced = sync(&mut store, ACCOUNT, "me", &password());
        assert_eq!(synced, Err(Error::Status(status)));
        let asked = server.requested();
        let asked = asked.iter().filter(|path| path.ends_with(".vcf")).count();
        let waiting = store.waiting_contacts(ACCOUNT).unwrap().len();
        assert_eq!((asked, waiting), (sent, left), "{status}");
        assert_eq!(store.book("").unwrap().len(), 3, "{status}");
    }
}

#[test]
fn what_the_user_does_during_an_upload_counts_for_the_contacts_still_to_be_sent() {
    let deletes: fn(&mut Store) = |store| {
        let bea = store.book("bea").unwrap()[0].id;
        store.delete_book_contact(bea).unwrap();
    };
    let stops: fn(&mut Store) = |store| store.set_contacts_server(ACCOUNT, None).unwrap();
    let moves: fn(&mut Store) = |store| {
        store
            .set_contacts_server(ACCOUNT, Some("https://new.example/book/"))
            .unwrap();
        store.add_to_book(&contact("Cy")).unwrap();
    };
    for (what, does, left) in [
        ("deletes a contact", deletes, 1),
        ("stops the sync", stops, 2),
        ("syncs with another server", moves, 3),
    ] {
        let (dir, mut store) = store();
        let database = dir.path().join("mail.db");
        let mut does = Some(does);
        let server = HttpServer::answering(move |path, _| {
            if path == "/book/" {
                return (207, multistatus(&response("/book/", BOOK)));
            }
            if let Some(does) = does.take() {
                does(&mut Store::open(&database, &key()).unwrap());
            }
            (403, Vec::new())
        });
        store
            .set_contacts_server(ACCOUNT, Some(&format!("{}/book/", server.base())))
            .unwrap();
        for name in ["Ada", "Bea"] {
            store.add_to_book(&contact(name)).unwrap();
        }
        let synced = sync(&mut store, ACCOUNT, "me", &password());
        assert_eq!(synced, Err(Error::Refused), "{what}");
        let sent = server.requested();
        let sent = sent.iter().filter(|path| path.ends_with(".vcf")).count();
        assert_eq!((sent, store.book("").unwrap().len()), (1, left), "{what}");
    }
}

#[test]
fn a_server_started_again_during_the_first_sync_is_sent_none_of_its_own_contacts() {
    let (dir, mut store) = store();
    let database = dir.path().join("mail.db");
    let base = Arc::new(OnceLock::new());
    let started_at = base.clone();
    let names: Vec<String> = (100..101 + BATCH).map(|n| n.to_string()).collect();
    let listed = names.clone();
    let mut multigets = 0;
    let server = HttpServer::answering(move |path, body| {
        if path != "/book/" {
            return (201, Vec::new());
        }
        let etag = "<getetag>\"1\"</getetag>";
        let href = |name: &str| format!("/book/{name}.vcf");
        if !body.contains("addressbook-multiget") {
            let listed = listed.iter().map(|name| response(&href(name), etag));
            let all: String = std::iter::once(response("/book/", BOOK)).chain(listed).collect();
            return (207, multistatus(&all));
        }
        multigets += 1;
        if multigets == 2 {
            Store::open(&database, &key())
                .unwrap()
                .set_contacts_server(ACCOUNT, started_at.get().map(String::as_str))
                .unwrap();
        }
        let asked = listed
            .iter()
            .filter(|name| body.contains(&format!(">{}<", href(name))));
        let answers: String = asked
            .map(|name| {
                let card = format!("BEGIN:VCARD\nVERSION:3.0\nUID:{name}\nFN:{name}\nEND:VCARD\n");
                let prop = format!("{etag}<C:address-data>{card}</C:address-data>");
                response(&href(name), &prop)
            })
            .collect();
        (207, multistatus(&answers))
    });
    let book = base.get_or_init(|| format!("{}/book/", server.base()));
    store.set_contacts_server(ACCOUNT, Some(book)).unwrap();

    assert_eq!(sync(&mut store, ACCOUNT, "me", &password()), Ok(()));
    let asked = server.requested();
    assert_eq!(
        asked, ["/book/"; 3],
        "the list and two multigets, and no card is sent"
    );
    let kept: Vec<String> = store.book("").unwrap().into_iter().map(|row| row.name).collect();
    assert_eq!(kept, names);
}

#[test]
fn a_contact_whose_sync_ended_is_given_to_the_other_account_that_syncs() {
    const NEXT: AccountId = AccountId(2);
    let (_dir, mut store) = store();
    let next = Account {
        id: NEXT,
        ..store.accounts().unwrap().remove(0)
    };
    store.save_account(&next).unwrap();
    let server = HttpServer::answering(|path, _| match path {
        "/book/" => (207, multistatus(&response("/book/", BOOK))),
        _ => (403, Vec::new()),
    });
    store
        .set_contacts_server(NEXT, Some(&format!("{}/book/", server.base())))
        .unwrap();
    store
        .set_contacts_server(ACCOUNT, Some("https://dav.example/book/"))
        .unwrap();
    store.add_to_book(&contact("Ada")).unwrap();
    store.set_contacts_server(ACCOUNT, None).unwrap();

    let synced = sync(&mut store, NEXT, "me", &password());
    assert_eq!(synced, Err(Error::Refused));
    let sent = server.requested();
    assert_eq!(sent.iter().filter(|path| path.ends_with(".vcf")).count(), 1);
}

#[test]
fn an_export_replaces_the_file_before_only_once_it_is_whole() {
    let (dir, mut store) = store();
    let ada = store.add_to_book(&contact("Ada")).unwrap();
    store.add_to_book(&contact("Bea")).unwrap();
    let to = dir.path().join("contacts.vcf");
    let before = dir.path().join("before.vcf");
    std::fs::write(&to, "the backup before").unwrap();
    std::fs::hard_link(&to, &before).unwrap();

    export(&store, None, &to).unwrap();
    let cards = || mail_mime::vcard::cards(&std::fs::read_to_string(&to).unwrap()).len();
    assert_eq!(cards(), 2);
    assert_eq!(
        std::fs::read_to_string(&before).unwrap(),
        "the backup before",
        "it is never written over"
    );
    export(&store, Some(ada), &to).unwrap();
    assert_eq!(cards(), 1);
}
