use std::fmt;
use std::time::{Duration, SystemTime};

use engine::Address;
use pgp::composed::{
    ArmorOptions, Deserializable, EncryptionCaps, KeyType, SecretKeyParamsBuilder, SignedKeyDetails,
    SignedPublicKey, SignedPublicSubKey, SignedSecretKey, SubkeyParamsBuilder,
};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::packet::{
    KeyFlags, PacketTrait as _, RevocationCode, SecretKey, Signature, SignatureConfig, SignatureType,
    Subpacket, SubpacketData, UserAttribute,
};
use pgp::ser::Serialize;
use pgp::types::{ExpirationDuration, KeyDetails, Password, PublicParams, SigningKey, Timestamp};
use zeroize::{Zeroize as _, Zeroizing};

use crate::wkd::MAX_KEY_BYTES;
use crate::{Error, Result, SignatureStatus, leading_zeros};

/// Upper-case hex fingerprint of an OpenPGP key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub String);

impl From<pgp::types::Fingerprint> for Fingerprint {
    fn from(fingerprint: pgp::types::Fingerprint) -> Self {
        Fingerprint(format!("{fingerprint:X}"))
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why mail to an address can't be encrypted to a key now. Reads on from "the key for bob@…".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unusable {
    Revoked,
    Expired,
    /// The key no longer vouches for the user ID that names the address.
    NotForAddress,
    NoEncryptionSubkey,
}

impl fmt::Display for Unusable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Unusable::Revoked => "has been revoked",
            Unusable::Expired => "has expired",
            Unusable::NotForAddress => "is no longer valid for that address",
            Unusable::NoEncryptionSubkey => "can't encrypt",
        })
    }
}

/// A public key (certificate) whose self-signatures have been checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKey(pub(crate) SignedPublicKey);

impl PublicKey {
    /// Parses one armored public key, as exported by GnuPG or [`PublicKey::to_armored`].
    pub fn from_armored(armored: &str) -> Result<PublicKey> {
        let (key, _) = SignedPublicKey::from_reader_single(armored.as_bytes())?;
        PublicKey::checked(key)
    }

    pub fn to_armored(&self) -> Result<String> {
        Ok(self.0.to_armored_string(ArmorOptions::default())?)
    }

    /// Parses one binary public key, as [`PublicKey::to_bytes`] writes it.
    pub fn from_bytes(bytes: &[u8]) -> Result<PublicKey> {
        PublicKey::checked(SignedPublicKey::from_bytes(bytes)?)
    }

    /// `key` without what others certified, if its own signatures check out.
    pub(crate) fn checked(mut key: SignedPublicKey) -> Result<PublicKey> {
        drop_foreign_certifications(&key.primary_key, &mut key.details);
        key.verify_bindings()?;
        Ok(PublicKey(key))
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        Ok(self.0.to_bytes()?)
    }

    /// The key with every signature, user ID, photo and subkey that it or `copy`, another copy of it,
    /// has, but for a direct key signature whose end for the key the other copy has since overruled. For
    /// each of those the newest signature counts, whichever copy it came in. Refused when `copy` is of
    /// another key or the two are too large together, so that a key can't grow with every copy.
    pub fn merged(self, copy: PublicKey) -> Result<PublicKey> {
        let (print, other) = (self.fingerprint(), copy.fingerprint());
        if print != other {
            return Err(Error::OtherKey(other.0, print.0));
        }
        let (PublicKey(mut key), PublicKey(copy)) = (self, copy);
        if key.write_len() + copy.write_len() > 2 * MAX_KEY_BYTES {
            return Err(Error::KeyTooLarge(print.0));
        }
        let copies = [key.details.clone(), copy.details.clone()];
        let (details, more) = (&mut key.details, copy.details);
        add_signatures(&mut details.revocation_signatures, more.revocation_signatures);
        add_signatures(&mut details.direct_signatures, more.direct_signatures);
        details.users = united(
            std::mem::take(&mut details.users).into_iter().chain(more.users),
            |user| user.id.to_bytes(),
            |user| &mut user.signatures,
        )?;
        details.user_attributes = united(
            std::mem::take(&mut details.user_attributes)
                .into_iter()
                .chain(more.user_attributes),
            |photo| photo.attr.to_bytes(),
            |photo| &mut photo.signatures,
        )?;
        drop_overruled_end(details, &copies);
        key.public_subkeys = united(
            key.public_subkeys.into_iter().chain(copy.public_subkeys),
            |subkey| subkey.key.to_bytes(),
            |subkey| &mut subkey.signatures,
        )?;
        PublicKey::checked(key)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.0.fingerprint().into()
    }

