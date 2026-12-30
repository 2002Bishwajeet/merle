use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Rems, RenderOnce,
    SharedString, Styled as _, TestSupportExt as _, Window, img,
};
use mail_service::avatar;

use crate::photo::Photo;
use crate::theme::{self, StyledText as _, TextRole};

/// A sender's initial on one of the four avatar colours, the same one for an address every time.
#[derive(IntoElement)]
pub struct Avatar {
    initial: SharedString,
    tint: usize,
    diameter: Rems,
    text: TextRole,
    photo: Option<Photo>,
}

impl Avatar {
    /// The avatar of `name`, tinted by `address`.
    pub fn new(name: &str, address: &str) -> Self {
        Self {
            initial: initial(name),
            tint: avatar::tint(address).into(),
            diameter: theme::avatar_size(),
            text: TextRole::Chrome,
            photo: None,
        }
    }

    /// The avatar of who wrote, tinted by their name when they have no address.
    pub(crate) fn of_sender(name: &str, address: &str) -> Self {
        Self::new(name, if address.is_empty() { name } else { address })
    }

    /// Draws the avatar at `diameter` rather than a list row's.
    pub fn diameter(mut self, diameter: Rems) -> Self {
        self.diameter = diameter;
        self
    }

    /// Draws the avatar at `diameter` with its initial at `text`'s size, for a large one.
    pub(crate) fn large(mut self, diameter: Rems, text: TextRole) -> Self {
        self.text = text;
        self.diameter(diameter)
    }

    /// Shows a photo, when there is one, in place of the initial.
    pub(crate) fn photo(mut self, photo: Option<Photo>) -> Self {
        self.photo = photo;
        self
    }
}

pub(crate) fn initial(name: &str) -> SharedString {
    avatar::initial(name).into()
}

impl RenderOnce for Avatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        if let Some(photo) = self.photo {
            let side = self
                .diameter
                .to_pixels(window.rem_size())
                .scale(window.scale_factor());
            return img(photo.covering(side.into()))
                .id("avatar-photo")
                .test_support()
                .size(self.diameter)
                .flex_shrink_0()
                .rounded(theme.radius_full())
                .into_any_element();
        }
        let (fill, initial) = theme::avatar_colours(theme, self.tint);
        h_flex()
            .id("avatar-letter")
            .test_support()
            .size(self.diameter)
            .flex_shrink_0()
            .justify_center()
            .rounded(theme.radius_full())
            .bg(fill)
            .text_role(self.text)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(initial)
            .child(self.initial)
            .into_any_element()
    }
}
