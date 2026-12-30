/// Local identifier of a contact in the address book.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContactId(pub u64);

/// What the address book has on someone. A text there is none of is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BookContact {
    pub name: String,
    /// The preferred one first.
    pub emails: Vec<String>,
    pub phone: String,
    pub organisation: String,
    pub notes: String,
}

impl BookContact {
    /// Their name, or else the first there is of their organisation, an address and their phone.
    pub fn called(&self) -> &str {
        let email = self.emails.first().map_or("", String::as_str);
        [self.name.as_str(), &self.organisation, email]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or(&self.phone)
    }
}
