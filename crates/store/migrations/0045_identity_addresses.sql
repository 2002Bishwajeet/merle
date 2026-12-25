-- An account sends from each address as one identity. Of an address kept twice the default stays,
-- else the first.
DELETE FROM identities WHERE EXISTS (
    SELECT 1 FROM identities kept
    WHERE kept.account_id = identities.account_id
      AND lower(kept.email) = lower(identities.email)
      AND (kept.is_default > identities.is_default
           OR (kept.is_default = identities.is_default AND kept.position < identities.position))
);

CREATE UNIQUE INDEX identities_by_address ON identities (account_id, lower(email));
