//! vCard 3.0 and 4.0 (RFC 2426, RFC 6350): what Merle shows of a card, and edits that change only that.
//!
//! An edit works line by line on the card as it was read, so what Merle doesn't show (more phones, photos,
//! birthdays, fields of other apps) stays as it was written.
//!
//! Adapted from Overlook's `crates/overlook-provider/src/caldav/vcard.rs` (MIT), see THIRD_PARTY_NOTICES.md.

use std::borrow::Cow;

use engine::{BookContact, one_line};

use crate::invitation::{Property, escaped, folded, unescaped};

/// The most bytes read of one card.
pub const MAX_CARD_BYTES: usize = 4 << 20;

/// The cards in the text of a `.vcf` file.
pub fn cards(file: &str) -> Vec<&str> {
    let mut cards = Vec::new();
    let mut begun = None;
    let mut at = 0;
    for line in file.split_inclusive('\n') {
        let end = at + line.len();
        let word = line.trim().trim_start_matches('\u{feff}');
        if word.eq_ignore_ascii_case("BEGIN:VCARD") {
            begun = Some(end - line.trim_start_matches('\u{feff}').len());
        } else if word.eq_ignore_ascii_case("END:VCARD")
            && let Some(begun) = begun.take()
        {
            cards.push(&file[begun..end]);
        }
        at = end;
    }
    cards
}

/// Whom `card` is of. `None` for a group, and for what isn't a card or says nothing Merle shows.
pub fn read(card: &str) -> Option<BookContact> {
    let card = Card::of(card)?;
    let kind = |name| {
        card.text(name)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("group"))
    };
    if kind("KIND") || kind("X-ADDRESSBOOKSERVER-KIND") {
        return None;
    }
    let contact = card.contact();
    (contact != BookContact::default()).then_some(contact)
}

/// What names `card` wherever it is kept.
pub fn uid(card: &str) -> Option<String> {
    Card::of(card)?.text("UID").filter(|uid| !uid.is_empty())
}

/// `card` with `uid` as its name, if it has none.
pub fn with_uid(card: &str, uid: &str) -> String {
    let Some(mut card) = Card::of(card) else {
        return card.to_owned();
    };
    if card.text("UID").is_none_or(|uid| uid.is_empty()) {
        card.lines.retain(|line| !line.is("UID"));
        card.add(format!("UID:{}", text_value(uid)));
    }
    card.written()
}

/// A new card of `contact`, named `uid`: version 3.0, which every server takes.
pub fn new(contact: &BookContact, uid: &str) -> String {
    let empty = format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Merle//Merle//EN\r\nUID:{}\r\nEND:VCARD\r\n",
        text_value(uid)
    );
    let Some(mut card) = Card::of(&empty) else {
        return empty;
    };
    // Both are required (RFC 2426 §5).
    card.set_name(contact.called());
    card.change(&BookContact::default(), contact);
    card.written()
}

/// `card` with what differs from `before` to `after`. The rest stays as the card has it, which may be newer
/// than `before`.
pub fn edited(card: &str, before: &BookContact, after: &BookContact) -> String {
    let Some(mut card) = Card::of(card).filter(|_| before != after) else {
        return card.to_owned();
    };
    let had = card.contact();
    card.change(before, after);
    let renamed = before.name != after.name;
    let name = if renamed {
        after.name.clone()
    } else {
        had.name.clone()
    };
    let now = BookContact {
        name,
        ..card.contact()
    };
    // One without a name goes by what it is called now.
    if renamed || now.name.is_empty() && now.called() != had.called() {
        card.set_name(now.called());
    }
    card.lines.retain(|line| !line.is("REV"));
    card.written()
}

struct Card {
    lines: Vec<Line>,
}

/// One property: as it is in the card, line ends and folds included, and unfolded.
#[derive(Clone)]
struct Line {
    written: String,
    unfolded: String,
}

impl Line {
    fn new(unfolded: String) -> Self {
        Self {
            written: folded(&unfolded),
            unfolded,
        }
    }

