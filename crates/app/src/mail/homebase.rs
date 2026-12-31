//! Accounts that a Homebase identity sets up (docs/DESIGN.md, "Adding another account"): added once the
//! owner approves Merle there, given the mailbox's new key when it is replaced, and their app password
//! revoked when they are removed.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use engine::{Account, AccountId, Protocol, Secret, TlsMode};
use gpui_kit::{App, AppContext as _, AsyncApp, Context, SharedString, Task, WeakEntity};
use mail_service::account::NotKept;
use mail_service::homebase::{
    Error, Homebase, Imported, Kept, Keyring, Mode, NotReady, import_keyrings, set_up,
};
use mail_store::{PasswordError, Passwords, Store};

use super::{AccountError, AccountField, CancelOnDrop, Mail, MailEvent, NewAccount};
use crate::reasons::said;
use crate::texts::paragraph;

/// How long quitting waits for the app passwords of removed accounts to be revoked.
const QUIT_REVOKE: Duration = Duration::from_secs(10);

/// What an identity set up, for the last step to say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomebaseAccount {
    pub account: AccountId,
    pub encrypted: bool,
    /// How many of the mailbox's keys are among the user's own now.
    pub keys: usize,
    pub unreadable: usize,
}

/// What the keyring held of the identity behind a removed account.
pub(super) struct Left {
    kept: Result<Option<Kept>, PasswordError>,
    forgotten: Result<(), PasswordError>,
}

impl Left {
    /// Takes it out of the keyring.
    pub(super) fn take(passwords: &Passwords, account: &Account) -> Self {
        // Signed in to by a provider, it is no identity's, whatever the keyring answers.
        if account.oauth.is_some() {
            return Self {
                kept: Ok(None),
                forgotten: Ok(()),
            };
        }
        Self {
            kept: Kept::of(passwords, account),
            forgotten: Kept::forget(passwords, account),
        }
    }
}

/// What this computer is called on the identity.
fn device() -> String {
    let name = gethostname::gethostname().to_string_lossy().into_owned();
    match name.split('.').next().map(str::trim) {
        None | Some("") => text!("homebase.this_computer").into(),
        Some(name) => name.to_owned(),
    }
}

/// Runs `work` on a thread of its own, as it may wait for the network or for the user.
fn on_a_thread<T: Send + 'static, E: From<Error> + Send + 'static>(
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
    cx: &App,
) -> Task<Result<T, E>> {
    let (done, received) = async_channel::bounded(1);
    std::thread::spawn(move || drop(done.try_send(work())));
    cx.background_spawn(async move {
        let stopped = |_| Err(Error::Protocol("the work on it stopped".into()).into());
        received.recv().await.unwrap_or_else(stopped)
    })
}

impl From<Error> for AccountError {
    fn from(error: Error) -> Self {
        let (field, detail) = match &error {
            Error::NotAnIdentity => (AccountField::Identity, None),
            Error::Network(detail) => (AccountField::Identity, Some(detail.clone())),
            Error::Protocol(detail) => (AccountField::Form, Some(detail.clone())),
            _ => (AccountField::Form, None),
        };
        Self {
            field,
            message: said(error),
            detail,
        }
    }
}

impl From<NotReady> for AccountError {
    fn from(error: NotReady) -> Self {
        match error {
            NotReady::Homebase(error) => error.into(),
            NotReady::NoServers { address } => {
                String::from(text!("homebase.no_servers", address = address)).into()
            }
        }
    }
}

impl Mail {
    /// Opens `identity`'s own page in the browser and waits for its owner to approve Merle there. Dropping
    /// the task gives up.
    pub(crate) fn approve_homebase(&self, identity: String, cx: &App) -> Task<Result<Secret, Error>> {
        let homebase = self.profile.homebase.clone();
        let starting = on_a_thread(move || homebase.approve(&identity, &device()), cx);
        cx.spawn(async move |cx| {
            let approval = starting.await?;
            let _cancel = CancelOnDrop(approval.canceller);
            let finishing = cx.update(|cx| {
                cx.open_url(&approval.url);
                on_a_thread(approval.finish, cx)
            });
            finishing.await
        })
    }

