//! A local HTTP server for tests of web lookups (WKD, keyservers): it answers each request whose
//! path is in its routes with that status and body, and 404 otherwise, and records the paths
//! asked for. Every answer carries `Location: /redirected`, so a 3xx route redirects there and a
//! request for it shows the redirect was followed. It runs in the test process on a free port, so it needs no podman.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::sync::{Arc, Mutex};

/// A request, as the server got it.
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
    headers: Vec<(String, String)>,
}

impl Request {
    /// The value of the header `name`, in any case.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        headers
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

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
        Self::serving(move |request| {
            let (status, body) = answer(&request.path, &request.body);
            (status, String::new(), body)
        })
    }

    /// Answers each request with the status, header lines (each ending in CRLF) and body that `answer` makes of it.
    pub fn serving(
        mut answer: impl FnMut(&Request) -> (u16, String, Vec<u8>) + Send + 'static,
    ) -> HttpServer {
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
                let mut line = String::new();
                let mut headers = Vec::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    if let Some((name, value)) = line.split_once(':') {
                        headers.push((name.to_owned(), value.trim().to_owned()));
                    }
                    line.clear();
                }
                let mut words = request.split(' ').map(str::to_owned);
                let mut request = Request {
                    method: words.next().unwrap_or_default(),
                    path: words.next().unwrap_or_default(),
                    body: String::new(),
                    headers,
                };
                let length = request.header("content-length");
                let length = length.and_then(|length| length.parse().ok()).unwrap_or(0);
                // Closing with some of the request unread resets the connection, and may lose the answer.
                let mut sent = Vec::new();
                drop(reader.take(length).read_to_end(&mut sent));
                request.body = String::from_utf8_lossy(&sent).into_owned();
                let (status, lines, body) = answer(&request);
                log.lock()
                    .expect("no test panics while holding it")
                    .push(request.path);
                let head = format!(
                    "HTTP/1.1 {status} Fixture\r\n{lines}Content-Length: {}\r\nLocation: /redirected\r\nConnection: close\r\n\r\n",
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
