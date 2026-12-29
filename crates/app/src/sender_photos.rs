//! The photos of the people who write to the user (docs/DESIGN.md, "Photos"): the one in the key kept for
//! an address, or else what gravatar.com has, once the user lets Merle ask. The store decides whom it may
//! ask about ([`mail_store::Store::may_ask_for_photo`]). It lives in the app, so neither the MCP server nor
//! `merle serve` can ask (ADR-0008).

use std::collections::HashMap;
use std::ops::{ControlFlow, RangeInclusive};
use std::time::{Duration, Instant, SystemTime};

use engine::{Acceptance, MessageId};
use gpui_kit::{AppContext as _, AsyncApp, Context, Task, WeakEntity};
use mail_pgp::PublicKey;

use crate::gravatar::{Gravatar, Missing, code};
use crate::mail::{Bodies, Mail};
use crate::photo::{Photo, SENDER_SIDE, sender_png};

/// How many photos are kept decoded, at 84 KB each.
const PHOTOS: usize = 32;
/// How many senders are remembered as looked up.
const LOOKED_UP: usize = 512;
/// How many senders drawn wait to be looked up, or asked about: the ones drawn last.
const WAITING: usize = 64;
/// How long what was found here for a sender holds.
const LOOK_AGAIN: Duration = Duration::from_secs(10);
/// How many seconds pass before gravatar.com is asked about the senders drawn meanwhile. Who has waited for
/// less than the least of them is left for the next time, so that no request says when a message came.
const WAIT: RangeInclusive<u64> = 5..=30;

/// An address in lower case, and the message its avatar is drawn for.
type Sender = (MessageId, String);

#[derive(Default)]
pub(crate) struct SenderPhotos {
    /// The photos drawn last by address, the latest at the end.
    photos: Vec<(String, Photo)>,
    /// When each sender was last looked up here, and whether they have a photo.
    looked_up: HashMap<Sender, (Instant, bool)>,
    to_look_up: Vec<Sender>,
    looking_up: Option<Task<()>>,
    /// Whom to ask about, and when each was queued.
    to_ask: Vec<(Instant, Sender)>,
    asking: Option<Task<()>>,
}

impl SenderPhotos {
    /// The photo of `address` if it is still in memory, now the one drawn last.
    fn drawn(&mut self, address: &str) -> Option<Photo> {
        let at = self.photos.iter().position(|(of, _)| of == address)?;
        self.photos[at..].rotate_left(1);
        self.photos.last().map(|(_, photo)| photo.clone())
    }

    /// Keeps `photo` as the one of `address`, drawn last, and returns the one let go for it.
    fn keep(&mut self, address: &str, photo: Photo) -> Option<Photo> {
        let before = self.photos.iter().position(|(of, _)| of == address);
        let (kept, let_go) = match before.map(|at| self.photos.remove(at).1) {
            Some(shown) if shown == photo => (shown, None),
            shown => (photo, shown),
        };
        self.photos.push((address.to_owned(), kept));
        let first = (self.photos.len() > PHOTOS).then(|| self.photos[0].0.clone());
        let_go.or_else(|| self.forget(&first?))
    }

    /// Queues `sender` to be looked up, in place of the one drawn longest ago when too many wait.
    fn look_up_soon(&mut self, sender: Sender, now: Instant) {
        if self.looked_up.len() >= LOOKED_UP {
            self.looked_up.retain(|_, (at, _)| *at + LOOK_AGAIN > now);
        }
        if self.looked_up.len() >= LOOKED_UP {
            self.looked_up.clear();
        }
        let has_photo = self.looked_up.get(&sender).is_some_and(|(_, photo)| *photo);
        self.looked_up.insert(sender.clone(), (now, has_photo));
        if let Some(passed) = queue(&mut self.to_look_up, sender) {
            self.looked_up.remove(&passed);
        }
    }

