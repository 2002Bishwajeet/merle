//! Which servers an address gets and sends its mail at: looked up, or typed.

use std::net::ToSocketAddrs;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use engine::autoconfig::{Found, Source, lookup};
use engine::{Provider, TlsMode};
use mail_service::autoconfig::HttpNet;

use crate::{MailError, Servers};

/// IMAP over TLS from the start, the only way the engine speaks it.
const IMAPS_PORT: u16 = 993;
/// The one SMTP port that speaks TLS from the start; the others turn to it after connecting.
const SMTPS_PORT: u16 = 465;

/// What was found for an address.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundServers {
    /// `None` when they have to be typed.
    pub servers: Option<Servers>,
    /// What to tell before a password goes anywhere: that nothing was found, or that someone on the network could
    /// have chosen these.
    pub warning: Option<String>,
    /// Google's, which has a page of its own for making app passwords.
    pub is_google: bool,
}

/// The servers as a form shows them and the user types them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerForm {
    pub imap_host: String,
    pub imap_port: String,
    /// Empty for the email address.
    pub username: String,
    pub smtp_host: String,
    pub smtp_port: String,
}

/// What to correct before signing in. The apps get its words, and by its case the field they belong under.
#[derive(Debug, PartialEq, Eq, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum FormError {
    #[error("Enter your email address, like ada@example.org.")]
    Email,
    #[error("Enter the app password.")]
    Password,
    #[error("Enter the IMAP server, like imap.example.org.")]
    ImapHost,
    #[error("The IMAP port is a number, usually 993.")]
    ImapPort,
    #[error("Enter the SMTP server, like smtp.example.org.")]
    SmtpHost,
    #[error("The SMTP port is a number, usually 465.")]
    SmtpPort,
}

/// Looks up the servers of `email`: its domain's own answer, then Thunderbird's list of providers. Only the
/// domain is sent. Takes up to ten seconds or so.
#[uniffi::export]
pub fn find_servers(email: &str) -> Result<FoundServers, MailError> {
    let email = email.trim();
    match lookup(email, Arc::new(HttpNet::new())) {
        None if offline() => Err(MailError::Offline),
        found => offered(found, email),
    }
}

pub(crate) fn offline() -> bool {
    answers_yes_within(Duration::from_secs(2), || {
        ("autoconfig.thunderbird.net", 443).to_socket_addrs().is_err()
    })
}

/// A name server that never answers can hold a look-up for a minute, and that isn't proof of being offline.
fn answers_yes_within(limit: Duration, ask: impl FnOnce() -> bool + Send + 'static) -> bool {
    let (answer, answered) = mpsc::channel();
    std::thread::spawn(move || drop(answer.send(ask())));
    answered.recv_timeout(limit).unwrap_or(false)
}

/// The address typed, without the spaces a keyboard adds around it.
#[uniffi::export]
pub fn check_email(typed: &str) -> Result<String, FormError> {
    let email = typed.trim();
    match email.rsplit_once('@') {
        Some((name, domain))
            if !name.is_empty() && !domain.is_empty() && !email.contains(char::is_whitespace) =>
        {
            Ok(email.to_owned())
        }
        _ => Err(FormError::Email),
    }
}

/// Refuses an empty password before a server does.
#[uniffi::export]
pub fn check_password(password: &str) -> Result<(), FormError> {
    match password {
        "" => Err(FormError::Password),
        _ => Ok(()),
    }
}

/// `servers` as the form shows them; without any, a form to fill in.
#[uniffi::export]
pub fn server_form(email: &str, servers: Option<Servers>) -> ServerForm {
    match servers {
        Some(servers) => ServerForm {
            username: match servers.username.eq_ignore_ascii_case(email) {
                true => String::new(),
                false => servers.username,
            },
            imap_host: servers.imap_host,
            imap_port: servers.imap_port.to_string(),
            smtp_host: servers.smtp_host,
            smtp_port: servers.smtp_port.to_string(),
        },
        None => ServerForm {
            imap_host: String::new(),
            imap_port: IMAPS_PORT.to_string(),
            username: String::new(),
            smtp_host: String::new(),
            smtp_port: SMTPS_PORT.to_string(),
        },
    }
}

