//! What the owner approves of an agent's send on a server (docs/SECURITY-SERVER.md, AGENT-4): the message as it goes
//! out, and a digest of all of it that the approval is bound to.

use engine::{Address, InlineImage, LocalDraft};
use mail_mime::{Draft, NewAttachment, document_to_html};
use mail_store::{SendDigest, Store};

use crate::outbox::build_draft;

/// `draft`, which `store` keeps, as it goes out.
pub fn built(store: &Store, draft: &LocalDraft) -> Result<Draft, String> {
    let identities = store
        .identities(draft.account)
        .map_err(|error| error.to_string())?;
    build_draft(&identities, draft, Some(store)).map_err(|error| error.to_string())
}

/// A digest of everything that is sent of `built`, made from `draft`: from which account, to whom, and each part of
/// the message. Its date and its Message-ID are new with each building and are left out.
pub fn digest(built: &Draft, draft: &LocalDraft) -> SendDigest {
    let Draft {
        from,
        to,
        cc,
        subject,
        text,
        signature,
        quoted,
        in_reply_to,
        references,
        reply_to,
        attachments,
        rich,
        quoted_html,
        written_html,
        inline,
    } = built;
    let mut fields = Fields(blake3::Hasher::new());
    fields.add(b"merle send 1");
    fields.add(&draft.account.0.to_le_bytes());
    fields.add(&[u8::from(draft.sign), u8::from(draft.encrypt), u8::from(*rich)]);
    fields.people(std::slice::from_ref(from));
    for people in [to, cc, &draft.bcc] {
        fields.people(people);
    }
    fields.people(reply_to.as_slice());
    for text in [
        subject,
        text.as_str(),
        signature,
        quoted,
        quoted_html,
        written_html,
    ] {
        fields.add(text.as_bytes());
    }
    fields.texts(in_reply_to.as_slice());
    fields.texts(references);
    fields.count(attachments.len());
    for NewAttachment {
        name,
        content_type,
        data,
    } in attachments
    {
        fields.add(name.as_bytes());
        fields.add(content_type.as_bytes());
        fields.add(data);
    }
    fields.count(inline.len());
    for InlineImage {
        content_id,
        name,
        content_type,
        data,
    } in inline
    {
        for text in [content_id, name, content_type] {
            fields.add(text.as_bytes());
        }
        fields.add(data);
    }
    if text.is_formatted() {
        fields.add(document_to_html(text).as_bytes());
    }
    *fields.0.finalize().as_bytes()
}

/// Hashes fields each with its length, so that no two messages run together to the same bytes.
struct Fields(blake3::Hasher);

impl Fields {
    fn count(&mut self, count: usize) {
        self.0
            .update(&u64::try_from(count).unwrap_or(u64::MAX).to_le_bytes());
    }

    fn add(&mut self, field: &[u8]) {
        self.count(field.len());
        self.0.update(field);
    }

    fn texts(&mut self, texts: &[String]) {
        self.count(texts.len());
        for text in texts {
            self.add(text.as_bytes());
        }
    }

    fn people(&mut self, people: &[Address]) {
        self.count(people.len());
        for Address { name, email } in people {
            self.texts(name.as_slice());
            self.add(email.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use engine::document::Style;
    use engine::{AccountId, Identities, Identity};

    use super::*;

    fn person(email: &str) -> Address {
        Address {
            name: None,
            email: email.into(),
        }
    }

    fn message() -> (LocalDraft, Vec<NewAttachment>, Identities) {
        let draft = LocalDraft {
            to: vec![person("bob@example.com")],
            subject: "Lunch".into(),
            text: mail_mime::markdown_to_document("Noon ![](cid:map@x)"),
            inline: vec![InlineImage {
                content_id: "map@x".into(),
                name: "map.png".into(),
                content_type: "image/png".into(),
                data: vec![1, 2, 3].into(),
            }],
            ..LocalDraft::new(1, AccountId(1), person("ada@example.com"))
        };
        let file = NewAttachment {
            name: "menu.pdf".into(),
            content_type: "application/pdf".into(),
            data: vec![4, 5, 6],
        };
        let identity = Identity {
            name: None,
            email: "ada@example.com".into(),
            reply_to: None,
            signature: "Ada".into(),
        };
        (draft, vec![file], Identities::new(identity))
    }

    type Change = fn(&mut LocalDraft, &mut Vec<NewAttachment>, &mut Identities);

    fn digest_after(change: Change) -> SendDigest {
        let (mut draft, mut files, mut identities) = message();
        change(&mut draft, &mut files, &mut identities);
        digest(&Draft::from_local(&draft, &identities, files), &draft)
    }

    #[test]
    fn the_digest_covers_everything_that_is_sent() {
        let changes: [Change; 25] = [
            |_, _, _| {},
            |draft, _, _| draft.account = AccountId(2),
            |draft, _, _| draft.from.name = Some("Ada".into()),
            |draft, _, _| draft.to.push(person("eve@example.com")),
            |draft, _, _| draft.cc = std::mem::take(&mut draft.to),
            |draft, _, _| draft.bcc.push(person("eve@example.com")),
            |draft, _, _| draft.cc.push(person("eve@example.com")),
            |draft, _, _| draft.subject = "Lunch!".into(),
            |draft, _, _| draft.text = "Noon".into(),
            |draft, _, _| draft.text.toggle_style(&(0..4), Style::Bold),
            |draft, _, _| draft.quoted = "> quoted".into(),
            |draft, _, _| draft.quoted_html = "<p>quoted</p>".into(),
            |draft, _, _| draft.written_html = "<p>written</p>".into(),
            |draft, _, _| draft.plain = true,
            |draft, _, _| draft.sign = true,
            |draft, _, _| draft.encrypt = true,
            |draft, _, _| draft.in_reply_to = Some("1@example.com".into()),
            |draft, _, _| draft.references = vec!["1@example.com".into()],
            |draft, _, _| draft.inline[0].data = vec![1, 2, 4].into(),
            |_, files, _| files[0].data[0] = 5,
            |_, files, _| files[0].name = "menu.exe".into(),
            |_, files, _| files[0].content_type = "text/html".into(),
            |_, files, _| files.clear(),
            |draft, _, _| draft.inline[0].content_type = "image/gif".into(),
            |_, _, identities| {
                let mut identity = identities.default_identity();
                identity.signature = "Eve".into();
                *identities = Identities::new(identity);
            },
        ];
        let mut digests: Vec<SendDigest> = changes.into_iter().map(digest_after).collect();
        digests.sort_unstable();
        digests.dedup();
        assert_eq!(digests.len(), 25);
    }

    #[test]
    fn building_the_same_message_again_gives_the_same_digest() {
        assert_eq!(
            digest_after(|_, _, _| {}),
            digest_after(|draft, _, _| draft.id = 9)
        );
    }
}