    /// Lets go of the photo of `address`, which the next draw looks up again.
    fn forget(&mut self, address: &str) -> Option<Photo> {
        self.looked_up.retain(|(_, of), _| of != address);
        let at = self.photos.iter().position(|(of, _)| of == address)?;
        Some(self.photos.remove(at).1)
    }
}

/// Adds `sender` to those `waiting`, and returns the first when that is one too many.
fn queue<T>(waiting: &mut Vec<T>, sender: T) -> Option<T> {
    waiting.push(sender);
    (waiting.len() > WAITING).then(|| waiting.remove(0))
}

/// What there is here for a sender.
#[derive(Default)]
struct Found {
    photo: Option<Photo>,
    may_ask: bool,
}

/// Reads the photo of `address` from their key, unless the user rejected it, or what gravatar.com had.
/// Nothing for mail that may be junk. The store is free while a photo is decoded.
fn look_up(bodies: &Bodies, (message, address): &Sender, now: SystemTime) -> mail_store::Result<Found> {
    let read = bodies.with_store(|store| {
        if store.may_be_junk(*message)? {
            return Ok(None);
        }
        let key = store.public_key(address)?;
        let key = key.filter(|kept| kept.acceptance != Acceptance::Rejected);
        let kept = store.sender_photo(address, now)?;
        Ok(Some((
            key,
            kept,
            store.may_ask_for_photo(*message, address, now)?,
        )))
    })?;
    let Some((key, kept, may_ask)) = read else {
        return Ok(Found::default());
    };
    let in_key = key.and_then(|kept| photo_in_key(&kept.key, address, now));
    Ok(Found {
        may_ask: may_ask && in_key.is_none(),
        photo: in_key.or_else(|| Photo::decode(&kept?)),
    })
}

/// The photo of `address` in their `key`.
fn photo_in_key(key: &[u8], address: &str, now: SystemTime) -> Option<Photo> {
    let key = PublicKey::from_bytes(key).ok()?;
    Photo::decode(&sender_png(key.photo(address, now)?)?)
}

/// Asks gravatar.com about `address` and keeps the answer, unless the store no longer lets it. Breaks when
/// there was no answer. Blocking: call it off the UI thread.
fn ask(
    gravatar: &Gravatar,
    bodies: &Bodies,
    message: MessageId,
    address: &str,
) -> mail_store::Result<ControlFlow<()>> {
    if !bodies.with_store(|store| store.claim_sender_photo(message, address, SystemTime::now()))? {
        return Ok(ControlFlow::Continue(()));
    }
    let png = match gravatar.picture(address, SENDER_SIDE) {
        Ok(encoded) => sender_png(&encoded),
        Err(Missing::None | Missing::Unfit) => None,
        Err(Missing::Unreachable) => return Ok(ControlFlow::Break(())),
    };
    bodies.with_store(|store| store.keep_sender_photo(address, png.as_deref(), SystemTime::now()))?;
    Ok(ControlFlow::Continue(()))
}

/// Asks about `senders` one after another, and stops at the first request without an answer.
async fn ask_in_turn(mail: WeakEntity<Mail>, senders: Vec<Sender>, cx: &mut AsyncApp) {
    for (message, address) in senders {
        let asking = mail.update(cx, |mail, cx| {
            let (gravatar, bodies, address) = (mail.profile.gravatar.clone(), mail.bodies(), address.clone());
            mail.any_online()
                .then(|| cx.background_spawn(async move { ask(&gravatar, &bodies, message, &address) }))
        });
        let Ok(Some(asking)) = asking else {
            return;
        };
        match asking.await {
            Ok(ControlFlow::Continue(())) => {}
            Ok(ControlFlow::Break(())) => return,
            Err(error) => {
                log::warn!("a sender's photo wasn't kept: {error}");
                return;
            }
        }
        let shown = mail.update(cx, |mail, cx| {
            if let Some(old) = mail.sender_photos.forget(&address) {
                old.drop_images(cx);
            }
        });
        if shown.is_err() {
            return;
        }
    }
}

