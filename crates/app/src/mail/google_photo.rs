//! The photo and the name Google has for the accounts signed in with it (docs/DESIGN.md, "Photos").

use std::io::Cursor;
use std::time::SystemTime;

use engine::oauth::Grant;
use engine::{AccountId, Credential, Error, Provider};
use gpui_kit::{AppContext as _, AsyncApp, Context, Task, WeakEntity};
use mail_service::account::NotKept;

use super::{Mail, login_hint};
use crate::google::{Google, Missing, PERSONAL_INFO, Person};
use crate::photo::{Photo, Picture, encode};
use crate::reasons::said;

/// Why Google is asked, which says what its answer may change.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Ask {
    /// The user just signed in: its photo shows unless the user chose one or none, and its first answer to
    /// this fills an empty name.
    SignedIn,
    /// The photo from Google may have changed there.
    Again,
    /// The user wants the photo from Google instead of what they chose, and nothing else.
    Instead,
}

/// Google's answer: a name, and a photo with the PNG to keep of it.
type Answer = Result<(Option<String>, Option<(Vec<u8>, Photo)>), Missing>;

impl Mail {
    /// Whether the user chose `account`'s photo or to have none; so too when the store can't say.
    pub(super) fn photo_is_chosen(&self, account: AccountId) -> bool {
        self.store.photo_is_chosen(account).unwrap_or(true)
    }

    /// Asks Google again for the photos that came from it: those the user went to change there, and the
    /// others once a day.
    pub(crate) fn refresh_google_photos(&mut self, now: SystemTime, cx: &mut Context<Self>) {
        let store = &self.store;
        let due: Vec<AccountId> = self
            .accounts
            .iter_mut()
            .filter(|state| state.account.oauth == Some(Provider::Google))
            .filter_map(|state| {
                let id = state.account.id;
                let changing = std::mem::take(&mut state.photo_changing);
                (changing || store.google_photo_is_due(id, now).unwrap_or(false)).then_some(id)
            })
            .collect();
        for account in due {
            self.ask_google(account, Ask::Again, cx);
        }
    }

