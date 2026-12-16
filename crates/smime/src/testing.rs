//! Certificate authorities and certificates made at test time, so no fixture expires.

use std::str::FromStr;
use std::time::{Duration, SystemTime};

use const_oid::db::rfc5280::ID_KP_SERVER_AUTH;
use der::Encode;
use der::asn1::{BitString, Ia5String};
use p12_keystore::{KeyStore, KeyStoreEntry, PrivateKeyChain};
use rand::RngCore;
use rand::rngs::OsRng;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::EncodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::{RsaPrivateKey, RsaPublicKey};
use sha2::Sha256;
use x509_cert::builder::{Builder, CertificateBuilder, Profile};
use x509_cert::crl::{CertificateList, RevokedCert, TbsCertList};
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{ExtendedKeyUsage, SubjectAltName};
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::{DynSignatureAlgorithmIdentifier, SubjectPublicKeyInfoOwned};
use x509_cert::time::{Time, Validity};

use crate::{Certificate, Identity};

const YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);

/// A certificate authority: a root, to be trusted in place of the system's roots, or one a root
/// issued.
pub struct Ca {
    key: RsaPrivateKey,
    pub certificate: Certificate,
    /// The authorities from this one up to its root, which stays out: sent beside the
    /// certificates it issues.
    chain: Vec<Certificate>,
}

impl Ca {
    pub fn new(name: &str) -> Ca {
        let key = rsa_key();
        let certificate = certificate(
            Profile::Root,
            ca_name(name),
            None,
            &key.to_public_key(),
            &key,
            two_years(),
            None,
        );
        Ca {
            key,
            certificate,
            chain: Vec::new(),
        }
    }

    /// An authority this one issued, with at most `path_len` authorities below it.
    pub fn intermediate(&self, name: &str, path_len: Option<u8>) -> Ca {
        let key = rsa_key();
        let profile = Profile::SubCA {
            issuer: self.certificate.0.tbs_certificate.subject.clone(),
            path_len_constraint: path_len,
        };
        let certificate = certificate(
            profile,
            ca_name(name),
            None,
            &key.to_public_key(),
            &self.key,
            two_years(),
            None,
        );
        let chain = [vec![certificate.clone()], self.chain.clone()].concat();
        Ca {
            key,
            certificate,
            chain,
        }
    }

    /// A certificate for `email`, valid from a year ago for two years, and its key.
    pub fn issue(&self, email: &str) -> Identity {
        let cert = self.leaf(email, two_years(), None, true);
        self.identity(cert)
    }

    /// A certificate for `email` whose key may sign but not encrypt.
    pub fn issue_for_signing(&self, email: &str) -> Identity {
        let cert = self.leaf(email, two_years(), None, false);
        self.identity(cert)
    }

    /// A certificate for `email`, valid from two years ago for three years: older than one
    /// [`Ca::issue`] makes.
    pub fn issue_older(&self, email: &str) -> Identity {
        let now = SystemTime::now();
        let cert = self.leaf(email, validity(now - 2 * YEAR, now + YEAR), None, true);
        self.identity(cert)
    }

    /// A certificate for `email` that expired yesterday.
    pub fn issue_expired(&self, email: &str) -> Identity {
        let yesterday = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
        let cert = self.leaf(email, validity(yesterday - YEAR, yesterday), None, true);
        self.identity(cert)
    }

    /// A certificate for `email` whose key is only for TLS servers.
    pub fn issue_for_servers(&self, email: &str) -> Identity {
        let servers = ExtendedKeyUsage(vec![ID_KP_SERVER_AUTH]);
        let cert = self.leaf(email, two_years(), Some(servers), true);
        self.identity(cert)
    }

    fn leaf(
        &self,
        email: &str,
        validity: Validity,
        usage: Option<ExtendedKeyUsage>,
        encipherment: bool,
    ) -> (RsaPrivateKey, Certificate) {
        let key = rsa_key();
        let cert = issue(
            &self.certificate,
            &self.key,
            &key,
            email,
            validity,
            usage,
            encipherment,
        );
        (key, cert)
    }

    fn identity(&self, (key, cert): (RsaPrivateKey, Certificate)) -> Identity {
        identity(&key, [vec![cert], self.chain.clone()].concat())
    }

    /// A certificate revocation list naming `revoked`, signed by this authority.
    pub fn revoke(&self, revoked: &Certificate) -> CertificateList {
        let signer = SigningKey::<Sha256>::new(self.key.clone());
        let now = Time::try_from(SystemTime::now()).expect("a time after 1970");
        let tbs = TbsCertList {
            version: x509_cert::Version::V2,
            signature: signer.signature_algorithm_identifier().expect("RSA with SHA-256"),
            issuer: self.certificate.0.tbs_certificate.subject.clone(),
            this_update: now,
            next_update: None,
            revoked_certificates: Some(vec![RevokedCert {
                serial_number: revoked.0.tbs_certificate.serial_number.clone(),
                revocation_date: now,
                crl_entry_extensions: None,
            }]),
            crl_extensions: None,
        };
        let signature = signer.sign(&tbs.to_der().expect("an encodable list"));
        CertificateList {
            signature_algorithm: tbs.signature.clone(),
            tbs_cert_list: tbs,
            signature: BitString::from_bytes(&signature.to_bytes()).expect("a signature"),
        }
    }
}

