//! Templates: texts the user keeps to put in the messages they write.

use mail_store::Template;

use crate::filing::cannot;
use crate::{DraftFields, MailError, MailStore, RichText};

/// A text kept to put in messages.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MessageTemplate {
    /// None for one that isn't kept yet.
    pub id: Option<u64>,
    pub name: String,
    /// Empty for none.
    pub subject: String,
    pub body: RichText,
}

#[uniffi::export]
impl MailStore {
    /// Every template, by name.
    pub fn templates(&self) -> Result<Vec<MessageTemplate>, MailError> {
        let kept = self.lock().templates()?.into_iter();
        let template = |(id, template): (u64, Template)| MessageTemplate {
            id: Some(id),
            name: template.name,
            subject: template.subject,
            body: RichText::read(template.text, &template.html),
        };
        Ok(kept.map(template).collect())
    }

    /// Keeps `template` in place of the one with its id, or as a new one, and gives its id.
    pub fn save_template(&self, template: MessageTemplate) -> Result<u64, MailError> {
        let kept = Template {
            name: template.name.trim().to_owned(),
            subject: template.subject.trim().to_owned(),
            html: template.body.html(),
            text: template.body.text,
        };
        if kept.name.is_empty() {
            return Err(cannot("A template needs a name."));
        }
        if kept.text.trim().is_empty() {
            return Err(cannot("Write what the template puts in a message."));
        }
        let saved = self.lock().save_template(template.id, &kept)?;
        saved.ok_or_else(|| cannot("That template was deleted."))
    }

    pub fn delete_template(&self, template: u64) -> Result<(), MailError> {
        Ok(self.lock().delete_template(template)?)
    }
}

/// `fields` of a message being written with the text of `template` in it at `at`, where the cursor is, counted as in
/// [`Mark`](crate::Mark). The template's subject is taken only when the message has none. The app shows this and
/// hands it to [`Writing::change`](crate::Writing::change).
#[uniffi::export]
pub fn put_template(template: MessageTemplate, fields: DraftFields, at: u32) -> DraftFields {
    let subject = match fields.subject.trim().is_empty() {
        true => template.subject,
        false => fields.subject,
    };
    let mut body = fields.body;
    body.insert(template.body, at);
    DraftFields {
        subject,
        body,
        ..fields
    }
}
