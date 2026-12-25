//! Finds a secret in what a program printed, for the test for "no secret in logs"
//! (docs/SECURITY-SERVER.md).

use std::fmt::Write as _;

use base64::Engine as _;
use base64::prelude::{BASE64_STANDARD_NO_PAD, BASE64_URL_SAFE_NO_PAD};

const DUMP_ROW: usize = 16;

/// Whether `output` shows `secret`: as it is, in hex, base64, base64url or percent-encoded, as `Debug`
/// prints bytes, or in a hex dump, whose rows would split it.
pub fn shows(output: &[u8], secret: &[u8]) -> bool {
    let dumped = hex_dumps(&String::from_utf8_lossy(output));
    spellings(secret)
        .iter()
        .any(|spelling| holds(output, spelling) || holds(&dumped, spelling))
}

fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn spellings(secret: &[u8]) -> Vec<Vec<u8>> {
    let hex: String = secret.iter().map(|byte| format!("{byte:02x}")).collect();
    let percent = secret.iter().fold(String::new(), |mut text, byte| {
        match byte.is_ascii_alphanumeric() {
            true => text.push(char::from(*byte)),
            false => write!(text, "%{byte:02X}").unwrap(),
        }
        text
    });
    let debug = format!("{secret:?}");
    vec![
        secret.to_vec(),
        hex.to_uppercase().into_bytes(),
        hex.into_bytes(),
        BASE64_STANDARD_NO_PAD.encode(secret).into_bytes(),
        BASE64_URL_SAFE_NO_PAD.encode(secret).into_bytes(),
        percent.into_bytes(),
        debug.trim_matches(['[', ']']).as_bytes().to_vec(),
    ]
}

/// The bytes of a hex dump's row in `line`, in groups of one or two bytes, without the row's text
/// column. `--` stands for each byte a short row lacks.
fn hex_row(line: &str) -> Vec<u8> {
    let (mut longest, mut run) = (Vec::new(), Vec::new());
    for word in line.split_whitespace() {
        let digits = word.trim_end_matches('-');
        let is_group = matches!(digits.len(), 2 | 4) && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        if !is_group {
            run.clear();
            continue;
        }
        let bytes = (0..digits.len()).step_by(2);
        run.extend(bytes.map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap()));
        if run.len() > longest.len() {
            longest.clone_from(&run);
        }
    }
    longest.truncate(DUMP_ROW);
    longest
}

fn hex_dumps(text: &str) -> Vec<u8> {
    text.lines().flat_map(hex_row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_split_across_the_rows_of_a_hex_dump_is_found() {
        let ureq_proto = "\
TRACE ureq_proto::util: 7b22 7265 6672 6573 685f 746f 6b65 6e22  {\"refresh_token\"
TRACE ureq_proto::util: 3a22 6875 6e74 6572 3268 756e 7465 7232  :\"hunter2hunter2
TRACE ureq_proto::util: 6875 6e74 6572 3222 7d-- ---- ---- ----  hunter2\"}.......
";
        let hexdump = "\
00000000  7b 22 72 65 66 72 65 73  68 5f 74 6f 6b 65 6e 22  |{\"refresh_token\"|
00000010  3a 22 68 75 6e 74 65 72  32 68 75 6e 74 65 72 32  |:\"hunter2hunter2|
00000020  68 75 6e 74 65 72 32 22  7d                       |hunter2\"}|
";
        for dump in [ureq_proto, hexdump] {
            let bytes = hex_dumps(dump);
            assert_eq!(bytes, br#"{"refresh_token":"hunter2hunter2hunter2"}"#, "{dump}");
            assert!(shows(dump.as_bytes(), b"hunter2hunter2hunter2"));
            assert!(!shows(dump.as_bytes(), b"hunter3"));
        }
    }
}
