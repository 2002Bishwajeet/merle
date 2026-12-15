use std::time::SystemTime;

use aes::{Aes128, Aes192, Aes256};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockCipher, BlockDecryptMut, KeyIvInit};
use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
use cms::content_info::ContentInfo;
use cms::enveloped_data::{EnvelopedData, RecipientIdentifier, RecipientInfo};
use cms::revocation::RevocationInfoChoice;
use cms::signed_data::{SignedData, SignerIdentifier};
use const_oid::db::rfc5911::{
    DES_EDE_3_CBC, ID_AES_128_CBC, ID_AES_192_CBC, ID_AES_256_CBC, ID_ENVELOPED_DATA, ID_MESSAGE_DIGEST,
    ID_SIGNED_DATA,
};
use const_oid::db::rfc5912::{ID_RSAES_OAEP, ID_SHA_1, RSA_ENCRYPTION, SHA_1_WITH_RSA_ENCRYPTION};
use der::asn1::OctetString;
use der::{Any, Decode, Encode, Reader, SliceReader, Tag, TagNumber, Tagged};
use mail_mime::{ParsedMessage, SmimePayload, parse, smime_payload};
use rsa::{Oaep, Pkcs1v15Encrypt};
use x509_cert::ext::pkix::SubjectKeyIdentifier;

use crate::ber;
use crate::cert::{Hash, validate};
use crate::{Certificate, Distrust, Error, Identity, Result};

