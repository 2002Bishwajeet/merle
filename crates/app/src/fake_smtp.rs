//! SMTP servers without TLS on this machine, for tests of what the app says about signing in to
//! one.

use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{LazyLock, mpsc};

use engine::{Credential, SmtpServer, TlsMode};
use mail_smtp::Smtp;

/// The answer to an AUTH that signs in.
pub(crate) const SIGNED_IN: &str = "235 ok";

/// Serves SMTP on a free port, answering AUTH with `auth`; the commands clients send it.
pub(crate) fn serve(auth: &'static str) -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (commands, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            answer(stream.unwrap(), auth, &commands).ok();
        }
    });
    (port, seen)
}

fn answer(mut stream: TcpStream, auth: &str, commands: &mpsc::Sender<String>) -> std::io::Result<()> {
    let lines = BufReader::new(stream.try_clone()?).lines();
    stream.write_all(b"220 test ESMTP\r\n")?;
    for line in lines {
        let line = line?;
        let reply = match line.split(' ').next() {
            Some("EHLO") => "250-test\r\n250 AUTH PLAIN LOGIN",
            Some("AUTH") => auth,
            _ => "250 ok",
        };
        commands.send(line).ok();
        stream.write_all(format!("{reply}\r\n").as_bytes())?;
    }
    Ok(())
}

/// Signs in on this machine whatever `server`'s host: at a port of its own, or, for the ports
/// real servers have, at a server that takes every login.
pub(crate) fn connect(server: &SmtpServer, credential: &Credential) -> engine::Result<Smtp> {
    static TAKES_ALL: LazyLock<u16> = LazyLock::new(|| serve(SIGNED_IN).0);
    let port = match server.port {
        465 | 587 => *TAKES_ALL,
        port => port,
    };
    let server = SmtpServer {
        host: "127.0.0.1".into(),
        port,
        tls: TlsMode::Plain,
        username: server.username.clone(),
    };
    Smtp::new(&server, credential)
}
