use std::fmt;
use std::path::Path;
use std::time::SystemTime;

use cms::cert::IssuerAndSerialNumber;
use const_oid::ObjectIdentifier;
use const_oid::db::rfc3280::EMAIL_ADDRESS;
use const_oid::db::rfc4519::CN;
use const_oid::db::rfc5280::{
    ANY_EXTENDED_KEY_USAGE, ID_CE_AUTHORITY_KEY_IDENTIFIER, ID_CE_BASIC_CONSTRAINTS, ID_CE_EXT_KEY_USAGE,
    ID_CE_KEY_USAGE, ID_CE_NAME_CONSTRAINTS, ID_CE_SUBJECT_ALT_NAME, ID_CE_SUBJECT_KEY_IDENTIFIER,
    ID_KP_EMAIL_PROTECTION,
};
use const_oid::db::rfc5912::{
    ECDSA_WITH_SHA_256, ECDSA_WITH_SHA_384, ECDSA_WITH_SHA_512, ID_EC_PUBLIC_KEY, ID_SHA_256, ID_SHA_384,
    ID_SHA_512, RSA_ENCRYPTION, SECP_256_R_1, SECP_384_R_1, SHA_256_WITH_RSA_ENCRYPTION,
    SHA_384_WITH_RSA_ENCRYPTION, SHA_512_WITH_RSA_ENCRYPTION,
};
use der::asn1::{BitString, Ia5StringRef, PrintableStringRef, Utf8StringRef};
use der::referenced::OwnedToRef;
use der::{Decode, Encode, Reader, SliceReader};
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use rsa::pkcs8::DecodePrivateKey;
use rsa::{Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use sha2::{Digest, Sha256, Sha384, Sha512};
use x509_cert::crl::CertificateList;
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{
    BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAltName, SubjectKeyIdentifier,
};
use x509_cert::name::Name;
use zeroize::Zeroizing;

use crate::{Error, Result};

/// An X.509 certificate.
#[derive(Clone, PartialEq, Eq)]
pub struct Certificate(pub(crate) x509_cert::Certificate);

impl fmt::Debug for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Certificate({})", self.0.tbs_certificate.subject)
    }
}

impl Certificate {
    pub fn from_der(der: &[u8]) -> Result<Certificate> {
        Ok(Certificate(x509_cert::Certificate::from_der(der)?))
    }

    pub fn to_der(&self) -> Result<Vec<u8>> {
        Ok(self.0.to_der()?)
    }

    /// Upper-case hex SHA-256 of the DER certificate.
    pub fn fingerprint(&self) -> String {
        let der = self.to_der().unwrap_or_default();
        Sha256::digest(der)
            .iter()
            .map(|byte| format!("{byte:02X}"))
            .collect()
    }

