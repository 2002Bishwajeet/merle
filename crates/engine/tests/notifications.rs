//! What the notifier raises for each choice in Settings, and its saved state read back, through the
//! engine's public API.

use engine::{
    AccountId, Address, Alert, AlertId, AlertKind, Category, MailKey, MailboxId, NewMail, Notifier,
    NotifyMail, NotifyShows, NotifySound, Settings, Uid,
};

const ACCOUNT: AccountId = AccountId(1);

fn key(uid: u32) -> MailKey {
    MailKey {
        account: ACCOUNT,
        mailbox: MailboxId(10),
        uid: Uid::new(uid).unwrap(),
    }
}

fn mail(uid: u32, from: &str, subject: &str) -> NewMail {
    NewMail {
        key: key(uid),
        from: Some(Address {
            name: None,
            email: from.into(),
        }),
        subject: Some(subject.into()),
        encrypted: false,
        seen: false,
    }
}

fn person() -> NewMail {
    mail(1, "grace@example.org", "Lunch?")
}

fn newsletter() -> NewMail {
    mail(2, "newsletter@shop.example", "Sale")
}

fn encrypted() -> NewMail {
    NewMail {
        encrypted: true,
        ..mail(3, "ada@example.org", "Merger")
    }
}

/// What a message from a person, a newsletter, an encrypted message and four at once raise, each
/// told to a new notifier.
fn raised(settings: &Settings) -> [Vec<Alert>; 4] {
    let four = (4..=7).map(|uid| mail(uid, "grace@example.org", "Hi")).collect();
    [vec![person()], vec![newsletter()], vec![encrypted()], four]
        .map(|mail| Notifier::default().arrived(&mail, &[], settings))
}

/// The sender and subject each alert of [`raised`] names, or how many messages it counts.
fn said(shows: NotifyShows) -> [String; 4] {
    let settings = Settings {
        notify_shows: shows,
        ..Settings::default()
    };
    raised(&settings).map(|alerts| {
        let [alert] = &alerts[..] else {
            panic!("one alert, not {alerts:?}");
        };
        assert_eq!(alert.shows, shows);
        match &alert.kind {
            AlertKind::Message { from, subject, .. } => {
                let from = from.as_ref().map_or("-", |from| &from.email);
                format!("{from}: {}", subject.as_deref().unwrap_or("-"))
            }
            AlertKind::Summary { mail } => format!("{} messages", mail.len()),
        }
    })
}

#[test]
fn choice_sender_and_subject() {
    assert_eq!(
        said(NotifyShows::SenderAndSubject),
        [
            "grace@example.org: Lunch?",
            "newsletter@shop.example: Sale",
            "ada@example.org: -",
            "4 messages",
        ]
    );
}

#[test]
fn choice_sender_only() {
    assert_eq!(
        said(NotifyShows::SenderOnly),
        [
            "grace@example.org: -",
            "newsletter@shop.example: -",
            "ada@example.org: -",
            "4 messages",
        ]
    );
}

#[test]
fn choice_only_that_mail_came() {
    assert_eq!(
        said(NotifyShows::OnlyThatMailCame),
        ["-: -", "-: -", "-: -", "4 messages"]
    );
}

fn notifying(mail: NotifyMail) -> Settings {
    let mut settings = Settings::default();
    settings.notify_accounts.set(ACCOUNT, mail);
    settings
}

#[test]
fn choice_all_new_mail() {
    let alerts = raised(&notifying(NotifyMail::All)).map(|alerts| alerts.len());
    assert_eq!(alerts, [1, 1, 1, 1]);
}

#[test]
fn choice_primary_only() {
    let settings = notifying(NotifyMail::Primary);
    let four = (4..=7).map(|uid| (mail(uid, "grace@example.org", "Hi"), Category::Primary));
    let filed = [
        vec![(person(), Category::Primary)],
        vec![(newsletter(), Category::Promotions)],
        vec![(encrypted(), Category::Primary)],
        four.collect(),
    ];
    let alerts = filed.map(|filed| {
        let mail: Vec<NewMail> = filed.iter().map(|(mail, _)| mail.clone()).collect();
        let mut notifier = Notifier::default();
        let at_once = notifier.arrived(&mail, &[], &settings).len();
        (at_once, notifier.filed(&filed, &[], &settings).len())
    });
    assert_eq!(alerts, [(0, 1), (0, 0), (0, 1), (0, 1)]);
}

#[test]
fn choice_nothing() {
    let settings = notifying(NotifyMail::Nothing);
    assert_eq!(raised(&settings), [vec![], vec![], vec![], vec![]]);
}

/// Whether each batch of [`raised`] makes a sound.
fn sounds(sound: NotifySound) -> [bool; 4] {
    let settings = Settings {
        notify_sound: sound,
        ..Settings::default()
    };
    raised(&settings).map(|alerts| alerts[0].sound)
}

#[test]
fn choice_sound_for_mail_from_people() {
    assert_eq!(sounds(NotifySound::People), [true, false, true, true]);
}

#[test]
fn choice_sound_for_all_mail() {
    assert_eq!(sounds(NotifySound::All), [true; 4]);
}

#[test]
fn choice_never_a_sound() {
    assert_eq!(sounds(NotifySound::Never), [false; 4]);
}

