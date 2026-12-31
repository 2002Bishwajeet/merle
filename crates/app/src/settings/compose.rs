//! Settings › Compose: where a message opens and how it starts, the language its spelling is checked in, and
//! the identities it is sent from.

use engine::{ComposePlace, ReplyPlace, SpellCheck};
use gpui_kit::{
    AppContext as _, Context, InteractiveElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
};

use super::SettingsScreen;
use super::controls::{Choice, Group, Row, rows, tiles};
use crate::spelling::Languages;
use crate::theme::{self, pictures};

impl SettingsScreen {
    pub(super) fn compose(&self, window: &Window, cx: &Context<Self>) -> Vec<Group> {
        let plain = self.mail.read(cx).settings().compose_plain;
        let plain = self
            .switch_row(
                "plain-text-default",
                text!("compose_settings.plain"),
                plain,
                true,
                |settings, on| settings.compose_plain = on,
                cx,
            )
            .note(text!("compose_settings.plain_note"));
        vec![
            self.place(window, cx),
            Group::default().child(rows([self.replies(cx), plain, self.spell_check(cx)], cx)),
            self.identities(cx),
        ]
    }

    /// Where a new message opens.
    fn place(&self, window: &Window, cx: &Context<Self>) -> Group {
        let place = self.mail.read(cx).settings().compose_place;
        let places = [
            (
                ComposePlace::Beside,
                text!("compose_settings.beside"),
                text!("compose_settings.beside_note"),
            ),
            (
                ComposePlace::RightCorner,
                text!("compose_settings.right_corner"),
                text!("compose_settings.right_corner_note"),
            ),
            (
                ComposePlace::Large,
                text!("compose_settings.large"),
                text!("compose_settings.large_note"),
            ),
            (
                ComposePlace::InReader,
                text!("compose_settings.in_reader"),
                text!("compose_settings.in_reader_note"),
            ),
        ];
        let values: Vec<_> = places.iter().map(|&(value, ..)| value).collect();
        let chosen = values.iter().position(|&value| value == place);
        let choose = self.choose(
            "compose-place",
            values,
            |settings, place| settings.compose_place = place,
            cx,
        );
        let choices = places
            .into_iter()
            .map(|(value, name, note)| {
                let choice = Choice::new(format!("compose-place-{}", value.key()), name, note);
                (choice, pictures::compose_picture(value, cx))
            })
            .collect();
        let columns = if theme::one_pane(window) { 2 } else { 4 };
        Group::new(text!("compose_settings.new_messages"))
            .child(
                tiles(
                    "compose-place",
                    choices,
                    chosen,
                    theme::settings_tile_height(),
                    &choose,
                    cx,
                )
                .grid()
                .grid_cols(columns),
            )
            .children(self.failed("compose-place", cx))
    }

    /// Where a reply opens.
    fn replies(&self, cx: &Context<Self>) -> Row {
        let name = |place| match place {
            ReplyPlace::UnderMessage => text!("compose_settings.under_message"),
            ReplyPlace::Panel => text!("compose_settings.in_panel"),
        };
        let current = self.mail.read(cx).settings().reply_place;
        let choices = [ReplyPlace::UnderMessage, ReplyPlace::Panel]
            .map(|place| (place, place.key().to_owned(), name(place)));
        self.menu_setting(
            ("reply-place", text!("compose_settings.replies")),
            (current, name(current)),
            &choices,
            |settings, place| settings.reply_place = place,
            cx,
        )
    }

    /// The language of spelling, and which dictionary it lacks.
    fn spell_check(&self, cx: &Context<Self>) -> Row {
        let current = &self.mail.read(cx).settings().spell_check;
        let choices: Vec<_> = self
            .languages
            .choices()
            .into_iter()
            .map(|(choice, name)| (choice.clone(), choice.key().to_owned(), name))
            .collect();
        let missing = self.languages.missing(current);
        let note = missing.unwrap_or_else(|| text!("spelling.note"));
        self.menu_setting(
            ("spell-check", text!("spelling.title")),
            (current.clone(), self.languages.name_of(current)),
            &choices,
            |settings, choice: SpellCheck| settings.spell_check = choice,
            cx,
        )
        .note(
            div()
                .id("spell-check-note")
                .test_support()
                .role(Role::Status)
                .aria_label(note.clone())
                .child(note),
        )
    }

    /// Reads which languages spelling can be checked in, off the UI thread.
    pub(super) fn load_languages(&mut self, cx: &mut Context<Self>) {
        let loading = cx.background_spawn(Languages::load());
        cx.spawn(async move |this, cx| {
            let languages = loading.await;
            this.update(cx, |this, cx| {
                this.languages = languages;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
