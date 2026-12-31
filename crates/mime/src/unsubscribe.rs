//! Leaving a mailing list: `List-Unsubscribe` (RFC 2369) and its one-click form (RFC 8058).
//! Adapted from Spool (MIT, see `THIRD_PARTY_NOTICES.md`).

/// The best way out of a mailing list a message offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsubscribe {
    /// POST `List-Unsubscribe=One-Click` to this `https:` URL, and that is the end of it (RFC 8058).
    OneClick(String),
    /// Send a message to this address.
    Mail {
        to: String,
        subject: String,
        body: String,
    },
    /// Open this page, where the user finishes the job.
    Browser(String),
}

/// The form body of an RFC 8058 one-click POST, which `List-Unsubscribe-Post` offers.
const ONE_CLICK_BODY: &str = "List-Unsubscribe=One-Click";

/// The longest subject or body, in characters, that is sent as the list gave it. Services put a token there
/// that says who leaves which list: a SHA-256 in hexadecimal (64), a UUID (36) and a word or two fit.
const MAX_LINE: usize = 128;

impl Unsubscribe {
    /// Reads `List-Unsubscribe` and `List-Unsubscribe-Post` from a message's header `fields`
    /// (as [`engine::header_fields`] gives them). One-click first: it needs nothing from the
    /// user. Mail next: it too finishes without a web page. A plain link last.
    pub fn from_fields(fields: &[(String, String)]) -> Option<Unsubscribe> {
        let field = |wanted: &str| {
            fields
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.as_str())
        };
        let uris = uris(field("List-Unsubscribe")?);
        let one_click = field("List-Unsubscribe-Post").is_some_and(|post| {
            let post: String = post.chars().filter(|c| !c.is_whitespace()).collect();
            post.eq_ignore_ascii_case(ONE_CLICK_BODY)
        });
        let web = |secure_only: bool| {
            uris.iter().find(|uri| {
                let lower = uri.to_ascii_lowercase();
                lower.starts_with("https://") || (!secure_only && lower.starts_with("http://"))
            })
        };
        if one_click && let Some(url) = web(true) {
            return Some(Unsubscribe::OneClick(url.clone()));
        }
        if let Some(mail) = uris.iter().find_map(|uri| mailto(uri)) {
            return Some(mail);
        }
        web(false).map(|url| Unsubscribe::Browser(url.clone()))
    }

    /// Who is asked: the web host or the address.
    pub fn target(&self) -> &str {
        match self {
            Unsubscribe::OneClick(url) | Unsubscribe::Browser(url) => host_of(url),
            Unsubscribe::Mail { to, .. } => to,
        }
    }
}

/// The bracketed URIs of a `List-Unsubscribe` value, in order. Text outside the brackets is
/// comment. Whitespace inside them goes: a long URL may be folded across lines.
fn uris(header: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = header;
    while let Some(start) = rest.find('<') {
        let Some(len) = rest[start + 1..].find('>') else {
            break;
        };
        let uri: String = rest[start + 1..start + 1 + len]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if !uri.is_empty() {
            out.push(uri);
        }
        rest = &rest[start + 1 + len + 1..];
    }
    out
}

/// A `mailto:` URI (RFC 6068) as a message to send, if it names one plausible address. It goes out from the
/// user's address without being shown, so a subject or body of more than one short line is left out.
fn mailto(uri: &str) -> Option<Unsubscribe> {
    if !uri.get(..7)?.eq_ignore_ascii_case("mailto:") {
        return None;
    }
    let (to, query) = uri[7..].split_once('?').unwrap_or((&uri[7..], ""));
    let to = single_line(&percent_decode(to.split(',').next()?))
        .trim()
        .to_owned();
    if !is_plausible_address(&to) {
        return None;
    }
    let (mut subject, mut body) = (None, None);
    for (key, value) in query.split('&').filter_map(|pair| pair.split_once('=')) {
        match key.to_ascii_lowercase().as_str() {
            "subject" => subject = Some(percent_decode(value)),
            "body" => body = Some(percent_decode(value)),
            _ => {}
        }
    }
    let or_default = |value: Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|line| !line.is_empty() && line.chars().count() <= MAX_LINE)
            .filter(|line| !line.contains(char::is_control))
            .unwrap_or("unsubscribe")
            .to_owned()
    };
    Some(Unsubscribe::Mail {
        to,
        subject: or_default(subject),
        body: or_default(body),
    })
}

/// One `@`, something either side, and nothing that could end a command line or an address.
fn is_plausible_address(address: &str) -> bool {
    let mut parts = address.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !address
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>'))
}