/// The servers `form` names for `email`, once `password` and everything in it can be used. What `found` says of an
/// SMTP server still in the form holds: how it turns to TLS, and a username of its own.
#[uniffi::export]
pub fn check_form(
    email: &str,
    password: &str,
    form: &ServerForm,
    found: Option<Servers>,
) -> Result<Servers, FormError> {
    check_password(password)?;
    let host = |typed: &str, error| match typed.trim() {
        host if host.is_empty() || host.contains(char::is_whitespace) => Err(error),
        host => Ok(host.to_owned()),
    };
    let port = |typed: &str, error| match typed.trim().parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(error),
    };
    let username = match form.username.trim() {
        "" => email.to_owned(),
        username => username.to_owned(),
    };
    let imap_host = host(&form.imap_host, FormError::ImapHost)?;
    let imap_port = port(&form.imap_port, FormError::ImapPort)?;
    let smtp_host = host(&form.smtp_host, FormError::SmtpHost)?;
    let smtp_port = port(&form.smtp_port, FormError::SmtpPort)?;
    let found = found.filter(|found| found.smtp_host == smtp_host && found.smtp_port == smtp_port);
    let (smtp_starttls, smtp_username) = match found {
        Some(found) if found.username == username => (found.smtp_starttls, found.smtp_username),
        Some(found) => (found.smtp_starttls, username.clone()),
        None => (smtp_port != SMTPS_PORT, username.clone()),
    };
    Ok(Servers {
        imap_host,
        imap_port,
        username,
        smtp_host,
        smtp_port,
        smtp_starttls,
        smtp_username,
    })
}

fn offered(found: Option<Found>, email: &str) -> Result<FoundServers, MailError> {
    let domain = email.rsplit('@').next().unwrap_or_default();
    let Some(found) = found else {
        return Ok(FoundServers {
            servers: None,
            warning: Some(format!(
                "Merle found no settings for {domain}. Your provider's help pages list them."
            )),
            is_google: false,
        });
    };
    if found.oauth == Some(Provider::Microsoft) {
        return Err(MailError::NeedsBrowser);
    }
    let warning = match &found.source {
        _ if found.trusted() => None,
        Source::Mx(exchanger) => Some(format!(
            "Guessed from {domain}'s mail server, {exchanger}. Someone on the network could have changed it, so \
             check it with your provider."
        )),
        _ => Some(format!(
            "{domain} sent these settings over an unencrypted connection. Someone on the network could have \
             changed them, so check them with your provider."
        )),
    };
    Ok(FoundServers {
        warning,
        is_google: found.oauth == Some(Provider::Google),
        servers: Some(Servers {
            imap_host: found.host,
            imap_port: if found.starttls { IMAPS_PORT } else { found.port },
            username: found.username,
            smtp_host: found.smtp.host,
            smtp_port: found.smtp.port,
            smtp_starttls: found.smtp.tls == TlsMode::StartTls,
            smtp_username: found.smtp.username,
        }),
    })
}

#[cfg(test)]
mod tests {
    use engine::autoconfig::parse;

    use super::*;

    const EMAIL: &str = "bea@example.org";

    fn found_at(host: &str, imap: (u16, &str), source: Source) -> Result<FoundServers, MailError> {
        let (port, socket) = imap;
        let xml = format!(
            "<clientConfig><emailProvider id=\"example.org\">\
             <incomingServer type=\"imap\"><hostname>{host}</hostname><port>{port}</port>\
             <socketType>{socket}</socketType><username>%EMAILADDRESS%</username></incomingServer>\
             <outgoingServer type=\"smtp\"><hostname>smtp.example.org</hostname><port>587</port>\
             <socketType>STARTTLS</socketType><username>%EMAILLOCALPART%</username></outgoingServer>\
             </emailProvider></clientConfig>"
        );
        offered(parse(&xml, EMAIL, source), EMAIL)
    }

    fn found(imap: (u16, &str), source: Source) -> FoundServers {
        found_at("imap.example.org", imap, source).unwrap()
    }

    #[test]
    fn a_network_that_never_answers_does_not_hold_up_signing_in() {
        let (_held, never) = mpsc::channel::<bool>();
        assert!(!answers_yes_within(Duration::from_millis(10), move || {
            never.recv().unwrap_or(true)
        }));
        assert!(answers_yes_within(Duration::from_secs(60), || true));
        assert!(!answers_yes_within(Duration::from_secs(60), || false));
    }

