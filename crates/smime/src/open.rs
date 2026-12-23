use std::time::SystemTime;

use aes::{Aes128, Aes192, Aes256};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockCipher, BlockDecryptMut, KeyIvInit};
use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
use cms::content_info::ContentInfo;
use cms::enveloped_data::{EnvelopedData, RecipientIdentifier, RecipientInfo};
use cms::revocation::RevocationInfoChoice;
use cms::signed_data::{SignedData, SignerIdentifier};
use const_oid::ObjectIdentifier;
use const_oid::db::rfc5911::{
    DES_EDE_3_CBC, ID_AA_ENCRYP_KEY_PREF, ID_AES_128_CBC, ID_AES_192_CBC, ID_AES_256_CBC,
    ID_CT_AUTH_ENVELOPED_DATA, ID_ENVELOPED_DATA, ID_MESSAGE_DIGEST, ID_SIGNED_DATA, ID_SIGNING_TIME,
};
use const_oid::db::rfc5912::{
    ID_MGF_1, ID_RSAES_OAEP, ID_SHA_1, ID_SHA_256, ID_SHA_384, ID_SHA_512, RSA_ENCRYPTION,
    SHA_1_WITH_RSA_ENCRYPTION,
};
use der::asn1::OctetString;
use der::{Any, Decode, Encode, Reader, SliceReader, Tag, TagNumber, Tagged};
use mail_mime::{ParsedMessage, SmimePayload, parse, smime_payload};
use rsa::pkcs1::RsaOaepParams;
use rsa::{Oaep, Pkcs1v15Encrypt};
use sha2::{Sha256, Sha384, Sha512};
use x509_cert::ext::pkix::SubjectKeyIdentifier;
use x509_cert::time::Time;

use crate::ber;
use crate::cert::{Hash, trusted, validate};
use crate::{Certificate, Distrust, Error, Identity, Result};

/// A received message with its S/MIME protection removed and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// The protected content under the original envelope and List-Unsubscribe.
    pub message: ParsedMessage,
    pub encrypted: bool,
    /// `None` when the message is not signed.
    pub signature: Option<SignatureCheck>,
    /// The signature covers the Subject shown: the signed content carries protected headers
    /// (RFC 9788) whose Subject is the message's.
    pub subject_signed: bool,
    /// The entity `message` was read from: the decrypted one, or the signed one. The part
    /// numbers of its attachments count within it. `None` when `message` is the raw message.
    pub entity: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureCheck {
    pub status: SignatureStatus,
    /// The signer's certificate, when the message carries it.
    pub signer: Option<Certificate>,
    /// When the signature is valid, the certificate to encrypt to the signer with: one the
    /// message carries for an address of the signer's that may encrypt and is trusted now, the
    /// one the signer prefers (RFC 8551 §2.5.3), else the signer's own, else the newest.
    pub encrypt_to: Option<Certificate>,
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
    encrypt_to: None,
};

/// Decrypts and verifies a raw message protected with S/MIME (RFC 8551), with the user's own
/// `identities`, trusting signers whose certificates chain to `roots` when the signature says it
/// was made, or at `now` when it doesn't say or says later, as NSS does. A message without
/// S/MIME, or with S/MIME content that is neither signed nor encrypted, comes back parsed,
/// neither encrypted nor signed. The errors are all about encrypted data it can't open.
pub fn open(raw: &[u8], identities: &[Identity], roots: &[Certificate], now: SystemTime) -> Result<Opened> {
    let outer = parse(raw);
    let opened = match smime_payload(raw) {
        Some(payload) => open_payload(payload, identities, roots, now, true)?,
        None => None,
    };
    let Some(mut opened) = opened else {
        return Ok(Opened {
            message: outer,
            encrypted: false,
            signature: None,
            subject_signed: false,
            entity: None,
        });
    };
    opened.subject_signed = opened.signature.is_some()
        && opened.message.protected_headers
        && opened.message.envelope.subject == outer.envelope.subject;
    opened.message.envelope = outer.envelope;
    opened.message.reply_to = outer.reply_to;
    opened.message.unsubscribe = outer.unsubscribe;
    Ok(opened)
}

