use std::rc::Rc;

use engine::trust::{AuthStatus, Tier};
use gpui_kit::assets::IconName;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClickEvent, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
pub use mail_service::trust::{Sender, Signature, Trust};
use mail_service::trust::{Tone, TrustLine};

use super::{Avatar, Hint};
use crate::theme::{self, StyledText as _, TextRole};

fn icon(tone: Tone) -> IconName {
    match tone {
        Tone::Ok => IconName::BadgeCheck,
        Tone::Plain => IconName::Info,
        Tone::Unchecked => IconName::TriangleAlert,
        Tone::Failed => IconName::ShieldAlert,
    }
}

/// The glyph's colour, and the text's.
fn colors(tone: Tone, theme: &Theme) -> (Hsla, Hsla) {
    match tone {
        Tone::Ok => (theme.success, theme.success),
        Tone::Plain | Tone::Unchecked => (theme.muted_foreground, theme.muted_foreground),
        Tone::Failed => (theme.danger, theme.danger),
    }
}

/// The tier of the message, the whole address and the domain that signed for it; or `None` when nobody
/// checked, as a line that is always there teaches people to ignore it. Nor for mail from the user, as what they
/// sent has no signature, unless it is forged.
fn sender_line(sender: &Sender) -> Option<TrustLine> {
    let status = sender.found.status;
    if sender.own && status != AuthStatus::Forged {
        return None;
    }
    let (state, tone) = match (sender.tier, status) {
        (Tier::VerifiedKey, _) => (text!("trust.verified_key"), Tone::Ok),
        (_, AuthStatus::Forged) => (text!("trust.forged"), Tone::Failed),
        (Tier::KnownMismatch, _) => (text!("trust.mismatch"), Tone::Failed),
        (_, AuthStatus::Unchecked) => return None,
        (Tier::KnownAuthenticated, _) => (text!("trust.known"), Tone::Ok),
        (Tier::NewAuthenticated, _) => (text!("trust.new"), Tone::Plain),
        (Tier::NewUnauthenticated, AuthStatus::Pass) => (text!("trust.automatic"), Tone::Plain),
        (Tier::NewUnauthenticated, _) => (text!("trust.not_confirmed"), Tone::Plain),
    };
    let signed_by = match (&sender.found.domain, status) {
        (Some(domain), AuthStatus::Pass) => Some(text!("trust.signed_by", domain = domain)),
        _ => None,
    };
    let pieces: Vec<_> = [state, sender.address.as_str().into()]
        .into_iter()
        .chain(signed_by)
        .collect();
    Some(TrustLine {
        text: pieces.join(" · "),
        tone,
        review_key: false,
    })
}

