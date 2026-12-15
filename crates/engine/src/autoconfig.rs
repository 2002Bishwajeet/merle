//! Finding an address's IMAP server (docs/prior-art/flectar.md §2.10): the domain's own
//! configuration over HTTPS, then over plain HTTP, then Thunderbird's provider database (ISPDB),
//! then the ISPDB entry of the provider that receives the domain's mail (its MX). The lookups
//! run at once, and a lower-ranked answer is used only once every higher-ranked one has failed.
//! Only the domain is sent, never the address. Answers over plain HTTP or chosen by DNS can be
//! forged on the network, so the user confirms them before connecting.
//!
//! The ISPDB parser is ported from Overlook (MIT), `overlook-provider/src/autoconfig.rs`.

use std::sync::Arc;
use std::sync::mpsc;

use crate::{SmtpEndpoint, TlsMode};

pub const ISPDB: &str = "https://autoconfig.thunderbird.net/v1.1/";

/// Where a [`Found`] came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The domain's own configuration, over HTTPS.
    Domain,
    /// The domain's own configuration, over plain HTTP.
    DomainOverHttp,
    /// Thunderbird's provider database.
    Ispdb,
    /// The provider database's entry for the provider of this mail exchanger.
    Mx(String),
}

/// An IMAP server for an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub host: String,
    pub port: u16,
    pub starttls: bool,
    pub username: String,
    pub provider: Option<String>,
    pub source: Source,
    /// Where the same document says to submit mail.
    pub smtp: Option<SmtpEndpoint>,
}

impl Found {
    /// Whether the answer came over HTTPS from the domain or the provider database, so no one
    /// on the network could have chosen it.
    pub fn trusted(&self) -> bool {
        matches!(self.source, Source::Domain | Source::Ispdb)
    }
}

/// The network as autoconfig uses it. Implementations block; [`lookup`] calls them on threads
/// of their own.
pub trait Net: Send + Sync + 'static {
    /// The body of a successful GET of `url`, or `None`. An `https` URL must not be answered
    /// over plain HTTP, redirects included.
    fn get(&self, url: &str) -> Option<String>;

    /// The most preferred mail exchanger of `domain`.
    fn mx(&self, domain: &str) -> Option<String>;
}

/// The IMAP server for `email`, or `None` when no lookup found one. Blocks until it is decided.
#[allow(clippy::needless_pass_by_value)] // guard: owned Arc keeps the engine API plain (ADR-0005)
pub fn lookup(email: &str, net: Arc<dyn Net>) -> Option<Found> {
    let email = email.trim();
    let domain = domain_of(email)?;
    let candidates = [
        Candidate::Get(
            format!("https://autoconfig.{domain}/mail/config-v1.1.xml"),
            Source::Domain,
        ),
        Candidate::Get(
            format!("https://{domain}/.well-known/autoconfig/mail/config-v1.1.xml"),
            Source::Domain,
        ),
        Candidate::Get(
            format!("http://autoconfig.{domain}/mail/config-v1.1.xml"),
            Source::DomainOverHttp,
        ),
        Candidate::Get(format!("{ISPDB}{domain}"), Source::Ispdb),
        Candidate::Mx(domain),
    ];
    let count = candidates.len();
    let (answers, answered) = mpsc::channel();
    for (rank, candidate) in candidates.into_iter().enumerate() {
        let (net, answers, email) = (net.clone(), answers.clone(), email.to_owned());
        std::thread::spawn(move || drop(answers.send((rank, candidate.ask(&*net, &email)))));
    }
    let mut answers: Vec<Option<Option<Found>>> = vec![None; count];
    while let Ok((rank, found)) = answered.recv() {
        answers[rank] = Some(found);
        if let Some(decided) = decided(&answers) {
            return decided;
        }
    }
    None
}

enum Candidate {
    Get(String, Source),
    Mx(String),
}

impl Candidate {
    fn ask(self, net: &dyn Net, email: &str) -> Option<Found> {
        match self {
            Candidate::Get(url, source) => parse(&net.get(&url)?, email, source),
            Candidate::Mx(domain) => {
                let exchanger = net.mx(&domain)?.trim_end_matches('.').to_ascii_lowercase();
                let provider = provider_of(&exchanger)?;
                if provider == domain {
                    return None;
                }
                parse(
                    &net.get(&format!("{ISPDB}{provider}"))?,
                    email,
                    Source::Mx(exchanger),
                )
            }
        }
    }
}

