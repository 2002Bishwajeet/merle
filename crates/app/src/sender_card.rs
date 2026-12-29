//! The avatar in the reader and the card it opens (docs/DESIGN.md, "Photos"): who wrote, and where their
//! photo came from. A photo never proves who wrote, so nothing here says it does.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    Anchor, App, Div, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, div, prelude::FluentBuilder as _,
};

use crate::components::{Avatar, Hint, Hinted as _, address_lines};
use crate::sender_photos::{PhotoSource, SenderPhoto};
use crate::theme::{self, StyledText as _, TextRole};

#[derive(Clone)]
pub(crate) struct SenderCard {
    pub(crate) name: SharedString,
    pub(crate) address: SharedString,
    pub(crate) photo: Option<SenderPhoto>,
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
        let tint = match self.address.is_empty() {
            true => &self.name,
            false => &self.address,
        };
        let photo = self.photo.as_ref().map(|found| found.photo.clone());
        Avatar::new(&self.name, tint).photo(photo)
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
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, Entity, Focusable as _, Pixels, TestAppContext,
    };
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

    fn text(text: &'static str) -> Body {
        Body::Text {
            text: text.into(),
            quote_start: None,
        }
    }

    /// The reader on a message with `signature`, whose sender's photo is from `source`.
    async fn open(
        cx: &mut TestAppContext,
        source: Option<PhotoSource>,
        signature: Signature,
    ) -> (AnyWindowHandle, Entity<Reader>) {
        let mut shown = message(1, text("Noon works."));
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
            reader.show(message(2, text("One works too.")), cx);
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
            let (said, words) = cx
                .update_window(window, |_, window, _| {
                    let said = window.try_find("sender-photo-source");
                    let card = window.find("sender-card").bounds();
                    let words = texts(window)
                        .into_iter()
                        .filter(|text| card.contains(&text.bounds().center()))
                        .map(|text| text.text().to_owned())
                        .collect::<Vec<_>>();
                    (said.and_then(|said| said.label().map(str::to_owned)), words)
                })
                .unwrap();
            assert_eq!(said.as_deref(), expected, "{source:?}");
            assert!(words.iter().any(|word| word == "Example News"), "{words:?}");
            assert_no_proof(&words);
        }
    }

    fn assert_no_proof(words: &[String]) {
        for word in words {
            let word = word.to_lowercase();
            let proof = ["verified", "checked", "trusted"]
                .iter()
                .find(|proof| word.contains(**proof));
            assert_eq!(proof, None, "{word:?}");
        }
    }

    #[gpui_kit::test]
    async fn a_failed_signature_looks_the_same_with_and_without_a_photo(cx: &mut TestAppContext) {
        start(cx);
        type Drawn = (Vec<(String, Option<String>, Bounds<Pixels>)>, Vec<String>);
        let mut drawn: Vec<Drawn> = Vec::new();
        for source in [None, Some(PhotoSource::Key), Some(PhotoSource::Gravatar)] {
            let (window, _) = open(cx, source, Signature::Bad).await;
            drawn.push(
                cx.update_window(window, |_, window, _| {
                    window.find("trust-line");
                    let elements = snapshots(window).into_iter().map(|found| {
                        // Each window has views of its own.
                        let path = found.path().iter().map(ToString::to_string);
                        let path: Vec<_> = path.filter(|id| !id.starts_with("view-")).collect();
                        (
                            path.join("/").replace("avatar-photo", "avatar-letter"),
                            found.label().map(str::to_owned),
                            found.bounds(),
                        )
                    });
                    let words = texts(window).into_iter().map(|text| text.text().to_owned());
                    // The letter itself.
                    (elements.collect(), words.filter(|word| word != "E").collect())
                })
                .unwrap(),
            );
        }
        let [letter, photos @ ..] = &drawn[..] else {
            unreachable!()
        };
        assert!(letter.1.iter().any(|word| word.starts_with("Signature failed")));
        assert_no_proof(&letter.1);
        for photo in photos {
            assert_eq!(photo, letter);
        }
    }
}
