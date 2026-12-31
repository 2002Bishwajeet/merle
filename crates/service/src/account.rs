//! Changes to an account: who it sends as, and where it signs in.

use engine::{Account, Identities, Identity, Protocol, is_valid_email};
use mail_store::Store;

/// Why a change to an account wasn't kept.
#[derive(Debug, thiserror::Error)]
pub enum NotKept {
    #[error("The account was removed.")]
    Removed,
    #[error("Enter an email address, such as name@example.org.")]
    NoAddress,
    #[error("The account already sends from {0}.")]
    AlreadySends(String),
    #[error("The account no longer sends from {0}.")]
    NoLongerSends(String),
    #[error("An account needs an address to send from.")]
    LastIdentity,
    #[error(transparent)]
    Store(#[from] mail_store::Error),
}

/// What lists call `account`: the name the user gave it, or its address.
pub fn label(account: &Account) -> String {
    let email = || account.identities.default_identity().email;
    account.name.clone().unwrap_or_else(email)
}

/// Has `account` send its mail as `name`, or as its address when `name` is blank. A name only this
/// device saw goes, so the address tells accounts apart that send as the same person.
pub fn rename(account: &mut Account, name: &str) {
    let name = Some(name.trim().to_owned()).filter(|name| !name.is_empty());
    let default = account.identities.default_identity();
    let email = default.email.clone();
    account.identities.replace(&email, Identity { name, ..default });
    account.name = None;
}

/// Makes `identity` one of `account`'s, in the place of the one with the address `replacing` when
/// given.
pub fn save_identity(
    account: &mut Account,
    replacing: Option<&str>,
    identity: Identity,
) -> Result<(), NotKept> {
    let email = identity.email.clone();
    if !is_valid_email(&email) {
        return Err(NotKept::NoAddress);
    }
    let saved = match replacing {
        Some(replaced) => account.identities.replace(replaced, identity),
        None => account.identities.add(identity),
    };
    saved.then_some(()).ok_or(NotKept::AlreadySends(email))
}

/// Makes the identity with the address `email` the one `account` starts new messages with.
pub fn set_default_identity(account: &mut Account, email: &str) -> Result<(), NotKept> {
    let set = account.identities.set_default(email);
    set.then_some(())
        .ok_or_else(|| NotKept::NoLongerSends(email.to_owned()))
}

/// Removes `account`'s identity with the address `email`; its last one stays.
pub fn remove_identity(account: &mut Account, email: &str) -> Result<(), NotKept> {
    let removed = account.identities.remove(email);
    removed.then_some(()).ok_or(NotKept::LastIdentity)
}

/// Gives the default identity the address `email`: `false`, changing nothing, when another has it.
pub fn move_default(identities: &mut Identities, email: String) -> bool {
    let default = identities.default_identity();
    let from = default.email.clone();
    identities.replace(&from, Identity { email, ..default })
}

/// Keeps `account` in the store in the place of `before`, whose id, name and protocol it takes. Added
/// anew under another id, it also takes who `before` sends as, from its own address. Mail that the login
/// of before had on its server is forgotten when `account` signs in elsewhere, as its numbers there mean
/// other messages.
pub fn replace(store: &mut Store, before: &Account, account: &mut Account) -> Result<(), mail_store::Error> {
    if account.id != before.id {
        let email = account.identities.default_identity().email;
        account.identities = before.identities.clone();
        move_default(&mut account.identities, email);
    }
    account.id = before.id;
    account.name = before.name.clone();
    account.protocol = before.protocol;
    let store_mirrors_server = account.protocol == Protocol::Imap;
    if store_mirrors_server && !before.same_login(account) {
        store.forget_server(account.id)?;
    }
    // Another user's maildrop may give new mail the UIDLs of mail downloaded from this one.
    if !store_mirrors_server && before.username != account.username {
        let known = store.downloads(account.id)?;
        let uidls: Vec<_> = known.into_iter().map(|download| download.uidl).collect();
        store.forget_downloads(account.id, &uidls)?;
    }
    store.save_account(account)
}
