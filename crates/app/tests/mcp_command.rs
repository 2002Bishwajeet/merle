//! `app mcp` runs the `rust-mail-mcp` binary beside it.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn mcp_subcommand_runs_the_sibling_binary_with_its_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("rust-mail");
    std::fs::copy(env!("CARGO_BIN_EXE_app"), &app).unwrap();
    let sibling = dir.path().join("rust-mail-mcp");
    std::fs::write(&sibling, "#!/bin/sh\necho \"mcp:$*\"\nexit 3\n").unwrap();
    std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).unwrap();

    let output = Command::new(&app).args(["mcp", "--flag"]).output().unwrap();

    assert_eq!(
        (
            String::from_utf8_lossy(&output.stdout).trim(),
            output.status.code()
        ),
        ("mcp:--flag", Some(3))
    );
}
