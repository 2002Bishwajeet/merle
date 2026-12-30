//! The photos of the people who write to the user (docs/DESIGN.md, "Photos"): the one in the key kept for
//! an address, or else what gravatar.com has, once the user lets Merle ask. The store decides whom it may
//! ask about ([`mail_store::Store::may_ask_for_photo`]). It lives in the app, so neither the MCP server nor
//! `merle serve` can ask (ADR-0008).

use std::collections::HashMap;
use std::ops::{ControlFlow, RangeInclusive};
use std::time::{Duration, Instant, SystemTime};

use engine::{Acceptance, MailboxId, MessageId};
use gpui_kit::{AppContext as _, AsyncApp, Context, Task, WeakEntity};
use mail_pgp::PublicKey;

use crate::gravatar::{Gravatar, Missing, code};
use crate::mail::{AccountState, Bodies, Mail};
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

/// Photos drawn at most this long apart are on screen together.
const A_FRAME: Duration = Duration::from_millis(100);

/// A message where it is listed: in Junk it is looked up anew.
pub(crate) type Listed = (MailboxId, MessageId);
/// An address in lower case, and the message its avatar is drawn for.
type Sender = (Listed, String);

/// Where the photo of a sender comes from, which says nothing about who wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhotoSource {
    /// The user's own, on mail one of their accounts sent.
    Account,
    Key,
    Gravatar,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SenderPhoto {
    pub(crate) photo: Photo,
    pub(crate) source: PhotoSource,
}

#[derive(Clone, Copy)]
struct LookedUp {
    at: Instant,
    drawn: Instant,
    has_photo: bool,
}

struct Held {
    address: String,
    photo: SenderPhoto,
    drawn: Instant,
}

#[derive(Default)]
pub(crate) struct SenderPhotos {
    /// The photos drawn last, the latest at the end.
    photos: Vec<Held>,
    looked_up: HashMap<Sender, LookedUp>,
    to_look_up: Vec<Sender>,
    looking_up: Option<Task<()>>,
    /// Whom to ask about, and when each was queued.
    to_ask: Vec<(Instant, Sender)>,
    asking: Option<Task<()>>,
}

impl SenderPhotos {
    /// The photo of `address` if it is still in memory, now the one drawn last.
    fn drawn(&mut self, address: &str, now: Instant) -> Option<SenderPhoto> {
        let at = self.photos.iter().position(|held| held.address == address)?;
        self.photos[at..].rotate_left(1);
        let held = self.photos.last_mut()?;
        held.drawn = now;
        Some(held.photo.clone())
    }

    /// Keeps `photo` as the one of `address`, and returns the one it takes the place of.
    fn keep(&mut self, address: &str, photo: SenderPhoto, now: Instant) -> Option<SenderPhoto> {
        let before = self.photos.iter().position(|held| held.address == address);
        let (photo, replaced) = match before.map(|at| self.photos.remove(at).photo) {
            Some(shown) if shown == photo => (shown, None),
            shown => (photo, shown),
        };
        self.photos.push(Held {
            address: address.to_owned(),
            photo,
            drawn: now,
        });
        replaced
    }

    /// Whether the photo of `address`, drawn at `drawn`, can be kept without letting go of one on screen
    /// with it. Of more senders than fit, each would otherwise take the place of another for ever.
    fn fits(&self, address: &str, drawn: Instant) -> bool {
        self.photos.len() < PHOTOS
            || self.photos.iter().any(|held| held.address == address)
            || self
                .photos
                .first()
                .is_some_and(|held| held.drawn + A_FRAME < drawn)
    }

    /// Lets go of the photo drawn longest ago when there is one too many. The next draw looks it up again.
    fn make_room(&mut self) -> Option<SenderPhoto> {
        if self.photos.len() <= PHOTOS {
            return None;
        }
        let first = self.photos.remove(0);
        self.looked_up.retain(|(_, address), _| *address != first.address);
        Some(first.photo)
    }

    /// Has the next draw look again for those who had no photo, as the junk filter has judged more mail.
    pub(crate) fn look_for_missing(&mut self) {
        self.looked_up.retain(|_, known| known.has_photo);
    }