    pub fn created(&self) -> SystemTime {
        self.0.primary_key.created_at().into()
    }

    /// When the key expires, by its self-signatures that count at `at`; `None` for never.
    pub fn expires(&self, at: SystemTime) -> Option<SystemTime> {
        let lifetime = primary_lifetime(&self.0.details, at)?;
        ends(self.0.primary_key.created_at(), lifetime)
    }

    /// When mail can no longer be encrypted to the key: when it expires, or the last of its encryption
    /// subkeys that aren't revoked does, whichever is first. Read at `at`; `None` for never.
    pub fn encrypts_until(&self, at: SystemTime) -> Option<SystemTime> {
        self.subkeys_last_until(at, encrypts)
    }

    /// When the key can no longer sign mail: when it expires, or the last of its signing subkeys that
    /// aren't revoked does if the primary key may not sign. Read at `at`; `None` for never, and for a
    /// key without anything to sign with.
    pub fn signs_until(&self, at: SystemTime) -> Option<SystemTime> {
        if primary_signs(&self.0.details, at) {
            return self.expires(at);
        }
        self.subkeys_last_until(at, KeyFlags::sign)
    }

    /// When the key expires, or the last of its `capable` subkeys that aren't revoked does.
    fn subkeys_last_until(&self, at: SystemTime, capable: impl Fn(&KeyFlags) -> bool) -> Option<SystemTime> {
        let subkeys = self.0.public_subkeys.iter().filter_map(|subkey| {
            let binding = newest(&subkey.signatures, at)
                .filter(|binding| !revoked(&subkey.signatures) && capable(&binding.key_flags()))?;
            let lifetime = binding.key_expiration_time();
            Some(lifetime.and_then(|lifetime| ends(subkey.key.created_at(), lifetime)))
        });
        let last = subkeys.max_by_key(|end| (end.is_none(), *end)).flatten();
        self.expires(at).into_iter().chain(last).min()
    }

    /// The lower-cased email addresses of the key's user IDs.
    pub fn emails(&self) -> Vec<String> {
        emails(&self.0.details)
    }

    pub fn has_email(&self, email: &str) -> bool {
        self.emails().contains(&email.to_lowercase())
    }

    /// The bytes of the key's photo at `at`, the one certified last, while the key stands for `email` and
    /// neither is revoked. Whoever made the key chose them, and nothing here says they are an image.
    pub fn photo(&self, email: &str, at: SystemTime) -> Option<&[u8]> {
        let PublicKey(key) = self;
        stands_for(&key.primary_key, &key.details, email, at).ok()?;
        let images = key.details.user_attributes.iter().filter_map(|photo| {
            let UserAttribute::Image { data, .. } = &photo.attr else {
                return None;
            };
            let certified = newest(&photo.signatures, at)
                .filter(|sig| sig.typ() != Some(SignatureType::CertRevocation))?;
            Some((certified.created(), data))
        });
        let (_, data) = images.max_by_key(|(certified, _)| *certified)?;
        Some(data)
    }

    /// Whether the key can sign mail from `email` at `at`: the key, its user ID for `email` and
    /// what it signs with are neither expired nor revoked.
    pub fn signs_for(&self, email: &str, at: SystemTime) -> bool {
        let PublicKey(key) = self;
        stands_for(&key.primary_key, &key.details, email, at).is_ok()
            && (primary_signs(&key.details, at)
                || key
                    .public_subkeys
                    .iter()
                    .any(|subkey| subkey_signs(&subkey.key, &subkey.signatures, at)))
    }

    /// Whether mail to `email` can be encrypted to the key at `at`: the key, its user ID for
    /// `email` and an encryption subkey are neither expired nor revoked.
    pub fn encrypts_for(&self, email: &str, at: SystemTime) -> bool {
        self.check_encrypts_for(email, at).is_ok()
    }

    /// [`PublicKey::encrypts_for`], saying why not.
    pub fn check_encrypts_for(&self, email: &str, at: SystemTime) -> std::result::Result<(), Unusable> {
        let PublicKey(key) = self;
        stands_for(&key.primary_key, &key.details, email, at)?;
        if live_encryption_subkeys(key, at).is_empty() {
            return Err(Unusable::NoEncryptionSubkey);
        }
        Ok(())
    }
}

