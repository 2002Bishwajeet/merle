use cms::builder::{
    ContentEncryptionAlgorithm, EnvelopedDataBuilder, KeyEncryptionInfo, KeyTransRecipientInfoBuilder,
    SignedDataBuilder, SignerInfoBuilder, create_signing_time_attribute,
};
use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
use cms::content_info::ContentInfo;
use cms::enveloped_data::RecipientIdentifier;
use cms::signed_data::{EncapsulatedContentInfo, SignerIdentifier};
use const_oid::db::rfc5911::{ID_DATA, ID_ENVELOPED_DATA};
use const_oid::db::rfc5912::ID_SHA_256;
use der::{Any, Encode, Tag};
use mail_mime::{Draft, build_body, build_smime_enveloped, build_smime_signed, smime_signed_entity};
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use x509_cert::spki::AlgorithmIdentifierOwned;

use crate::{Certificate, Error, Identity, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    Sign,
    Encrypt,
    SignAndEncrypt,
}

/// Serialises `draft` as S/MIME (RFC 8551), signed with the sender's `identity` and encrypted
/// with AES-256-CBC to the sender and to every To and Cc recipient, with the certificate
/// `certificates` holds for that recipient's address unless it is the sender's own. Signed and
/// encrypted mail is signed first, then encrypted (§3.7).
pub fn protect(
    draft: &Draft,
    protection: Protection,
    certificates: &[(String, Certificate)],
    identity: &Identity,
) -> Result<Vec<u8>> {
    let entity = build_body(draft);
    if protection == Protection::Sign {
        return Ok(build_smime_signed(
            draft,
            &entity,
            &sign(&entity, identity, false)?,
        ));
    }
    let own = identity.certificate();
    let mut recipients = vec![own];
    for address in draft.to.iter().chain(&draft.cc) {
        if own.has_email(&address.email) {
            continue;
        }
        let (_, cert) = certificates
            .iter()
            .find(|(email, _)| email.eq_ignore_ascii_case(&address.email))
            .ok_or_else(|| Error::NoCertificate(address.email.clone()))?;
        if !recipients.contains(&cert) {
            recipients.push(cert);
        }
    }
    let content = match protection {
        Protection::SignAndEncrypt => smime_signed_entity(&entity, &sign(&entity, identity, false)?),
        _ => entity,
    };
    Ok(build_smime_enveloped(draft, &envelope(&content, &recipients)?))
}

/// The DER signed data of `identity` over `entity`, with SHA-256, carrying its chain: a
/// detached signature, or one that carries `entity` too.
pub(crate) fn sign(entity: &[u8], identity: &Identity, carried: bool) -> Result<Vec<u8>> {
    let signer = rsa::pkcs1v15::SigningKey::<Sha256>::new(identity.rsa_key()?);
    let digest = Sha256::digest(entity);
    let content = EncapsulatedContentInfo {
        econtent_type: ID_DATA,
        econtent: carried.then(|| Any::new(Tag::OctetString, entity)).transpose()?,
    };
    let sha256 = AlgorithmIdentifierOwned {
        oid: ID_SHA_256,
        parameters: None,
    };
    let sid = SignerIdentifier::IssuerAndSerialNumber(issuer_and_serial(identity.certificate()));
    let detached = (!carried).then_some(digest.as_slice());
    let mut signer_info = SignerInfoBuilder::new(&signer, sid, sha256.clone(), &content, detached)?;
    signer_info.add_signed_attribute(create_signing_time_attribute()?)?;
    let mut signed = SignedDataBuilder::new(&content);
    signed.add_digest_algorithm(sha256)?;
    for cert in identity.chain() {
        signed.add_certificate(CertificateChoices::Certificate(cert.0.clone()))?;
    }
    signed.add_signer_info::<_, rsa::pkcs1v15::Signature>(signer_info)?;
    Ok(signed.build()?.to_der()?)
}

/// `content` as DER enveloped data that each of `recipients` can open.
pub(crate) fn envelope(content: &[u8], recipients: &[&Certificate]) -> Result<Vec<u8>> {
    let mut rngs = vec![OsRng; recipients.len()];
    let mut builder = EnvelopedDataBuilder::new(None, content, ContentEncryptionAlgorithm::Aes256Cbc, None)?;
    for (cert, rng) in recipients.iter().zip(&mut rngs) {
        let key = cert
            .rsa_key()
            .ok_or_else(|| Error::Unsupported(format!("the certificate of {} isn't RSA", cert.name())))?;
        let rid = RecipientIdentifier::IssuerAndSerialNumber(issuer_and_serial(cert));
        builder.add_recipient_info(KeyTransRecipientInfoBuilder::new(
            rid,
            KeyEncryptionInfo::Rsa(key),
            rng,
        )?)?;
    }
    let enveloped = builder.build_with_rng(&mut OsRng)?;
    let info = ContentInfo {
        content_type: ID_ENVELOPED_DATA,
        content: Any::encode_from(&enveloped)?,
    };
    Ok(info.to_der()?)
}

fn issuer_and_serial(cert: &Certificate) -> IssuerAndSerialNumber {
    let tbs = &cert.0.tbs_certificate;
    IssuerAndSerialNumber {
        issuer: tbs.issuer.clone(),
        serial_number: tbs.serial_number.clone(),
    }
}
