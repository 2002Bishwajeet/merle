//! SMTP submission with `lettre` over rustls (ADR-0002), and building outgoing mail with the
//! mime crate.

use std::net::IpAddr;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
pub use engine::SmtpServer;
use engine::oauth::Grant;
use engine::{Address, Credential, Error, Outgoing, Result, Secret, TlsMode, Transport};
use lettre::address::Envelope;
use lettre::transport::smtp::authentication::{Credentials, DEFAULT_MECHANISMS};
use lettre::transport::smtp::client::{AsyncSmtpConnection, Tls, TlsParameters, TlsParametersBuilder};
use lettre::transport::smtp::commands::{Data, Ehlo, Mail, Rcpt};
use lettre::transport::smtp::extension::{ClientId, Extension, MailBodyParameter, MailParameter};
use lettre::transport::smtp::response::Severity;
use mail_mime::{Draft, build_message};

/// How long the server gets to let us log in, and to answer each command after that.
const TIMEOUT: Duration = Duration::from_secs(60);
/// How long a message may take to go out and be answered: a large one crosses a slow link in minutes.
const MESSAGE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How long the server gets to answer our goodbye, which changes nothing.
const QUIT_TIMEOUT: Duration = Duration::from_secs(5);

/// An SMTP submission client. It opens a connection per message and keeps none open.
pub struct Smtp {
    host: String,
    port: u16,
    tls: Tls,
    username: String,
    credential: Credential,
}

impl Smtp {
    /// Logs in with `credential` (an app password or an OAuth grant), trusting certificates that
    /// chain to the Mozilla root store. [`TlsMode::Plain`] is refused for any server but one on this
    /// machine, so the credential never crosses the network in clear text.
    pub fn new(server: &SmtpServer, credential: &Credential) -> Result<Self> {
        Self::build(server, credential, TlsParameters::builder(server.host.clone()))
    }

    /// Skips certificate checks. Only for the local test fixture's self-signed certificate.
    #[cfg(feature = "testing")]
    pub fn accepting_any_certificate(server: &SmtpServer, credential: &Credential) -> Result<Self> {
        let tls = TlsParameters::builder(server.host.clone())
            .dangerous_accept_invalid_certs(true)
            .dangerous_accept_invalid_hostnames(true);
        Self::build(server, credential, tls)
    }

    fn build(server: &SmtpServer, credential: &Credential, tls: TlsParametersBuilder) -> Result<Self> {
        let tls = tls.build_rustls().map_err(|e| Error::Protocol(e.to_string()))?;
        let tls = match server.tls {
            TlsMode::Implicit => Tls::Wrapper(tls),
            TlsMode::StartTls => Tls::Required(tls),
            TlsMode::Plain if is_loopback(&server.host) => Tls::None,
            TlsMode::Plain => {
                return Err(Error::Protocol(
                    "SMTP needs TLS or STARTTLS to send a password".into(),
                ));
            }
        };
        Ok(Self {
            host: server.host.clone(),
            port: server.port,
            tls,
            username: server.username.clone(),
            credential: credential.clone(),
        })
    }

    /// Logs in and closes the connection, which checks the server and the login without sending
    /// anything.
    pub async fn sign_in(&self) -> Result<()> {
        quit(self.connect().await?).await;
        Ok(())
    }

    /// A connection, encrypted as the server asks and logged in.
    async fn connect(&self) -> Result<AsyncSmtpConnection> {
        in_time(TIMEOUT, Box::pin(self.log_in())).await?
    }

    async fn log_in(&self) -> Result<AsyncSmtpConnection> {
        let hello = ClientId::default();
        let implicit = match &self.tls {
            Tls::Wrapper(tls) => Some(tls.clone()),
            _ => None,
        };
        let address = (self.host.as_str(), self.port);
        let mut connection =
            AsyncSmtpConnection::connect_tokio1(address, Some(TIMEOUT), &hello, implicit, None)
                .await
                .map_err(engine_error)?;
        if let Tls::Required(tls) = &self.tls {
            connection
                .starttls(tls.clone(), &hello)
                .await
                .map_err(engine_error)?;
        }
        match &self.credential {
            Credential::Password(password) => {
                let credentials = Credentials::new(self.username.clone(), password.expose().to_owned());
                connection
                    .auth(DEFAULT_MECHANISMS, &credentials)
                    .await
                    .map_err(engine_error)?;
            }
            Credential::OAuth(grant) => self.authenticate(&mut connection, &hello, grant).await?,
        }
        Ok(connection)
    }

