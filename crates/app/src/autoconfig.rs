use engine::Secret;
use engine::autoconfig::{Net, Unanswered};
use mail_service::homebase::{AppPassword, Approval, Error, Homebase, Mailbox};

/// Answers nothing, to autoconfig, key lookups and what is asked of Homebase: for tests and scratch
/// profiles, which must not reach the network.
pub struct Offline;

impl Net for Offline {
    fn get(&self, _: &str) -> Result<Option<String>, Unanswered> {
        Err(Unanswered)
    }

    fn mx(&self, _: &str) -> Option<String> {
        None
    }
}

impl mail_pgp::KeyClient for Offline {
    fn get(&self, _: &str) -> mail_pgp::Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

impl Homebase for Offline {
    fn approve(&self, _: &str, _: &str) -> Result<Approval, Error> {
        Err(offline())
    }

    fn mailbox(&self, _: &Secret) -> Result<Mailbox, Error> {
        Err(offline())
    }

    fn make_app_password(&self, _: &Secret, _: &str, _: &str) -> Result<AppPassword, Error> {
        Err(offline())
    }

    fn revoke_app_password(&self, _: &Secret, _: &str) -> Result<(), Error> {
        Err(offline())
    }
}

fn offline() -> Error {
    Error::Network("offline".into())
}
