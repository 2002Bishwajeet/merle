use std::process::Command;

#[test]
fn the_app_prints_its_version() {
    let output = Command::new(env!("CARGO_BIN_EXE_merle"))
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(
        (output.status.success(), String::from_utf8_lossy(&output.stdout)),
        (true, concat!("merle ", env!("CARGO_PKG_VERSION"), "\n").into())
    );
}