    /// Logs in with an OAuth access token: RFC 7628 OAUTHBEARER where the server offers it, else
    /// Google's XOAUTH2. A token the server refuses is refreshed and tried once more.
    async fn authenticate(
        &self,
        connection: &mut AsyncSmtpConnection,
        hello: &ClientId,
        grant: &Grant,
    ) -> Result<()> {
        // lettre drops the mechanisms it lacks from what it read of EHLO, so ask again.
        let ehlo = connection
            .command(Ehlo::new(hello.clone()))
            .await
            .map_err(engine_error)?;
        let bearer = ehlo.message().any(|line| {
            let mut words = line.split([' ', '=']);
            words.next().is_some_and(|word| word.eq_ignore_ascii_case("AUTH"))
                && words.any(|word| word.eq_ignore_ascii_case("OAUTHBEARER"))
        });
        let token = access_token(grant).await?;
        match self.offer_token(connection, bearer, token.expose()).await {
            Err(Error::Auth(_)) => {
                grant.refused();
                let token = access_token(grant).await?;
                self.offer_token(connection, bearer, token.expose()).await
            }
            signed_in => signed_in,
        }
    }

    async fn offer_token(
        &self,
        connection: &mut AsyncSmtpConnection,
        bearer: bool,
        token: &str,
    ) -> Result<()> {
        let (mechanism, response) = match bearer {
            true => (
                "OAUTHBEARER",
                oauthbearer(&self.username, &self.host, self.port, token),
            ),
            false => ("XOAUTH2", xoauth2(&self.username, token)),
        };
        let command = format!("AUTH {mechanism} {}", STANDARD.encode(response));
        let reply = connection.command(Line(&command)).await.map_err(engine_error)?;
        if !reply.has_code(334) {
            return Ok(());
        }
        // A refusal explained in a challenge, which the client ends with `%x01` (RFC 7628
        // §3.2.3) or, for XOAUTH2, an empty line; the server then answers 535.
        let end = if bearer { "AQ==" } else { "" };
        match connection.command(Line(end)).await {
            Ok(_) => Err(Error::Auth(format!("{mechanism} refused the token"))),
            Err(error) => Err(engine_error(error)),
        }
    }
}

/// `grant`'s access token, from a thread that may block while it is refreshed.
async fn access_token(grant: &Grant) -> Result<Secret> {
    let grant = grant.clone();
    tokio::task::spawn_blocking(move || grant.access_token())
        .await
        .map_err(|e| Error::Network(e.to_string()))?
}

/// The SASL XOAUTH2 initial response, before base64.
fn xoauth2(user: &str, token: &str) -> String {
    format!("user={user}\x01auth=Bearer {token}\x01\x01")
}

/// The SASL OAUTHBEARER initial response, before base64 (RFC 7628 §3.1): its GS2 header names
/// the user with `=` and `,` escaped (RFC 5801 §4).
fn oauthbearer(user: &str, host: &str, port: u16, token: &str) -> String {
    let user = user.replace('=', "=3D").replace(',', "=2C");
    format!("n,a={user},\x01host={host}\x01port={port}\x01auth=Bearer {token}\x01\x01")
}

/// One line of an AUTH exchange lettre has no mechanism for.
struct Line<'a>(&'a str);

impl std::fmt::Display for Line<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}\r\n", self.0)
    }
}

impl Transport for Smtp {
    async fn send(
        &mut self,
        message: &Outgoing,
        point_of_no_return: &mut (dyn FnMut() + Send),
    ) -> Result<()> {
        let envelope = envelope(message)?;
        let mut connection = self.connect().await?;
        let sent = submit(&mut connection, &envelope, &message.message, point_of_no_return).await;
        quit(connection).await;
        sent
    }
}

/// `work`, or [`Error::Network`] once `limit` has passed without it finishing.
async fn in_time<T>(limit: Duration, work: impl Future<Output = T>) -> Result<T> {
    tokio::time::timeout(limit, work)
        .await
        .map_err(|_| Error::Network(format!("no answer within {limit:?}")))
}

