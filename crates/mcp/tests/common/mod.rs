#![allow(dead_code)] // guard: each test binary uses a different subset of these helpers

use engine::Connect;
use mail_mcp::{HttpEndpoint, MailServer, Times};
use mail_store::{Key, TokenKey};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use serde_json::Value;

pub type Client = RunningService<RoleClient, ()>;

pub async fn connect<C: Connect>(server: MailServer<C>) -> Client {
    connect_as(server, ()).await
}

/// Whether these tests are the ones of over_http.rs, which runs the other files' tests over HTTP.
pub fn over_http() -> bool {
    module_path!().starts_with("over_http::")
}

/// The scopes that open every tool a token can.
pub fn all_scopes() -> Vec<&'static str> {
    let changes = engine::AgentTool::ALL.iter().map(|tool| tool.key());
    ["read", "draft", "undo_action"]
        .into_iter()
        .chain(changes)
        .collect()
}
pub fn token_key() -> TokenKey {
    TokenKey::new(Key::from_bytes([0x24; 32]))
}

/// The address of `server` over HTTP, from now on.
pub async fn listen<C: Connect>(server: MailServer<C>) -> std::net::SocketAddr {
    listen_with(server, Times::default()).await
}

/// As [`listen`], waiting as long as `times` say.
pub async fn listen_with<C: Connect>(server: MailServer<C>, times: Times) -> std::net::SocketAddr {
    let endpoint = HttpEndpoint::on_a_free_port(server, token_key(), times)
        .await
        .unwrap();
    let address = endpoint.address().unwrap();
    tokio::spawn(endpoint.serve(std::future::pending()));
    address
}

/// `client` with `token` at the endpoint at `address`.
pub async fn join<H: ClientHandler>(
    address: std::net::SocketAddr,
    token: &str,
    client: H,
) -> RunningService<RoleClient, H> {
    fixture::give_reqwest_tls();
    let config =
        StreamableHttpClientTransportConfig::with_uri(format!("http://{address}/mcp")).auth_header(token);
    let transport = StreamableHttpClientTransport::from_config(config);
    client.serve(transport).await.unwrap()
}

/// A client that tells the server it is `client` when it connects. Over HTTP each name has a token of its own.
pub async fn connect_as<C: Connect, H: ClientHandler>(
    server: MailServer<C>,
    client: H,
) -> RunningService<RoleClient, H> {
    if over_http() {
        let name = client.get_info().client_info.name;
        let give = |store: &mut mail_store::Store| store.give_local_token(&name, &all_scopes(), &token_key());
        let token = server.with_store(give).unwrap();
        return join(listen(server).await, &token, client).await;
    }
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

/// Whether agents can't send here, whatever the user allows, as over HTTP with no page to approve on. The sends of
/// remote/approval.rs have one.
pub fn sending_is_off() -> bool {
    over_http()
}

/// The tools that write mail, where agents can use them.
pub fn writing_tools() -> Vec<&'static str> {
    let sends = (!sending_is_off()).then_some("send_email");
    ["create_draft"].into_iter().chain(sends).collect()
}

pub fn text(result: &CallToolResult) -> &str {
    &result.content[0].as_text().unwrap().text
}

pub fn failed(result: &CallToolResult) -> bool {
    result.is_error == Some(true)
}

pub fn unfenced(result: &CallToolResult) -> Value {
    let text = text(result);
    let start = text.find('\n').unwrap() + 1;
    let end = text.rfind('\n').unwrap();
    serde_json::from_str(&text[start..end]).unwrap()
}
