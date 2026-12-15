use std::io::Write;
use std::process::{Command, Stdio};

fn object_ids(input: &str) -> (bool, String) {
    let lib = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/fixture/lib.sh");
    let mut child = Command::new("bash")
        .args(["-c", &format!("source {lib}; object_ids")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("bash starts");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(input.as_bytes())
        .expect("write");
    let out = child.wait_with_output().expect("bash exits");
    (out.status.success(), String::from_utf8(out.stdout).expect("utf8"))
}

#[test]
fn object_ids_tolerates_no_objects() {
    let (ok, ids) = object_ids(r#"{"methodResponses":[["x:MtaInboundThrottle/get",{"list":[]},"g"]]}"#);
    assert!(ok);
    assert_eq!(ids, "");
}

#[test]
fn object_ids_lists_each_id() {
    let (ok, ids) = object_ids(r#"{"list":[{"id":"a1","enable":true},{"id":"b2"}]}"#);
    assert!(ok);
    assert_eq!(ids, "a1\nb2\n");
}