    /// Opens the page of the Google account where its photo is changed. The next
    /// [`Mail::refresh_google_photos`] asks for the new one.
    pub(crate) fn change_photo_on_google(&mut self, account: AccountId, cx: &mut Context<Self>) {
        if let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) {
            state.photo_changing = true;
            cx.open_url(PERSONAL_INFO);
        }
    }

    /// Shows `account` with its Google photo in place of what the user chose. Google's sign-in page opens
    /// first unless the account's sign-in gives the permission already. Whatever fails leaves the
    /// account as it was. Dropping the task that awaits this gives up on the answer at once, even one that
    /// is already there: a task of its own in here would still take it.
    pub(crate) async fn use_google_photo(this: WeakEntity<Self>, account: AccountId, cx: &mut AsyncApp) {
        let may_ask = this.update(cx, |mail, _| mail.store.may_ask_google(account).unwrap_or(false));
        if may_ask.unwrap_or(false) && Self::photo_instead(&this, account, cx).await {
            return;
        }
        let Ok(signing_in) = this.update(cx, |mail, cx| mail.sign_in_again(account, cx)) else {
            return;
        };
        if signing_in.await.is_err() {
            log::warn!("the permission to ask Google for a photo wasn't given");
            return;
        }
        Self::photo_instead(&this, account, cx).await;
    }

    /// Whether the account's sign-in gives the permission to ask for the photo that then replaces its own.
    async fn photo_instead(this: &WeakEntity<Self>, account: AccountId, cx: &mut AsyncApp) -> bool {
        let why = Ask::Instead;
        let Ok(Some(asking)) = this.update(cx, |mail, cx| mail.googles_answer(account, why, cx)) else {
            return false;
        };
        let answer = asking.await;
        this.update(cx, |mail, cx| mail.google_answered(account, why, answer, cx))
            .unwrap_or(false)
    }

    /// Signs `account` in at Google in the browser and saves the new sign-in once its mail server takes it.
    fn sign_in_again(&mut self, account: AccountId, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let Some(saved) = self.account(account) else {
            return Task::ready(Err(said(NotKept::Removed)));
        };
        let email = saved.identities.default_identity().email;
        let login = login_hint(&saved.username, &email).to_owned();
        let signing_in = self.sign_in_with_browser(Provider::Google, &login, cx);
        cx.spawn(async move |this, cx| {
            let token = signing_in.await?;
            let saving = this
                .update(cx, |mail, cx| {
                    let saved = mail.account(account).cloned().ok_or(NotKept::Removed)?;
                    Ok::<_, NotKept>(mail.check_and_save(
                        saved.clone(),
                        token.into(),
                        true,
                        Some(saved),
                        false,
                        cx,
                    ))
                })
                .map_err(|error| error.to_string())?
                .map_err(said)?;
            saving.await.map_err(|error| error.to_string())
        })
    }

    /// Asks Google for `account`'s photo and name, and shows what it gives. A failure only goes to the log.
    pub(super) fn ask_google(&mut self, account: AccountId, why: Ask, cx: &mut Context<Self>) {
        let Some(asking) = self.googles_answer(account, why, cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let answer = asking.await;
            this.update(cx, |mail, cx| mail.google_answered(account, why, answer, cx))
                .ok();
        })
        .detach();
    }

    /// Asks Google off the UI thread, if `account` signs in there.
    fn googles_answer(
        &mut self,
        account: AccountId,
        why: Ask,
        cx: &mut Context<Self>,
    ) -> Option<Task<Answer>> {
        let grant = self.google_grant(account)?;
        self.record_google_asked(account, Some(SystemTime::now()));
        let with_photo = why == Ask::Instead || !self.photo_is_chosen(account);
        let google = self.profile.google.clone();
        Some(cx.background_spawn(async move {
            let Person { name, picture } = person(&google, &grant)?;
            let picture = picture.filter(|_| with_photo);
            let photo = picture.and_then(|at| {
                let png = middle_png(&google.picture(&at).ok()?).ok()?;
                Photo::decode(&png).map(|photo| (png, photo))
            });
            Ok((name, photo))
        }))
    }

    /// Shows and keeps what `answer` gives. Whether the account's sign-in gives the permission to ask.
    fn google_answered(
        &mut self,
        account: AccountId,
        why: Ask,
        answer: Answer,
        cx: &mut Context<Self>,
    ) -> bool {
        let (name, photo) = match answer {
            Ok(answer) => answer,
            Err(missing) => {
                log::warn!("Google gave no photo");
                let refused = missing == Missing::Refused;
                if refused {
                    self.record_google_asked(account, None);
                }
                return !refused;
            }
        };
        if why == Ask::SignedIn {
            self.offer_name(account, name, cx);
        }
        if let Some((png, photo)) = photo {
            match self.store.set_google_photo(account, &png, why == Ask::Instead) {
                Ok(true) => self.show_photo(account, Some(photo), cx),
                Ok(false) => {}
                Err(error) => log::warn!("the photo from Google wasn't kept: {error}"),
            }
        }
        true
    }

    /// Fills `account`'s empty name with the one Google has, the first time only: one that is empty after
    /// that is so because the user emptied it.
    fn offer_name(&mut self, account: AccountId, name: Option<String>, cx: &mut Context<Self>) {
        if self.store.google_name_offered(account).unwrap_or(true) {
            return;
        }
        let unnamed = self.account(account).is_some_and(|account| {
            let sender = account.identities.default_identity().name;
            account.name.is_none() && sender.is_none_or(|name| name.is_empty())
        });
        if unnamed
            && let Some(name) = name
            && let Err(error) = self.rename_account(account, &name, cx)
        {
            log::warn!("the account's name from Google wasn't kept: {error}");
            return;
        }
        if let Err(error) = self.store.set_google_name_offered(account) {
            log::warn!("that Google's name was offered can't be recorded: {error}");
        }
    }

    /// The sign-in `account` syncs with, if it is with Google.
    fn google_grant(&self, account: AccountId) -> Option<Grant> {
        let login = self.worker(account)?.login();
        match &login.credential {
            Credential::OAuth(grant) if login.account.oauth == Some(Provider::Google) => Some(grant.clone()),
            _ => None,
        }
    }

    /// Shows `account` as one signed in with Google, which has `picture` as its photo.
    #[cfg(any(test, feature = "driver"))]
    pub(crate) fn show_google_account(
        &mut self,
        account: AccountId,
        picture: Option<&[u8]>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.change_account(
            account,
            |account| {
                account.oauth = Some(Provider::Google);
                Ok(())
            },
            cx,
        )
        .map_err(said)?;
        if let Some(picture) = picture {
            let png = middle_png(picture)?;
            self.store.set_google_photo(account, &png, true).map_err(said)?;
            self.show_photo(account, Photo::decode(&png), cx);
        }
        Ok(())
    }

    fn record_google_asked(&mut self, account: AccountId, at: Option<SystemTime>) {
        if let Err(error) = self.store.set_google_asked(account, at) {
            log::warn!("when Google was asked for a photo can't be recorded: {error}");
        }
    }
}

