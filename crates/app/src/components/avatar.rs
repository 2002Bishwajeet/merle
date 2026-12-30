use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Rems, RenderOnce,
    SharedString, Styled as _, TestSupportExt as _, Window, img,
};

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
            tint: tint(address),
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

/// The first letter or digit of `name`, capitalised.
pub(crate) fn initial(name: &str) -> SharedString {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_default(|c| c.to_uppercase().collect::<String>().into())
}

/// Which of `avatar-1` to `avatar-4` an address is drawn on: a hash of the lowercased address that
/// stays the same across runs and builds (FNV-1a).
fn tint(address: &str) -> usize {
    let hash = address
        .to_lowercase()
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    usize::from(hash.to_le_bytes()[0] % 4)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_address_always_gets_the_same_tint() {
        assert_eq!(tint("ada@example.org"), tint("ada@example.org"));
        assert_eq!(tint("Ada@Example.ORG"), tint("ada@example.org"));
        let tints = [
            "barbara@example.org",
            "ada@example.org",
            "bob@example.org",
            "hedy@example.org",
        ]
        .map(tint);
        assert_eq!(tints, [0, 1, 2, 3]);
    }

    #[test]
    fn tints_spread_over_all_four_labels() {
        let mut counts = [0; 4];
        for n in 0..400 {
            counts[tint(&format!("sender{n}@example.org"))] += 1;
        }
        assert!(counts.iter().all(|&count| count > 60), "{counts:?}");
    }

    #[test]
    fn an_avatar_shows_the_first_letter_capitalised() {
        assert_eq!(initial("ada Lovelace"), "A");
        assert_eq!(initial("\"Grace\" <grace@example.org>"), "G");
        assert_eq!(initial("élodie"), "É");
        assert_eq!(initial(&crate::format::sender(None)), "N");
        assert_eq!(initial(""), "");
    }
}