    /// Adds the mailbox of `identity`, which `login` opens, with an app password of its own and every key
    /// it has had.
    pub(crate) fn add_homebase(
        &self,
        identity: String,
        login: Secret,
        cx: &mut Context<Self>,
    ) -> Task<Result<HomebaseAccount, AccountError>> {
        let (homebase, net) = (self.profile.homebase.clone(), self.profile.autoconfig.clone());
        let (asked, with) = (homebase.clone(), login.clone());
        let preparing = on_a_thread(move || set_up(&*asked, net, &with, &device()), cx);
        cx.spawn(async move |this, cx| {
            let ready = preparing.await?;
            let (servers, address) = (ready.servers, ready.mailbox.address);
            let new = NewAccount {
                email: address,
                password: ready.password.secret.expose().to_owned(),
                protocol: Protocol::Imap,
                host: servers.host,
                port: servers.port,
                tls: match servers.starttls {
                    true => TlsMode::StartTls,
                    false => TlsMode::Implicit,
                },
                username: servers.username,
                smtp: Some(servers.smtp),
                oauth: None,
            };
            let (host, username) = (new.host.clone(), new.username.clone());
            let kept = Kept {
                identity,
                password_id: ready.password.id,
                password_label: ready.password.label,
                login,
            };
            let added = async {
                let adding = this
                    .update(cx, |mail, cx| mail.add_account(new, cx))
                    .map_err(|_| said(NotKept::Removed))?;
                adding.await
            };
            if let Err(error) = added.await {
                let still_works = still_works(&kept);
                let revoked = cx.update(|cx| revoke(homebase, kept, cx)).await;
                let revoked =
                    revoked.inspect_err(|error| log::warn!("an app password wasn't revoked: {error}"));
                let mut message = vec![text!("homebase.not_added", why = error.message)];
                if revoked.is_err() {
                    message.push(still_works);
                }
                return Err(AccountError {
                    field: AccountField::Form,
                    message: paragraph(&message),
                    detail: error.detail,
                });
            }
            let account = this
                .read_with(cx, |mail, _| {
                    let mut accounts = mail.accounts.iter().map(|state| &state.account);
                    accounts
                        .find(|account| account.host == host && account.username == username)
                        .cloned()
                })
                .ok()
                .flatten()
                .ok_or_else(|| said(NotKept::Removed))?;
            Self::keep_homebase(&this, account.clone(), kept, cx).await;
            let count = ready.mailbox.keyrings.len();
            let importing = this
                .read_with(cx, |mail, cx| mail.import_keyrings(ready.mailbox.keyrings, cx))
                .map_err(|_| said(NotKept::Removed))?;
            let imported = importing.await.unwrap_or_else(|error| {
                log::warn!("the mail keys from Homebase weren't kept: {error}");
                Imported {
                    unreadable: count,
                    ..Imported::default()
                }
            });
            Ok(HomebaseAccount {
                account: account.id,
                encrypted: ready.mailbox.mode == Mode::Encrypted,
                keys: imported.held,
                unreadable: imported.unreadable,
            })
        })
    }