impl Mail {
    /// The photo of `address`, whose avatar is drawn for `message`, if it is in memory. Otherwise it is
    /// looked up for a later draw, and gravatar.com asked in a while if it may be.
    pub(crate) fn sender_photo(
        &mut self,
        message: MessageId,
        address: &str,
        cx: &mut Context<Self>,
    ) -> Option<Photo> {
        let sender = (message, address.trim().to_lowercase());
        if sender.1.is_empty() {
            return None;
        }
        let now = cx.background_executor().now();
        let known = self.sender_photos.looked_up.get(&sender).copied();
        let photo = known
            .filter(|(_, has_photo)| *has_photo)
            .and_then(|_| self.sender_photos.drawn(&sender.1));
        if known.is_none_or(|(at, _)| at + LOOK_AGAIN <= now) {
            self.sender_photos.look_up_soon(sender, now);
            if self.sender_photos.looking_up.is_none() {
                self.look_up_senders(cx);
            }
        }
        photo
    }

    /// Lets go of every photo in memory and stops asking for more, as when the user's choice changed.
    pub(crate) fn forget_sender_photos(&mut self, cx: &mut Context<Self>) {
        for (_, photo) in std::mem::take(&mut self.sender_photos).photos {
            photo.drop_images(cx);
        }
    }

    fn look_up_senders(&mut self, cx: &mut Context<Self>) {
        let senders = std::mem::take(&mut self.sender_photos.to_look_up);
        if senders.is_empty() {
            self.sender_photos.looking_up = None;
            return;
        }
        let bodies = self.bodies();
        let looking = cx.background_spawn(async move {
            let now = SystemTime::now();
            senders
                .into_iter()
                .map(|sender| Ok((look_up(&bodies, &sender, now)?, sender)))
                .collect::<mail_store::Result<Vec<_>>>()
        });
        self.sender_photos.looking_up = Some(cx.spawn(async move |mail, cx| {
            let found = looking.await;
            mail.update(cx, |mail, cx| {
                match found {
                    Ok(found) => mail.show_found(found, cx),
                    Err(error) => log::warn!("senders' photos can't be read: {error}"),
                }
                mail.look_up_senders(cx);
            })
            .ok();
        }));
    }

    fn show_found(&mut self, found: Vec<(Found, Sender)>, cx: &mut Context<Self>) {
        let (online, now) = (self.any_online(), cx.background_executor().now());
        for (Found { photo, may_ask }, sender) in found {
            let photos = &mut self.sender_photos;
            if let Some((_, has_photo)) = photos.looked_up.get_mut(&sender) {
                *has_photo = photo.is_some();
            }
            if let Some(let_go) = photo.and_then(|photo| photos.keep(&sender.1, photo)) {
                let_go.drop_images(cx);
            }
            if may_ask && online && photos.to_ask.iter().all(|(_, (_, address))| *address != sender.1) {
                queue(&mut photos.to_ask, (now, sender));
            }
        }
        if !self.sender_photos.to_ask.is_empty() && self.sender_photos.asking.is_none() {
            self.ask_for_photos(cx);
        }
    }

