//! The avatar in the reader and the card it opens (docs/DESIGN.md, "Photos"): who wrote, and where their
//! photo came from. A photo never proves who wrote, so nothing here says it does.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, App, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _,
};

use crate::components::{Avatar, Hint, Hinted as _, address_lines, small_button};
use crate::sender_photos::{PhotoSource, SenderPhoto};
use crate::theme::{self, StyledText as _, TextRole};

/// How it stands with the sender and the address book.
#[derive(Clone)]
pub(crate) enum Book {
    Kept,
    /// The sender isn't in it, and this puts them there.
    Offered(Rc<dyn Fn(&mut App)>),
}

#[derive(Clone)]
pub(crate) struct SenderCard {
    pub(crate) name: SharedString,
    pub(crate) address: SharedString,
    pub(crate) photo: Option<SenderPhoto>,
    pub(crate) book: Option<Book>,
}

impl SenderCard {
    /// The sender's avatar as a button over the card, which is shown while `open`.
    pub(crate) fn avatar(
        self,
        open: bool,
        on_open_change: impl Fn(bool, &mut App) + 'static,
        cx: &App,
    ) -> Div {
        let (size, margin) = theme::reader_avatar_button();
        let about = text!("sender.about", name = self.name);
        let button = Button::new("reader-avatar")
            .ghost()
            .size(size)
            .p_0()
            .rounded(cx.theme().radius_full())
            .accessibility_label(about.clone())
            .hint(Hint::new(about), cx)
            .child(self.face().diameter(theme::reader_avatar_size()));
        div().flex_shrink_0().m(margin).child(
            Popover::new("sender")
                .anchor(Anchor::TopLeft)
                .w(theme::accounts::menu_width())
                .open(open)
                .on_open_change(move |open, _, cx| on_open_change(*open, cx))
                .trigger(button)
                .content(move |_, _, cx| self.card(cx)),
        )
    }

    fn face(&self) -> Avatar {
        let photo = self.photo.as_ref().map(|found| found.photo.clone());
        Avatar::of_sender(&self.name, &self.address).photo(photo)
    }

    fn card(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let (size, _) = theme::accounts::menu_avatars();
        let named = self.name != self.address && !self.address.is_empty();
        let source = self.photo.as_ref().and_then(|found| came_from(found.source));
        h_flex()
            .id("sender-card")
            .test_support()
            .role(Role::Group)
            .aria_label(text!("sender.about", name = self.name))
            .gap(space.md)
            .child(self.face().large(size, TextRole::ViewTitle))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .id("sender-card-name")
                            .test_support()
                            .aria_label(self.name.clone())
                            .line_clamp(2)
                            .text_ellipsis()
                            .text_role(TextRole::PaneTitle)
                            .child(self.name.clone()),
                    )
                    .when(named, |words| {
                        words.child(
                            address_lines(&self.address)
                                .id("sender-card-address")
                                .test_support()
                                .aria_label(self.address.clone())
                                .text_role(TextRole::Chrome)
                                .text_color(theme.muted_foreground),
                        )
                    })
                    .children(source.map(|source| {
                        div()
                            .id("sender-photo-source")
                            .test_support()
                            .aria_label(source.clone())
                            .pt(space.xs)
                            .text_role(TextRole::Chrome)
                            .text_color(theme.muted_foreground)
                            .child(source)
                    }))
                    .children(self.book.clone().map(|book| {
                        let row = div().pt(space.sm);
                        match book {
                            Book::Kept => row
                                .id("sender-kept")
                                .test_support()
                                .aria_label(text!("address_book.kept"))
                                .text_role(TextRole::Chrome)
                                .text_color(theme.muted_foreground)
                                .child(text!("address_book.kept"))
                                .into_any_element(),
                            Book::Offered(add) => row
                                .child(
                                    small_button("add-to-contacts", text!("address_book.add_sender"), cx)
                                        .on_click(move |_, _, cx| add(cx)),
                                )
                                .into_any_element(),
                        }
                    })),
            )
    }
}

