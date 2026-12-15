use std::time::Duration;

use engine::KeyOrigin;
use pgp::composed::{Deserializable, SignedPublicKey};
use pgp::crypto::hash::HashAlgorithm;

use crate::{Error, PublicKey, Result};

/// The keyserver asked after the Web Key Directory: keys.openpgp.org's VKS API, which publishes
/// a key for an address only once its owner confirmed the address.
const VKS: &str = "https://keys.openpgp.org/vks/v1/by-email/";

/// HTTPS GET for key lookups, behind a trait so tests use a fake.
pub trait KeyClient {
    /// The body at `url`, or `None` when the server has nothing there (404 or a redirect).
    fn get(&self, url: &str) -> Result<Option<Vec<u8>>>;
}

/// [`KeyClient`] over HTTPS. It follows no redirects, so a lookup reaches only the hosts its URL
/// names; a redirect counts as nothing there, since many domains redirect every path elsewhere.
/// Blocking: call it off the UI thread.
pub struct HttpsKeys {
    agent: ureq::Agent,
    /// Where every request goes instead, for tests against a local server.
    via: Option<String>,
}

const MAX_KEY_BYTES: u64 = 1024 * 1024;

impl HttpsKeys {
    fn new(via: Option<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .https_only(via.is_none())
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        HttpsKeys {
            agent: config.into(),
            via,
        }
    }

    /// Sends every request to `base` instead, as `{base}/{host}/{path}`: for tests against a
    /// local HTTP server.
    pub fn via(base: &str) -> Self {
        Self::new(Some(base.to_owned()))
    }
}

impl Default for HttpsKeys {
    fn default() -> Self {
        Self::new(None)
    }
}

impl KeyClient for HttpsKeys {
    fn get(&self, url: &str) -> Result<Option<Vec<u8>>> {
        let fail = |error: ureq::Error| Error::Lookup(format!("{url}: {error}"));
        let sent = match &self.via {
            Some(base) => format!("{base}/{}", url.trim_start_matches("https://")),
            None => url.to_owned(),
        };
        let mut response = self.agent.get(&sent).call().map_err(fail)?;
        match response.status().as_u16() {
            200 => Ok(Some(
                response
                    .body_mut()
                    .with_config()
                    .limit(MAX_KEY_BYTES)
                    .read_to_vec()
                    .map_err(fail)?,
            )),
            300..=399 | 404 => Ok(None),
            status => Err(Error::Lookup(format!("{url}: HTTP {status}"))),
        }
    }
}

/// Finds the public key for `email` online, as Thunderbird does: in its domain's Web Key
/// Directory, then on keys.openpgp.org. Only `email` is sent, and only to its domain and
/// keys.openpgp.org. `None` when neither publishes a valid key with that address; an error when
/// either couldn't be asked and the other had no key, so a failed lookup isn't taken for no key.
pub fn find_key(email: &str, client: &dyn KeyClient) -> Result<Option<(PublicKey, KeyOrigin)>> {
    if wkd_urls(email).is_none() {
        return Err(Error::Lookup(format!("not an address: {email}")));
    }
    let wkd = wkd_lookup(email, client);
    if let Ok(Some(key)) = wkd {
        return Ok(Some((key, KeyOrigin::Wkd)));
    }
    match client.get(&format!("{VKS}{}", percent_encode(email))) {
        Ok(found) => match found.and_then(|body| key_for(&body, email)) {
            Some(key) => Ok(Some((key, KeyOrigin::Keyserver))),
            None => wkd.map(|_| None),
        },
        Err(error) => wkd.and(Err(error)),
    }
}

/// Looks up the public key for `email` in its domain's Web Key Directory, trying the advanced
/// method, then the direct one (draft-koch-openpgp-webkey-service §3.1). `None` when neither
/// publishes a valid key with that address.
fn wkd_lookup(email: &str, client: &dyn KeyClient) -> Result<Option<PublicKey>> {
    let urls = wkd_urls(email).ok_or_else(|| Error::Lookup(format!("not an address: {email}")))?;
    let mut outcome = Ok(None);
    for url in urls {
        outcome = client.get(&url);
        if let Ok(Some(body)) = &outcome
            && let Some(key) = key_for(body, email)
        {
            return Ok(Some(key));
        }
    }
    outcome.map(|_| None)
}

/// The advanced and the direct WKD URL for `email`.
fn wkd_urls(email: &str) -> Option<[String; 2]> {
    let (local, domain) = email.rsplit_once('@')?;
    if local.is_empty() || domain.is_empty() {
        return None;
    }
    let domain = domain.to_ascii_lowercase();
    let digest = HashAlgorithm::Sha1
        .digest(local.to_ascii_lowercase().as_bytes())
        .ok()?;
    let path = format!("hu/{}?l={}", zbase32(&digest), percent_encode(local));
    Some([
        format!("https://openpgpkey.{domain}/.well-known/openpgpkey/{domain}/{path}"),
        format!("https://{domain}/.well-known/openpgpkey/{path}"),
    ])
}

