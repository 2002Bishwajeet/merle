use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClickEvent, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use mail_mime::ProtectedPart;

use super::Avatar;
use crate::theme::{self, StyledText as _, TextRole};

/// The state of a message's OpenPGP signature.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Signature {
    #[default]
    None,
    /// Signed by the sender, named here, with the user's own key or one they verified.
    Verified(SharedString),
    /// Signed by the sender, named here, with a key the user accepted without verifying it.
    Accepted(SharedString),
    /// Signed by the sender, named here, with a key the user hasn't decided on, from where the
    /// second names: an Autocrypt header or a lookup online, which anyone could have answered.
    Undecided(SharedString, SharedString),
    /// Signed by the sender, named here, with a key the user rejected.
    Rejected(SharedString),
    /// Signed, but no key is kept for the sender's address, named here, to check it with.
    UnknownKey(SharedString),
    /// Signed with the key of this other address, not the sender's.
    OtherSigner(SharedString),
    /// The signature does not match the message.
    Bad,
    /// Signed by the sender, named here, with an S/MIME certificate that isn't trusted, for the
    /// reason given: expired, revoked, self-signed or from an unknown authority.
    Unverified(SharedString, SharedString),
}

/// What the reader shows about a message's protection (docs/DESIGN.md, "Trust is visible").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trust {
    pub encrypted: bool,
    pub signature: Signature,
    /// Why an encrypted message couldn't be decrypted.
    pub undecryptable: Option<SharedString>,
    /// None of the user's keys opens it, and there is somewhere to get another from.
    pub missing_key: bool,
    /// The message has attachments its protection doesn't cover, beside an inline PGP block.
    pub unprotected_attachments: bool,
    /// The signature covers the Subject, through protected headers (RFC 9788) that match it.
    pub subject_signed: bool,
    /// A signed or encrypted part inside a message that isn't protected as a whole.
    pub protected_part: Option<ProtectedPart>,
}

/// How a trust line reads at a glance: its glyph and colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// A signature that checks out with a key the user verified: an `ok` seal.
    Ok,
    /// Protected, but something about it isn't checked: a warning glyph in `mute`.
    Unchecked,
    /// A signature that failed or was made with a rejected key, or mail that can't be read: in
    /// `error`.
    Failed,
}

/// The line under the sender of encrypted or signed mail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustLine {
    pub text: SharedString,
    pub tone: Tone,
    /// The line offers Review key: the sender's key is kept but the user hasn't verified it.
    pub review_key: bool,
}

impl Trust {
    /// The trust line, or `None` for plain mail, which shows none: a line that is always there
    /// teaches people to ignore it.
    pub fn line(&self) -> Option<TrustLine> {
        let plain = !self.encrypted
            && self.signature == Signature::None
            && self.undecryptable.is_none()
            && self.protected_part.is_none();
        (!plain).then(|| TrustLine {
            text: self.summary(),
            tone: self.tone(),
            review_key: matches!(self.signature, Signature::Accepted(_) | Signature::Undecided(..)),
        })
    }

    /// The plain-language trust line: "Encrypted · Signed by Alice".
    pub fn summary(&self) -> SharedString {
        if let Some(reason) = &self.undecryptable {
            return format!("Encrypted · Can't decrypt: {reason}").into();
        }
        let signature = match &self.signature {
            Signature::None if self.encrypted => Some("Not signed".to_owned()),
            Signature::None => None,
            Signature::Verified(signer) => Some(format!("Signed by {signer}")),
            Signature::Accepted(signer) => Some(format!("Signed by {signer} · Key not verified")),
            Signature::Undecided(signer, origin) => Some(format!(
                "Signed by {signer} · Key not verified, offered by {origin}"
            )),
            Signature::Rejected(signer) => Some(format!("Signed by {signer} with a key you rejected")),
            Signature::UnknownKey(address) => Some(format!("Signed · No key for {address} to check it")),
            Signature::OtherSigner(address) => Some(format!("Signed by {address}, not the sender")),
            Signature::Bad => Some("Signature failed: it doesn't match the message".to_owned()),
            Signature::Unverified(signer, reason) => {
                Some(format!("Signed by {signer} · Not verified: {reason}"))
            }
        };
        let subject = !self.subject_signed && !matches!(self.signature, Signature::None | Signature::Bad);
        let part = match self.protected_part {
            None => None,
            Some(ProtectedPart::Signed) => Some("Contains a signed part, not checked"),
            Some(ProtectedPart::Encrypted) => Some("Contains an encrypted part, not opened"),
        };
        let pieces: Vec<&str> = [
            self.encrypted.then_some("Encrypted"),
            signature.as_deref(),
            subject.then_some("Subject not signed"),
            self.unprotected_attachments
                .then_some("Attachments not protected"),
            part,
        ]
        .into_iter()
        .flatten()
        .collect();
        pieces.join(" · ").into()
    }

