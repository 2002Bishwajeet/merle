//! Keys made at test time whose self-signatures carry dates of their own, so what has expired or
//! been revoked doesn't depend on the day a test runs.

use std::num::NonZero;
use std::time::SystemTime;

use engine::Identity;
use mail_mime::{Draft, build_body, build_signed};
use pgp::composed::{
    ArmorOptions, DetachedSignature, EncryptionCaps, KeyType, MessageBuilder, SecretKeyParamsBuilder,
    SignedSecretKey, SubkeyParamsBuilder,
};
use pgp::crypto::ecc_curve::ECCCurve;
pub use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
pub use pgp::packet::RevocationCode;
use pgp::packet::{
    KeyFlags, PacketTrait as _, SignatureConfig, SignatureType, Subpacket, SubpacketData, UserAttribute,
    UserId,
};
use pgp::types::{
    ExpirationDuration, KeyDetails as _, Password, SignedUser, SignedUserAttribute, SigningKey, Timestamp,
};

use crate::{PublicKey, SecretKeyStore};

/// The parts of the secret `key`, in binary, that its public key lacks, to look for where they must not be.
pub fn secret_parts(key: &[u8]) -> Vec<[u8; 16]> {
    let public = crate::public_keys(&crate::ReadOnlyKeys(vec![key.to_vec()])).expect("a secret key")[0]
        .to_bytes()
        .expect("a public key");
    let (parts, _) = key.as_chunks::<16>();
    parts
        .iter()
        .filter(|part| !public.windows(16).any(|window| window == *part))
        .copied()
        .collect()
}

/// `text` encrypted to the `named` keys and to the `hidden` ones, which it doesn't name; armored.
pub fn encrypted_text(text: &str, named: &[&PublicKey], hidden: &[&PublicKey]) -> String {
    let mut rng = rand::rng();
    let mut message =
        MessageBuilder::from_bytes("", text.to_owned()).seipd_v1(&mut rng, SymmetricKeyAlgorithm::AES256);
    for PublicKey(key) in named {
        message
            .encrypt_to_key(&mut rng, &key.public_subkeys[0])
            .expect("an encryption subkey");
    }
    for PublicKey(key) in hidden {
        message
            .encrypt_to_key_anonymous(&mut rng, &key.public_subkeys[0])
            .expect("an encryption subkey");
    }
    message
        .to_armored_string(&mut rng, ArmorOptions::default())
        .expect("an armored message")
}

/// 1 January 2020, when every [`TestKey`] was made: day 0.
const MADE: u32 = 1_577_836_800;
const DAY: u32 = 24 * 60 * 60;

fn timestamp(day: u32) -> Timestamp {
    Timestamp::from_secs(MADE + day * DAY)
}

/// The moment `days` after the keys were made.
pub fn day(days: u32) -> SystemTime {
    timestamp(days).into()
}

fn lifetime(days: Option<u32>) -> ExpirationDuration {
    days.and_then(NonZero::new)
        .map_or(ExpirationDuration::NoExpiration, ExpirationDuration::from_days)
}

/// The subkeys of a [`TestKey`]. Only a key made [`TestKey::with_signing_subkey`] has the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subkey {
    Encryption,
    Signing,
}

/// A secret key without a passphrase, made on day 0 and valid for ever until a later signature
/// says otherwise. Days count from day 0; a lifetime of `None` has no end.
#[derive(Clone)]
pub struct TestKey(SignedSecretKey);

impl TestKey {
    /// A key for `emails` whose primary key signs, with an encryption subkey, as
    /// [`crate::generate_key`] makes them.
    pub fn new(emails: &[&str]) -> TestKey {
        TestKey::make(emails, KeyType::ECDH(ECCCurve::Curve25519Legacy), false)
    }

    /// As [`TestKey::new`], with an RSA encryption subkey, as many older keys have.
    pub fn with_rsa_subkey(emails: &[&str]) -> TestKey {
        TestKey::make(emails, KeyType::Rsa(2048), false)
    }

