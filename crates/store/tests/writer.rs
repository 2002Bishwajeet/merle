use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use mail_store::{DATABASE, Error, Holder, SyncLock};
use tempfile::TempDir;

const DATABASE_VARIABLE: &str = "SYNC_LOCK_TEST_DATABASE";
const HELD: &str = "lock held";

fn database(dir: &TempDir) -> PathBuf {
    dir.path().join(DATABASE)
}

#[test]
fn a_second_writer_is_told_who_holds_the_store() {
    let dir = TempDir::new().unwrap();
    let _server = SyncLock::take(&database(&dir), Holder::Server).unwrap();
    assert_eq!(
        SyncLock::take(&database(&dir), Holder::App).err(),
        Some(Error::InUse {
            holder: Holder::Server,
            pid: std::process::id()
        })
    );
}

#[test]
fn a_dropped_lock_can_be_taken_again() {
    let dir = TempDir::new().unwrap();
    drop(SyncLock::take(&database(&dir), Holder::App).unwrap());
    assert!(SyncLock::take(&database(&dir), Holder::Server).is_ok());
}

#[test]
fn the_lock_file_names_its_holder() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("mail.db.lock");
    std::fs::write(&file, "server 4294967295\n").unwrap();
    let _app = SyncLock::take(&database(&dir), Holder::App).unwrap();
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        format!("app {}\n", std::process::id())
    );
}

#[test]
fn a_lock_file_that_names_no_holder_is_still_an_error() {
    let dir = TempDir::new().unwrap();
    let _app = SyncLock::take(&database(&dir), Holder::App).unwrap();
    std::fs::write(dir.path().join("mail.db.lock"), "").ok();
    assert!(SyncLock::take(&database(&dir), Holder::App).is_err());
}

/// Run by [`holding`] in a process of its own, where it holds the lock until it is killed.
#[test]
fn hold_the_lock_until_killed() {
    let Some(database) = std::env::var_os(DATABASE_VARIABLE) else {
        return;
    };
    let _lock = SyncLock::take(Path::new(&database), Holder::Server).unwrap();
    println!("{HELD}");
    loop {
        std::thread::park();
    }
}

/// A process that holds the lock on `database`.
fn holding(database: &Path) -> Child {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "hold_the_lock_until_killed",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(DATABASE_VARIABLE, database)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let held = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .any(|line| line.unwrap().contains(HELD));
    assert!(held, "the child ended without the lock");
    child
}

#[test]
fn a_killed_holder_leaves_no_stale_lock() {
    let dir = TempDir::new().unwrap();
    let mut child = holding(&database(&dir));
    let refused = SyncLock::take(&database(&dir), Holder::App).err();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(
        (refused, SyncLock::take(&database(&dir), Holder::App).is_ok()),
        (
            Some(Error::InUse {
                holder: Holder::Server,
                pid: child.id()
            }),
            true
        )
    );
}
