//! What is wrong with an account, in words, and the one thing that fixes it. The account menu, the
//! account button's tooltip and Settings › Accounts all say it from here.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::{App, IntoElement, ParentElement as _, SharedString, Styled as _, div};

use crate::mail::{AccountState, Status};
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
    pub fn label(self) -> &'static str {
        match self {
            Self::UpdatePassword => "Update password",
            Self::SignInAgain => "Sign in again",
            Self::TryAgain => "Try again",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub text: SharedString,
    /// The same in a word or two, for the menu.
    brief: SharedString,
    pub fix: Fix,
    /// It lasts until someone acts, unlike a server that is out of reach for a while.
    pub urgent: bool,
}

impl Trouble {
    /// What stops `state`'s mail, or `None` while it syncs or is up to date.
    pub fn of(state: &AccountState) -> Option<Self> {
        let host = &state.account.host;
        let sign_in = match state.account.oauth {
            Some(_) => Fix::SignInAgain,
            None => Fix::UpdatePassword,
        };
        let brief = match state.status {
            Status::LoginRefused if state.account.oauth.is_some() => Some("Sign-in refused"),
            Status::LoginRefused => Some("Password refused"),
            Status::Untrusted => Some("Certificate refused"),
            Status::Stopped(_) => Some("Sync stopped"),
            _ => None,
        };
        let (text, fix) = match (&state.status, state.account.oauth) {
            (Status::UpToDate | Status::Syncing, _) => return None,
            (Status::NoPassword, None) => ("No password saved".to_owned(), sign_in),
            (Status::NoPassword, Some(provider)) => {
                (format!("Not signed in at {}", provider.name()), sign_in)
            }
            (Status::LoginRefused, None) => ("The server refused the password".to_owned(), sign_in),
            (Status::LoginRefused, Some(provider)) => {
                (format!("{} refused the sign-in", provider.name()), sign_in)
            }
            (Status::Offline, _) => (format!("Can't reach {host}"), Fix::TryAgain),
            (Status::Untrusted, _) => (format!("{host} can't prove who it is"), Fix::TryAgain),
            (Status::Stopped(error), _) => (format!("Sync stopped: {error}"), Fix::TryAgain),
        };
        let text = SharedString::from(text);
        Some(Self {
            brief: brief.map_or_else(|| text.clone(), SharedString::from),
            text,
            fix,
            urgent: state.status != Status::Offline,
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
        let (icon, colour) = match self.urgent {
            true => (IconName::CircleAlert, theme.danger),
            false => (IconName::WifiOff, theme.muted_foreground),
        };
        h_flex()
            .min_w_0()
            .gap(theme.spacing_tokens().xs)
            .text_role(TextRole::Chrome)
            .text_color(theme.foreground)
            .child(
                Icon::new(icon)
                    .size(TextRole::Meta.line_height())
                    .text_color(colour),
            )
            .child(div().min_w_0().truncate().child(words))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use engine::{Error, SyncEvent};
    use gpui_kit::TestAppContext;

    use super::*;
    use crate::mail::Mail;

    #[gpui_kit::test]
    fn each_trouble_offers_the_fix_that_ends_it(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let profile = crate::Profile::scratch(directory.path());
        let mut store = mail_store::Store::open(&profile.database, &profile.key).unwrap();
        let id = crate::demo::seed(&mut store, 0).unwrap();
        let host = store.accounts().unwrap().remove(0).host;
        drop(store);
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        let retrying = |error| SyncEvent::Retrying {
            after: Duration::from_secs(60),
            error,
        };
        let mut said = Vec::new();
        mail.update(cx, |mail, cx| {
            let now = |mail: &Mail| Trouble::of(&mail.accounts()[0]);
            said.push(now(mail));
            for status in [Status::LoginRefused, Status::UpToDate] {
                mail.set_status(id, status);
                said.push(now(mail));
            }
            for error in [
                Error::Network("down".into()),
                Error::Certificate("expired".into()),
            ] {
                mail.report_sync(id, retrying(error), cx);
                said.push(now(mail));
            }
        });
        let trouble = |text: &str, brief: &str, fix, urgent| {
            Some(Trouble {
                text: text.to_owned().into(),
                brief: brief.to_owned().into(),
                fix,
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
                    "The server refused the password",
                    "Password refused",
                    Fix::UpdatePassword,
                    true
                ),
                None,
                trouble(
                    &format!("Can't reach {host}"),
                    &format!("Can't reach {host}"),
                    Fix::TryAgain,
                    false
                ),
                trouble(
                    &format!("{host} can't prove who it is"),
                    "Certificate refused",
                    Fix::TryAgain,
                    true
                ),
            ]
        );
    }
}
