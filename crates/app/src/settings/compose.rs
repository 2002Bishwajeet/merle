//! Settings › Compose: how a message starts, the language its spelling is checked in, and the identities it
//! is sent from.

use engine::SpellCheck;
use gpui_kit::{
    AppContext as _, Context, InteractiveElement as _, ParentElement as _, Role,
    StatefulInteractiveElement as _, TestSupportExt as _, div,
};

use super::SettingsScreen;
use super::controls::{Group, Row};
use crate::spelling::Languages;

impl SettingsScreen {
    pub(super) fn compose(&self, cx: &Context<Self>) -> Vec<Group> {
        let plain = self.mail.read(cx).settings().compose_plain;
        let plain = self
            .switch_row(
                "plain-text-default",
                "Plain text",
                plain,
                true,
                |settings, on| settings.compose_plain = on,
                cx,
            )
            .note("New messages start without formatting. Each one can still switch.");
        vec![
            Group::default().child(plain).child(self.spell_check(cx)),
            self.identities(cx),
        ]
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
        let note = missing.unwrap_or_else(|| {
            "Underlines misspelt words while you write. Each message can still switch.".to_owned()
        });
        self.menu_setting(
            ("spell-check", "Spelling"),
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