/// What each check came to, for who looks closer.
fn sender_details(sender: &Sender) -> SharedString {
    let found = &sender.found;
    let of = |name: &Option<String>| name.clone().unwrap_or_default();
    let dkim = match found.status {
        AuthStatus::Pass => text!(
            "trust.dkim_pass",
            domain = of(&found.domain),
            selector = of(&found.selector),
            algorithm = of(&found.algorithm)
        ),
        AuthStatus::Unverified => text!("trust.dkim_unverified"),
        AuthStatus::Forged => text!("trust.dkim_forged"),
        AuthStatus::Unchecked => text!("trust.dkim_unchecked"),
    };
    text!("trust.details", dkim = dkim)
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The top of the reader (docs/DESIGN.md, "Reader"): the subject with its folder chip, then the
/// sender's avatar, name and address, who it went to, the date, and the trust lines: who the sender
/// is, and how encrypted or signed mail is protected.
#[derive(IntoElement)]
pub struct ReaderHeader {
    subject: SharedString,
    sender: SharedString,
    address: SharedString,
    date: SharedString,
    folder: Option<SharedString>,
    recipients: Option<SharedString>,
    /// `None` until the message is read, so no line claims what isn't known yet.
    trust: Option<Trust>,
    controls: Option<AnyElement>,
    avatar: Option<AnyElement>,
    earlier: Option<AnyElement>,
    on_unsubscribe: Option<ClickHandler>,
    on_review_key: Option<ClickHandler>,
    on_get_key: Option<(SharedString, ClickHandler)>,
}

impl ReaderHeader {
    pub fn new(
        subject: impl Into<SharedString>,
        sender: impl Into<SharedString>,
        date: impl Into<SharedString>,
    ) -> Self {
        Self {
            subject: subject.into(),
            sender: sender.into(),
            address: SharedString::default(),
            date: date.into(),
            folder: None,
            recipients: None,
            trust: None,
            controls: None,
            avatar: None,
            earlier: None,
            on_unsubscribe: None,
            on_review_key: None,
            on_get_key: None,
        }
    }

    /// The sender's address, shown in `mute` after the name; it also picks the avatar's tint.
    pub fn address(mut self, address: impl Into<SharedString>) -> Self {
        self.address = address.into();
        self
    }

    /// The mailbox the message is in, as a chip after the subject.
    pub fn folder(mut self, folder: impl Into<SharedString>) -> Self {
        self.folder = Some(folder.into());
        self
    }

    /// Who the message went to, under the sender's name: "to me" or the recipients.
    pub fn recipients(mut self, recipients: impl Into<SharedString>) -> Self {
        self.recipients = Some(recipients.into());
        self
    }

    pub fn trust(mut self, trust: Trust) -> Self {
        self.trust = Some(trust);
        self
    }

    /// Controls at the end of the subject's line, such as the star.
    pub fn controls(mut self, controls: impl IntoElement) -> Self {
        self.controls = Some(controls.into_any_element());
        self
    }

    /// What stands in place of the sender's letter.
    pub(crate) fn avatar(mut self, avatar: impl IntoElement) -> Self {
        self.avatar = Some(avatar.into_any_element());
        self
    }

    /// The thread's earlier messages, between its subject and this message's sender.
    pub fn earlier(mut self, messages: impl IntoElement) -> Self {
        self.earlier = Some(messages.into_any_element());
        self
    }

    /// Shows Unsubscribe as a quiet text button beside the sender.
    pub fn on_unsubscribe(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_unsubscribe = Some(Rc::new(handler));
        self
    }

    /// Runs when the user picks Review key on a trust line whose key isn't verified.
    pub fn on_review_key(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_review_key = Some(Rc::new(handler));
        self
    }

    /// Runs when the user picks `label`, under the trust line of mail whose key is missing.
    pub fn on_get_key(
        mut self,
        label: impl Into<SharedString>,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_get_key = Some((label.into(), Rc::new(handler)));
        self
    }
}

impl RenderOnce for ReaderHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme::spacing(window, cx);
        let line = self.trust.as_ref().and_then(Trust::line);
        let sender_line = self.trust.as_ref().and_then(|trust| {
            let sender = trust.sender.as_ref()?;
            let (line, details) = (self::sender_line(sender)?, sender_details(sender));
            Some(
                trust_line("sender-line", &line, theme)
                    .test_support()
                    .aria_label(format!("{}. {details}", line.text))
                    .tooltip(Hint::new(details).view()),
            )
        });
        let subject = h_flex()
            .items_start()
            .gap(space.md)
            .child(
                h_flex()
                    .flex_1()
                    .min_w(theme::reader_wrap_width())
                    .flex_wrap()
                    .gap_x(space.sm)
                    .child(
                        div()
                            .id("reader-subject")
                            .test_support()
                            .min_w_0()
                            .text_role(TextRole::Subject)
                            .child(self.subject),
                    )
                    .when_some(self.folder, |line, folder| {
                        line.child(
                            h_flex().h(TextRole::Subject.line_height()).child(
                                h_flex()
                                    .id("folder-chip")
                                    .test_support()
                                    .h(theme::chip_height())
                                    .px(space.sm)
                                    .rounded(theme::chip_radius())
                                    .bg(theme.secondary)
                                    .text_role(TextRole::Chip)
                                    .text_color(theme.foreground)
                                    .child(folder),
                            ),
                        )
                    }),
            )
            .children(self.controls);
        let sender = h_flex()
            .min_w_0()
            .gap(space.sm)
            .text_role(TextRole::List)
            .child(
                div()
                    .id("reader-sender")
                    .test_support()
                    .flex_shrink_0()
                    .max_w(theme::reader_sender_max_width())
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.sender.clone()),
            )
            .when(!self.address.is_empty(), |line| {
                line.child(
                    div()
                        .id("reader-address")
                        .test_support()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(self.address.clone()),
                )
            })
            .when_some(self.on_unsubscribe, |line, handler| {
                line.child(
                    Button::new("unsubscribe")
                        .text()
                        .text_color(theme.muted_foreground)
                        .label("Unsubscribe")
                        .on_click(move |event, window, cx| handler(event, window, cx)),
                )
            });
        let closed = self.trust.as_ref().is_some_and(|trust| trust.missing_key);
        let get_key = self.on_get_key.filter(|_| closed).map(|(label, handler)| {
            Button::new("get-key")
                .outline()
                .small()
                .label(label)
                .on_click(move |event, window, cx| handler(event, window, cx))
        });
        let protection_line = line.map(|line| {
            trust_line("trust-line", &line, theme).test_support().when_some(
                self.on_review_key.filter(|_| line.review_key),
                |line, handler| {
                    line.child(
                        Button::new("review-key")
                            .ghost()
                            .small()
                            .label("Review key")
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    )
                },
            )
        });
        let date = div()
            .id("reader-date")
            .test_support()
            .flex_shrink_0()
            .h(TextRole::List.line_height())
            .text_role(TextRole::Meta)
            .text_color(theme.muted_foreground)
            .child(self.date);
        v_flex()
            .gap(space.lg)
            .child(subject)
            .children(self.earlier)
            .child(
                h_flex()
                    .items_start()
                    .gap(space.md)
                    .child(self.avatar.unwrap_or_else(|| {
                        Avatar::of_sender(&self.sender, &self.address)
                            .diameter(theme::reader_avatar_size())
                            .into_any_element()
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .items_start()
                                    .justify_between()
                                    .gap(space.md)
                                    .child(sender)
                                    .child(date),
                            )
                            .when_some(self.recipients, |column, recipients| {
                                column.child(
                                    div()
                                        .id("reader-recipients")
                                        .test_support()
                                        .truncate()
                                        .text_role(TextRole::Chrome)
                                        .text_color(theme.muted_foreground)
                                        .child(recipients),
                                )
                            })
                            .children(sender_line.map(|line| div().pt(space.xs).child(line)))
                            .children(protection_line.map(|line| div().pt(space.xs).child(line)))
                            .children(get_key.map(|button| h_flex().pt(space.sm).child(button))),
                    ),
            )
    }
}

