//! The identity's email drive: the keys that open its files, and a file's own key. A file's content is
//! encrypted (AES-128-CBC, Homebase's format) with the key in its header, which comes locked in one of three
//! ways.
//!
//! Ported from Homebase Filesync (AGPL-3.0), `crates/hbsync-homebase/src/drive/sealed.rs` and `drive/mod.rs`,
//! with odin-core's test vectors.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use uuid::{Uuid, uuid};
use zeroize::Zeroizing;

use crate::crypto::{Key, WriteOnlyKey, aes_cbc_decrypt, aes_cbc_encrypt, decode, key_of, random, zk_unlock};
use crate::{Error, Login, Result, protocol};

/// The Email app's drive (odin-core `EmailApp.EmailDrive`), its alias and its type.
pub(crate) const EMAIL_DRIVE: Uuid = uuid!("92bbcad8-3558-417b-9376-9976c086a674");
pub(crate) const EMAIL_DRIVE_TYPE: Uuid = uuid!("37e3480a-4cd7-4a41-a421-ed49866bf07e");

/// What opens and locks the keys of the email drive's files.
pub(crate) enum DriveKeys {
    /// A drive from before private ones, whose keys the server hands over under the login's shared secret.
    Shared(Key),
    /// A private drive, which the server can't open.
    Private {
        drive: Key,
        write_only: Option<WriteOnlyKey>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecurityContext {
    permission_context: PermissionContext,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionContext {
    permission_groups: Vec<PermissionGroup>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionGroup {
    drive_grants: Option<Vec<DriveGrant>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveGrant {
    permissioned_drive: PermissionedDrive,
    #[serde(default)]
    is_zero_knowledge: bool,
    zk_app_key_encrypted_storage_key: Option<String>,
    zk_storage_key_encrypted_write_only_private_key: Option<String>,
}

#[derive(Deserialize)]
struct PermissionedDrive {
    drive: TargetDrive,
}

#[derive(Deserialize)]
struct TargetDrive {
    alias: Uuid,
}

impl Login {
    /// The keys of the email drive, as Merle's grant on it holds them for this login.
    pub(crate) fn drive_keys(&self) -> Result<DriveKeys> {
        let context: SecurityContext = self.get("/api/v2/auth/context", "show its email drive")?;
        let groups = context.permission_context.permission_groups;
        let grant = groups
            .into_iter()
            .flat_map(|group| group.drive_grants.unwrap_or_default())
            .find(|grant| grant.permissioned_drive.drive.alias == EMAIL_DRIVE)
            .ok_or(Error::EmailNotSetUp)?;
        match grant.zk_app_key_encrypted_storage_key {
            Some(locked) => {
                let drive = key_of(&zk_unlock(&self.app_key, &locked)?)?;
                let write_only = grant.zk_storage_key_encrypted_write_only_private_key;
                let write_only = write_only
                    .map(|locked| WriteOnlyKey::from_pkcs8(&zk_unlock(&drive, &locked)?))
                    .transpose()?;
                Ok(DriveKeys::Private { drive, write_only })
            }
            // The owner's browser fills the app's copy in at a sign-in.
            None if grant.is_zero_knowledge => Err(Error::SignInAgain),
            None => Ok(DriveKeys::Shared(self.shared_secret.clone())),
        }
    }
}

/// A file's key header, locked.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LockedHeader {
    encryption_version: u8,
    #[serde(rename = "type")]
    kind: String,
    iv: String,
    encrypted_aes_key: String,
}

/// A file's key, and the IV its content is encrypted with.
#[derive(PartialEq, Eq)]
pub(crate) struct KeyHeader {
    iv: [u8; 16],
    key: Key,
}

impl fmt::Debug for KeyHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyHeader(..)")
    }
}

impl DriveKeys {
    pub(crate) fn open(&self, header: &LockedHeader) -> Result<KeyHeader> {
        let locked = decode(&header.encrypted_aes_key)?;
        let iv = decode(&header.iv)?;
        match (header.kind.as_str(), self) {
            ("aes", DriveKeys::Shared(key)) | ("zkDrive", DriveKeys::Private { drive: key, .. }) => {
                KeyHeader::joined(&aes_cbc_decrypt(key, &iv, &locked)?)
            }
            (
                "sealed",
                DriveKeys::Private {
                    write_only: Some(key),
                    ..
                },
            ) => {
                let opened = KeyHeader::joined(&key.unseal(&locked)?)?;
                // The server can't check the IV that was sealed: one that differs would show other people
                // another content than this device.
                (opened.iv[..] == iv)
                    .then_some(opened)
                    .ok_or_else(|| protocol("a sealed key with another IV than its header's"))
            }
            // The drive was made private after its keys were read, or the write-only key isn't filled in.
            ("zkDrive" | "sealed", _) => Err(Error::SignInAgain),
            _ => Err(protocol("a file locked in a way Merle doesn't know")),
        }
    }

    /// Locks the key of a file to upload with `transfer_iv`.
    pub(crate) fn lock(&self, header: &KeyHeader, transfer_iv: &[u8; 16]) -> LockedHeader {
        let (kind, key, iv) = match self {
            DriveKeys::Shared(key) => ("aes", key, transfer_iv),
            DriveKeys::Private { drive, .. } => ("zkDrive", drive, &header.iv),
        };
        LockedHeader {
            encryption_version: 1,
            kind: kind.to_owned(),
            iv: STANDARD.encode(iv),
            encrypted_aes_key: STANDARD.encode(aes_cbc_encrypt(key, iv, &header.join()[..])),
        }
    }
}

impl KeyHeader {
    pub(crate) fn random() -> Result<KeyHeader> {
        Ok(KeyHeader {
            iv: random()?,
            key: Zeroizing::new(random()?),
        })
    }

    /// The IV, then the key: what is locked of it.
    fn join(&self) -> Zeroizing<[u8; 32]> {
        let mut joined = Zeroizing::new([0; 32]);
        joined[..16].copy_from_slice(&self.iv);
        joined[16..].copy_from_slice(&self.key[..]);
        joined
    }

    fn joined(plain: &[u8]) -> Result<KeyHeader> {
        let (iv, key) = plain
            .split_first_chunk()
            .ok_or_else(|| protocol("a file's key that is too short"))?;
        Ok(KeyHeader {
            iv: *iv,
            key: key_of(key)?,
        })
    }

    pub(crate) fn encrypt(&self, content: &[u8]) -> String {
        STANDARD.encode(aes_cbc_encrypt(&self.key, &self.iv, content))
    }

    pub(crate) fn decrypt(&self, content: &str) -> Result<Zeroizing<Vec<u8>>> {
        aes_cbc_decrypt(&self.key, &self.iv, &decode(content)?)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::crypto::sealing;

    /// The write-only key of odin-core's vectors (PKCS#8).
    pub(crate) const WRITE_ONLY_KEY: &str = "MIG2AgEAMBAGByqGSM49AgEGBSuBBAAiBIGeMIGbAgEBBDCZAel29rv0BgBwa7LGp4+tmSi5g4LlRzkW9/ZLQNgeVdrB44imUOGeaKmn1eiPZsShZANiAATKPHfd0ojszgjchR06XVN2p/iaosbJedgQGD86jcH39CM7EjWiXa6wVTW3cWGdDXwWQYx4NHDg8lIWULARJhvn02W1/eoTtDkhdpQrY6KmVbxpY/ehNZlDlhlh3MntF40=";

    impl KeyHeader {
        /// The header of a file that another identity left on the drive.
        pub(crate) fn seal(&self, to: &WriteOnlyKey) -> LockedHeader {
            let sealed = sealing::seal(&to.public(), &self.join()[..]);
            header("sealed", &STANDARD.encode(self.iv), &STANDARD.encode(sealed))
        }
    }

    fn header(kind: &str, iv: &str, encrypted_aes_key: &str) -> LockedHeader {
        LockedHeader {
            encryption_version: 1,
            kind: kind.into(),
            iv: iv.into(),
            encrypted_aes_key: encrypted_aes_key.into(),
        }
    }

    /// odin-core's vector (`ClientLockedKeyHeaderVectorTests`, js-lib `SecurityHelpers.test.ts`).
    #[test]
    fn a_key_header_locks_with_the_drive_key_as_odin_core_does() {
        let counting = |from: u128| (0x0001_0203_0405_0607_0809_0a0b_0c0d_0e0f + from).to_be_bytes();
        let file = KeyHeader {
            iv: counting(0x1010_1010_1010_1010_1010_1010_1010_1010),
            key: Zeroizing::new(counting(0x2020_2020_2020_2020_2020_2020_2020_2020)),
        };
        let keys = DriveKeys::Private {
            drive: Zeroizing::new(counting(0)),
            write_only: None,
        };
        let locked = keys.lock(&file, &[7; 16]);
        assert_eq!(
            (
                locked.kind.as_str(),
                locked.iv.as_str(),
                locked.encrypted_aes_key.as_str()
            ),
            (
                "zkDrive",
                "EBESExQVFhcYGRobHB0eHw==",
                "xqE7N4ePW4JvT4FiocjYeQeFPxlO+hclYcV072RPhmMJbAd9FxFTFUuXv4ql/85L"
            )
        );
        assert_eq!(keys.open(&locked), Ok(file));
    }

    /// odin-core's vector (`ClientLockedKeyHeaderVectorTests`).
    #[test]
    fn a_sealed_key_header_opens_with_the_write_only_key_as_odin_core_does() {
        let sealed = "ARRSmXQEgEhVDqJf8V4wR/vfRnjuBiMDCgpqQ0EvwP8Sbhg/htjK6DPN0tPu9kf4VKIvY0JpI7ekZehCr+RJr6buacGObBkW+4KXwPFn4aNzze/w+3mTcGuj+8oKsvICcbFc5rPogLwn6Oz/OQuWmSn3xtY70ljeN7b6eV3wkBqmS0sKbr1o/iBvA+hgSlg/4KiDGsTq2pxlrCRLPvr2Vxjk";
        let iv = "EBESExQVFhcYGRobHB0eHw==";
        let private = |write_only| DriveKeys::Private {
            drive: Key::default(),
            write_only,
        };
        let keys = private(Some(
            WriteOnlyKey::from_pkcs8(&decode(WRITE_ONLY_KEY).unwrap()).unwrap(),
        ));
        let opened = keys.open(&header("sealed", iv, sealed)).unwrap();
        assert_eq!(
            [STANDARD.encode(opened.iv), STANDARD.encode(opened.key)],
            [iv, "ICEiIyQlJicoKSorLC0uLw=="]
        );

        let mut damaged = decode(sealed).unwrap();
        *damaged.last_mut().unwrap() ^= 1;
        let other_iv = STANDARD.encode([7; 16]);
        for refused in [
            header("sealed", iv, &STANDARD.encode(damaged)),
            header("sealed", &other_iv, sealed),
        ] {
            assert!(matches!(keys.open(&refused), Err(Error::Protocol(_))));
        }
        for (without, kind) in [
            (private(None), "sealed"),
            (DriveKeys::Shared(Key::default()), "sealed"),
            (DriveKeys::Shared(Key::default()), "zkDrive"),
        ] {
            assert_eq!(without.open(&header(kind, iv, sealed)), Err(Error::SignInAgain));
        }
    }
}
