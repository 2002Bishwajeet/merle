//! `gpg` writes about one unprotected Ed25519 key in 256 with a leading zero byte in a secret
//! number, and sums it into the checksum. rPGP drops the byte before it sums, and refuses the key
//! (<https://github.com/rpgp/rpgp/issues/901>).

use std::io::Read as _;

use pgp::armor::Dearmor;
use pgp::crypto::public_key::PublicKeyAlgorithm as Algorithm;
use pgp::packet::PacketHeader;
use pgp::ser::Serialize as _;
use pgp::types::{Mpi, PacketLength, PublicParams, Tag};
use zeroize::Zeroizing;

/// The packets of `armored` with the secret numbers of its unprotected keys written without
/// leading zeros, where their checksum is right for them as written. `None` if there is nothing
/// to rewrite.
pub(crate) fn strip(armored: &str) -> Option<Zeroizing<Vec<u8>>> {
    // Both buffers hold secrets, so neither may grow and leave a copy behind.
    let mut binary = Zeroizing::new(Vec::with_capacity(armored.len()));
    Dearmor::new(armored.as_bytes()).read_to_end(&mut binary).ok()?;
    let mut stripped = Zeroizing::new(Vec::with_capacity(binary.len().saturating_mul(3)));
    let mut changed = false;
    let mut rest = binary.as_slice();
    while !rest.is_empty() {
        let header = PacketHeader::try_from_reader(&mut rest).ok()?;
        let PacketLength::Fixed(length) = header.packet_length() else {
            return None;
        };
        let (body, after) = rest.split_at_checked(usize::try_from(length).ok()?)?;
        rest = after;
        let rewritten = match header.tag() {
            Tag::SecretKey | Tag::SecretSubkey => secret_body(body),
            _ => None,
        };
        changed |= rewritten.is_some();
        let body = rewritten.as_ref().map_or(body, |body| body.as_slice());
        // A new-format header with a five-octet length.
        stripped.extend([0xC0 | u8::from(header.tag()), 0xFF]);
        stripped.extend(u32::try_from(body.len()).ok()?.to_be_bytes());
        stripped.extend_from_slice(body);
    }
    changed.then_some(stripped)
}

/// The body of an unprotected version 4 secret key packet, rewritten.
fn secret_body(body: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    // Version, creation time, algorithm, then the public numbers.
    let [4, _, _, _, _, algorithm, numbers @ ..] = body else {
        return None;
    };
    let algorithm = Algorithm::from(*algorithm);
    // The algorithms whose secret parts are all MPIs.
    if !matches!(
        algorithm,
        Algorithm::RSA
            | Algorithm::RSAEncrypt
            | Algorithm::RSASign
            | Algorithm::DSA
            | Algorithm::Elgamal
            | Algorithm::ElgamalEncrypt
            | Algorithm::ECDSA
            | Algorithm::ECDH
            | Algorithm::EdDSALegacy
    ) {
        return None;
    }
    let mut rest = numbers;
    PublicParams::try_from_reader(algorithm, None, &mut rest).ok()?;
    // S2K usage 0: unprotected.
    let [0, secret @ .., high, low] = rest else {
        return None;
    };
    if checksum(secret) != [*high, *low] {
        return None;
    }
    let mut numbers = Zeroizing::new(Vec::with_capacity(secret.len()));
    let mut unread = secret;
    while !unread.is_empty() {
        Mpi::try_from_reader(&mut unread)
            .ok()?
            .to_writer(&mut *numbers)
            .ok()?;
    }
    if numbers.as_slice() == secret {
        return None;
    }
    let public = body.get(..body.len() - rest.len() + 1)?;
    let mut rewritten = Zeroizing::new(Vec::with_capacity(body.len()));
    rewritten.extend_from_slice(public);
    rewritten.extend_from_slice(&numbers);
    rewritten.extend(checksum(&numbers));
    Some(rewritten)
}

/// The sum of the bytes, modulo 65536.
fn checksum(bytes: &[u8]) -> [u8; 2] {
    bytes
        .iter()
        .fold(0_u16, |sum, &byte| sum.wrapping_add(byte.into()))
        .to_be_bytes()
}
