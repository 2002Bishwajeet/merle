//! What Settings reads together and changes one at a time: how Merle looks, what mail loads, and what notifications
//! say and when. Whether there are any at all is with the notices (`notices.rs`).

use std::time::{Duration, SystemTime};

use engine::{Accent, AccountId, Appearance, Density, NotifyMail, NotifyShows, SenderPhotos, Settings};
use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan as _};
use mail_store::{UNDO_SEND_MAX, UNDO_SEND_MIN};

use crate::filing::cannot;
use crate::notices::zone_called;
use crate::{MailError, MailStore};

const MINUTES_A_DAY: u16 = 24 * 60;
/// Quiet hours and a quiet weekend end at the latest this many days on.
const QUIET_AT_MOST_DAYS: i64 = 9;

#[uniffi::remote(Enum)]
pub enum Appearance {
    System,
    Light,
    Dark,
    Dusk,
}

#[uniffi::remote(Enum)]
pub enum Accent {
    Blue,
    Green,
    Orange,
}

#[uniffi::remote(Enum)]
pub enum Density {
    Comfortable,
    Compact,
}

#[uniffi::remote(Enum)]
pub enum NotifyShows {
    SenderAndSubject,
    SenderOnly,
    OnlyThatMailCame,
}

#[uniffi::remote(Enum)]
pub enum NotifyMail {
    All,
    Primary,
    Nothing,
}

#[uniffi::remote(Enum)]
pub enum SenderPhotos {
    KeysOnly,
    WrittenTo,
    Everyone,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Looks {
    /// `System` never picks Dusk.
    pub appearance: Appearance,
    pub accent: Accent,
    pub density: Density,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ReadingSettings {
    /// Load the pictures in every email, instead of asking for each.
    pub load_pictures: bool,
    /// Whose photos are shown. The phones ask nobody for one yet.
    pub sender_photos: SenderPhotos,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoticeSettings {
    /// Off until the user turns them on, as that needs the phone's permission.
    pub on: bool,
    pub shows: NotifyShows,
    /// Every account, in their order.
    pub accounts: Vec<AccountNotices>,
    pub quiet_hours: bool,
    /// When quiet hours start and end, in minutes of the day.
    pub quiet_from: u16,
    pub quiet_to: u16,
    /// Quiet all day on Saturday and Sunday.
    pub quiet_weekends: bool,
}

/// Settings › Encryption.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EncryptionSettings {
    /// Encrypt a message by itself when everyone it goes to has a key.
    pub auto_encrypt: bool,
    /// Look online for the keys of the people a message goes to.
    pub find_keys: bool,
}

/// How many seconds a message can be made to wait before it goes: [`MailStore::set_undo_seconds`].
#[uniffi::export]
pub fn undo_choices() -> Vec<u32> {
    (UNDO_SEND_MIN..=UNDO_SEND_MAX).step_by(5).collect()
}

/// Which new mail of an account there are notifications of.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountNotices {
    pub account: u64,
    pub email: String,
    pub mail: NotifyMail,
}

#[uniffi::export]
impl MailStore {
    pub fn looks(&self) -> Result<Looks, MailError> {
        let settings = self.lock().settings()?;
        Ok(Looks {
            appearance: settings.appearance,
            accent: settings.accent,
            density: settings.density,
        })
    }

    pub fn set_appearance(&self, appearance: Appearance) -> Result<(), MailError> {
        self.change(|settings| settings.appearance = appearance)
    }

    pub fn set_accent(&self, accent: Accent) -> Result<(), MailError> {
        self.change(|settings| settings.accent = accent)
    }

    pub fn set_density(&self, density: Density) -> Result<(), MailError> {
        self.change(|settings| settings.density = density)
    }

    pub fn reading_settings(&self) -> Result<ReadingSettings, MailError> {
        let settings = self.lock().settings()?;
        Ok(ReadingSettings {
            load_pictures: settings.load_pictures,
            sender_photos: settings.sender_photos,
        })
    }

    pub fn set_load_pictures(&self, load: bool) -> Result<(), MailError> {
        self.change(|settings| settings.load_pictures = load)
    }

    /// Fewer photos than before deletes those kept of the others.
    pub fn set_sender_photos(&self, photos: SenderPhotos) -> Result<(), MailError> {
        self.change(|settings| settings.sender_photos = photos)
    }

    /// Whether new messages start without formatting.
    pub fn plain_text(&self) -> Result<bool, MailError> {
        Ok(self.lock().settings()?.compose_plain)
    }

    pub fn set_plain_text(&self, plain: bool) -> Result<(), MailError> {
        self.change(|settings| settings.compose_plain = plain)
    }

    pub fn encryption_settings(&self) -> Result<EncryptionSettings, MailError> {
        let settings = self.lock().settings()?;
        Ok(EncryptionSettings {
            auto_encrypt: settings.auto_encrypt,
            find_keys: settings.find_keys,
        })
    }

    pub fn set_auto_encrypt(&self, on: bool) -> Result<(), MailError> {
        self.change(|settings| settings.auto_encrypt = on)
    }

    pub fn set_find_keys(&self, on: bool) -> Result<(), MailError> {
        self.change(|settings| settings.find_keys = on)
    }

    pub fn notice_settings(&self) -> Result<NoticeSettings, MailError> {
        let store = self.lock();
        let settings = store.settings()?;
        let accounts = store.accounts()?.into_iter().map(|account| AccountNotices {
            account: account.id.0,
            email: account.identities.default_identity().email,
            mail: settings.notify_accounts.mail(account.id),
        });
        Ok(NoticeSettings {
            on: self.shared.notices.are_on()?,
            shows: settings.notify_shows,
            accounts: accounts.collect(),
            quiet_hours: settings.quiet_hours,
            quiet_from: settings.quiet_from,
            quiet_to: settings.quiet_to,
            quiet_weekends: settings.quiet_weekends,
        })
    }

