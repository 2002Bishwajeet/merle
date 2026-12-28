//! The built-in MCP server (ADR-0006): agents list, search and read mail from the local store and
//! save drafts, with email content fenced as untrusted and every call logged.

mod attach;
mod attachment;
mod fence;
mod http;
mod run;
mod scope;
mod server;
mod shared;
#[cfg(feature = "testing")]
pub mod testing;

use engine::Connect;
use rmcp::transport::async_rw::AsyncRwTransport;
use rmcp::{RoleServer, ServiceExt};
use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(feature = "fuzzing")]
pub use attachment::read_any;
#[cfg(feature = "fuzzing")]
pub use http::authorize_any;
pub use http::{Documents, HttpEndpoint, Times};
pub use run::{KeyringConnect, run_default};
pub use scope::{DEFAULT_SCOPE, SEND_SCOPE, ScopeError, check_scope};
pub use server::MailServer;

/// The longest message the server reads: a call carrying 20 MB of attachments as base64, with
/// room for its body. rmcp reads at most 16 MiB unless told otherwise.
const MAX_MESSAGE: usize = 32 << 20;

/// `read` and `write` as the server's transport, reading messages of up to [`MAX_MESSAGE`] bytes.
pub fn transport<R, W>(read: R, write: W) -> AsyncRwTransport<RoleServer, R, W>
where
    R: AsyncRead + Send + Unpin,
    W: AsyncWrite + Send + Unpin + 'static,
{
    AsyncRwTransport::new(read, write).with_max_line_length(MAX_MESSAGE)
}

/// Serves `server` over stdin and stdout (`merle-mcp`) until the client disconnects.
pub async fn serve_stdio<C: Connect>(server: MailServer<C>) -> std::io::Result<()> {
    let (stdin, stdout) = rmcp::transport::stdio();
    let running = server
        .serve(transport(stdin, stdout))
        .await
        .map_err(std::io::Error::other)?;
    running.waiting().await.map_err(std::io::Error::other)?;
    Ok(())
}
