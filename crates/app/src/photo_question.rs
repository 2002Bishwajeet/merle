//! The question whose photos show, asked once per profile (docs/DESIGN.md "Photos").

use engine::SenderPhotos;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, TestSupportExt as _, Window, div,
};

use crate::components::{muted_line, step_button};
use crate::mail::Mail;
use crate::settings::controls::{Choice, radios};
use crate::theme;

/// The choices in the order they are offered, the narrowest first.
pub(crate) const PHOTO_CHOICES: [SenderPhotos; 3] = [
    SenderPhotos::KeysOnly,
    SenderPhotos::WrittenTo,
    SenderPhotos::Everyone,
];

/// [`PHOTO_CHOICES`] with what Gravatar learns from each, as radios whose ids start with `id`.
pub(crate) fn photo_choices(id: &str) -> [Choice; 3] {
    PHOTO_CHOICES.map(|choice| {
        let (name, line) = match choice {
            SenderPhotos::KeysOnly => (text!("sender_photos.keys"), text!("sender_photos.keys_line")),
            SenderPhotos::WrittenTo => (
                text!("sender_photos.written_to"),
                text!("sender_photos.written_to_line"),
            ),
            SenderPhotos::Everyone => (
                text!("sender_photos.everyone"),
                text!("sender_photos.everyone_line"),
            ),
        };
        Choice::new(format!("{id}-{}", choice.key()), name, line)
    })
}

/// Asks, unless the profile was asked before or already has a wider choice than the one Merle comes
/// with. Closing the question leaves that one.
pub(crate) fn offer(mail: Entity<Mail>, window: &mut Window, cx: &mut App) {
    let first = mail.update(cx, |mail, _| mail.take_sender_photos_question());
    if !first || mail.read(cx).settings().sender_photos != SenderPhotos::KeysOnly {
        return;
    }
    let button = cx.focus_handle().tab_stop(true);
    let view = cx.new(|_| PhotoQuestion {
        mail,
        chosen: SenderPhotos::KeysOnly,
        button: button.clone(),
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let view_on_ok = view.clone();
        dialog
            .title(text!("sender_photos.question"))
            .w(theme::accounts::photo_dialog_width())
            .p(cx.theme().spacing_tokens().xl)
            .centered()
            .close_button(false)
            .on_ok(move |_, _, cx| {
                view_on_ok.update(cx, PhotoQuestion::answer);
                true
            })
            .child(view.clone())
    });
    // So Return takes what is preselected.
    button.focus(window, cx);
}

struct PhotoQuestion {
    mail: Entity<Mail>,
    chosen: SenderPhotos,
    button: FocusHandle,
}

impl PhotoQuestion {
    fn answer(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen;
        let saved = self.mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.sender_photos = chosen, cx)
        });
        if let Err(error) = saved {
            log::warn!("can't save whose photos show: {error}");
        }
    }
}

