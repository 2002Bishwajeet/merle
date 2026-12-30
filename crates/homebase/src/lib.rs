//! Signing in to a Homebase identity, for what its mailbox needs: the address, an app password made for this
//! device, and every OpenPGP keyring the mailbox has had.
//!
//! [`SignIn`] sends the owner's browser to the identity and comes back with a [`Login`], which the caller
//! keeps as a secret. [`Login::mailbox`] and [`Login::make_app_password`] do the rest. Every call blocks.
//!
//! Merle only reads what email setup made. It never makes a mailbox or a key, nor switches encryption on or
//! off: the Homebase app does.

mod crypto;
mod drive;
mod login;
mod mailbox;
mod sign_in;
#[cfg(test)]
mod tests;

pub use login::Login;
pub use mailbox::{AppPassword, Keyring, Mailbox, Mode};
pub use sign_in::SignIn;

/// What went wrong. The messages are owned strings, so the enum crosses FFI unchanged (ADR-0005), and none
/// repeats what the identity said, which can hold a part of the login.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("not a Homebase identity, which is a domain such as frodo.example.com")]
    NotAnIdentity,
    /// The browser didn't come back from the sign-in, or the app cancelled it.
    #[error(transparent)]
    SignIn(#[from] engine::oauth::Unfinished),
    /// The browser came back without the owner's consent. An identity without the email drive can't register
    /// Merle, and all that its page then lets the owner do is cancel, so the two look the same from here.
    #[error("the sign-in was declined in the browser, or email isn't set up on this identity")]
    Declined,
    #[error("the identity can't be reached: {0}")]
    Network(String),
    #[error("the identity answered {status} when asked to {what}")]
    Refused { what: String, status: u16 },
    /// The identity takes this login no more, or it opens the private email drive no more.
    #[error("the identity needs a new sign-in")]
    SignInAgain,
    #[error("email isn't set up on this identity")]
    EmailNotSetUp,
    #[error("the identity's answer makes no sense: {0}")]
    Protocol(String),
    #[error("the new app password couldn't be recorded on the identity, so it was revoked: {cause}")]
    PasswordRevoked { cause: String },
    /// It works, and the Homebase app doesn't list it.
    #[error("the new app password couldn't be recorded on the identity ({cause}), nor revoked ({revoking})")]
    PasswordNotRevoked { cause: String, revoking: String },
}

pub type Result<T> = std::result::Result<T, Error>;

fn protocol(what: &str) -> Error {
    Error::Protocol(what.to_owned())
}