async fn quit(mut connection: AsyncSmtpConnection) {
    in_time(QUIT_TIMEOUT, connection.abort()).await.ok();
}

/// Whether `host` is this machine, the only one a password may go to in clear text.
pub fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse().is_ok_and(|ip: IpAddr| ip.is_loopback())
}

/// MAIL, RCPT and DATA as lettre's `AsyncSmtpConnection::send` makes them (MIT), but with the
/// message streamed through [`Ending`], so `point_of_no_return` runs before the end-of-data
/// marker goes out (RFC 5321 §4.1.1.4). Past it, only an answer from the server says whether the
/// message was taken: anything else leaves it [`Error::Uncertain`].
async fn submit(
    connection: &mut AsyncSmtpConnection,
    envelope: &Envelope,
    message: &[u8],
    point_of_no_return: &mut (dyn FnMut() + Send),
) -> Result<()> {
    let server = connection.server_info();
    let mut options = Vec::new();
    let mut addresses = envelope.from().into_iter().chain(envelope.to());
    if addresses.any(|address| !<lettre::Address as AsRef<str>>::as_ref(address).is_ascii()) {
        if !server.supports_feature(Extension::SmtpUtfEight) {
            return Err(Error::Rejected(
                "the server takes no addresses beyond ASCII (SMTPUTF8)".into(),
            ));
        }
        options.push(MailParameter::SmtpUtfEight);
    }
    if !message.is_ascii() {
        if !server.supports_feature(Extension::EightBitMime) {
            return Err(Error::Rejected(
                "the server takes no 8-bit text (8BITMIME)".into(),
            ));
        }
        options.push(MailParameter::Body(MailBodyParameter::EightBitMime));
    }
    let mail = connection.command(Mail::new(envelope.from().cloned(), options));
    in_time(TIMEOUT, mail).await?.map_err(engine_error)?;
    for recipient in envelope.to() {
        let rcpt = connection.command(Rcpt::new(recipient.clone(), Vec::new()));
        in_time(TIMEOUT, rcpt).await?.map_err(engine_error)?;
    }
    let data = in_time(TIMEOUT, connection.command(Data))
        .await?
        .map_err(engine_error)?;
    if data.code().severity != Severity::PositiveIntermediate {
        return Err(Error::Protocol(format!(
            "unexpected reply {} to DATA",
            data.code()
        )));
    }
    let mut passed = false;
    let answer = {
        let mut noting = || {
            passed = true;
            point_of_no_return();
        };
        let ending = Ending {
            message: Some(message),
            point_of_no_return: &mut noting,
        };
        in_time(MESSAGE_TIMEOUT, connection.message_iter(ending)).await
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(late) if passed => return Err(Error::Uncertain(late.to_string())),
        Err(late) => return Err(late),
    };
    match answer {
        Ok(answer) if answer.code().severity == Severity::PositiveCompletion => Ok(()),
        Ok(answer) => Err(Error::Uncertain(format!("unexpected reply {}", answer.code()))),
        Err(error) if error.status().is_some() || !passed => Err(engine_error(error)),
        Err(error) => Err(Error::Uncertain(error.to_string())),
    }
}

/// The message as one part, then the point of no return as it ends: lettre writes the
/// end-of-data marker once the parts run out.
struct Ending<'a, 'b> {
    message: Option<&'a [u8]>,
    point_of_no_return: &'b mut (dyn FnMut() + Send),
}

impl<'a> Iterator for Ending<'a, '_> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let part = self.message.take();
        if part.is_none() {
            (self.point_of_no_return)();
        }
        part
    }
}

/// `draft` built into RFC 5322 bytes, addressed to its To and Cc and to `bcc`, who receive it
/// without appearing in it.
pub fn outgoing(draft: &Draft, bcc: &[Address]) -> Outgoing {
    Outgoing {
        from: draft.from.email.clone(),
        recipients: draft
            .to
            .iter()
            .chain(&draft.cc)
            .chain(bcc)
            .map(|a| a.email.clone())
            .collect(),
        message: build_message(draft),
    }
}