    fn tone(&self) -> Tone {
        match &self.signature {
            _ if self.undecryptable.is_some() => Tone::Failed,
            Signature::Bad | Signature::Rejected(_) => Tone::Failed,
            Signature::Verified(_)
                if self.protected_part.is_none() && !self.unprotected_attachments && self.subject_signed =>
            {
                Tone::Ok
            }
            _ => Tone::Unchecked,
        }
    }
}

impl Tone {
    fn icon(self) -> IconName {
        match self {
            Tone::Ok => IconName::BadgeCheck,
            Tone::Unchecked => IconName::TriangleAlert,
            Tone::Failed => IconName::ShieldAlert,
        }
    }

    /// The glyph's colour, and the text's.
    fn colors(self, theme: &Theme) -> (Hsla, Hsla) {
        match self {
            Tone::Ok => (theme.success, theme.success),
            Tone::Unchecked => (theme.muted_foreground, theme.muted_foreground),
            Tone::Failed => (theme.danger, theme.danger),
        }
    }
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The top of the reader (docs/DESIGN.md, "Reader"): the subject with its folder chip, then the
/// sender's avatar, name and address, who it went to, the date, and the trust line of encrypted
/// or signed mail.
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
        let trust_line = line.map(|line| {
            let (glyph, text) = line.tone.colors(theme);
            h_flex()
                .id("trust-line")
                .test_support()
                .items_start()
                .gap(space.xs)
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
                        .child(Icon::new(line.tone.icon()).small()),
                )
                .child(div().min_w_0().child(line.text.clone()).test_text(line.text))
                .when_some(self.on_review_key.filter(|_| line.review_key), |line, handler| {
                    line.child(
                        Button::new("review-key")
                            .ghost()
                            .small()
                            .label("Review key")
                            .on_click(move |event, window, cx| handler(event, window, cx)),
                    )
                })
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
                            .children(trust_line.map(|line| div().pt(space.xs).child(line)))
                            .children(get_key.map(|button| h_flex().pt(space.sm).child(button))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trust(encrypted: bool, signature: Signature) -> Trust {
        Trust {
            encrypted,
            signature,
            subject_signed: true,
            ..Trust::default()
        }
    }

    #[test]
    fn the_trust_line_says_what_is_protected_and_warns_about_what_is_not() {
        assert_eq!(Trust::default().line(), None, "plain mail has no line");
        let alice = || "Alice".into();
        let verified = |encrypted| trust(encrypted, Signature::Verified(alice()));
        let nested = |part| Trust {
            protected_part: Some(part),
            ..Trust::default()
        };
        let cases = [
            (verified(true), "Encrypted · Signed by Alice", Tone::Ok, false),
            (
                trust(true, Signature::None),
                "Encrypted · Not signed",
                Tone::Unchecked,
                false,
            ),
            (
                trust(true, Signature::Bad),
                "Encrypted · Signature failed: it doesn't match the message",
                Tone::Failed,
                false,
            ),
            (
                trust(false, Signature::Rejected(alice())),
                "Signed by Alice with a key you rejected",
                Tone::Failed,
                false,
            ),
            (
                trust(false, Signature::Accepted(alice())),
                "Signed by Alice · Key not verified",
                Tone::Unchecked,
                true,
            ),
            (
                trust(false, Signature::Undecided(alice(), "Autocrypt".into())),
                "Signed by Alice · Key not verified, offered by Autocrypt",
                Tone::Unchecked,
                true,
            ),
            (
                trust(false, Signature::UnknownKey("bob@example.org".into())),
                "Signed · No key for bob@example.org to check it",
                Tone::Unchecked,
                false,
            ),
            (
                trust(false, Signature::OtherSigner("eve@example.org".into())),
                "Signed by eve@example.org, not the sender",
                Tone::Unchecked,
                false,
            ),
            (
                trust(
                    true,
                    Signature::Unverified("Carol".into(), "the certificate has expired".into()),
                ),
                "Encrypted · Signed by Carol · Not verified: the certificate has expired",
                Tone::Unchecked,
                false,
            ),
            (
                Trust {
                    encrypted: true,
                    undecryptable: Some("none of your keys opens it".into()),
                    ..Trust::default()
                },
                "Encrypted · Can't decrypt: none of your keys opens it",
                Tone::Failed,
                false,
            ),
            (
                Trust {
                    subject_signed: false,
                    ..verified(false)
                },
                "Signed by Alice · Subject not signed",
                Tone::Unchecked,
                false,
            ),
            (
                Trust {
                    unprotected_attachments: true,
                    ..verified(false)
                },
                "Signed by Alice · Attachments not protected",
                Tone::Unchecked,
                false,
            ),
            (
                nested(ProtectedPart::Signed),
                "Contains a signed part, not checked",
                Tone::Unchecked,
                false,
            ),
            (
                nested(ProtectedPart::Encrypted),
                "Contains an encrypted part, not opened",
                Tone::Unchecked,
                false,
            ),
        ];
        for (trust, text, tone, review_key) in cases {
            let line = trust.line().expect("a trust line");
            assert_eq!(
                (line.text.as_ref(), line.tone, line.review_key),
                (text, tone, review_key)
            );
        }
    }
}
