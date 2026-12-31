//! Lists the libraries built into the phone apps with their licences, for About, from what Cargo resolved.

use std::collections::BTreeSet;
use std::env::var;
use std::error::Error;
use std::path::Path;
use std::process::Command;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=../../Cargo.lock");
    let mut included = libraries("normal")?;
    // The C libraries, such as OpenSSL and SQLCipher, are in crates only their build scripts depend on.
    included.extend(libraries("normal,build")?.into_iter().filter(|library| {
        let (name, _) = library.split_once('|').unwrap_or_default();
        name.ends_with("-src")
    }));
    let list: Vec<String> = included.into_iter().collect();
    std::fs::write(Path::new(&var("OUT_DIR")?).join("included.txt"), list.join("\n"))?;
    Ok(())
}

/// What the release build depends on by `edges`: `sample` is left out.
fn libraries(edges: &str) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let tree = Command::new(var("CARGO")?)
        .args(["tree", "--locked", "--offline", "--package", "mobile-core"])
        .args(["--edges", edges, "--target", &var("TARGET")?])
        .args(["--color", "never", "--prefix", "none", "--format", "{p}|{l}"])
        .output()?;
    if !tree.status.success() {
        return Err(String::from_utf8_lossy(&tree.stderr).into());
    }
    let tree = String::from_utf8(tree.stdout)?;
    Ok(tree.lines().filter_map(library).collect())
}

/// `name|version|licence` of a line of the tree; `None` for one of Merle's own crates, which has a path.
fn library(line: &str) -> Option<String> {
    let (package, licence) = line.trim_end_matches(" (*)").split_once('|')?;
    let mut package = package.split(' ');
    let (name, version, more) = (package.next()?, package.next()?, package.next());
    let own = more.is_some_and(|more| more != "(proc-macro)");
    let version = version.trim_start_matches('v');
    (!own).then(|| format!("{name}|{version}|{licence}"))
}
