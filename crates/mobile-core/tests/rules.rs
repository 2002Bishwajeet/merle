use std::sync::Arc;

use mobile_core::{
    Chosen, FolderRole, InboxRule, MailError, MailStore, Matches, Operator, RuleCondition, RuleDeed,
    RulePart, RulesRun,
};
use tempfile::TempDir;

/// The sample account with 40 conversations and no rules.
fn samples() -> (TempDir, Arc<MailStore>, u64) {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("mail.db");
    let store = Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap());
    store.add_sample_mail(40).unwrap();
    let account = store.accounts().unwrap()[0].id;
    for listed in store.rules(account).unwrap() {
        store.delete_rule(listed.rule.id.unwrap()).unwrap();
    }
    (directory, store, account)
}

fn subject(value: &str) -> RuleCondition {
    RuleCondition::Text {
        part: RulePart::Subject,
        operator: Operator::Contains,
        value: value.to_owned(),
    }
}

fn move_to(folder: &str) -> RuleDeed {
    RuleDeed::Move {
        folder: folder.to_owned(),
    }
}

fn rule(account: u64, name: &str, condition: RuleCondition, deeds: Vec<RuleDeed>) -> InboxRule {
    InboxRule {
        id: None,
        account,
        name: name.to_owned(),
        on: true,
        matches: Matches::All,
        conditions: vec![condition],
        deeds,
    }
}

fn names(store: &MailStore, account: u64) -> Vec<String> {
    let rules = store.rules(account).unwrap().into_iter();
    rules.map(|listed| listed.rule.name).collect()
}

fn folder(store: &MailStore, role: FolderRole) -> u64 {
    let mut folders = store.folders().unwrap().into_iter();
    folders.find(|folder| folder.role == role).unwrap().id
}

/// How many conversations of the folder have `word` in their subject.
fn about(store: &MailStore, role: FolderRole, word: &str) -> u64 {
    let folder = folder(store, role);
    let listed = store.conversations(folder, None).unwrap().into_iter();
    let chosen = listed.map(|listed| Chosen {
        folder,
        thread: listed.id,
    });
    let rows = store.rows(chosen.collect()).unwrap().into_iter();
    let found = rows.filter(|row| row.subject.as_ref().is_some_and(|subject| subject.contains(word)));
    u64::try_from(found.count()).unwrap()
}

#[test]
fn a_rule_is_kept_with_every_condition_and_deed_and_told_in_one_line() {
    let (_directory, store, account) = samples();
    let text = |part, operator, value: &str| RuleCondition::Text {
        part,
        operator,
        value: value.to_owned(),
    };
    let header = RulePart::Header {
        name: "X-Kind".to_owned(),
    };
    let mut rule = InboxRule {
        matches: Matches::Any,
        conditions: vec![
            text(RulePart::From, Operator::Is, "printer@studio.example"),
            text(RulePart::Recipients, Operator::ContainsNot, "bea"),
            text(RulePart::Subject, Operator::BeginsWith, "Re:"),
            text(header, Operator::EndsWith, "news"),
            RuleCondition::LargerThan { bytes: 5 << 20 },
            RuleCondition::SmallerThan { bytes: 1500 },
            RuleCondition::Attachment { there: true },
            RuleCondition::Attachment { there: false },
        ],
        deeds: vec![
            RuleDeed::Copy {
                folder: "Receipts".to_owned(),
            },
            move_to("INBOX"),
            RuleDeed::MarkRead,
            RuleDeed::Star,
            RuleDeed::Tag {
                tag: "work".to_owned(),
            },
            RuleDeed::Stop,
        ],
        ..rule(account, " Printer ", subject("x"), Vec::new())
    };
    let id = store.save_rule(rule.clone()).unwrap();
    let listed = store.rules(account).unwrap().remove(0);
    (rule.id, rule.name) = (Some(id), "Printer".to_owned());
    assert_eq!(listed.rule, rule);
    assert_eq!(
        listed.words,
        "From is “printer@studio.example” or To or Cc does not contain “bea” or Subject begins with “Re:” or X-Kind \
         ends with “news” or Over 5 MB or Under 1,500 bytes or Has an attachment or Has no attachment · copy to \
         Receipts, move to Inbox, mark as read, flag, tag work, stop"
    );
    assert!(listed.folder_gone, "there is no folder Receipts");

    rule.deeds = vec![RuleDeed::Delete];
    assert_eq!(store.save_rule(rule.clone()).unwrap(), id);
    let listed = store.rules(account).unwrap();
    assert_eq!((listed.len(), &listed[0].rule), (1, &rule));
    assert!(!listed[0].folder_gone);
}

