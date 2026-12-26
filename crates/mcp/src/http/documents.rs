//! Where the documents come from that OAuth clients describe themselves with (docs/SECURITY-SERVER.md, AUTH-6 and
//! OUT-3).

use std::sync::Arc;
use std::time::Duration;

use hyper::StatusCode;
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;

const TIME: Duration = Duration::from_secs(5);
const LONGEST: u64 = 64 << 10;

type Read = dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync;

/// Reads the document at an address that a stranger chose, from public addresses only.
#[derive(Clone)]
pub struct Documents(Arc<Read>);

impl Default for Documents {
    fn default() -> Documents {
        Documents::with(engine::public::agent(config(), false))
    }
}

fn config() -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(TIME))
}

impl Documents {
    fn with(agent: ureq::Agent) -> Documents {
        Documents(Arc::new(move |address| {
            let answer = agent.get(address).header("accept", "application/json").call();
            let mut answer = answer.ok().filter(|answer| answer.status() == StatusCode::OK)?;
            answer.body_mut().with_config().limit(LONGEST).read_to_vec().ok()
        }))
    }

    /// Reads from this machine too, whatever its certificate.
    #[cfg(feature = "testing")]
    pub fn from_this_machine_too() -> Documents {
        let any = ureq::tls::TlsConfig::builder().disable_verification(true).build();
        Documents::with(engine::public::agent(config().tls_config(any), true))
    }

    /// Those that `read` gives for an address.
    #[cfg(feature = "testing")]
    pub fn given_by(read: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static) -> Documents {
        Documents(Arc::new(read))
    }

    pub(super) async fn read(&self, address: &str) -> Option<Vec<u8>> {
        let (read, address) = (self.clone(), address.to_owned());
        let read = tokio::task::spawn_blocking(move || (read.0)(&address));
        read.await.ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn a_document_is_not_asked_of_this_machine() {
        let private = TcpListener::bind("127.0.0.1:0").unwrap();
        private.set_nonblocking(true).unwrap();
        let port = private.local_addr().unwrap().port();
        for scheme in ["http", "https"] {
            let address = format!("{scheme}://127.0.0.1:{port}/client.json");
            assert_eq!(Documents::default().read(&address).await, None);
        }
        assert!(private.accept().is_err(), "nothing connected");
    }
}
