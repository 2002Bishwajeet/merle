use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, SharedString,
    Styled as _, TestSupportExt as _, Window, div, prelude::FluentBuilder as _,
};
use mail_mime::ProtectedPart;

use crate::theme::{StyledText as _, TextRole};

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
    Undecided(SharedString, &'static str),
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
    /// The message has attachments its protection doesn't cover, beside an inline PGP block.
    pub unprotected_attachments: bool,
    /// The signature covers the Subject, through protected headers (RFC 9788) that match it.
    pub subject_signed: bool,
    /// A signed or encrypted part inside a message that isn't protected as a whole.
    pub protected_part: Option<ProtectedPart>,
    pub remote_content_blocked: bool,
}

impl Trust {
    /// The plain-language trust line: "Encrypted · Signed by Alice ✓".
    pub fn summary(&self) -> SharedString {
        if let Some(reason) = &self.undecryptable {
            return format!("Encrypted · Can't decrypt: {reason}").into();
        }
        let encryption = if self.encrypted {
            "Encrypted"
        } else {
            "Not encrypted"
        };
        let signature = match &self.signature {
            Signature::None => "Not signed".to_owned(),
            Signature::Verified(signer) => format!("Signed by {signer} \u{2713}"),
            Signature::Accepted(signer) => format!("Signed by {signer}, key accepted but not verified"),
            Signature::Undecided(signer, origin) => {
                format!("Signed by {signer}, key not accepted ({origin})")
            }
            Signature::Rejected(signer) => format!("Signed by {signer} with a key you rejected"),
            Signature::UnknownKey(address) => format!("Signed, unverified: no key for {address}"),
            Signature::OtherSigner(address) => {
                format!("Unverified: signed by {address}, not the sender")
            }
            Signature::Bad => "Signature failed: it doesn't match the message".to_owned(),
            Signature::Unverified(signer, reason) => format!("Signed by {signer}, unverified: {reason}"),
        };
        let subject = if self.subject_signed || matches!(self.signature, Signature::None | Signature::Bad) {
            ""
        } else {
            " · Subject not signed"
        };
        let attachments = if self.unprotected_attachments {
            " · Attachments not protected"
        } else {
            ""
        };
        let part = match self.protected_part {
            None => "",
            Some(ProtectedPart::Signed) => " · Contains a signed part, not checked",
            Some(ProtectedPart::Encrypted) => " · Contains an encrypted part, not opened",
        };
        format!("{encryption} · {signature}{subject}{attachments}{part}").into()
    }

    /// Whether the line warns: the signature failed or the message can't be read.
    fn alarming(&self) -> bool {
        matches!(self.signature, Signature::Bad | Signature::Rejected(_)) || self.undecryptable.is_some()
    }