/// Opens `payload`: `None` when it is neither signed nor encrypted data, or is encrypted again
/// when `decrypt` is false, to be shown as it is. Inside decrypted content, a CMS object that
/// doesn't parse is a broken signature, the only other thing RFC 8551 puts there. Signed
/// encrypted data (§3.7) is decrypted too when `decrypt` is true, under the signature inside it,
/// or the outer one when there is none.
fn open_payload(
    payload: SmimePayload,
    identities: &[Identity],
    roots: &[Certificate],
    now: SystemTime,
    decrypt: bool,
) -> Result<Option<Opened>> {
    let (entity, check) = match payload {
        SmimePayload::Signed { content, signature } => {
            let info = ber::to_der(&signature).and_then(|der| Ok(ContentInfo::from_der(&der)?));
            let check = match info {
                Ok(info) => verify(&info, Some(&content), roots, now).1,
                Err(_) => BROKEN,
            };
            (content, check)
        }
        SmimePayload::Opaque(der) => match ber::to_der(&der).and_then(|der| Ok(ContentInfo::from_der(&der)?))
        {
            Ok(info) => match info.content_type {
                ID_SIGNED_DATA => {
                    let (entity, check) = verify(&info, None, roots, now);
                    (entity.unwrap_or_default(), check)
                }
                ID_ENVELOPED_DATA if decrypt => {
                    return open_enveloped(&info, identities, roots, now).map(Some);
                }
                ID_CT_AUTH_ENVELOPED_DATA if decrypt => {
                    return Err(Error::Unsupported("authenticated encryption".into()));
                }
                _ => return Ok(None),
            },
            Err(error) if leading_content_type(&der).is_some_and(encrypted) => return Err(error),
            Err(_) => (Vec::new(), BROKEN),
        },
    };
    if decrypt
        && let Some(SmimePayload::Opaque(der)) = smime_payload(&entity)
        && leading_content_type(&der).is_some_and(encrypted)
        && let Some(mut inner) = open_payload(SmimePayload::Opaque(der), identities, roots, now, true)?
    {
        inner.signature.get_or_insert(check);
        return Ok(Some(inner));
    }
    Ok(Some(Opened {
        message: parse(&entity),
        encrypted: false,
        signature: Some(check),
        subject_signed: false,
        entity: Some(entity),
    }))
}

/// The decrypted content of the enveloped data in `info`, with a signature inside it checked;
/// content encrypted again is shown as it is.
fn open_enveloped(
    info: &ContentInfo,
    identities: &[Identity],
    roots: &[Certificate],
    now: SystemTime,
) -> Result<Opened> {
    let entity = decrypt_enveloped(&info.content.decode_as()?, identities)?;
    let inner = smime_payload(&entity).map(|payload| open_payload(payload, identities, roots, now, false));
    let mut inner = match inner {
        Some(Ok(Some(inner))) => inner,
        shown_as_it_is => Opened {
            message: parse(&entity),
            encrypted: false,
            signature: matches!(shown_as_it_is, Some(Err(_))).then_some(BROKEN),
            subject_signed: false,
            entity: Some(entity),
        },
    };
    inner.encrypted = true;
    Ok(inner)
}

fn encrypted(content_type: ObjectIdentifier) -> bool {
    content_type == ID_ENVELOPED_DATA || content_type == ID_CT_AUTH_ENVELOPED_DATA
}