/// The key among the user's `own` that signs mail from `email` at `at`: the first that also
/// encrypts, or else the first that signs. Expired and revoked keys only open and check old mail.
pub fn own_signing_key<'k>(own: &'k [PublicKey], email: &str, at: SystemTime) -> Option<&'k PublicKey> {
    own_key(own, email, at).or_else(|| own.iter().find(|key| key.signs_for(email, at)))
}

/// The key among the user's `own` that mail to `email` is encrypted to at `at`, and that their own
/// mail offers for replies: the first that also signs, or else the first that encrypts.
pub fn own_encryption_key<'k>(own: &'k [PublicKey], email: &str, at: SystemTime) -> Option<&'k PublicKey> {
    own_key(own, email, at).or_else(|| own.iter().find(|key| key.encrypts_for(email, at)))
}

/// The first of the user's `own` keys that both signs and encrypts for `email` at `at`.
fn own_key<'k>(own: &'k [PublicKey], email: &str, at: SystemTime) -> Option<&'k PublicKey> {
    own.iter()
        .find(|key| key.signs_for(email, at) && key.encrypts_for(email, at))
}

/// Where secret keys are kept: the encrypted store (ADR-0003). This crate hands secret keys to
/// it and nowhere else; it stores them without a passphrase because the store is encrypted.
pub trait SecretKeyStore {
    /// Keeps `key` (binary OpenPGP transferable secret key), replacing one with the same
    /// fingerprint, and wipes it.
    fn save_secret_key(&mut self, fingerprint: &Fingerprint, key: Vec<u8>) -> Result<()>;

    /// Every secret key saved, in the form it was saved. The caller wipes them.
    fn secret_keys(&self) -> Result<Vec<Vec<u8>>>;
}

/// Generates an Ed25519 signing key for `owner`, saves the secret key in `store` and returns the public key to
/// publish. It has two encryption subkeys: a quantum-safe one (ML-KEM-768 with X25519, RFC 9980), and one on
/// Curve25519 for apps that don't know the first.
pub fn generate_key(owner: &Address, store: &mut dyn SecretKeyStore) -> Result<PublicKey> {
    let user_id = match &owner.name {
        Some(name) => format!("{name} <{}>", owner.email),
        None => format!("<{}>", owner.email),
    };
    let encryption = |key_type| {
        SubkeyParamsBuilder::default()
            .key_type(key_type)
            .can_encrypt(EncryptionCaps::All)
            .build()
            .map_err(|e| Error::Pgp(e.to_string()))
    };
    let key = SecretKeyParamsBuilder::default()
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id(user_id)
        .subkeys(vec![
            encryption(KeyType::ECDH(ECCCurve::Curve25519Legacy))?,
            encryption(KeyType::MlKem768X25519)?,
        ])
        .build()
        .map_err(|e| Error::Pgp(e.to_string()))?
        .generate(&mut rand::rng())?;
    save(&key, store)
}

/// Whether the `armored` secret key has a passphrase, which [`import_secret_key`] then needs.
pub fn has_passphrase(armored: &str) -> Result<bool> {
    let key = read_secret_key(armored)?;
    let mut subkeys = key.secret_subkeys.iter();
    Ok(key.primary_key.secret_params().is_encrypted()
        || subkeys.any(|subkey| subkey.key.secret_params().is_encrypted()))
}

/// Imports an armored secret key, removing its `passphrase` (empty for none), saves it in
/// `store` and returns its public key. Refused when it lacks a secret subkey of the copy in `store`.
pub fn import_secret_key(
    armored: &str,
    passphrase: &str,
    store: &mut dyn SecretKeyStore,
) -> Result<PublicKey> {
    let mut key = read_secret_key(armored)?;
    drop_foreign_certifications(&key.primary_key, &mut key.details);
    key.verify_bindings()?;
    let mut kept = secret_keys(store)?.into_iter();
    if let Some(kept) = kept.find(|kept| kept.fingerprint() == key.fingerprint()) {
        let prints = |key: &SignedSecretKey| -> Vec<_> {
            let subkeys = key.secret_subkeys.iter();
            subkeys.map(|subkey| subkey.key.fingerprint()).collect()
        };
        let imported = prints(&key);
        if prints(&kept).iter().any(|print| !imported.contains(print)) {
            return Err(Error::OlderCopy);
        }
    }
    let passphrase = Password::from(passphrase);
    key.primary_key.remove_password(&passphrase)?;
    for subkey in &mut key.secret_subkeys {
        subkey.key.remove_password(&passphrase)?;
    }
    save(&key, store)
}