    /// As [`TestKey::new`], with an RSA primary key, which signs with any hash function.
    pub fn rsa(emails: &[&str]) -> TestKey {
        let encryption = KeyType::ECDH(ECCCurve::Curve25519Legacy);
        TestKey::made_of(KeyType::Rsa(2048), emails, encryption, false)
    }

    /// A key for `emails` whose primary key only certifies, with subkeys to encrypt and to sign.
    pub fn with_signing_subkey(emails: &[&str]) -> TestKey {
        TestKey::make(emails, KeyType::ECDH(ECCCurve::Curve25519Legacy), true)
    }

    /// As [`TestKey::new`], on the NIST curve P-384: ECDSA to sign, ECDH to encrypt, as Homebase makes
    /// its keys.
    pub fn p384(emails: &[&str]) -> TestKey {
        let (primary, encryption) = (KeyType::ECDSA(ECCCurve::P384), KeyType::ECDH(ECCCurve::P384));
        TestKey::made_of(primary, emails, encryption, false)
    }

    fn make(emails: &[&str], encryption: KeyType, signing_subkey: bool) -> TestKey {
        TestKey::made_of(KeyType::Ed25519Legacy, emails, encryption, signing_subkey)
    }

    fn made_of(primary: KeyType, emails: &[&str], encryption: KeyType, signing_subkey: bool) -> TestKey {
        let subkey = |key_type| {
            SubkeyParamsBuilder::default()
                .key_type(key_type)
                .created_at(timestamp(0))
                .can_encrypt(EncryptionCaps::None)
                .build()
                .expect("subkey parameters")
        };
        let mut subkeys = vec![subkey(encryption)];
        if signing_subkey {
            subkeys.push(subkey(KeyType::Ed25519Legacy));
        }
        let mut key = SecretKeyParamsBuilder::default()
            .key_type(primary)
            .created_at(timestamp(0))
            .user_ids(
                emails
                    .iter()
                    .map(|email| format!("<{email}>"))
                    .collect::<Vec<_>>(),
            )
            .subkeys(subkeys)
            .build()
            .expect("key parameters")
            .generate(&mut rand::rng())
            .expect("a generated key");
        for user in &mut key.details.users {
            user.signatures.clear();
        }
        for subkey in &mut key.secret_subkeys {
            subkey.signatures.clear();
        }
        let key = TestKey(key).certify(0, None).bind(Subkey::Encryption, 0, None);
        if signing_subkey {
            key.bind(Subkey::Signing, 0, None)
        } else {
            key
        }
    }

    /// Signed on day `on`: every user ID, saying the key lasts `days`.
    #[must_use]
    pub fn certify(self, on: u32, days: Option<u32>) -> TestKey {
        let flags = SubpacketData::KeyFlags(self.primary_flags());
        self.certify_with(on, &[SubpacketData::KeyExpirationTime(lifetime(days)), flags])
    }

    /// Signed on day `on`: every user ID, by a signature that itself lasts `days`.
    #[must_use]
    pub fn certify_briefly(self, on: u32, days: u32) -> TestKey {
        let flags = SubpacketData::KeyFlags(self.primary_flags());
        self.certify_with(
            on,
            &[
                SubpacketData::SignatureExpirationTime(lifetime(Some(days))),
                flags,
            ],
        )
    }

    /// Signed on day `on`: every user ID, without saying what the key is for or how long it lasts.
    #[must_use]
    pub fn certify_plainly(self, on: u32) -> TestKey {
        self.certify_with(on, &[])
    }

    /// Signed on day `on`: the `index`th user ID alone, saying the key lasts `days`.
    #[must_use]
    pub fn certify_user(mut self, index: usize, on: u32, days: Option<u32>) -> TestKey {
        let says = vec![
            SubpacketData::KeyExpirationTime(lifetime(days)),
            SubpacketData::KeyFlags(self.primary_flags()),
        ];
        self.sign_user(index, SignatureType::CertPositive, on, says);
        self
    }