/// The best answer once every better-ranked lookup has failed; `Some(None)` once all failed.
fn decided(answers: &[Option<Option<Found>>]) -> Option<Option<Found>> {
    for answer in answers {
        match answer {
            None => return None,
            Some(None) => {}
            Some(Some(found)) => return Some(Some(found.clone())),
        }
    }
    Some(None)
}

/// The lower-cased domain of `email`, if it is a plain DNS name safe to put in a URL.
fn domain_of(email: &str) -> Option<String> {
    let (_, domain) = email.rsplit_once('@')?;
    let domain = domain.trim_end_matches('.').to_ascii_lowercase();
    let plain = domain.split('.').all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    (plain && domain.contains('.')).then_some(domain)
}

/// The domain the provider of `exchanger` is listed under: its last two labels, as in
/// `aspmx.l.google.com` → `google.com`.
fn provider_of(exchanger: &str) -> Option<String> {
    let labels: Vec<&str> = exchanger.rsplitn(3, '.').take(2).collect();
    match labels[..] {
        [top, name] if !top.is_empty() && !name.is_empty() => domain_of(&format!("@{name}.{top}")),
        _ => None,
    }
}

/// The IMAP server in an autoconfig or ISPDB document (they share a format): the first one over
/// TLS, else the first over STARTTLS. Servers without encryption are never suggested.
pub fn parse(xml: &str, email: &str, source: Source) -> Option<Found> {
    let imap: Vec<String> = elements(xml, "incomingServer")
        .into_iter()
        .filter(|(attributes, _)| attributes.contains("type=\"imap\""))
        .map(|(_, server)| server)
        .collect();
    let over = |socket: &str| {
        imap.iter().find(|server| {
            text_in(server, "socketType").is_some_and(|value| value.eq_ignore_ascii_case(socket))
        })
    };
    let (server, starttls) = match over("SSL") {
        Some(server) => (server, false),
        None => (over("STARTTLS")?, true),
    };
    let port = text_in(server, "port")
        .and_then(|port| port.parse().ok())
        .unwrap_or(if starttls { 143 } else { 993 });
    Some(Found {
        smtp: smtp_server(xml),
        host: text_in(server, "hostname").filter(|host| !host.is_empty())?,
        port,
        starttls,
        username: username(text_in(server, "username").as_deref(), email),
        provider: text_in(xml, "displayName").filter(|name| !name.is_empty()),
        source,
    })
}

/// The SMTP server in a document: the first over TLS, else the first over STARTTLS.
fn smtp_server(xml: &str) -> Option<SmtpEndpoint> {
    let smtp: Vec<String> = elements(xml, "outgoingServer")
        .into_iter()
        .filter(|(attributes, _)| attributes.contains("type=\"smtp\""))
        .map(|(_, server)| server)
        .collect();
    let over = |socket: &str| {
        smtp.iter().find(|server| {
            text_in(server, "socketType").is_some_and(|value| value.eq_ignore_ascii_case(socket))
        })
    };
    let (server, tls) = match over("SSL") {
        Some(server) => (server, TlsMode::Implicit),
        None => (over("STARTTLS")?, TlsMode::StartTls),
    };
    let port = text_in(server, "port")
        .and_then(|port| port.parse().ok())
        .unwrap_or(if tls == TlsMode::StartTls { 587 } else { 465 });
    Some(SmtpEndpoint {
        host: text_in(server, "hostname").filter(|host| !host.is_empty())?,
        port,
        tls,
    })
}

fn username(template: Option<&str>, email: &str) -> String {
    match template {
        Some("%EMAILLOCALPART%") => email.split('@').next().unwrap_or(email).to_owned(),
        Some(other) if !other.is_empty() && !other.contains('%') => other.to_owned(),
        _ => email.to_owned(),
    }
}

/// `(attributes, inner text)` of every `<tag …>…</tag>` element, in document order.
fn elements(xml: &str, tag: &str) -> Vec<(String, String)> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(gt) = after.find('>') else { break };
        let inner_start = gt + 1;
        let Some(end) = after[inner_start..].find(&close) else {
            break;
        };
        found.push((
            after[..gt].to_owned(),
            after[inner_start..inner_start + end].to_owned(),
        ));
        rest = &after[inner_start + end + close.len()..];
    }
    found
}

