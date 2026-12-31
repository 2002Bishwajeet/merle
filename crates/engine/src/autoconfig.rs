//! Finding an address's IMAP and SMTP servers (docs/prior-art/flectar.md §2.10): the domain's own
//! configuration over HTTPS, then Thunderbird's provider database (ISPDB), then the domain's own
//! configuration over plain HTTP, then the ISPDB entry of the provider that receives the domain's
//! mail (its MX). The lookups run at once, and a lower-ranked answer is used only once every
//! higher-ranked one has failed; one over plain HTTP, only once the ISPDB has said that it doesn't
//! list the domain. Only the domain is sent, never the address. Answers over plain HTTP or chosen
//! by DNS can be forged on the network, so the user confirms them before connecting.
//!
//! The ISPDB parser is ported from Overlook (MIT), `overlook-provider/src/autoconfig.rs`.

use std::sync::Arc;
use std::sync::mpsc;

use crate::{Provider, SmtpServer, TlsMode};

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

/// An IMAP server for an address, and the SMTP server that goes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub host: String,
    pub port: u16,
    pub starttls: bool,
    pub username: String,
    pub smtp: SmtpServer,
    /// The POP3 server listed beside the IMAP one.
    pub pop3: Option<Pop3Server>,
    pub provider: Option<String>,
    pub source: Source,
    /// The provider whose IMAP server this is, when it signs in with OAuth 2.0 (Gmail, Microsoft
    /// 365): it is offered instead of a password where the build has the provider's client.
    pub oauth: Option<Provider>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pop3Server {
    pub host: String,
    pub port: u16,
    pub starttls: bool,
}

impl Found {
    /// Whether the answer came over HTTPS from the domain or the provider database, so no one
    /// on the network could have chosen it.
    pub fn trusted(&self) -> bool {
        matches!(self.source, Source::Domain | Source::Ispdb)
    }
}

/// A server that couldn't be asked, or whose answer doesn't settle it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unanswered;

/// The network as autoconfig uses it. Implementations block; [`lookup`] calls them on threads
/// of their own.
pub trait Net: Send + Sync + 'static {
    /// The document at `url`, or `None` when its server says there is none. An `https` URL must not
    /// be answered over plain HTTP, redirects included.
    fn get(&self, url: &str) -> Result<Option<String>, Unanswered>;

    /// The most preferred mail exchanger of `domain`.
    fn mx(&self, domain: &str) -> Option<String>;
}

/// The IMAP and SMTP servers for `email`, or `None` when no lookup found an IMAP server. Blocks
/// until it is decided.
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
        Candidate::Get(format!("{ISPDB}{domain}"), Source::Ispdb),
        Candidate::Get(
            format!("http://autoconfig.{domain}/mail/config-v1.1.xml"),
            Source::DomainOverHttp,
        ),
        Candidate::Mx(domain),
    ];
    let count = candidates.len();
    let (answers, answered) = mpsc::channel();
    for (rank, candidate) in candidates.into_iter().enumerate() {
        let (net, answers, email) = (net.clone(), answers.clone(), email.to_owned());
        std::thread::spawn(move || drop(answers.send((rank, candidate.ask(&*net, &email)))));
    }
    let mut answers: Vec<Option<Answer>> = vec![None; count];
    while let Ok((rank, answer)) = answered.recv() {
        answers[rank] = Some(answer);
        if let Some(decided) = decided(&answers) {
            return decided;
        }
    }
    None
}

/// The servers one lookup found, or `None` when it was told that there are none.
type Answer = Result<Option<Found>, Unanswered>;

/// The rank of the provider database among the candidates of [`lookup`].
const DATABASE: usize = 2;

enum Candidate {
    Get(String, Source),
    Mx(String),
}

impl Candidate {
    fn ask(self, net: &dyn Net, email: &str) -> Answer {
        let (url, source) = match self {
            Candidate::Get(url, source) => (url, source),
            Candidate::Mx(domain) => {
                let Some(exchanger) = net.mx(&domain) else {
                    return Ok(None);
                };
                let exchanger = exchanger.trim_end_matches('.').to_ascii_lowercase();
                match provider_of(&exchanger) {
                    Some(provider) if provider != domain => {
                        (format!("{ISPDB}{provider}"), Source::Mx(exchanger))
                    }
                    _ => return Ok(None),
                }
            }
        };
        match net.get(&url)? {
            None => Ok(None),
            Some(document) => parse(&document, email, source).map(Some).ok_or(Unanswered),
        }
    }
}