/// Parses the first armored secret key, one that `gpg` wrote with leading zeros too.
fn read_secret_key(armored: &str) -> Result<SignedSecretKey> {
    match SignedSecretKey::from_reader_single(armored.as_bytes()) {
        Ok((key, _)) => Ok(key),
        Err(error) => match leading_zeros::strip(armored) {
            Some(packets) => Ok(SignedSecretKey::from_bytes(packets.as_slice())?),
            None => Err(error.into()),
        },
    }
}

/// Removes the certifications and direct key signatures that name an issuer other than
/// `primary`, and the user IDs and photos left without any: nothing here checks or trusts what
/// another key vouches for. One that names no issuer, or `primary`, stays, to be verified as the
/// key's own.
fn drop_foreign_certifications(primary: &impl KeyDetails, details: &mut SignedKeyDetails) {
    let own = |sig: &Signature| {
        (sig.issuer_key_id().is_empty() && sig.issuer_fingerprint().is_empty()) || names_issuer(sig, primary)
    };
    details.direct_signatures.retain(own);
    details.users.retain_mut(|user| {
        user.signatures.retain(own);
        !user.signatures.is_empty()
    });
    details.user_attributes.retain_mut(|photo| {
        photo.signatures.retain(own);
        !photo.signatures.is_empty()
    });
}

/// `components` with those of the same `content` as one, which has the `signatures` of them all. A copy
/// may list a user ID twice, its revocation at only one of them.
fn united<T>(
    components: impl IntoIterator<Item = T>,
    content: impl Fn(&T) -> pgp::errors::Result<Vec<u8>>,
    signatures: impl Fn(&mut T) -> &mut Vec<Signature>,
) -> Result<Vec<T>> {
    let mut united: Vec<(Vec<u8>, T)> = Vec::new();
    for mut component in components {
        let content = content(&component)?;
        match united.iter_mut().find(|(known, _)| *known == content) {
            Some((_, known)) => add_signatures(signatures(known), std::mem::take(signatures(&mut component))),
            None => united.push((content, component)),
        }
    }
    Ok(united.into_iter().map(|(_, component)| component).collect())
}

/// Adds those of `more` that `signatures` lacks. Anyone can change what a signature doesn't cover, so
/// two are the same when what was computed is.
fn add_signatures(signatures: &mut Vec<Signature>, more: Vec<Signature>) {
    for signature in more {
        if signatures
            .iter()
            .all(|known| known.signature() != signature.signature())
        {
            signatures.push(signature);
        }
    }
}

/// Drops the direct key signatures of `merged` that name an end for the key when a newer certification says
/// how long it lasts and came only in the one of the two `copies` without such a signature. They would
/// count before any certification.
fn drop_overruled_end(merged: &mut SignedKeyDetails, copies: &[SignedKeyDetails; 2]) {
    // No signature has expired by then, so the answer doesn't change with the day of the merge.
    let at = SystemTime::UNIX_EPOCH;
    let Some(certified) = certified_last(merged, at) else {
        return;
    };
    let has = |copy: &SignedKeyDetails| {
        let mut signatures = copy.users.iter().flat_map(|user| &user.signatures);
        signatures.any(|sig| sig.signature() == certified.signature())
    };
    let overrules = |copy, other| {
        has(copy) && !has(other) && direct_end(copy, at).is_none() && direct_end(other, at).is_some()
    };
    let [one, other] = copies;
    if overrules(one, other) || overrules(other, one) {
        let since = certified.created();
        merged
            .direct_signatures
            .retain(|sig| !names_end(sig) || sig.created() >= since);
    }
}

/// Whether `signature` names `key` as its issuer, by fingerprint or key ID.
pub(crate) fn names_issuer(signature: &Signature, key: &impl KeyDetails) -> bool {
    signature.issuer_fingerprint().contains(&&key.fingerprint())
        || signature.issuer_key_id().contains(&&key.legacy_key_id())
}

fn save(key: &SignedSecretKey, store: &mut dyn SecretKeyStore) -> Result<PublicKey> {
    store.save_secret_key(&key.fingerprint().into(), key.to_bytes()?)?;
    Ok(PublicKey(key.to_public_key()))
}

