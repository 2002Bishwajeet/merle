//! `app mcp` serves the MCP server in the app's own process.

use std::process::Command;

#[test]
fn mcp_subcommand_opens_the_store_and_refuses_when_there_is_none() {
    let home = tempfile::tempdir().unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_app"))
        .arg("mcp")
        .env("RUST_MAIL_HOME", home.path())
        .output()
        .unwrap();

    assert_eq!(
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).contains("there is no mail store")
        ),
        (Some(1), true)
    );
}