#[test]
fn an_encrypted_message_never_shows_a_subject() {
    let hidden = ["[...]", "..."].map(|subject| mail(1, "ada@example.org", subject));
    for encrypted in [&hidden[..], &[encrypted()]].concat() {
        for &shows in NotifyShows::ALL {
            let mut settings = notifying(NotifyMail::Primary);
            settings.notify_shows = shows;
            let mut notifier = Notifier::default();
            notifier.arrived(std::slice::from_ref(&encrypted), &[], &settings);
            let filed = notifier.filed(&[(encrypted.clone(), Category::Primary)], &[], &settings);
            let at_once = Notifier::default().arrived(
                std::slice::from_ref(&encrypted),
                &[],
                &Settings {
                    notify_shows: shows,
                    ..Settings::default()
                },
            );
            for alert in [filed, at_once].concat() {
                assert!(
                    matches!(
                        alert.kind,
                        AlertKind::Message {
                            subject: None,
                            encrypted: true,
                            ..
                        }
                    ),
                    "{shows:?}: {alert:?}"
                );
            }
        }
    }
}

#[test]
fn mail_filed_as_promotions_raises_nothing() {
    let settings = notifying(NotifyMail::Primary);
    let mut notifier = Notifier::default();
    notifier.arrived(&[newsletter()], &[], &settings);
    let filed = notifier.filed(&[(newsletter(), Category::Promotions)], &[], &settings);
    assert_eq!((filed, notifier.waiting()), (vec![], vec![]));
}

#[test]
fn mail_filed_late_raises_one_alert() {
    let settings = notifying(NotifyMail::Primary);
    let mut notifier = Notifier::default();
    notifier.arrived(&[person()], &[], &settings);
    let taken_as_primary = notifier.filed(&[(person(), Category::Primary)], &[], &settings);
    let filed_late = notifier.filed(&[(person(), Category::Primary)], &[], &settings);
    let synced_again = notifier.arrived(&[person()], &[], &settings);
    assert_eq!(
        [taken_as_primary, filed_late, synced_again].map(|alerts| alerts.len()),
        [1, 0, 0]
    );
}

#[test]
fn mail_in_a_category_turned_off_counts_as_primary() {
    let mut settings = notifying(NotifyMail::Primary);
    settings.categories.turn_on(Category::Promotions, false);
    let mut notifier = Notifier::default();
    notifier.arrived(&[newsletter()], &[], &settings);
    let filed = notifier.filed(&[(newsletter(), Category::Promotions)], &[], &settings);
    assert_eq!(filed.len(), 1);
}

#[test]
fn mail_read_while_it_waits_to_be_filed_raises_nothing() {
    let settings = notifying(NotifyMail::Primary);
    let mut notifier = Notifier::default();
    notifier.arrived(&[person()], &[], &settings);
    notifier.withdraw(&[person().key]);
    let filed = notifier.filed(&[(person(), Category::Primary)], &[], &settings);
    assert_eq!(filed, []);
}

#[test]
fn do_not_disturb_counts_only_mail_filed_in_primary() {
    let settings = notifying(NotifyMail::Primary);
    let mut notifier = Notifier::default();
    notifier.set_quiet(true, &settings);
    notifier.arrived(&[person(), newsletter()], &[], &settings);
    let filed = [
        (person(), Category::Primary),
        (newsletter(), Category::Promotions),
    ];
    assert_eq!(notifier.filed(&filed, &[], &settings), []);
    let summary = notifier.set_quiet(false, &settings).map(|alert| alert.kind);
    let mail = vec![person().key];
    assert_eq!(summary, Some(AlertKind::Summary { mail }));
}

#[test]
fn mail_still_to_be_filed_waits_again_after_a_restart() {
    let settings = notifying(NotifyMail::Primary);
    let mut notifier = Notifier::default();
    notifier.arrived(&[person()], &[], &settings);
    let mut restarted = Notifier::load(&notifier.save());
    let recovered = restarted.recovered(&settings);
    assert_eq!((recovered, restarted.waiting()), (vec![], vec![person().key]));
}

#[test]
fn what_is_saved_names_no_sender_or_subject() {
    let mut notifier = Notifier::default();
    notifier.arrived(&[person()], &[], &Settings::default());
    notifier.arrived(&[newsletter()], &[], &notifying(NotifyMail::Primary));
    let saved = notifier.save();
    let (_, mail) = saved.split_once("quiet 0\n").unwrap();
    assert_eq!(mail, "1 10 1 0 0\nwaiting 1 10 2\n");
}

#[test]
fn a_damaged_queue_loads_what_it_can() {
    let saved = Notifier::default().save();
    let format = saved.lines().next().unwrap();
    let text = format!(
        "{format}\nquiet 1\n1 10 0 3 1\n1 10 5 x 1\n1 10 6 4 1 9\n1 10 7 5 1\n1 10 8 {} 1\n\
         waiting 1 10 x\nwaiting 1 10 4 1\nwaiting 1 10 3\n",
        u64::MAX
    );
    let mut notifier = Notifier::load(&text);
    assert_eq!(notifier.withdraw(&[key(6), key(7), key(8)]), [AlertId(5)]);
    assert_eq!(notifier.waiting(), [key(3)]);
    notifier.set_quiet(false, &Settings::default());
    let new = NewMail {
        key: key(9),
        from: None,
        subject: None,
        encrypted: false,
        seen: false,
    };
    assert_eq!(
        notifier.arrived(&[new], &[], &Settings::default())[0].id,
        AlertId(6)
    );
}