/// The secret key in `store` with `fingerprint`, armored and protected with `passphrase`, to move
/// to another device or keep as a backup.
pub fn export_secret_key(
    fingerprint: &Fingerprint,
    passphrase: &str,
    store: &dyn SecretKeyStore,
) -> Result<String> {
    let mut key = secret_key(fingerprint, store)?;
    let passphrase = Password::from(passphrase);
    let mut rng = rand::rng();
    key.primary_key.set_password(&mut rng, &passphrase)?;
    for subkey in &mut key.secret_subkeys {
        subkey.key.set_password(&mut rng, &passphrase)?;
    }
    Ok(key.to_armored_string(ArmorOptions::default())?)
}

fn secret_key(fingerprint: &Fingerprint, store: &dyn SecretKeyStore) -> Result<SignedSecretKey> {
    secret_keys(store)?
        .into_iter()
        .find(|key| Fingerprint::from(key.fingerprint()) == *fingerprint)
        .ok_or_else(|| Error::NoSecretKey(fingerprint.0.clone()))
}

/// Makes the secret key in `store` with `fingerprint` expire at `until`, or never, and returns its
/// public key. The primary key signs itself, its user IDs and its subkeys again, expired ones too;
/// what was revoked stays revoked. Refused, and the key left as it was, when it can't sign.
pub fn set_expiry(
    fingerprint: &Fingerprint,
    until: Option<SystemTime>,
    store: &mut dyn SecretKeyStore,
) -> Result<PublicKey> {
    if until.is_some_and(|until| until <= SystemTime::now()) {
        return Err(Error::BadExpiry);
    }
    let mut key = secret_key(fingerprint, store)?;
    if !key.details.revocation_signatures.is_empty() {
        return Err(Error::UnusableKey(fingerprint.0.clone(), Unusable::Revoked));
    }
    let refused =
        |error: pgp::errors::Error| Error::CannotSignItself(fingerprint.0.clone(), error.to_string());

    let (primary, details) = (&key.primary_key, &mut key.details);
    let (public, unlocked) = (primary.public_key(), Password::empty());
    let lifetime = lifetime_until(primary.created_at(), until)?;
    renew(&mut details.direct_signatures, primary, lifetime, |config| {
        config.sign_key(primary, &unlocked, public)
    })
    .map_err(refused)?;
    for user in &mut details.users {
        renew(&mut user.signatures, primary, lifetime, |config| {
            config.sign_certification(primary, public, &unlocked, user.id.tag(), &user.id)
        })
        .map_err(refused)?;
    }
    for photo in &mut details.user_attributes {
        renew(&mut photo.signatures, primary, lifetime, |config| {
            config.sign_certification(primary, public, &unlocked, photo.attr.tag(), &photo.attr)
        })
        .map_err(refused)?;
    }
    let subkeys = key
        .secret_subkeys
        .iter_mut()
        .map(|subkey| (subkey.key.public_key(), &mut subkey.signatures))
        .chain(
            key.public_subkeys
                .iter_mut()
                .map(|subkey| (&subkey.key, &mut subkey.signatures)),
        )
        .filter(|(_, signatures)| !revoked(signatures));
    for (subkey, signatures) in subkeys {
        let lifetime = lifetime_until(subkey.created_at(), until)?;
        renew(signatures, primary, lifetime, |config| {
            config.sign_subkey_binding(primary, public, &unlocked, subkey)
        })
        .map_err(refused)?;
    }
    key.verify_bindings().map_err(refused)?;
    save(&key, store)
}

/// How long a key made at `created` lasts to expire at `until`.
fn lifetime_until(created: Timestamp, until: Option<SystemTime>) -> Result<Option<ExpirationDuration>> {
    let lasts = |until: SystemTime| until.duration_since(created.into()).ok()?.try_into().ok();
    until
        .map(|until| lasts(until).ok_or(Error::BadExpiry))
        .transpose()
}