/// The content type a CMS object starts with, read from its first bytes, so even from what is
/// left of a truncated object.
fn leading_content_type(cms: &[u8]) -> Option<ObjectIdentifier> {
    let (&0x30, rest) = cms.split_first()? else {
        return None;
    };
    let (&length, rest) = rest.split_first()?;
    let skipped = match length {
        0..=0x80 => 0,
        long => usize::from(long & 0x7f),
    };
    let mut reader = SliceReader::new(rest.get(skipped..)?).ok()?;
    ObjectIdentifier::decode(&mut reader).ok()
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
        encrypt_to: None,
    };
    let algorithm = info.signature_algorithm.oid;
    if info.digest_alg.oid == ID_SHA_1 || algorithm == SHA_1_WITH_RSA_ENCRYPTION {
        return SignatureCheck {
            status: SignatureStatus::Invalid,
            signer,
            encrypt_to: None,
        };
    }
    let known = algorithm == RSA_ENCRYPTION || Hash::of_signature(algorithm).is_some();
    let (Some(cert), Some(hash), true) = (&signer, Hash::of_digest(info.digest_alg.oid), known) else {
        return uncheckable;
    };
    let Some(key) = cert.key() else {
        return uncheckable;
    };
    let digest = hash.digest(content);
    let attribute = |oid| {
        info.signed_attrs
            .iter()
            .flat_map(|attrs| attrs.iter())
            .find(|attr| attr.oid == oid)
            .and_then(|attr| attr.values.iter().next())
    };
    let signed_bytes = match &info.signed_attrs {
        None => content.to_vec(),
        Some(attrs) => {
            let message_digest =
                attribute(ID_MESSAGE_DIGEST).and_then(|value| value.decode_as::<OctetString>().ok());
            match (message_digest, attrs.to_der()) {
                (Some(expected), Ok(der)) if expected.as_bytes() == digest => der,
                _ => return BROKEN,
            }
        }
    };
    let signed_at = attribute(ID_SIGNING_TIME)
        .and_then(|value| Time::from_der(&value.to_der().ok()?).ok())
        .map(|time| time.to_system_time())
        .filter(|time| *time <= now)
        .unwrap_or(now);
    let status = if key.verifies(hash, &signed_bytes, info.signature.as_bytes()) {
        match validate(cert, &certs, roots, &crls, signed_at) {
            Ok(()) => SignatureStatus::Valid,
            Err(distrust) => SignatureStatus::Unverified(distrust),
        }
    } else {
        SignatureStatus::Invalid
    };
    let preference = attribute(ID_AA_ENCRYP_KEY_PREF);
    let encrypt_to = certs
        .iter()
        .filter(|candidate| {
            status == SignatureStatus::Valid
                && candidate.emails().iter().any(|email| cert.has_email(email))
                && trusted(candidate, Certificate::encrypts, &certs, roots, &crls, now).is_ok()
        })
        .max_by_key(|candidate| {
            (
                preference.is_some_and(|preference| names(preference, candidate)),
                *candidate == cert,
                candidate.not_before(),
            )
        })
        .cloned();
    SignatureCheck {
        status,
        signer,
        encrypt_to,
    }
}

