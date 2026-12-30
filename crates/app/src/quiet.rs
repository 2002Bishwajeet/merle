//! The quiet moments (docs/DESIGN.md, "States"): what a folder with no mail says, with one of
//! Meryon's etchings beside it, and a search that finds nothing.

use std::fmt::Debug;
use std::sync::Arc;

use engine::MailboxRole;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
    Animation, AnimationExt as _, App, AppContext as _, ClickEvent, Context, DevicePixels, Hsla,
    InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, RenderImage, RenderOnce,
    SharedString, Size, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task,
    TestSupportExt as _, Window, div, ease_out_quint, img, prelude::FluentBuilder as _,
};
use image::imageops::FilterType;
use image::{ImageFormat, Rgba, RgbaImage};

use crate::assets::Etching;
use crate::commands::WINDOW_KEY_CONTEXT;
use crate::components::{Hint, Hinted as _};
use crate::inbox::SearchOnServer;
use crate::theme::{self, QuietLayout, StyledText as _, TextRole};

/// Ink fainter than this is the noise the WebP leaves on bare paper.
const BARE_PAPER: u8 = 6;

/// A folder that holds no mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Quiet {
    /// `kept`: Archive holds mail.
    Inbox {
        kept: bool,
    },
    Snoozed,
    Scheduled,
    Sent,
    Drafts,
    Archive,
    Junk,
    Trash,
    /// One of the user's own, whatever it is called: a server's "Outbox" is a folder like any
    /// other, not the mail Merle has yet to send.
    Own(SharedString),
    /// A category of an Inbox that holds mail under others.
    Category(SharedString),
    /// Its mail was never fetched, or not all of it, so nobody knows whether it is empty.
    Unfetched,
    /// The account has no folders here yet.
    NoFolders,
    /// The address book.
    Contacts,
}

impl Quiet {
    /// What the empty mailbox `name` with `role` is; `kept` as in [`Quiet::Inbox`].
    pub(crate) fn mailbox(name: &str, role: Option<MailboxRole>, kept: bool) -> Self {
        match role {
            Some(MailboxRole::Inbox) => Self::Inbox { kept },
            Some(MailboxRole::Sent) => Self::Sent,
            Some(MailboxRole::Drafts) => Self::Drafts,
            Some(MailboxRole::Archive) => Self::Archive,
            Some(MailboxRole::Trash) => Self::Trash,
            role if engine::holds_junk(name, role) => Self::Junk,
            _ => Self::Own(name.to_owned().into()),
        }
    }

    pub(crate) fn headline(&self) -> SharedString {
        match self {
            Self::Inbox { .. } => "No mail waiting.".into(),
            Self::Snoozed => "Nothing set for later.".into(),
            Self::Scheduled => "Nothing due to leave.".into(),
            Self::Sent => "Nothing in Sent.".into(),
            Self::Drafts => "Nothing half-written.".into(),
            Self::Archive => "Nothing filed away.".into(),
            Self::Junk => "Nothing caught.".into(),
            Self::Trash => "Nothing thrown out.".into(),
            Self::Own(name) | Self::Category(name) => format!("Nothing in {name}.").into(),
            Self::Unfetched => "Not fetched yet.".into(),
            Self::NoFolders => "No folders yet.".into(),
            Self::Contacts => text!("address_book.empty"),
        }
    }

