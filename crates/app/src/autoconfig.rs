//! The network for `engine::autoconfig`: HTTP(S) with ureq, mail exchangers from the system's
//! DNS resolver.

use std::time::Duration;

use engine::autoconfig::Net;
use hickory_resolver::Resolver;
use hickory_resolver::proto::rr::RData;

const TIMEOUT: Duration = Duration::from_secs(8);
/// Autoconfig documents are a few KiB.
const MAX_DOCUMENT: u64 = 256 * 1024;

pub struct HttpNet {
    /// Refuses plain HTTP, redirects included, so an `https` answer can't come from the network.
    secure: ureq::Agent,
    plain: ureq::Agent,
}

impl HttpNet {
    pub fn new() -> Self {
        let agent = |https_only: bool| {
            ureq::Agent::config_builder()
                .https_only(https_only)
                .timeout_global(Some(TIMEOUT))
                .build()
                .new_agent()
        };
        Self {
            secure: agent(true),
            plain: agent(false),
        }
    }
}

impl Net for HttpNet {
    fn get(&self, url: &str) -> Option<String> {
        let agent = if url.starts_with("https://") {
            &self.secure
        } else {
            &self.plain
        };
        let mut response = agent.get(url).call().ok()?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_DOCUMENT)
            .read_to_string()
            .ok()
    }

    fn mx(&self, domain: &str) -> Option<String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()?;
        runtime.block_on(async {
            let resolver = Resolver::builder_tokio().ok()?.build().ok()?;
            let lookup = tokio::time::timeout(TIMEOUT, resolver.mx_lookup(format!("{domain}.")))
                .await
                .ok()?
                .ok()?;
            lookup
                .answers()
                .iter()
                .filter_map(|record| match &record.data {
                    RData::MX(mx) => Some((mx.preference, mx.exchange.to_utf8())),
                    _ => None,
                })
                .min()
                .map(|(_, exchange)| exchange)
        })
    }
}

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