/// Whether the SMIMEEncryptionKeyPreference value `preference` names `cert`, by issuer and serial
/// number or by subject key identifier, both tagged implicitly.
fn names(preference: &Any, cert: &Certificate) -> bool {
    match preference.tag() {
        Tag::ContextSpecific {
            number: TagNumber::N0,
            ..
        } => Any::new(Tag::Sequence, preference.value())
            .and_then(|id| id.decode_as::<IssuerAndSerialNumber>())
            .is_ok_and(|id| issued_as(&id, cert)),
        Tag::ContextSpecific {
            number: TagNumber::N2,
            ..
        } => cert.subject_key_identifier().as_deref() == Some(preference.value()),
        _ => false,
    }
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
                ID_RSAES_OAEP => private
                    .decrypt(oaep(ktri.key_enc_alg.parameters.as_ref())?, encrypted)
                    .ok(),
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

/// RSAES-OAEP with the hash its `parameters` name for both the digest and the mask, SHA-1 when
/// it names none (RFC 8017 A.2.1); `None` for another hash, or a mask made with a different one.
fn oaep(parameters: Option<&Any>) -> Option<Oaep> {
    let Some(parameters) = parameters else {
        return Some(Oaep::new::<sha1::Sha1>());
    };
    let parameters: RsaOaepParams<'_> = parameters.decode_as().ok()?;
    let mask_hash = parameters.mask_gen.parameters?.oid;
    if parameters.mask_gen.oid != ID_MGF_1 || mask_hash != parameters.hash.oid {
        return None;
    }
    Some(match parameters.hash.oid {
        ID_SHA_1 => Oaep::new::<sha1::Sha1>(),
        ID_SHA_256 => Oaep::new::<Sha256>(),
        ID_SHA_384 => Oaep::new::<Sha384>(),
        ID_SHA_512 => Oaep::new::<Sha512>(),
        _ => return None,
    })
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
    use base64::Engine;
    use cms::builder::{SignedDataBuilder, SignerInfoBuilder};
    use cms::enveloped_data::RecipientInfos;
    use cms::signed_data::{EncapsulatedContentInfo, SignerInfos};
    use const_oid::db::rfc5911::ID_DATA;
    use const_oid::db::rfc5912::ID_RSASSA_PSS;
    use der::asn1::SetOfVec;
    use rand::rngs::OsRng;
    use x509_cert::attr::Attribute;
    use x509_cert::spki::AlgorithmIdentifierOwned;

    use super::*;
    use crate::protect::envelope;

    const ANN: &str = "ann@example.org";

    /// The DER CMS object `cms` as an `application/pkcs7-mime` entity.
    fn pkcs7_mime(cms: &[u8]) -> Vec<u8> {
        let body = base64::engine::general_purpose::STANDARD.encode(cms);
        format!(
            "Content-Type: application/pkcs7-mime; name=smime.p7m\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{body}\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn mail_encrypted_twice_shows_the_inner_encrypted_entity_as_it_is() {
        let ann = crate::testing::Ca::new("Test CA").issue(ANN);
        let text = b"Content-Type: text/plain\r\n\r\nhello";
        let inner = pkcs7_mime(&envelope(text, &[ann.certificate()]).unwrap());
        let outer = pkcs7_mime(&envelope(&inner, &[ann.certificate()]).unwrap());
        let opened = open(&outer, &[ann], &[], SystemTime::now()).unwrap();
        assert_eq!(
            (opened.encrypted, opened.signature, opened.entity),
            (true, None, Some(inner))
        );
    }

    #[test]
    fn mail_with_authenticated_encryption_reads_as_encryption_it_can_t_read() {
        let ann = crate::testing::Ca::new("Test CA").issue(ANN);
        let auth_enveloped = ContentInfo {
            content_type: ID_CT_AUTH_ENVELOPED_DATA,
            content: Any::new(Tag::Sequence, Vec::new()).unwrap(),
        };
        let raw = pkcs7_mime(&auth_enveloped.to_der().unwrap());
        assert_eq!(
            open(&raw, &[ann], &[], SystemTime::now()),
            Err(Error::Unsupported("authenticated encryption".into()))
        );
    }

    #[test]
    fn mail_encrypted_then_signed_is_decrypted_under_the_outer_signature() {
        let ca = crate::testing::Ca::new("Test CA");
        let ann = ca.issue(ANN);
        let text = b"Content-Type: text/plain\r\n\r\nhello".to_vec();
        let enveloped = pkcs7_mime(&envelope(&text, &[ann.certificate()]).unwrap());
        let detached = mail_mime::smime_signed_entity(
            &enveloped,
            &crate::protect::sign(&enveloped, &ann, false).unwrap(),
        );
        let opaque = pkcs7_mime(&crate::protect::sign(&enveloped, &ann, true).unwrap());
        let roots = [ca.certificate];
        let read = |raw: &[u8]| {
            let opened = open(raw, std::slice::from_ref(&ann), &roots, SystemTime::now()).unwrap();
            (
                opened.encrypted,
                opened.signature.map(|check| check.status),
                opened.entity,
            )
        };
        let expected = (true, Some(SignatureStatus::Valid), Some(text));
        assert_eq!((read(&detached), read(&opaque)), (expected.clone(), expected));
    }

    #[test]
    fn signed_encrypted_mail_signed_inside_too_shows_the_inner_signature() {
        let ca = crate::testing::Ca::new("Test CA");
        let (ann, eve) = (
            ca.issue(ANN),
            crate::testing::Ca::new("Other CA").issue("eve@example.org"),
        );
        let signed =
            pkcs7_mime(&crate::protect::sign(b"Content-Type: text/plain\r\n\r\nhello", &ann, true).unwrap());
        let enveloped = pkcs7_mime(&envelope(&signed, &[ann.certificate()]).unwrap());
        let raw = pkcs7_mime(&crate::protect::sign(&enveloped, &eve, true).unwrap());
        let opened = open(
            &raw,
            std::slice::from_ref(&ann),
            &[ca.certificate],
            SystemTime::now(),
        )
        .unwrap();
        assert_eq!(
            (
                opened.encrypted,
                opened.signature.map(|check| (check.status, check.signer))
            ),
            (
                true,
                Some((SignatureStatus::Valid, Some(ann.certificate().clone())))
            )
        );
    }

    #[test]
    fn a_damaged_signature_inside_encrypted_mail_reads_as_broken() {
        let ann = crate::testing::Ca::new("Test CA").issue(ANN);
        let damaged = pkcs7_mime(&[0x30, 0x03, 0x02]);
        let raw = pkcs7_mime(&envelope(&damaged, &[ann.certificate()]).unwrap());
        let opened = open(&raw, &[ann], &[], SystemTime::now()).unwrap();
        assert_eq!((opened.encrypted, opened.signature), (true, Some(BROKEN)));
    }

    #[test]
    fn cms_content_neither_signed_nor_encrypted_is_shown_as_it_came() {
        let data = ContentInfo {
            content_type: ID_DATA,
            content: Any::new(Tag::OctetString, b"hello".to_vec()).unwrap(),
        };
        let opened = open(&pkcs7_mime(&data.to_der().unwrap()), &[], &[], SystemTime::now()).unwrap();
        assert_eq!(
            (opened.encrypted, opened.signature, opened.entity),
            (false, None, None)
        );
    }

    /// Data enveloped for `identity` with its content key wrapped again with `scheme`, named
    /// with `parameters`.
    fn rewrapped(identity: &Identity, scheme: Oaep, parameters: Option<Any>) -> EnvelopedData {
        let info = ContentInfo::from_der(&envelope(b"hello", &[identity.certificate()]).unwrap()).unwrap();
        let mut enveloped: EnvelopedData = info.content.decode_as().unwrap();
        let mut infos = enveloped.recip_infos.0.clone().into_vec();
        let RecipientInfo::Ktri(ktri) = &mut infos[0] else {
            panic!("a key transport recipient");
        };
        let private = identity.rsa_key().unwrap();
        let key = private.decrypt(Pkcs1v15Encrypt, ktri.enc_key.as_bytes()).unwrap();
        let wrapped = private.to_public_key().encrypt(&mut OsRng, scheme, &key).unwrap();
        ktri.enc_key = OctetString::new(wrapped).unwrap();
        ktri.key_enc_alg = AlgorithmIdentifierOwned {
            oid: ID_RSAES_OAEP,
            parameters,
        };
        enveloped.recip_infos = RecipientInfos(SetOfVec::try_from(infos).unwrap());
        enveloped
    }

    #[test]
    fn a_content_key_wrapped_with_rsaes_oaep_opens_with_the_hash_its_parameters_name() {
        let ann = crate::testing::Ca::new("Test CA").issue(ANN);
        let sha256 = Any::encode_from(&RsaOaepParams::new::<Sha256>()).unwrap();
        let identities = std::slice::from_ref(&ann);
        assert_eq!(
            (
                decrypt_enveloped(&rewrapped(&ann, Oaep::new::<sha1::Sha1>(), None), identities),
                decrypt_enveloped(&rewrapped(&ann, Oaep::new::<Sha256>(), Some(sha256)), identities)
            ),
            (Ok(b"hello".to_vec()), Ok(b"hello".to_vec()))
        );
    }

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
    fn a_signature_made_with_an_ecdsa_key_verifies() {
        let ca = crate::testing::Ca::new("Test CA");
        let (key, cert) = ca.issue_ecdsa(ANN);
        let content = EncapsulatedContentInfo {
            econtent_type: ID_DATA,
            econtent: Some(Any::new(Tag::OctetString, b"hello".to_vec()).unwrap()),
        };
        let sha256 = AlgorithmIdentifierOwned {
            oid: ID_SHA_256,
            parameters: None,
        };
        let sid = SignerIdentifier::IssuerAndSerialNumber(cert.issuer_and_serial());
        let signer_info = SignerInfoBuilder::new(&key, sid, sha256.clone(), &content, None).unwrap();
        let mut signed = SignedDataBuilder::new(&content);
        signed.add_digest_algorithm(sha256).unwrap();
        signed
            .add_certificate(CertificateChoices::Certificate(cert.0))
            .unwrap();
        signed
            .add_signer_info::<_, p256::ecdsa::DerSignature>(signer_info)
            .unwrap();
        let (_, check) = verify(
            &signed.build().unwrap(),
            None,
            &[ca.certificate],
            SystemTime::now(),
        );
        assert_eq!(check.status, SignatureStatus::Valid);
    }

    /// Signed data by `signer` that carries `others` too, with an SMIMEEncryptionKeyPreference
    /// of `preference` when there is one.
    fn signed_preferring(signer: &Identity, others: &[&Certificate], preference: Option<Any>) -> ContentInfo {
        let key = rsa::pkcs1v15::SigningKey::<Sha256>::new(signer.rsa_key().unwrap());
        let content = EncapsulatedContentInfo {
            econtent_type: ID_DATA,
            econtent: Some(Any::new(Tag::OctetString, b"hello".to_vec()).unwrap()),
        };
        let sha256 = AlgorithmIdentifierOwned {
            oid: ID_SHA_256,
            parameters: None,
        };
        let sid = SignerIdentifier::IssuerAndSerialNumber(signer.certificate().issuer_and_serial());
        let mut info = SignerInfoBuilder::new(&key, sid, sha256.clone(), &content, None).unwrap();
        if let Some(preference) = preference {
            let values = SetOfVec::try_from(vec![preference]).unwrap();
            info.add_signed_attribute(Attribute {
                oid: ID_AA_ENCRYP_KEY_PREF,
                values,
            })
            .unwrap();
        }
        let mut signed = SignedDataBuilder::new(&content);
        signed.add_digest_algorithm(sha256).unwrap();
        for cert in std::iter::once(signer.certificate()).chain(others.iter().copied()) {
            signed
                .add_certificate(CertificateChoices::Certificate(cert.0.clone()))
                .unwrap();
        }
        signed
            .add_signer_info::<_, rsa::pkcs1v15::Signature>(info)
            .unwrap();
        signed.build().unwrap()
    }

    #[test]
    fn the_certificate_the_signer_prefers_is_the_one_to_encrypt_to() {
        let ca = crate::testing::Ca::new("Test CA");
        let (ann, other) = (ca.issue(ANN), ca.issue_for_encryption(ANN));
        let other = other.certificate();
        let context = |constructed, number| Tag::ContextSpecific { constructed, number };
        let serial = Any::encode_from(&other.issuer_and_serial()).unwrap();
        let by_serial = Any::new(context(true, TagNumber::N0), serial.value()).unwrap();
        let by_key = Any::new(
            context(false, TagNumber::N2),
            other.subject_key_identifier().unwrap(),
        )
        .unwrap();
        let roots = [ca.certificate];
        let encrypt_to = |preference| {
            let info = signed_preferring(&ann, &[other], preference);
            verify(&info, None, &roots, SystemTime::now()).1.encrypt_to
        };
        assert_eq!(
            (
                encrypt_to(None),
                encrypt_to(Some(by_serial)),
                encrypt_to(Some(by_key))
            ),
            (
                Some(ann.certificate().clone()),
                Some(other.clone()),
                Some(other.clone())
            )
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