    #[test]
    fn a_providers_own_answer_is_taken_as_it_is() {
        let found = found((993, "SSL"), Source::Ispdb);
        assert_eq!((found.warning, found.is_google), (None, false));
        let servers = found.servers.unwrap();
        assert_eq!(
            (servers.imap_host.as_str(), servers.imap_port),
            ("imap.example.org", 993)
        );
        assert_eq!((servers.smtp_port, servers.smtp_starttls), (587, true));
        assert_eq!(
            (servers.username.as_str(), servers.smtp_username.as_str()),
            (EMAIL, "bea")
        );
    }

    #[test]
    fn a_provider_with_a_page_of_its_own_is_named() {
        let google = found_at("imap.gmail.com", (993, "SSL"), Source::Ispdb);
        assert!(google.unwrap().is_google);
        let microsoft = found_at("outlook.office365.com", (993, "SSL"), Source::Ispdb);
        assert!(matches!(microsoft, Err(MailError::NeedsBrowser)), "{microsoft:?}");
    }

    #[test]
    fn a_server_that_lists_starttls_is_asked_on_the_tls_port() {
        let servers = found((143, "STARTTLS"), Source::Domain).servers.unwrap();
        assert_eq!(servers.imap_port, 993);
    }

    #[test]
    fn servers_nobody_lists_are_to_be_typed() {
        let nothing = offered(None, EMAIL).unwrap();
        assert_eq!(nothing.servers, None);
        assert!(nothing.warning.unwrap().contains("no settings for example.org"));
    }

    #[test]
    fn an_answer_the_network_could_have_forged_says_so() {
        let plain = found((993, "SSL"), Source::DomainOverHttp).warning.unwrap();
        assert!(
            plain.starts_with("example.org sent these settings over an unencrypted"),
            "{plain}"
        );
        let guessed = found((993, "SSL"), Source::Mx("mx.host.example".to_owned()))
            .warning
            .unwrap();
        assert!(guessed.contains("mx.host.example"), "{guessed}");
    }

    #[test]
    fn an_address_needs_a_name_and_a_domain() {
        assert_eq!(check_email("  bea@example.org \n").as_deref(), Ok(EMAIL));
        for typed in ["", "bea", "@example.org", "bea@", "bea moreau@example.org"] {
            assert_eq!(check_email(typed), Err(FormError::Email), "{typed:?}");
        }
    }

    #[test]
    fn what_was_found_comes_back_from_the_form_unchanged() {
        let servers = found((993, "SSL"), Source::Ispdb).servers.unwrap();
        let form = server_form(EMAIL, Some(servers.clone()));
        assert_eq!(form.username, "", "the same as the address");
        assert_eq!(
            check_form(EMAIL, "secret", &form, Some(servers.clone())),
            Ok(servers)
        );
    }

    #[test]
    fn a_typed_form_names_the_field_to_correct() {
        let typed = ServerForm {
            imap_host: " imap.example.org ".to_owned(),
            imap_port: "993".to_owned(),
            username: "bea".to_owned(),
            smtp_host: "smtp.example.org".to_owned(),
            smtp_port: "587".to_owned(),
        };
        let check = |change: fn(&mut ServerForm)| {
            let mut form = typed.clone();
            change(&mut form);
            check_form(EMAIL, "secret", &form, None)
        };
        let servers = check(|_| {}).unwrap();
        assert_eq!(
            (servers.imap_host.as_str(), servers.smtp_starttls),
            ("imap.example.org", true)
        );
        assert_eq!(
            (servers.username.as_str(), servers.smtp_username.as_str()),
            ("bea", "bea")
        );
        assert!(
            !check(|form| form.smtp_port = "465".to_owned())
                .unwrap()
                .smtp_starttls
        );

        assert_eq!(check_form(EMAIL, "", &typed, None), Err(FormError::Password));
        assert_eq!(check(|form| form.imap_host.clear()), Err(FormError::ImapHost));
        assert_eq!(
            check(|form| form.imap_port = "0".to_owned()),
            Err(FormError::ImapPort)
        );
        assert_eq!(
            check(|form| form.smtp_host = "a b".to_owned()),
            Err(FormError::SmtpHost)
        );
        assert_eq!(
            check(|form| form.smtp_port = "65536".to_owned()),
            Err(FormError::SmtpPort)
        );
        let empty = server_form(EMAIL, None);
        assert_eq!(
            (empty.imap_port.as_str(), empty.smtp_port.as_str()),
            ("993", "465")
        );
    }
}
