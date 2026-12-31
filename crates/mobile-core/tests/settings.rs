use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mobile_core::{
    Accent, AccountNotices, AccountRemoval, Appearance, Density, Looks, MailError, MailStore, NoticeSettings,
    NotifyMail, NotifyShows, ReadingSettings, SenderPhotos, source_link, typed_people,
};
use tempfile::TempDir;

fn open(directory: &Path) -> Arc<MailStore> {
    let path = directory.join("mail.db");
    Arc::new(MailStore::open(&path.to_string_lossy(), vec![0x11; 32]).unwrap())
}

fn samples() -> (TempDir, Arc<MailStore>, u64) {
    let directory = TempDir::new().unwrap();
    let store = open(directory.path());
    store.add_sample_mail(0).unwrap();
    let account = store.accounts().unwrap()[0].id;
    (directory, store, account)
}

#[test]
fn a_changed_look_is_kept_after_a_restart() {
    let (directory, store, _) = samples();
    assert_eq!(
        store.looks().unwrap(),
        Looks {
            appearance: Appearance::System,
            accent: Accent::Blue,
            density: Density::Comfortable,
        }
    );
    store.set_appearance(Appearance::Dusk).unwrap();
    store.set_accent(Accent::Orange).unwrap();
    store.set_density(Density::Compact).unwrap();
    drop(store);
    assert_eq!(
        open(directory.path()).looks().unwrap(),
        Looks {
            appearance: Appearance::Dusk,
            accent: Accent::Orange,
            density: Density::Compact,
        }
    );
}

#[test]
fn pictures_are_asked_for_and_photos_come_from_keys_until_the_user_says_otherwise() {
    let (directory, store, _) = samples();
    assert_eq!(
        store.reading_settings().unwrap(),
        ReadingSettings {
            load_pictures: false,
            sender_photos: SenderPhotos::KeysOnly,
        }
    );
    store.set_load_pictures(true).unwrap();
    store.set_sender_photos(SenderPhotos::WrittenTo).unwrap();
    drop(store);
    assert_eq!(
        open(directory.path()).reading_settings().unwrap(),
        ReadingSettings {
            load_pictures: true,
            sender_photos: SenderPhotos::WrittenTo,
        }
    );
}

#[test]
fn notifications_start_off_and_what_they_do_is_kept_after_a_restart() {
    let (directory, store, account) = samples();
    let mut settings = NoticeSettings {
        on: false,
        shows: NotifyShows::SenderAndSubject,
        accounts: vec![AccountNotices {
            account,
            email: "bea@example.org".to_owned(),
            mail: NotifyMail::All,
        }],
        quiet_hours: false,
        quiet_from: 22 * 60,
        quiet_to: 8 * 60,
        quiet_weekends: false,
    };
    assert_eq!(store.notice_settings().unwrap(), settings);
    assert_eq!(store.quiet_ends("Europe/Paris").unwrap(), None);
    store.set_notices_on(true).unwrap();
    store.set_notice_shows(NotifyShows::SenderOnly).unwrap();
    store.set_notice_mail(account, NotifyMail::Primary).unwrap();
    store.set_quiet_hours(true).unwrap();
    store.set_quiet_times(21 * 60 + 30, 7 * 60).unwrap();
    store.set_quiet_weekends(true).unwrap();
    let refused = store.set_quiet_times(24 * 60, 0);
    assert!(matches!(refused, Err(MailError::CannotDo { .. })), "{refused:?}");
    drop(store);

    let store = open(directory.path());
    settings.on = true;
    settings.shows = NotifyShows::SenderOnly;
    settings.accounts[0].mail = NotifyMail::Primary;
    (settings.quiet_hours, settings.quiet_weekends) = (true, true);
    (settings.quiet_from, settings.quiet_to) = (21 * 60 + 30, 7 * 60);
    assert_eq!(store.notice_settings().unwrap(), settings);
    assert!(store.quiet_ends("Europe/Paris").unwrap().unwrap() > SystemTime::now());
    store.set_notices_on(false).unwrap();
    assert!(!open(directory.path()).notice_settings().unwrap().on);
}

#[test]
fn an_account_is_renamed_and_without_a_name_sends_as_its_address() {
    let (_directory, store, account) = samples();
    let details = store.account_details(account).unwrap();
    assert_eq!(
        (details.name.as_str(), details.email.as_str()),
        ("Bea Moreau", "bea@example.org")
    );
    assert_eq!(
        (details.servers.imap_host.as_str(), details.servers.imap_port),
        ("imap.example.org", 993)
    );
    assert_eq!(
        (details.servers.smtp_host.as_str(), details.servers.smtp_starttls),
        ("smtp.example.org", false)
    );
    store.rename_account(account, " Béatrice ").unwrap();
    assert_eq!(store.accounts().unwrap()[0].person.name, "Béatrice");
    store.rename_account(account, " ").unwrap();
    assert_eq!(store.account_details(account).unwrap().name, "");
    assert_eq!(store.accounts().unwrap()[0].person.name, "bea@example.org");
    assert!(matches!(
        store.rename_account(account + 1, "Nobody"),
        Err(MailError::Gone)
    ));
}

#[test]
fn an_account_is_drawn_with_the_photo_picked_until_it_is_taken_away() {
    let (_directory, store, account) = samples();
    let png = b"\x89PNG\r\n\x1a\nthe rest".to_vec();
    assert_eq!(store.account_photo(account).unwrap(), None);
    store.set_account_photo(account, Some(png.clone())).unwrap();
    assert_eq!(store.account_photo(account).unwrap(), Some(png.clone()));
    let refused = store.set_account_photo(account, Some(b"\xff\xd8\xff a JPEG".to_vec()));
    assert!(matches!(refused, Err(MailError::CannotDo { .. })), "{refused:?}");
    assert_eq!(store.account_photo(account).unwrap(), Some(png));
    store.set_account_photo(account, None).unwrap();
    assert_eq!(store.account_photo(account).unwrap(), None);
}

#[test]
fn removing_an_account_says_which_messages_only_this_phone_has() {
    let (_directory, store, account) = samples();
    let removal = |drafts, to_send| AccountRemoval { drafts, to_send };
    assert_eq!(store.account_removal(account).unwrap(), removal(0, 0));
    let write = || {
        let writing = store.clone().write(account).unwrap();
        let mut fields = writing.draft().unwrap().fields;
        fields.to = typed_people(Vec::new(), "ada@example.org", true).people;
        fields.subject = "Tonight".to_owned();
        fields.body.text = "At eight".to_owned();
        writing.change(fields).unwrap();
        writing
    };
    let later = SystemTime::now() + Duration::from_secs(3600);
    write().send(Some(later)).unwrap();
    // One that can still be undone would go too.
    write().send(None).unwrap();
    write().put_away().unwrap();
    assert_eq!(store.account_removal(account).unwrap(), removal(1, 2));
}

#[test]
fn the_source_is_public() {
    assert_eq!(source_link(), "https://github.com/2002Bishwajeet/merle");
}