fn key_for(body: &[u8], email: &str) -> Option<PublicKey> {
    let (keys, _) = SignedPublicKey::from_reader_many(body).ok()?;
    keys.filter_map(std::result::Result::ok)
        .filter(|key| key.verify_bindings().is_ok())
        .map(PublicKey)
        .find(|key| key.has_email(email))
}

/// z-base-32 (RFC 6189 §5.1.6), as WKD hashes are written.
fn zbase32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for &byte in bytes {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[(buffer >> bits) as usize & 31]));
        }
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[(buffer << (5 - bits)) as usize & 31]));
    }
    out
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use pgp::ser::Serialize;

    use super::*;

    const BOB: &str = include_str!("../tests/fixtures/bob.pub.asc");
    const ADVANCED: &str = "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/\
                            jycbiujnsxs47xrkethgtj69xuunurok?l=bob";
    const DIRECT: &str =
        "https://example.org/.well-known/openpgpkey/hu/jycbiujnsxs47xrkethgtj69xuunurok?l=bob";

    #[derive(Default)]
    struct FakeWkd {
        responses: HashMap<String, Result<Option<Vec<u8>>>>,
        requested: RefCell<Vec<String>>,
    }

    fn fake(responses: Vec<(&str, Result<Option<Vec<u8>>>)>) -> FakeWkd {
        FakeWkd {
            responses: responses
                .into_iter()
                .map(|(url, response)| (url.to_owned(), response))
                .collect(),
            ..FakeWkd::default()
        }
    }

    impl KeyClient for FakeWkd {
        fn get(&self, url: &str) -> Result<Option<Vec<u8>>> {
            self.requested.borrow_mut().push(url.to_owned());
            self.responses.get(url).cloned().unwrap_or(Ok(None))
        }
    }

    fn bob_binary() -> Vec<u8> {
        PublicKey::from_armored(BOB).unwrap().0.to_bytes().unwrap()
    }

    #[test]
    fn urls_match_the_draft_example() {
        let hash = "iy9q119eutrkn8s1mk4r39qejnbu3n5q";
        assert_eq!(
            wkd_urls("Joe.Doe@Example.ORG"),
            Some([
                format!(
                    "https://openpgpkey.example.org/.well-known/openpgpkey/example.org/hu/{hash}?l=Joe.Doe"
                ),
                format!("https://example.org/.well-known/openpgpkey/hu/{hash}?l=Joe.Doe"),
            ])
        );
    }

    #[test]
    fn local_part_is_percent_encoded() {
        let [advanced, _] = wkd_urls("a+b c@example.org").unwrap();
        assert!(advanced.ends_with("?l=a%2Bb%20c"), "{advanced}");
    }

    #[test]
    fn non_address_has_no_urls() {
        assert_eq!(wkd_urls("example.org"), None);
    }

    #[test]
    fn zbase32_of_a_known_vector() {
        assert_eq!(zbase32(&[0xF0, 0xBF, 0xC7]), "6n9hq");
    }

    #[test]
    fn advanced_method_wins() {
        let wkd = fake(vec![(ADVANCED, Ok(Some(bob_binary())))]);
        let key = wkd_lookup("bob@example.org", &wkd).unwrap();
        assert_eq!(
            (key.map(|k| k.emails()), wkd.requested.into_inner()),
            (
                Some(vec!["bob@example.org".to_owned()]),
                vec![ADVANCED.to_owned()]
            )
        );
    }

    #[test]
    fn falls_back_to_direct_method_when_advanced_fails() {
        let wkd = fake(vec![
            (ADVANCED, Err(Error::Lookup("no such host".into()))),
            (DIRECT, Ok(Some(bob_binary()))),
        ]);
        assert!(wkd_lookup("bob@example.org", &wkd).unwrap().is_some());
    }

    #[test]
    fn key_without_the_address_is_not_returned() {
        let [advanced, direct] = wkd_urls("eve@example.org").unwrap();
        let wkd = fake(vec![
            (&advanced, Ok(Some(bob_binary()))),
            (&direct, Ok(Some(bob_binary()))),
        ]);
        assert_eq!(wkd_lookup("eve@example.org", &wkd), Ok(None));
    }

    #[test]
    fn nothing_published_is_none() {
        assert_eq!(wkd_lookup("bob@example.org", &FakeWkd::default()), Ok(None));
    }

    #[test]
    fn direct_failure_is_an_error() {
        let wkd = fake(vec![(DIRECT, Err(Error::Lookup("HTTP 500".into())))]);
        assert!(wkd_lookup("bob@example.org", &wkd).is_err());
    }
}
