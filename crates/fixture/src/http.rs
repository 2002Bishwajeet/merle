//! A local HTTP server for tests of web lookups (WKD, keyservers): it answers each request whose
//! path is in its routes with that status and body, and 404 otherwise, and records the paths
//! asked for. Every answer carries `Location: /redirected`, so a 3xx route redirects there and a
//! request for it shows the redirect was followed. It runs in the test process on a free port, so it needs no podman.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};

pub struct HttpServer {
    pub addr: SocketAddr,
    requested: Arc<Mutex<Vec<String>>>,
}

impl HttpServer {
    /// Serves `routes`, each a path (with its query) and the status and body it answers.
    pub fn start(routes: Vec<(String, u16, Vec<u8>)>) -> HttpServer {
        let routes: HashMap<String, (u16, Vec<u8>)> = routes
            .into_iter()
            .map(|(path, status, body)| (path, (status, body)))
            .collect();
        Self::answering(move |path, _| routes.get(path).cloned().unwrap_or((404, Vec::new())))
    }

    /// Answers each request with the status and body that `answer` makes of its path and body.
    pub fn answering(mut answer: impl FnMut(&str, &str) -> (u16, Vec<u8>) + Send + 'static) -> HttpServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free local port");
        let addr = listener.local_addr().expect("a bound listener has an address");
        let requested = Arc::new(Mutex::new(Vec::new()));
        let log = requested.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                if reader.read_line(&mut request).is_err() {
                    continue;
                }
                let mut header = String::new();
                let mut length = 0;
                while reader.read_line(&mut header).is_ok_and(|read| read > 2) {
                    let lower = header.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    header.clear();
                }
                // Closing with some of the request unread resets the connection, and may lose the answer.
                let mut sent = Vec::new();
                drop(reader.take(length).read_to_end(&mut sent));
                let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
                let (status, body) = answer(&path, &String::from_utf8_lossy(&sent));
                log.lock().expect("no test panics while holding it").push(path);
                let head = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nLocation: /redirected\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                drop(stream.write_all(&[head.into_bytes(), body].concat()));
            }
        });
        HttpServer { addr, requested }
    }

    /// `http://127.0.0.1:<port>`.
    pub fn base(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The paths asked for so far, in order.
    pub fn requested(&self) -> Vec<String> {
        self.requested
            .lock()
            .expect("no test panics while holding it")
            .clone()
    }
}
