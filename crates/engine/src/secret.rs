use std::fmt;

use zeroize::{ZeroizeOnDrop, Zeroizing};

/// A password or token, wiped from memory when dropped. `Debug` never prints it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl ZeroizeOnDrop for Secret {}

impl From<String> for Secret {
    fn from(secret: String) -> Secret {
        Secret(Zeroizing::new(secret))
    }
}

impl From<&str> for Secret {
    fn from(secret: &str) -> Secret {
        Secret::from(secret.to_owned())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(redacted)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_wiped_on_drop_and_never_shown() {
        fn wiped_on_drop(_: &impl ZeroizeOnDrop) {}
        let secret = Secret::from("hunter2");
        wiped_on_drop(&secret.0);
        wiped_on_drop(&secret);
        assert_eq!(
            (secret.expose(), format!("{secret:?}").as_str()),
            ("hunter2", "Secret(redacted)")
        );
    }
}
