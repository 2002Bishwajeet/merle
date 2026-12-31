use std::sync::{Arc, Mutex};

use engine::testing::{TokenEndpoint, test_client};
use fixture::HttpServer;

use super::*;

fn password() -> Credential {
    Credential::Password("app-password".into())
}

fn calendar(url: &str) -> Dav {
    Dav::new(&CALENDARS, url, "me", &password()).unwrap()
}

fn multistatus(content: &str) -> Vec<u8> {
    format!(
        r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:card="urn:ietf:params:xml:ns:carddav">{content}</d:multistatus>"#
    )
    .into_bytes()
}

fn response(href: &str, prop: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{prop}</d:prop>
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn failed(href: &str, status: &str) -> String {
    format!("<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 {status}</d:status></d:response>")
}

fn event(name: &str, etag: &str) -> String {
    response(
        &format!("/work/{name}.ics"),
        &format!("<d:getetag>\"{etag}\"</d:getetag>"),
    )
}

const CALENDAR: &str = "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>";

#[test]
fn a_refused_token_a_cut_answer_and_a_507_each_fall_back_to_the_whole_list() {
    let new = "<d:sync-token>new&amp;2</d:sync-token>";
    let gone = failed("/work/b.ics", "404 Not Found");
    let changes = [event("a", "2"), gone.clone(), new.to_owned()].concat();
    let cut = multistatus(&changes);
    let cut = cut[..cut.len() - 20].to_vec();
    let partial = [
        gone.clone(),
        failed("/work/", "507 Insufficient Storage"),
        new.to_owned(),
    ]
    .concat();
    for (what, answer, falls_back) in [
        ("whole", (207, multistatus(&changes)), false),
        ("expired token", (403, Vec::new()), true),
        ("token gone", (410, Vec::new()), true),
        ("cut short", (207, cut), true),
        ("partial", (207, multistatus(&partial)), true),
        ("partial as a whole", (507, Vec::new()), true),
        ("no new token", (207, multistatus(&gone)), true),
        (
            "an event without a version",
            (
                207,
                multistatus(&[response("/work/c.ics", ""), new.to_owned()].concat()),
            ),
            true,
        ),
    ] {
        let server = HttpServer::serving(move |request| {
            let (status, body) = match (request.method.as_str(), request.header("depth")) {
                ("REPORT", Some("0")) => {
                    assert!(request.body.contains("<d:sync-token>old&amp;1</d:sync-token>"));
                    answer.clone()
                }
                ("PROPFIND", Some("0")) => (207, multistatus(&response("/work/", new))),
                _ => {
                    let all = [response("/work/", CALENDAR), event("a", "2"), event("b", "1")];
                    (207, multistatus(&all.concat()))
                }
            };
            (status, String::new(), body)
        });
        let href = |name: &str| format!("{}/work/{name}.ics", server.base());
        let found = if falls_back {
            Found::All(vec![
                (href("a"), "\"2\"".to_owned()),
                (href("b"), "\"1\"".to_owned()),
            ])
        } else {
            Found::Since {
                changed: vec![(href("a"), "\"2\"".to_owned())],
                deleted: vec![href("b")],
            }
        };
        let token = Some("new&2".to_owned());
        let changes = calendar(&format!("{}/work/", server.base())).changes(Some("old&1"));
        assert_eq!(changes, Ok(Changes { found, token }), "{what}");
    }
}

#[test]
fn a_server_that_fails_or_cannot_list_everything_is_an_error() {
    for (sync, list, error) in [
        (401, 207, Error::SignIn),
        (503, 207, Error::Status(503)),
        (403, 503, Error::Status(503)),
    ] {
        let server = HttpServer::serving(move |request| {
            let status = if request.method == "REPORT" { sync } else { list };
            (status, String::new(), multistatus(&response("/work/", CALENDAR)))
        });
        let changes = calendar(&format!("{}/work/", server.base())).changes(Some("old"));
        assert_eq!(changes, Err(error));
    }
}

#[test]
fn every_calendar_is_found_and_no_address_book() {
    let read_only =
        "<d:current-user-privilege-set><d:privilege><d:read/></d:privilege></d:current-user-privilege-set>";
    let home = [
        response("/me/", "<d:resourcetype><d:collection/></d:resourcetype>"),
        response(
            "/me/people/",
            "<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>",
        ),
        response("/me/work/", CALENDAR),
        response("/me/holidays/", &format!("{CALENDAR}{read_only}")),
    ];
    let to_home = "<c:calendar-home-set><d:href>/me/</d:href></c:calendar-home-set>";
    let server = HttpServer::start(vec![
        (
            "/.well-known/caldav".to_owned(),
            207,
            multistatus(&response("/", to_home)),
        ),
        ("/me/".to_owned(), 207, multistatus(&home.concat())),
    ]);
    let found = calendar(&server.base()).find(|_, _| panic!("the server's name was enough"));
    let at = |name: &str, writable| Collection {
        url: format!("{}/me/{name}/", server.base()),
        writable,
    };
    assert_eq!(found, Ok(vec![at("work", true), at("holidays", false)]));
}

#[test]
fn the_password_goes_to_no_server_but_the_one_named() {
    let other = HttpServer::start(Vec::new());
    let elsewhere = format!("{}/me/", other.base());
    let to_home = format!("<c:calendar-home-set><d:href>{elsewhere}</d:href></c:calendar-home-set>");
    let location = format!("Location: {elsewhere}\r\n");
    let server = HttpServer::serving(move |request| match request.path.as_str() {
        "/home/" => (207, String::new(), multistatus(&response("/home/", &to_home))),
        "/redirect/" => (302, location.clone(), Vec::new()),
        _ => (404, String::new(), Vec::new()),
    });
    for path in ["/home/", "/redirect/"] {
        let found = calendar(&format!("{}{path}", server.base())).find(|_, _| None);
        assert_eq!(found, Err(Error::Elsewhere(elsewhere.clone())), "{path}");
    }

    let port = other.addr.port();
    let named = calendar(&format!("http://localhost:{}", server.addr.port()));
    let found = named.find(|service, domain| {
        assert_eq!((service, domain), ("caldav", "localhost"));
        Some(("127.0.0.1".to_owned(), port))
    });
    let looked_up = format!("https://127.0.0.1:{port}/");
    assert_eq!(found, Err(Error::Elsewhere(looked_up)), "named by an SRV record");
    assert!(other.requested().is_empty());
}

#[test]
fn an_srv_record_counts_over_a_redirect_of_the_well_known_path_to_another_host() {
    let [website, dav] = [(); 2].map(|()| HttpServer::start(Vec::new()));
    let redirected = format!("{}/.well-known/caldav", website.base());
    let location = format!("Location: {redirected}\r\n");
    let server = HttpServer::serving(move |_| (301, location.clone(), Vec::new()));
    let start = format!("http://localhost:{}", server.addr.port());
    let port = dav.addr.port();
    for (record, elsewhere) in [
        (
            Some(("127.0.0.1".to_owned(), port)),
            format!("https://127.0.0.1:{port}/"),
        ),
        (None, redirected),
    ] {
        let found = calendar(&start).find(|_, _| record);
        assert_eq!(found, Err(Error::Elsewhere(elsewhere)));
    }
    assert!(website.requested().is_empty());
    assert!(dav.requested().is_empty());
}

#[test]
fn only_a_start_at_icloud_leads_to_its_other_calendar_hosts() {
    let allowed = |kind, start: &str, to: &str| {
        let dav = Dav::new(kind, start, "me", &password()).unwrap();
        dav.resolve(&dav.server, to).is_ok()
    };
    let shard = "https://p42-caldav.icloud.com/123/calendars/";
    for (start, to) in [
        ("caldav.icloud.com", shard),
        ("caldav.icloud.com", "https://p42-caldav.icloud.com:443/123/"),
        ("p42-caldav.icloud.com", "https://P107-CALDAV.icloud.com/"),
        ("caldav.icloud.com.cn", "https://p201-caldav.icloud.com.cn/"),
    ] {
        assert!(allowed(&CALENDARS, start, to), "{start} to {to}");
    }
    for to in [
        "https://icloud.com.evil.example/",
        "https://caldav.icloud.com.evil.example/",
        "https://p42-caldav.icloud.com.evil.example/",
        "https://p42-caldav.icloud.com@evil.example/",
        "https://evil.example/p42-caldav.icloud.com/",
        "https://evil-caldav.icloud.com/",
        "https://p-caldav.icloud.com/",
        "https://p12345-caldav.icloud.com/",
        "https://p42-contacts.icloud.com/",
        "https://p42-caldav.evil.icloud.com/",
        "https://p42-caldav.icloud.com.cn/",
        "https://p42-caldav.icloud.com:8443/",
        "http://p42-caldav.icloud.com/",
    ] {
        assert!(!allowed(&CALENDARS, "caldav.icloud.com", to), "{to}");
    }
    for start in [
        "dav.example",
        "icloud.com.evil.example",
        "caldav.icloud.com.evil.example",
    ] {
        assert!(!allowed(&CALENDARS, start, shard), "{start}");
    }
    assert!(
        !allowed(&CONTACTS, "caldav.icloud.com", shard),
        "contacts ask the user"
    );
}

#[test]
fn a_refused_bearer_token_is_refreshed_once_then_reported() {
    for (taken, answer) in [
        ("Bearer fresh", Ok(Written::Done)),
        ("Bearer newer", Err(Error::SignIn)),
    ] {
        let endpoint = TokenEndpoint::start(
            ["stale", "fresh", "newer"]
                .map(|token| (200, TokenEndpoint::tokens(token, None, 3600)))
                .into(),
        );
        let grant = Grant::new(test_client(&endpoint), "refresh".into());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = sent.clone();
        let server = HttpServer::serving(move |request| {
            let login = request.header("authorization").unwrap_or_default();
            log.lock().unwrap().push((login.to_owned(), request.body.clone()));
            (if login == taken { 201 } else { 401 }, String::new(), Vec::new())
        });
        let work = format!("{}/work/", server.base());
        let dav = Dav::new(&CALENDARS, &work, "me", &Credential::OAuth(grant)).unwrap();
        let href = dav.new_href("lunch").unwrap();
        assert_eq!(dav.put(&href, None, "event"), answer);
        let expected = ["Bearer stale", "Bearer fresh"].map(|login| (login.to_owned(), "event".to_owned()));
        assert_eq!(*sent.lock().unwrap(), expected);
        assert_eq!(endpoint.requests().len(), 2);
    }
}

#[test]
fn a_sign_in_that_ended_or_cannot_be_renewed_now_sends_nothing() {
    let revoked = r#"{"error":"invalid_grant"}"#.to_owned();
    for (token, error) in [
        ((400, revoked), Error::SignIn),
        ((503, String::new()), Error::Unreachable),
    ] {
        let endpoint = TokenEndpoint::start(vec![token]);
        let grant = Grant::new(test_client(&endpoint), "refresh".into());
        let server = HttpServer::start(Vec::new());
        let dav = Dav::new(&CALENDARS, &server.base(), "me", &Credential::OAuth(grant)).unwrap();
        assert_eq!(dav.features(), Err(error));
        assert!(server.requested().is_empty());
    }
}

#[test]
fn a_server_says_what_it_can_do_in_all_its_dav_headers() {
    let server = HttpServer::serving(|request| {
        assert_eq!(request.method, "OPTIONS");
        let lines = "DAV: 1, 3, calendar-access\r\ndav: calendar-auto-schedule\r\n";
        (200, lines.to_owned(), Vec::new())
    });
    let features = calendar(&server.base()).features().unwrap();
    assert_eq!(features, ["1", "3", "calendar-access", "calendar-auto-schedule"]);
}
