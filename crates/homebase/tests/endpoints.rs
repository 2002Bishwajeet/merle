//! Making a mailbox or its keys, and switching encryption, is the Homebase app's to do.

use std::fs;
use std::path::Path;

fn sources(folder: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else {
            found.push(fs::read_to_string(path).unwrap());
        }
    }
}

#[test]
fn the_crate_names_no_endpoint_that_makes_a_mailbox_or_a_key_or_changes_the_mode() {
    let mut found = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
    let mut mail = Vec::new();
    for source in &found {
        for making in ["setup/", "/mode", "mail/owner", "/activate"] {
            assert!(!source.contains(making), "{making}");
        }
        mail.extend(source.split("/api/v2/mail/").skip(1).map(|rest| {
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '-');
            &rest[..end.unwrap_or(rest.len())]
        }));
    }
    mail.sort_unstable();
    mail.dedup();
    assert_eq!(mail, ["app-passwords", "status"]);
}