/// Whether the provider behind `smtp_host` files submitted mail in Sent itself, in which case
/// appending a copy would duplicate it.
pub fn server_saves_sent(smtp_host: &str) -> bool {
    // Gmail and Outlook.com / Microsoft 365 copy SMTP submissions to Sent.
    const SAVING: [&str; 4] = [
        "smtp.gmail.com",
        "smtp.googlemail.com",
        "smtp.office365.com",
        "smtp-mail.outlook.com",
    ];
    let host = smtp_host.trim_end_matches('.');
    SAVING.iter().any(|h| h.eq_ignore_ascii_case(host))
}

fn envelope(message: &Outgoing) -> Result<Envelope> {
    let parse = |address: &str| {
        address
            .parse::<lettre::Address>()
            .map_err(|e| Error::Rejected(format!("{address}: {e}")))
    };
    let recipients = message
        .recipients
        .iter()
        .map(|r| parse(r))
        .collect::<Result<Vec<_>>>()?;
    Envelope::new(Some(parse(&message.from)?), recipients).map_err(|e| Error::Rejected(e.to_string()))
}

/// RFC 5321 §4.2.1: 4yz replies are transient and 5yz permanent; 530, 534 and 535 refuse the
/// login (RFC 4954 §6). 421 closes the connection (RFC 5321 §3.8) and 454 is a temporary
/// login or TLS failure (RFC 4954 §6, RFC 3207 §4), so neither is about the message: the
/// server is busy when its words say so, or when a 421 carries an X.7 policy code (RFC 3463
/// §3.8), as Gmail's `421 4.7.0 Try again later, closing connection` does, and else the
/// connection failed. Any other transient reply, X.7 or not, turns away only this message, as
/// greylisting's `450 4.7.1` does.
#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn engine_error(error: lettre::transport::smtp::Error) -> Error {
    let reply = error.to_string();
    match error.status().map(u16::from) {
        Some(530 | 534 | 535) => Error::Auth(reply),
        _ if error.is_permanent() => Error::Rejected(reply),
        Some(status @ (421 | 454)) => {
            engine::server_busy(&reply).unwrap_or_else(|| match status == 421 && reply.contains(" 4.7.") {
                true => Error::Busy {
                    reason: reply,
                    wait: None,
                },
                false => Error::Network(reply),
            })
        }
        _ if error.is_transient() => Error::Deferred(reply),
        _ if error.is_client() || error.is_response() || error.is_tls() => Error::Protocol(reply),
        _ => failed_tls(&error, &reply).unwrap_or(Error::Network(reply)),
    }
}