    /// Queues `sender` to be looked up, in place of the one drawn longest ago when too many wait or are
    /// remembered.
    fn look_up_soon(&mut self, sender: Sender, now: Instant) {
        if let Some(known) = self.looked_up.get_mut(&sender) {
            known.at = now;
        } else {
            if self.looked_up.len() >= LOOKED_UP {
                let passed = self.looked_up.iter().min_by_key(|(_, known)| known.drawn);
                if let Some(passed) = passed.map(|(sender, _)| sender.clone()) {
                    self.looked_up.remove(&passed);
                }
            }
            let known = LookedUp {
                at: now,
                drawn: now,
                has_photo: false,
            };
            self.looked_up.insert(sender.clone(), known);
        }
        if let Some(passed) = queue(&mut self.to_look_up, sender) {
            self.looked_up.remove(&passed);
        }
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
    photo: Option<SenderPhoto>,
    may_ask: bool,
}

/// Reads the photo of `address`: `own`, or the one in their key, unless the user rejected it, or what
/// gravatar.com had. Nothing for mail that may be junk. The store is free while a photo is decoded.
fn look_up(
    bodies: &Bodies,
    ((_, message), address): &Sender,
    own: Option<Photo>,
    now: SystemTime,
) -> mail_store::Result<Found> {
    let from = |source| move |photo| SenderPhoto { photo, source };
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
    let ours = own
        .map(from(PhotoSource::Account))
        .or_else(|| photo_in_key(&key?.key, address, now).map(from(PhotoSource::Key)));
    Ok(Found {
        may_ask: may_ask && ours.is_none(),
        photo: ours.or_else(|| Photo::decode(&kept?).map(from(PhotoSource::Gravatar))),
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
    for ((_, message), address) in senders {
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
        if mail.update(cx, |mail, cx| mail.look_again(&address, cx)).is_err() {
            return;
        }
    }
}

impl Mail {
    /// The photo of `address`, whose avatar is drawn for `message`, if it is in memory. Otherwise it is
    /// looked up, which draws the window again once it is found, and gravatar.com asked in a while if it
    /// may be.
    pub(crate) fn sender_photo(
        &mut self,
        message: Listed,
        address: &str,
        cx: &mut Context<Self>,
    ) -> Option<SenderPhoto> {
        let sender = (message, address.trim().to_lowercase());
        if sender.1.is_empty() {
            return None;
        }
        let now = cx.background_executor().now();
        let known = self.sender_photos.looked_up.get_mut(&sender).map(|known| {
            known.drawn = now;
            *known
        });
        let photo = known
            .filter(|known| known.has_photo)
            .and_then(|_| self.sender_photos.drawn(&sender.1, now));
        if known.is_none_or(|known| known.at + LOOK_AGAIN <= now) {
            self.sender_photos.look_up_soon(sender, now);
            self.look_up_senders_soon(cx);
        }
        photo
    }

    /// Looks up the photo of `address` anew for every message it was drawn for. The one shown stays until
    /// then.
    pub(crate) fn look_again(&mut self, address: &str, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let address = address.trim().to_lowercase();
        let known = self.sender_photos.looked_up.keys();
        let drawn: Vec<Sender> = known.filter(|(_, of)| *of == address).cloned().collect();
        for sender in drawn {
            self.sender_photos.look_up_soon(sender, now);
        }
        self.look_up_senders_soon(cx);
    }

    /// Lets go of every photo in memory and stops asking for more, as when the user's choice changed.
    pub(crate) fn forget_sender_photos(&mut self, cx: &mut Context<Self>) {
        for held in std::mem::take(&mut self.sender_photos).photos {
            held.photo.photo.drop_images(cx);
        }
    }

    fn look_up_senders_soon(&mut self, cx: &mut Context<Self>) {
        if self.sender_photos.looking_up.is_none() {
            self.look_up_senders(cx);
        }
    }

    /// The photo of the account with this address.
    fn own_photo(&self, address: &str) -> Option<Photo> {
        let own = |state: &&AccountState| state.email().eq_ignore_ascii_case(address);
        self.accounts().iter().find(own)?.photo.clone()
    }

    fn look_up_senders(&mut self, cx: &mut Context<Self>) {
        let senders = std::mem::take(&mut self.sender_photos.to_look_up);
        if senders.is_empty() {
            self.sender_photos.looking_up = None;
            return;
        }
        let bodies = self.bodies();
        let senders: Vec<_> = senders
            .into_iter()
            .map(|sender| (self.own_photo(&sender.1), sender))
            .collect();
        let looking = cx.background_spawn(async move {
            let now = SystemTime::now();
            senders
                .into_iter()
                .map(|(own, sender)| Ok((look_up(&bodies, &sender, own, now)?, sender)))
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
        let mut redraw = false;
        for (Found { photo, may_ask }, sender) in found {
            let photos = &mut self.sender_photos;
            let (mut drawn, mut changed) = (now, false);
            if let Some(known) = photos.looked_up.get_mut(&sender) {
                drawn = known.at;
                changed = std::mem::replace(&mut known.has_photo, photo.is_some()) != photo.is_some();
            }
            if let Some(photo) = photo {
                if !photos.fits(&sender.1, drawn) {
                    photos.looked_up.remove(&sender);
                    continue;
                }
                let replaced = photos.keep(&sender.1, photo, now);
                changed |= replaced.is_some();
                for let_go in replaced.into_iter().chain(photos.make_room()) {
                    let_go.photo.drop_images(cx);
                }
            }
            redraw |= changed;
            if may_ask && online && photos.to_ask.iter().all(|(_, (_, address))| *address != sender.1) {
                queue(&mut photos.to_ask, (now, sender));
            }
        }
        if redraw {
            cx.notify();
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
pub(crate) mod tests {
    use std::cell::Cell;
    use std::io::Cursor;
    use std::rc::Rc;

    use engine::{
        AccountId, Address, Envelope, JunkStore as _, MailKey, MailboxRole, SenderPhotos as Choice,
    };
    use fixture::HttpServer;
    use gpui_kit::base::test_support::snapshots;
    use gpui_kit::test::{ElementSnapshot, TestWindowExt as _};
    use gpui_kit::{ElementId, Entity, Pixels, ScrollDelta, TestAppContext, point};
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

    pub(crate) fn mailbox(store: &Store, role: MailboxRole) -> engine::MailboxId {
        let mailboxes = store.mailboxes(ACCOUNT).unwrap();
        let mut found = mailboxes
            .into_iter()
            .filter(|(_, mailbox)| mailbox.role == Some(role));
        found.next().unwrap().0
    }

    /// Mail from each of `senders` in the mailbox for `role`, which the junk filter lets through.
    pub(crate) fn mail_from(store: &mut Store, role: MailboxRole, senders: &[&str]) -> Vec<Sender> {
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
            .map(|message| (mailbox, message))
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

    pub(crate) fn wrote_to_bob(store: &mut Store) {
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
        let kept = |encoded: &[u8], source| {
            let photo = Photo::decode(&sender_png(encoded).unwrap()).unwrap();
            Some(SenderPhoto { photo, source })
        };
        setup.draw(cx);
        pass(cx, *WAIT.end());
        assert!(shown(cx) == kept(&picture(ImageFormat::Png), PhotoSource::Gravatar));
        let in_key = picture_in([166, 95, 31], ImageFormat::Jpeg);
        let key = TestKey::new(&[EVE]).with_photo(&in_key).public_key();
        setup.mail.update(cx, |mail, _| {
            let key = key.to_bytes().unwrap();
            mail.store_mut().import_public_key(EVE, &key).unwrap();
        });
        assert!(shown(cx) == kept(&in_key, PhotoSource::Key));
    }

    /// Mail from one more sender than photos are kept, all with a photo at gravatar.com, once each was
    /// asked about.
    fn one_too_many(cx: &mut TestAppContext) -> Setup {
        let senders: Vec<String> = (0..=PHOTOS).map(|n| format!("sender{n}@example.com")).collect();
        let senders: Vec<&str> = senders.iter().map(String::as_str).collect();
        let png = picture(ImageFormat::Png);
        let routes = senders.iter().map(|sender| (request(sender), 200, png.clone()));
        let setup = Setup::open(cx, Choice::Everyone, routes.collect(), |store| {
            mail_from(store, MailboxRole::Inbox, &senders)
        });
        setup.draw(cx);
        pass(cx, *WAIT.end());
        setup
    }

    #[gpui_kit::test]
    fn a_photo_let_go_for_others_is_back_when_its_sender_is_drawn_again(cx: &mut TestAppContext) {
        let mut setup = one_too_many(cx);
        let all = std::mem::take(&mut setup.senders);
        let mut draw = |cx: &mut TestAppContext, senders: &[Sender]| {
            pass(cx, 1);
            setup.senders = senders.to_vec();
            setup.draw(cx)
        };
        draw(cx, &all[..1]);
        assert_eq!(draw(cx, &all[..1]), [true]);
        for _ in 0..2 {
            draw(cx, &all[1..]);
        }
        assert_eq!(draw(cx, &all[..1]), [false], "let go");
        assert_eq!(draw(cx, &all[..1]), [true], "without waiting");
    }

    #[gpui_kit::test]
    fn photos_that_do_not_fit_in_memory_do_not_redraw_the_window_for_ever(cx: &mut TestAppContext) {
        let setup = one_too_many(cx);
        let redraws = Rc::new(Cell::new(0));
        let _watching = cx.update(|cx| {
            let redraws = redraws.clone();
            cx.observe(&setup.mail, move |_, _| redraws.set(redraws.get() + 1))
        });
        setup.draw(cx);
        let settled = redraws.get();
        for _ in 0..3 {
            let shown = setup.draw(cx).into_iter().filter(|&shown| shown);
            assert_eq!(shown.count(), PHOTOS);
        }
        assert_eq!(redraws.get(), settled);
    }

    #[gpui_kit::test]
    fn photos_on_screen_stay_when_many_more_senders_were_drawn(cx: &mut TestAppContext) {
        let others: Vec<String> = (0..LOOKED_UP).map(|n| format!("sender{n}@example.com")).collect();
        let others = others.iter().map(String::as_str);
        let senders: Vec<&str> = [BOB, EVE].into_iter().chain(others).collect();
        let mut setup = Setup::open(cx, Choice::KeysOnly, Vec::new(), |store| {
            keep_key_with_photo(store, BOB);
            keep_key_with_photo(store, EVE);
            mail_from(store, MailboxRole::Inbox, &senders)
        });
        let all = std::mem::take(&mut setup.senders);
        let (on_screen, others) = all.split_at(2);
        let (scrolled_past, new) = others.split_at(LOOKED_UP - on_screen.len());
        let mut draw = |cx: &mut TestAppContext, senders: &[Sender]| {
            setup.senders = senders.to_vec();
            setup.draw(cx)
        };
        for senders in scrolled_past.chunks(WAITING) {
            draw(cx, senders);
            pass(cx, 1);
        }
        draw(cx, on_screen);
        pass(cx, LOOK_AGAIN.as_secs());
        for _ in 0..2 {
            assert_eq!(draw(cx, on_screen), [true, true], "after a rest");
        }
        pass(cx, 1);
        draw(cx, new);
        assert_eq!(draw(cx, on_screen), [true, true], "after more senders");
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
                .any(|(message, address)| mail.store().may_ask_for_photo(message.1, address, later).unwrap())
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
        for shown in 0..10 {
            pass(cx, 1);
            setup.mail.update(cx, |mail, cx| {
                for n in shown * 1_000..(shown + 1) * 1_000 {
                    let sender = ((MailboxId(1), MessageId(n)), format!("sender{n}@example.com"));
                    mail.sender_photo(sender.0, &sender.1, cx);
                    let photo = photo.clone();
                    let found = Found {
                        photo: Some(SenderPhoto {
                            photo,
                            source: PhotoSource::Gravatar,
                        }),
                        may_ask: true,
                    };
                    mail.show_found(vec![(found, sender)], cx);
                }
            });
        }
        setup.mail.update(cx, |mail, _| {
            let held = &mail.sender_photos;
            let bytes: usize = held.photos.iter().map(|held| held.photo.photo.bytes()).sum();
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

    /// Keeps a key of `address` with a photo in it.
    fn keep_key_with_photo(store: &mut Store, address: &str) {
        let key = TestKey::new(&[address]).with_photo(&picture(ImageFormat::Jpeg));
        let key = key.public_key().to_bytes().unwrap();
        store.import_public_key(address, &key).unwrap();
    }

    /// The window on mail from Bob, whose key has a photo, and Eve in the Inbox, and from Bob in Junk.
    async fn window_on_mail_from_bob(cx: &mut TestAppContext) -> Demo {
        Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            mail_from(store, MailboxRole::Inbox, &[BOB, EVE]);
            mail_from(store, MailboxRole::Junk, &[BOB]);
            keep_key_with_photo(store, BOB);
        })
        .await
    }

    /// What is drawn, once the photos it asks for are here.
    fn drawn(demo: &Demo, cx: &mut TestAppContext) -> Vec<ElementSnapshot> {
        for _ in 0..3 {
            cx.update_window(demo.window, |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
        }
        cx.update_window(demo.window, |_, window, _| snapshots(window))
            .unwrap()
    }

    /// Whether `found` is drawn in an element with the id `within`, with a number after it or without.
    fn is_in(found: &ElementSnapshot, within: &str) -> bool {
        found.path().iter().any(|id| {
            let id = id.to_string();
            id.trim_end_matches(|c: char| c.is_ascii_digit())
                .trim_end_matches('-')
                == within
        })
    }

    /// How many letters and photos are drawn in the elements with the id `within`.
    fn avatars(drawn: &[ElementSnapshot], within: &str) -> (usize, usize) {
        let count = |avatar: &str| {
            let found = drawn.iter().filter(|found| is_in(found, within));
            found
                .filter(|found| found.path().last() == Some(&ElementId::from(avatar.to_owned())))
                .count()
        };
        (count("avatar-letter"), count("avatar-photo"))
    }

    /// How many photos are drawn at all.
    fn photos(drawn: &[ElementSnapshot]) -> usize {
        let photo = ElementId::from("avatar-photo");
        let found = drawn.iter().filter(|found| found.path().last() == Some(&photo));
        found.count()
    }

    fn show_junk(demo: &Demo, cx: &mut TestAppContext) {
        let junk = demo.mailbox(cx, MailboxRole::Junk);
        demo.run(cx, &move |inbox, window, cx| {
            inbox.select(crate::inbox::Place::Mailbox(junk), window, cx);
        });
    }

    #[gpui_kit::test]
    async fn a_photo_takes_the_letters_place_and_moves_nothing(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            mail_from(store, MailboxRole::Inbox, &[BOB, EVE]);
        })
        .await;
        let placed = |drawn: Vec<ElementSnapshot>| {
            let in_rows = drawn.into_iter().filter(|found| is_in(found, "message"));
            let placed = in_rows.map(|found| {
                let path: Vec<_> = found.path().iter().map(ToString::to_string).collect();
                (
                    path.join("/").replace("avatar-photo", "avatar-letter"),
                    found.bounds(),
                )
            });
            // The elements come in no order of their own.
            let mut placed: Vec<_> = placed.collect();
            placed.sort_by(|(one, _), (other, _)| one.cmp(other));
            placed
        };
        pass(cx, LOOK_AGAIN.as_secs());
        let letters = drawn(&demo, cx);
        demo.mail
            .update(cx, |mail, _| keep_key_with_photo(mail.store_mut(), BOB));
        pass(cx, LOOK_AGAIN.as_secs());
        cx.update_window(demo.window, |_, window, _| window.refresh())
            .unwrap();
        cx.run_until_parked();
        let photos = cx
            .update_window(demo.window, |_, window, _| snapshots(window))
            .unwrap();
        let (all, none) = avatars(&letters, "message");
        assert_eq!(none, 0);
        assert_eq!(avatars(&photos, "message"), (all - 1, 1), "Eve has none");
        assert_eq!(placed(photos), placed(letters));
    }

    #[gpui_kit::test]
    async fn junk_and_its_search_results_show_no_photo_of_a_sender_who_has_one_elsewhere(
        cx: &mut TestAppContext,
    ) {
        let demo = window_on_mail_from_bob(cx).await;
        assert_eq!(avatars(&drawn(&demo, cx), "message").1, 1, "in the Inbox");
        show_junk(&demo, cx);
        let junk = drawn(&demo, cx);
        assert!(avatars(&junk, "message").0 >= 2);
        assert_eq!(photos(&junk), 0, "in Junk");
        demo.press(cx, "/");
        cx.update_window(demo.window, |_, window, cx| window.input("bob", cx))
            .unwrap();
        pass(cx, 1);
        let found = drawn(&demo, cx);
        assert_eq!(avatars(&found, "message"), (1, 1), "in a search");
    }

    #[gpui_kit::test]
    async fn a_message_moved_to_junk_loses_its_photo_at_once(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            mail_from(store, MailboxRole::Inbox, &[BOB]);
            keep_key_with_photo(store, BOB);
        })
        .await;
        let bob = MailKey {
            account: ACCOUNT,
            mailbox: demo.mailbox(cx, MailboxRole::Inbox),
            uid: engine::Uid::new(100).unwrap(),
        };
        demo.run(cx, &move |inbox, window, cx| inbox.open_message(bob, window, cx));
        let before = drawn(&demo, cx);
        assert_eq!(
            [avatars(&before, "message").1, avatars(&before, "reader-avatar").1],
            [1, 1]
        );
        demo.press(cx, "!");
        show_junk(&demo, cx);
        assert_eq!(photos(&drawn(&demo, cx)), 0);
    }

    #[gpui_kit::test]
    async fn search_results_the_checked_view_and_compact_rows_follow_the_same_rule(cx: &mut TestAppContext) {
        let demo = window_on_mail_from_bob(cx).await;
        demo.press(cx, "/");
        cx.update_window(demo.window, |_, window, cx| window.input("bob", cx))
            .unwrap();
        pass(cx, 1);
        demo.run(cx, &|inbox, window, cx| {
            inbox.check_all(&crate::inbox::SelectAll, window, cx);
        });
        let checked = drawn(&demo, cx);
        assert_eq!(avatars(&checked, "message"), (0, 0), "a check covers them");
        assert_eq!(avatars(&checked, "marked"), (1, 1), "Bob's in Junk has a letter");
        demo.mail
            .update(cx, |mail, cx| {
                mail.change_settings(|settings| settings.density = engine::Density::Compact, cx)
            })
            .unwrap();
        demo.press(cx, "escape");
        let compact = drawn(&demo, cx);
        assert_eq!(
            avatars(&compact, "message"),
            (0, 0),
            "a compact row has no avatar"
        );
    }

    #[gpui_kit::test]
    fn the_users_own_photo_comes_first_but_not_in_junk(cx: &mut TestAppContext) {
        let setup = Setup::open(cx, Choice::Everyone, Vec::new(), |store| {
            keep_key_with_photo(store, OWN);
            let sent = mail_from(store, MailboxRole::Sent, &[OWN]);
            let junk = mail_from(store, MailboxRole::Junk, &[OWN]);
            [sent, junk].concat()
        });
        let source = |cx: &mut TestAppContext| {
            setup.draw(cx);
            let (message, address) = &setup.senders[0];
            let found = setup
                .mail
                .update(cx, |mail, cx| mail.sender_photo(*message, address, cx));
            found.map(|found| found.source)
        };
        assert_eq!(source(cx), Some(PhotoSource::Key));
        let mine = image::RgbaImage::from_pixel(8, 8, image::Rgba([31, 95, 166, 255]));
        let choosing = setup
            .mail
            .update(cx, |mail, cx| mail.choose_photo(ACCOUNT, mine, cx));
        cx.run_until_parked();
        drop(choosing);
        assert_eq!(source(cx), Some(PhotoSource::Account));
        assert_eq!(setup.draw(cx), [true, false]);
        setup
            .mail
            .update(cx, |mail, cx| mail.remove_photo(ACCOUNT, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(source(cx), Some(PhotoSource::Key));
    }

    #[gpui_kit::test]
    async fn perf_scrolling_past_photos_takes_at_most_2_ms_more_a_frame_than_past_letters(
        cx: &mut TestAppContext,
    ) {
        const PEOPLE: usize = 24;
        const FRAMES: usize = 200;
        let senders: Vec<String> = (0..PEOPLE).map(|n| format!("person{n}@example.org")).collect();
        let senders: Vec<&str> = senders.iter().map(String::as_str).cycle().take(400).collect();
        let demo = Demo::open_on(cx, |store| {
            crate::demo::seed(store, 0).unwrap();
            mail_from(store, MailboxRole::Inbox, &senders);
        })
        .await;
        let scroll = |cx: &mut TestAppContext| {
            let mut frames: Vec<Duration> = Vec::new();
            for frame in 0..FRAMES {
                let by = if frame < FRAMES / 2 { -60. } else { 60. };
                frames.push(
                    cx.update_window(demo.window, |_, window, cx| {
                        let by = point(Pixels::ZERO, Pixels::from(by));
                        window.scroll("list-column", ScrollDelta::Pixels(by), cx);
                        let started = std::time::Instant::now();
                        window.render_frame(cx);
                        started.elapsed()
                    })
                    .unwrap(),
                );
                cx.run_until_parked();
            }
            frames.sort();
            frames[FRAMES / 2]
        };
        let letters = scroll(cx);
        demo.mail.update(cx, |mail, cx| {
            for sender in &senders[..PEOPLE] {
                keep_key_with_photo(mail.store_mut(), sender);
            }
            mail.forget_sender_photos(cx);
        });
        scroll(cx);
        let photos = scroll(cx);
        assert!(avatars(&drawn(&demo, cx), "message").1 > 0);
        eprintln!("the median frame takes {letters:?} past letters and {photos:?} past photos");
        assert!(
            photos < letters + Duration::from_millis(2),
            "{photos:?} after {letters:?}"
        );
    }
}