    fn icon(&self) -> IconName {
        match (&self.signature, self.encrypted) {
            _ if self.alarming() => IconName::ShieldAlert,
            (_, true) => IconName::Lock,
            (Signature::Verified(_) | Signature::Accepted(_), false) => IconName::ShieldCheck,
            (
                Signature::Undecided(..)
                | Signature::UnknownKey(_)
                | Signature::OtherSigner(_)
                | Signature::Unverified(..),
                false,
            ) => IconName::ShieldQuestionMark,
            (Signature::None | Signature::Bad | Signature::Rejected(_), false) => IconName::LockOpen,
        }
    }
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The top of the reader: subject, sender and date, the trust line, and the blocked-content bar.
#[derive(IntoElement)]
pub struct ReaderHeader {
    subject: SharedString,
    sender: SharedString,
    date: SharedString,
    /// `None` until the message is read, so no line claims what isn't known yet.
    trust: Option<Trust>,
    on_load_remote_content: Option<ClickHandler>,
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
            date: date.into(),
            trust: None,
            on_load_remote_content: None,
        }
    }

    pub fn trust(mut self, trust: Trust) -> Self {
        self.trust = Some(trust);
        self
    }

    /// Shows a Load button on the blocked-content bar.
    pub fn on_load_remote_content(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_load_remote_content = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for ReaderHeader {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let space = theme.spacing_tokens();
        let shown = self.trust.is_some();
        let trust = self.trust.unwrap_or_default();
        let trust_color = if trust.alarming() {
            theme.danger
        } else {
            theme.muted_foreground
        };
        let blocked = trust.remote_content_blocked;

        v_flex()
            .gap(space.md)
            .child(
                v_flex()
                    .gap(space.xs)
                    .child(div().text_role(TextRole::Subject).child(self.subject))
                    .child(
                        h_flex()
                            .gap(space.sm)
                            .text_role(TextRole::Chrome)
                            .child(div().min_w_0().truncate().child(self.sender))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .tabular_figures()
                                    .text_color(theme.muted_foreground)
                                    .child(self.date),
                            ),
                    )
                    .when(shown, |header| {
                        header.child(
                            h_flex()
                                .id("trust-line")
                                .test_support()
                                .items_start()
                                .gap(space.xs)
                                .text_role(TextRole::Chrome)
                                .text_color(trust_color)
                                .child(
                                    h_flex()
                                        .h(TextRole::Chrome.line_height())
                                        .flex_shrink_0()
                                        .child(Icon::new(trust.icon()).small()),
                                )
                                .child(div().flex_1().min_w_0().child(trust.summary())),
                        )
                    }),
            )
            .when(blocked, |header| {
                header.child(
                    h_flex()
                        .gap(space.sm)
                        .px(space.md)
                        .py(space.xs)
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .text_role(TextRole::Chrome)
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(IconName::ImageOff).small())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child("Remote content blocked to protect your privacy."),
                        )
                        .when_some(self.on_load_remote_content, |bar, handler| {
                            bar.child(
                                Button::new("load-remote-content")
                                    .ghost()
                                    .xsmall()
                                    .label("Load")
                                    .on_click(move |event, window, cx| handler(event, window, cx)),
                            )
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(encrypted: bool, signature: Signature) -> SharedString {
        Trust {
            encrypted,
            signature,
            subject_signed: true,
            ..Trust::default()
        }
        .summary()
    }

    #[test]
    fn the_subject_is_said_not_to_be_signed() {
        let trust = Trust {
            signature: Signature::Verified("Alice".into()),
            ..Trust::default()
        };
        assert_eq!(
            trust.summary(),
            "Not encrypted · Signed by Alice \u{2713} · Subject not signed"
        );
    }

    #[test]
    fn a_signed_subject_is_not_flagged() {
        assert_eq!(
            summary(false, Signature::Verified("Alice".into())),
            "Not encrypted · Signed by Alice \u{2713}"
        );
    }

    #[test]
    fn a_nested_signed_part_is_labelled_on_its_own() {
        let trust = Trust {
            protected_part: Some(ProtectedPart::Signed),
            ..Trust::default()
        };
        assert_eq!(
            (trust.summary(), trust.icon()),
            (
                "Not encrypted · Not signed · Contains a signed part, not checked".into(),
                IconName::LockOpen
            )
        );
    }

    #[test]
    fn a_nested_encrypted_part_is_labelled_on_its_own() {
        let trust = Trust {
            protected_part: Some(ProtectedPart::Encrypted),
            ..Trust::default()
        };
        assert_eq!(
            (trust.summary(), trust.icon()),
            (
                "Not encrypted · Not signed · Contains an encrypted part, not opened".into(),
                IconName::LockOpen
            )
        );
    }

    #[test]
    fn encrypted_and_verified() {
        assert_eq!(
            summary(true, Signature::Verified("Alice".into())),
            "Encrypted · Signed by Alice \u{2713}"
        );
    }

    #[test]
    fn plain_mail_says_it_is_unprotected() {
        assert_eq!(summary(false, Signature::None), "Not encrypted · Not signed");
    }

    #[test]
    fn an_untrusted_certificate_says_why_it_is_unverified() {
        assert_eq!(
            summary(
                true,
                Signature::Unverified("Carol".into(), "the certificate has expired".into())
            ),
            "Encrypted · Signed by Carol, unverified: the certificate has expired"
        );
    }

    #[test]
    fn an_unknown_key_is_named_as_unverified() {
        assert_eq!(
            summary(false, Signature::UnknownKey("bob@example.org".into())),
            "Not encrypted · Signed, unverified: no key for bob@example.org"
        );
    }

    #[test]
    fn a_key_from_an_autocrypt_header_is_named_as_not_accepted() {
        assert_eq!(
            summary(false, Signature::Undecided("Alice".into(), "Autocrypt")),
            "Not encrypted · Signed by Alice, key not accepted (Autocrypt)"
        );
    }

    #[test]
    fn an_accepted_key_is_named_as_not_verified() {
        assert_eq!(
            summary(false, Signature::Accepted("Alice".into())),
            "Not encrypted · Signed by Alice, key accepted but not verified"
        );
    }

    #[test]
    fn a_rejected_key_warns() {
        let trust = Trust {
            signature: Signature::Rejected("Alice".into()),
            subject_signed: true,
            ..Trust::default()
        };
        assert_eq!(
            (trust.summary(), trust.icon()),
            (
                "Not encrypted · Signed by Alice with a key you rejected".into(),
                IconName::ShieldAlert
            )
        );
    }

    #[test]
    fn another_signer_is_named_as_unverified() {
        assert_eq!(
            summary(false, Signature::OtherSigner("eve@example.org".into())),
            "Not encrypted · Unverified: signed by eve@example.org, not the sender"
        );
    }

    #[test]
    fn mail_that_cannot_be_decrypted_says_why() {
        let trust = Trust {
            encrypted: true,
            undecryptable: Some("none of your keys opens it".into()),
            ..Trust::default()
        };
        assert_eq!(
            (trust.summary(), trust.icon()),
            (
                "Encrypted · Can't decrypt: none of your keys opens it".into(),
                IconName::ShieldAlert
            )
        );
    }

    #[test]
    fn attachments_beside_a_signed_block_are_said_to_be_unprotected() {
        let trust = Trust {
            signature: Signature::Verified("Alice".into()),
            unprotected_attachments: true,
            subject_signed: true,
            ..Trust::default()
        };
        assert_eq!(
            trust.summary(),
            "Not encrypted · Signed by Alice \u{2713} · Attachments not protected"
        );
    }

    #[test]
    fn a_bad_signature_is_explained() {
        assert_eq!(
            summary(true, Signature::Bad),
            "Encrypted · Signature failed: it doesn't match the message"
        );
    }

    #[test]
    fn a_bad_signature_outranks_encryption_in_the_glyph() {
        let trust = Trust {
            encrypted: true,
            signature: Signature::Bad,
            ..Trust::default()
        };
        assert_eq!(trust.icon(), IconName::ShieldAlert);
    }

    #[test]
    fn encrypted_mail_shows_a_lock() {
        let trust = Trust {
            encrypted: true,
            ..Trust::default()
        };
        assert_eq!(trust.icon(), IconName::Lock);
    }
}