/// The best answer once every better-ranked lookup has failed; `Some(None)` once all failed. Whoever
/// is on the network can answer over plain HTTP and block the rest, so that answer counts only once
/// the provider database has said that it doesn't list the domain.
fn decided(answers: &[Option<Answer>]) -> Option<Option<Found>> {
    let unlisted = answers[DATABASE] == Some(Ok(None));
    for answer in answers {
        match answer {
            None => return None,
            Some(Ok(Some(found))) if unlisted || found.source != Source::DomainOverHttp => {
                return Some(Some(found.clone()));
            }
            Some(_) => {}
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

/// The IMAP server in an autoconfig or ISPDB document (they share a format), and its SMTP server:
/// of each, the first one over TLS, else the first over STARTTLS, and so for a POP3 server it lists
/// too. Servers without encryption are never suggested. A document without an encrypted SMTP server
/// gets the one named like the IMAP server.
pub fn parse(xml: &str, email: &str, source: Source) -> Option<Found> {
    let (server, starttls) = encrypted(xml, "incomingServer", "imap")?;
    let host = text_in(server, "hostname").filter(|host| !host.is_empty())?;
    let username = username(text_in(server, "username").as_deref(), email);
    let smtp = smtp_server(xml, email).unwrap_or_else(|| SmtpServer::named_like(&host, &username));
    Some(Found {
        port: port(server, if starttls { 143 } else { 993 }),
        starttls,
        username,
        smtp,
        pop3: pop3_server(xml),
        provider: text_in(xml, "displayName").filter(|name| !name.is_empty()),
        source,
        oauth: Provider::for_host(&host),
        host,
    })
}

fn pop3_server(xml: &str) -> Option<Pop3Server> {
    let (server, starttls) = encrypted(xml, "incomingServer", "pop3")?;
    Some(Pop3Server {
        host: text_in(server, "hostname").filter(|host| !host.is_empty())?,
        port: port(server, if starttls { 110 } else { 995 }),
        starttls,
    })
}

fn smtp_server(xml: &str, email: &str) -> Option<SmtpServer> {
    let (server, starttls) = encrypted(xml, "outgoingServer", "smtp")?;
    Some(SmtpServer {
        host: text_in(server, "hostname").filter(|host| !host.is_empty())?,
        port: port(server, if starttls { 587 } else { 465 }),
        tls: if starttls {
            TlsMode::StartTls
        } else {
            TlsMode::Implicit
        },
        username: username(text_in(server, "username").as_deref(), email),
    })
}

/// The inner text of the first `<tag type="kind">` element over TLS, else of the first over
/// STARTTLS, and whether it is STARTTLS.
fn encrypted<'a>(xml: &'a str, tag: &str, kind: &str) -> Option<(&'a str, bool)> {
    let kind = format!("type=\"{kind}\"");
    let servers: Vec<&str> = elements(xml, tag)
        .into_iter()
        .filter(|(attributes, _)| attributes.contains(&kind))
        .map(|(_, server)| server)
        .collect();
    let over = |socket: &str| {
        servers.iter().copied().find(|server| {
            text_in(server, "socketType").is_some_and(|value| value.eq_ignore_ascii_case(socket))
        })
    };
    match over("SSL") {
        Some(server) => Some((server, false)),
        None => Some((over("STARTTLS")?, true)),
    }
}

fn port(server: &str, default: u16) -> u16 {
    text_in(server, "port")
        .and_then(|port| port.parse().ok())
        .unwrap_or(default)
}

fn username(template: Option<&str>, email: &str) -> String {
    match template {
        Some("%EMAILLOCALPART%") => email.split('@').next().unwrap_or(email).to_owned(),
        Some(other) if !other.is_empty() && !other.contains('%') => other.to_owned(),
        _ => email.to_owned(),
    }
}

/// `(attributes, inner text)` of every `<tag …>…</tag>` element, in document order.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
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
        found.push((&after[..gt], &after[inner_start..inner_start + end]));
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
        /// What the URLs start with whose servers can't be reached.
        blocked: Option<&'static str>,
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

        fn blocking(self, start: &'static str) -> Self {
            Self {
                blocked: Some(start),
                ..self
            }
        }
    }

    impl Net for FakeNet {
        fn get(&self, url: &str) -> Result<Option<String>, Unanswered> {
            self.asked.lock().map_err(|_| Unanswered)?.push(url.into());
            if self.blocked.is_some_and(|start| url.starts_with(start)) {
                return Err(Unanswered);
            }
            Ok(self.pages.get(url).map(|(body, delay)| {
                std::thread::sleep(*delay);
                body.clone()
            }))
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
                smtp: SmtpServer {
                    host: "smtp.example.org".into(),
                    port: 465,
                    tls: TlsMode::Implicit,
                    username: "ada@example.org".into(),
                },
                pop3: Some(Pop3Server {
                    host: "pop.example.org".into(),
                    port: 995,
                    starttls: false,
                }),
                provider: Some("Example & Co".into()),
                source: Source::Ispdb,
                oauth: None,
            }
        );
    }

    #[test]
    fn gmail_and_office365_servers_sign_in_with_oauth() {
        let found = |imap: &str, smtp: &str| {
            let xml = config(imap).replace("smtp.example.org", smtp);
            parse(&xml, "ada@example.org", Source::Ispdb).map(|found| (found.oauth, found.smtp.host))
        };
        assert_eq!(
            [
                found("imap.gmail.com", "smtp.gmail.com"),
                found("outlook.office365.com", "smtp.office365.com"),
                found("imap.example.org", "smtp.example.org"),
            ],
            [
                Some((Some(Provider::Google), "smtp.gmail.com".into())),
                Some((Some(Provider::Microsoft), "smtp.office365.com".into())),
                Some((None, "smtp.example.org".into())),
            ]
        );
    }

    const OUTGOING: &str = r#"<outgoingServer type="smtp"><hostname>smtp.example.org</hostname><port>465</port><socketType>SSL</socketType></outgoingServer>"#;

    /// [`CONFIG`] with `outgoing` for its outgoing servers.
    fn sending_through(outgoing: &str) -> String {
        CONFIG.replace(OUTGOING, outgoing)
    }

    fn smtp_in(xml: &str) -> SmtpServer {
        parse(xml, "ada@example.org", Source::Ispdb).unwrap().smtp
    }

    #[test]
    fn the_smtp_server_over_starttls_is_taken_when_there_is_no_tls_one() {
        let xml = sending_through(
            r#"<outgoingServer type="smtp"><hostname>plain.example.org</hostname><socketType>plain</socketType></outgoingServer>
<outgoingServer type="smtp"><hostname>out.example.net</hostname><port>587</port><socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></outgoingServer>"#,
        );
        assert_eq!(
            smtp_in(&xml),
            SmtpServer {
                host: "out.example.net".into(),
                port: 587,
                tls: TlsMode::StartTls,
                username: "ada".into(),
            }
        );
    }

    #[test]
    fn the_smtp_server_over_tls_is_preferred_and_its_port_defaults_to_465() {
        let xml = sending_through(
            r#"<outgoingServer type="smtp"><hostname>starttls.example.net</hostname><socketType>STARTTLS</socketType></outgoingServer>
<outgoingServer type="smtp"><hostname>tls.example.net</hostname><socketType>SSL</socketType></outgoingServer>"#,
        );
        let smtp = smtp_in(&xml);
        assert_eq!(
            (smtp.host.as_str(), smtp.port, smtp.tls),
            ("tls.example.net", 465, TlsMode::Implicit)
        );
    }

    #[test]
    fn a_document_without_an_encrypted_smtp_server_gets_the_smtp_server_named_like_the_imap_one() {
        let unencrypted = sending_through(
            r#"<outgoingServer type="smtp"><hostname>out.example.net</hostname><port>25</port><socketType>plain</socketType></outgoingServer>"#,
        );
        assert_eq!(
            [smtp_in(&unencrypted), smtp_in(&sending_through(""))],
            [
                SmtpServer::named_like("imap.example.org", "ada"),
                SmtpServer::named_like("imap.example.org", "ada")
            ]
        );
    }

    /// [`config`] whose SMTP server is `smtp_host`, a name no guess would give.
    fn config_sending_through(host: &str, smtp_host: &str) -> String {
        config(host).replace("smtp.example.org", smtp_host)
    }

    #[test]
    fn the_domains_own_answer_brings_its_smtp_server() {
        let net = FakeNet::default().page(
            OWN,
            config_sending_through("own.example.org", "out.own.example.net"),
            Duration::ZERO,
        );
        assert_eq!(found(net).unwrap().smtp.host, "out.own.example.net");
    }

    #[test]
    fn the_databases_answer_brings_its_smtp_server() {
        let net = FakeNet::default().page(
            LISTED,
            config_sending_through("listed.example.org", "out.listed.example.net"),
            Duration::ZERO,
        );
        assert_eq!(found(net).unwrap().smtp.host, "out.listed.example.net");
    }

    #[test]
    fn an_answer_without_an_smtp_server_gets_the_guessed_one() {
        let net = FakeNet::default().page(
            LISTED,
            sending_through("").replace("imap.example.org", "imap.listed.example.org"),
            Duration::ZERO,
        );
        assert_eq!(
            found(net).unwrap().smtp,
            SmtpServer::named_like("imap.listed.example.org", "ada")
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
    fn the_database_outranks_the_domains_configuration_over_plain_http() {
        let net = FakeNet::default()
            .page(OVER_HTTP, config("plain.example.org"), Duration::ZERO)
            .page(LISTED, config("listed.example.org"), Duration::from_millis(200));
        assert_eq!(
            host_and_source(found(net)),
            Some(("listed.example.org".into(), Source::Ispdb))
        );
    }

    #[test]
    fn a_configuration_over_plain_http_counts_once_the_database_says_it_lists_none_and_is_not_trusted() {
        let net = FakeNet::default().page(OVER_HTTP, config("plain.example.org"), Duration::ZERO);
        let found = found(net).unwrap();
        assert_eq!(
            (found.host.as_str(), found.trusted()),
            ("plain.example.org", false)
        );
    }

    #[test]
    fn a_configuration_over_plain_http_does_not_count_while_the_database_has_not_answered() {
        let over_http = || FakeNet::default().page(OVER_HTTP, config("plain.example.org"), Duration::ZERO);
        let unreadable = over_http().page(LISTED, "<html/>".into(), Duration::ZERO);
        for net in [
            over_http().blocking("https://"),
            over_http().blocking(LISTED),
            unreadable,
        ] {
            assert_eq!(found(net), None);
        }
    }

    #[test]
    fn a_configuration_over_plain_http_counts_when_only_the_domain_cannot_be_reached_over_https() {
        let net = FakeNet::default()
            .page(OVER_HTTP, config("plain.example.org"), Duration::ZERO)
            .blocking("https://autoconfig.example.org");
        assert_eq!(
            host_and_source(found(net)),
            Some(("plain.example.org".into(), Source::DomainOverHttp))
        );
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

    /// What is found while a worse answer is still five seconds away, and how long that took.
    fn found_before_a_worse_answer() -> (Option<(String, Source)>, Duration) {
        let net = FakeNet::default()
            .page(OWN, config("own.example.org"), Duration::ZERO)
            .page(LISTED, config("listed.example.org"), Duration::from_secs(5));
        let started = Instant::now();
        let chosen = host_and_source(found(net));
        (chosen, started.elapsed())
    }

    #[test]
    fn a_better_answer_is_used_without_waiting_for_worse_ones() {
        let (chosen, _) = found_before_a_worse_answer();
        assert_eq!(chosen, Some(("own.example.org".into(), Source::Domain)));
    }

    #[test]
    fn perf_a_better_answer_is_used_without_waiting_for_worse_ones() {
        let (_, took) = found_before_a_worse_answer();
        assert!(took < Duration::from_secs(2), "{took:?}");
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
