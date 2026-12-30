//! What the notifier raises for each choice in Settings, and its saved state read back, through the
//! engine's public API.

use std::time::SystemTime;

use engine::{
    AccountId, Address, Alert, AlertId, AlertKind, Category, MailKey, MailboxId, NewMail, Notifier,
    NotifyMail, NotifyShows, NotifySound, Settings, Uid,
};
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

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
fn choice_of_what_a_notification_shows() {
    assert_eq!(
        said(NotifyShows::SenderAndSubject),
        [
            "grace@example.org: Lunch?",
            "newsletter@shop.example: Sale",
            "ada@example.org: -",
            "4 messages",
        ]
    );
    assert_eq!(
        said(NotifyShows::SenderOnly),
        [
            "grace@example.org: -",
            "newsletter@shop.example: -",
            "ada@example.org: -",
            "4 messages",
        ]
    );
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
fn choice_of_which_mail_makes_a_sound() {
    assert_eq!(sounds(NotifySound::People), [true, false, true, true]);
    assert_eq!(sounds(NotifySound::All), [true; 4]);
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
    notifier.set_quiet(true);
    notifier.arrived(&[person(), newsletter()], &[], &settings);
    let filed = [
        (person(), Category::Primary),
        (newsletter(), Category::Promotions),
    ];
    assert_eq!(notifier.filed(&filed, &[], &settings), []);
    notifier.set_quiet(false);
    assert_eq!(summaries(&notifier.recovered(&settings)), [vec![person().key]]);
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
        "{format}\nquiet 1\npause 8 o'clock\n1 10 0 3 1\n1 10 5 x 1\n1 10 6 4 1 9\n1 10 7 5 1\n1 10 8 {} 1\n\
         waiting 1 10 x\nwaiting 1 10 4 1\nwaiting 1 10 3\n",
        u64::MAX
    );
    let mut notifier = Notifier::load(&text);
    assert_eq!(notifier.withdraw(&[key(6), key(7), key(8)]), [AlertId(5)]);
    assert_eq!(notifier.waiting(), [key(3)]);
    notifier.set_quiet(false);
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

/// Central Europe: summer time from 29 March to 25 October 2026.
fn berlin() -> TimeZone {
    TimeZone::posix("CET-1CEST,M3.5.0,M10.5.0/3").unwrap()
}

/// The moment a clock in `zone` shows `local`, the first of two when the clock goes back over it.
fn at(local: &str, zone: &TimeZone) -> SystemTime {
    let local: DateTime = local.parse().unwrap();
    zone.to_timestamp(local).unwrap().try_into().unwrap()
}

fn quiet_hours(from: u16, to: u16) -> Settings {
    Settings {
        quiet_hours: true,
        quiet_from: from * 60,
        quiet_to: to * 60,
        ..Settings::default()
    }
}

/// Asserts when it is quiet in Berlin.
#[track_caller]
fn assert_quiet(settings: &Settings, expected: &[(&str, bool)]) {
    for &(local, quiet) in expected {
        assert_eq!(
            settings.quiet_at(at(local, &berlin()), &berlin()),
            quiet,
            "{local}"
        );
    }
}

#[test]
fn quiet_hours_over_midnight_hold_until_morning() {
    assert_quiet(
        &quiet_hours(22, 8),
        &[
            ("2026-12-29T21:59:59", false),
            ("2026-12-29T22:00", true),
            ("2026-12-30T00:00", true),
            ("2026-12-30T07:59:59", true),
            ("2026-12-30T08:00", false),
        ],
    );
}

#[test]
fn quiet_hours_within_a_day_hold_between_their_ends() {
    assert_quiet(
        &quiet_hours(12, 14),
        &[
            ("2026-12-29T11:59", false),
            ("2026-12-29T12:00", true),
            ("2026-12-29T13:59", true),
            ("2026-12-29T14:00", false),
            ("2026-12-30T00:00", false),
        ],
    );
}

#[test]
fn quiet_hours_that_end_when_they_start_hold_all_day() {
    let all_day = ["00:00", "08:59", "09:00", "23:59"].map(|time| format!("2026-12-29T{time}"));
    assert_quiet(
        &quiet_hours(9, 9),
        &all_day.each_ref().map(|local| (local.as_str(), true)),
    );
}

#[test]
fn quiet_hours_turned_off_never_hold() {
    let settings = Settings {
        quiet_hours: false,
        ..quiet_hours(9, 9)
    };
    assert_quiet(&settings, &[("2026-12-29T09:00", false)]);
}

#[test]
fn friday_night_runs_into_a_quiet_weekend() {
    let weekends = Settings {
        quiet_weekends: true,
        ..quiet_hours(22, 8)
    };
    assert_quiet(
        &weekends,
        &[
            ("2026-12-25T21:59", false),
            ("2026-12-25T22:00", true),
            ("2026-12-26T08:00", true),
            ("2026-12-27T21:00", true),
            ("2026-12-28T07:59", true),
            ("2026-12-28T08:00", false),
        ],
    );
}

#[test]
fn quiet_hours_keep_to_the_local_clock_through_both_clock_changes() {
    for (evening, morning) in [("2026-03-28", "2026-03-29"), ("2026-10-24", "2026-10-25")] {
        assert_quiet(
            &quiet_hours(22, 8),
            &[
                (&format!("{evening}T21:59"), false),
                (&format!("{evening}T22:00"), true),
                (&format!("{morning}T07:59"), true),
                (&format!("{morning}T08:00"), false),
            ],
        );
    }
    let short_night = Settings {
        quiet_to: 2 * 60 + 30,
        ..quiet_hours(22, 0)
    };
    let half_past_two = at("2026-10-25T02:30", &berlin());
    let after = [0, 30, 60].map(|minutes| half_past_two + std::time::Duration::from_secs(minutes * 60));
    assert_eq!(
        after.map(|now| short_night.quiet_at(now, &berlin())),
        [false; 3],
        "the second time it is 02:00 the night is over"
    );
}

#[test]
fn quiet_hours_follow_a_changed_time_zone() {
    let new_york = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
    let now = at("2026-12-29T23:00", &berlin());
    let settings = quiet_hours(22, 8);
    assert_eq!(
        [berlin(), new_york].map(|zone| settings.quiet_at(now, &zone)),
        [true, false]
    );
}

/// The mail each alert, all of them summaries, counts.
fn summaries(alerts: &[Alert]) -> Vec<Vec<MailKey>> {
    let mail = alerts.iter().map(|alert| match &alert.kind {
        AlertKind::Summary { mail } => mail.clone(),
        kind => panic!("a summary, not {kind:?}"),
    });
    mail.collect()
}

/// What `notifier` raises when it hears that it is `local` in Berlin.
fn heard(notifier: &mut Notifier, local: &str, settings: &Settings) -> Vec<Alert> {
    match notifier.follow_clock(at(local, &berlin()), &berlin(), settings) {
        true => notifier.recovered(settings),
        false => Vec::new(),
    }
}

#[test]
fn the_end_of_a_quiet_time_raises_one_summary_per_account_of_what_is_still_unread() {
    let settings = quiet_hours(22, 8);
    let mut notifier = Notifier::default();
    heard(&mut notifier, "2026-12-29T22:00", &settings);
    let mut elsewhere = newsletter();
    elsewhere.key.account = AccountId(2);
    let mail = [
        person(),
        elsewhere.clone(),
        encrypted(),
        mail(4, "ada@example.org", "Hi"),
    ];
    let night = notifier.arrived(&mail, &[], &settings);
    notifier.withdraw(&[key(3)]);
    let before = heard(&mut notifier, "2026-12-30T07:59", &settings);
    let after = heard(&mut notifier, "2026-12-30T08:00", &settings);
    let later = heard(&mut notifier, "2026-12-30T08:01", &settings);
    assert_eq!((night, before, later), (vec![], vec![], vec![]));
    assert_eq!(summaries(&after), [vec![key(4), key(1)], vec![elsewhere.key]]);
}

#[test]
fn a_quiet_time_whose_mail_was_all_read_ends_with_no_summary() {
    let settings = quiet_hours(22, 8);
    let mut notifier = Notifier::default();
    heard(&mut notifier, "2026-12-29T22:00", &settings);
    notifier.arrived(&[person()], &[], &settings);
    notifier.withdraw(&[person().key]);
    assert_eq!(heard(&mut notifier, "2026-12-30T08:00", &settings), []);
}

#[test]
fn mail_in_a_quiet_time_makes_no_sound() {
    let settings = Settings {
        notify_sound: NotifySound::All,
        ..quiet_hours(22, 8)
    };
    let mut notifier = Notifier::default();
    heard(&mut notifier, "2026-12-29T22:00", &settings);
    let night = notifier.arrived(&[person()], &[], &settings);
    let morning = heard(&mut notifier, "2026-12-30T08:00", &settings);
    assert_eq!((night.len(), morning.len()), (0, 1));
    assert!(!morning[0].sound);
}

#[test]
fn a_quiet_time_lasts_while_anything_keeps_it() {
    let settings = quiet_hours(22, 8);
    let mut notifier = Notifier::default();
    notifier.set_quiet(true);
    notifier.pause_until_tomorrow(at("2026-12-29T21:00", &berlin()), &berlin(), &settings);
    heard(&mut notifier, "2026-12-29T23:00", &settings);
    notifier.arrived(&[person()], &[], &settings);
    assert!(!notifier.resume(at("2026-12-29T23:01", &berlin()), &berlin(), &settings));
    assert!(!notifier.set_quiet(false));
    assert_eq!(notifier.recovered(&settings), []);
    let morning = heard(&mut notifier, "2026-12-30T08:00", &settings);
    assert_eq!(summaries(&morning), [vec![person().key]]);
}

/// When a pause that starts at `local` in Berlin ends there.
fn pause_ends(local: &str, settings: &Settings) -> Option<SystemTime> {
    let mut notifier = Notifier::default();
    notifier.pause_until_tomorrow(at(local, &berlin()), &berlin(), settings);
    notifier.paused_until(&berlin())
}

#[test]
fn tomorrow_starts_when_quiet_hours_end_or_at_eight() {
    let ends = [Settings::default(), quiet_hours(23, 6)]
        .map(|settings| ["2026-12-29T09:00", "2026-12-29T23:30"].map(|now| pause_ends(now, &settings)));
    let expected = ["2026-12-30T08:00", "2026-12-30T06:00"].map(|end| [Some(at(end, &berlin())); 2]);
    assert_eq!(ends, expected);
}

#[test]
fn a_pause_survives_a_restart_and_ends_by_itself() {
    let settings = Settings::default();
    let mut notifier = Notifier::default();
    notifier.pause_until_tomorrow(at("2026-12-29T15:00", &berlin()), &berlin(), &settings);
    let mut restarted = Notifier::load(&notifier.save());
    let end = at("2026-12-30T08:00", &berlin());
    assert_eq!(restarted.paused_until(&berlin()), Some(end));
    let evening = heard(&mut restarted, "2026-12-29T23:00", &settings);
    let night = restarted.arrived(&[person()], &[], &settings);
    let morning = heard(&mut restarted, "2026-12-30T08:00", &settings);
    assert_eq!((evening, night), (vec![], vec![]));
    assert_eq!(summaries(&morning), [vec![person().key]]);
    assert_eq!(restarted.paused_until(&berlin()), None);
}

#[test]
fn a_pause_ends_by_the_clock_of_a_changed_time_zone() {
    let mut notifier = Notifier::default();
    notifier.pause_until_tomorrow(at("2026-12-29T15:00", &berlin()), &berlin(), &Settings::default());
    let utc = TimeZone::UTC;
    assert_eq!(notifier.paused_until(&utc), Some(at("2026-12-30T08:00", &utc)));
}

#[test]
fn a_pause_taken_from_another_notifier_keeps_its_end_unless_that_is_over() {
    let settings = Settings::default();
    let mut kept = Notifier::default();
    kept.pause_until_tomorrow(at("2026-12-29T15:00", &berlin()), &berlin(), &settings);
    let taken = |now: &str| {
        let mut notifier = Notifier::default();
        notifier.take_pause(&kept, at(now, &berlin()), &berlin(), &settings);
        (
            notifier.paused_until(&berlin()),
            notifier.arrived(&[person()], &[], &settings).len(),
        )
    };
    let end = at("2026-12-30T08:00", &berlin());
    assert_eq!(
        ["2026-12-30T01:00", "2026-12-30T09:00"].map(taken),
        [(Some(end), 0), (None, 1)]
    );
}

#[test]
fn resuming_raises_what_came_in_the_pause() {
    let settings = Settings::default();
    let mut notifier = Notifier::default();
    notifier.pause_until_tomorrow(at("2026-12-29T15:00", &berlin()), &berlin(), &settings);
    notifier.arrived(&[person()], &[], &settings);
    assert!(notifier.resume(at("2026-12-29T16:00", &berlin()), &berlin(), &settings));
    assert_eq!(summaries(&notifier.recovered(&settings)), [vec![person().key]]);
    assert_eq!(notifier.arrived(&[encrypted()], &[], &settings).len(), 1);
}

#[test]
fn a_file_saved_before_pauses_still_loads() {
    let saved = "rust-mail notifications 1\nquiet 1\n1 10 1 0 0\nwaiting 1 10 2\nkeep-running 0\n";
    let notifier = Notifier::load(saved);
    assert_eq!(
        (notifier.quiet(), notifier.unshown(), notifier.waiting()),
        (true, vec![key(1)], vec![key(2)])
    );
    assert_eq!(notifier.paused_until(&berlin()), None);
}
