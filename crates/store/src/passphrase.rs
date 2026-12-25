//! A server's root key wrapped under a passphrase its owner types (ADR-0009, section 2): in the key file of a
//! server that starts locked, and in an export that outlives the machine and its TPM2.

use std::fmt;
use std::str::FromStr;

use argon2::{Algorithm, Argon2, Block, Params, Version};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use engine::Secret;
use zeroize::Zeroizing;

use crate::key::KEY_LEN;
use crate::sealed::{RootKey, SEALED_KEY_LEN, SealedKey, framed, unframed};
use crate::{Error, Key, Result};

/// What a passphrase is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passphrase {
    /// The one that unlocks the profile.
    Unlock,
    /// One to unlock a profile that is being made.
    New,
    /// One for an export that is being made.
    ForExport,
    /// The one an export was made with.
    OfExport,
}

/// Asks the owner for a passphrase. Where it chooses a new one, it has them type it twice.
pub type AskPassphrase<'a> = &'a dyn Fn(Passphrase) -> Result<Secret>;

/// The second parameters RFC 9106 recommends, for machines that can't spare 2 GiB: 64 MiB, 3 passes, 4 lanes.
const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;
const LANES: u32 = 4;
/// The most that opening a wrapped key may cost, as its parameters come from a file: 1 GiB, 16 passes and
/// 16 lanes.
const MOST: [u32; 3] = [1024 * 1024, 16, 16];
const SALT_LEN: usize = 16;
/// The associated data of a wrapped root key.
const ROOT_KEY: &str = "root-key";

/// The parameters, the salt and the sealed root key.
pub(crate) const WRAPPED_LEN: usize = 3 * size_of::<u32>() + SALT_LEN + SEALED_KEY_LEN;

/// A root key sealed under the key Argon2id derives from a passphrase. It holds nothing secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Wrapped {
    /// Memory in KiB, passes and lanes.
    cost: [u32; 3],
    salt: [u8; SALT_LEN],
    sealed: SealedKey,
}

impl Wrapped {
    pub(crate) fn wrap(root: &RootKey, passphrase: &Secret) -> Result<Wrapped> {
        let cost = [MEMORY_KIB, PASSES, LANES];
        let mut salt = [0; SALT_LEN];
        getrandom::fill(&mut salt).map_err(|error| Error::Key(error.to_string()))?;
        let sealed = derive(passphrase, &salt, cost)?.seal_key(ROOT_KEY, &root.0)?;
        Ok(Wrapped { cost, salt, sealed })
    }

    pub(crate) fn open(&self, passphrase: &Secret) -> Result<RootKey> {
        derive(passphrase, &self.salt, self.cost)?
            .unseal_key(ROOT_KEY, &self.sealed)
            .map(RootKey)
            .ok_or(Error::WrongPassphrase)
    }

    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let cost = self.cost.map(u32::to_be_bytes);
        [cost.as_flattened(), &self.salt, &self.sealed].concat()
    }

    /// What [`to_bytes`](Wrapped::to_bytes) wrote, or `None` if it is something else.
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Wrapped> {
        let (cost, rest) = bytes.split_first_chunk::<{ 3 * size_of::<u32>() }>()?;
        let (salt, sealed) = rest.split_first_chunk()?;
        let (cost, _) = cost.as_chunks();
        let cost = [cost[0], cost[1], cost[2]].map(u32::from_be_bytes);
        let affordable = cost.iter().zip(MOST).all(|(cost, most)| *cost <= most);
        affordable.then_some(Wrapped {
            cost,
            salt: *salt,
            sealed: sealed.try_into().ok()?,
        })
    }
}

pub(crate) fn derive(passphrase: &Secret, salt: &[u8], [memory, passes, lanes]: [u32; 3]) -> Result<Key> {
    let failed = |error: argon2::Error| Error::Key(format!("Argon2id: {error}"));
    let params = Params::new(memory, passes, lanes, Some(KEY_LEN)).map_err(failed)?;
    let mut blocks = Zeroizing::new(vec![Block::new(); params.block_count()]);
    let mut key = Key::from_bytes([0; KEY_LEN]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            passphrase.expose().as_bytes(),
            salt,
            &mut key.0,
            blocks.as_mut_slice(),
        )
        .map_err(failed)?;
    Ok(key)
}

/// A server's root key as its owner keeps it away from the server: one line of text, and nothing without the
/// passphrase it was made with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootKeyExport(pub(crate) Wrapped);

const EXPORT_MAGIC: &[u8] = b"merle-root-key";
const EXPORT_VERSION: u8 = 1;

impl fmt::Display for RootKeyExport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&BASE64_STANDARD.encode(framed(EXPORT_MAGIC, EXPORT_VERSION, &self.0.to_bytes())))
    }
}

impl FromStr for RootKeyExport {
    type Err = Error;

    fn from_str(text: &str) -> Result<RootKeyExport> {
        let corrupt = |why: &str| Error::CorruptExport(why.to_owned());
        let text: String = text.split_ascii_whitespace().collect();
        let file = BASE64_STANDARD
            .decode(text)
            .map_err(|_| corrupt("it is not base64"))?;
        let (version, body) = unframed(EXPORT_MAGIC, &file).map_err(corrupt)?;
        if version != EXPORT_VERSION {
            return Err(corrupt("a newer version of Merle made it"));
        }
        Wrapped::from_bytes(body)
            .map(RootKeyExport)
            .ok_or_else(|| corrupt("it holds no wrapped key"))
    }
}