fn text_in(xml: &str, tag: &str) -> Option<String> {
    let (_, inner) = elements(xml, tag).into_iter().next()?;
    Some(unescape(inner.trim()))
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::*;

    const CONFIG: &str = r#"<?xml version="1.0"?>
<clientConfig version="1.1">
  <emailProvider id="example.org">
    <domain>example.org</domain>
    <displayName>Example &amp; Co</displayName>
    <incomingServer type="pop3"><hostname>pop.example.org</hostname><port>995</port><socketType>SSL</socketType></incomingServer>
    <incomingServer type="imap">
      <hostname>imap143.example.org</hostname>
      <port>143</port>
      <socketType>STARTTLS</socketType>
      <username>%EMAILADDRESS%</username>
    </incomingServer>
    <incomingServer type="imap">
      <hostname>imap.example.org</hostname>
      <port>993</port>
      <socketType>SSL</socketType>
      <username>%EMAILLOCALPART%</username>
    </incomingServer>
    <outgoingServer type="smtp"><hostname>smtp.example.org</hostname><port>465</port><socketType>SSL</socketType></outgoingServer>
  </emailProvider>
</clientConfig>"#;

    fn config(host: &str) -> String {
        CONFIG.replace("imap.example.org", host)
    }

    #[derive(Default)]
    struct FakeNet {
        pages: HashMap<String, (String, Duration)>,
        mx: HashMap<String, String>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeNet {
        fn page(mut self, url: &str, body: String, delay: Duration) -> Self {
            self.pages.insert(url.into(), (body, delay));
            self
        }

        fn mx(mut self, domain: &str, exchanger: &str) -> Self {
            self.mx.insert(domain.into(), exchanger.into());
            self
        }
    }

    impl Net for FakeNet {
        fn get(&self, url: &str) -> Option<String> {
            self.asked.lock().unwrap().push(url.into());
            let (body, delay) = self.pages.get(url)?;
            std::thread::sleep(*delay);
            Some(body.clone())
        }

        fn mx(&self, domain: &str) -> Option<String> {
            self.asked.lock().unwrap().push(format!("mx {domain}"));
            self.mx.get(domain).cloned()
        }
    }

    const OWN: &str = "https://autoconfig.example.org/mail/config-v1.1.xml";
    const WELL_KNOWN: &str = "https://example.org/.well-known/autoconfig/mail/config-v1.1.xml";
    const OVER_HTTP: &str = "http://autoconfig.example.org/mail/config-v1.1.xml";
    const LISTED: &str = "https://autoconfig.thunderbird.net/v1.1/example.org";

    fn found(net: FakeNet) -> Option<Found> {
        lookup("ada@example.org", Arc::new(net))
    }

    fn host_and_source(found: Option<Found>) -> Option<(String, Source)> {
        found.map(|found| (found.host, found.source))
    }

    #[test]
    fn the_imap_server_over_tls_is_preferred_to_starttls() {
        let found = parse(CONFIG, "ada@example.org", Source::Ispdb).unwrap();
        assert_eq!(
            found,
            Found {
                host: "imap.example.org".into(),
                port: 993,
                starttls: false,
                username: "ada".into(),
                provider: Some("Example & Co".into()),
                source: Source::Ispdb,
                smtp: Some(SmtpEndpoint {
                    host: "smtp.example.org".into(),
                    port: 465,
                    tls: TlsMode::Implicit,
                }),
            }
        );
    }

    #[test]
    fn starttls_is_taken_when_there_is_no_tls_port() {
        let xml = CONFIG.replace(
            "<socketType>SSL</socketType>\n      <username>",
            "<socketType>plain</socketType>\n      <username>",
        );
        let found = parse(&xml, "ada@example.org", Source::Ispdb).unwrap();
        assert_eq!(
            (
                found.host.as_str(),
                found.port,
                found.starttls,
                found.username.as_str()
            ),
            ("imap143.example.org", 143, true, "ada@example.org")
        );
    }

    #[test]
    fn the_smtp_server_over_starttls_is_taken_when_there_is_none_over_tls() {
        let xml = CONFIG.replace(
            "<port>465</port><socketType>SSL</socketType>",
            "<port>587</port><socketType>STARTTLS</socketType>",
        );
        let found = parse(&xml, "ada@example.org", Source::Ispdb).unwrap();
        assert_eq!(
            found.smtp,
            Some(SmtpEndpoint {
                host: "smtp.example.org".into(),
                port: 587,
                tls: TlsMode::StartTls
            })
        );
    }

    #[test]
    fn an_imap_server_without_encryption_is_never_suggested() {
        let xml = CONFIG
            .replace(
                "<socketType>SSL</socketType>\n      <username>",
                "<socketType>plain</socketType>\n      <username>",
            )
            .replace(
                "<socketType>STARTTLS</socketType>",
                "<socketType>plain</socketType>",
            );
        assert_eq!(parse(&xml, "ada@example.org", Source::Ispdb), None);
    }

    #[test]
    fn a_document_without_an_imap_server_finds_nothing() {
        assert_eq!(parse("<clientConfig/>", "ada@example.org", Source::Ispdb), None);
    }

    #[test]
    fn the_domains_own_configuration_wins_even_when_the_database_answers_first() {
        let net = FakeNet::default()
            .page(OWN, config("own.example.org"), Duration::from_millis(200))
            .page(LISTED, config("listed.example.org"), Duration::ZERO);
        assert_eq!(
            host_and_source(found(net)),
            Some(("own.example.org".into(), Source::Domain))
        );
    }

    #[test]
    fn the_well_known_location_is_the_domains_own_too() {
        let net = FakeNet::default().page(WELL_KNOWN, config("own.example.org"), Duration::ZERO);
        assert!(found(net).unwrap().trusted());
    }

    #[test]
    fn the_database_is_used_when_the_domain_has_no_configuration() {
        let net = FakeNet::default().page(LISTED, config("listed.example.org"), Duration::ZERO);
        let found = found(net).unwrap();
        assert_eq!(
            (found.host.as_str(), found.trusted()),
            ("listed.example.org", true)
        );
    }

    #[test]
    fn a_configuration_over_plain_http_is_not_trusted() {
        let net = FakeNet::default().page(OVER_HTTP, config("plain.example.org"), Duration::ZERO);
        assert!(!found(net).unwrap().trusted());
    }

    #[test]
    fn the_domains_mail_provider_is_found_through_its_mx_and_not_trusted() {
        let net = FakeNet::default()
            .mx("example.org", "aspmx.l.provider.net.")
            .page(
                "https://autoconfig.thunderbird.net/v1.1/provider.net",
                config("imap.provider.net"),
                Duration::ZERO,
            );
        let found = found(net).unwrap();
        assert_eq!(
            (found.host.as_str(), found.source.clone(), found.trusted()),
            (
                "imap.provider.net",
                Source::Mx("aspmx.l.provider.net".into()),
                false
            )
        );
    }

    #[test]
    fn a_better_answer_is_used_without_waiting_for_worse_ones() {
        let net = FakeNet::default()
            .page(OWN, config("own.example.org"), Duration::ZERO)
            .page(LISTED, config("listed.example.org"), Duration::from_secs(5));
        let started = Instant::now();
        assert!(found(net).is_some());
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn nothing_found_anywhere_finds_nothing() {
        assert_eq!(found(FakeNet::default()), None);
    }

    #[test]
    fn only_the_domain_is_sent() {
        let net = Arc::new(FakeNet::default().mx("example.org", "mx.provider.net"));
        lookup("ada.lovelace@example.org", net.clone());
        let asked = net.asked.lock().unwrap().clone();
        assert!(
            asked.len() > 4 && asked.iter().all(|asked| !asked.contains("ada")),
            "{asked:?}"
        );
    }

    #[test]
    fn an_address_whose_domain_is_not_a_plain_name_is_not_looked_up() {
        let net = Arc::new(FakeNet::default());
        for email in [
            "ada@example.org/x?",
            "ada@localhost",
            "ada",
            "ada@exa mple.org",
            "ada@-x.org",
        ] {
            assert_eq!(lookup(email, net.clone()), None, "{email}");
        }
        assert!(net.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn the_provider_of_a_mail_exchanger_is_its_last_two_labels() {
        assert_eq!(
            ["aspmx.l.google.com", "mx.example.org", "localhost"].map(provider_of),
            [Some("google.com".into()), Some("example.org".into()), None]
        );
    }
}
