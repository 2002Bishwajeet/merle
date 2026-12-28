use engine::autoconfig::Net;

/// Answers nothing, to autoconfig and key lookups: for tests and scratch profiles, which must not
/// reach the network.
pub struct Offline;

impl Net for Offline {
    fn get(&self, _: &str) -> Option<String> {
        None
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
