//! The address book synced with the local fixture, which serves CardDAV (ADR-0007).

use engine::{Account, AccountId, BookContact, Identities, Identity, Protocol, Secret, SmtpServer, TlsMode};
use fixture::{ALICE, HOST, HTTP_PORT, IMAPS_PORT, SMTPS_PORT};
use mail_service::contacts::{find_book, sync};
use mail_store::{Key, Store};
use tempfile::TempDir;

const ACCOUNT: AccountId = AccountId(1);

/// One of two computers with alice's account.
struct Computer {
    store: Store,
    _dir: TempDir,
}

impl Computer {
    fn new(book: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open_new(&dir.path().join("mail.db"), &Key::from_bytes([0x5a; 32])).unwrap();
        store
            .save_account(&Account {
                id: ACCOUNT,
                name: None,
                protocol: Protocol::Imap,
                host: HOST.into(),
                port: IMAPS_PORT,
                tls: TlsMode::Implicit,
                username: ALICE.email.into(),
                smtp: SmtpServer {
                    host: HOST.into(),
                    port: SMTPS_PORT,
                    tls: TlsMode::Implicit,
                    username: ALICE.email.into(),
                },
                identities: Identities::new(Identity {
                    name: None,
                    email: ALICE.email.into(),
                    reply_to: None,
                    signature: String::new(),
                }),
                oauth: None,
            })
            .unwrap();
        store.set_contacts_server(ACCOUNT, Some(book)).unwrap();
        Self { store, _dir: dir }
    }

    fn sync(&mut self) {
        sync(
            &mut self.store,
            ACCOUNT,
            ALICE.email,
            &Secret::from(ALICE.password),
        )
        .unwrap();
        assert!(self.store.waiting_contacts(ACCOUNT).unwrap().is_empty());
    }

    fn contacts(&self) -> Vec<BookContact> {
        let rows = self.store.book("").unwrap();
        rows.iter()
            .map(|row| self.store.book_contact(row.id).unwrap().unwrap().contact)
            .collect()
    }

    fn edit(&mut self, name: &str, change: impl FnOnce(&mut BookContact)) {
        let id = self.store.book(name).unwrap()[0].id;
        let mut contact = self.store.book_contact(id).unwrap().unwrap().contact;
        let before = contact.clone();
        change(&mut contact);
        self.store.edit_book_contact(id, &before, &contact).unwrap();
    }

    fn delete(&mut self, name: &str) {
        let id = self.store.book(name).unwrap()[0].id;
        self.store.delete_book_contact(id).unwrap();
    }
}

fn contact(name: &str, email: &str) -> BookContact {
    BookContact {
        name: name.to_owned(),
        emails: vec![email.to_owned()],
        phone: "+1 555 0100".to_owned(),
        organisation: "Studio; Übersee".to_owned(),
        notes: "Two\nlines, one <tag> & more".to_owned(),
    }
}

#[test]
fn contacts_stay_in_step_between_two_computers() {
    if !fixture::start() {
        return;
    }
    fixture::reset();
    let password = Secret::from(ALICE.password);
    let book = find_book(&format!("http://{HOST}:{HTTP_PORT}"), ALICE.email, &password).unwrap();
    let wrong = find_book(&book, ALICE.email, &Secret::from("wrong"));
    assert_eq!(wrong, Err(mail_service::contacts::Error::SignIn));

    let (mut desk, mut laptop) = (Computer::new(&book), Computer::new(&book));
    let (ada, bea, cy) = (
        contact("Ada", "ada@a.example"),
        contact("Bea", "bea@b.example"),
        contact("Cy", "cy@c.example"),
    );
    for one in [&ada, &bea, &cy] {
        desk.store.add_to_book(one).unwrap();
    }
    desk.sync();
    laptop.sync();
    assert_eq!(laptop.contacts(), [ada.clone(), bea.clone(), cy]);

    // Both change Ada, each something else, one deletes Bea while the other changes her, and Cy goes.
    desk.edit("ada", |ada| ada.phone = "+1 555 0111".to_owned());
    laptop.edit("ada", |ada| ada.emails.push("ada@home.example".to_owned()));
    desk.delete("bea");
    laptop.edit("bea", |bea| bea.notes = "Changed".to_owned());
    laptop.delete("cy");
    desk.sync();
    laptop.sync();
    desk.sync();
    let expected = [
        BookContact {
            emails: vec!["ada@a.example".to_owned(), "ada@home.example".to_owned()],
            phone: "+1 555 0111".to_owned(),
            ..ada
        },
        BookContact {
            notes: "Changed".to_owned(),
            ..bea
        },
    ];
    assert_eq!(desk.contacts(), expected);
    assert_eq!(laptop.contacts(), expected);

    // The server has the same card under an address of its own.
    let mut third = Computer::new(&book);
    let mut cards = String::new();
    let write = |card: &str| {
        cards.push_str(card);
        Ok::<_, mail_store::Error>(())
    };
    desk.store.export_cards(None, write).unwrap();
    third.store.import_cards(&cards).unwrap();
    third.sync();
    assert_eq!(third.contacts(), expected);
    desk.sync();
    assert_eq!(desk.contacts(), expected);

    // Contacts from before the sync go to the server too, once each.
    let mut fourth = Computer::new(&book);
    fourth.store.set_contacts_server(ACCOUNT, None).unwrap();
    fourth.store.import_cards(&cards).unwrap();
    let dee = contact("Dee", "dee@d.example");
    fourth.store.add_to_book(&dee).unwrap();
    fourth.store.set_contacts_server(ACCOUNT, Some(&book)).unwrap();
    fourth.sync();
    desk.sync();
    let expected = [&expected[..], &[dee]].concat();
    assert_eq!(fourth.contacts(), expected);
    assert_eq!(desk.contacts(), expected);
}