/// Replaces the newest of `signatures`, by `primary`, with one that `sign` makes: the same but for
/// its date and the key's `lifetime`. A revocation, and a component nobody signed, stay as they are.
fn renew(
    signatures: &mut [Signature],
    primary: &SecretKey,
    lifetime: Option<ExpirationDuration>,
    sign: impl FnOnce(SignatureConfig) -> pgp::errors::Result<Signature>,
) -> pgp::errors::Result<()> {
    let Some(signature) = signatures
        .iter_mut()
        .max_by_key(|sig| precedence(sig))
        .filter(|sig| sig.typ() != Some(SignatureType::CertRevocation))
    else {
        return Ok(());
    };
    let Some(old) = signature.config() else {
        return Ok(());
    };
    // Whoever has the old signature takes the newer of the two, so never the same second.
    let after_old = old
        .created()
        .map_or(0, |created| created.as_secs().saturating_add(1));
    let made = Timestamp::now().max(Timestamp::from_secs(after_old));
    let says = [
        SubpacketData::SignatureCreationTime(made),
        SubpacketData::IssuerFingerprint(primary.fingerprint()),
    ];
    let mut config = SignatureConfig::from_key(&mut rand::rng(), primary, old.typ)?;
    config.hashed_subpackets = says
        .into_iter()
        .chain(lifetime.map(SubpacketData::KeyExpirationTime))
        .map(Subpacket::regular)
        .collect::<pgp::errors::Result<_>>()?;
    let kept = old.hashed_subpackets().filter(|subpacket| {
        !matches!(
            subpacket.data,
            SubpacketData::SignatureCreationTime(_)
                | SubpacketData::SignatureExpirationTime(_)
                | SubpacketData::IssuerFingerprint(_)
                | SubpacketData::KeyExpirationTime(_)
        )
    });
    config.hashed_subpackets.extend(kept.cloned());
    config.unhashed_subpackets.clone_from(&old.unhashed_subpackets);
    *signature = sign(config)?;
    Ok(())
}

/// The public keys of the secret keys in `store`, to show and to publish.
pub fn public_keys(store: &dyn SecretKeyStore) -> Result<Vec<PublicKey>> {
    Ok(secret_keys(store)?
        .into_iter()
        .map(|key| PublicKey(key.to_public_key()))
        .collect())
}

/// Secret keys read from a store, for opening or protecting mail: nothing can be saved. They are wiped when
/// this is dropped.
pub struct ReadOnlyKeys(pub Vec<Vec<u8>>);

impl Drop for ReadOnlyKeys {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl SecretKeyStore for ReadOnlyKeys {
    fn save_secret_key(&mut self, _: &Fingerprint, _: Vec<u8>) -> Result<()> {
        Err(Error::Store("these keys are read-only".into()))
    }