    /// Its name without the group before it, as in `item1.EMAIL`.
    fn property(&self) -> Property<'_> {
        let read = Property::read(&self.unfolded);
        let property = read.unwrap_or(Property {
            name: "",
            params: "",
            value: "",
        });
        let name = property.name.rsplit_once('.');
        Property {
            name: name.map_or(property.name, |(_, name)| name),
            ..property
        }
    }

    fn is(&self, name: &str) -> bool {
        self.property().name.eq_ignore_ascii_case(name)
    }

    fn value(&self) -> String {
        unescaped(self.property().value)
    }

    fn address(&self) -> String {
        one_line(without_scheme(&self.value(), "mailto:"))
    }

    fn is_email(&self, address: &str) -> bool {
        self.is("EMAIL") && self.address().eq_ignore_ascii_case(address)
    }

    fn phone_number(&self) -> String {
        one_line(without_scheme(&self.value(), "tel:"))
    }

    /// Puts `text` in the place of its value, and keeps its parameters but the one that says the value is a URI.
    fn set_text(&mut self, text: &str) {
        let Some(had) = Property::read(&self.unfolded) else {
            return;
        };
        let says_kind = |param: &str| {
            param
                .split_once('=')
                .is_some_and(|(name, _)| name.eq_ignore_ascii_case("VALUE"))
        };
        let params: Vec<&str> = had.each_param().filter(|param| !says_kind(param)).collect();
        *self = Self::new(format!("{}{}:{text}", had.name, params.join(";")));
    }

    /// The parameter that says how preferred it is.
    fn preference(&self) -> Option<String> {
        let property = self.property();
        match property.param("PREF").and_then(|pref| pref.parse::<u32>().ok()) {
            Some(preference) => Some(format!("PREF={preference}")),
            None => property
                .each_param()
                .any(says_preferred)
                .then(|| "TYPE=pref".to_owned()),
        }
    }

    fn set_preference(&mut self, preference: Option<String>) {
        let Some(had) = Property::read(&self.unfolded).filter(|_| self.preference() != preference) else {
            return;
        };
        let mut params: Vec<_> = had.each_param().filter_map(without_preference).collect();
        params.extend(preference.map(Cow::from));
        *self = Self::new(format!("{}{}:{}", had.name, params.join(";"), had.value));
    }
}

impl Card {
    fn of(text: &str) -> Option<Self> {
        if text.len() > MAX_CARD_BYTES {
            return None;
        }
        let mut lines: Vec<Line> = Vec::new();
        for written in text.trim_start_matches('\u{feff}').split_inclusive('\n') {
            let line = written.trim_end_matches(['\r', '\n']);
            match (line.strip_prefix([' ', '\t']), lines.last_mut()) {
                (Some(more), Some(last)) => {
                    last.written.push_str(written);
                    last.unfolded.push_str(more);
                }
                _ if line.trim().is_empty() => {}
                _ => lines.push(Line {
                    written: written.to_owned(),
                    unfolded: line.to_owned(),
                }),
            }
        }
        let marks = |line: Option<&Line>, name| {
            line.is_some_and(|line| line.is(name) && line.value().eq_ignore_ascii_case("VCARD"))
        };
        (marks(lines.first(), "BEGIN") && marks(lines.last(), "END")).then_some(Self { lines })
    }

    fn written(&self) -> String {
        self.lines.iter().map(|line| line.written.as_str()).collect()
    }

    /// What Merle shows of it.
    fn contact(&self) -> BookContact {
        let mut contact = BookContact {
            name: self
                .text("FN")
                .map(|name| one_line(&name))
                .filter(|name| !name.is_empty())
                .or_else(|| {
                    let parts = parts(self.all("N").next()?.property().value);
                    let part = |at: usize| parts.get(at).map_or_default(|part| unescaped(part));
                    Some(one_line(&format!("{} {}", part(1), part(0))))
                })
                .unwrap_or_default(),
            emails: self.emails(),
            phone: self.phone().map_or_default(Line::phone_number),
            organisation: self
                .all("ORG")
                .next()
                .and_then(|line| Some(one_line(&unescaped(parts(line.property().value).first()?))))
                .unwrap_or_default(),
            notes: self.text("NOTE").unwrap_or_default(),
        };
        // A card needs a name, so one without has what else there is to call them by (`new`).
        let name = std::mem::take(&mut contact.name);
        if name != contact.called() {
            contact.name = name;
        }
        contact
    }