    /// Asks gravatar.com about the senders who have waited long enough, two at a time, until none is left.
    fn ask_for_photos(&mut self, cx: &mut Context<Self>) {
        self.sender_photos.asking = Some(cx.spawn(async move |mail, cx| {
            loop {
                let wait = Duration::from_secs(fastrand::u64(WAIT));
                cx.background_executor().timer(wait).await;
                let waited = mail.update(cx, |mail, cx| {
                    let (now, least) = (cx.background_executor().now(), Duration::from_secs(*WAIT.start()));
                    let online = mail.any_online();
                    let waiting = &mut mail.sender_photos.to_ask;
                    if !online {
                        waiting.clear();
                    }
                    let waited = waiting.extract_if(.., |(queued, _)| *queued + least <= now);
                    waited.map(|(_, sender)| sender).collect::<Vec<_>>()
                });
                let Ok(mut senders) = waited else {
                    return;
                };
                // The order of the mail would say more than who writes.
                senders.sort_by_cached_key(|(_, address)| code(address));
                let rest = senders.split_off(senders.len() / 2);
                let asked = [senders, rest].map(|senders| {
                    let mail = mail.clone();
                    cx.spawn(async move |cx| ask_in_turn(mail, senders, cx).await)
                });
                for asked in asked {
                    asked.await;
                }
                let done = mail.update(cx, |mail, _| {
                    let done = mail.sender_photos.to_ask.is_empty();
                    if done {
                        mail.sender_photos.asking = None;
                    }
                    done
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        }));
    }

    fn any_online(&self) -> bool {
        self.accounts().iter().any(|state| self.online(state.account.id))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::io::Cursor;
    use std::rc::Rc;

    use engine::{
        AccountId, Address, Envelope, JunkStore as _, MailKey, MailboxRole, SenderPhotos as Choice,
    };
    use fixture::HttpServer;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Entity, TestAppContext};
    use image::{ImageFormat, Rgb, RgbImage};
    use mail_pgp::testing::TestKey;
    use mail_store::Store;

    use super::*;
    use crate::Profile;
    use crate::inbox::tests::Demo;
    use crate::mail::Status;

    const ACCOUNT: AccountId = AccountId(1);
    const OWN: &str = "demo1@example.org";
    const BOB: &str = "bob@example.org";
    const EVE: &str = "eve@example.org";

    fn request(address: &str) -> String {
        format!("/gravatar.com/avatar/{}?s=128&d=404", code(address))
    }

    fn picture(format: ImageFormat) -> Vec<u8> {
        picture_in([31, 95, 166], format)
    }

    fn picture_in(colour: [u8; 3], format: ImageFormat) -> Vec<u8> {
        let mut encoded = Cursor::new(Vec::new());
        RgbImage::from_pixel(128, 128, Rgb(colour))
            .write_to(&mut encoded, format)
            .unwrap();
        encoded.into_inner()
    }

    fn mailbox(store: &Store, role: MailboxRole) -> engine::MailboxId {
        let mailboxes = store.mailboxes(ACCOUNT).unwrap();
        let mut found = mailboxes
            .into_iter()
            .filter(|(_, mailbox)| mailbox.role == Some(role));
        found.next().unwrap().0
    }

    /// Mail from each of `senders` in the mailbox for `role`, which the junk filter lets through.
    fn mail_from(store: &mut Store, role: MailboxRole, senders: &[&str]) -> Vec<Sender> {
        let mailbox = mailbox(store, role);
        let from = |(uid, sender): (u32, &&str)| {
            crate::mail::tests::summary(
                uid,
                Envelope {
                    from: vec![Address {
                        name: None,
                        email: (*sender).to_owned(),
                    }],
                    message_id: Some(format!("{role:?}.{uid}.{sender}")),
                    date: Some(SystemTime::now()),
                    ..Envelope::default()
                },
            )
        };
        let messages: Vec<_> = (100..).zip(senders).map(from).collect();
        let ids = store.add_messages(mailbox, &messages).unwrap();
        store.junk_wanted(ACCOUNT).unwrap();
        ids.into_iter()
            .zip(senders.iter().map(|&sender| sender.to_owned()))
            .collect()
    }

    /// The mail of an account that is up to date, where Bob is the one the user wrote to and gravatar.com
    /// answers with `routes`.
    struct Setup {
        _directory: tempfile::TempDir,
        mail: Entity<Mail>,
        gravatar: HttpServer,
        senders: Vec<Sender>,
    }

    impl Setup {
        fn open(
            cx: &mut TestAppContext,
            choice: Choice,
            routes: Vec<(String, u16, Vec<u8>)>,
            seed: impl FnOnce(&mut Store) -> Vec<Sender>,
        ) -> Setup {
            cx.update(|cx| {
                gpui_kit::init(cx);
                crate::init(cx);
            });
            let directory = tempfile::tempdir().unwrap();
            let gravatar = HttpServer::start(routes);
            let mut profile = Profile::scratch(directory.path());
            profile.gravatar = Gravatar::via(&gravatar.base());
            let mut store = Store::open(&profile.database, &profile.key).unwrap();
            assert_eq!(crate::demo::seed(&mut store, 0).unwrap(), ACCOUNT);
            wrote_to_bob(&mut store);
            let senders = seed(&mut store);
            store
                .change_settings(|settings| settings.sender_photos = choice)
                .unwrap();
            drop(store);
            let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
            mail.update(cx, |mail, _| mail.set_status(ACCOUNT, Status::UpToDate));
            Setup {
                _directory: directory,
                mail,
                gravatar,
                senders,
            }
        }

        /// Draws every sender's avatar and says which have a photo.
        fn draw(&self, cx: &mut TestAppContext) -> Vec<bool> {
            let drawn = self.mail.update(cx, |mail, cx| {
                let senders = self.senders.iter();
                senders
                    .map(|(message, address)| mail.sender_photo(*message, address, cx).is_some())
                    .collect()
            });
            cx.run_until_parked();
            drawn
        }

        /// What was asked for, in the order of the addresses.
        fn requested(&self) -> Vec<String> {
            let mut requested = self.gravatar.requested();
            requested.sort();
            requested
        }
    }

    fn wrote_to_bob(store: &mut Store) {
        let bob = Address {
            name: None,
            email: BOB.into(),
        };
        store
            .record_sent("sent@example.org", &[bob], SystemTime::now())
            .unwrap();
    }

    fn pass(cx: &mut TestAppContext, seconds: u64) {
        cx.executor().advance_clock(Duration::from_secs(seconds));
        cx.run_until_parked();
    }

    fn requests(addresses: &[&str]) -> Vec<String> {
        let mut requests: Vec<_> = addresses.iter().map(|address| request(address)).collect();
        requests.sort();
        requests
    }

    #[gpui_kit::test]
    async fn with_keys_only_nothing_listed_opened_or_searched_is_asked_about(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            wrote_to_bob(store);
            mail_from(store, MailboxRole::Inbox, &[BOB, EVE]);
        })
        .await;
        let gravatar = HttpServer::start(Vec::new());
        let draw = |cx: &mut TestAppContext| {
            for _ in 0..4 {
                cx.update_window(demo.window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
                pass(cx, 15);
            }
        };
        let key = demo.mail.update(cx, |mail, _| {
            mail.profile.gravatar = Gravatar::via(&gravatar.base());
            MailKey {
                account: ACCOUNT,
                mailbox: mailbox(mail.store(), MailboxRole::Inbox),
                uid: engine::Uid::new(100).unwrap(),
            }
        });
        draw(cx);
        cx.update_window(demo.window, |_, window, cx| {
            demo.inbox
                .update(cx, |inbox, cx| inbox.open_message(key, window, cx));
        })
        .unwrap();
        draw(cx);
        demo.press(cx, "/");
        cx.update_window(demo.window, |_, window, cx| window.input("example", cx))
            .unwrap();
        draw(cx);
        assert!(cx.update(|cx| demo.inbox.read(cx).row_count(cx)) > 0, "found");
        assert_eq!(gravatar.requested(), [""; 0]);

        // The same rows, once the user lets Merle ask.
        let change = |settings: &mut engine::Settings| settings.sender_photos = Choice::WrittenTo;
        demo.mail
            .update(cx, |mail, cx| mail.change_settings(change, cx))
            .unwrap();
        cx.update_window(demo.window, |_, window, _| window.refresh())
            .unwrap();
        draw(cx);
        assert_eq!(gravatar.requested(), [request(BOB)]);
    }

    #[gpui_kit::test]
    fn each_choice_asks_only_about_whom_it_names_and_never_about_junk(cx: &mut TestAppContext) {
        let expected: [(Choice, &[&str]); 3] = [
            (Choice::KeysOnly, &[]),
            (Choice::WrittenTo, &[BOB]),
            (Choice::Everyone, &[BOB, EVE]),
        ];
        for (choice, asked) in expected {
            let setup = Setup::open(cx, choice, Vec::new(), |store| {
                let inbox = mail_from(store, MailboxRole::Inbox, &[BOB, EVE, OWN]);
                let junk = mail_from(store, MailboxRole::Junk, &["prize@example.org"]);
                [inbox, junk].concat()
            });
            for _ in 0..3 {
                setup.draw(cx);
                pass(cx, 30);
            }
            assert_eq!(setup.requested(), requests(asked), "{choice:?}");
        }
    }

    #[gpui_kit::test]
    fn requests_leave_neither_at_once_nor_in_the_order_of_the_mail(cx: &mut TestAppContext) {
        let mut senders: Vec<String> = (0..8).map(|n| format!("sender{n}@example.com")).collect();
        senders.sort_by_key(|address| std::cmp::Reverse(code(address)));
        let senders: Vec<&str> = senders.iter().map(String::as_str).collect();
        let setup = Setup::open(cx, Choice::Everyone, Vec::new(), |store| {
            mail_from(store, MailboxRole::Inbox, &senders)
        });
        setup.draw(cx);
        pass(cx, WAIT.start() - 1);
        assert_eq!(setup.gravatar.requested(), [""; 0]);
        pass(cx, *WAIT.end());
        let mail_order: Vec<_> = senders.iter().map(|address| request(address)).collect();
        assert_eq!(setup.requested(), requests(&senders));
        assert_ne!(setup.gravatar.requested(), mail_order);
    }

    #[gpui_kit::test]
    fn a_sender_drawn_while_others_wait_is_not_asked_about_at_once(cx: &mut TestAppContext) {
        let senders: Vec<String> = (0..40).map(|n| format!("sender{n}@example.com")).collect();
        let senders: Vec<&str> = senders.iter().map(String::as_str).collect();
        let mut setup = Setup::open(cx, Choice::Everyone, Vec::new(), |store| {
            mail_from(store, MailboxRole::Inbox, &senders)
        });
        // One is drawn every second, so one is always drawn just before the requests go out.
        for (second, sender) in std::mem::take(&mut setup.senders).into_iter().enumerate() {
            setup.senders = vec![sender];
            setup.draw(cx);
            pass(cx, 1);
            let requested = setup.gravatar.requested();
            for recent in &senders[second.saturating_sub(3)..=second] {
                assert!(!requested.contains(&request(recent)), "{recent} at {second}");
            }
        }
        assert!(!setup.gravatar.requested().is_empty());
        for _ in 0..2 {
            pass(cx, *WAIT.end());
        }
        assert_eq!(setup.requested(), requests(&senders));
    }

    #[gpui_kit::test]
    fn the_photo_in_a_key_imported_later_replaces_the_one_shown(cx: &mut TestAppContext) {
        let routes = vec![(request(EVE), 200, picture(ImageFormat::Png))];
        let setup = Setup::open(cx, Choice::Everyone, routes, |store| {
            mail_from(store, MailboxRole::Inbox, &[EVE])
        });
        let shown = |cx: &mut TestAppContext| {
            pass(cx, LOOK_AGAIN.as_secs());
            setup.draw(cx);
            let (message, address) = &setup.senders[0];
            setup
                .mail
                .update(cx, |mail, cx| mail.sender_photo(*message, address, cx))
        };
        let kept = |encoded: &[u8]| Photo::decode(&sender_png(encoded).unwrap());
        setup.draw(cx);
        pass(cx, *WAIT.end());
        assert!(shown(cx) == kept(&picture(ImageFormat::Png)));
        let in_key = picture_in([166, 95, 31], ImageFormat::Jpeg);
        let key = TestKey::new(&[EVE]).with_photo(&in_key).public_key();
        setup.mail.update(cx, |mail, _| {
            let key = key.to_bytes().unwrap();
            mail.store_mut().import_public_key(EVE, &key).unwrap();
        });
        assert!(shown(cx) == kept(&in_key));
    }

    #[gpui_kit::test]
    fn a_photo_let_go_for_others_is_back_when_its_sender_is_drawn_again(cx: &mut TestAppContext) {
        let senders: Vec<String> = (0..=PHOTOS).map(|n| format!("sender{n}@example.com")).collect();
        let senders: Vec<&str> = senders.iter().map(String::as_str).collect();
        let png = picture(ImageFormat::Png);
        let routes = senders.iter().map(|sender| (request(sender), 200, png.clone()));
        let mut setup = Setup::open(cx, Choice::Everyone, routes.collect(), |store| {
            mail_from(store, MailboxRole::Inbox, &senders)
        });
        setup.draw(cx);
        pass(cx, *WAIT.end());
        setup.draw(cx);
        setup.senders.truncate(1);
        assert_eq!(setup.draw(cx), [false], "let go");
        assert_eq!(setup.draw(cx), [true], "without waiting");
    }

    #[gpui_kit::test]
    fn an_answer_that_is_no_picture_counts_as_none(cx: &mut TestAppContext) {
        let png = picture(ImageFormat::Png);
        let answers = [
            ("good@example.com", picture(ImageFormat::Jpeg)),
            ("large@example.com", vec![0; (1 << 20) + 1]),
            (
                "page@example.com",
                b"<!doctype html><title>Hello</title>".to_vec(),
            ),
            ("moving@example.com", picture(ImageFormat::Gif)),
            ("broken@example.com", png[..png.len() / 2].to_vec()),
        ];
        let senders = answers.each_ref().map(|(address, _)| *address);
        let routes = answers.map(|(address, body)| (request(address), 200, body));
        let setup = Setup::open(cx, Choice::Everyone, routes.into(), |store| {
            mail_from(store, MailboxRole::Inbox, &senders)
        });
        setup.draw(cx);
        pass(cx, *WAIT.end());
        assert_eq!(setup.requested(), requests(&senders));
        setup.draw(cx);
        assert_eq!(setup.draw(cx), [true, false, false, false, false]);
        let later = SystemTime::now() + Duration::from_secs(29 * 24 * 60 * 60);
        let asked_again = setup.mail.update(cx, |mail, _| {
            let mut senders = setup.senders.iter();
            senders
                .any(|(message, address)| mail.store().may_ask_for_photo(*message, address, later).unwrap())
        });
        assert!(!asked_again);
    }

    #[gpui_kit::test]
    fn narrowing_the_choice_stops_asking_at_once(cx: &mut TestAppContext) {
        let routes = vec![(request(EVE), 200, picture(ImageFormat::Png))];
        let mut setup = Setup::open(cx, Choice::Everyone, routes, |store| {
            mail_from(store, MailboxRole::Inbox, &[EVE, "late@example.com"])
        });
        let late = setup.senders.split_off(1);
        setup.draw(cx);
        pass(cx, *WAIT.end());
        setup.draw(cx);
        assert_eq!(setup.draw(cx), [true]);
        setup.senders.extend(late);
        setup.draw(cx);
        setup
            .mail
            .update(cx, |mail, cx| {
                mail.change_settings(|settings| settings.sender_photos = Choice::WrittenTo, cx)
            })
            .unwrap();
        for _ in 0..3 {
            assert_eq!(setup.draw(cx), [false, false]);
            pass(cx, *WAIT.end());
        }
        assert_eq!(setup.gravatar.requested(), [request(EVE)]);
    }

    #[gpui_kit::test]
    fn ten_thousand_senders_keep_under_3_mb_of_photos(cx: &mut TestAppContext) {
        let setup = Setup::open(cx, Choice::Everyone, Vec::new(), |_| Vec::new());
        let photo = Photo::decode(&sender_png(&picture(ImageFormat::Png)).unwrap()).unwrap();
        setup.mail.update(cx, |mail, cx| {
            for n in 0..10_000 {
                let sender = (MessageId(n), format!("sender{n}@example.com"));
                mail.sender_photo(sender.0, &sender.1, cx);
                let found = Found {
                    photo: Some(photo.clone()),
                    may_ask: true,
                };
                mail.show_found(vec![(found, sender)], cx);
            }
            let held = &mail.sender_photos;
            let bytes: usize = held.photos.iter().map(|(_, photo)| photo.bytes()).sum();
            assert!(
                held.photos.len() == PHOTOS && bytes < 3_000_000,
                "{} photos of {bytes} bytes",
                held.photos.len()
            );
            assert!(held.looked_up.len() <= LOOKED_UP);
            assert!(held.to_look_up.len() <= WAITING && held.to_ask.len() <= WAITING);
        });
    }

    #[gpui_kit::test]
    fn offline_nothing_is_queued_or_said(cx: &mut TestAppContext) {
        let setup = Setup::open(cx, Choice::Everyone, Vec::new(), |store| {
            mail_from(store, MailboxRole::Inbox, &[BOB, EVE])
        });
        let said = Rc::new(Cell::new(0));
        let _listening = cx.update(|cx| {
            let said = said.clone();
            cx.subscribe(&setup.mail, move |_, _: &crate::MailEvent, _| {
                said.set(said.get() + 1);
            })
        });
        let set_status = |cx: &mut TestAppContext, status| {
            setup.mail.update(cx, |mail, _| mail.set_status(ACCOUNT, status));
        };
        // Offline when the rows are drawn, then only once their senders wait to be asked about.
        set_status(cx, Status::Offline);
        setup.draw(cx);
        set_status(cx, Status::UpToDate);
        pass(cx, 9);
        setup.draw(cx);
        pass(cx, 2);
        setup.draw(cx);
        set_status(cx, Status::Offline);
        pass(cx, *WAIT.end());
        set_status(cx, Status::UpToDate);
        for _ in 0..4 {
            pass(cx, *WAIT.end());
        }
        assert_eq!((setup.gravatar.requested().len(), said.get()), (0, 0));
        // Drawn again, they are asked about.
        setup.draw(cx);
        pass(cx, *WAIT.end());
        assert_eq!(setup.requested(), requests(&[BOB, EVE]));
    }

    #[gpui_kit::test]
    fn a_photo_in_the_key_kept_shows_without_asking_and_never_in_junk(cx: &mut TestAppContext) {
        let setup = Setup::open(cx, Choice::Everyone, Vec::new(), |store| {
            let key = TestKey::new(&[BOB])
                .with_photo(&picture(ImageFormat::Jpeg))
                .public_key();
            store.import_public_key(BOB, &key.to_bytes().unwrap()).unwrap();
            let rejected = TestKey::new(&[EVE])
                .with_photo(&picture(ImageFormat::Jpeg))
                .public_key();
            let rejected = rejected.to_bytes().unwrap();
            store.import_public_key(EVE, &rejected).unwrap();
            assert!(
                store
                    .set_acceptance(EVE, &rejected, Acceptance::Rejected)
                    .unwrap()
            );
            let inbox = mail_from(store, MailboxRole::Inbox, &[BOB, EVE]);
            let junk = mail_from(store, MailboxRole::Junk, &[BOB]);
            [inbox, junk].concat()
        });
        setup.draw(cx);
        assert_eq!(setup.draw(cx), [true, false, false]);
        pass(cx, *WAIT.end());
        assert_eq!(setup.gravatar.requested(), [request(EVE)]);
    }
}