    fn secret_keys(&self) -> Result<Vec<Vec<u8>>> {
        Ok(self.0.clone())
    }
}

/// The secret keys in `store` that decrypt for someone who can time it: those that are Curve25519, P-256, P-384
/// or P-521 in every part, whose arithmetic takes the same time for any secret. ML-KEM-768 comes with X25519, which
/// protects the mail by itself. RSA stays out while the server also signs S/MIME with `rsa` 0.9
/// (RUSTSEC-2023-0071); nothing vouches for the other curves.
pub fn timing_safe_keys(store: &dyn SecretKeyStore) -> Result<ReadOnlyKeys> {
    let safe = |params: &PublicParams| {
        let curve = match params {
            PublicParams::Ed25519(_) | PublicParams::X25519(_) | PublicParams::MlKem768X25519(_) => {
                return true;
            }
            PublicParams::EdDSALegacy(eddsa) => eddsa.curve(),
            PublicParams::ECDSA(ecdsa) => ecdsa.curve(),
            PublicParams::ECDH(ecdh) => ecdh.curve_params.curve(),
            _ => return false,
        };
        matches!(
            curve,
            ECCCurve::Ed25519Legacy
                | ECCCurve::Curve25519Legacy
                | ECCCurve::P256
                | ECCCurve::P384
                | ECCCurve::P521
        )
    };
    let all = ReadOnlyKeys(store.secret_keys()?);
    let mut kept = ReadOnlyKeys(Vec::new());
    for bytes in &all.0 {
        let key = SignedSecretKey::from_bytes(bytes.as_slice())?;
        let mut subkeys = key.secret_subkeys.iter();
        if safe(key.primary_key.public_params()) && subkeys.all(|subkey| safe(subkey.key.public_params())) {
            kept.0.push(bytes.clone());
        }
    }
    Ok(kept)
}

pub(crate) fn secret_keys(store: &dyn SecretKeyStore) -> Result<Vec<SignedSecretKey>> {
    let keys = Zeroizing::new(store.secret_keys()?);
    keys.iter()
        .map(|bytes| Ok(SignedSecretKey::from_bytes(bytes.as_slice())?))
        .collect()
}

pub(crate) fn emails(details: &SignedKeyDetails) -> Vec<String> {
    details
        .users
        .iter()
        .filter_map(|user| user.id.as_str())
        .filter_map(email_of)
        .collect()
}

fn email_of(user_id: &str) -> Option<String> {
    let address = match (user_id.rfind('<'), user_id.rfind('>')) {
        (Some(start), Some(end)) if start < end => &user_id[start + 1..end],
        _ => user_id.trim(),
    };
    address.contains('@').then(|| address.to_lowercase())
}

/// The encryption subkeys that mail goes to at `at`, neither expired nor revoked: the quantum-safe ones, or all
/// if the key has none. One of a kind Merle doesn't know is left out.
pub(crate) fn live_encryption_subkeys(key: &SignedPublicKey, at: SystemTime) -> Vec<&SignedPublicSubKey> {
    let (safe, others): (Vec<_>, Vec<_>) = key
        .public_subkeys
        .iter()
        .filter(|subkey| subkey.key.algorithm().can_encrypt())
        .filter(|subkey| subkey_live(&subkey.key, &subkey.signatures, at, encrypts))
        .partition(|subkey| subkey.key.algorithm().is_pqc());
    if safe.is_empty() { others } else { safe }
}

fn encrypts(flags: &KeyFlags) -> bool {
    flags.encrypt_comms() || flags.encrypt_storage()
}

/// What `key` signs with at `at`: its first signing subkey neither expired nor revoked, or else
/// the primary key if it may sign.
pub(crate) fn signing_key(key: &SignedSecretKey, at: SystemTime) -> Option<&dyn SigningKey> {
    key.secret_subkeys
        .iter()
        .find(|subkey| subkey_signs(&subkey.key, &subkey.signatures, at))
        .map(|subkey| &subkey.key as &dyn SigningKey)
        .or_else(|| primary_signs(&key.details, at).then_some(&key.primary_key as &dyn SigningKey))
}

/// Whether the primary key is neither expired nor revoked at `at`, and vouches for `email`.
fn stands_for(
    primary: &impl KeyDetails,
    details: &SignedKeyDetails,
    email: &str,
    at: SystemTime,
) -> std::result::Result<(), Unusable> {
    if !details.revocation_signatures.is_empty() {
        return Err(Unusable::Revoked);
    }
    if expired(primary.created_at(), primary_lifetime(details, at), at) {
        return Err(Unusable::Expired);
    }
    let email = email.to_lowercase();
    let vouched = details.users.iter().any(|user| {
        user.id.as_str().and_then(email_of).as_ref() == Some(&email)
            && newest(&user.signatures, at)
                .is_some_and(|sig| sig.typ() != Some(SignatureType::CertRevocation))
    });
    if vouched {
        Ok(())
    } else {
        Err(Unusable::NotForAddress)
    }
}

/// How long the primary key lasts: what its newest direct key signature says, or else the certification
/// that says so last.
fn primary_lifetime(details: &SignedKeyDetails, at: SystemTime) -> Option<ExpirationDuration> {
    direct_end(details, at)
        .or_else(|| certified_last(details, at))?
        .key_expiration_time()
}

/// The newest direct key signature, if it names an end for the key.
fn direct_end(details: &SignedKeyDetails, at: SystemTime) -> Option<&Signature> {
    newest(&details.direct_signatures, at).filter(|sig| names_end(sig))
}

/// The certification that says last how long the key lasts, among the newest of each user ID. As in GnuPG,
/// one without an end says nothing, so that a user ID added later doesn't lift the end the others name.
/// Unlike there, it does when an older one of the same user ID names an end: the owner took it off, and a
/// user ID that the renewed copy lacked must not bring it back.
fn certified_last(details: &SignedKeyDetails, at: SystemTime) -> Option<&Signature> {
    let says = details.users.iter().filter_map(|user| {
        let last = newest(&user.signatures, at)?;
        let took_end_off = last.typ() != Some(SignatureType::CertRevocation)
            && user
                .signatures
                .iter()
                .any(|sig| names_end(sig) && sig.created() < last.created());
        (names_end(last) || took_end_off).then_some(last)
    });
    says.max_by_key(|sig| (sig.created(), names_end(sig)))
}

fn names_end(sig: &Signature) -> bool {
    sig.key_expiration_time()
        .is_some_and(|lifetime| lifetime.as_secs().is_some())
}

/// Whether the primary key may sign mail, by its newest direct key signature or else its newest
/// user ID certification. One whose self-signatures name no uses may.
fn primary_signs(details: &SignedKeyDetails, at: SystemTime) -> bool {
    let certifications = details
        .users
        .iter()
        .flat_map(|user| &user.signatures)
        .filter(|sig| sig.typ() != Some(SignatureType::CertRevocation));
    newest(&details.direct_signatures, at)
        .into_iter()
        .chain(newest(certifications, at))
        .map(Signature::key_flags)
        .find(|flags| *flags != KeyFlags::default())
        .is_none_or(|flags| flags.sign())
}

fn subkey_signs(subkey: &impl KeyDetails, signatures: &[Signature], at: SystemTime) -> bool {
    subkey_live(subkey, signatures, at, KeyFlags::sign)
}

fn subkey_live(
    subkey: &impl KeyDetails,
    signatures: &[Signature],
    at: SystemTime,
    capable: impl Fn(&KeyFlags) -> bool,
) -> bool {
    !revoked(signatures)
        && newest(signatures, at).is_some_and(|binding| {
            capable(&binding.key_flags()) && !expired(subkey.created_at(), binding.key_expiration_time(), at)
        })
}

/// The newest of `signatures` that hasn't itself expired at `at`: a revocation over a
/// certification made in the same second.
fn newest<'s>(signatures: impl IntoIterator<Item = &'s Signature>, at: SystemTime) -> Option<&'s Signature> {
    signatures
        .into_iter()
        .filter(|sig| {
            sig.created()
                .is_some_and(|created| !expired(created, sig.signature_expiration_time(), at))
        })
        .max_by_key(|sig| precedence(sig))
}