/// A certificate for `email` that `holder`, who is no authority, issued with their key: what a
/// forger makes of any certificate an authority gave them. It carries `holder`'s chain.
pub fn forged(holder: &Identity, email: &str) -> Identity {
    let issuer = holder.rsa_key().expect("an RSA key");
    let key = rsa_key();
    let cert = issue(
        holder.certificate(),
        &issuer,
        &key,
        email,
        two_years(),
        None,
        true,
    );
    identity(&key, [vec![cert], holder.chain().to_vec()].concat())
}

/// A self-signed certificate for `email`, and its key.
pub fn self_signed(email: &str) -> Identity {
    let key = rsa_key();
    let cert = certificate(
        Profile::Root,
        subject(email),
        Some(email),
        &key.to_public_key(),
        &key,
        two_years(),
        None,
    );
    identity(&key, vec![cert])
}

/// `identity` as a PKCS#12 file protected with `password`.
pub fn pkcs12(identity: &Identity, password: &str) -> Vec<u8> {
    let key = p12_keystore::PrivateKey::from_der(identity.key_der()).expect("a PKCS#8 key");
    let certs = identity.chain().iter().map(|cert| {
        p12_keystore::Certificate::from_der(&cert.to_der().expect("a certificate")).expect("a certificate")
    });
    let mut store = KeyStore::new();
    store.add_entry(
        "identity",
        KeyStoreEntry::PrivateKeyChain(PrivateKeyChain::new(b"1".to_vec(), key, certs)),
    );
    store.writer(password).write().expect("a PKCS#12 file")
}

fn rsa_key() -> RsaPrivateKey {
    RsaPrivateKey::new(&mut OsRng, 2048).expect("an RSA key")
}

fn ca_name(name: &str) -> Name {
    Name::from_str(&format!("CN={name}")).expect("a valid name")
}

fn subject(email: &str) -> Name {
    let local = email.split('@').next().unwrap_or(email);
    Name::from_str(&format!("CN={local}")).expect("a valid name")
}

/// From a year ago for two years.
fn two_years() -> Validity {
    validity(SystemTime::now() - YEAR, SystemTime::now() + YEAR)
}

fn validity(from: SystemTime, to: SystemTime) -> Validity {
    Validity {
        not_before: Time::try_from(from).expect("a time after 1970"),
        not_after: Time::try_from(to).expect("a time after 1970"),
    }
}

fn identity(key: &RsaPrivateKey, chain: Vec<Certificate>) -> Identity {
    let der = key.to_pkcs8_der().expect("a PKCS#8 key").as_bytes().to_vec();
    Identity::new(der, chain).expect("a certificate for the key")
}

/// A certificate for `email` and `key`, that `issuer` signed with `issuer_key`, whose key may
/// encrypt when `encipherment` says so.
fn issue(
    issuer: &Certificate,
    issuer_key: &RsaPrivateKey,
    key: &RsaPrivateKey,
    email: &str,
    validity: Validity,
    usage: Option<ExtendedKeyUsage>,
    encipherment: bool,
) -> Certificate {
    let profile = Profile::Leaf {
        issuer: issuer.0.tbs_certificate.subject.clone(),
        enable_key_agreement: false,
        enable_key_encipherment: encipherment,
    };
    certificate(
        profile,
        subject(email),
        Some(email),
        &key.to_public_key(),
        issuer_key,
        validity,
        usage,
    )
}

fn certificate(
    profile: Profile,
    subject: Name,
    email: Option<&str>,
    key: &RsaPublicKey,
    issuer: &RsaPrivateKey,
    validity: Validity,
    usage: Option<ExtendedKeyUsage>,
) -> Certificate {
    let mut serial = [0u8; 8];
    OsRng.fill_bytes(&mut serial);
    serial[0] = (serial[0] & 0x7f) | 0x01;
    let signer = SigningKey::<Sha256>::new(issuer.clone());
    let mut builder = CertificateBuilder::new(
        profile,
        SerialNumber::new(&serial).expect("a serial number"),
        validity,
        subject,
        SubjectPublicKeyInfoOwned::from_key(key.clone()).expect("an RSA public key"),
        &signer,
    )
    .expect("a certificate builder");
    if let Some(email) = email {
        let san = SubjectAltName(vec![GeneralName::Rfc822Name(
            Ia5String::new(email).expect("an address"),
        )]);
        builder.add_extension(&san).expect("an extension");
    }
    if let Some(usage) = usage {
        builder.add_extension(&usage).expect("an extension");
    }
    Certificate(
        builder
            .build::<rsa::pkcs1v15::Signature>()
            .expect("a certificate"),
    )
}

/// `entity` signed by `identity` as an opaque `application/pkcs7-mime` message, the way some
/// clients send signed mail.
pub fn opaque_signed(entity: &[u8], identity: &Identity) -> Vec<u8> {
    use base64::Engine;
    let signed = crate::protect::sign(entity, identity, true).expect("signed data");
    let body = base64::engine::general_purpose::STANDARD.encode(signed);
    format!(
        "From: <{}>\r\nSubject: Opaque\r\nMIME-Version: 1.0\r\n\
         Content-Type: application/pkcs7-mime; smime-type=signed-data; name=smime.p7m\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{body}\r\n",
        identity.certificate().emails().join(", ")
    )
    .into_bytes()
}
