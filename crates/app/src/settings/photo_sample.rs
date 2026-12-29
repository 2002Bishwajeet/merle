//! Three rows of made-up mail beside the choice of senders' photos, which show whose photo each choice
//! brings (docs/DESIGN.md, "Settings"). The faces come with Merle, so drawing them asks nobody.

use std::io::Cursor;

use engine::{Density, SenderPhotos};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Styled as _,
    Subscription, TestSupportExt as _, Window, div,
};

use crate::components::MessageRow;
use crate::demo::{FACES, LETTERS, Letter};
use crate::photo::{Photo, Picture};
use crate::theme;

/// The faces, in memory while the sample is drawn.
struct Faces {
    photos: [Option<Photo>; FACES.len()],
    _release: Subscription,
}

impl Faces {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            photos: FACES.map(|(_, face)| Some(Picture::decode(Cursor::new(face)).ok()?.shown)),
            _release: cx.on_release(|this, cx| {
                for photo in this.photos.iter_mut().filter_map(Option::take) {
                    photo.drop_images(cx);
                }
            }),
        }
    }
}

#[derive(IntoElement)]
pub(super) struct PhotoSample(pub(super) SenderPhotos);

impl RenderOnce for PhotoSample {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let faces = window.use_keyed_state("photo-sample-faces", cx, |_, cx| Faces::new(cx));
        let photos = faces.read(cx).photos.clone();
        let theme = cx.theme();
        // One whose photo is in their key, one the user has written to, and one they haven't.
        let shown = [
            true,
            self.0 != SenderPhotos::KeysOnly,
            self.0 == SenderPhotos::Everyone,
        ];
        let photos = photos.into_iter().zip(shown);
        let photos = photos.map(|(photo, shown)| photo.filter(|_| shown));
        let letters = FACES.iter().filter_map(|(address, _)| letter_of(address));
        let rows = letters.zip(photos).enumerate().map(|(at, (letter, photo))| {
            let row = MessageRow::new(letter.sender, letter.subject, letter.time)
                .address(letter.address)
                .photo(photo)
                .snippet(letter.snippet)
                .unread(letter.unread)
                .density(Density::Comfortable)
                .cursor(at == 0);
            div()
                .id(("photo-sample", at))
                .test_support()
                .h(theme::message_row_height(Density::Comfortable))
                .child(row)
        });
        v_flex()
            .id("photo-samples")
            .test_support()
            .flex_none()
            .w(theme::photo_sample_width())
            .p(theme.spacing_tokens().sm)
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .children(rows)
    }
}

fn letter_of(address: &str) -> Option<&'static Letter> {
    let mut letters = LETTERS.iter().flat_map(|(_, letters)| letters.iter());
    letters.find(|letter| letter.address == address)
}