    /// What lands here, or how to put it here. GPUI doesn't balance wrapped lines, so they are
    /// broken by hand.
    fn line(&self) -> Option<&'static str> {
        match self {
            Self::Inbox { kept } => kept.then_some("What you kept is in Archive."),
            Self::Snoozed => Some("Snooze a letter and it waits here until its time."),
            Self::Scheduled => {
                Some("Mail sent later or while offline waits here.\nMerle has to be open to send it.")
            }
            Self::Sent => Some("A copy of every letter you send is kept here."),
            Self::Drafts => Some("Close a letter before sending it and it waits here."),
            Self::Archive => Some("Archive a letter to keep it here."),
            Self::Junk => Some("Mail that looks like junk lands here\nfor you to check."),
            Self::Trash => Some("Deleted mail lands here.\nYou can still move it back."),
            Self::Own(_) | Self::Category(_) => None,
            Self::Unfetched => Some("Merle has to reach the server\nto show what is in here."),
            Self::NoFolders => Some("They appear once Merle reaches the server."),
            Self::Contacts => {
                Some("Add a sender from their letter, or import\nthe contacts you have from a file.")
            }
        }
    }

    fn etching(&self) -> Option<Etching> {
        match self {
            Self::Inbox { .. } => Some(Etching::Birds),
            Self::Snoozed | Self::Scheduled => Some(Etching::ClockTower),
            Self::Sent => Some(Etching::Arch),
            Self::Drafts => Some(Etching::Tracery),
            Self::Archive | Self::Contacts => Some(Etching::Towers),
            Self::Junk => Some(Etching::Stryge),
            Self::Trash => Some(Etching::Smoke),
            Self::Own(_) | Self::Category(_) | Self::Unfetched | Self::NoFolders => None,
        }
    }
}

/// A folder with no mail, over the pane it is given: the headline, a `mute` line and the etching.
/// The words are the element `quiet`, labelled with the headline.
#[derive(IntoElement)]
pub(crate) struct QuietPage {
    quiet: Quiet,
    layout: QuietLayout,
    arrives: bool,
    actions: Vec<Button>,
}

impl QuietPage {
    pub(crate) fn new(quiet: Quiet, layout: QuietLayout) -> Self {
        Self {
            quiet,
            layout,
            arrives: false,
            actions: Vec::new(),
        }
    }

    /// Fades the etching in: the last letter has just left.
    pub(crate) fn arrives(mut self, arrives: bool) -> Self {
        self.arrives = arrives;
        self
    }

    /// What the user can do about it, under the line.
    pub(crate) fn actions(mut self, actions: impl IntoIterator<Item = Button>) -> Self {
        self.actions.extend(actions);
        self
    }
}

impl RenderOnce for QuietPage {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (layout, headline) = (self.layout, self.quiet.headline());
        let words = v_flex()
            .id("quiet")
            .test_support()
            .aria_label(headline.clone())
            .absolute()
            .left(layout.words.x)
            .right(layout.words.x)
            .top(layout.words.y)
            .gap(theme.spacing_tokens().sm)
            .child(div().text_role(TextRole::ViewTitle).truncate().child(headline))
            .children(self.quiet.line().map(|line| {
                div()
                    .max_w(theme::quiet_line_width())
                    .text_role(TextRole::List)
                    .text_color(theme.muted_foreground)
                    .child(line)
            }))
            .when(!self.actions.is_empty(), |words| {
                words.child(
                    h_flex()
                        .pt(theme.spacing_tokens().sm)
                        .gap(theme.spacing_tokens().sm)
                        .children(self.actions),
                )
            });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .children(self.quiet.etching().map(|etching| EtchingArt {
                etching,
                layout,
                arrives: self.arrives,
            }))
            .child(words)
    }
}

/// An etching in the theme's `cta`, around the point `layout` gives.
#[derive(IntoElement)]
struct EtchingArt {
    etching: Etching,
    layout: QuietLayout,
    arrives: bool,
}

impl RenderOnce for EtchingArt {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let print = Print {
            tint: theme::etching_tint(cx.theme()),
            size: None,
        };
        let image = printed(self.etching, print, window, cx);
        let width = theme::etching_width(self.etching) * self.layout.art_scale;
        let centre = self.layout.art;
        div().children(image.map(|image| {
            // As wide as the etching and centred on its point, so the contained picture is too.
            let picture = img(image)
                .absolute()
                .top_0()
                .right(centre.x - width / 2.)
                .w(width)
                .h(centre.y * 2.)
                .object_fit(ObjectFit::Contain);
            match self.arrives {
                true => picture
                    .with_animation(
                        "etching-arrives",
                        Animation::new(theme::etching_fade()).with_easing(ease_out_quint()),
                        gpui_kit::Styled::opacity,
                    )
                    .into_any_element(),
                false => picture.into_any_element(),
            }
        }))
    }
}

