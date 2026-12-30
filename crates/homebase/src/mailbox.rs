//! What email setup made on an identity: the mailbox, its keyrings on the email drive, and app passwords. The
//! files are those of odin-core's `EmailDriveFileTypes`.
//!
//! The query and the upload are ported from Homebase Filesync (AGPL-3.0),
//! `crates/hbsync-homebase/src/drive/wire.rs`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use engine::Secret;
use engine::oauth::url_encode;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::crypto::{aes_cbc_encrypt, random};
use crate::drive::{DriveKeys, EMAIL_DRIVE, KeyHeader, LockedHeader};
use crate::login::{json, parse};
use crate::{Error, Login, Result, protocol};

const APP_PASSWORDS: &str = "/api/v2/mail/app-passwords";

/// The files on the email drive: a keyring, which of them is current, and an app password's record.
const KEYRING: u32 = 7301;
const CURRENT_KEYRING: u32 = 7302;
const APP_PASSWORD: u32 = 7304;

/// How many files a page of the drive's list holds, and how many pages end it.
const PAGE: usize = 100;
const MAX_PAGES: usize = 100;

/// The mailbox of an identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailbox {
    /// Its primary address.
    pub address: String,
    pub mode: Mode,
    /// Every one it has had, oldest first: mail that an older one received opens with that one only.
    pub keyrings: Vec<Keyring>,
}

/// Whether the mail server encrypts what arrives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Encrypted,
    Standard,
}

/// An OpenPGP keyring of the mailbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyring {
    /// In hexadecimal.
    pub fingerprint: String,
    /// The private key with its certificate, armoured.
    pub secret_key: Secret,
    /// The one that an encrypted mailbox encrypts to.
    pub is_current: bool,
}

