//! Autocrypt Level 1 (https://autocrypt.org/level1.html): the `Autocrypt` header that offers the
//! sender's public key with every message, and reading the key out of a received one.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::{PublicKey, Result};

/// Base64 characters per line of a folded `keydata` attribute.
const KEYDATA_LINE: usize = 72;

/// The value of an `Autocrypt` header offering `key` for `address` (§2.1), with its key data
/// folded onto lines of their own.
pub fn autocrypt_header(address: &str, key: &PublicKey) -> Result<String> {
    let keydata = STANDARD.encode(key.to_bytes()?);
    let lines: Vec<&str> = keydata
        .as_bytes()
        .chunks(KEYDATA_LINE)
        .filter_map(|line| std::str::from_utf8(line).ok())
        .collect();
    Ok(format!("addr={address}; keydata=\r\n {}", lines.join("\r\n ")))
}

/// The key the `Autocrypt` header of `raw` offers for `from`, the address it is from: `None`
/// unless exactly one header names that address, has key data and no attribute it doesn't
/// know, and carries a key with that address in a user ID (§2.3).
pub fn autocrypt_key(raw: &[u8], from: &str) -> Option<PublicKey> {
    let mut offered = engine::header_fields(raw)
        .into_iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("Autocrypt"))
        .filter_map(|(_, value)| keydata_for(&value, from));
    let keydata = offered.next().filter(|_| offered.next().is_none())?;
    let key = PublicKey::from_bytes(&STANDARD.decode(keydata).ok()?).ok()?;
    key.has_email(from).then_some(key)
}

/// The key data of one header value, when it names `from` and nothing it doesn't know.
fn keydata_for(value: &str, from: &str) -> Option<String> {
    let (mut addr, mut keydata) = (None, None);
    for attribute in value.split(';') {
        let (name, value) = attribute.split_once('=')?;
        match name.trim() {
            "addr" => addr = Some(value.trim()),
            "keydata" => keydata = Some(value.split_whitespace().collect::<String>()),
            "prefer-encrypt" => {}
            other if other.starts_with('_') => {}
            _ => return None,
        }
    }
    addr.filter(|addr| addr.eq_ignore_ascii_case(from)).and(keydata)
}