#[test]
fn rules_are_put_in_order_turned_off_and_deleted_and_a_bad_one_is_refused_in_words() {
    let (_directory, store, account) = samples();
    let save = |name: &str| {
        let rule = rule(account, name, subject("x"), vec![RuleDeed::MarkRead]);
        store.save_rule(rule).unwrap()
    };
    let [first, second, third] = ["First", "Second", "Third"].map(save);
    store.move_rule(third, 0).unwrap();
    assert_eq!(names(&store, account), ["Third", "First", "Second"]);
    store.move_rule(third, 9).unwrap();
    store.turn_rule_on(first, false).unwrap();
    store.delete_rule(second).unwrap();
    let rules = store.rules(account).unwrap().into_iter();
    let left: Vec<_> = rules.map(|listed| (listed.rule.name, listed.rule.on)).collect();
    assert_eq!(left, [("First".to_owned(), false), ("Third".to_owned(), true)]);

    let refused = |rule| match store.save_rule(rule) {
        Err(MailError::CannotDo { why }) => why,
        other => panic!("{other:?}"),
    };
    let good = || rule(account, "Rule", subject("x"), vec![RuleDeed::MarkRead]);
    let nameless = InboxRule {
        name: " ".to_owned(),
        ..good()
    };
    let deleted = InboxRule {
        id: Some(second),
        ..good()
    };
    assert_eq!(refused(nameless), "A rule needs a name.");
    assert_eq!(refused(deleted), "That rule was deleted.");
}

#[test]
fn a_run_goes_from_the_top_down_and_passes_over_rules_that_are_off() {
    let (_directory, store, account) = samples();
    let inbox = folder(&store, FolderRole::Inbox);
    let [trains, books] = ["train", "books"].map(|word| about(&store, FolderRole::Inbox, word));
    assert!(trains > 1 && books > 1);
    let nothing = store.run_rules(inbox, None).unwrap();
    let ran = |changed, words: String| RulesRun {
        changed,
        words: Some(words),
        stopped: None,
    };
    assert_eq!(nothing, ran(0, "The rules had nothing to change".to_owned()));

    let save = |name: &str, on, word: &str, deeds| {
        let rule = rule(account, name, subject(word), deeds);
        store.save_rule(InboxRule { on, ..rule }).unwrap()
    };
    save("Off", false, "books", vec![RuleDeed::Delete]);
    save("Delete", true, "train", vec![RuleDeed::Delete]);
    let first = save("Keep", true, "train", vec![move_to("Archive"), RuleDeed::Stop]);
    store.move_rule(first, 0).unwrap();
    assert_eq!(
        store.run_rules(inbox, None).unwrap(),
        ran(trains, format!("Rules changed {trains} messages"))
    );
    let train = |role| about(&store, role, "train");
    assert_eq!(
        [FolderRole::Inbox, FolderRole::Archive, FolderRole::Trash].map(train),
        [0, trains, 0]
    );
    assert_eq!(about(&store, FolderRole::Inbox, "books"), books);
}

#[test]
fn the_sample_mail_has_two_rules() {
    let directory = TempDir::new().unwrap();
    let path = directory.path().join("mail.db");
    let store = MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap();
    store.add_sample_mail(9).unwrap();
    let account = store.accounts().unwrap()[0].id;
    let rules = store.rules(account).unwrap();
    assert!(rules.iter().all(|listed| !listed.folder_gone));
    let words: Vec<_> = rules.into_iter().map(|listed| listed.words).collect();
    assert_eq!(
        words,
        [
            "Subject contains “invoice” · move to Archive",
            "Has an attachment and From contains “Théo” · flag"
        ]
    );
    let run = store.run_rules(folder(&store, FolderRole::Inbox), None).unwrap();
    assert_eq!(run.words.as_deref(), Some("Rules changed 1 message"));
    assert_eq!(about(&store, FolderRole::Archive, "Invoice 218"), 1);
}