    /// Adds the user ID `user` with no signature over it.
    #[must_use]
    pub fn add_unsigned_user(mut self, user: &str) -> TestKey {
        let id = UserId::from_str(Default::default(), user).expect("a user ID");
        self.0.details.users.push(SignedUser::new(id, Vec::new()));
        self
    }

    /// Lists the `index`th user ID once for each signature over it.
    #[must_use]
    pub fn split_user(mut self, index: usize) -> TestKey {
        let user = self.0.details.users.remove(index);
        let split = user.signatures.into_iter();
        let split = split.map(|signature| SignedUser::new(user.id.clone(), vec![signature]));
        self.0.details.users.extend(split);
        self
    }

    /// Signed on day `on`: every user ID, by `other`, as someone who vouches for the key does.
    #[must_use]
    pub fn certified_by(self, other: &TestKey, on: u32) -> TestKey {
        let named = other.0.primary_key.fingerprint();
        self.signed_by(other, &named, on)
    }

    /// As [`TestKey::certified_by`], with signatures that claim to be the key's own.
    #[must_use]
    pub fn forged_by(self, other: &TestKey, on: u32) -> TestKey {
        let named = self.0.primary_key.fingerprint();
        self.signed_by(other, &named, on)
    }

    /// Signed on day `on`: the primary key itself, by `other`.
    #[must_use]
    pub fn signed_directly_by(mut self, other: &TestKey, on: u32) -> TestKey {
        let signature = other
            .config(SignatureType::Key, on, Vec::new())
            .sign_key(
                &other.0.primary_key,
                &Password::empty(),
                self.0.primary_key.public_key(),
            )
            .expect("a direct key signature by another key");
        self.0.details.direct_signatures.push(signature);
        self
    }

    fn signed_by(mut self, signer: &TestKey, named: &pgp::types::Fingerprint, on: u32) -> TestKey {
        let primary = &self.0.primary_key;
        for user in &mut self.0.details.users {
            let mut config = signer.config(SignatureType::CertGeneric, on, Vec::new());
            config.hashed_subpackets[1] =
                Subpacket::regular(SubpacketData::IssuerFingerprint(named.clone())).expect("a subpacket");
            let signature = config
                .sign_certification_third_party(
                    &signer.0.primary_key,
                    &Password::empty(),
                    primary.public_key(),
                    user.id.tag(),
                    &user.id,
                )
                .expect("a certification by another key");
            user.signatures.push(signature);
        }
        self
    }

    fn certify_with(mut self, on: u32, says: &[SubpacketData]) -> TestKey {
        for index in 0..self.0.details.users.len() {
            self.sign_user(index, SignatureType::CertPositive, on, says.to_vec());
        }
        self
    }

    /// Signed on day `on`: the primary key itself, saying it lasts `days`.
    #[must_use]
    pub fn sign_directly(mut self, on: u32, days: Option<u32>) -> TestKey {
        let says = vec![SubpacketData::KeyExpirationTime(lifetime(days))];
        let signature = self
            .config(SignatureType::Key, on, says)
            .sign_key(
                &self.0.primary_key,
                &Password::empty(),
                self.0.primary_key.public_key(),
            )
            .expect("a direct key signature");
        self.0.details.direct_signatures.push(signature);
        self
    }

    /// Signed on day `on`: `subkey`, saying it lasts `days`.
    #[must_use]
    pub fn bind(self, subkey: Subkey, on: u32, days: Option<u32>) -> TestKey {
        let mut flags = KeyFlags::default();
        let mut says = vec![SubpacketData::KeyExpirationTime(lifetime(days))];
        match subkey {
            Subkey::Encryption => {
                flags.set_encrypt_comms(true);
                flags.set_encrypt_storage(true);
            }
            Subkey::Signing => {
                flags.set_sign(true);
                let agreed = self.0.secret_subkeys[subkey as usize]
                    .key
                    .sign_primary_key_binding(
                        &mut rand::rng(),
                        self.0.primary_key.public_key(),
                        &Password::empty(),
                    )
                    .expect("the subkey's own binding");
                says.push(SubpacketData::EmbeddedSignature(Box::new(agreed)));
            }
        }
        says.push(SubpacketData::KeyFlags(flags));
        self.sign_subkey(subkey, SignatureType::SubkeyBinding, on, says)
    }