    /// Its addresses, the preferred one first, each once.
    fn emails(&self) -> Vec<String> {
        let mut lines: Vec<_> = self.all("EMAIL").collect();
        lines.sort_by_key(|line| preference(line));
        let mut emails: Vec<String> = Vec::new();
        for email in lines.into_iter().map(Line::address) {
            if !email.is_empty() && !has(&emails, &email) {
                emails.push(email);
            }
        }
        emails
    }

    fn all<'c>(&'c self, name: &'c str) -> impl Iterator<Item = &'c Line> {
        self.lines.iter().filter(move |line| line.is(name))
    }

    fn text(&self, name: &str) -> Option<String> {
        let text = self.all(name).next()?.value();
        Some(text.trim().to_owned())
    }

    /// The one shown, of however many there are.
    fn phone(&self) -> Option<&Line> {
        self.all("TEL").min_by_key(|line| preference(line))
    }

    fn add(&mut self, line: String) {
        let end = self.lines.len().saturating_sub(1);
        self.lines.insert(end, Line::new(line));
    }

    /// Sets the value of the line `at`, or of a new `name`; an empty one removes the line.
    fn set(&mut self, name: &str, at: Option<usize>, value: &str) {
        match (at, value.is_empty()) {
            (Some(at), false) => self.lines[at].set_text(value),
            (Some(at), true) => drop(self.lines.remove(at)),
            (None, false) => self.add(format!("{name}:{value}")),
            (None, true) => {}
        }
    }

    fn position(&self, is: impl Fn(&Line) -> bool) -> Option<usize> {
        self.lines.iter().position(is)
    }

    fn set_name(&mut self, name: &str) {
        let full = self.position(|line| line.is("FN"));
        self.set("FN", full, &text_value(name));
        let (given, family) = name.rsplit_once(' ').unwrap_or((name, ""));
        let split = self.position(|line| line.is("N"));
        let names = format!("{};{};;;", text_value(family), text_value(given));
        self.set("N", split, &names);
    }

    /// Everything but the name.
    fn change(&mut self, before: &BookContact, after: &BookContact) {
        self.change_emails(&before.emails, &after.emails);
        if before.phone != after.phone {
            let had = self.position(|line| line.is("TEL") && line.phone_number() == before.phone);
            // One changed in both places becomes what it was changed to here.
            let changed = !before.phone.is_empty() && !after.phone.is_empty();
            let at = had.or_else(|| {
                let shown = self.phone().filter(|_| changed)?.phone_number();
                self.position(|line| line.is("TEL") && line.phone_number() == shown)
            });
            self.set("TEL", at, &text_value(&after.phone));
        }
        if before.organisation != after.organisation {
            let at = self.position(|line| line.is("ORG"));
            let had = at.map_or("", |at| self.lines[at].property().value);
            let departments = parts(had).split_off(1);
            let organisation = text_value(&after.organisation);
            let value = match departments.is_empty() {
                true => organisation,
                false => [organisation.as_str()]
                    .into_iter()
                    .chain(departments)
                    .collect::<Vec<_>>()
                    .join(";"),
            };
            self.set("ORG", at, &value);
        }
        if before.notes != after.notes {
            let at = self.position(|line| line.is("NOTE"));
            self.set("NOTE", at, &text_value(&after.notes));
        }
    }

    /// An address changed to another keeps its line, with its kind and preference.
    fn change_emails(&mut self, before: &[String], after: &[String]) {
        if before == after {
            return;
        }
        let mut gone = before.iter().filter(|email| !has(after, email));
        for email in after.iter().filter(|email| !has(before, email)) {
            let had = gone.next().and_then(|gone| self.email(gone));
            match had {
                _ if self.email(email).is_some() => self.lines.retain({
                    let had = had.map(|at| self.lines[at].unfolded.clone());
                    move |line| Some(&line.unfolded) != had.as_ref()
                }),
                Some(at) => self.lines[at].set_text(&text_value(email)),
                None => {
                    let line = Line::new(format!("EMAIL:{}", text_value(email)));
                    let last = self.lines.iter().rposition(|line| line.is("EMAIL"));
                    let end = self.lines.len().saturating_sub(1);
                    self.lines.insert(last.map_or(end, |last| last + 1), line);
                }
            }
        }
        // A card may have one twice.
        for email in before.iter().filter(|email| !has(after, email)) {
            while let Some(at) = self.email(email) {
                self.lines.remove(at);
            }
        }
        // One written in other letters.
        for email in after
            .iter()
            .filter(|email| has(before, email) && !before.contains(email))
        {
            for line in self.lines.iter_mut().filter(|line| line.is_email(email)) {
                line.set_text(&text_value(email));
            }
        }
        self.order_emails(after);
    }

