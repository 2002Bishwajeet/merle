//! Finding keys online, against a local HTTP server standing in for the recipient's domain and
//! keys.openpgp.org.

use engine::KeyOrigin;
use fixture::HttpServer;
use mail_pgp::testing::TestKey;
use mail_pgp::{HttpsKeys, PublicKey, find_key};

const BOB: &str = include_str!("fixtures/bob.pub.asc");
const ADVANCED: &str =
    "/openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob";
const DIRECT: &str = "/example.org/.well-known/openpgpkey/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob";
const KEYSERVER: &str = "/keys.openpgp.org/vks/v1/by-email/bob%40example.org";

fn binary_bob() -> Vec<u8> {
    PublicKey::from_armored(BOB).unwrap().to_bytes().unwrap()
}

fn serve(routes: &[(&str, u16, Vec<u8>)]) -> (HttpServer, HttpsKeys) {
    let server = HttpServer::start(
        routes
            .iter()
            .map(|(path, status, body)| ((*path).to_owned(), *status, body.clone()))
            .collect(),
    );
    let client = HttpsKeys::via(&server.base());
    (server, client)
}

fn origin(found: mail_pgp::Result<Option<(PublicKey, KeyOrigin)>>) -> Option<KeyOrigin> {
    found.unwrap().map(|(_, origin)| origin)
}

#[test]
fn the_advanced_wkd_method_is_asked_first() {
    let (server, client) = serve(&[(ADVANCED, 200, binary_bob())]);
    let found = origin(find_key("bob@example.org", &client));
    assert_eq!(
        (found, server.requested()),
        (Some(KeyOrigin::Wkd), vec![ADVANCED.to_owned()])
    );
}

#[test]
fn a_key_someone_else_certified_is_found() {
    let certified = TestKey::new(&["bob@example.org"]).certified_by(&TestKey::new(&["dan@example.org"]), 1);
    let (_server, client) = serve(&[(ADVANCED, 200, certified.public_key().to_bytes().unwrap())]);
    assert_eq!(origin(find_key("bob@example.org", &client)), Some(KeyOrigin::Wkd));
}

#[test]
fn the_direct_wkd_method_follows_the_advanced_one() {
    let (server, client) = serve(&[(DIRECT, 200, binary_bob())]);
    let found = origin(find_key("bob@example.org", &client));
    assert_eq!(
        (found, server.requested()),
        (Some(KeyOrigin::Wkd), vec![ADVANCED.to_owned(), DIRECT.to_owned()])
    );
}

#[test]
fn keys_openpgp_org_is_asked_when_the_domain_publishes_no_key() {
    let (server, client) = serve(&[(KEYSERVER, 200, BOB.as_bytes().to_vec())]);
    let found = origin(find_key("bob@example.org", &client));
    assert_eq!(
        (found, server.requested()),
        (
            Some(KeyOrigin::Keyserver),
            vec![ADVANCED.to_owned(), DIRECT.to_owned(), KEYSERVER.to_owned()]
        )
    );
}

#[test]
fn keys_openpgp_org_is_asked_when_the_domain_fails() {
    let (_server, client) = serve(&[
        (ADVANCED, 500, Vec::new()),
        (DIRECT, 500, Vec::new()),
        (KEYSERVER, 200, BOB.as_bytes().to_vec()),
    ]);
    assert_eq!(
        origin(find_key("bob@example.org", &client)),
        Some(KeyOrigin::Keyserver)
    );
}

#[test]
fn an_address_with_no_key_anywhere_has_none() {
    let (_server, client) = serve(&[]);
    assert_eq!(origin(find_key("bob@example.org", &client)), None);
}

#[test]
fn a_key_without_the_address_is_not_taken() {
    let (_server, client) = serve(&[(
        "/keys.openpgp.org/vks/v1/by-email/carol%40example.org",
        200,
        BOB.as_bytes().to_vec(),
    )]);
    assert_eq!(origin(find_key("carol@example.org", &client)), None);
}

#[test]
fn lookups_go_only_to_the_address_s_domain_and_keys_openpgp_org() {
    let (server, client) = serve(&[]);
    find_key("bob@example.org", &client).unwrap();
    let hosts: Vec<String> = server
        .requested()
        .iter()
        .filter_map(|path| path.split('/').nth(1).map(str::to_owned))
        .collect();
    assert_eq!(
        hosts,
        ["openpgpkey.example.org", "example.org", "keys.openpgp.org"]
    );
}

#[test]
fn redirects_are_not_followed_and_count_as_no_key() {
    let (server, client) = serve(&[
        (ADVANCED, 302, Vec::new()),
        (DIRECT, 301, Vec::new()),
        (KEYSERVER, 302, Vec::new()),
    ]);
    let found = origin(find_key("bob@example.org", &client));
    assert_eq!(
        (found, server.requested().contains(&"/redirected".to_owned())),
        (None, false)
    );
}

#[test]
fn a_failing_keyserver_after_no_wkd_key_is_an_error() {
    let (_server, client) = serve(&[(KEYSERVER, 500, Vec::new())]);
    assert!(find_key("bob@example.org", &client).is_err());
}

#[test]
fn a_failing_wkd_with_no_key_on_the_keyserver_is_no_key() {
    let (_server, client) = serve(&[(ADVANCED, 403, Vec::new()), (DIRECT, 403, Vec::new())]);
    assert!(find_key("bob@example.org", &client).unwrap().is_none());
}

#[test]
fn the_wkd_local_part_keeps_its_case() {
    let (server, client) = serve(&[]);
    find_key("Bob@example.org", &client).unwrap();
    assert_eq!(server.requested()[0], ADVANCED.replace("?l=bob", "?l=Bob"));
}

#[test]
fn something_that_is_not_an_address_is_not_looked_up() {
    let (server, client) = serve(&[]);
    assert_eq!(
        (find_key("example.org", &client).is_err(), server.requested()),
        (true, Vec::<String>::new())
    );
}