    /// Signed on day `on`: a new encryption subkey valid for ever, which later calls that name
    /// [`Subkey::Encryption`] mean. The one before it stays as it was.
    #[must_use]
    pub fn renew_encryption_subkey(mut self, on: u32) -> TestKey {
        let subkeys = &mut self.0.secret_subkeys;
        subkeys.extend(TestKey::new(&["spare@example.org"]).0.secret_subkeys);
        let new = subkeys.len() - 1;
        subkeys[new].signatures.clear();
        subkeys.swap(Subkey::Encryption as usize, new);
        self.bind(Subkey::Encryption, on, None)
    }

    /// Revoked on day `on`, without a reason: the whole key.
    #[must_use]
    pub fn revoke(self, on: u32) -> TestKey {
        self.revoke_with(on, Vec::new())
    }

    /// Revoked on day `on` for `reason`: the whole key.
    #[must_use]
    pub fn revoke_for(self, reason: RevocationCode, on: u32) -> TestKey {
        self.revoke_with(on, vec![SubpacketData::RevocationReason(reason, "".into())])
    }

    fn revoke_with(mut self, on: u32, says: Vec<SubpacketData>) -> TestKey {
        let signature = self
            .config(SignatureType::KeyRevocation, on, says)
            .sign_key(
                &self.0.primary_key,
                &Password::empty(),
                self.0.primary_key.public_key(),
            )
            .expect("a key revocation");
        self.0.details.revocation_signatures.push(signature);
        self
    }

    /// Revoked on day `on`, without a reason: `subkey` alone.
    #[must_use]
    pub fn revoke_subkey(self, subkey: Subkey, on: u32) -> TestKey {
        self.sign_subkey(subkey, SignatureType::SubkeyRevocation, on, Vec::new())
    }

    /// Revoked on day `on` for `reason`: `subkey` alone.
    #[must_use]
    pub fn revoke_subkey_for(self, reason: RevocationCode, subkey: Subkey, on: u32) -> TestKey {
        let says = vec![SubpacketData::RevocationReason(reason, "".into())];
        self.sign_subkey(subkey, SignatureType::SubkeyRevocation, on, says)
    }

    /// Revoked on day `on`: the `index`th user ID alone.
    #[must_use]
    pub fn revoke_user(mut self, index: usize, on: u32) -> TestKey {
        self.sign_user(index, SignatureType::CertRevocation, on, Vec::new());
        self
    }

    /// Signed on day 0: a photo that holds `image`.
    #[must_use]
    pub fn with_photo(mut self, image: &[u8]) -> TestKey {
        self.0.details.user_attributes.push(SignedUserAttribute {
            attr: UserAttribute::new_image(image.to_vec().into()).expect("an image attribute"),
            signatures: Vec::new(),
        });
        self.sign_photo(SignatureType::CertPositive, 0)
    }

    /// Revoked on day `on`: the photo alone.
    #[must_use]
    pub fn revoke_photo(self, on: u32) -> TestKey {
        self.sign_photo(SignatureType::CertRevocation, on)
    }

    fn sign_photo(mut self, typ: SignatureType, on: u32) -> TestKey {
        let config = self.config(typ, on, Vec::new());
        let primary = &self.0.primary_key;
        let photo = &mut self.0.details.user_attributes[0];
        let signature = config
            .sign_certification(
                primary,
                primary.public_key(),
                &Password::empty(),
                photo.attr.tag(),
                &photo.attr,
            )
            .expect("a signature over a photo");
        photo.signatures.push(signature);
        self
    }

    /// A message from `from`, signed on day `on` with the signing subkey, or else the primary key.
    pub fn sign_mail(&self, from: &str, on: u32) -> Vec<u8> {
        self.sign_mail_with(HashAlgorithm::Sha256, from, on)
    }