    /// Puts the addresses of `wanted` in its order. Any other stays where it is, and so do the preferences: the
    /// address that comes first takes over that of the one it replaces.
    fn order_emails(&mut self, wanted: &[String]) {
        let had = self.emails();
        let mut next = wanted.iter().filter(|email| has(&had, email));
        let order: Vec<&String> = had
            .iter()
            .map(|email| match has(wanted, email) {
                true => next.next().unwrap_or(email),
                false => email,
            })
            .collect();
        if had.iter().eq(order.iter().copied()) {
            return;
        }
        let mut lines: Vec<Line> = self.all("EMAIL").cloned().collect();
        lines.sort_by_key(preference);
        let preferences: Vec<_> = lines.iter().map(Line::preference).collect();
        lines.sort_by_cached_key(|line| {
            let place = order.iter().position(|email| line.is_email(email));
            place.unwrap_or(order.len())
        });
        let places = self.lines.iter_mut().filter(|line| line.is("EMAIL"));
        for ((place, preference), mut line) in places.zip(preferences).zip(lines) {
            line.set_preference(preference);
            *place = line;
        }
    }

    fn email(&self, email: &str) -> Option<usize> {
        self.position(|line| line.is_email(email))
    }
}

/// The lower, the more preferred: `PREF=1` to 100 in version 4, `TYPE=pref` in version 3.
fn preference(line: &Line) -> u32 {
    let property = line.property();
    if let Some(preference) = property.param("PREF").and_then(|pref| pref.parse().ok()) {
        return preference;
    }
    match property.each_param().any(says_preferred) {
        true => 1,
        false => 101,
    }
}

/// A parameter's name and value. One without a name is a type, as version 2.1 writes them.
fn named(param: &str) -> (&str, &str) {
    param.split_once('=').unwrap_or(("TYPE", param))
}

fn is_pref(word: &str) -> bool {
    word.trim_matches('"').eq_ignore_ascii_case("pref")
}

fn says_preferred(param: &str) -> bool {
    let (name, value) = named(param);
    is_pref(name) || name.eq_ignore_ascii_case("TYPE") && value.split(',').any(is_pref)
}

/// What `param` says besides a preference.
fn without_preference(param: &str) -> Option<Cow<'_, str>> {
    if !says_preferred(param) {
        return Some(param.into());
    }
    let (name, value) = named(param);
    let types = value.split(',').filter(|word| !is_pref(word));
    let types: Vec<_> = types.map(|word| word.trim_matches('"')).collect();
    let quote = if value.contains('"') { "\"" } else { "" };
    (!is_pref(name) && !types.is_empty()).then(|| format!("{name}={quote}{}{quote}", types.join(",")).into())
}

fn has(emails: &[String], email: &str) -> bool {
    emails.iter().any(|had| had.eq_ignore_ascii_case(email))
}

/// The parts of a structured value, each still escaped.
fn parts(value: &str) -> Vec<&str> {
    let mut escape = false;
    value
        .split(|c| {
            let splits = c == ';' && !escape;
            escape = c == '\\' && !escape;
            splits
        })
        .collect()
}

fn text_value(text: &str) -> String {
    escaped(&text.replace("\r\n", "\n")).replace('\n', "\\n")
}