    /// The lower-cased addresses it is for: its subject alternative names, else its subject's
    /// email attribute.
    pub fn emails(&self) -> Vec<String> {
        let tbs = &self.0.tbs_certificate;
        let mut emails: Vec<String> = match tbs.get::<SubjectAltName>() {
            Ok(Some((_, names))) => names
                .0
                .iter()
                .filter_map(|name| match name {
                    GeneralName::Rfc822Name(email) => Some(email.to_string().to_lowercase()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        if emails.is_empty() {
            emails.extend(attribute(&tbs.subject, EMAIL_ADDRESS).map(|email| email.to_lowercase()));
        }
        emails
    }

    pub fn has_email(&self, email: &str) -> bool {
        self.emails().contains(&email.to_lowercase())
    }

    /// The subject's common name, else its first address.
    pub fn name(&self) -> String {
        attribute(&self.0.tbs_certificate.subject, CN)
            .or_else(|| self.emails().into_iter().next())
            .unwrap_or_default()
    }

    /// The issuer's common name, else its whole name.
    pub fn issuer(&self) -> String {
        let issuer = &self.0.tbs_certificate.issuer;
        attribute(issuer, CN).unwrap_or_else(|| issuer.to_string())
    }

    pub fn not_before(&self) -> SystemTime {
        self.0.tbs_certificate.validity.not_before.to_system_time()
    }

    pub fn not_after(&self) -> SystemTime {
        self.0.tbs_certificate.validity.not_after.to_system_time()
    }

    /// Whether `now` falls within the certificate's validity period.
    pub fn valid_at(&self, now: SystemTime) -> bool {
        let validity = &self.0.tbs_certificate.validity;
        validity.not_before.to_system_time() <= now && now <= validity.not_after.to_system_time()
    }

    pub(crate) fn rsa_key(&self) -> Option<RsaPublicKey> {
        let spki = &self.0.tbs_certificate.subject_public_key_info;
        (spki.algorithm.oid == RSA_ENCRYPTION)
            .then(|| RsaPublicKey::try_from(spki.owned_to_ref()).ok())
            .flatten()
    }

    /// Its public key, when it is one this crate checks signatures with.
    pub(crate) fn key(&self) -> Option<Key> {
        let spki = &self.0.tbs_certificate.subject_public_key_info;
        if spki.algorithm.oid != ID_EC_PUBLIC_KEY {
            return self.rsa_key().map(Key::Rsa);
        }
        let curve: ObjectIdentifier = spki.algorithm.parameters.as_ref()?.decode_as().ok()?;
        let point = spki.subject_public_key.as_bytes()?;
        match curve {
            SECP_256_R_1 => p256::ecdsa::VerifyingKey::from_sec1_bytes(point)
                .ok()
                .map(Key::P256),
            SECP_384_R_1 => p384::ecdsa::VerifyingKey::from_sec1_bytes(point)
                .ok()
                .map(Key::P384),
            _ => None,
        }
    }

    pub(crate) fn issuer_and_serial(&self) -> IssuerAndSerialNumber {
        let tbs = &self.0.tbs_certificate;
        IssuerAndSerialNumber {
            issuer: tbs.issuer.clone(),
            serial_number: tbs.serial_number.clone(),
        }
    }

    pub(crate) fn subject_key_identifier(&self) -> Option<Vec<u8>> {
        let (_, ski) = self.0.tbs_certificate.get::<SubjectKeyIdentifier>().ok()??;
        Some(ski.0.as_bytes().to_vec())
    }

    /// Whether it is for email: it names no extended key usage, or names email protection or
    /// any usage.
    fn protects_email(&self) -> bool {
        match self.0.tbs_certificate.get::<ExtendedKeyUsage>() {
            Ok(None) => true,
            Ok(Some((_, usage))) => usage
                .0
                .iter()
                .any(|oid| *oid == ID_KP_EMAIL_PROTECTION || *oid == ANY_EXTENDED_KEY_USAGE),
            Err(_) => false,
        }
    }

    /// Whether it may sign mail: it names no key usage, or allows digital signatures or
    /// non-repudiation (RFC 8550 §4.4.2).
    pub fn signs(&self) -> bool {
        match self.0.tbs_certificate.get::<KeyUsage>() {
            Ok(None) => true,
            Ok(Some((_, usage))) => usage.digital_signature() || usage.non_repudiation(),
            Err(_) => false,
        }
    }

    /// Whether [`validate`] understands every extension it has to: each critical one, and name
    /// constraints however they are marked, since it doesn't enforce them (RFC 5280 §4.2).
    fn understood(&self) -> bool {
        const UNDERSTOOD: [ObjectIdentifier; 6] = [
            ID_CE_BASIC_CONSTRAINTS,
            ID_CE_KEY_USAGE,
            ID_CE_EXT_KEY_USAGE,
            ID_CE_SUBJECT_ALT_NAME,
            ID_CE_SUBJECT_KEY_IDENTIFIER,
            ID_CE_AUTHORITY_KEY_IDENTIFIER,
        ];
        self.0
            .tbs_certificate
            .extensions
            .iter()
            .flatten()
            .all(|extension| {
                extension.extn_id != ID_CE_NAME_CONSTRAINTS
                    && (!extension.critical || UNDERSTOOD.contains(&extension.extn_id))
            })
    }

    /// Whether mail may be encrypted to it: its key is RSA, the only kind this crate encrypts to,
    /// and it names no key usage or allows key encipherment.
    pub fn encrypts(&self) -> bool {
        let enciphers = match self.0.tbs_certificate.get::<KeyUsage>() {
            Ok(None) => true,
            Ok(Some((_, usage))) => usage.key_encipherment(),
            Err(_) => false,
        };
        enciphers && self.rsa_key().is_some()
    }

    /// Whether it may issue a certificate with `below` authorities between it and the signer:
    /// it is an authority whose key may sign certificates, and its path length allows that many.
    fn may_issue(&self, below: usize) -> bool {
        let tbs = &self.0.tbs_certificate;
        let Ok(Some((_, constraints))) = tbs.get::<BasicConstraints>() else {
            return false;
        };
        let signs_certificates = match tbs.get::<KeyUsage>() {
            Ok(None) => true,
            Ok(Some((_, usage))) => usage.key_cert_sign(),
            Err(_) => false,
        };
        constraints.ca
            && signs_certificates
            && constraints
                .path_len_constraint
                .is_none_or(|length| below <= usize::from(length))
    }

    /// Whether `issuer` made this certificate: it names it, and its key signed it.
    fn issued_by(&self, issuer: &Certificate) -> bool {
        let cert = &self.0;
        cert.tbs_certificate.issuer == issuer.0.tbs_certificate.subject
            && issuer.signed(
                &cert.tbs_certificate,
                cert.signature_algorithm.oid,
                &cert.signature,
            )
    }

    /// Whether this certificate's key made `signature` over the DER of `tbs` with `algorithm`.
    fn signed(&self, tbs: &impl Encode, algorithm: ObjectIdentifier, signature: &BitString) -> bool {
        let (Some(key), Some(hash), Ok(tbs), Some(signature)) = (
            self.key(),
            Hash::of_signature(algorithm),
            tbs.to_der(),
            signature.as_bytes(),
        ) else {
            return false;
        };
        key.verifies(hash, &tbs, signature)
    }

    /// Whether one of `crls` that `issuer` signed lists this certificate.
    fn revoked_by(&self, issuer: &Certificate, crls: &[CertificateList]) -> bool {
        let serial = &self.0.tbs_certificate.serial_number;
        crls.iter().any(|crl| {
            let tbs = &crl.tbs_cert_list;
            tbs.issuer == issuer.0.tbs_certificate.subject
                && tbs
                    .revoked_certificates
                    .iter()
                    .flatten()
                    .any(|revoked| revoked.serial_number == *serial)
                && issuer.signed(tbs, crl.signature_algorithm.oid, &crl.signature)
        })
    }
}

fn attribute(name: &Name, oid: ObjectIdentifier) -> Option<String> {
    name.0
        .iter()
        .flat_map(|rdn| rdn.0.iter())
        .find(|attribute| attribute.oid == oid)
        .and_then(|attribute| {
            let value = &attribute.value;
            value
                .decode_as::<Utf8StringRef<'_>>()
                .map(|s| s.to_string())
                .or_else(|_| value.decode_as::<PrintableStringRef<'_>>().map(|s| s.to_string()))
                .or_else(|_| value.decode_as::<Ia5StringRef<'_>>().map(|s| s.to_string()))
                .ok()
        })
}

/// The DER certificates laid end to end in `der`, as [`Identity::chain_der`] writes them.
pub(crate) fn certificates(der: &[u8]) -> Result<Vec<Certificate>> {
    let mut reader = SliceReader::new(der)?;
    let mut certs = Vec::new();
    while !reader.is_finished() {
        certs.push(Certificate(reader.decode()?));
    }
    Ok(certs)
}

/// A digest algorithm a signature may be made with. SHA-1 isn't one: RFC 8551 deprecates it,
/// and Thunderbird rejects it too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Hash {
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub(crate) fn of_digest(oid: ObjectIdentifier) -> Option<Hash> {
        match oid {
            ID_SHA_256 => Some(Hash::Sha256),
            ID_SHA_384 => Some(Hash::Sha384),
            ID_SHA_512 => Some(Hash::Sha512),
            _ => None,
        }
    }

    pub(crate) fn of_signature(oid: ObjectIdentifier) -> Option<Hash> {
        match oid {
            SHA_256_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_256 => Some(Hash::Sha256),
            SHA_384_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_384 => Some(Hash::Sha384),
            SHA_512_WITH_RSA_ENCRYPTION | ECDSA_WITH_SHA_512 => Some(Hash::Sha512),
            _ => None,
        }
    }

    pub(crate) fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Hash::Sha256 => Sha256::digest(data).to_vec(),
            Hash::Sha384 => Sha384::digest(data).to_vec(),
            Hash::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
}

/// A public key of a kind this crate checks signatures with.
pub(crate) enum Key {
    Rsa(RsaPublicKey),
    P256(p256::ecdsa::VerifyingKey),
    P384(p384::ecdsa::VerifyingKey),
}

impl Key {
    /// Whether `signature` over `data`, hashed with `hash`, is this key's: RSASSA-PKCS1-v1_5 for
    /// an RSA key, DER-encoded ECDSA for the others.
    pub(crate) fn verifies(&self, hash: Hash, data: &[u8], signature: &[u8]) -> bool {
        let digest = hash.digest(data);
        match self {
            Key::Rsa(key) => {
                let scheme = match hash {
                    Hash::Sha256 => Pkcs1v15Sign::new::<Sha256>(),
                    Hash::Sha384 => Pkcs1v15Sign::new::<Sha384>(),
                    Hash::Sha512 => Pkcs1v15Sign::new::<Sha512>(),
                };
                key.verify(scheme, &digest, signature).is_ok()
            }
            Key::P256(key) => p256::ecdsa::Signature::from_der(signature)
                .is_ok_and(|signature| key.verify_prehash(&digest, &signature).is_ok()),
            Key::P384(key) => p384::ecdsa::Signature::from_der(signature)
                .is_ok_and(|signature| key.verify_prehash(&digest, &signature).is_ok()),
        }
    }
}

/// Why a certificate that made a good signature isn't trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distrust {
    /// It, or a certificate above it, is outside its validity period.
    Expired,
    SelfSigned,
    /// It doesn't chain to a root the system trusts, it or an authority above it isn't for
    /// email or has an extension this crate doesn't understand, or its key may not sign.
    Untrusted,
    /// Its issuer revoked it.
    Revoked,
}

/// The most certificates a chain may have between a signer and a root.
const MAX_CHAIN: usize = 8;

/// Checks that `cert` may sign mail and chains, through the authorities among `intermediates`,
/// to one of `roots`, each certificate within its validity period at `now`. Self-signed
/// certificates are never trusted as signers. Revocation is known only from `crls`, the lists
/// the message carries; nothing is fetched.
pub fn validate(
    cert: &Certificate,
    intermediates: &[Certificate],
    roots: &[Certificate],
    crls: &[CertificateList],
    now: SystemTime,
) -> std::result::Result<(), Distrust> {
    trusted(cert, Certificate::signs, intermediates, roots, crls, now)
}

/// [`validate`], for a certificate whose key is to be used as `usable` says.
pub(crate) fn trusted(
    cert: &Certificate,
    usable: fn(&Certificate) -> bool,
    intermediates: &[Certificate],
    roots: &[Certificate],
    crls: &[CertificateList],
    now: SystemTime,
) -> std::result::Result<(), Distrust> {
    if cert.issued_by(cert) {
        return Err(Distrust::SelfSigned);
    }
    if !usable(cert) {
        return Err(Distrust::Untrusted);
    }
    let mut current = cert;
    for below in 0..MAX_CHAIN {
        if !current.protects_email() || !current.understood() {
            return Err(Distrust::Untrusted);
        }
        if !current.valid_at(now) {
            return Err(Distrust::Expired);
        }
        let root = roots.iter().find(|root| current.issued_by(root));
        let issuer = root
            .or_else(|| {
                intermediates
                    .iter()
                    .find(|issuer| *issuer != current && issuer.may_issue(below) && current.issued_by(issuer))
            })
            .ok_or(Distrust::Untrusted)?;
        if current.revoked_by(issuer, crls) {
            return Err(Distrust::Revoked);
        }
        if root.is_some() {
            return if issuer.valid_at(now) {
                Ok(())
            } else {
                Err(Distrust::Expired)
            };
        }
        current = issuer;
    }
    Err(Distrust::Untrusted)
}

/// Where Linux distributions keep the roots trusted for email, beside those for TLS (p11-kit's
/// `update-ca-trust`): Arch's, then Fedora's.
const EMAIL_BUNDLES: [&str; 2] = [
    "/etc/ca-certificates/extracted/email-ca-bundle.pem",
    "/etc/pki/ca-trust/extracted/pem/email-ca-bundle.pem",
];

/// The root certificates the operating system trusts for email. Read on each call, so none stay
/// in memory.
pub fn system_roots() -> Vec<Certificate> {
    email_bundle(&EMAIL_BUNDLES.map(Path::new)).unwrap_or_else(platform_roots)
}

/// The roots in the first of `bundles`, PEM files of roots trusted for email, that exists.
fn email_bundle(bundles: &[&Path]) -> Option<Vec<Certificate>> {
    let bundle = bundles.iter().find(|bundle| bundle.is_file())?;
    Some(parsed(&rustls_native_certs::load_certs_from_paths(
        Some(bundle),
        None,
    )))
}

fn parsed(loaded: &rustls_native_certs::CertificateResult) -> Vec<Certificate> {
    loaded
        .certs
        .iter()
        .filter_map(|der| Certificate::from_der(der).ok())
        .collect()
}

/// The roots the system trusts for TLS, where it keeps no separate list for email.
#[cfg(not(windows))]
fn platform_roots() -> Vec<Certificate> {
    parsed(&rustls_native_certs::load_native_certs())
}

/// The current user's trusted roots that may protect email: Windows marks each root with the
/// uses it is trusted for.
#[cfg(windows)]
fn platform_roots() -> Vec<Certificate> {
    use schannel::cert_context::ValidUses;
    let Ok(store) = schannel::cert_store::CertStore::open_current_user("ROOT") else {
        return Vec::new();
    };
    let email = ID_KP_EMAIL_PROTECTION.to_string();
    store
        .certs()
        .filter(|cert| match cert.valid_uses() {
            Ok(ValidUses::All) => true,
            Ok(ValidUses::Oids(oids)) => oids.contains(&email),
            Err(_) => false,
        })
        .filter_map(|cert| Certificate::from_der(cert.to_der()).ok())
        .collect()
}

/// The user's own certificate with its private key, kept in the encrypted store (ADR-0003).
#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    /// The PKCS#8 DER private key.
    key: Zeroizing<Vec<u8>>,
    /// The certificate of `key` first, then the rest of its chain.
    chain: Vec<Certificate>,
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Identity({:?})", self.certificate())
    }
}

impl Identity {
    /// Reads a PKCS#12 (.p12, .pfx) file protected with `password`: an identity for each RSA
    /// private key in it whose certificate is there too, such as one key to sign and one to
    /// encrypt, each with all the file's certificates, its own first, so signatures carry them.
    pub fn from_pkcs12(pkcs12: &[u8], password: &str) -> Result<Vec<Identity>> {
        let archive = p12_keystore::Pkcs12Archive::from_pkcs12(pkcs12, password)
            .map_err(|error| Error::Pkcs12(error.to_string()))?;
        let certs = archive
            .certs
            .iter()
            .map(|bag| Certificate::from_der(bag.cert.as_der()))
            .collect::<Result<Vec<_>>>()?;
        let mut identities = Vec::with_capacity(archive.keys.len());
        let mut failure = Error::NoPrivateKey;
        for bag in &archive.keys {
            match Identity::new(bag.key.as_der().to_vec(), certs.clone()) {
                Ok(identity) => identities.push(identity),
                Err(error) => failure = error,
            }
        }
        if identities.is_empty() {
            Err(failure)
        } else {
            Ok(identities)
        }
    }

    /// The identity [`Identity::key_der`] and [`Identity::chain_der`] wrote.
    pub fn from_parts(key: Vec<u8>, chain: &[u8]) -> Result<Identity> {
        let key = Zeroizing::new(key);
        Identity::new(key, certificates(chain)?)
    }

    /// `key` with `certs`, each once, since a signature can't carry a certificate twice, and
    /// ordered with the key's own certificate first.
    pub(crate) fn new(key: impl Into<Zeroizing<Vec<u8>>>, certs: Vec<Certificate>) -> Result<Identity> {
        let key = key.into();
        let public = RsaPrivateKey::from_pkcs8_der(&key)
            .map_err(|_| Error::Unsupported("a private key that isn't RSA".into()))?
            .to_public_key();
        let mut chain: Vec<Certificate> = Vec::with_capacity(certs.len());
        for cert in certs {
            if !chain.contains(&cert) {
                chain.push(cert);
            }
        }
        let own = chain
            .iter()
            .position(|cert| cert.rsa_key().as_ref() == Some(&public))
            .ok_or(Error::NoCertificateForKey)?;
        chain.swap(0, own);
        Ok(Identity { key, chain })
    }

    pub fn certificate(&self) -> &Certificate {
        &self.chain[0]
    }

    pub fn chain(&self) -> &[Certificate] {
        &self.chain
    }

    pub fn key_der(&self) -> &[u8] {
        &self.key
    }

    /// The chain's DER certificates laid end to end.
    pub fn chain_der(&self) -> Result<Vec<u8>> {
        let mut der = Vec::new();
        for cert in &self.chain {
            cert.0.encode_to_vec(&mut der)?;
        }
        Ok(der)
    }

    pub(crate) fn rsa_key(&self) -> Result<RsaPrivateKey> {
        RsaPrivateKey::from_pkcs8_der(&self.key).map_err(|error| Error::Malformed(error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use base64::Engine;

    use super::*;

    fn pem(cert: &Certificate) -> String {
        let body = base64::engine::general_purpose::STANDARD.encode(cert.to_der().unwrap());
        let lines: Vec<&str> = body
            .as_bytes()
            .chunks(64)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect();
        format!(
            "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
            lines.join("\n")
        )
    }

    #[test]
    fn sha1_is_no_digest_or_signature_algorithm() {
        use const_oid::db::rfc5912::{ID_SHA_1, SHA_1_WITH_RSA_ENCRYPTION};
        assert_eq!(
            (
                Hash::of_digest(ID_SHA_1),
                Hash::of_signature(SHA_1_WITH_RSA_ENCRYPTION)
            ),
            (None, None)
        );
    }

    #[test]
    fn a_certificate_is_valid_from_not_before_to_not_after_inclusive() {
        let cert = crate::testing::Ca::new("Test CA").certificate;
        let (from, to) = (cert.not_before(), cert.not_after());
        let second = std::time::Duration::from_secs(1);
        assert_eq!(
            [from - second, from, to, to + second].map(|at| cert.valid_at(at)),
            [false, true, true, false]
        );
    }

    #[test]
    fn only_an_rsa_certificate_that_may_encipher_keys_is_encrypted_to() {
        let ca = crate::testing::Ca::new("Test CA");
        assert_eq!(
            (
                ca.issue("ann@example.org").certificate().encrypts(),
                ca.issue_for_signing("ann@example.org").certificate().encrypts(),
                ca.issue_ecdsa("ann@example.org").1.encrypts()
            ),
            (true, false, false)
        );
    }

    #[test]
    fn an_identity_given_a_certificate_twice_keeps_it_once_and_still_signs() {
        let ann = crate::testing::Ca::new("Root")
            .intermediate("Mid", None)
            .issue("ann@example.org");
        let doubled = Identity::new(ann.key_der().to_vec(), [ann.chain(), ann.chain()].concat()).unwrap();
        assert_eq!(
            (
                doubled.chain(),
                crate::protect::sign(b"hello", &doubled, false).is_ok()
            ),
            (ann.chain(), true)
        );
    }

    #[test]
    fn roots_trusted_only_for_email_are_read_from_the_first_email_bundle_there_is() {
        let root = crate::testing::Ca::new("Email Root").certificate;
        let dir = tempfile::TempDir::new().unwrap();
        let (missing, bundle) = (dir.path().join("missing.pem"), dir.path().join("email.pem"));
        std::fs::write(&bundle, pem(&root)).unwrap();
        assert_eq!(
            (email_bundle(&[&missing, &bundle]), email_bundle(&[&missing])),
            (Some(vec![root]), None)
        );
    }
}