/// What went wrong with TLS, which lettre reports as a connection error: a refused certificate or a garbled
/// handshake. rustls surfaces these as `InvalidData`; retrying won't fix them.
fn failed_tls(error: &(dyn std::error::Error + 'static), reply: &str) -> Option<Error> {
    let mut source = error.source();
    while let Some(cause) = source {
        if let Some(io) = cause.downcast_ref::<std::io::Error>()
            && io.kind() == std::io::ErrorKind::InvalidData
        {
            let refused = io.get_ref().and_then(|tls| tls.downcast_ref::<rustls::Error>());
            return Some(match refused {
                Some(rustls::Error::InvalidCertificate(_)) => Error::Certificate(reply.to_owned()),
                _ => Error::Protocol(reply.to_owned()),
            });
        }
        source = cause.source();
    }
    None
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc;
    use std::thread;

    use mail_mime::{NewAttachment, parse};

    use super::*;

    fn addr(email: &str) -> Address {
        Address {
            name: None,
            email: email.to_owned(),
        }
    }

    fn draft() -> Draft {
        Draft {
            from: addr("ada@example.org"),
            to: vec![addr("bob@example.org")],
            cc: vec![addr("cy@example.org")],
            subject: "Engines".into(),
            text: "Notes attached.\n".into(),
            signature: String::new(),
            quoted: String::new(),
            in_reply_to: None,
            references: Vec::new(),
            reply_to: None,
            rich: false,
            quoted_html: String::new(),
            written_html: String::new(),
            inline: Vec::new(),
            attachments: vec![NewAttachment {
                name: "notes.txt".into(),
                content_type: "text/plain".into(),
                data: b"G".to_vec(),
            }],
        }
    }

    fn password() -> Credential {
        Credential::Password("app-password".into())
    }

    fn server(port: u16) -> SmtpServer {
        SmtpServer {
            host: "127.0.0.1".into(),
            port,
            tls: TlsMode::Plain,
            username: "ada@example.org".into(),
        }
    }

    /// What a scripted SMTP server saw: every command line, and the DATA payload.
    #[derive(Debug, Default)]
    struct Session {
        commands: Vec<String>,
        data: String,
    }

    /// Serves one SMTP session on a free port, answering a command that starts with one of
    /// `replies`' verbs with that verb's next reply (its last one once they run out), an empty
    /// line (the end of a SASL challenge) with 535, and any other with `250 OK`. The verb `.` scripts the
    /// answer to the end of the data, where an empty reply closes the connection unanswered and
    /// `SILENCE` keeps it open until the client goes.
    fn scripted(replies: &[(&str, &str)]) -> (u16, mpsc::Receiver<Session>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let replies: Vec<(String, String)> = replies
            .iter()
            .map(|(verb, reply)| ((*verb).to_owned(), (*reply).to_owned()))
            .collect();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = tx.send(serve(stream, &replies));
        });
        (port, rx)
    }

    fn serve(stream: TcpStream, replies: &[(String, String)]) -> Session {
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut session = Session::default();
        let mut answered = std::collections::HashMap::new();
        let mut say = |line: &str| writer.write_all(format!("{line}\r\n").as_bytes());
        say("220 test ESMTP").unwrap();
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let command = line.trim_end().to_owned();
            line.clear();
            session.commands.push(command.clone());
            let scripted = replies
                .iter()
                .find(|(verb, _)| command.starts_with(verb.as_str()))
                .map(|(verb, _)| {
                    let same: Vec<_> = replies.iter().filter(|(v, _)| v == verb).collect();
                    let asked = answered.entry(verb.clone()).or_insert(0);
                    *asked += 1;
                    same[(*asked - 1).min(same.len() - 1)]
                });
            let reply = match (scripted, command.as_str()) {
                (Some((_, reply)), _) => reply.clone(),
                (None, c) if c.starts_with("EHLO") => "250-test\r\n250 AUTH PLAIN LOGIN".into(),
                (None, "DATA") => {
                    say("354 go ahead").unwrap();
                    while reader.read_line(&mut line).unwrap_or(0) > 0 && line != ".\r\n" {
                        session.data.push_str(&line);
                        line.clear();
                    }
                    line.clear();
                    match replies.iter().find(|(verb, _)| verb == ".") {
                        Some((_, reply)) if reply.is_empty() => break,
                        Some((_, reply)) if reply == "SILENCE" => {
                            reader.read_line(&mut line).unwrap();
                            break;
                        }
                        Some((_, reply)) => reply.clone(),
                        None => "250 queued".into(),
                    }
                }
                (None, "QUIT") => {
                    say("221 bye").unwrap();
                    break;
                }
                (None, c) if c.starts_with("AUTH") => "235 ok".into(),
                (None, "" | "AQ==") => "535 5.7.8 authentication refused".into(),
                (None, _) => "250 OK".into(),
            };
            if say(&reply).is_err() {
                break;
            }
        }
        session
    }

    async fn send_to(port: u16, message: &Outgoing) -> Result<()> {
        Smtp::new(&server(port), &password())?
            .send(message, &mut || {})
            .await
    }

    /// What sending to a server scripted with `replies` came to, and whether it passed the point
    /// of no return.
    async fn send_noting(replies: &[(&str, &str)]) -> (Result<()>, bool) {
        let (port, _seen) = scripted(replies);
        let mut passed = false;
        let mut smtp = Smtp::new(&server(port), &password()).unwrap();
        let sent = smtp.send(&outgoing(&draft(), &[]), &mut || passed = true).await;
        (sent, passed)
    }

    #[tokio::test]
    async fn a_message_the_server_took_passed_the_point_of_no_return() {
        assert_eq!(send_noting(&[]).await, (Ok(()), true));
    }

    #[tokio::test]
    async fn a_connection_lost_at_the_end_of_the_data_leaves_the_message_uncertain() {
        let (sent, passed) = send_noting(&[(".", "")]).await;
        assert!(matches!(sent, Err(Error::Uncertain(_))) && passed, "{sent:?}");
    }

    /// A server that takes a connection and says nothing.
    fn silent() -> (u16, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        (listener.local_addr().unwrap().port(), listener)
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_stops_answering_fails_the_send_in_time() {
        let (port, _listener) = silent();
        let started = tokio::time::Instant::now();
        let error = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(error, Error::Network(_)), "{error:?}");
        assert_eq!(started.elapsed(), TIMEOUT);
    }

    #[tokio::test]
    async fn a_server_that_never_answers_the_message_leaves_it_uncertain() {
        let (port, _seen) = scripted(&[(".", "SILENCE")]);
        let mut smtp = Smtp::new(&server(port), &password()).unwrap();
        // The clock jumps to the next timeout from here on, as nothing else is left to do.
        let mut ended = || tokio::time::pause();
        let sent = smtp.send(&outgoing(&draft(), &[]), &mut ended).await;
        assert!(matches!(sent, Err(Error::Uncertain(_))), "{sent:?}");
    }

    #[test]
    fn a_password_in_clear_text_goes_to_loopback_only() {
        let refused = |host: &str| {
            let server = SmtpServer {
                host: host.into(),
                ..server(25)
            };
            Smtp::new(&server, &password()).is_err()
        };
        let hosts = ["127.0.0.1", "::1", "localhost", "192.168.1.5", "mail.example.org"];
        assert_eq!(hosts.map(refused), [false, false, false, true, true]);
    }

    #[tokio::test]
    async fn a_refusal_at_the_end_of_the_data_is_certain() {
        let (sent, passed) = send_noting(&[(".", "554 5.7.1 message refused as spam")]).await;
        assert!(matches!(sent, Err(Error::Rejected(_))) && passed, "{sent:?}");
    }

    #[tokio::test]
    async fn a_failure_before_the_data_never_reaches_the_point_of_no_return() {
        for (verb, reply) in [
            ("RCPT", "550 5.1.1 no such user"),
            ("MAIL", "421 4.3.2 shutting down"),
            ("DATA", "451 4.3.0 try later"),
        ] {
            let (sent, passed) = send_noting(&[(verb, reply)]).await;
            assert!(sent.is_err() && !passed, "{reply}: {sent:?}");
        }
    }

    #[tokio::test]
    async fn sends_to_every_recipient_including_bcc() {
        let (port, seen) = scripted(&[]);
        send_to(port, &outgoing(&draft(), &[addr("eve@example.org")]))
            .await
            .unwrap();
        let rcpt: Vec<String> = seen
            .recv()
            .unwrap()
            .commands
            .into_iter()
            .filter(|c| c.starts_with("RCPT"))
            .collect();
        assert_eq!(
            rcpt,
            [
                "RCPT TO:<bob@example.org>",
                "RCPT TO:<cy@example.org>",
                "RCPT TO:<eve@example.org>"
            ]
        );
    }

    #[tokio::test]
    async fn logs_in_with_the_app_password() {
        let (port, seen) = scripted(&[]);
        send_to(port, &outgoing(&draft(), &[])).await.unwrap();
        let commands = seen.recv().unwrap().commands;
        let plain = "AUTH PLAIN AGFkYUBleGFtcGxlLm9yZwBhcHAtcGFzc3dvcmQ=";
        assert!(commands.iter().any(|c| c == plain), "{commands:?}");
    }

    #[tokio::test]
    async fn signing_in_sends_nothing_and_closes_the_connection() {
        let (port, seen) = scripted(&[]);
        let signed_in = Smtp::new(&server(port), &password()).unwrap().sign_in().await;
        let commands = seen.recv().unwrap().commands;
        let verbs: Vec<_> = commands.iter().filter_map(|c| c.split(' ').next()).collect();
        assert_eq!((signed_in, verbs), (Ok(()), vec!["EHLO", "AUTH", "QUIT"]));
    }

    #[tokio::test]
    async fn bcc_is_not_in_the_message() {
        let (port, seen) = scripted(&[]);
        send_to(port, &outgoing(&draft(), &[addr("eve@example.org")]))
            .await
            .unwrap();
        assert!(!seen.recv().unwrap().data.contains("eve@"));
    }

    #[test]
    fn outgoing_message_carries_the_draft() {
        let parsed = parse(&outgoing(&draft(), &[]).message);
        assert_eq!(
            (
                parsed.envelope.subject.as_deref(),
                parsed.attachments[0].name.as_deref()
            ),
            (Some("Engines"), Some("notes.txt"))
        );
    }

    #[tokio::test]
    async fn refused_login_is_an_auth_error() {
        let (port, _seen) = scripted(&[("AUTH", "535 5.7.8 bad credentials")]);
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::Auth(_)), "{err:?}");
    }

    #[tokio::test]
    async fn refused_recipient_is_rejected() {
        let (port, _seen) = scripted(&[("RCPT", "550 5.1.1 no such user")]);
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::Rejected(_)), "{err:?}");
    }

    #[tokio::test]
    async fn transient_reply_defers_the_message() {
        let (port, _seen) = scripted(&[("RCPT", "452 4.5.3 too many recipients")]);
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::Deferred(_)), "{err:?}");
    }

    #[tokio::test]
    async fn closing_connection_is_a_network_error() {
        let (port, _seen) = scripted(&[("MAIL", "421 4.3.2 shutting down")]);
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
    }

    #[tokio::test]
    async fn too_many_connections_is_not_a_network_error() {
        let (port, _seen) = scripted(&[("MAIL", "421 4.7.0 Too many concurrent SMTP connections")]);
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::TooManyConnections(_)), "{err:?}");
    }

    #[tokio::test]
    async fn throttling_is_a_busy_server() {
        for reply in [
            "421 4.7.0 Try again later, closing connection.",
            "454 4.7.0 Too many login attempts, please try again later.",
        ] {
            let (port, _seen) = scripted(&[("MAIL", reply)]);
            let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
            assert!(matches!(err, Error::Busy { wait: None, .. }), "{reply}: {err:?}");
        }
    }

    #[tokio::test]
    async fn a_policy_refusal_of_one_message_defers_only_that_message() {
        for (verb, reply) in [
            (
                "RCPT",
                "450 4.7.1 <bob@example.org>: Recipient address rejected: Greylisted",
            ),
            ("MAIL", "450 4.7.1 Error: too much mail from 192.0.2.7"),
        ] {
            let (port, _seen) = scripted(&[(verb, reply)]);
            let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
            assert!(matches!(err, Error::Deferred(_)), "{reply}: {err:?}");
        }
    }

    #[tokio::test]
    async fn tls_unavailable_on_the_server_is_a_network_error() {
        let (port, _seen) = scripted(&[("MAIL", "454 4.7.0 TLS not available due to local problem")]);
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
    }

    #[tokio::test]
    async fn starttls_missing_from_ehlo_never_sends_the_password() {
        let (port, seen) = scripted(&[("EHLO", "250-test\r\n250 AUTH PLAIN LOGIN")]);
        let server = SmtpServer {
            tls: TlsMode::StartTls,
            ..server(port)
        };
        let result = Smtp::new(&server, &password())
            .unwrap()
            .send(&outgoing(&draft(), &[]), &mut || {})
            .await;
        let commands = seen.recv().unwrap().commands;
        assert!(result.is_err(), "{result:?}");
        assert!(!commands.iter().any(|c| c.starts_with("AUTH")), "{commands:?}");
    }

    #[tokio::test]
    async fn unreachable_server_is_a_network_error() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let err = send_to(port, &outgoing(&draft(), &[])).await.unwrap_err();
        assert!(matches!(err, Error::Network(_)), "{err:?}");
    }

    #[tokio::test]
    async fn failed_tls_handshake_is_a_protocol_error() {
        let (port, _seen) = scripted(&[]);
        let server = SmtpServer {
            tls: TlsMode::Implicit,
            ..server(port)
        };
        let err = Smtp::new(&server, &password())
            .unwrap()
            .send(&outgoing(&draft(), &[]), &mut || {})
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Protocol(_)), "{err:?}");
    }

    #[tokio::test]
    async fn invalid_address_is_rejected_before_connecting() {
        let mut message = outgoing(&draft(), &[]);
        message.recipients.push("not an address".into());
        let err = send_to(1, &message).await.unwrap_err();
        assert!(matches!(err, Error::Rejected(_)), "{err:?}");
    }

    /// Sends through a server whose EHLO advertises `auth` and that answers AUTH with
    /// `replies`, with an OAuth grant whose token endpoint answers `tokens`. Returns the outcome,
    /// the AUTH exchange's lines, and how many token requests were made.
    async fn send_with_oauth(
        auth: &str,
        replies: &[&str],
        tokens: Vec<(u16, String)>,
    ) -> (Result<()>, Vec<String>, usize) {
        let endpoint = engine::testing::TokenEndpoint::start(tokens);
        let grant = Grant::new(engine::testing::test_client(&endpoint), "refresh".into());
        let ehlo = format!("250-test\r\n250 {auth}");
        let mut script = vec![("EHLO", ehlo.as_str())];
        script.extend(replies.iter().map(|reply| ("AUTH", *reply)));
        let (port, seen) = scripted(&script);
        let sent = Smtp::new(&server(port), &Credential::OAuth(grant))
            .unwrap()
            .send(&outgoing(&draft(), &[]), &mut || {})
            .await;
        let exchange = seen
            .recv()
            .unwrap()
            .commands
            .into_iter()
            .filter(|c| c.is_empty() || c.starts_with("AUTH"))
            .collect();
        (sent, exchange, endpoint.requests().len())
    }

    fn decoded(line: &str) -> String {
        let bytes = STANDARD.decode(line.rsplit_once(' ').unwrap().1).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    #[tokio::test]
    async fn oauth_logs_in_with_oauthbearer_when_offered() {
        let token = engine::testing::TokenEndpoint::tokens("tok", None, 3600);
        let (sent, exchange, _) =
            send_with_oauth("AUTH PLAIN XOAUTH2 OAUTHBEARER", &[], vec![(200, token)]).await;
        let response = decoded(&exchange[0]);
        let (header, rest) = response.split_once("port=").unwrap();
        let (_, auth) = rest.split_once('\x01').unwrap();
        assert_eq!(
            (
                sent,
                exchange.len(),
                exchange[0].starts_with("AUTH OAUTHBEARER "),
                header,
                auth
            ),
            (
                Ok(()),
                1,
                true,
                "n,a=ada@example.org,\x01host=127.0.0.1\x01",
                "auth=Bearer tok\x01\x01"
            )
        );
    }

    #[tokio::test]
    async fn oauth_logs_in_with_xoauth2_otherwise() {
        let token = engine::testing::TokenEndpoint::tokens("tok", None, 3600);
        let (sent, exchange, _) = send_with_oauth("AUTH PLAIN XOAUTH2", &[], vec![(200, token)]).await;
        assert_eq!(
            (
                sent,
                exchange.len(),
                exchange[0].starts_with("AUTH XOAUTH2 "),
                decoded(&exchange[0])
            ),
            (
                Ok(()),
                1,
                true,
                "user=ada@example.org\x01auth=Bearer tok\x01\x01".to_owned()
            )
        );
    }

    #[tokio::test]
    async fn oauth_refreshes_a_refused_token_and_tries_once_more() {
        let tokens = || {
            vec![
                (200, engine::testing::TokenEndpoint::tokens("stale", None, 3600)),
                (200, engine::testing::TokenEndpoint::tokens("fresh", None, 3600)),
            ]
        };
        let challenge = "334 eyJzdGF0dXMiOiI0MDAiLCJzY2hlbWVzIjoiQmVhcmVyIn0=";
        let (sent, exchange, asked) = send_with_oauth("AUTH XOAUTH2", &[challenge, "235 ok"], tokens()).await;
        let (refused, _, _) = send_with_oauth("AUTH OAUTHBEARER", &[challenge], tokens()).await;
        assert_eq!(
            (sent, exchange.len(), decoded(&exchange[2]), asked),
            (
                Ok(()),
                3,
                "user=ada@example.org\x01auth=Bearer fresh\x01\x01".to_owned(),
                2
            )
        );
        assert!(matches!(refused, Err(Error::Auth(_))), "{refused:?}");
    }

    #[test]
    fn oauthbearer_escapes_the_user_in_its_header() {
        assert_eq!(
            oauthbearer("a,b=c@example.org", "smtp.example.org", 587, "tok"),
            "n,a=a=2Cb=3Dc@example.org,\x01host=smtp.example.org\x01port=587\x01auth=Bearer tok\x01\x01"
        );
    }

    #[test]
    fn only_gmail_saves_sent_mail_itself() {
        assert!(server_saves_sent("SMTP.gmail.com."));
        assert!(!server_saves_sent("mail.example.org"));
    }
}