fn without_scheme<'v>(value: &'v str, scheme: &str) -> &'v str {
    let value = value.trim();
    match value.split_at_checked(scheme.len()) {
        Some((head, rest)) if head.eq_ignore_ascii_case(scheme) => rest,
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FASTMAIL: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//CyrusIMAP.org//Cyrus 3.9//EN\r\n\
        UID:1f2e3d4c\r\nN:Chen;Maya;;Dr.;\r\nFN:Dr. Maya Chen\r\nORG:Northstar\\; Studio;Design\r\n\
        item1.EMAIL;TYPE=INTERNET;TYPE=pref:maya@northstar.example\r\nitem1.X-ABLabel:Work\r\n\
        EMAIL;TYPE=INTERNET;TYPE=HOME:maya.chen@home.example\r\nTEL;TYPE=CELL:+1 555 0100\r\n\
        TEL;TYPE=WORK:+1 555 0199\r\nBDAY:1988-04-12\r\n\
        NOTE:Prefers mornings\\, not Fridays.\\nCall first.\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQSk\r\n \
        ZJRgABAQAAAQ\r\nREV:20261101T120000Z\r\nEND:VCARD\r\n";

    const VERSION_4: &str = "BEGIN:VCARD\nVERSION:4.0\nUID:urn:uuid:4fbe8971\nFN:Émile Dvořák\n\
        EMAIL;PREF=2:emile@home.example\nEMAIL;PREF=1:emile@work.example\n\
        TEL;VALUE=uri;PREF=1;TYPE=\"voice,home\":tel:+33-1-23-45\nEND:VCARD\n";

    fn maya() -> BookContact {
        BookContact {
            name: "Dr. Maya Chen".to_owned(),
            emails: vec![
                "maya@northstar.example".to_owned(),
                "maya.chen@home.example".to_owned(),
            ],
            phone: "+1 555 0100".to_owned(),
            organisation: "Northstar; Studio".to_owned(),
            notes: "Prefers mornings, not Fridays.\nCall first.".to_owned(),
        }
    }

    #[test]
    fn both_versions_are_read() {
        assert_eq!(read(FASTMAIL), Some(maya()));
        let emile = BookContact {
            name: "Émile Dvořák".to_owned(),
            emails: vec!["emile@work.example".to_owned(), "emile@home.example".to_owned()],
            phone: "+33-1-23-45".to_owned(),
            ..BookContact::default()
        };
        assert_eq!(read(VERSION_4), Some(emile));
        assert_eq!(uid(VERSION_4).as_deref(), Some("urn:uuid:4fbe8971"));
    }

    #[test]
    fn a_card_without_a_full_name_takes_it_from_its_parts() {
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:van \\;Dam;Bea;;;\r\nEND:VCARD\r\n";
        assert_eq!(read(card).unwrap().name, "Bea van ;Dam");
    }

    #[test]
    fn groups_and_what_is_no_card_are_left_out() {
        let of = |line: &str| {
            read(&format!(
                "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Choir\r\n{line}END:VCARD\r\n"
            ))
        };
        assert!(of("").is_some());
        assert_eq!(of("KIND:group\r\n"), None);
        assert_eq!(of("X-ADDRESSBOOKSERVER-KIND:group\r\n"), None);
        for text in [
            "",
            "FN:Maya",
            "BEGIN:VCARD\r\nFN:Maya\r\n",
            "\u{feff}",
            "BEGIN:VCARD\r\nEND:VCARD",
        ] {
            assert_eq!(read(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_file_of_several_cards_is_split() {
        let file = format!("\u{feff}{FASTMAIL}\r\nstray\r\n{VERSION_4}BEGIN:VCARD\nFN:Cut off\n");
        assert_eq!(cards(&file), [FASTMAIL, VERSION_4]);
        assert!(cards("nothing here").is_empty());
    }

    #[test]
    fn an_edit_keeps_what_merle_does_not_show() {
        assert_eq!(edited(FASTMAIL, &maya(), &maya()), FASTMAIL);
        let mut after = maya();
        after.emails = vec![
            "maya@studio.example".to_owned(),
            "maya.chen@home.example".to_owned(),
        ];
        after.phone = "+1 555 0111".to_owned();
        after.organisation = "Studio".to_owned();
        after.notes = String::new();
        let card = edited(FASTMAIL, &maya(), &after);
        assert_eq!(read(&card), Some(after));
        let expected = FASTMAIL
            .replace("maya@northstar.example", "maya@studio.example")
            .replace("+1 555 0100", "+1 555 0111")
            .replace("ORG:Northstar\\; Studio;Design", "ORG:Studio;Design")
            .replace("NOTE:Prefers mornings\\, not Fridays.\\nCall first.\r\n", "")
            .replace("REV:20261101T120000Z\r\n", "");
        assert_eq!(card, expected);
    }

    #[test]
    fn a_phone_that_was_a_uri_becomes_text() {
        let before = read(VERSION_4).unwrap();
        let after = BookContact {
            phone: "+33 1 99".to_owned(),
            ..before.clone()
        };
        let card = edited(VERSION_4, &before, &after);
        assert!(
            card.contains("\nTEL;PREF=1;TYPE=\"voice,home\":+33 1 99\r\n"),
            "{card}"
        );
        assert_eq!(read(&card), Some(after));
    }

    #[test]
    fn an_edit_of_an_older_card_keeps_what_changed_since() {
        let newer = FASTMAIL
            .replace("+1 555 0100", "+1 555 0777")
            .replace("BDAY:1988-04-12", "BDAY:1988-04-13");
        let mut after = maya();
        after.name = "Maya Li".to_owned();
        let card = edited(&newer, &maya(), &after);
        let read = read(&card).unwrap();
        assert_eq!(
            (read.name.as_str(), read.phone.as_str()),
            ("Maya Li", "+1 555 0777")
        );
        assert!(
            card.contains("N:Li;Maya;;;\r\n") && card.contains("BDAY:1988-04-13\r\n"),
            "{card}"
        );
        after.phone = "+1 555 0888".to_owned();
        let both = edited(&newer, &maya(), &after);
        assert_eq!(super::read(&both).unwrap().phone, after.phone);
        assert!(
            !both.contains("+1 555 0777") && both.contains("+1 555 0199"),
            "{both}"
        );
    }

    #[test]
    fn addresses_are_added_and_removed_one_by_one() {
        let change = |after: &[&str]| {
            let after = BookContact {
                emails: after.iter().map(ToString::to_string).collect(),
                ..maya()
            };
            let card = edited(FASTMAIL, &maya(), &after);
            let kept = read(&card).unwrap().emails;
            assert_eq!(kept, after.emails);
            card
        };
        let (first, second) = ("maya@northstar.example", "maya.chen@home.example");
        let more = change(&[first, second, "m@third.example"]);
        assert!(
            more.contains("maya.chen@home.example\r\nEMAIL:m@third.example\r\n"),
            "{more}"
        );
        assert!(!change(&[first]).contains(second));
        change(&[second]);
        change(&[]);
        let taken = edited(
            FASTMAIL,
            &BookContact {
                emails: vec![first.to_owned()],
                ..maya()
            },
            &BookContact {
                emails: vec![second.to_owned()],
                ..maya()
            },
        );
        assert_eq!(read(&taken).unwrap().emails, [second], "the card has it already");
        let twice = FASTMAIL.replace("maya.chen@home.example", "MAYA@northstar.example");
        let before = read(&twice).unwrap();
        assert_eq!(before.emails, [first]);
        let after = BookContact {
            emails: vec![second.to_owned()],
            ..before.clone()
        };
        assert_eq!(
            read(&edited(&twice, &before, &after)),
            Some(after),
            "it had it twice"
        );
    }

    #[test]
    fn addresses_come_in_the_order_they_are_put_in() {
        let change = |card: &str, after: &[&str]| {
            let before = read(card).unwrap();
            let after = BookContact {
                emails: after.iter().map(ToString::to_string).collect(),
                ..before.clone()
            };
            let edited = edited(card, &before, &after);
            assert_eq!(read(&edited), Some(after), "{edited}");
            edited
        };
        let (work, home, new) = (
            "maya@northstar.example",
            "maya.chen@home.example",
            "m@new.example",
        );
        let swapped = change(FASTMAIL, &[home, work]);
        let expected = "EMAIL;TYPE=INTERNET;TYPE=HOME;TYPE=pref:maya.chen@home.example\r\n\
            item1.X-ABLabel:Work\r\nitem1.EMAIL;TYPE=INTERNET:maya@northstar.example\r\n";
        assert!(swapped.contains(expected), "{swapped}");
        change(FASTMAIL, &[new, work, home]);
        change(FASTMAIL, &[home, new]);
        change(FASTMAIL, &["Maya@Northstar.example", home]);
        change(FASTMAIL, &[home, "MAYA@northstar.example"]);

        let (work, home) = ("emile@work.example", "emile@home.example");
        let swapped = change(VERSION_4, &[home, work]);
        assert!(
            swapped.contains("EMAIL;PREF=1:emile@home.example")
                && swapped.contains("EMAIL;PREF=2:emile@work"),
            "{swapped}"
        );
        change(VERSION_4, &[new, work, home]);

        for (preferred, left) in [
            ("PREF;HOME", "HOME"),
            ("TYPE=home,pref", "TYPE=home"),
            ("TYPE=\"pref,home,x\"", "TYPE=\"home,x\""),
            ("TYPE=home;PREF=x", "TYPE=home"),
        ] {
            let card = VERSION_4.replace("PREF=1:emile", &format!("{preferred}:emile"));
            let card = card.replace("EMAIL;PREF=2:", "EMAIL:");
            let swapped = change(&card, &[home, work]);
            assert!(
                swapped.contains(&format!("EMAIL;{left}:{work}"))
                    && swapped.contains("EMAIL;TYPE=pref:emile@home"),
                "{swapped}"
            );
        }
        let plain = VERSION_4
            .replace(";PREF=2", "")
            .replace(";PREF=1:emile", ":emile");
        assert!(
            !change(&plain, &[work, home]).contains("EMAIL;"),
            "nothing to say"
        );
    }

    #[test]
    fn an_edit_of_the_addresses_keeps_one_the_card_got_since() {
        let newer = FASTMAIL.replace("TEL;TYPE=CELL", "EMAIL:since@x.example\r\nTEL;TYPE=CELL");
        let mut after = maya();
        after.emails.reverse();
        let emails = read(&edited(&newer, &maya(), &after)).unwrap().emails;
        assert_eq!(
            emails,
            [
                "maya.chen@home.example",
                "maya@northstar.example",
                "since@x.example"
            ]
        );
    }

    #[test]
    fn a_new_card_says_what_the_contact_does() {
        let mut contact = maya();
        contact.notes = format!("{}\nsecond; line, with \\ signs", "é".repeat(60));
        let card = new(&contact, "abc");
        assert_eq!((read(&card), uid(&card)), (Some(contact), Some("abc".to_owned())));
        assert!(card.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\n"), "{card}");
        assert!(card.lines().all(|line| line.len() <= 75), "{card}");
        let nameless = BookContact {
            emails: vec!["a@b.example".to_owned()],
            ..BookContact::default()
        };
        let card = new(&nameless, "abc");
        assert!(
            card.contains("FN:a@b.example\r\n") && card.contains("N:;a@b.example;;;\r\n"),
            "{card}"
        );
        assert_eq!(read(&card), Some(nameless));
    }

    #[test]
    fn a_contact_without_a_name_goes_by_what_it_is_called_after_an_edit() {
        let nameless = |emails: &[&str], organisation: &str| BookContact {
            emails: emails.iter().map(ToString::to_string).collect(),
            organisation: organisation.to_owned(),
            ..BookContact::default()
        };
        let old = nameless(&["old@x.example"], "");
        let acme = nameless(&[], "Acme");
        for (before, after, called) in [
            (&old, nameless(&["new@x.example"], ""), "new@x.example"),
            (&old, nameless(&["old@x.example"], "Acme"), "Acme"),
            (&acme, nameless(&[], "Acme Labs"), "Acme Labs"),
        ] {
            let card = edited(&new(before, "abc"), before, &after);
            assert!(card.contains(&format!("FN:{called}\r\n")), "{card}");
            assert_eq!(read(&card), Some(after));
        }

        // Its address changed on the server while it got an organisation here.
        let moved = new(&nameless(&["moved@x.example"], ""), "abc");
        let both = edited(&moved, &old, &nameless(&["old@x.example"], "Acme"));
        assert_eq!(read(&both), Some(nameless(&["moved@x.example"], "Acme")));
        // It was named there.
        let named = new(
            &BookContact {
                name: "Bea".to_owned(),
                ..old.clone()
            },
            "abc",
        );
        let bea = edited(&named, &old, &nameless(&["new@x.example"], ""));
        assert_eq!(read(&bea).unwrap().name, "Bea");
    }

    #[test]
    fn a_card_without_a_uid_gets_one() {
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Bea\r\nEND:VCARD\r\n";
        assert_eq!(uid(&with_uid(card, "new")).as_deref(), Some("new"));
        assert_eq!(with_uid(FASTMAIL, "new"), FASTMAIL);
    }
}
