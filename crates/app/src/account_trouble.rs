//! What is wrong with an account, in words, and the one thing that fixes it. The account menu, the
//! account button's tooltip and Settings › Accounts all say it from here.

use std::time::SystemTime;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::{App, IntoElement, ParentElement as _, SharedString, Styled as _, div};
use jiff::tz::TimeZone;

use crate::format;
use crate::mail::{AccountState, Status};
use crate::reasons::said;
use crate::theme::{StyledText as _, TextRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    /// Ask for the app password again.
    UpdatePassword,
    /// Open the provider's sign-in page again.
    SignInAgain,
    /// Connect again now.
    TryAgain,
}

impl Fix {
    pub fn label(self) -> SharedString {
        match self {
            Self::UpdatePassword => text!("trouble.update_password"),
            Self::SignInAgain => text!("trouble.sign_in_again"),
            Self::TryAgain => text!("trouble.try_again"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// What is wrong, and since when.
    pub text: SharedString,
    /// What is wrong in a word or two, for the menu and the sidebar.
    pub brief: SharedString,
    pub fix: Fix,
    icon: IconName,
    /// It lasts until someone acts, unlike a server that is out of reach for a while.
    pub urgent: bool,
}

impl Trouble {
    /// What stops `state`'s mail, or `None` while it syncs or is up to date.
    pub fn of(state: &AccountState) -> Option<Self> {
        Self::at(state, SystemTime::now(), &TimeZone::system())
    }

    /// [`Trouble::of`] as it reads at `now` in `zone`.
    fn at(state: &AccountState, now: SystemTime, zone: &TimeZone) -> Option<Self> {
        let host = &state.account.host;
        let since = state.failing_since.map(|since| format::since(since, now, zone));
        let when = state
            .failing_since
            .map(|since| format::happened(since, now, zone));
        let sign_in = match state.account.oauth {
            Some(_) => Fix::SignInAgain,
            None => Fix::UpdatePassword,
        };
        let brief = match state.status {
            Status::LoginRefused if state.account.oauth.is_some() => Some(text!("trouble.sign_in_refused")),
            Status::LoginRefused => Some(text!("trouble.password_refused")),
            Status::Untrusted => Some(text!("trouble.certificate_refused")),
            Status::Offline => Some(text!("trouble.unreachable")),
            Status::InUse => Some(text!("trouble.in_use")),
            Status::Stopped(_) => Some(text!("trouble.stopped")),
            _ => None,
        };
        let provider = state.account.oauth.map_or_default(engine::Provider::name);
        let text = match &state.status {
            Status::UpToDate | Status::Syncing => return None,
            Status::NoPassword => match state.account.oauth {
                None => text!("trouble.no_password"),
                Some(_) => text!("trouble.not_signed_in", provider = provider),
            },
            Status::LoginRefused => match (state.account.oauth, when) {
                (None, None) => text!("trouble.password_refused_long"),
                (None, Some(when)) => text!("trouble.password_refused_when", when = when),
                (Some(_), None) => text!("trouble.sign_in_refused_long", provider = provider),
                (Some(_), Some(when)) => {
                    text!("trouble.sign_in_refused_when", provider = provider, when = when)
                }
            },
            Status::Offline => match since {
                None => text!("trouble.unreachable_long", host = host),
                Some(since) => text!("trouble.unreachable_since", host = host, since = since),
            },
            Status::InUse => match since {
                None => text!("trouble.in_use_long", host = host),
                Some(since) => text!("trouble.in_use_since", host = host, since = since),
            },
            Status::Untrusted => match since {
                None => text!("trouble.untrusted", host = host),
                Some(since) => text!("trouble.untrusted_since", host = host, since = since),
            },
            Status::Stopped(why) => match when {
                None => text!("trouble.stopped_long", why = said(why)),
                Some(when) => text!("trouble.stopped_when", when = when, why = said(why)),
            },
        };
        let fix = match state.status {
            Status::NoPassword | Status::LoginRefused => sign_in,
            _ => Fix::TryAgain,
        };
        let (icon, urgent) = match state.status {
            Status::Offline => (IconName::WifiOff, false),
            Status::InUse => (IconName::Clock, false),
            _ => (IconName::CircleAlert, true),
        };
        Some(Self {
            brief: brief.unwrap_or_else(|| text.clone()),
            text,
            fix,
            icon,
            urgent,
        })
    }

    /// The trouble on one line: its icon, in `error` when it needs the user, and the words in `ink`.
    pub fn line(&self, cx: &App) -> impl IntoElement + use<> {
        self.lined(self.text.clone(), cx)
    }

    /// [`Trouble::line`] in as few words as the menu has room for.
    pub fn brief_line(&self, cx: &App) -> impl IntoElement + use<> {
        self.lined(self.brief.clone(), cx)
    }

    fn lined(&self, words: SharedString, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let colour = match self.urgent {
            true => theme.danger,
            false => theme.muted_foreground,
        };
        h_flex()
            .min_w_0()
            .gap(theme.spacing_tokens().xs)
            .text_role(TextRole::Chrome)
            .text_color(theme.foreground)
            .child(
                Icon::new(self.icon)
                    .size(TextRole::Meta.line_height())
                    .text_color(colour),
            )
            .child(div().min_w_0().truncate().child(words))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use engine::{AccountId, Error, SyncEvent};
    use gpui_kit::{Entity, TestAppContext};

    use super::*;
    use crate::Profile;
    use crate::mail::Mail;

    const MINUTE: Duration = Duration::from_secs(60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// 10 December 2026, 18:00 UTC, a Thursday.
    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_925_600)
    }

    /// The mail of one demo account, which has no password.
    fn demo_mail(directory: &tempfile::TempDir, cx: &mut TestAppContext) -> (Entity<Mail>, AccountId) {
        let profile = Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let id = crate::demo::seed(&mut store, 0).unwrap();
        drop(store);
        (cx.update(|cx| Mail::open(profile, cx)).unwrap(), id)
    }

    fn retrying(error: Error) -> SyncEvent {
        SyncEvent::Retrying { after: MINUTE, error }
    }

    fn down() -> SyncEvent {
        retrying(Error::Network("down".into()))
    }

    #[gpui_kit::test]
    fn each_trouble_says_since_when_and_offers_the_fix_that_ends_it(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let (mail, id) = demo_mail(&directory, cx);
        let host = cx.update(|cx| mail.read(cx).accounts()[0].account.host.clone());
        let mut said = Vec::new();
        mail.update(cx, |mail, cx| {
            let at_now = |mail: &Mail| Trouble::at(&mail.accounts()[0], now(), &TimeZone::UTC);
            said.push(at_now(mail));
            for (status, ago) in [
                (Status::LoginRefused, DAY),
                (Status::UpToDate, MINUTE),
                (Status::Stopped(Error::Store("disk full".into()).into()), 9 * DAY),
            ] {
                mail.set_failing_since(id, Some(now() - ago));
                mail.set_status(id, status);
                said.push(at_now(mail));
            }
            for error in [
                Error::Network("down".into()),
                Error::Certificate("expired".into()),
            ] {
                mail.set_failing_since(id, Some(now() - 37 * MINUTE));
                mail.report_sync(id, retrying(error), cx);
                said.push(at_now(mail));
            }
        });
        let trouble = |text: &str, brief: &str, fix, urgent| {
            let icon = if urgent {
                IconName::CircleAlert
            } else {
                IconName::WifiOff
            };
            Some(Trouble {
                text: text.to_owned().into(),
                brief: brief.to_owned().into(),
                fix,
                icon,
                urgent,
            })
        };
        assert_eq!(
            said,
            [
                trouble(
                    "No password saved",
                    "No password saved",
                    Fix::UpdatePassword,
                    true
                ),
                trouble(
                    "The server refused the password on Wednesday",
                    "Password refused",
                    Fix::UpdatePassword,
                    true
                ),
                None,
                trouble(
                    "Sync stopped on Dec 1: store: disk full",
                    "Sync stopped",
                    Fix::TryAgain,
                    true
                ),
                trouble(
                    &format!("Can't reach {host} since 17:23"),
                    "Can't reach the server",
                    Fix::TryAgain,
                    false
                ),
                trouble(
                    &format!("{host} can't prove who it is since 17:23"),
                    "Certificate refused",
                    Fix::TryAgain,
                    true
                ),
            ]
        );
    }

    #[gpui_kit::test]
    fn pop3_trouble_tells_a_mailbox_in_use_from_a_server_out_of_reach_and_a_refused_password(
        cx: &mut TestAppContext,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let id = crate::demo::seed(&mut store, 0).unwrap();
        let mut account = store.accounts().unwrap().remove(0);
        account.protocol = engine::Protocol::Pop3 {
            delete_after_days: None,
        };
        store.save_account(&account).unwrap();
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let in_use = Error::Busy {
            reason: "[IN-USE] locked by another session".into(),
            wait: None,
        };
        let over_limit = Error::TooManyConnections("[IN-USE] Maximum number of connections exceeded".into());
        let said = mail.update(cx, |mail, cx| {
            let brief = |mail: &Mail| {
                let trouble = Trouble::of(&mail.accounts()[0]).unwrap();
                (trouble.brief.to_string(), trouble.fix, trouble.urgent)
            };
            mail.report_sync(id, retrying(in_use), cx);
            let in_use = brief(mail);
            mail.set_status(id, Status::Syncing);
            mail.report_sync(id, retrying(over_limit), cx);
            let over_limit = brief(mail);
            mail.report_sync(id, down(), cx);
            let unreachable = brief(mail);
            mail.set_status(id, Status::LoginRefused);
            [in_use, over_limit, unreachable, brief(mail)]
        });
        assert_eq!(
            said,
            [
                ("Mailbox in use".to_owned(), Fix::TryAgain, false),
                ("Mailbox in use".to_owned(), Fix::TryAgain, false),
                ("Can't reach the server".to_owned(), Fix::TryAgain, false),
                ("Password refused".to_owned(), Fix::UpdatePassword, true),
            ]
        );
    }

    #[gpui_kit::test]
    fn trouble_starts_at_the_first_failure_after_the_last_success(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let (mail, id) = demo_mail(&directory, cx);
        let since = |mail: &Mail| mail.accounts()[0].failing_since;
        let (first, retried, fetching, watching) = mail.update(cx, |mail, cx| {
            let started = SystemTime::now();
            mail.report_sync(id, down(), cx);
            let first = since(mail).is_some_and(|since| since >= started);
            mail.set_failing_since(id, Some(now()));
            mail.set_status(id, Status::Syncing);
            mail.report_sync(id, down(), cx);
            mail.set_status(id, Status::LoginRefused);
            let retried = since(mail);
            let progress = SyncEvent::Progress {
                mailbox: "INBOX".into(),
                done: 1,
                total: 2,
            };
            mail.report_sync(id, progress, cx);
            let fetching = since(mail);
            mail.report_sync(id, down(), cx);
            mail.report_sync(id, SyncEvent::Watching, cx);
            (first, retried, fetching, since(mail))
        });
        assert_eq!(
            (first, retried, fetching, watching),
            (true, Some(now()), None, None)
        );
    }

    #[gpui_kit::test]
    fn the_start_of_trouble_outlives_the_app(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let (mail, id) = demo_mail(&directory, cx);
        mail.update(cx, |mail, _| {
            mail.set_failing_since(id, Some(now()));
            mail.set_status(id, Status::LoginRefused);
        });
        let profile = Profile::scratch(directory.path());
        // The profile unlocks once the update that lets go of the old one ends.
        cx.update(|_| drop(mail));
        cx.run_until_parked();
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let since = mail.update(cx, |mail, cx| {
            mail.report_sync(id, down(), cx);
            mail.accounts()[0].failing_since
        });
        assert_eq!(since, Some(now()));
    }
}