/// What the card says of a photo from `source`. The user knows where their own is from.
fn came_from(source: PhotoSource) -> Option<SharedString> {
    match source {
        PhotoSource::Account => None,
        PhotoSource::Key => Some(text!("sender.photo_from_key")),
        PhotoSource::Gravatar => Some(text!("sender.photo_from_gravatar")),
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use gpui_kit::base::test_support::{snapshots, texts};
    use gpui_kit::test::{ElementSnapshot, TestWindowExt as _};
    use gpui_kit::{AnyWindowHandle, AppContext as _, ElementId, Entity, Focusable as _, TestAppContext};
    use image::{Rgba, RgbaImage};

    use super::*;
    use crate::components::{Signature, Trust};
    use crate::photo::{Photo, encode};
    use crate::reader::tests::{message, open_reader, settle};
    use crate::reader::{Body, Reader};

    fn start(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::init(cx);
        });
    }

    /// The reader on a message with `signature`, whose sender's photo is from `source`.
    async fn open(
        cx: &mut TestAppContext,
        source: Option<PhotoSource>,
        signature: Signature,
    ) -> (AnyWindowHandle, Entity<Reader>) {
        let mut shown = message(1, Body::text("Noon works."));
        shown.trust = Some(Trust {
            signature,
            ..Trust::default()
        });
        let (window, reader) = open_reader(cx, shown).await;
        let face = encode(&RgbaImage::from_pixel(8, 8, Rgba([31, 95, 166, 255]))).unwrap();
        let photo = Photo::decode(&face).unwrap();
        reader.update(cx, |reader, cx| {
            reader.set_photos(Rc::new(move |_, _, _| {
                let photo = photo.clone();
                source.map(|source| SenderPhoto { photo, source })
            }));
            cx.notify();
        });
        settle(cx, window);
        (window, reader)
    }

    fn click_avatar(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.update_window(window, |_, window, cx| window.click("reader-avatar", cx))
            .unwrap();
        settle(cx, window);
    }

    fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
        cx.update_window(window, |_, window, cx| window.press(key, cx))
            .unwrap();
        settle(cx, window);
    }

    /// Whether the card shows, and whether the avatar has the focus.
    fn state(cx: &mut TestAppContext, window: AnyWindowHandle) -> (bool, bool) {
        cx.update_window(window, |_, window, _| {
            let avatar = window.find("reader-avatar").focused() == Some(true);
            (window.try_find("sender-card").is_some(), avatar)
        })
        .unwrap()
    }

    #[gpui_kit::test]
    async fn a_click_and_return_open_the_card_and_escape_closes_it(cx: &mut TestAppContext) {
        start(cx);
        let (window, reader) = open(cx, Some(PhotoSource::Key), Signature::None).await;
        cx.update_window(window, |_, window, cx| reader.focus_handle(cx).focus(window, cx))
            .unwrap();
        assert!(!state(cx, window).0);
        click_avatar(cx, window);
        assert!(state(cx, window).0, "a click");
        press(cx, window, "escape");
        assert!(!state(cx, window).0);
        for _ in 0..20 {
            if state(cx, window).1 {
                break;
            }
            press(cx, window, "tab");
        }
        assert_eq!(state(cx, window), (false, true), "Tab reaches the avatar");
        press(cx, window, "enter");
        assert!(state(cx, window).0, "Return");
        press(cx, window, "escape");
        assert_eq!(state(cx, window), (false, true), "the focus is back");

        press(cx, window, "enter");
        reader.update(cx, |reader, cx| {
            reader.show(message(2, Body::text("One works too.")), cx);
        });
        settle(cx, window);
        assert!(!state(cx, window).0, "another message");
    }

    #[gpui_kit::test]
    async fn the_card_says_where_a_photo_came_from_and_nothing_without_one(cx: &mut TestAppContext) {
        start(cx);
        let sources = [
            (Some(PhotoSource::Gravatar), Some("Photo from gravatar.com")),
            (Some(PhotoSource::Key), Some("Photo from their key")),
            (Some(PhotoSource::Account), None),
            (None, None),
        ];
        for (source, expected) in sources {
            let (window, _) = open(cx, source, Signature::None).await;
            click_avatar(cx, window);
            let mut said = cx
                .update_window(window, |_, window, _| {
                    let card = ElementId::from("sender-card");
                    let drawn = snapshots(window).into_iter();
                    let in_card = drawn.filter(|found| found.path().contains(&card));
                    in_card
                        .filter_map(|found| found.label().map(str::to_owned))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            said.sort();
            let mut words = vec!["About Example News", "Example News", "news@example.com"];
            words.extend(expected);
            words.sort_unstable();
            assert_eq!(said, words, "{source:?}");
            said.iter().for_each(|words| assert_no_proof(words));
        }
    }

    fn assert_no_proof(words: &str) {
        for proof in ["verified", "checked", "trusted"] {
            assert!(!words.to_lowercase().contains(proof), "{words:?}");
        }
    }

    #[gpui_kit::test]
    async fn a_failed_signature_looks_the_same_with_and_without_a_photo(cx: &mut TestAppContext) {
        start(cx);
        let mut drawn = Vec::new();
        for source in [None, Some(PhotoSource::Key), Some(PhotoSource::Gravatar)] {
            let (window, _) = open(cx, source, Signature::Bad).await;
            let shown = |found: ElementSnapshot| {
                // Each window has views of its own, so the path would differ.
                let id = found.path().last().map_or_default(ToString::to_string);
                let id = id.replace("avatar-photo", "avatar-letter");
                format!("{id} {:?} {:?}", found.label(), found.bounds())
            };
            let (trust, mut elements) = cx
                .update_window(window, |_, window, _| {
                    let line = ElementId::from("trust-line");
                    let mut said = texts(window).into_iter();
                    let trust = said.find(|text| text.path().contains(&line));
                    let elements = snapshots(window).into_iter().map(shown);
                    (trust.unwrap().text().to_owned(), elements.collect::<Vec<_>>())
                })
                .unwrap();
            assert!(trust.starts_with("Signature failed"), "{trust:?}");
            assert_no_proof(&trust);
            elements.sort();
            drawn.push((trust, elements));
        }
        assert!(
            drawn[0]
                .1
                .iter()
                .any(|element| element.starts_with("avatar-letter"))
        );
        assert_eq!(drawn[1], drawn[0]);
        assert_eq!(drawn[2], drawn[0]);
    }
}