/// What an etching is drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Print {
    pub tint: Hsla,
    /// How large to scale it, or as its file has it. The renderer skips lines when it shrinks one.
    pub size: Option<Size<DevicePixels>>,
}

/// `etching` as `print`, once it is decoded; drawn anew then. It goes with the element that asks.
pub(crate) fn printed(
    etching: Etching,
    print: Print,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let id = SharedString::from(format!("etching/{etching:?}"));
    let art = window.use_keyed_state(id, cx, |_, cx| Art::new(cx));
    art.update(cx, |art, cx| {
        art.draw((etching, print), |(etching, print)| decode(etching, print), cx);
        art.image()
    })
}

/// A picture on screen, decoded as `P` says while it is drawn and dropped with this.
pub(crate) struct Art<P> {
    shown: Option<(P, Arc<RenderImage>)>,
    loading: Option<(P, Task<()>)>,
    _release: Subscription,
}

impl<P: Copy + PartialEq + Debug + Send + 'static> Art<P> {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            shown: None,
            loading: None,
            _release: cx.on_release(|this, cx| {
                if let Some((_, image)) = this.shown.take() {
                    cx.drop_image(image, None);
                }
            }),
        }
    }

    pub(crate) fn image(&self) -> Option<Arc<RenderImage>> {
        self.shown.as_ref().map(|(_, image)| image.clone())
    }

    pub(crate) fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Decodes the picture as `print` unless it is here or on its way. The one in the last theme's
    /// colours stays up until then.
    pub(crate) fn draw(
        &mut self,
        print: P,
        decode: impl FnOnce(P) -> Option<Arc<RenderImage>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let latest = self.loading.as_ref().map(|(print, _)| *print);
        if latest.or(self.shown.as_ref().map(|(print, _)| *print)) == Some(print) {
            return;
        }
        let decoding = cx.background_spawn(async move { decode(print) });
        let task = cx.spawn(async move |this, cx| {
            let image = decoding.await;
            this.update(cx, |this, cx| {
                this.loading = None;
                let Some(image) = image else {
                    log::warn!("the picture {print:?} doesn't decode");
                    return;
                };
                if let Some((_, old)) = this.shown.replace((print, image)) {
                    cx.drop_image(old, None);
                }
                cx.notify();
            })
            .ok();
        });
        self.loading = Some((print, task));
    }
}

/// `etching` as `print`, as see-through as its paper is bare.
fn decode(etching: Etching, print: Print) -> Option<Arc<RenderImage>> {
    let mut ink = image::load_from_memory_with_format(etching.webp(), ImageFormat::WebP).ok()?;
    if let Some(size) = print.size {
        let (width, height) = (size.width.0.try_into().ok()?, size.height.0.try_into().ok()?);
        ink = ink.resize_exact(width, height, FilterType::Lanczos3);
    }
    let ink = ink.into_luma8();
    let tint = gpui_kit::Rgba::from(print.tint);
    let [red, green, blue] = [tint.r, tint.g, tint.b].map(channel);
    let tinted = RgbaImage::from_fn(ink.width(), ink.height(), |x, y| {
        let dark = ink.get_pixel(x, y).0[0];
        let alpha = match dark < BARE_PAPER {
            true => 0,
            false => channel(f32::from(dark) / f32::from(u8::MAX) * tint.a),
        };
        Rgba([red, green, blue, alpha])
    });
    Some(crate::attachments::render_image(tinted))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // guard: held between 0 and 255
fn channel(value: f32) -> u8 {
    (value.clamp(0., 1.) * f32::from(u8::MAX)).round() as u8
}

/// Under the list header, in place of its rows: nothing on this computer matches the search.
/// `line` says where the server's own search stands, and `asked` why it can't be asked again.
#[derive(IntoElement)]
pub(crate) struct NoMatch {
    query: String,
    line: &'static str,
    asked: Option<&'static str>,
    clear: Button,
}

impl NoMatch {
    pub(crate) fn new(
        query: &str,
        line: &'static str,
        asked: Option<&'static str>,
        on_clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            query: query.to_owned(),
            line,
            asked,
            clear: Button::new("clear-search")
                .ghost()
                .label("Clear")
                .on_click(on_clear),
        }
    }
}

