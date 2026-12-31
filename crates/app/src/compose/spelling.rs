//! The misspelt words of the message being written: their underlines, the menu that corrects one, and
//! the language they are checked in.

use std::ops::Range;

use engine::document::{Block, Document};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{TextDecoration, default_context_menu};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem, ShowContextMenu};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::{
    Action, App, Context, Focusable as _, HighlightStyle, IntoElement, MouseDownEvent, Pixels, Point,
    SharedString, Window,
};
use unicode_segmentation::UnicodeSegmentation as _;

use super::Compose;
use crate::components::{Hint, Hinted as _};
use crate::theme;

/// A field of the message whose spelling is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextField {
    Subject,
    Body,
}

/// Where the user is typing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Typing {
    field: TextField,
    at: usize,
    /// The word last edited, until the caret leaves it.
    edited: Option<Range<usize>>,
}

impl Typing {
    /// Whether `word` of `field` isn't finished: it ends at the caret, or was edited around it.
    fn is_in(&self, field: TextField, word: &Range<usize>) -> bool {
        self.field == field && (word.end == self.at || self.edited.is_some() && holds(word, self.at))
    }
}

/// Whether the caret at `at` is in `word` or at its end.
fn holds(word: &Range<usize>, at: usize) -> bool {
    word.start < at && at <= word.end
}

/// The word of `text` the caret at `at` is in.
fn word_at(text: &str, at: usize) -> Option<Range<usize>> {
    let start = text[..at].rfind('\n').map_or(0, |line_end| line_end + 1);
    let line = text[start..].split('\n').next()?;
    line.split_word_bound_indices()
        .map(|(offset, word)| start + offset..start + offset + word.len())
        .find(|word| holds(word, at))
}

/// Puts `with` in place of the misspelt `word` at `range` of `field`.
#[derive(Action, Clone, PartialEq, Eq)]
#[action(namespace = compose, no_json)]
pub(super) struct CorrectWord {
    field: TextField,
    range: Range<usize>,
    word: SharedString,
    with: SharedString,
}

/// Takes the word for right in every message.
#[derive(Action, Clone, PartialEq, Eq)]
#[action(namespace = compose, no_json)]
pub(super) struct AddToDictionary(SharedString);

/// Takes the word for right in this message.
#[derive(Action, Clone, PartialEq, Eq)]
#[action(namespace = compose, no_json)]
pub(super) struct IgnoreWord(SharedString);

/// Where a word being typed in `text` ends, with the caret and nothing selected at `at`: there, or before an
/// apostrophe that may go on to a contraction.
fn typed_to(text: &str, at: Range<usize>) -> Option<usize> {
    let caret = at.is_empty().then_some(at.end)?;
    let before = text[..caret].chars().next_back();
    let apostrophe = before.filter(|char| matches!(char, '\'' | '\u{2019}'));
    Some(caret - apostrophe.map_or(0, char::len_utf8))
}

/// The lines of `text` that are quoted, which aren't the user's to correct.
fn quoted_lines(text: &Document) -> Vec<Range<usize>> {
    text.lines()
        .filter(|line| line.block == Block::Quote)
        .map(|line| line.range)
        .collect()
}

/// Whether `word` is in one of `lines`, which are in order.
fn is_in_one_of(lines: &[Range<usize>], word: &Range<usize>) -> bool {
    let line = lines.get(lines.partition_point(|line| line.end < word.end));
    line.is_some_and(|line| line.start <= word.start)
}

impl Compose {
    fn text_of(&self, field: TextField, cx: &App) -> SharedString {
        match field {
            TextField::Subject => self.subject.read(cx).value(),
            TextField::Body => self.body.read(cx).value(),
        }
    }

    pub(super) fn check_spelling(&self, cx: &mut Context<Self>) {
        let texts = [TextField::Subject, TextField::Body].map(|field| self.text_of(field, cx));
        self.spelling.update(cx, |spelling, cx| spelling.check(texts, cx));
    }