fn trust_line(id: &'static str, line: &TrustLine, theme: &Theme) -> Stateful<Div> {
    let (glyph, text) = colors(line.tone, theme);
    h_flex()
        .id(id)
        .items_start()
        .gap(theme.spacing_tokens().xs)
        .text_role(TextRole::Chrome)
        .when(line.tone == Tone::Failed, |line| {
            line.font_weight(FontWeight::MEDIUM)
        })
        .text_color(text)
        .child(
            h_flex()
                .h(TextRole::Chrome.line_height())
                .flex_shrink_0()
                .text_color(glyph)
                .child(Icon::new(icon(line.tone)).small()),
        )
        .child(
            div()
                .min_w_0()
                .child(line.text.clone())
                .test_text(line.text.clone()),
        )
}

#[cfg(test)]
mod tests {
    use engine::trust::Authentication;

    use super::*;

    const ALICE: &str = "alice@example.org";

    fn sender(tier: Tier, status: AuthStatus) -> Sender {
        Sender {
            address: ALICE.into(),
            own: false,
            tier,
            found: Authentication {
                domain: Some("example.org".into()),
                selector: Some("one".into()),
                algorithm: Some("rsa-sha256".into()),
                ..Authentication::of(status)
            },
        }
    }

    #[test]
    fn the_trust_line_shows_the_tier_the_address_and_the_domain() {
        use AuthStatus::{Pass, Unchecked, Unverified};
        let known = Some((
            "Known sender · alice@example.org · Signed by example.org",
            Tone::Ok,
        ));
        let new = "Domain confirmed · alice@example.org · Signed by example.org";
        let automatic = "Sent automatically · alice@example.org · Signed by example.org";
        let table = [
            (
                Tier::VerifiedKey,
                Unchecked,
                Some(("Verified key · alice@example.org", Tone::Ok)),
            ),
            (Tier::KnownAuthenticated, Pass, known),
            (Tier::NewAuthenticated, Pass, Some((new, Tone::Plain))),
            (Tier::NewUnauthenticated, Pass, Some((automatic, Tone::Plain))),
            (
                Tier::NewUnauthenticated,
                Unverified,
                Some(("Domain not confirmed · alice@example.org", Tone::Plain)),
            ),
            (Tier::NewUnauthenticated, Unchecked, None),
        ];
        for (tier, status, expected) in table {
            let line = sender_line(&sender(tier, status));
            let shown = line.as_ref().map(|line| (line.text.as_str(), line.tone));
            assert_eq!(shown, expected, "{tier:?} {status:?}");
        }
    }

    #[test]
    fn a_known_sender_who_does_not_match_is_red() {
        use AuthStatus::{Forged, Pass, Unchecked, Unverified};
        for (tier, status, says) in [
            (
                Tier::KnownMismatch,
                Pass,
                "Not as you know this sender · alice@example.org · Signed by example.org",
            ),
            (
                Tier::KnownMismatch,
                Unverified,
                "Not as you know this sender · alice@example.org",
            ),
            (
                Tier::KnownMismatch,
                Unchecked,
                "Not as you know this sender · alice@example.org",
            ),
            (Tier::KnownMismatch, Forged, "Probably forged · alice@example.org"),
            (
                Tier::NewUnauthenticated,
                Forged,
                "Probably forged · alice@example.org",
            ),
        ] {
            let line = sender_line(&sender(tier, status)).unwrap();
            assert_eq!((line.text.as_str(), line.tone), (says, Tone::Failed));
        }
    }

    #[test]
    fn mail_from_the_user_has_no_line_unless_it_is_forged() {
        use AuthStatus::{Forged, Pass, Unchecked, Unverified};
        let line = |status| {
            let sender = Sender {
                own: true,
                ..sender(Tier::NewUnauthenticated, status)
            };
            Some(sender_line(&sender)?.text)
        };
        assert_eq!([Unchecked, Unverified, Pass].map(line), [None, None, None]);
        assert_eq!(line(Forged).unwrap(), "Probably forged · alice@example.org");
    }

    #[test]
    fn spf_is_said_to_be_unchecked_and_never_to_fail() {
        use AuthStatus::{Forged, Pass, Unchecked, Unverified};
        for status in [Unchecked, Unverified, Forged, Pass] {
            let details = sender_details(&sender(Tier::NewUnauthenticated, status));
            assert!(details.ends_with("SPF: not checked locally"), "{details}");
        }
        let passed = sender_details(&sender(Tier::KnownAuthenticated, Pass));
        assert_eq!(
            passed,
            "DKIM: signed by example.org (one, rsa-sha256) · SPF: not checked locally"
        );
    }
}
