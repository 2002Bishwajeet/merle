use engine::{Account, BookContact, Identities, Identity, Protocol, SmtpServer, TlsMode};
use fixture::HttpServer;
use mail_store::Key;
use tempfile::TempDir;

use super::*;

const ACCOUNT: AccountId = AccountId(1);

fn store() -> (TempDir, Store) {
    let dir = TempDir::new().unwrap();
    let mut store = Store::open_new(&dir.path().join("mail.db"), &Key::from_bytes([0x5a; 32])).unwrap();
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
    let cards = dav.cards(&[format!("{}/book/ada.vcf", server.base())]).unwrap();
    assert_eq!(mail_mime::vcard::read(&cards[0].card).unwrap().name, "Ada & Co");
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
    let ada = BookContact {
        name: "Ada".to_owned(),
        ..BookContact::default()
    };
    store.add_to_book(&ada).unwrap();
    assert_eq!(
        sync(&mut store, ACCOUNT, "me", &password()),
        Err(Error::Unreachable)
    );
    assert_eq!(store.waiting_cards(ACCOUNT).unwrap().len(), 1);
}
