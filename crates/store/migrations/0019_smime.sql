-- S/MIME (#161). The user's own certificates: the PKCS#8 private key and the DER certificate
-- chain laid end to end, the key's own certificate first, by the SHA-256 fingerprint of that
-- certificate. The store is encrypted, so the key is kept without the PKCS#12 password.
CREATE TABLE smime_identities (
    fingerprint TEXT PRIMARY KEY,
    key BLOB NOT NULL,
    chain BLOB NOT NULL
) WITHOUT ROWID;

-- Correspondents' certificates, one per address (lower-cased), collected from their signed mail,
-- with the Unix time the certificate is valid from: only a newer certificate replaces one.
CREATE TABLE smime_certificates (
    address TEXT PRIMARY KEY,
    certificate BLOB NOT NULL,
    not_before INTEGER NOT NULL
) WITHOUT ROWID;