    /// As [`TestKey::sign_mail`], with the hash function `hash`.
    pub fn sign_mail_with(&self, hash: HashAlgorithm, from: &str, on: u32) -> Vec<u8> {
        let draft = Draft {
            text: "Meet at noon.\n".into(),
            ..Draft::new(&Identity {
                name: None,
                email: from.into(),
                reply_to: None,
                signature: String::new(),
            })
        };
        let entity = build_body(&draft);
        let signature = match self.0.secret_subkeys.get(Subkey::Signing as usize) {
            Some(subkey) => sign_data(&subkey.key, hash, on, &entity),
            None => sign_data(&self.0.primary_key, hash, on, &entity),
        };
        build_signed(&draft, &entity, &signature, &hash.to_string())
    }

    /// Keeps the key in `store`, in place of an earlier state of it, and returns its public key.
    pub fn save(&self, store: &mut dyn SecretKeyStore) -> PublicKey {
        crate::import_secret_key(&self.to_armored(), "", store).expect("a key whose signatures check out")
    }

    pub fn public_key(&self) -> PublicKey {
        PublicKey(self.0.to_public_key())
    }

    /// The secret key as a file to import, without a passphrase.
    pub fn to_armored(&self) -> String {
        self.0
            .to_armored_string(ArmorOptions::default())
            .expect("an armored key")
    }

    fn primary_flags(&self) -> KeyFlags {
        let mut flags = KeyFlags::default();
        flags.set_certify(true);
        flags.set_sign(self.0.secret_subkeys.len() == 1);
        flags
    }

    fn config(&self, typ: SignatureType, on: u32, says: Vec<SubpacketData>) -> SignatureConfig {
        let primary = &self.0.primary_key;
        let mut config =
            SignatureConfig::from_key(&mut rand::rng(), primary, typ).expect("a signature by the key");
        config.hashed_subpackets = [
            SubpacketData::SignatureCreationTime(timestamp(on)),
            SubpacketData::IssuerFingerprint(primary.fingerprint()),
        ]
        .into_iter()
        .chain(says)
        .map(|data| Subpacket::regular(data).expect("a subpacket"))
        .collect();
        config
    }

    fn sign_user(&mut self, index: usize, typ: SignatureType, on: u32, says: Vec<SubpacketData>) {
        let config = self.config(typ, on, says);
        let primary = &self.0.primary_key;
        let user = &mut self.0.details.users[index];
        let signature = config
            .sign_certification(
                primary,
                primary.public_key(),
                &Password::empty(),
                user.id.tag(),
                &user.id,
            )
            .expect("a signature over a user ID");
        user.signatures.push(signature);
    }

    fn sign_subkey(
        mut self,
        subkey: Subkey,
        typ: SignatureType,
        on: u32,
        says: Vec<SubpacketData>,
    ) -> TestKey {
        let config = self.config(typ, on, says);
        let primary = &self.0.primary_key;
        let subkey = &mut self.0.secret_subkeys[subkey as usize];
        let signature = config
            .sign_subkey_binding(
                primary,
                primary.public_key(),
                &Password::empty(),
                subkey.key.public_key(),
            )
            .expect("a signature over a subkey");
        subkey.signatures.push(signature);
        self
    }
}

/// The armored detached signature that `key` makes over `data` on day `on` with `hash`.
fn sign_data(key: &impl SigningKey, hash: HashAlgorithm, on: u32, data: &[u8]) -> String {
    let mut config = SignatureConfig::from_key(&mut rand::rng(), key, SignatureType::Binary)
        .expect("a signature by the key");
    config.hash_alg = hash;
    config.hashed_subpackets = [
        SubpacketData::SignatureCreationTime(timestamp(on)),
        SubpacketData::IssuerFingerprint(key.fingerprint()),
    ]
    .into_iter()
    .map(|data| Subpacket::regular(data).expect("a subpacket"))
    .collect();
    let signature = config
        .sign(key, &Password::empty(), data)
        .expect("a signature over data");
    DetachedSignature::new(signature)
        .to_armored_string(ArmorOptions::default())
        .expect("an armored signature")
}