/// Which of a component's signatures counts: the greatest.
fn precedence(sig: &Signature) -> (Option<Timestamp>, bool) {
    (sig.created(), sig.typ() == Some(SignatureType::CertRevocation))
}

fn expired(created: Timestamp, lifetime: Option<ExpirationDuration>, at: SystemTime) -> bool {
    lifetime
        .and_then(|lifetime| ends(created, lifetime))
        .is_some_and(|end| end <= at)
}

/// When what was made at `created` to last `lifetime` ends; `None` for never.
fn ends(created: Timestamp, lifetime: ExpirationDuration) -> Option<SystemTime> {
    let seconds = lifetime.as_secs()?;
    Some(SystemTime::from(created) + Duration::from_secs(seconds.into()))
}

fn revoked(binding: &[Signature]) -> bool {
    binding.iter().any(revokes_subkey)
}

fn revokes_subkey(sig: &Signature) -> bool {
    sig.typ() == Some(SignatureType::SubkeyRevocation)
}

/// Why a signature that `subkey` of `key` made at `made`, or its primary key without one, doesn't count.
pub(crate) fn ended(
    key: &SignedPublicKey,
    subkey: Option<&SignedPublicSubKey>,
    made: Timestamp,
) -> Option<SignatureStatus> {
    let details = &key.details;
    let (revocations, bindings): (Vec<_>, Vec<_>) = subkey
        .iter()
        .flat_map(|subkey| &subkey.signatures)
        .partition(|sig| revokes_subkey(sig));
    let mut revocations = details.revocation_signatures.iter().chain(revocations);
    if revocations.any(|revocation| !spares(revocation, made)) {
        return Some(SignatureStatus::Revoked);
    }
    let at = SystemTime::from(made);
    let subkey_expired = subkey.is_some_and(|subkey| {
        newest(bindings, at)
            .is_none_or(|binding| expired(subkey.created_at(), binding.key_expiration_time(), at))
    });
    let key_expired = expired(key.primary_key.created_at(), primary_lifetime(details, at), at);
    (key_expired || subkey_expired).then_some(SignatureStatus::Expired)
}

/// Whether what the key signed at `made` still counts after `revocation`: only when it says that the key
/// was replaced or retired, and later (RFC 9580 §5.2.3.31). For any other reason, or none, someone else may
/// have the key and give what they sign any date.
fn spares(revocation: &Signature, made: Timestamp) -> bool {
    matches!(
        revocation.revocation_reason_code(),
        Some(RevocationCode::KeySuperseded | RevocationCode::KeyRetired)
    ) && revocation.created().is_some_and(|revoked| made < revoked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn email_of_named_user_id() {
        assert_eq!(
            email_of("Ann Example <Ann@Example.org>"),
            Some("ann@example.org".into())
        );
    }

    #[test]
    fn email_of_bare_address() {
        assert_eq!(email_of("ann@example.org"), Some("ann@example.org".into()));
    }

    #[test]
    fn user_id_without_address_has_no_email() {
        assert_eq!(email_of("Ann Example"), None);
    }
}
