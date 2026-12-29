// Modified by Merle: new file, what Merle asks of the programs GPUI starts (third_party/README.md, #848).
use std::{
    io,
    process::{Command, ExitStatus},
    sync::OnceLock,
};

static PREPARE: OnceLock<fn(&mut Command)> = OnceLock::new();

/// Has `prepare` change every command this crate starts to open a link or a file, before it starts.
/// The first call wins. The desktop portal's programs aren't ours to start, so it doesn't see them.
pub fn before_launch(prepare: fn(&mut Command)) {
    let _ = PREPARE.set(prepare);
}

pub(crate) fn prepare(command: &mut Command) {
    if let Some(prepare) = PREPARE.get() {
        prepare(command);
    }
}

/// Runs `command` without holding a thread while it runs: some desktops' `xdg-open` stays until the
/// program that shows the file is closed, and the background executor has few threads.
pub(crate) async fn status(command: Command) -> io::Result<ExitStatus> {
    smol::process::Command::from(command).spawn()?.status().await
}

/// Opens `target` with the first of the desktop's launchers that succeeds. Returns whether one
/// did.
#[cfg(any(feature = "wayland", feature = "x11"))]
pub(crate) async fn run_open_commands(
    target: &std::ffi::OsStr,
    activation_token: Option<&str>,
    environment: &gpui::GraphicalEnvironment,
) -> bool {
    for mut command in open::commands(target) {
        environment.apply_to(&mut command);
        if let Some(token) = activation_token {
            command.env("XDG_ACTIVATION_TOKEN", token);
        }
        prepare(&mut command);
        let program = format!("{:?}", command.get_program());
        match status(command).await {
            Ok(status) if status.success() => return true,
            Ok(status) => log::error!("Command {} exited with status: {}", program, status),
            Err(error) => log::error!("Failed to open with {}: {}", program, error),
        }
    }
    false
}

#[cfg(all(test, any(feature = "wayland", feature = "x11")))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt as _, path::PathBuf};

    use super::*;

    fn launchers() -> PathBuf {
        std::env::temp_dir().join(format!("merle-launch-{}", std::process::id()))
    }

    #[test]
    fn every_launcher_tried_gets_the_token_and_the_preparation() {
        let directory = launchers();
        fs::create_dir_all(&directory).unwrap();
        for (name, status) in [("xdg-open", 1), ("gio", 0)] {
            let script = directory.join(name);
            let body = format!(
                "#!/bin/sh\necho \"{name} $XDG_ACTIVATION_TOKEN $PREPARED\" >> \"${{0%/*}}/log\"\nexit {status}\n"
            );
            fs::write(&script, body).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        before_launch(|command| {
            command.env("PATH", launchers()).env("PREPARED", "prepared");
        });

        let opened = smol::block_on(run_open_commands(
            "https://example.org".as_ref(),
            Some("token"),
            &gpui::GraphicalEnvironment::default(),
        ));

        let log = fs::read_to_string(directory.join("log")).unwrap();
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!((opened, log.as_str()), (true, "xdg-open token prepared\ngio token prepared\n"));
    }

    #[test]
    fn waiting_for_a_program_holds_no_thread() {
        let mut command = Command::new("sleep");
        command.arg("0.5");

        smol::block_on(async {
            let mut running = std::pin::pin!(status(command));
            assert!(smol::future::poll_once(&mut running).await.is_none());
            assert!(running.await.unwrap().success());
        });
    }
}