impl RenderOnce for NoMatch {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let headline = SharedString::from(format!("Nothing for \u{201c}{}\u{201d}", self.query));
        let search = Button::new("search-on-server")
            .outline()
            .h(theme::control_height())
            .label("Search on server")
            .hint(
                Hint::new(self.asked.unwrap_or("Search on server"))
                    .key(&SearchOnServer, WINDOW_KEY_CONTEXT)
                    .beside_label(self.asked.is_none()),
                cx,
            )
            .disabled(self.asked.is_some())
            .on_click(|_, window, cx| window.dispatch_action(Box::new(SearchOnServer), cx));
        v_flex()
            .id("no-match")
            .test_support()
            .aria_label(headline.clone())
            .pl(theme::list_text_inset())
            .pr(space.md)
            .py(space.xs)
            .gap(space.xs)
            .child(div().text_role(TextRole::Label).line_clamp(3).child(headline))
            .child(
                div()
                    .id("server-search-status")
                    .test_support()
                    .aria_label(self.line)
                    .text_role(TextRole::Chrome)
                    .text_color(theme.muted_foreground)
                    .child(self.line),
            )
            .child(
                h_flex()
                    .mt(space.md)
                    .gap(space.xs)
                    .child(search)
                    .child(self.clear.h(theme::control_height())),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::size;

    use super::*;

    #[test]
    fn a_servers_outbox_is_a_folder_like_any_other() {
        let outbox = Quiet::mailbox("Outbox", None, false);
        assert_eq!(outbox.headline(), "Nothing in Outbox.");
        assert_eq!((outbox.line(), outbox.etching()), (None, None));
    }

    #[test]
    fn empty_pages_name_the_action_and_not_its_key() {
        assert_eq!(
            [Quiet::Snoozed.line(), Quiet::Archive.line()],
            [
                Some("Snooze a letter and it waits here until its time."),
                Some("Archive a letter to keep it here.")
            ]
        );
    }

    #[test]
    fn the_junk_folder_merle_makes_is_junk_before_the_server_gives_it_the_role() {
        assert_eq!(Quiet::mailbox("Junk", None, false), Quiet::Junk);
    }

    #[test]
    fn an_empty_inbox_points_to_archive_only_when_it_holds_mail() {
        let line = |kept| Quiet::mailbox("INBOX", Some(MailboxRole::Inbox), kept).line();
        assert_eq!(
            (line(true), line(false)),
            (Some("What you kept is in Archive."), None)
        );
    }

    #[test]
    fn every_etching_decodes_in_its_tint_and_size_with_its_paper_clear() {
        let tint = Hsla::from(gpui_kit::Rgba {
            r: 1.,
            g: 0.,
            b: 0.,
            a: 0.5,
        });
        for etching in [
            Etching::Birds,
            Etching::ClockTower,
            Etching::Arch,
            Etching::Tracery,
            Etching::Towers,
            Etching::Stryge,
            Etching::Smoke,
            Etching::Bridge,
        ] {
            let size = size(DevicePixels(340), DevicePixels(272));
            let print = Print {
                tint,
                size: Some(size),
            };
            let image = decode(etching, print).expect("a WebP");
            assert_eq!(image.size(0), size, "{etching:?}");
            let pixels: Vec<&[u8]> = image.as_bytes(0).expect("a frame").chunks(4).collect();
            let darkest = pixels.iter().map(|pixel| pixel[3]).max();
            assert!(
                pixels.iter().all(|pixel| pixel[..3] == [0, 0, 255]),
                "{etching:?}: BGRA"
            );
            assert!(
                pixels.iter().any(|pixel| pixel[3] == 0),
                "{etching:?}: clear paper"
            );
            assert!(
                darkest > Some(100) && darkest <= Some(128),
                "{etching:?}: {darkest:?}"
            );
        }
    }
}
