//! What is done with many conversations at once, and with the tabs over the Inbox.

use std::time::{Duration, SystemTime};

use engine::{Category, CategoryStore as _, MailboxRole};
use mail_store::{Key, Store};
use mobile_core::{
    Chosen, FolderRole, ListAction, Listed, MailError, MailRule, MailStore, TabSettings, ThreadSummary,
};
use tempfile::TempDir;

const HOUR: Duration = Duration::from_secs(3600);

struct Phone {
    directory: TempDir,
    store: MailStore,
}

impl Phone {
    /// With `count` conversations in the Inbox of its one account.
    fn with(count: u32) -> Self {
        let directory = TempDir::new().unwrap();
        let path = directory.path().join("mail.db");
        let store = MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap();
        store.add_sample_mail(count).unwrap();
        Self { directory, store }
    }

    /// The store itself, as a sync opens it beside the app.
    fn beside(&self) -> Store {
        Store::open(
            &self.directory.path().join("mail.db"),
            &Key::from_bytes([0x11; 32]),
        )
        .unwrap()
    }

    fn folder(&self, role: FolderRole) -> u64 {
        let mut folders = self.store.folders().unwrap().into_iter();
        folders.find(|folder| folder.role == role).unwrap().id
    }

    fn listed(&self, role: FolderRole) -> Vec<Chosen> {
        chosen(self.store.conversations(self.folder(role), None).unwrap())
    }

    fn rows(&self, chosen: &[Chosen]) -> Vec<ThreadSummary> {
        chosen
            .chunks(200)
            .flat_map(|page| self.store.rows(page.to_vec()).unwrap())
            .collect()
    }

    fn from(&self, name: &str) -> Chosen {
        let listed = self.listed(FolderRole::Inbox);
        let rows = self.rows(&listed);
        let place = rows.iter().position(|row| row.person.name.starts_with(name));
        listed[place.unwrap()]
    }

    /// How many changes wait for the server.
    fn waiting(&self) -> usize {
        let mut store = self.beside();
        let account = store.accounts().unwrap()[0].id;
        let mut waiting = 0;
        while let Some(queued) = store.next_action(account).unwrap() {
            assert!(store.claim(queued.id).unwrap());
            store.dequeue(queued.id).unwrap();
            waiting += 1;
        }
        waiting
    }

    /// Files the Inbox by the tabs, as a sync does once woken.
    fn refile(&self) {
        let mut store = self.beside();
        let account = store.accounts().unwrap()[0].id;
        while store.file_due(account, 500).unwrap().filed > 0 {}
    }

    /// Another account, whose Inbox has one conversation, newer than any here.
    fn add_account(&self) -> Chosen {
        self.add_account_with("INBOX", Some(MailboxRole::Inbox))
    }