/// The sender wrote this, and it is on its way into a header: no line breaks.
fn single_line(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// `%XX` decoding. `+` stays a plus: in a `mailto:` it is not a space.
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let byte = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match byte {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority.rsplit('@').next().unwrap_or(authority);
    host.split(':').next().unwrap_or(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(header: &str, post: Option<&str>) -> Option<Unsubscribe> {
        let mut fields = vec![("List-Unsubscribe".to_owned(), header.to_owned())];
        fields.extend(post.map(|post| ("List-Unsubscribe-Post".to_owned(), post.to_owned())));
        Unsubscribe::from_fields(&fields)
    }

    #[test]
    fn one_click_needs_the_post_header_and_https_and_mail_beats_a_web_page() {
        let link = || "https://lists.example/u/123".to_owned();
        let mail = |subject: &str, body: &str| Unsubscribe::Mail {
            to: "leave@lists.example".into(),
            subject: subject.into(),
            body: body.into(),
        };
        for (header, post, offer) in [
            (
                "<mailto:leave@lists.example>, <https://lists.example/u/123>",
                Some("List-Unsubscribe=One-Click"),
                Some(Unsubscribe::OneClick(link())),
            ),
            (
                "<https://lists.example/u/123>",
                Some(" list-unsubscribe = one-click "),
                Some(Unsubscribe::OneClick(link())),
            ),
            (
                "<https://lists.example/u/123>, <mailto:leave@lists.example>",
                None,
                Some(mail("unsubscribe", "unsubscribe")),
            ),
            (
                "<mailto:leave+abc@lists.example>",
                None,
                Some(Unsubscribe::Mail {
                    to: "leave+abc@lists.example".into(),
                    subject: "unsubscribe".into(),
                    body: "unsubscribe".into(),
                }),
            ),
            (
                "<mailto:leave@lists.example?subject=Remove%20me&body=bye>",
                None,
                Some(mail("Remove me", "bye")),
            ),
            (
                "<https://lists.example/u/123>",
                None,
                Some(Unsubscribe::Browser(link())),
            ),
            (
                "<http://lists.example/u/1>",
                Some("List-Unsubscribe=One-Click"),
                Some(Unsubscribe::Browser("http://lists.example/u/1".into())),
            ),
            (
                "<javascript:alert(1)>, <ftp://x.example/>",
                Some("List-Unsubscribe=One-Click"),
                None,
            ),
        ] {
            assert_eq!(offered(header, post), offer, "{header} {post:?}");
        }
    }

    #[test]
    fn a_subject_cannot_smuggle_in_a_header() {
        let offer = offered(
            "<mailto:leave@lists.example?subject=hi%0D%0ABcc:%20x@evil.example>",
            None,
        );
        let Some(Unsubscribe::Mail { subject, .. }) = offer else {
            panic!("{offer:?}");
        };
        assert!(!subject.contains(['\r', '\n']));
    }

    #[test]
    fn a_subject_or_body_is_sent_only_when_it_is_one_short_line() {
        let token = format!(
            "unsubscribe.{}.{}",
            "5f".repeat(32),
            "0b9e4c1a-7d52-4f0e-9a63-2c8d1e7f5a34"
        );
        let (longest, longer) = ("a".repeat(128), "a".repeat(129));
        let unsubscribe = "unsubscribe";
        for (given, sent) in [
            (token.as_str(), token.as_str()),
            (&longest, &longest),
            (&longer, unsubscribe),
            ("leave%20news%0D%0A", "leave news"),
            ("leave%0D%0Aand%20more", unsubscribe),
            ("leave%0Aand%20more", unsubscribe),
            ("%20%0D%0A", unsubscribe),
        ] {
            let mail = |subject: &str, body: &str| {
                Some(Unsubscribe::Mail {
                    to: "leave@lists.example".into(),
                    subject: subject.into(),
                    body: body.into(),
                })
            };
            let with = |field| offered(&format!("<mailto:leave@lists.example?{field}={given}>"), None);
            assert_eq!(with("subject"), mail(sent, unsubscribe), "{given}");
            assert_eq!(with("body"), mail(unsubscribe, sent), "{given}");
        }
    }

    #[test]
    fn a_mailto_with_no_real_address_is_skipped() {
        for header in [
            "<mailto:>",
            "<mailto:nobody>",
            "<mailto:a@b@c.example>",
            "<mailto:a%0A@b.example>",
        ] {
            assert_eq!(offered(header, None), None, "{header}");
        }
    }

    #[test]
    fn a_folded_url_is_put_back_together() {
        let fields = engine::header_fields(
            b"List-Unsubscribe: <https://lists.example/unsubscribe?\r\n token=abc>\r\n\
              List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\n",
        );
        assert_eq!(
            Unsubscribe::from_fields(&fields),
            Some(Unsubscribe::OneClick(
                "https://lists.example/unsubscribe?token=abc".into()
            ))
        );
    }

    #[test]
    fn a_parsed_message_carries_its_offer() {
        let raw = b"From: news@shop.example\r\nList-Unsubscribe: <https://shop.example/u?id=1>\r\n\
                    Subject: Sale\r\n\r\nhello\r\n";
        assert_eq!(
            crate::parse(raw).unsubscribe,
            Some(Unsubscribe::Browser("https://shop.example/u?id=1".into()))
        );
    }

    #[test]
    fn the_target_names_who_is_asked() {
        let web = Unsubscribe::OneClick("https://u:p@lists.example:443/x".into());
        let mail = Unsubscribe::Mail {
            to: "a@b.example".into(),
            subject: String::new(),
            body: String::new(),
        };
        assert_eq!((web.target(), mail.target()), ("lists.example", "a@b.example"));
    }
}
