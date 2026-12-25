use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[test]
fn the_app_prints_its_version() {
    let profile = tempfile::tempdir().unwrap();
    let mut app = Command::new(env!("CARGO_BIN_EXE_merle"))
        .arg("--version")
        .env("RUST_MAIL_HOME", profile.path())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while app.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            app.kill().unwrap();
            app.wait().unwrap();
            panic!("it runs on, as the app does without `--version`");
        }
        sleep(Duration::from_millis(20));
    }
    let output = app.wait_with_output().unwrap();
    assert_eq!(
        (output.status.success(), String::from_utf8_lossy(&output.stdout)),
        (true, concat!("merle ", env!("CARGO_PKG_VERSION"), "\n").into())
    );
}