impl Render for PhotoQuestion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const ID: &str = "ask-sender-photos";
        let space = cx.theme().spacing_tokens();
        let this = cx.weak_entity();
        let choose = std::rc::Rc::new(move |at: usize, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                if let Some(&choice) = PHOTO_CHOICES.get(at) {
                    this.chosen = choice;
                    cx.notify();
                }
            })
            .ok();
        });
        let chosen = PHOTO_CHOICES.iter().position(|&choice| choice == self.chosen);
        v_flex()
            .id("sender-photos-question")
            .test_support()
            .w_full()
            .pt(space.sm)
            .gap(space.lg)
            // A radio's words run as far past the column as its disc takes.
            .child(
                div()
                    .pr(space.xxl)
                    .child(radios(ID, photo_choices(ID), chosen, choose, cx)),
            )
            .child(muted_line(text!("sender_photos.note"), cx))
            .child(
                step_button("ask-sender-photos-use", text!("sender_photos.use"))
                    .self_end()
                    .track_focus(&self.button)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.answer(cx);
                        window.close_dialog(cx);
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use engine::MailboxRole;
    use fixture::HttpServer;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, WindowOptions};
    use mail_store::Store;

    use super::*;
    use crate::gravatar::Gravatar;
    use crate::mail::Status;
    use crate::sender_photos::tests::{mail_from, wrote_to_bob};
    use crate::{Inbox, Profile};

    const CHOICES: [&str; 3] = [
        "ask-sender-photos-keys_only",
        "ask-sender-photos-written_to",
        "ask-sender-photos-everyone",
    ];

    /// A profile with an account that has mail from two people and was never asked about photos.
    fn profile(cx: &mut TestAppContext, choice: SenderPhotos) -> tempfile::TempDir {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
        let directory = tempfile::tempdir().unwrap();
        let profile = Profile::scratch(directory.path());
        let mut store = Store::open(&profile.database, &profile.key).unwrap();
        crate::demo::seed_unasked(&mut store, 0).unwrap();
        wrote_to_bob(&mut store);
        mail_from(
            &mut store,
            MailboxRole::Inbox,
            &["bob@example.org", "eve@example.org"],
        );
        store
            .change_settings(|settings| settings.sender_photos = choice)
            .unwrap();
        directory
    }

    struct Run {
        mail: Entity<Mail>,
        window: AnyWindowHandle,
    }

    /// Merle started on the profile in `directory`, up to date, with `gravatar` for gravatar.com.
    async fn start(cx: &mut TestAppContext, directory: &Path, gravatar: &HttpServer) -> Run {
        let mut profile = Profile::scratch(directory);
        profile.gravatar = Gravatar::via(&gravatar.base());
        let mail = cx.update(|cx| Mail::open(profile, cx)).unwrap();
        mail.update(cx, |mail, _| {
            let account = mail.accounts()[0].account.id;
            mail.set_status(account, Status::UpToDate);
        });
        let shared = mail.clone();
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| Inbox::new(shared, window, cx))
            })
        });
        let (window, _inbox) = opening.await.expect("open the inbox window");
        cx.run_until_parked();
        Run { mail, window }
    }

    impl Run {
        fn press(&self, cx: &mut TestAppContext, key: &str) {
            cx.update_window(self.window, |_, window, cx| window.press(key, cx))
                .unwrap();
            cx.run_until_parked();
        }

        /// Draws the window for a minute, which is longer than a lookup waits.
        fn draw(&self, cx: &mut TestAppContext) {
            for _ in 0..4 {
                cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
                    .unwrap();
                cx.executor().advance_clock(Duration::from_secs(15));
                cx.run_until_parked();
            }
        }

        fn asks(&self, cx: &mut TestAppContext) -> bool {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("sender-photos-question").is_some()
            })
            .unwrap()
        }

        /// Which of the three choices is checked.
        fn checked(&self, cx: &mut TestAppContext) -> [bool; 3] {
            cx.update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                CHOICES.map(|id| window.try_find(id).and_then(|radio| radio.checked()) == Some(true))
            })
            .unwrap()
        }

        fn chosen(&self, cx: &mut TestAppContext) -> SenderPhotos {
            cx.update(|cx| self.mail.read(cx).settings().sender_photos)
        }
    }

    #[gpui_kit::test]
    async fn a_profile_with_accounts_is_asked_with_keys_only_preselected(cx: &mut TestAppContext) {
        let directory = profile(cx, SenderPhotos::KeysOnly);
        let run = start(cx, directory.path(), &HttpServer::start(Vec::new())).await;
        assert_eq!((run.asks(cx), run.checked(cx)), (true, [true, false, false]));
        let said = cx
            .update_window(run.window, |_, window, _| {
                CHOICES.map(|id| window.find(id).label().map(str::to_owned))
            })
            .unwrap();
        assert_eq!(
            said.map(Option::unwrap),
            [
                "Only from their keys. Nobody is asked. This is how Merle comes.",
                "Also ask Gravatar about people you've written to. Gravatar can tell that you know them.",
                "Also ask Gravatar about everyone. Gravatar can tell who writes to you, and when.",
            ]
        );
    }

    #[gpui_kit::test]
    async fn nothing_is_asked_of_gravatar_before_an_answer_or_after_closing(cx: &mut TestAppContext) {
        let directory = profile(cx, SenderPhotos::KeysOnly);
        let gravatar = HttpServer::start(Vec::new());
        let run = start(cx, directory.path(), &gravatar).await;
        run.draw(cx);
        // A wider radio picked but not confirmed is no answer yet.
        run.press(cx, "shift-tab");
        run.press(cx, "down");
        run.draw(cx);
        assert_eq!((run.asks(cx), gravatar.requested().len()), (true, 0));
        run.press(cx, "escape");
        run.draw(cx);
        assert_eq!(
            (run.asks(cx), run.chosen(cx), gravatar.requested().len()),
            (false, SenderPhotos::KeysOnly, 0)
        );
    }

    #[gpui_kit::test]
    async fn the_keyboard_alone_picks_a_wider_choice(cx: &mut TestAppContext) {
        let directory = profile(cx, SenderPhotos::KeysOnly);
        let gravatar = HttpServer::start(Vec::new());
        let run = start(cx, directory.path(), &gravatar).await;
        run.press(cx, "shift-tab");
        run.press(cx, "down");
        run.press(cx, "down");
        assert_eq!(run.checked(cx), [false, false, true]);
        run.press(cx, "enter");
        run.draw(cx);
        assert_eq!(
            (run.asks(cx), run.chosen(cx), gravatar.requested().is_empty()),
            (false, SenderPhotos::Everyone, false)
        );
    }

    #[gpui_kit::test]
    async fn the_question_never_comes_back_after_a_restart(cx: &mut TestAppContext) {
        let directory = profile(cx, SenderPhotos::KeysOnly);
        let gravatar = HttpServer::start(Vec::new());
        let first = start(cx, directory.path(), &gravatar).await;
        let asked = first.asks(cx);
        // Return takes what is preselected.
        first.press(cx, "enter");
        let closed = !first.asks(cx);
        let Run { mail, window } = first;
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        // The profile unlocks once the update that lets go of the first run ends.
        cx.update(|_| drop(mail));
        cx.run_until_parked();
        let second = start(cx, directory.path(), &gravatar).await;
        assert_eq!(
            (asked, closed, second.asks(cx), second.chosen(cx)),
            (true, true, false, SenderPhotos::KeysOnly)
        );
    }

    #[gpui_kit::test]
    async fn a_profile_that_already_chose_a_wider_choice_is_not_asked(cx: &mut TestAppContext) {
        let directory = profile(cx, SenderPhotos::Everyone);
        let run = start(cx, directory.path(), &HttpServer::start(Vec::new())).await;
        assert_eq!((run.asks(cx), run.chosen(cx)), (false, SenderPhotos::Everyone));
    }
}