    /// Underlines the words known to be misspelt, but for one still being typed.
    pub(super) fn underline_misspelt(&mut self, cx: &mut Context<Self>) {
        let quoted = quoted_lines(self.body.read(cx).document());
        let misspelt = self.spelling.read(cx).misspelt();
        let [subject, body]: [Vec<Range<usize>>; 2] = [TextField::Subject, TextField::Body].map(|field| {
            let words = misspelt[field as usize].iter();
            words
                .filter(|word| !self.is_typed(field, word))
                .filter(|word| field == TextField::Subject || !is_in_one_of(&quoted, word))
                .cloned()
                .collect()
        });
        let style = HighlightStyle {
            underline: Some(theme::misspelt(cx.theme())),
            ..HighlightStyle::default()
        };
        let subject = subject
            .into_iter()
            .map(|range| TextDecoration::new(range, style))
            .collect();
        self.subject
            .update(cx, |field, cx| field.set_decorations(subject, cx));
        self.body.update(cx, |field, cx| field.set_misspelt(body, cx));
        cx.notify();
    }

    fn is_typed(&self, field: TextField, word: &Range<usize>) -> bool {
        self.typing
            .as_ref()
            .is_some_and(|typing| typing.is_in(field, word))
    }

    fn typing_at(&self, window: &Window, cx: &App) -> Option<(TextField, usize)> {
        let (field, at) = if self.subject.focus_handle(cx).is_focused(window) {
            (TextField::Subject, self.subject.read(cx).selected_range())
        } else if self.body.focus_handle(cx).is_focused(window) {
            (TextField::Body, self.body.read(cx).selected_range())
        } else {
            return None;
        };
        typed_to(&self.text_of(field, cx), at).map(|at| (field, at))
    }