    /// Turns notifications on, once the phone allows them, or off. Mail that comes while they are off is never
    /// told of.
    pub fn set_notices_on(&self, on: bool) -> Result<(), MailError> {
        self.shared.notices.turn(on, &self.lock())
    }

    pub fn set_notice_shows(&self, shows: NotifyShows) -> Result<(), MailError> {
        self.change(|settings| settings.notify_shows = shows)
    }

    pub fn set_notice_mail(&self, account: u64, mail: NotifyMail) -> Result<(), MailError> {
        self.change(|settings| settings.notify_accounts.set(AccountId(account), mail))
    }

    pub fn set_quiet_hours(&self, on: bool) -> Result<(), MailError> {
        self.change(|settings| settings.quiet_hours = on)
    }

    /// Sets when quiet hours start and end, in minutes of the day. The same for both holds all day.
    pub fn set_quiet_times(&self, from: u16, to: u16) -> Result<(), MailError> {
        if from.max(to) >= MINUTES_A_DAY {
            return Err(cannot("Pick a time of day."));
        }
        self.change(|settings| (settings.quiet_from, settings.quiet_to) = (from, to))
    }

    pub fn set_quiet_weekends(&self, quiet: bool) -> Result<(), MailError> {
        self.change(|settings| settings.quiet_weekends = quiet)
    }

    /// When the quiet hours or weekend that hold now, or else the next ones, end by the clock of `zone`: the app
    /// schedules a [check](MailStore::check_mail) for then, which tells of the mail held in them. `None` when there
    /// are none, or they never end.
    pub fn quiet_ends(&self, zone: &str) -> Result<Option<SystemTime>, MailError> {
        let settings = self.lock().settings()?;
        Ok(end_of_quiet(&settings, SystemTime::now(), &zone_called(zone)))
    }
}

impl MailStore {
    fn change(&self, change: impl FnOnce(&mut Settings)) -> Result<(), MailError> {
        self.lock().change_settings(change)?;
        Ok(())
    }
}

/// The first moment after `now` that isn't quiet any more. Only the time quiet hours end and midnight can be one.
fn end_of_quiet(settings: &Settings, now: SystemTime, zone: &TimeZone) -> Option<SystemTime> {
    let today = zone.to_datetime(Timestamp::try_from(now).ok()?).date();
    let minutes = [0, settings.quiet_to];
    let mut ends: Vec<SystemTime> = (0..=QUIET_AT_MOST_DAYS)
        .filter_map(|days| today.checked_add(days.days()).ok())
        .flat_map(|day| minutes.map(|minute| (day, i64::from(minute).minutes())))
        .filter_map(|(day, after)| day.to_datetime(Time::midnight()).checked_add(after).ok())
        .filter_map(|end| SystemTime::try_from(zone.to_timestamp(end).ok()?).ok())
        .filter(|end| *end > now)
        .collect();
    ends.sort_unstable();
    ends.into_iter()
        .find(|&end| settings.quiet_at(end - Duration::from_millis(1), zone) && !settings.quiet_at(end, zone))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: &str) -> SystemTime {
        time.parse::<Timestamp>().unwrap().try_into().unwrap()
    }

    fn ends(settings: &Settings, now: &str, zone: &TimeZone) -> Option<SystemTime> {
        end_of_quiet(settings, at(now), zone)
    }

    #[test]
    fn quiet_hours_end_the_same_night_or_the_next() {
        let night = Settings {
            quiet_hours: true,
            ..Settings::default()
        };
        // 30 December 2026 is a Wednesday.
        let next = |now| ends(&night, now, &TimeZone::UTC);
        assert_eq!(next("2026-12-30T23:10:00Z"), Some(at("2026-12-31T08:00:00Z")));
        assert_eq!(next("2026-12-30T07:59:59Z"), Some(at("2026-12-30T08:00:00Z")));
        assert_eq!(next("2026-12-30T08:00:00Z"), Some(at("2026-12-31T08:00:00Z")));
        let paris = TimeZone::get("Europe/Paris").unwrap();
        assert_eq!(
            ends(&night, "2026-12-30T23:10:00Z", &paris),
            Some(at("2026-12-31T07:00:00Z"))
        );
    }

    #[test]
    fn a_quiet_weekend_ends_on_monday_and_with_quiet_hours_only_once_they_are_over() {
        let mut settings = Settings {
            quiet_weekends: true,
            ..Settings::default()
        };
        // 2 January 2027 is a Saturday.
        let saturday = "2027-01-02T12:00:00Z";
        assert_eq!(
            ends(&settings, saturday, &TimeZone::UTC),
            Some(at("2027-01-04T00:00:00Z"))
        );
        settings.quiet_hours = true;
        assert_eq!(
            ends(&settings, saturday, &TimeZone::UTC),
            Some(at("2027-01-04T08:00:00Z"))
        );
    }

    #[test]
    fn without_quiet_hours_or_when_they_hold_all_day_nothing_ends() {
        let now = "2026-12-30T23:10:00Z";
        let mut settings = Settings::default();
        assert_eq!(ends(&settings, now, &TimeZone::UTC), None);
        settings.quiet_hours = true;
        settings.quiet_from = settings.quiet_to;
        assert_eq!(ends(&settings, now, &TimeZone::UTC), None);
    }
}