/// A received message with its S/MIME protection removed and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// The protected content under the original envelope and List-Unsubscribe.
    pub message: ParsedMessage,
    pub encrypted: bool,
    /// `None` when the message is not signed.
    pub signature: Option<SignatureCheck>,
    /// The entity `message` was read from: the decrypted one, or the signed one. The part
    /// numbers of its attachments count within it. `None` when `message` is the raw message.
    pub entity: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCheck {
    pub status: SignatureStatus,
    /// The signer's certificate, when the message carries it.
    pub signer: Option<Certificate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureStatus {
    /// The signature matches, and the signer's certificate chains to a trusted root.
    Valid,
    /// The signature matches, but its certificate isn't trusted.
    Unverified(Distrust),
    /// The signature doesn't match the message, doesn't parse, or is made with SHA-1.
    Invalid,
    /// The message doesn't carry the signer's certificate, or it is signed in a way this crate
    /// can't check.
    Uncheckable,
}

const BROKEN: SignatureCheck = SignatureCheck {
    status: SignatureStatus::Invalid,
    signer: None,
};

/// Decrypts and verifies a raw message protected with S/MIME (RFC 8551), with the user's own
/// `identities`, trusting signers whose certificates chain to `roots` at `now`. A message
/// without S/MIME comes back parsed, neither encrypted nor signed.
pub fn open(raw: &[u8], identities: &[Identity], roots: &[Certificate], now: SystemTime) -> Result<Opened> {
    let outer = parse(raw);
    let Some(payload) = smime_payload(raw) else {
        return Ok(Opened {
            message: outer,
            encrypted: false,
            signature: None,
            entity: None,
        });
    };
    let mut opened = open_payload(payload, identities, roots, now, true)?;
    opened.message.envelope = outer.envelope;
    opened.message.reply_to = outer.reply_to;
    opened.message.unsubscribe = outer.unsubscribe;
    Ok(opened)
}

/// Opens `payload`. A decrypted entity that is signed is verified, but one encrypted again is
/// shown as it is when `decrypt` is false.
fn open_payload(
    payload: SmimePayload,
    identities: &[Identity],
    roots: &[Certificate],
    now: SystemTime,
    decrypt: bool,
) -> Result<Opened> {
    let signed = |entity: Vec<u8>, signature| Opened {
        message: parse(&entity),
        encrypted: false,
        signature: Some(signature),
        entity: Some(entity),
    };
    match payload {
        SmimePayload::Signed { content, signature } => {
            let info = ber::to_der(&signature).and_then(|der| Ok(ContentInfo::from_der(&der)?));
            let check = match info {
                Ok(info) => verify(&info, Some(&content), roots, now).1,
                Err(_) => BROKEN,
            };
            Ok(signed(content, check))
        }
        SmimePayload::Opaque(der) => {
            let info = ContentInfo::from_der(&ber::to_der(&der)?)?;
            match info.content_type {
                ID_SIGNED_DATA => {
                    let (entity, check) = verify(&info, None, roots, now);
                    Ok(signed(entity.unwrap_or_default(), check))
                }
                ID_ENVELOPED_DATA if decrypt => {
                    let entity = decrypt_enveloped(&info.content.decode_as()?, identities)?;
                    let mut inner = match smime_payload(&entity) {
                        Some(payload) => open_payload(payload, identities, roots, now, false)?,
                        None => Opened {
                            message: parse(&entity),
                            encrypted: false,
                            signature: None,
                            entity: Some(entity),
                        },
                    };
                    inner.encrypted = true;
                    Ok(inner)
                }
                other => Err(Error::Unsupported(format!("CMS content {other}"))),
            }
        }
    }
}

/// Checks the first signature of the signed data in `info` over `detached`, or over the
/// content it carries, which it returns.
fn verify(
    info: &ContentInfo,
    detached: Option<&[u8]>,
    roots: &[Certificate],
    now: SystemTime,
) -> (Option<Vec<u8>>, SignatureCheck) {
    let Ok(signed) = signed_data(&info.content) else {
        return (None, BROKEN);
    };
    let carried = signed
        .encap_content_info
        .econtent
        .as_ref()
        .and_then(|content| content.decode_as::<OctetString>().ok())
        .map(OctetString::into_bytes);
    let check = detached
        .or(carried.as_deref())
        .map_or(BROKEN, |content| check(&signed, content, roots, now));
    (carried, check)
}

/// The `[0] IMPLICIT` certificate set of signed data.
const CERTIFICATES: Tag = Tag::ContextSpecific {
    constructed: true,
    number: TagNumber::N0,
};

/// The signed data in `content`, read even when its certificate set lists a certificate twice,
/// which DER forbids but some senders do.
fn signed_data(content: &Any) -> der::Result<SignedData> {
    content.decode_as().or_else(|_| {
        let mut fields: Vec<Any> = content.decode_as()?;
        for field in fields.iter_mut().filter(|field| field.tag() == CERTIFICATES) {
            let mut reader = SliceReader::new(field.value())?;
            let mut certs: Vec<Any> = Vec::new();
            while !reader.is_finished() {
                let cert = Any::decode(&mut reader)?;
                if !certs.contains(&cert) {
                    certs.push(cert);
                }
            }
            let mut value = Vec::new();
            for cert in &certs {
                cert.encode_to_vec(&mut value)?;
            }
            *field = Any::new(CERTIFICATES, value)?;
        }
        SignedData::from_der(&fields.to_der()?)
    })
}

fn check(signed: &SignedData, content: &[u8], roots: &[Certificate], now: SystemTime) -> SignatureCheck {
    let certs: Vec<Certificate> = signed
        .certificates
        .iter()
        .flat_map(|set| set.0.iter())
        .filter_map(|choice| match choice {
            CertificateChoices::Certificate(cert) => Some(Certificate(cert.clone())),
            CertificateChoices::Other(_) => None,
        })
        .collect();
    let crls: Vec<_> = signed
        .crls
        .iter()
        .flat_map(|crls| crls.0.iter())
        .filter_map(|choice| match choice {
            RevocationInfoChoice::Crl(crl) => Some(crl.clone()),
            RevocationInfoChoice::Other(_) => None,
        })
        .collect();
    let Some(info) = signed.signer_infos.0.iter().next() else {
        return BROKEN;
    };
    let signer = certs.iter().find(|cert| identifies(&info.sid, cert)).cloned();
    let uncheckable = SignatureCheck {
        status: SignatureStatus::Uncheckable,
        signer: signer.clone(),
    };
    let algorithm = info.signature_algorithm.oid;
    if info.digest_alg.oid == ID_SHA_1 || algorithm == SHA_1_WITH_RSA_ENCRYPTION {
        return SignatureCheck {
            status: SignatureStatus::Invalid,
            signer,
        };
    }
    let pkcs1 = algorithm == RSA_ENCRYPTION || Hash::of_signature(algorithm).is_some();
    let (Some(cert), Some(hash), true) = (&signer, Hash::of_digest(info.digest_alg.oid), pkcs1) else {
        return uncheckable;
    };
    let Some(key) = cert.rsa_key() else {
        return uncheckable;
    };
    let digest = hash.digest(content);
    let signed_bytes = match &info.signed_attrs {
        None => content.to_vec(),
        Some(attrs) => {
            let message_digest = attrs
                .iter()
                .find(|attr| attr.oid == ID_MESSAGE_DIGEST)
                .and_then(|attr| attr.values.iter().next())
                .and_then(|value| value.decode_as::<OctetString>().ok());
            match (message_digest, attrs.to_der()) {
                (Some(expected), Ok(der)) if expected.as_bytes() == digest => der,
                _ => return BROKEN,
            }
        }
    };
    let status = if hash.verify(&key, &signed_bytes, info.signature.as_bytes()) {
        match validate(cert, &certs, roots, &crls, now) {
            Ok(()) => SignatureStatus::Valid,
            Err(distrust) => SignatureStatus::Unverified(distrust),
        }
    } else {
        SignatureStatus::Invalid
    };
    SignatureCheck { status, signer }
}

fn identifies(sid: &SignerIdentifier, cert: &Certificate) -> bool {
    match sid {
        SignerIdentifier::IssuerAndSerialNumber(id) => issued_as(id, cert),
        SignerIdentifier::SubjectKeyIdentifier(ski) => keyed_as(ski, cert),
    }
}

fn names_recipient(rid: &RecipientIdentifier, cert: &Certificate) -> bool {
    match rid {
        RecipientIdentifier::IssuerAndSerialNumber(id) => issued_as(id, cert),
        RecipientIdentifier::SubjectKeyIdentifier(ski) => keyed_as(ski, cert),
    }
}

fn issued_as(id: &IssuerAndSerialNumber, cert: &Certificate) -> bool {
    *id == cert.issuer_and_serial()
}

fn keyed_as(ski: &SubjectKeyIdentifier, cert: &Certificate) -> bool {
    cert.subject_key_identifier().as_deref() == Some(ski.0.as_bytes())
}

/// The content of `enveloped`, with the content key one of `identities` opens.
fn decrypt_enveloped(enveloped: &EnvelopedData, identities: &[Identity]) -> Result<Vec<u8>> {
    let key = enveloped
        .recip_infos
        .0
        .iter()
        .filter_map(|info| match info {
            RecipientInfo::Ktri(ktri) => Some(ktri),
            _ => None,
        })
        .find_map(|ktri| {
            let identity = identities
                .iter()
                .find(|identity| names_recipient(&ktri.rid, identity.certificate()))?;
            let private = identity.rsa_key().ok()?;
            let encrypted = ktri.enc_key.as_bytes();
            match ktri.key_enc_alg.oid {
                RSA_ENCRYPTION => private.decrypt(Pkcs1v15Encrypt, encrypted).ok(),
                ID_RSAES_OAEP => private.decrypt(Oaep::new::<sha1::Sha1>(), encrypted).ok(),
                _ => None,
            }
        })
        .ok_or(Error::NoDecryptionKey)?;
    let content = &enveloped.encrypted_content;
    let data = content
        .encrypted_content
        .as_ref()
        .ok_or_else(|| Error::Malformed("no encrypted content".into()))?
        .as_bytes();
    let iv = content
        .content_enc_alg
        .parameters
        .as_ref()
        .and_then(|parameters| parameters.decode_as::<OctetString>().ok())
        .ok_or_else(|| Error::Malformed("no IV".into()))?;
    let iv = iv.as_bytes();
    match content.content_enc_alg.oid {
        ID_AES_128_CBC => cbc_decrypt::<Aes128>(&key, iv, data),
        ID_AES_192_CBC => cbc_decrypt::<Aes192>(&key, iv, data),
        ID_AES_256_CBC => cbc_decrypt::<Aes256>(&key, iv, data),
        DES_EDE_3_CBC => cbc_decrypt::<des::TdesEde3>(&key, iv, data),
        other => Err(Error::Unsupported(format!("content encryption {other}"))),
    }
}

/// `data` decrypted in CBC mode with `key` and `iv`; a wrong key shows as broken padding.
fn cbc_decrypt<C: BlockCipher + BlockDecryptMut>(key: &[u8], iv: &[u8], data: &[u8]) -> Result<Vec<u8>>
where
    cbc::Decryptor<C>: KeyIvInit,
{
    cbc::Decryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| Error::NoDecryptionKey)?
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .map_err(|_| Error::NoDecryptionKey)
}