    /// Takes in an edit of the subject or the text.
    pub(super) fn typed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.typing = self.typing_at(window, cx).map(|(field, at)| Typing {
            field,
            at,
            edited: word_at(&self.text_of(field, cx), at),
        });
        self.changed(cx);
    }

    /// Underlines a word once the caret has left it.
    pub(super) fn caret_moved(&mut self, window: &Window, cx: &mut Context<Self>) {
        let at = self.typing_at(window, cx);
        let before = self.typing.take();
        self.typing = at.map(|(field, at)| {
            let edited = before.as_ref().filter(|before| before.field == field);
            let edited = edited.and_then(|before| before.edited.clone());
            Typing {
                field,
                at,
                edited: edited.filter(|word| holds(word, at)),
            }
        });
        if before == self.typing {
            return;
        }
        let misspelt = self.spelling.read(cx).misspelt();
        let in_a_word = |typing: &Typing| {
            let words = misspelt[typing.field as usize];
            let word = words.get(words.partition_point(|word| word.end < typing.at));
            word.is_some_and(|word| typing.is_in(typing.field, word))
        };
        if before.as_ref().is_some_and(in_a_word) || self.typing.as_ref().is_some_and(in_a_word) {
            self.underline_misspelt(cx);
        }
    }

    /// The menu of a right click in the text, on the word under it.
    pub(super) fn body_menu(&mut self, click: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let offset = self.body.read(cx).offset_at(click.position);
        self.open_text_menu(TextField::Body, offset, click.position, window, cx);
    }

    /// The same menu in the subject.
    pub(super) fn subject_menu(
        cx: &Context<Self>,
    ) -> impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + 'static {
        let this = cx.weak_entity();
        move |menu, window, cx| {
            let position = window.mouse_position();
            this.update(cx, |this, cx| {
                let offset = this.subject.read(cx).context_menu_offset().unwrap_or_default();
                this.open_text_menu(TextField::Subject, offset, position, window, cx);
            })
            .ok();
            // Without items it doesn't show: the one opened here takes its place.
            menu
        }
    }

    /// The same menu from the keyboard, on the word at the caret.
    pub(super) fn show_text_menu(
        &mut self,
        _: &ShowContextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (field, offset, position) = if self.subject.focus_handle(cx).is_focused(window) {
            let subject = self.subject.read(cx);
            let caret = subject.range_to_bounds(&(subject.cursor()..subject.cursor()));
            let caret = caret.unwrap_or_else(|| subject.input_bounds());
            (TextField::Subject, subject.cursor(), caret.bottom_left())
        } else if self.body.focus_handle(cx).is_focused(window) {
            let body = self.body.read(cx);
            let caret = body.caret_bounds().unwrap_or_default();
            (TextField::Body, body.cursor(), caret.bottom_left())
        } else {
            cx.propagate();
            return;
        };
        self.open_text_menu(field, offset, position, window, cx);
    }

    /// Opens the menu of `field` at `position`: for a misspelt word at `offset`, corrections first, once
    /// the dictionary has them.
    fn open_text_menu(
        &mut self,
        field: TextField,
        offset: usize,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((range, word)) = self.spelling.read(cx).misspelt_at(field as usize, offset) else {
            self.with_edit_items(field, NativeMenu::new(), cx)
                .show(position, window, cx);
            return;
        };
        let suggestions = self.spelling.update(cx, |spelling, cx| {
            spelling.suggestions(field as usize, range.clone(), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let suggestions = suggestions.await;
            this.update_in(cx, |this, window, cx| {
                let mut menu = NativeMenu::new();
                if suggestions.is_empty() {
                    let nothing = Box::new(IgnoreWord(word.clone()));
                    menu = menu.menu_with_disabled(text!("spelling.no_suggestions"), true, nothing);
                }
                for with in suggestions {
                    let with = SharedString::from(with);
                    let correct = CorrectWord {
                        field,
                        range: range.clone(),
                        word: word.clone(),
                        with: with.clone(),
                    };
                    menu = menu.menu(with, Box::new(correct));
                }
                let menu = menu
                    .separator()
                    .menu(
                        text!("spelling.add_word"),
                        Box::new(AddToDictionary(word.clone())),
                    )
                    .menu(text!("spelling.ignore"), Box::new(IgnoreWord(word)))
                    .separator();
                this.with_edit_items(field, menu, cx).show(position, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// `menu` with Cut, Copy, Paste and Select all.
    fn with_edit_items(&self, field: TextField, menu: NativeMenu, cx: &App) -> NativeMenu {
        let capabilities = match field {
            TextField::Subject => self.subject.read(cx).context_menu_capabilities(),
            TextField::Body => self.body.read(cx).context_menu_capabilities(),
        };
        default_context_menu(menu, capabilities)
    }

    /// Corrects the word, unless the text has changed under the menu.
    pub(super) fn correct_word(&mut self, action: &CorrectWord, window: &mut Window, cx: &mut Context<Self>) {
        let CorrectWord {
            field,
            range,
            word,
            with,
        } = action.clone();
        if self.text_of(field, cx).get(range.clone()) != Some(word.as_ref()) {
            return;
        }
        match field {
            TextField::Subject => self.subject.update(cx, |subject, cx| {
                subject.set_selected_range(range, cx);
                subject.replace(with, window, cx);
                subject.focus(window, cx);
            }),
            TextField::Body => self.body.update(cx, |body, cx| {
                body.correct(range, &with, cx);
                body.focus(window, cx);
            }),
        }
        self.changed(cx);
    }

    pub(super) fn add_to_dictionary(
        &mut self,
        AddToDictionary(word): &AddToDictionary,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.spelling
            .update(cx, |spelling, cx| spelling.learn(word.clone(), cx));
    }

    pub(super) fn ignore_word(
        &mut self,
        IgnoreWord(word): &IgnoreWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.spelling.update(cx, |spelling, cx| spelling.ignore(word, cx));
    }

    /// What this message is checked in, with a menu to change it. With no dictionary installed there is
    /// nothing to choose: Settings says which is missing.
    pub(super) fn render_spelling(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let spelling = self.spelling.read(cx);
        let choices = spelling.languages().usable();
        if choices.is_empty() {
            return None;
        }
        let choice = spelling.languages().in_effect(spelling.choice());
        let shown = spelling.languages().short_name_of(&choice);
        let label = text!("spelling.of_message", language = shown);
        let this = self.spelling.downgrade();
        Some(
            Button::new("compose-spelling")
                .ghost()
                .small()
                .label(label)
                .dropdown_caret(true)
                .hint(Hint::new(text!("spelling.choose")), cx)
                .dropdown_menu(move |menu, _, _| {
                    choices.iter().fold(menu, |menu, (offered, name)| {
                        let (this, picked) = (this.clone(), offered.clone());
                        menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(*offered == choice)
                                .on_click(move |_, _, cx| {
                                    this.update(cx, |spelling, cx| spelling.choose(picked.clone(), cx))
                                        .ok();
                                }),
                        )
                    })
                }),
        )
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::path::Path;

    use engine::{LocalDraft, SpellCheck};
    use gpui_kit::test::{ClickOptions, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, MouseButton, Role, TestAppContext, point};

    use super::super::tests::{draft, opened, press, written, written_text};
    use super::*;
    use crate::Mail;
    use crate::spelling::{DICTIONARIES, PAUSE};

    const UNDO: &str = crate::keys::command!("z");

    /// Has the system hold one small dictionary, for American English.
    fn install_dictionary() {
        let dictionaries = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/ui/spelling");
        DICTIONARIES.set(dictionaries).unwrap();
    }

    fn check(cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
    }

    /// The words underlined in the subject and in the text.
    fn underlined(compose: &Entity<Compose>, cx: &mut TestAppContext) -> [Vec<String>; 2] {
        cx.update(|cx| {
            let compose = compose.read(cx);
            let (subject, body) = (compose.subject.read(cx), compose.body.read(cx));
            let in_subject = subject.decorations().iter().map(|word| {
                assert!(word.style.underline.is_some_and(|line| line.wavy));
                subject.value()[word.range.clone()].to_owned()
            });
            let in_body = body.misspelt().iter();
            let in_body = in_body.map(|word| body.value()[word.clone()].to_owned());
            [in_subject.collect(), in_body.collect()]
        })
    }

    fn type_in(window: AnyWindowHandle, text: &str, cx: &mut TestAppContext) {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.input(text, cx);
        })
        .unwrap();
        check(cx);
    }

    fn menu_items(window: AnyWindowHandle, cx: &mut TestAppContext) -> Vec<String> {
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let items = window.find_all_by_role(Role::MenuItem);
            items
                .iter()
                .filter_map(|item| item.label().map(str::to_owned))
                .collect()
        })
        .unwrap()
    }

    /// Picks the item with `label` in the menu that is open.
    fn pick(window: AnyWindowHandle, label: &str, cx: &mut TestAppContext) {
        let at = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let mut items = window.find_all_by_role(Role::MenuItem);
                items.retain(|item| item.disabled() != Some(true));
                items.iter().position(|item| item.label() == Some(label))
            })
            .unwrap();
        let at = at.unwrap_or_else(|| panic!("the menu has no {label}"));
        let mut keys = vec!["down"; at + 1];
        keys.push("enter");
        press(window, &keys, cx);
        check(cx);
    }

    fn choose(mail: &Entity<Mail>, choice: SpellCheck, cx: &mut TestAppContext) {
        mail.update(cx, |mail, cx| {
            mail.change_settings(|settings| settings.spell_check = choice, cx)
        })
        .unwrap();
        check(cx);
    }

    #[gpui_kit::test]
    async fn misspelt_words_in_the_body_and_the_subject_are_underlined(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, _window, compose) = opened(cx, |_, account, _| LocalDraft {
            account,
            subject: "The slydes".into(),
            text: "I don’t see teh slides.\n\n> teh quote\n-- \nAda Lovelase".into(),
            ..draft()
        })
        .await;
        check(cx);
        assert_eq!(underlined(&compose, cx), [vec!["slydes"], vec!["teh"]]);
    }

    #[gpui_kit::test]
    async fn a_word_is_marked_once_it_is_finished(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, window, compose) = written("See teh", cx).await;
        check(cx);
        let mut marked = vec![underlined(&compose, cx)[1].clone()];
        type_in(window, " slides", cx);
        marked.push(underlined(&compose, cx)[1].clone());
        type_in(window, " tomorow", cx);
        marked.push(underlined(&compose, cx)[1].clone());
        // Leaving the field finishes its last word too.
        cx.update_window(window, |_, window, cx| {
            let subject = compose.read(cx).subject.clone();
            subject.update(cx, |subject, cx| subject.focus(window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        check(cx);
        marked.push(underlined(&compose, cx)[1].clone());
        assert_eq!(marked, [vec![], vec!["teh"], vec!["teh"], vec!["teh", "tomorow"]]);
    }

    #[gpui_kit::test]
    async fn a_word_edited_before_its_end_is_marked_once_the_caret_leaves_it(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, window, compose) = written("teh slides", cx).await;
        check(cx);
        press(window, &["home", "right", "right", "right", "right"], cx);
        type_in(window, "the", cx);
        let mut marked = vec![underlined(&compose, cx)[1].clone()];
        for keys in [&["right"][..], &["home"], &["right"], &["end", "left"]] {
            press(window, keys, cx);
            check(cx);
            marked.push(underlined(&compose, cx)[1].clone());
        }
        let left = vec!["teh", "theslides"];
        assert_eq!(
            marked,
            [vec!["teh"], vec!["teh"], left.clone(), left.clone(), left]
        );
    }

    #[test]
    fn perf_quoted_words_are_told_from_50_000_within_a_second() {
        let mut text = Document::from("teh wrod teh wrod teh\n".repeat(10_000));
        for line in [0, 5_000] {
            text.set_block(&(line * 22..line * 22 + 21), Block::Quote);
        }
        let words: Vec<_> = text
            .as_str()
            .unicode_word_indices()
            .map(|(at, word)| at..at + word.len())
            .collect();
        let started = std::time::Instant::now();
        let lines = quoted_lines(&text);
        let quoted: Vec<_> = words.iter().filter(|word| is_in_one_of(&lines, word)).collect();
        let took = started.elapsed();
        let expected: Vec<_> = words[..5].iter().chain(&words[25_000..25_005]).collect();
        assert_eq!((words.len(), quoted), (50_000, expected));
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    #[gpui_kit::test]
    async fn typing_before_misspelt_words_beside_wide_letters_marks_them_all(cx: &mut TestAppContext) {
        install_dictionary();
        // Once the space is typed, where "wrod" started and where "wrodé" ended is within a letter.
        let (_directory, _mail, _account, window, compose) = written("See teh\n\n«wrod» wrodé ", cx).await;
        press(window, &["up", "up", "end"], cx);
        check(cx);
        let mut marked = vec![underlined(&compose, cx)[1].clone()];
        type_in(window, " ", cx);
        marked.push(underlined(&compose, cx)[1].clone());
        assert_eq!(marked, [vec!["wrod", "wrodé"], vec!["teh", "wrod", "wrodé"]]);
    }

    #[gpui_kit::test]
    async fn a_contraction_is_not_marked_at_its_apostrophe(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, window, compose) = written("I don", cx).await;
        check(cx);
        let mut marked = Vec::new();
        for text in ["'", "t see, I don", "\u{2019}", " "] {
            type_in(window, text, cx);
            marked.push(underlined(&compose, cx)[1].clone());
        }
        assert_eq!(marked, [vec![], vec![], vec![], vec!["don"]]);
    }

    #[gpui_kit::test]
    async fn the_menu_key_offers_corrections_and_one_picked_can_be_undone(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, window, compose) = written("See teh", cx).await;
        check(cx);
        press(window, &["menu"], cx);
        let items = menu_items(window, cx);
        let extra = items.iter().position(|item| item == "Add to dictionary");
        let suggested = extra.expect("the menu can add the word");
        assert!((1..=5).contains(&suggested), "{items:?}");
        assert_eq!(items[suggested + 1], "Ignore");
        pick(window, "the", cx);
        let corrected = written_text(&compose, cx);
        press(window, &[UNDO], cx);
        assert_eq!(
            (corrected.as_str(), written_text(&compose, cx).as_str()),
            ("See the", "See teh")
        );
    }

    #[gpui_kit::test]
    async fn a_right_click_offers_corrections_for_the_word_under_it(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, window, compose) = written("See teh slides tomorow", cx).await;
        check(cx);
        let click = |word: Range<usize>, cx: &mut TestAppContext| {
            cx.update_window(window, |_, window, cx| {
                window.render_frame(cx);
                let body = compose.read(cx).body.read(cx);
                let [start, end] = [word.start, word.end].map(|at| body.bounds_at(at).unwrap());
                let field = window.find("compose-body").bounds();
                let middle = point(start.left() + (end.left() - start.left()) / 2., start.center().y);
                let options = ClickOptions::new()
                    .with_button(MouseButton::Right)
                    .with_offset(middle - field.origin);
                window.click_with_options("compose-body", options, cx);
            })
            .unwrap();
            cx.run_until_parked();
            menu_items(window, cx)
        };
        let right = click(8..14, cx);
        press(window, &["escape"], cx);
        let wrong = click(4..7, cx);
        pick(window, "the", cx);
        assert!(!right.contains(&"Ignore".to_owned()), "{right:?}");
        assert!(right.contains(&"Paste".to_owned()), "{right:?}");
        assert!(wrong.contains(&"Paste".to_owned()), "{wrong:?}");
        assert_eq!(written_text(&compose, cx), "See the slides tomorow");
    }

    #[gpui_kit::test]
    async fn an_added_word_is_right_in_the_next_message_and_an_ignored_one_is_not(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, mail, account, window, compose) = written("Merle", cx).await;
        check(cx);
        press(window, &["menu"], cx);
        pick(window, "Add to dictionary", cx);
        type_in(window, " Brevik", cx);
        press(window, &["menu"], cx);
        pick(window, "Ignore", cx);
        type_in(window, " ", cx);
        let here = underlined(&compose, cx)[1].clone();
        let next = cx
            .update_window(window, |_, window, cx| {
                let next = LocalDraft {
                    account,
                    text: "Merle Brevik ".into(),
                    ..draft()
                };
                cx.new(|cx| Compose::new(mail.clone(), next, window, cx))
            })
            .unwrap();
        check(cx);
        assert_eq!(
            (here, underlined(&next, cx)[1].clone()),
            (vec![], vec!["Brevik".to_owned()])
        );
    }

    #[gpui_kit::test]
    async fn without_a_dictionary_no_word_is_marked(cx: &mut TestAppContext) {
        let (_directory, _mail, _account, window, compose) = written("Teh slydes ", cx).await;
        check(cx);
        let offered = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.try_find("compose-spelling").is_some()
            })
            .unwrap();
        let nothing: [Vec<String>; 2] = Default::default();
        assert_eq!((underlined(&compose, cx), offered), (nothing, false));
    }

    #[gpui_kit::test]
    async fn spelling_is_changed_in_settings_and_for_one_message(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, mail, _account, window, compose) = written("teh ", cx).await;
        check(cx);
        let marked = |cx: &mut TestAppContext| underlined(&compose, cx)[1].len();
        let mut seen = vec![marked(cx)];
        choose(&mail, SpellCheck::Off, cx);
        seen.push(marked(cx));
        for button in ["compose-formatting", "compose-spelling"] {
            cx.update_window(window, |_, window, cx| window.click(button, cx))
                .unwrap();
            cx.run_until_parked();
        }
        // The menu opens under the pointer, which picks out an item: the keys then start from there.
        cx.update_window(window, |_, window, cx| window.hover("compose-body", cx))
            .unwrap();
        pick(window, "English (US)", cx);
        seen.push(marked(cx));
        choose(&mail, SpellCheck::System, cx);
        choose(&mail, SpellCheck::Off, cx);
        seen.push(marked(cx));
        assert_eq!(seen, [1, 0, 1, 1]);
    }

    #[gpui_kit::test]
    async fn the_dictionary_goes_with_the_message(cx: &mut TestAppContext) {
        install_dictionary();
        let (_directory, _mail, _account, window, compose) = written("teh ", cx).await;
        check(cx);
        let (held, spelling) = cx.update(|cx| {
            let spelling = &compose.read(cx).spelling;
            (spelling.read(cx).is_open(), spelling.downgrade())
        });
        drop(compose);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!((held, spelling.upgrade().is_none()), (true, true));
    }
}