    /// Keeps `kept` for `account`, and revokes the app password that the account had before, which nothing
    /// else remembers.
    async fn keep_homebase(this: &WeakEntity<Self>, account: Account, kept: Kept, cx: &mut AsyncApp) {
        let Ok((passwords, homebase)) = this.read_with(cx, |mail, _| {
            (mail.profile.passwords.clone(), mail.profile.homebase.clone())
        }) else {
            return;
        };
        let email = account.identities.default_identity().email;
        let (identity, login) = (kept.identity.clone(), kept.login.clone());
        let keeping = cx.background_spawn(async move {
            let before = Kept::of(&passwords, &account);
            (before, kept.keep(&passwords, &account))
        });
        let (before, keeping) = keeping.await;
        let problem = |problem: SharedString, cx: &mut AsyncApp| {
            this.update(cx, |_, cx| cx.emit(MailEvent::Problem(problem.into())))
                .ok();
        };
        if let Err(error) = keeping {
            log::warn!("a Homebase login wasn't kept: {error}");
            problem(
                text!("homebase.login_not_kept", email = &email, why = said(error)),
                cx,
            );
        }
        match before {
            Ok(None) => {}
            Ok(Some(mut before)) => {
                // The identity may have forgotten the login of before.
                if before.identity.eq_ignore_ascii_case(&identity) {
                    before.login = login;
                }
                let label = before.password_label.clone();
                if let Err(error) = cx.update(|cx| revoke(homebase, before, cx)).await {
                    log::warn!("the app password from before wasn't revoked: {error}");
                    problem(
                        text!("homebase.earlier_not_revoked", email = email, label = label),
                        cx,
                    );
                }
            }
            Err(error) => {
                log::warn!("the Homebase login from before can't be read: {error}");
                problem(
                    text!(
                        "homebase.perhaps_earlier_not_revoked",
                        email = email,
                        why = said(error)
                    ),
                    cx,
                );
            }
        }
    }

    fn import_keyrings(&self, keyrings: Vec<Keyring>, cx: &App) -> Task<Result<Imported, String>> {
        let (database, key) = (self.profile.database.clone(), self.profile.key.clone());
        let importing = self.importing.clone();
        cx.background_spawn(async move {
            let _importing = importing;
            let mut store = Store::open(&database, &key).map_err(said)?;
            import_keyrings(&mut store, &keyrings).map_err(said)
        })
    }