#[cfg(test)]
mod tests {
    use cms::signed_data::SignerInfos;
    use const_oid::db::rfc5912::ID_RSASSA_PSS;
    use der::asn1::SetOfVec;

    use super::*;

    #[test]
    fn a_signature_whose_certificate_set_lists_a_certificate_twice_still_verifies() {
        let ca = crate::testing::Ca::new("Test CA");
        let info = ContentInfo::from_der(
            &crate::protect::sign(b"hello", &ca.issue("ann@example.org"), true).unwrap(),
        )
        .unwrap();
        let mut fields: Vec<Any> = info.content.decode_as().unwrap();
        let certs = fields
            .iter_mut()
            .find(|field| field.tag() == CERTIFICATES)
            .unwrap();
        *certs = Any::new(CERTIFICATES, [certs.value(), certs.value()].concat()).unwrap();
        let doubled = ContentInfo {
            content: Any::encode_from(&fields).unwrap(),
            ..info
        };
        let (content, check) = verify(&doubled, None, &[ca.certificate], SystemTime::now());
        assert_eq!(
            (content.as_deref(), check.status),
            (Some(&b"hello"[..]), SignatureStatus::Valid)
        );
    }

    #[test]
    fn a_signature_made_with_rsassa_pss_is_uncheckable_not_invalid() {
        let ca = crate::testing::Ca::new("Test CA");
        let signed = crate::protect::sign(b"hello", &ca.issue("ann@example.org"), true).unwrap();
        let signed: SignedData = ContentInfo::from_der(&signed)
            .unwrap()
            .content
            .decode_as()
            .unwrap();
        let mut infos = signed.signer_infos.0.clone().into_vec();
        infos[0].signature_algorithm.oid = ID_RSASSA_PSS;
        let pss = SignedData {
            signer_infos: SignerInfos(SetOfVec::try_from(infos).unwrap()),
            ..signed.clone()
        };
        let roots = [ca.certificate];
        let status = |signed: &SignedData| check(signed, b"hello", &roots, SystemTime::now()).status;
        assert_eq!(
            (status(&signed), status(&pss)),
            (SignatureStatus::Valid, SignatureStatus::Uncheckable)
        );
    }
}
