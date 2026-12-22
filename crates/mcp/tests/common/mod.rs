use engine::Connect;
use mail_mcp::MailServer;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use serde_json::Value;

pub type Client = RunningService<RoleClient, ()>;

pub async fn connect<C: Connect>(server: MailServer<C>) -> Client {
    connect_as(server, ()).await
}

/// A client that tells the server it is `client` when it connects.
#[allow(dead_code)] // guard: shared by the test binaries, not all of which name their client
pub async fn connect_as<C: Connect, H: ClientHandler>(
    server: MailServer<C>,
    client: H,
) -> RunningService<RoleClient, H> {
    let (client_io, server_io) = tokio::io::duplex(1 << 20);
    tokio::spawn(async move {
        let (read, write) = tokio::io::split(server_io);
        let running = server.serve(mail_mcp::transport(read, write)).await.unwrap();
        running.waiting().await.unwrap();
    });
    client.serve(client_io).await.unwrap()
}

pub async fn call<H: ClientHandler>(
    client: &RunningService<RoleClient, H>,
    tool: &'static str,
    arguments: Value,
) -> CallToolResult {
    let Value::Object(arguments) = arguments else {
        panic!("arguments must be an object");
    };
    client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap()
}

pub fn text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().unwrap().text
}

pub fn failed(result: &CallToolResult) -> bool {
    result.is_error == Some(true)
}

#[allow(dead_code)] // guard: shared by the test binaries, not all of which read JSON back
pub fn unfenced(result: &CallToolResult) -> Value {
    let text = text(result);
    let start = text.find('\n').unwrap() + 1;
    let end = text.rfind('\n').unwrap();
    serde_json::from_str(&text[start..end]).unwrap()
}