    /// Whether `account` came from Homebase, which may have a key that Merle lacks. Reads the keyring: call
    /// the answer off the UI thread.
    pub(crate) fn asks_homebase(&self, account: AccountId) -> impl FnOnce() -> bool + Send + 'static {
        let account = self.account(account).cloned();
        let passwords = self.profile.passwords.clone();
        move || {
            account.is_some_and(|account| {
                Kept::of(&passwords, &account)
                    .inspect_err(|error| log::warn!("{error}"))
                    .is_ok_and(|kept| kept.is_some())
            })
        }
    }

    /// Brings the keys of `account`'s mailbox that Merle lacks from its identity, which the owner approves
    /// Merle on again if it takes the login no more. `false` when there is none.
    pub(crate) fn new_key_from_homebase(
        &self,
        id: AccountId,
        cx: &mut Context<Self>,
    ) -> Task<Result<bool, String>> {
        let Some(account) = self.account(id).cloned() else {
            return Task::ready(Err(said(NotKept::Removed)));
        };
        let (homebase, passwords) = (self.profile.homebase.clone(), self.profile.passwords.clone());
        cx.spawn(async move |this, cx| {
            let gone = |_| said(NotKept::Removed);
            let read = passwords.clone();
            let reading = cx.background_spawn(async move { Kept::of(&read, &account) });
            let mut kept = reading
                .await
                .map_err(said)?
                .ok_or_else(|| said(Error::SignInAgain))?;
            let ask = |login: Secret, cx: &App| {
                let homebase = homebase.clone();
                on_a_thread(move || homebase.mailbox(&login), cx)
            };
            let login = kept.login.clone();
            let mailbox = match cx.update(|cx| ask(login, cx)).await {
                Err(Error::SignInAgain) => {
                    let identity = kept.identity.clone();
                    let approving = this
                        .read_with(cx, |mail, cx| mail.approve_homebase(identity, cx))
                        .map_err(gone)?;
                    let login = approving.await.map_err(said)?;
                    let account = this
                        .read_with(cx, |mail, _| mail.account(id).cloned())
                        .map_err(gone)?
                        .ok_or_else(|| said(NotKept::Removed))?;
                    kept.login = login.clone();
                    let keeping = cx.background_spawn(async move { kept.keep(&passwords, &account) });
                    keeping.await.map_err(said)?;
                    cx.update(|cx| ask(login, cx)).await
                }
                answered => answered,
            };
            let keyrings = mailbox.map_err(said)?.keyrings;
            let importing = this
                .read_with(cx, |mail, cx| mail.import_keyrings(keyrings, cx))
                .map_err(gone)?;
            Ok(importing.await?.new > 0)
        })
    }

    /// Has the last account come from `homebase`, with `login` kept of it.
    #[cfg(any(test, feature = "driver"))]
    pub(crate) fn came_from_homebase(
        &mut self,
        homebase: Arc<dyn Homebase>,
        login: &str,
    ) -> Result<(), String> {
        let account = &self
            .accounts
            .last()
            .ok_or("no account to have come from Homebase")?
            .account;
        let kept = Kept {
            identity: login.into(),
            password_id: crate::fake_homebase::PASSWORD_ID.into(),
            password_label: crate::fake_homebase::PASSWORD_LABEL.into(),
            login: login.into(),
        };
        self.profile.homebase = homebase;
        kept.keep(&self.profile.passwords, account).map_err(said)
    }

    /// Revokes the app password of the account `email`, which was just removed, if it was from Homebase.
    pub(super) fn leave_homebase(&mut self, email: String, left: Left, cx: &mut Context<Self>) {
        let problem = match (&left.kept, &left.forgotten) {
            (Ok(None), _) | (Ok(Some(_)), Ok(())) => None,
            (Ok(Some(_)), Err(error)) => Some(text!(
                "homebase.login_not_deleted",
                email = email,
                why = said(error)
            )),
            (Err(error), Ok(())) => Some(text!(
                "homebase.perhaps_not_revoked",
                email = email,
                why = said(error)
            )),
            (Err(error), Err(_)) => Some(text!(
                "homebase.perhaps_login_left",
                email = email,
                why = said(error)
            )),
        };
        if let Some(problem) = problem {
            cx.emit(MailEvent::Problem(problem.into()));
        }
        let Ok(Some(kept)) = left.kept else {
            return;
        };
        let still_works = still_works(&kept);
        let (done, finished) = mpsc::channel();
        self.revoking.push(finished);
        let homebase = self.profile.homebase.clone();
        let revoking = on_a_thread(
            move || {
                let _done = done;
                homebase.revoke_app_password(&kept.login, &kept.password_id)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            if let Err(error) = revoking.await {
                log::warn!("the app password of a removed account wasn't revoked: {error}");
                let problem = paragraph(&[text!("homebase.not_revoked", email = email), still_works]);
                this.update(cx, |_, cx| cx.emit(MailEvent::Problem(problem))).ok();
            }
        })
        .detach();
    }

    /// Waits up to [`QUIT_REVOKE`] for the app passwords still being revoked, whose logins the keyring no
    /// longer has. Blocks, as [`Mail::send_held_now`] does.
    pub(super) fn finish_revoking(&mut self) -> impl Future<Output = ()> + use<> {
        let revoking = std::mem::take(&mut self.revoking);
        async move {
            let until = Instant::now() + QUIT_REVOKE;
            for finished in revoking {
                let left = until.saturating_duration_since(Instant::now());
                if finished.recv_timeout(left) == Err(mpsc::RecvTimeoutError::Timeout) {
                    log::warn!("quit before the app password of a removed account was revoked");
                }
            }
        }
    }
}

fn revoke(homebase: Arc<dyn Homebase>, kept: Kept, cx: &App) -> Task<Result<(), Error>> {
    on_a_thread(
        move || homebase.revoke_app_password(&kept.login, &kept.password_id),
        cx,
    )
}

