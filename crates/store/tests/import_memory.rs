//! An import holds one message at a time, however large the file (#830). `IMPORT_MB=2048` measures a file
//! of that size: `cargo nextest run --release -p mail-store -E 'binary(import_memory)' --no-capture`.
#![cfg(target_os = "linux")]

mod common;

use std::fs::{self, File};
use std::io::{BufWriter, Write as _};
use std::path::Path;
use std::sync::atomic::AtomicBool;

use mail_store::{IMPORTED, find_mail};

/// The most memory this process has held, in KiB.
fn peak() -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Writes an mbox of `megabytes` messages of 1 MB, their text different in each.
fn write_mbox(path: &Path, megabytes: usize) {
    let mut file = BufWriter::new(File::create(path).unwrap());
    let line = format!(
        "{}\n",
        "The tide comes in over the sand and goes out again. ".repeat(19)
    );
    for number in 0..megabytes {
        write!(
            file,
            "From - Tue Dec 29 03:05:15 2026\nFrom: ada@example.org\nSubject: Tide {number}\n\
             Date: Tue, 29 Dec 2026 03:05:15 +0000\n\nTide {number}\n"
        )
        .unwrap();
        for _ in 0..1024 * 1024 / line.len() {
            file.write_all(line.as_bytes()).unwrap();
        }
        file.write_all(b"\n").unwrap();
    }
    file.flush().unwrap();
}

#[test]
fn perf_an_import_takes_no_more_memory_for_a_larger_file() {
    let megabytes = std::env::var("IMPORT_MB").map_or(30, |size| size.parse().unwrap());
    let mut fixture = common::open();
    let mut import = |name: &str, megabytes: usize| {
        let path = fixture.dir.path().join(name);
        write_mbox(&path, megabytes);
        let size = fs::metadata(&path).unwrap().len() / 1024 / 1024;
        let going = AtomicBool::new(false);
        let found = find_mail(&[path], &going, |_| ()).unwrap();
        let report = fixture.store.import(&found, &going, |_| ()).unwrap();
        assert_eq!(report.added, megabytes);
        let peak = peak();
        println!("an mbox of {size} MB: {} MB at most", peak / 1024);
        peak
    };
    let small = import("Small", 4);
    let large = import("Large", megabytes);
    assert!(
        large - small < 12 * 1024,
        "{} KiB more for a file {} times the size",
        large - small,
        megabytes / 4
    );
    assert!(!fixture.store.mailboxes(IMPORTED).unwrap().is_empty());
}