    /// Another account with one folder, which has one conversation, newer than any here.
    fn add_account_with(&self, name: &str, role: Option<MailboxRole>) -> Chosen {
        let mut store = self.beside();
        let mut account = store.accounts().unwrap().remove(0);
        account.username = "studio@example.net".to_owned();
        let account = store.add_account(&account).unwrap();
        let first = self.listed(FolderRole::Inbox)[0];
        let samples = store.accounts().unwrap()[0].id;
        let mailboxes = store.mailboxes(samples).unwrap().into_iter();
        let mut inboxes = mailboxes.filter(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
        let (_, mut folder) = inboxes.next().unwrap();
        (folder.name, folder.role) = (name.to_owned(), role);
        let folder = store.save_mailbox(account, &folder).unwrap();
        let newest = store
            .thread_messages(engine::MailboxId(first.folder), engine::ThreadId(first.thread))
            .unwrap()
            .pop()
            .unwrap();
        let mut envelope = store.message(newest.id).unwrap().unwrap().envelope;
        envelope.message_id = Some("studio@example.net".to_owned());
        envelope.in_reply_to = None;
        envelope.references.clear();
        envelope.date = envelope.date.map(|date| date + HOUR);
        let summary = engine::MessageSummary {
            uid: engine::Uid::new(1).unwrap(),
            flags: engine::Flags::default(),
            envelope,
            modseq: None,
        };
        let id = store.add_messages(folder, &[summary]).unwrap()[0];
        Chosen {
            folder: folder.0,
            thread: store.message(id).unwrap().unwrap().thread.0,
        }
    }

    /// Has a sync store the newest email of `chosen` once more under the number `uid`, as `change` leaves it.
    fn receive(&self, chosen: Chosen, uid: u32, change: impl FnOnce(&mut engine::Envelope)) {
        let mut store = self.beside();
        let folder = engine::MailboxId(chosen.folder);
        let messages = store.thread_messages(folder, engine::ThreadId(chosen.thread));
        let newest = messages.unwrap().pop().unwrap();
        let mut envelope = store.message(newest.id).unwrap().unwrap().envelope;
        change(&mut envelope);
        let summary = engine::MessageSummary {
            uid: engine::Uid::new(uid).unwrap(),
            flags: engine::Flags::default(),
            envelope,
            modseq: None,
        };
        store.add_messages(folder, &[summary]).unwrap();
    }

    /// Has a sync store an answer to the newest email of `chosen`.
    fn receive_answer(&self, chosen: Chosen, uid: u32) {
        self.receive(chosen, uid, |envelope| {
            envelope.in_reply_to = envelope.message_id.replace(format!("answer{uid}@example.org"));
        });
    }

    /// How many emails of `chosen` its folder's list has, and when the others come back.
    fn away(&self, chosen: Chosen) -> (u64, Vec<SystemTime>) {
        let here = self.rows(&[chosen]).iter().map(|row| row.messages).sum();
        let snoozed = self.store.snoozed().unwrap().into_iter();
        let snoozed = snoozed.filter(|away| (away.folder, away.row.id) == (chosen.folder, chosen.thread));
        (here, snoozed.map(|away| away.until).collect())
    }

    fn tab(&self, id: &str) -> TabSettings {
        let mut tabs = self.store.tab_settings().unwrap().into_iter();
        tabs.find(|tab| tab.id == id).unwrap()
    }

    fn shown(&self) -> Vec<String> {
        let tabs = self.store.tabs().unwrap().into_iter();
        tabs.map(|tab| tab.name).collect()
    }
}

fn chosen(listed: Vec<Listed>) -> Vec<Chosen> {
    let chosen = |listed: Listed| Chosen {
        folder: listed.folder,
        thread: listed.id,
    };
    listed.into_iter().map(chosen).collect()
}

fn refused<T>(outcome: Result<T, MailError>) -> String {
    match outcome {
        Err(MailError::CannotDo { why }) => why,
        Err(other) => panic!("another error: {other:?}"),
        Ok(_) => panic!("it was done"),
    }
}

/// In whole seconds, as the store keeps it.
fn in_an_hour() -> SystemTime {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
    SystemTime::UNIX_EPOCH + Duration::from_secs(now.as_secs()) + HOUR
}

fn from(address: &str) -> MailRule {
    MailRule::From {
        address: address.to_owned(),
        name: None,
    }
}

#[test]
fn two_hundred_conversations_move_as_one_change_and_come_back_with_one_undo() {
    let phone = Phone::with(230);
    let before = phone.listed(FolderRole::Inbox);
    let (picked, others) = before.split_at(200);
    let archive = phone.folder(FolderRole::Archive);
    for (action, role) in [
        (ListAction::Archive, FolderRole::Archive),
        (ListAction::Trash, FolderRole::Trash),
        (ListAction::Junk, FolderRole::Junk),
        (ListAction::Move { to: archive }, FolderRole::Archive),
    ] {
        let there = phone.listed(role).len();
        let change = phone.store.act_on(picked.to_vec(), &action).unwrap();
        assert_eq!(phone.listed(FolderRole::Inbox), others, "{action:?}");
        assert_eq!(phone.listed(role).len(), there + 200, "{action:?}");
        phone.store.undo(&change).unwrap();
        assert_eq!(phone.listed(FolderRole::Inbox), before, "{action:?}");
        assert_eq!(phone.waiting(), 0, "{action:?}");
    }
    phone.store.act_on(picked.to_vec(), &ListAction::Archive).unwrap();
    assert_eq!(phone.waiting(), 1);
}

#[test]
fn undoing_a_mark_leaves_those_that_had_it_before() {
    let phone = Phone::with(10);
    let all = phone.listed(FolderRole::Inbox);
    let marks = |phone: &Phone| -> Vec<(bool, bool)> {
        let rows = phone.rows(&all).into_iter();
        rows.map(|row| (row.unread, row.starred)).collect()
    };
    phone
        .store
        .set_starred(all[3].folder, all[3].thread, true)
        .unwrap();
    let before = marks(&phone);
    assert!(before.iter().any(|(unread, _)| *unread) && before.iter().any(|(unread, _)| !unread));

    for (action, done) in [
        (ListAction::Read { read: true }, (Some(false), None)),
        (ListAction::Read { read: false }, (Some(true), None)),
        (ListAction::Star { starred: true }, (None, Some(true))),
        (ListAction::Star { starred: false }, (None, Some(false))),
    ] {
        let change = phone.store.act_on(all.clone(), &action).unwrap();
        for ((unread, starred), before) in marks(&phone).into_iter().zip(&before) {
            let wanted = (done.0.unwrap_or(before.0), done.1.unwrap_or(before.1));
            assert_eq!((unread, starred), wanted, "{action:?}");
        }
        phone.store.undo(&change).unwrap();
        assert_eq!(marks(&phone), before, "{action:?}");
    }
}

#[test]
fn what_is_gone_is_passed_over_until_nothing_is_left() {
    let phone = Phone::with(10);
    let all = phone.listed(FolderRole::Inbox);
    let (first, second) = (all[0], all[1]);
    phone.store.archive(first.folder, first.thread).unwrap();
    phone
        .store
        .act_on(vec![first, second], &ListAction::Trash)
        .unwrap();
    assert_eq!(phone.listed(FolderRole::Inbox), all[2..]);
    assert_eq!(phone.listed(FolderRole::Trash).len(), 1);
    for action in [
        ListAction::Trash,
        ListAction::Read { read: true },
        ListAction::Snooze {
            until: SystemTime::now() + HOUR,
        },
        ListAction::File {
            tab: "updates".to_owned(),
        },
    ] {
        let gone = phone.store.act_on(vec![first, second], &action).err();
        assert!(matches!(gone, Some(MailError::Gone)), "{gone:?}");
    }
}

#[test]
fn many_are_snoozed_together_and_listed_with_when_they_come_back() {
    let phone = Phone::with(10);
    let all = phone.listed(FolderRole::Inbox);
    let soon = SystemTime::now() + HOUR;
    let row = phone.rows(&all[..1]).remove(0);
    phone.store.snooze(all[0].folder, all[0].thread, soon).unwrap();
    let both = vec![all[1], all[0]];
    let until = soon + HOUR;
    let change = phone.store.act_on(both, &ListAction::Snooze { until }).unwrap();
    assert_eq!(phone.listed(FolderRole::Inbox), all[2..]);
    assert_eq!(phone.store.snoozed().unwrap().len(), 2);

    // The one that was away already is away until its former time.
    phone.store.undo(&change).unwrap();
    assert_eq!(phone.listed(FolderRole::Inbox), all[1..]);
    let [away] = <[_; 1]>::try_from(phone.store.snoozed().unwrap()).unwrap();
    assert_eq!((away.folder, &away.row), (all[0].folder, &row));
    assert!(soon.duration_since(away.until).unwrap() < Duration::from_secs(1));

    let woken = phone.store.unsnooze(away.folder, away.row.id).unwrap();
    assert_eq!(phone.listed(FolderRole::Inbox), all);
    assert!(phone.store.snoozed().unwrap().is_empty());
    let again = phone.store.unsnooze(away.folder, away.row.id).err();
    assert!(matches!(again, Some(MailError::Gone)));
    phone.store.undo(&woken).unwrap();
    assert_eq!(phone.store.snoozed().unwrap(), [away]);
}

#[test]
fn every_inbox_is_one_list_and_is_acted_on_as_one() {
    let phone = Phone::with(10);
    let studio = phone.add_account();
    let bea = phone.listed(FolderRole::Inbox);
    let every = chosen(phone.store.all_inboxes(None).unwrap());
    assert_eq!(every, [&[studio][..], &bea].concat());
    let turned: Vec<Chosen> = every.iter().rev().copied().collect();
    for order in [&every, &turned] {
        let ids: Vec<u64> = phone.rows(order).iter().map(|row| row.id).collect();
        assert_eq!(ids, order.iter().map(|chosen| chosen.thread).collect::<Vec<_>>());
    }

    let change = phone
        .store
        .act_on(every.clone(), &ListAction::Read { read: true })
        .unwrap();
    assert!(phone.rows(&every).iter().all(|row| !row.unread));
    phone.store.undo(&change).unwrap();
    assert!(phone.rows(&[studio])[0].unread);

    // Refused for one, it is done to none.
    let to = phone.folder(FolderRole::Archive);
    let why = refused(phone.store.act_on(turned, &ListAction::Move { to }));
    assert_eq!(why, "Mail can't move to another account.");
    assert_eq!(chosen(phone.store.all_inboxes(None).unwrap()), every);
}

#[test]
fn mail_is_moved_to_a_tab_and_back() {
    let phone = Phone::with(10);
    let nora = phone.from("Nora");
    let was = phone.store.tab_of(nora.folder, nora.thread).unwrap();
    assert_ne!(was, "social");
    let file = |tab: &str| ListAction::File { tab: tab.to_owned() };
    let change = phone.store.act_on(vec![nora], &file("social")).unwrap();
    assert_eq!(phone.store.tab_of(nora.folder, nora.thread).unwrap(), "social");
    let social = phone
        .store
        .conversations(nora.folder, Some("social".to_owned()))
        .unwrap();
    assert!(chosen(social).contains(&nora));

    // The mail of a hidden tab is in Primary.
    phone.store.hide_tab("social", true).unwrap();
    assert_eq!(phone.store.tab_of(nora.folder, nora.thread).unwrap(), "primary");
    phone.store.undo(&change).unwrap();
    phone.store.hide_tab("social", false).unwrap();
    assert_eq!(phone.store.tab_of(nora.folder, nora.thread).unwrap(), was);

    assert_eq!(
        refused(phone.store.act_on(vec![nora], &file("own-9"))),
        "That tab was deleted."
    );
    let sent = phone.listed(FolderRole::Sent)[0];
    refused(phone.store.act_on(vec![sent], &file("social")));
}

#[test]
fn tabs_are_named_hidden_and_put_in_order() {
    let phone = Phone::with(10);
    let choir = phone.store.add_tab(" Choir ").unwrap();
    assert_eq!(phone.shown()[..2], ["Primary", "Choir"]);
    assert_eq!(
        refused(phone.store.add_tab("choir")),
        "There is a tab called Choir already."
    );

    phone.store.rename_tab(&choir, "Singing").unwrap();
    phone.store.move_tab(&choir, 2).unwrap();
    assert_eq!(phone.shown()[..3], ["Primary", "Updates", "Singing"]);
    assert_eq!(
        refused(phone.store.rename_tab(&choir, "Updates")),
        "There is a tab called Updates already."
    );
    assert_eq!(
        refused(phone.store.move_tab("primary", 3)),
        "Primary is always the first tab."
    );
    assert_eq!(phone.tab(&choir).name, "Singing");

    let (primary, updates) = (
        phone.tab("primary").conversations,
        phone.tab("updates").conversations,
    );
    assert!(updates > 0);
    phone.store.hide_tab("updates", true).unwrap();
    assert!(!phone.shown().contains(&"Updates".to_owned()));
    assert!(phone.tab("updates").hidden);
    assert_eq!(phone.tab("primary").conversations, primary + updates);

    assert!(phone.tab("updates").learns);
    phone.store.set_tab_learns("updates", false).unwrap();
    assert!(!phone.tab("updates").learns && phone.tab("primary").learns);
    assert_eq!(
        refused(phone.store.hide_tab("own-9", true)),
        "That tab was deleted."
    );
}

#[test]
fn a_tabs_rules_say_what_it_holds_and_undo_brings_it_back() {
    let phone = Phone::with(10);
    let nora = phone.from("Nora");
    let address = phone.rows(&[nora]).remove(0).person.email;
    let tab = phone.store.add_tab("Nora").unwrap();
    let rules = vec![
        from(&address),
        MailRule::Subject {
            words: "night train".to_owned(),
        },
        MailRule::List {
            list: "choeur.example.org".to_owned(),
        },
    ];
    assert_eq!(phone.store.tab_would_hold(&tab, Vec::new()).unwrap(), 0);
    assert_eq!(phone.store.tab_would_hold(&tab, rules.clone()).unwrap(), 1);
    phone.store.set_tab_rules(&tab, rules.clone()).unwrap();
    phone.refile();
    let kept = phone.tab(&tab);
    assert_eq!((kept.conversations, kept.own, kept.rules.len()), (1, true, 3));
    let MailRule::From { name, .. } = &kept.rules[0] else {
        panic!("not a sender: {kept:?}");
    };
    assert_eq!(name.as_deref(), Some("Nora Lindqvist"));
    assert_eq!(kept.rules[1..], rules[1..]);
    assert_eq!(phone.store.tab_of(nora.folder, nora.thread).unwrap(), tab);

    let why = refused(phone.store.set_tab_rules(&tab, vec![from("no one")]));
    assert!(why.starts_with("No message can be found by"), "{why}");
    refused(phone.store.set_tab_rules("updates", rules));
    refused(phone.store.delete_tab("updates"));

    // A tab above takes its mail first.
    let above = phone.store.add_tab("Above").unwrap();
    phone.store.set_tab_rules(&above, vec![from(&address)]).unwrap();
    phone.store.move_tab(&above, 1).unwrap();
    assert_eq!(phone.store.tab_would_hold(&tab, vec![from(&address)]).unwrap(), 0);
    phone.store.delete_tab(&above).unwrap();

    let deleted = phone.store.delete_tab(&tab).unwrap();
    assert!(!phone.shown().contains(&"Nora".to_owned()));
    assert_eq!(
        phone.store.tab_of(nora.folder, nora.thread).unwrap(),
        Category::Primary.key()
    );
    phone.store.undo(&deleted).unwrap();
    assert_eq!(phone.tab(&tab), kept);
}

#[test]
fn an_email_that_came_twice_goes_back_to_its_tab() {
    let phone = Phone::with(10);
    let nora = phone.from("Nora");
    phone.receive(nora, 9_000, |_| {});
    let was = phone.store.tab_of(nora.folder, nora.thread).unwrap();
    let tab = "social".to_owned();
    let change = phone
        .store
        .act_on(vec![nora, nora], &ListAction::File { tab })
        .unwrap();
    phone.store.undo(&change).unwrap();
    assert_eq!(phone.store.tab_of(nora.folder, nora.thread).unwrap(), was);
}

#[test]
fn a_new_email_stays_listed_whatever_is_done_with_the_snoozed_ones() {
    let phone = Phone::with(10);
    let nora = phone.from("Nora");
    let soon = in_an_hour();
    phone.store.snooze(nora.folder, nora.thread, soon).unwrap();
    phone.receive_answer(nora, 9_000);
    let before = phone.away(nora);
    assert_eq!(before, (1, vec![soon]));

    let woken = phone.store.unsnooze(nora.folder, nora.thread).unwrap();
    let (here, away) = phone.away(nora);
    assert!(here > 1 && away.is_empty());
    phone.store.undo(&woken).unwrap();
    assert_eq!(phone.away(nora), before);

    let again = phone.store.snooze(nora.folder, nora.thread, soon + HOUR).unwrap();
    assert_eq!(phone.away(nora), (0, vec![soon + HOUR]));
    phone.receive_answer(nora, 9_001);
    phone.store.undo(&again).unwrap();
    assert_eq!(phone.away(nora), (2, vec![soon]));
}

#[test]
fn a_snoozed_conversation_that_was_moved_is_snoozed_again_by_undo() {
    for on_the_server in [false, true] {
        for action in [
            ListAction::Archive,
            ListAction::Trash,
            ListAction::Junk,
            ListAction::Read { read: true },
        ] {
            let phone = Phone::with(10);
            let nora = phone.from("Nora");
            let soon = in_an_hour();
            phone.store.snooze(nora.folder, nora.thread, soon).unwrap();
            let change = phone.store.act_on(vec![nora], &action).unwrap();
            if on_the_server {
                phone.waiting();
            }
            phone.store.undo(&change).unwrap();
            assert_eq!(phone.away(nora), (0, vec![soon]), "{action:?} {on_the_server}");
        }
    }
}

#[test]
fn what_has_no_folder_to_go_to_yet_says_it_cannot_be_undone() {
    let phone = Phone::with(10);
    let nora = phone.from("Nora");
    for action in [ListAction::Archive, ListAction::Trash] {
        let change = phone.store.act_on(vec![nora], &action).unwrap();
        assert!(change.can_undo(), "{action:?}");
        phone.store.undo(&change).unwrap();
    }
    // The other account has an Inbox and nothing else.
    let studio = phone.add_account();
    let change = phone
        .store
        .act_on(vec![studio, nora], &ListAction::Archive)
        .unwrap();
    assert!(!change.can_undo());

    let archive = phone.folder(FolderRole::Archive);
    let there = phone.listed(FolderRole::Archive);
    assert_eq!(there.len(), 1);
    let why = refused(phone.store.archive(archive, there[0].thread));
    assert_eq!(why, "It's in Archive already.");
}

fn in_order(mut chosen: Vec<Chosen>) -> Vec<Chosen> {
    chosen.sort_by_key(|chosen| (chosen.folder, chosen.thread));
    chosen
}

#[test]
fn what_waits_for_the_server_is_left_out_and_said() {
    let phone = Phone::with(10);
    let marek = phone.from("Marek");
    let sent = phone.folder(FolderRole::Sent);
    let there = phone.listed(FolderRole::Sent);
    phone.store.move_to(marek.folder, marek.thread, sent).unwrap();
    let moving = Chosen {
        folder: sent,
        thread: marek.thread,
    };
    let both = || [&there[..], &[moving]].concat();
    for action in [
        ListAction::Trash,
        ListAction::Junk,
        ListAction::Move {
            to: phone.folder(FolderRole::Archive),
        },
        ListAction::Read { read: false },
        ListAction::Star { starred: true },
    ] {
        let change = phone.store.act_on(both(), &action).unwrap();
        assert_eq!(in_order(change.changed()), in_order(there.clone()), "{action:?}");
        phone.store.undo(&change).unwrap();
        assert_eq!(
            refused(phone.store.act_on(vec![moving], &action)),
            "Still being moved on the server. Try again once that's done.",
            "{action:?}"
        );
    }
    let until = in_an_hour();
    let change = phone.store.act_on(both(), &ListAction::Snooze { until }).unwrap();
    assert_eq!(change.changed().len(), there.len() + 1);
}

#[test]
fn a_mark_that_all_have_already_changes_nothing_and_is_not_said_to() {
    let phone = Phone::with(10);
    let all = phone.listed(FolderRole::Inbox);
    for (action, why) in [
        (ListAction::Read { read: true }, "Already marked as read."),
        (ListAction::Read { read: false }, "Already marked as unread."),
        (ListAction::Star { starred: true }, "Already starred."),
        (ListAction::Star { starred: false }, "There is no star to remove."),
    ] {
        let change = phone.store.act_on(all.clone(), &action).unwrap();
        assert_eq!(in_order(change.changed()), in_order(all.clone()), "{action:?}");
        assert_eq!(refused(phone.store.act_on(all.clone(), &action)), why);
    }
}

#[test]
fn a_folder_offers_what_can_be_done_with_its_mail_and_nothing_else() {
    for (name, role) in [
        ("INBOX", Some(MailboxRole::Inbox)),
        ("Sent", Some(MailboxRole::Sent)),
        ("Drafts", Some(MailboxRole::Drafts)),
        ("Archive", Some(MailboxRole::Archive)),
        ("Spam", Some(MailboxRole::Junk)),
        ("Junk", None),
        ("Trash", Some(MailboxRole::Trash)),
        ("Atelier", None),
    ] {
        // Each on a phone of its own, as what goes to a folder that isn't there yet can't be undone.
        for action in 0..6 {
            let phone = Phone::with(1);
            let chosen = phone.add_account_with(name, role);
            let mut folders = phone.store.folders().unwrap().into_iter();
            let folder = folders.find(|folder| folder.id == chosen.folder).unwrap();
            let elsewhere = engine::Mailbox {
                name: "Elsewhere".to_owned(),
                delimiter: None,
                role: None,
                spare_role: None,
                sync: None,
            };
            let account = engine::AccountId(folder.account);
            let to = phone.beside().save_mailbox(account, &elsewhere).unwrap().0;
            let (action, offered) = [
                (ListAction::Archive, folder.can_archive),
                (ListAction::Trash, folder.can_trash),
                (ListAction::Snooze { until: in_an_hour() }, folder.can_snooze),
                (ListAction::Move { to }, folder.can_move),
                (ListAction::Junk, folder.can_junk),
                (ListAction::NotJunk, folder.can_unjunk),
            ][action]
                .clone();
            match phone.store.act_on(vec![chosen], &action) {
                Ok(_) => assert!(
                    offered,
                    "{action:?} is done in {name} {role:?}, but isn't offered"
                ),
                Err(MailError::CannotDo { why }) => assert!(!offered, "{action:?} in {name} {role:?}: {why}"),
                Err(error) => panic!("{action:?} in {name}: {error:?}"),
            }
        }
    }
}

#[test]
fn a_folder_counts_the_conversations_snoozed_in_it() {
    let phone = Phone::with(10);
    let studio = phone.add_account();
    let snoozed = |phone: &Phone| -> Vec<(u64, u64)> {
        let folders = phone.store.folders().unwrap().into_iter();
        let folders = folders.map(|folder| (folder.id, folder.snoozed));
        folders.filter(|(_, snoozed)| *snoozed > 0).collect()
    };
    assert!(snoozed(&phone).is_empty());
    let all = phone.listed(FolderRole::Inbox);
    let until = in_an_hour();
    let chosen = vec![phone.from("Nora"), all[5], studio];
    let change = phone.store.act_on(chosen, &ListAction::Snooze { until }).unwrap();
    assert_eq!(snoozed(&phone), [(all[0].folder, 2), (studio.folder, 1)]);
    phone.store.undo(&change).unwrap();
    assert!(snoozed(&phone).is_empty());
}