fn person(google: &Google, grant: &Grant) -> Result<Person, Missing> {
    let token = grant.profile_token().map_err(|error| match error {
        Error::Auth(_) => Missing::Refused,
        _ => Missing::Unusable,
    })?;
    google.person(&token)
}

/// The middle of the `encoded` picture, as the PNG to keep.
fn middle_png(encoded: &[u8]) -> Result<Vec<u8>, String> {
    let picture = Picture::decode(Cursor::new(encoded))?;
    encode(&picture.square(picture.centred()))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::net::TcpListener;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use engine::testing::FakeServer;
    use engine::{Protocol, TlsMode};
    use gpui_kit::{Entity, Subscription, TestAppContext};
    use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};

    use super::*;
    use crate::Profile;
    use crate::google::testing::{
        ABOUT, Answer, MAIL_ONLY, MAIL_TOKEN, PERMITTED, PICTURE, PROFILE_TOKEN, Server,
    };
    use crate::mail::{MailEvent, NewAccount, Status};
    use crate::photo::SIDE;

    const ADA: AccountId = AccountId(1);

    /// A profile without accounts, whose Google is `google`, whose mail server takes the login `ada`, and
    /// what it said was wrong.
    struct Opened {
        _directory: tempfile::TempDir,
        /// Never answers, so a sync that started stays at it.
        silent: TcpListener,
        mail: Entity<Mail>,
        google: Server,
        problems: Rc<RefCell<Vec<String>>>,
        _listening: Subscription,
    }

    impl Opened {
        fn new(cx: &mut TestAppContext, answers: Vec<Answer>) -> Self {
            cx.executor().allow_parking();
            let google = Server::start(answers);
            let directory = tempfile::tempdir().unwrap();
            let mut profile = Profile::scratch(directory.path());
            let client = google.client();
            profile.oauth = Arc::new(move |_| Some(client.clone()));
            profile.google = Google::via(&google.base);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            mail.update(cx, |mail, _| {
                mail.fake_imap = Some(FakeServer::new("ada", MAIL_TOKEN));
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
                _directory: directory,
                silent: TcpListener::bind("127.0.0.1:0").unwrap(),
                mail,
                google,
                problems,
                _listening: listening,
            }
        }

        /// Signs the account in with the refresh token `token`, again when it is there, and waits for what
        /// that starts.
        async fn sign_in(&self, cx: &mut TestAppContext, token: &str) {
            let new = NewAccount {
                email: "ada@example.org".into(),
                password: token.into(),
                protocol: Protocol::Imap,
                host: "127.0.0.1".into(),
                port: self.silent.local_addr().unwrap().port(),
                tls: TlsMode::Implicit,
                username: "ada".into(),
                smtp: None,
                oauth: Some(Provider::Google),
            };
            let adding = self.mail.update(cx, |mail, cx| mail.add_account(new, cx));
            assert_eq!(adding.await, Ok(()));
            cx.run_until_parked();
        }

        /// Asks as when the user comes back to the window `hours` from now.
        fn come_back(&self, cx: &mut TestAppContext, hours: u64) {
            let now = SystemTime::now() + Duration::from_secs(hours * 60 * 60);
            self.mail
                .update(cx, |mail, cx| mail.refresh_google_photos(now, cx));
            cx.run_until_parked();
        }

        /// The account's name, and the side and the middle of its photo in the store when it shows it.
        fn shown(&self, cx: &mut TestAppContext) -> (String, Option<(u32, [u8; 3])>) {
            self.mail.update(cx, |mail, _| {
                let [state] = &mail.accounts[..] else {
                    panic!("one account")
                };
                let kept = mail.store.account_photo(ADA).unwrap();
                assert_eq!(kept.is_some(), state.photo.is_some());
                let photo = kept.map(|png| {
                    let photo = image::load_from_memory(&png).unwrap().into_rgb8();
                    let middle = photo.get_pixel(photo.width() / 2, photo.height() / 2);
                    (photo.width(), middle.0)
                });
                let sender = state.account.identities.default_identity().name;
                (sender.unwrap_or_default(), photo)
            })
        }
    }

    const BLUE: [u8; 3] = [31, 95, 166];
    const RED: [u8; 3] = [200, 30, 30];

    /// A PNG 400 pixels wide and 256 high, [`BLUE`] in its middle and black at its sides.
    fn wide() -> Vec<u8> {
        let mut png = Cursor::new(Vec::new());
        RgbImage::from_fn(400, 256, |x, _| {
            Rgb(if (72..328).contains(&x) { BLUE } else { [0; 3] })
        })
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
        png.into_inner()
    }

    fn ada() -> Vec<Answer> {
        vec![Answer::ada(), Answer::ok(PICTURE, wide())]
    }

    async fn choose(opened: &Opened, cx: &mut TestAppContext) {
        let [r, g, b] = RED;
        let square = RgbaImage::from_pixel(8, 8, Rgba([r, g, b, 255]));
        let choosing = opened
            .mail
            .update(cx, |mail, cx| mail.choose_photo(ADA, square, cx));
        choosing.await.unwrap();
    }

    #[gpui_kit::test]
    async fn a_sign_in_with_google_asks_once_and_shows_the_photo_and_the_name(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, ada());
        opened.sign_in(cx, PERMITTED).await;
        assert_eq!(opened.shown(cx), ("Ada Lovelace".to_owned(), Some((SIDE, BLUE))));
        opened.come_back(cx, 0);
        assert_eq!(
            opened.google.asked(),
            [
                (ABOUT.to_owned(), Some(format!("Bearer {PROFILE_TOKEN}"))),
                (PICTURE.to_owned(), None),
            ]
        );
        assert!(cx.update(|cx| opened.mail.read(cx).accounts()[0].photo_from_google));
    }

    #[gpui_kit::test]
    async fn googles_name_never_replaces_one_the_user_typed(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, ada());
        opened.sign_in(cx, MAIL_ONLY).await;
        let rename = |cx: &mut TestAppContext, name: &str| {
            opened
                .mail
                .update(cx, |mail, cx| mail.rename_account(ADA, name, cx))
                .unwrap();
        };
        rename(cx, "Choir");
        opened.sign_in(cx, PERMITTED).await;
        assert_eq!(opened.shown(cx), ("Choir".to_owned(), Some((SIDE, BLUE))));
        rename(cx, "");
        opened.come_back(cx, 25);
        assert_eq!(opened.google.paths().len(), 4);
        assert_eq!(opened.shown(cx).0, "");
        opened.sign_in(cx, PERMITTED).await;
        assert_eq!(opened.shown(cx).0, "", "a new sign-in");
        choose(&opened, cx).await;
        Mail::use_google_photo(opened.mail.downgrade(), ADA, &mut cx.to_async()).await;
        assert_eq!(opened.shown(cx), (String::new(), Some((SIDE, BLUE))));
        let sender = cx.update(|cx| {
            let mail = opened.mail.read(cx);
            mail.identities(ADA).unwrap().default_identity().name
        });
        assert_eq!(sender, None);
    }

    #[gpui_kit::test]
    async fn googles_name_comes_with_the_first_sign_in_it_answers(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, vec![Answer::failure(ABOUT, 500)]);
        opened.sign_in(cx, PERMITTED).await;
        assert_eq!(opened.shown(cx), (String::new(), None));
        let working = Server::start(ada());
        opened.mail.update(cx, |mail, _| {
            mail.profile.google = Google::via(&working.base);
        });
        Mail::use_google_photo(opened.mail.downgrade(), ADA, &mut cx.to_async()).await;
        assert_eq!(opened.shown(cx), (String::new(), Some((SIDE, BLUE))));
        opened.sign_in(cx, PERMITTED).await;
        assert_eq!(opened.shown(cx).0, "Ada Lovelace");
    }

    #[gpui_kit::test]
    async fn a_chosen_or_removed_photo_stays_after_a_new_sign_in(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, ada());
        opened.sign_in(cx, PERMITTED).await;
        choose(&opened, cx).await;
        opened.sign_in(cx, PERMITTED).await;
        opened.come_back(cx, 25);
        assert_eq!(opened.shown(cx).1, Some((8, RED)));
        opened
            .mail
            .update(cx, |mail, cx| mail.remove_photo(ADA, cx))
            .unwrap();
        opened.sign_in(cx, PERMITTED).await;
        opened.come_back(cx, 25);
        assert_eq!(opened.shown(cx).1, None);
        assert_eq!(opened.google.paths(), [ABOUT, PICTURE, ABOUT, ABOUT]);
    }

    #[gpui_kit::test]
    async fn googles_photo_is_asked_for_again_once_a_day(cx: &mut TestAppContext) {
        let opened = Opened::new(cx, ada());
        opened.sign_in(cx, PERMITTED).await;
        let asked = [23, 25, 23].map(|hours| {
            opened.come_back(cx, hours);
            opened.google.paths().len()
        });
        assert_eq!(asked, [2, 4, 4]);
    }

    #[gpui_kit::test]
    async fn without_the_permission_or_an_answer_mail_works_and_nothing_is_said(cx: &mut TestAppContext) {
        let elsewhere = r#"{"name":"","picture":"https://example.org/a"}"#;
        let cases = [
            ("no permission", MAIL_ONLY, ada(), 0),
            ("refused", PERMITTED, vec![Answer::failure(ABOUT, 403)], 1),
            ("failing", PERMITTED, vec![Answer::failure(ABOUT, 500)], 1),
            ("elsewhere", PERMITTED, vec![Answer::ok(ABOUT, elsewhere)], 1),
            (
                "no picture",
                PERMITTED,
                vec![Answer::ada(), Answer::ok(PICTURE, "<html>")],
                2,
            ),
        ];
        for (case, token, answers, asked) in cases {
            let opened = Opened::new(cx, answers);
            opened.sign_in(cx, token).await;
            opened.come_back(cx, 1);
            let status = cx.update(|cx| opened.mail.read(cx).accounts()[0].status.clone());
            assert_eq!(status, Status::Syncing, "{case}");
            assert_eq!(opened.shown(cx).1, None, "{case}");
            assert_eq!(opened.problems.borrow()[..], [""; 0], "{case}");
            assert_eq!(opened.google.paths().len(), asked, "{case}");
        }
    }

    #[gpui_kit::test]
    async fn no_token_picture_address_or_name_is_logged(cx: &mut TestAppContext) {
        /// Keeps what Merle's log could hold: other libraries are heard from `info` up only
        /// (`mail_service::diagnostics`).
        struct Log(Arc<Mutex<String>>);
        impl log::Log for Log {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }

            fn log(&self, record: &log::Record) {
                if record.level() <= log::Level::Info || !record.target().starts_with("ureq") {
                    let line = format!("{} {}\n", record.target(), record.args());
                    self.0.lock().unwrap().push_str(&line);
                }
            }

            fn flush(&self) {}
        }
        let logged = Arc::new(Mutex::new(String::new()));
        log::set_boxed_logger(Box::new(Log(logged.clone()))).unwrap();
        log::set_max_level(log::LevelFilter::Trace);
        for answers in [
            ada(),
            vec![Answer::ada()],
            vec![
                Answer::ada(),
                Answer::redirect(PICTURE, "https://example.org/a/ada"),
            ],
            vec![Answer::failure(ABOUT, 401)],
        ] {
            let opened = Opened::new(cx, answers);
            opened.sign_in(cx, PERMITTED).await;
        }
        let logged = logged.lock().unwrap();
        assert!(logged.contains("Google gave no photo"), "{logged}");
        for private in [PERMITTED, PROFILE_TOKEN, "a/ada", "googleusercontent", "Lovelace"] {
            assert!(!logged.contains(private), "{private}: {logged}");
        }
    }
}