/// Where the user revokes the app password themselves.
fn still_works(kept: &Kept) -> SharedString {
    text!("homebase.revoke_there", label = &kept.password_label)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use engine::autoconfig::{ISPDB, Net, Unanswered};
    use engine::oauth::Provider;
    use engine::testing::FakeServer;
    use gpui_kit::{Entity, Subscription, TestAppContext};

    use super::*;
    use crate::fake_homebase::{
        FORGOT, FRODO, FakeHomebase, KEEPS, PASSWORD_ID, PASSWORD_LABEL, REPLACED, SLOW,
    };
    use crate::profile::Profile;

    const ADDRESS: &str = "frodo@shire.example";
    const PASSWORD: &str = "a-password-of-its-own";

    /// Knows the servers of [`ADDRESS`].
    struct Shire;

    impl Net for Shire {
        fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
            Ok((url == format!("{ISPDB}shire.example")).then(|| {
                "<clientConfig version=\"1.1\"><emailProvider id=\"shire.example\"><incomingServer \
                 type=\"imap\"><hostname>127.0.0.1</hostname><port>993</port><socketType>SSL</socketType>\
                 <username>%EMAILADDRESS%</username></incomingServer></emailProvider></clientConfig>"
                    .to_owned()
            }))
        }

        fn mx(&self, _: &str) -> Option<String> {
            None
        }
    }

    struct Opened {
        directory: tempfile::TempDir,
        mail: Entity<Mail>,
        homebase: Arc<FakeHomebase>,
        problems: Rc<RefCell<Vec<String>>>,
        _listening: Subscription,
    }

    impl Opened {
        /// A profile without accounts, whose mail server takes `password` for [`ADDRESS`].
        fn new(cx: &mut TestAppContext, password: &str) -> Self {
            cx.executor().allow_parking();
            let directory = tempfile::tempdir().unwrap();
            let homebase = Arc::new(FakeHomebase::new(ADDRESS, PASSWORD));
            let mut profile = Profile::scratch(directory.path());
            profile.homebase = homebase.clone();
            profile.autoconfig = Arc::new(Shire);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            mail.update(cx, |mail, _| {
                mail.fake_imap = Some(FakeServer::new(ADDRESS, password));
            });
            let problems = Rc::new(RefCell::new(Vec::new()));
            let said = problems.clone();
            let listening = cx.update(|cx| {
                cx.subscribe(&mail, move |_, event, _| {
                    if let MailEvent::Problem(problem) = event {
                        said.borrow_mut().push(problem.clone());
                    }
                })
            });
            Self {
                directory,
                mail,
                homebase,
                problems,
                _listening: listening,
            }
        }

        async fn add(
            &self,
            cx: &mut TestAppContext,
            identity: &str,
        ) -> Result<HomebaseAccount, AccountError> {
            let approving = self
                .mail
                .read_with(cx, |mail, cx| mail.approve_homebase(identity.into(), cx));
            let login = approving.await?;
            let adding = self
                .mail
                .update(cx, |mail, cx| mail.add_homebase(identity.into(), login, cx));
            adding.await
        }

        /// Edits `account` to sign in as `sam`, with the password it has.
        async fn edit_to_sam(&self, cx: &mut TestAppContext, account: AccountId) -> Result<(), AccountError> {
            let editing = self.mail.update(cx, |mail, cx| {
                mail.fake_imap = Some(FakeServer::new("sam", PASSWORD));
                let saved = mail.account(account).unwrap().clone();
                let edited = NewAccount {
                    email: ADDRESS.into(),
                    password: String::new(),
                    protocol: saved.protocol,
                    host: saved.host,
                    port: saved.port,
                    tls: saved.tls,
                    username: "sam".into(),
                    smtp: None,
                    oauth: None,
                };
                mail.edit_account(account, edited, cx)
            });
            editing.await
        }

        fn kept(&self, cx: &TestAppContext) -> Option<Kept> {
            self.mail.read_with(cx, |mail, _| {
                Kept::of(&mail.profile.passwords, &mail.accounts.last()?.account).unwrap()
            })
        }

        fn wait_for_problems(&self, cx: &mut TestAppContext, count: usize) {
            for _ in 0..200 {
                cx.run_until_parked();
                if self.problems.borrow().len() == count {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Waits until as much was asked of the identity as `asked` says.
        fn expect_asked(&self, cx: &mut TestAppContext, asked: &[&str]) {
            let mut seen = Vec::new();
            for _ in 0..1000 {
                cx.run_until_parked();
                seen.extend(self.homebase.asked());
                if seen.len() >= asked.len() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(seen, asked);
        }
    }

    #[gpui_kit::test]
    async fn an_approved_mailbox_is_added_with_its_servers_password_and_every_key(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, PASSWORD);
        let added = opened.add(cx, FRODO).await.unwrap();
        assert_eq!((added.encrypted, added.keys, added.unreadable), (true, 2, 0));
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://frodo.example.com/approve")
        );
        let (old, current) = (opened.homebase.mail_to(0), opened.homebase.mail_to(1));
        let read = opened.mail.update(cx, |mail, _| {
            let account = &mail.accounts.last().unwrap().account;
            let password = mail.profile.passwords.get(&account.host, &account.username);
            let account = (account.id, account.host.clone(), password.unwrap());
            let opens = [old, current].map(|raw| {
                let read = crate::openpgp::read(raw.unwrap(), None, None, mail.store_mut());
                read.trust.undecryptable.is_none()
            });
            (account, opens)
        });
        assert_eq!(
            read,
            (
                (added.account, "127.0.0.1".into(), Some(PASSWORD.into())),
                [true, true]
            )
        );
        assert_eq!(opened.kept(cx).unwrap().password_id, PASSWORD_ID);
    }

    #[gpui_kit::test]
    async fn a_password_the_mail_server_refuses_is_revoked(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, "another");
        let refused = opened.add(cx, FRODO).await.unwrap_err();
        assert!(refused.message.starts_with("Homebase is ready, but"), "{refused}");
        opened.expect_asked(
            cx,
            &[
                "approve frodo.example.com",
                "password for frodo@shire.example",
                "revoke 7/a",
            ],
        );
        assert!(opened.mail.read_with(cx, |mail, _| mail.accounts.is_empty()));
    }

    #[gpui_kit::test]
    async fn a_login_homebase_no_longer_takes_is_approved_again_for_the_new_key(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, PASSWORD);
        let account = opened.add(cx, FRODO).await.unwrap().account;
        let ask = |cx: &mut TestAppContext| {
            opened
                .mail
                .update(cx, |mail, cx| mail.new_key_from_homebase(account, cx))
        };
        let nothing_new = ask(cx).await;
        let homebase = opened.homebase.clone();
        opened
            .mail
            .update(cx, |mail, _| mail.came_from_homebase(homebase, FORGOT))
            .unwrap();
        opened.homebase.asked();
        assert_eq!((nothing_new, ask(cx).await), (Ok(false), Ok(true)));
        assert_eq!(opened.homebase.asked(), [format!("approve {FORGOT}")]);
        assert_eq!(opened.kept(cx).unwrap().login, REPLACED.into());
    }

    #[gpui_kit::test]
    async fn removing_the_account_revokes_its_app_password_or_says_where_to(cx: &mut TestAppContext) {
        for (identity, says) in [(FRODO, false), (KEEPS, true)] {
            let opened = Opened::new(cx, PASSWORD);
            let account = opened.add(cx, identity).await.unwrap().account;
            opened.homebase.asked();
            opened
                .mail
                .update(cx, |mail, cx| mail.remove_account(account, cx))
                .await;
            opened.expect_asked(cx, &["revoke 7/a"]);
            opened.wait_for_problems(cx, usize::from(says));
            let expected = says.then(|| {
                format!(
                    "{ADDRESS} is removed, but its app password still works. In the Homebase app, open Email \
                     secrets and revoke “{PASSWORD_LABEL}”."
                )
            });
            assert_eq!(
                *opened.problems.borrow(),
                expected.into_iter().collect::<Vec<_>>()
            );
        }
    }

    #[gpui_kit::test]
    async fn quitting_waits_for_the_app_password_of_a_removed_account_to_be_revoked(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, PASSWORD);
        let account = opened.add(cx, SLOW).await.unwrap().account;
        opened.homebase.asked();
        opened
            .mail
            .update(cx, |mail, cx| mail.remove_account(account, cx))
            .await;
        cx.quit();
        assert_eq!(opened.homebase.asked(), ["revoke 7/a"]);
    }

    #[gpui_kit::test]
    async fn adding_the_account_again_revokes_its_earlier_app_password_or_says_where_to(
        cx: &mut TestAppContext,
    ) {
        let all = ["approve", "password", "revoke 6/a"].as_slice();
        for (identity, readable, asked, says) in [
            (FRODO, true, all, None),
            (
                KEEPS,
                true,
                all,
                Some("its earlier app password still works. In the Homebase app, open Email secrets"),
            ),
            (
                FRODO,
                false,
                &all[..2],
                Some("If it did, that password may still work. In the Homebase app, open Email secrets"),
            ),
        ] {
            let opened = Opened::new(cx, PASSWORD);
            opened.add(cx, identity).await.unwrap();
            opened.homebase.asked();
            opened.mail.read_with(cx, |mail, _| {
                let (passwords, account) = (&mail.profile.passwords, &mail.accounts[0].account);
                let before = Kept {
                    identity: identity.into(),
                    password_id: "6/a".into(),
                    password_label: PASSWORD_LABEL.into(),
                    login: FORGOT.into(),
                };
                before.keep(passwords, account).unwrap();
                if !readable {
                    passwords.fail_next(&format!("homebase:{}", account.host), &account.username);
                }
            });
            opened.add(cx, identity).await.unwrap();
            let seen = opened.homebase.asked();
            assert_eq!(seen.len(), asked.len(), "{seen:?}");
            for (seen, asked) in seen.iter().zip(asked) {
                assert!(seen.starts_with(asked), "{seen}");
            }
            let problems = opened.problems.borrow();
            assert_eq!(problems.len(), usize::from(says.is_some()), "{problems:?}");
            if let Some(says) = says {
                assert!(problems[0].contains(says), "{problems:?}");
            }
            assert_eq!(opened.kept(cx).unwrap().password_id, PASSWORD_ID);
        }
    }

    #[gpui_kit::test]
    async fn removing_an_account_whose_homebase_login_cannot_be_read_says_what_may_still_work(
        cx: &mut TestAppContext,
    ) {
        for signed_in_by_provider in [false, true] {
            let opened = Opened::new(cx, PASSWORD);
            let account = opened.add(cx, FRODO).await.unwrap().account;
            opened.homebase.asked();
            let removing = opened.mail.update(cx, |mail, cx| {
                let removed = &mut mail.accounts.last_mut().unwrap().account;
                removed.oauth = signed_in_by_provider.then_some(Provider::Google);
                let host = format!("homebase:{}", removed.host);
                mail.profile.passwords.fail_next(&host, &removed.username);
                mail.remove_account(account, cx)
            });
            removing.await;
            let problems = opened.problems.borrow();
            let says = |text| problems.iter().any(|problem: &String| problem.contains(text));
            assert_eq!(
                (
                    problems.len(),
                    says("its app password may still work. In the Homebase app, open Email secrets"),
                    says("locked")
                ),
                match signed_in_by_provider {
                    true => (0, false, false),
                    false => (1, true, true),
                }
            );
            assert!(opened.homebase.asked().is_empty());
        }
    }

    #[gpui_kit::test]
    async fn a_homebase_login_left_in_the_keyring_is_said_and_its_password_still_revoked(
        cx: &mut TestAppContext,
    ) {
        for readable in [true, false] {
            let opened = Opened::new(cx, PASSWORD);
            opened.add(cx, FRODO).await.unwrap();
            opened.homebase.asked();
            let left = Left {
                kept: match readable {
                    true => Ok(opened.kept(cx)),
                    false => Err(PasswordError::Read("locked".into())),
                },
                forgotten: Err(PasswordError::Remove("locked".into())),
            };
            opened
                .mail
                .update(cx, |mail, cx| mail.leave_homebase(ADDRESS.into(), left, cx));
            opened.wait_for_problems(cx, 1);
            let (asked, says): (&[&str], &[&str]) = match readable {
                true => (&["revoke 7/a"], &["its Homebase sign-in is still in the keyring"]),
                false => (
                    &[],
                    &[
                        "its app password may still work",
                        "its Homebase sign-in may still be in the keyring",
                    ],
                ),
            };
            opened.expect_asked(cx, asked);
            let problems = opened.problems.borrow();
            assert_eq!(problems.len(), 1, "{problems:?}");
            for text in says {
                assert!(problems[0].contains(text), "{problems:?}");
            }
        }
    }

    #[gpui_kit::test]
    async fn an_approval_is_kept_for_the_account_as_it_is_by_then(cx: &mut TestAppContext) {
        let removed: fn(&mut Mail) = |mail| mail.accounts.clear();
        let renamed: fn(&mut Mail) = |mail| mail.accounts[0].account.username = "sam".into();
        let cases = [
            (removed, Err(said(NotKept::Removed)), [Some(FORGOT), None]),
            (renamed, Ok(true), [Some(FORGOT), Some(REPLACED)]),
        ];
        for (meanwhile, answer, logins) in cases {
            let opened = Opened::new(cx, PASSWORD);
            let id = opened.add(cx, FRODO).await.unwrap().account;
            let homebase = opened.homebase.clone();
            let (before, asking) = opened.mail.update(cx, |mail, cx| {
                mail.came_from_homebase(homebase, FORGOT).unwrap();
                let before = mail.account(id).unwrap().clone();
                let asking = mail.new_key_from_homebase(id, cx);
                meanwhile(mail);
                (before, asking)
            });
            assert_eq!(asking.await, answer);
            let after = Account {
                username: "sam".into(),
                ..before.clone()
            };
            let kept = opened.mail.read_with(cx, |mail, _| {
                [before, after].map(|account| Kept::of(&mail.profile.passwords, &account).unwrap())
            });
            assert_eq!(
                kept.map(|kept| kept.map(|kept| kept.login)),
                logins.map(|login| login.map(Secret::from))
            );
        }
    }

    #[gpui_kit::test]
    async fn an_edit_to_another_login_takes_the_homebase_login_along(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, PASSWORD);
        let account = opened.add(cx, FRODO).await.unwrap().account;
        assert_eq!(opened.edit_to_sam(cx, account).await, Ok(()));
        assert_eq!(opened.kept(cx).unwrap().identity, FRODO);
    }

    #[gpui_kit::test]
    async fn an_edit_that_cannot_take_the_homebase_login_along_leaves_the_old_login_whole(
        cx: &mut TestAppContext,
    ) {
        for fails in [ADDRESS, "sam"] {
            let opened = Opened::new(cx, PASSWORD);
            let account = opened.add(cx, FRODO).await.unwrap().account;
            opened.mail.read_with(cx, |mail, _| {
                let host = format!("homebase:{}", mail.account(account).unwrap().host);
                mail.profile.passwords.fail_next(&host, fails);
            });
            let refused = opened.edit_to_sam(cx, account).await.unwrap_err();
            assert!(refused.message.contains("locked"), "{refused}");
            let (username, password) = opened.mail.read_with(cx, |mail, _| {
                let account = mail.account(account).unwrap();
                let password = mail.profile.passwords.get(&account.host, &account.username);
                (account.username.clone(), password.unwrap())
            });
            assert_eq!(
                (username.as_str(), password),
                (ADDRESS, Some(PASSWORD.into())),
                "{fails}"
            );
            assert_eq!(opened.kept(cx).unwrap().identity, FRODO);
        }
    }

    #[gpui_kit::test]
    async fn no_file_of_the_profile_shows_a_homebase_secret(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, PASSWORD);
        opened.add(cx, FRODO).await.unwrap();
        let keys = opened
            .mail
            .read_with(cx, |mail, _| mail.store().secret_keys().unwrap());
        assert_eq!(keys.len(), 2);
        let mut secrets = vec![PASSWORD.as_bytes().to_vec(), FRODO.as_bytes().to_vec()];
        for key in &keys {
            secrets.extend(
                mail_pgp::testing::secret_parts(key)
                    .into_iter()
                    .take(4)
                    .map(Vec::from),
            );
        }
        let files: Vec<_> = std::fs::read_dir(opened.directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect();
        assert!(!files.is_empty());
        for file in files {
            let bytes = std::fs::read(&file).unwrap();
            for secret in &secrets {
                assert!(!fixture::shows(&bytes, secret), "{}", file.display());
            }
        }
    }
}