/// A password for IMAP and SMTP that belongs to this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPassword {
    /// What the mail server knows it by.
    pub id: String,
    /// What the Homebase app lists it as.
    pub label: String,
    pub secret: Secret,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    tenant_mail_enabled: bool,
    /// The email drive is there, and Merle may read and write it.
    drive_provisioned: bool,
    mailbox_provisioned: bool,
    primary_email_address: Option<String>,
    mode: Mode,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    search_results: Vec<File>,
    has_more_rows: bool,
    cursor_state: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    file_metadata: Metadata,
    shared_secret_encrypted_key_header: LockedHeader,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    app_data: AppData,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppData {
    file_type: u32,
    unique_id: Uuid,
    content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyringFile {
    #[serde(deserialize_with = "secret")]
    secret_key_armored: Secret,
    fingerprint_hex: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurrentKeyringFile {
    key_file_unique_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Issued {
    id: String,
    #[serde(deserialize_with = "secret")]
    secret: Secret,
    /// Unix time in milliseconds.
    created_at: i64,
}

/// What the Homebase app lists an app password by, shows it from, and revokes it with.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppPasswordFile<'a> {
    id: &'a str,
    label: &'a str,
    secret: &'a str,
    email_address: &'a str,
    created_utc: i64,
}

fn secret<'de, D: Deserializer<'de>>(json: D) -> std::result::Result<Secret, D::Error> {
    String::deserialize(json).map(Secret::from)
}

impl Login {
    /// The identity's mailbox. [`Error::EmailNotSetUp`] when it has none, or no email drive.
    pub fn mailbox(&self) -> Result<Mailbox> {
        let status: Status = self.get("/api/v2/mail/status", "show its mailbox")?;
        let is_set_up = status.tenant_mail_enabled && status.drive_provisioned && status.mailbox_provisioned;
        let address = status
            .primary_email_address
            .filter(|address| is_set_up && !address.is_empty())
            .ok_or(Error::EmailNotSetUp)?;
        let keys = self.drive_keys()?;
        let (mut keyrings, mut current) = (Vec::new(), None);
        for file in self.key_files()? {
            let AppData {
                file_type,
                unique_id,
                content,
            } = file.file_metadata.app_data;
            let content = keys
                .open(&file.shared_secret_encrypted_key_header)?
                .decrypt(&content)?;
            if file_type == CURRENT_KEYRING {
                current = Some(parse::<CurrentKeyringFile>(&content)?.key_file_unique_id);
            } else {
                keyrings.push((unique_id, parse::<KeyringFile>(&content)?));
            }
        }
        let keyrings = keyrings.into_iter().map(|(id, file)| Keyring {
            fingerprint: file.fingerprint_hex,
            secret_key: file.secret_key_armored,
            is_current: Some(id) == current,
        });
        Ok(Mailbox {
            address,
            mode: status.mode,
            keyrings: keyrings.collect(),
        })
    }

    /// The email drive's keyrings and the file that says which is current.
    fn key_files(&self) -> Result<Vec<File>> {
        let (mut files, mut cursor) = (Vec::new(), None);
        for _ in 0..MAX_PAGES {
            let query = json!({
                "queryParams": { "fileType": [KEYRING, CURRENT_KEYRING], "fileState": ["active"] },
                "resultOptionsRequest": {
                    "maxRecords": PAGE,
                    "resultShape": "full",
                    "sorting": "createdDate",
                    "ordering": "oldestFirst",
                    "cursorState": cursor,
                },
            });
            let path = format!("/api/v2/drives/{EMAIL_DRIVE}/files/query-batch");
            let page: Page = self.post(&path, &query, "list its mail keys")?;
            files.extend(page.search_results);
            if !page.has_more_rows {
                return Ok(files);
            }
            cursor = page.cursor_state;
        }
        Err(protocol("a list of mail keys without an end"))
    }

    /// Makes a password for `address` that is named after `device`, and records it on the email drive, where
    /// the Homebase app lists it. One that can't be recorded is revoked: nobody could find it to revoke it
    /// later.
    pub fn make_app_password(&self, address: &str, device: &str) -> Result<AppPassword> {
        // First, so that a login that can't write to the drive makes no password.
        let keys = self.drive_keys()?;
        let label = format!("Merle on {device}");
        let request = json!({ "primaryEmailAddress": address, "label": label });
        let issued: Issued = self.post(APP_PASSWORDS, &request, "make an app password")?;
        let record = AppPasswordFile {
            id: &issued.id,
            label: &label,
            secret: issued.secret.expose(),
            email_address: address,
            created_utc: issued.created_at,
        };
        if let Err(cause) = self.record(&keys, &record) {
            let cause = cause.to_string();
            return Err(match self.revoke_app_password(&issued.id) {
                Ok(()) => Error::PasswordRevoked { cause },
                Err(error) => Error::PasswordNotRevoked {
                    cause,
                    revoking: error.to_string(),
                },
            });
        }
        Ok(AppPassword {
            id: issued.id,
            label,
            secret: issued.secret,
        })
    }

    /// Takes the app password with this `id` off the mail server, which then refuses it. One that isn't there
    /// is fine.
    pub fn revoke_app_password(&self, id: &str) -> Result<()> {
        let path = format!("{APP_PASSWORDS}/{}", url_encode(id));
        self.delete(&path, "revoke the app password")
    }

    fn record(&self, keys: &DriveKeys, record: &AppPasswordFile) -> Result<()> {
        let (file, transfer_iv) = (KeyHeader::random()?, random()?);
        let content = Zeroizing::new(json(record)?);
        let descriptor = json!({
            "encryptedKeyHeader": keys.lock(&file, &transfer_iv),
            "fileMetadata": {
                "isEncrypted": true,
                "allowDistribution": false,
                "accessControlList": { "requiredSecurityGroup": "owner" },
                "appData": {
                    "uniqueId": Uuid::new_v4(),
                    "fileType": APP_PASSWORD,
                    "content": file.encrypt(&content),
                },
            },
        });
        let metadata = aes_cbc_encrypt(&self.shared_secret, &transfer_iv, &json(&descriptor)?);
        let instructions = json!({
            "transferIv": STANDARD.encode(transfer_iv),
            "manifest": { "payloadDescriptors": [] },
        });
        let path = format!("/api/v2/drives/{EMAIL_DRIVE}/files");
        self.create(&path, &json(&instructions)?, &metadata, "record the app password")
    }
}
