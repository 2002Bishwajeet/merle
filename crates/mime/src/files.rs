//! Files attached to outgoing mail: names safe on every system, programs told apart from
//! documents, and the type a file's first bytes show.

use std::path::Path;

// Adapted from Aviary's `src/ui/attachments.rs` (`sanitize_filename_for`,
// `is_executable_attachment`, Apache-2.0), see THIRD_PARTY_NOTICES.md.

/// `name` made safe to save under: no path separators, control or bidirectional formatting
/// characters (U+202E shows `invoice\u{202E}fdp.exe` as "invoiceexe.pdf"), and with `windows`
/// none of its forbidden characters, device names or trailing dots and spaces.
pub fn sanitize_filename(name: &str, windows: bool) -> String {
    let mut cleaned: String = name
        .chars()
        .filter(|&character| !is_invisible_or_control(character))
        .map(|character| {
            let forbidden_on_windows = matches!(character, '<' | '>' | '"' | '|' | '?' | '*');
            if matches!(character, '/' | '\\' | ':') || (windows && forbidden_on_windows) {
                '_'
            } else {
                character
            }
        })
        .collect();
    if windows {
        let trimmed = cleaned.trim_end_matches(['.', ' ']).len();
        cleaned.truncate(trimmed);
        if is_reserved_windows_name(&cleaned) {
            cleaned.insert(0, '_');
        }
    }
    if cleaned.trim().is_empty() || cleaned == "." || cleaned == ".." {
        "attachment".to_owned()
    } else {
        cleaned
    }
}

fn is_invisible_or_control(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

/// `CON`, `NUL.txt`, `com1.tar.gz`: Windows opens a device under these names, whatever the
/// extension or case.
fn is_reserved_windows_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.len() == 4
            && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

/// What a double click runs, installs, mounts or interprets rather than shows, macro documents
/// included.
const EXECUTABLE_EXTENSIONS: &[&str] = &[
    "exe",
    "com",
    "bat",
    "cmd",
    "msi",
    "msp",
    "mst",
    "scr",
    "pif",
    "cpl",
    "hta",
    "js",
    "jse",
    "vbs",
    "vbe",
    "wsf",
    "wsc",
    "wsh",
    "ps1",
    "ps1xml",
    "psc1",
    "psd1",
    "psm1",
    "msc",
    "lnk",
    "url",
    "inf",
    "reg",
    "scf",
    "chm",
    "gadget",
    "application",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "appx",
    "appxbundle",
    "msix",
    "msixbundle",
    "jar",
    "py",
    "pyw",
    "pl",
    "app",
    "command",
    "tool",
    "workflow",
    "sh",
    "bash",
    "csh",
    "ksh",
    "zsh",
    "run",
    "bin",
    "appimage",
    "desktop",
    "deb",
    "rpm",
    "snap",
    "flatpakref",
    "pkg",
    "mpkg",
    "dmg",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "xll",
    "xla",
    "xlam",
    "docm",
    "dotm",
    "xlsm",
    "xltm",
    "xlsb",
    "pptm",
    "potm",
    "ppam",
    "ppsm",
    "sldm",
];

/// Program types, for a file whose name says nothing.
const EXECUTABLE_TYPES: &[&str] = &[
    "application/x-msdownload",
    "application/x-dosexec",
    "application/x-executable",
    "application/x-msi",
    "application/x-ms-installer",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-apple-diskimage",
    "application/java-archive",
    "application/hta",
    "application/x-ms-shortcut",
    "application/vnd.microsoft.portable-executable",
    "application/x-mach-binary",
    "application/x-elf",
    "application/x-bat",
    "application/x-msdos-program",
    "application/javascript",
    "application/x-javascript",
    "text/javascript",
    "text/x-shellscript",
    "text/x-sh",
];

/// Whether a file of `name` and `content_type` is a program, script or macro document: what a
/// double click runs rather than shows. Read from the name cleaned by Windows rules on every
/// platform: Windows runs `virus.exe.` as `virus.exe`.
pub fn is_executable(name: &str, content_type: &str) -> bool {
    let cleaned = portable_filename(name);
    let extension = Path::new(&cleaned)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    extension
        .as_deref()
        .is_some_and(|extension| EXECUTABLE_EXTENSIONS.contains(&extension))
        || EXECUTABLE_TYPES
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(content_type))
}

/// What a file is, as far as the icon beside its name tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Archive,
    Text,
    Other,
}

impl FileKind {
    pub fn of(content_type: &str) -> FileKind {
        if content_type.starts_with("image/") {
            FileKind::Image
        } else if content_type.contains("zip") || content_type.contains("compressed") {
            FileKind::Archive
        } else if content_type.starts_with("text/") || content_type == "application/pdf" {
            FileKind::Text
        } else {
            FileKind::Other
        }
    }
}

/// `name` safe on every system the mail may reach: [`sanitize_filename`] by Windows rules too.
pub fn portable_filename(name: &str) -> String {
    sanitize_filename(name, true)
}

/// Magic numbers at the start of a file, and the type each shows. A ZIP, a Compound File (old
/// Office, MSI) or a PE (Windows program) holds many types; [`family`] maps each to its container.
const MAGIC: &[(&[u8], &str)] = &[
    (b"%PDF-", "application/pdf"),
    (b"\x89PNG\r\n\x1a\n", "image/png"),
    (b"\xff\xd8\xff", "image/jpeg"),
    (b"GIF87a", "image/gif"),
    (b"GIF89a", "image/gif"),
    (b"PK\x03\x04", "application/zip"),
    (b"PK\x05\x06", "application/zip"),
    (b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "application/x-ole-storage"),
    (b"\x1f\x8b", "application/gzip"),
    (b"7z\xbc\xaf\x27\x1c", "application/x-7z-compressed"),
    (b"Rar!\x1a\x07", "application/vnd.rar"),
    (b"MZ", "application/x-msdownload"),
    (b"\x7fELF", "application/x-elf"),
    (b"\xfe\xed\xfa\xce", "application/x-mach-binary"),
    (b"\xfe\xed\xfa\xcf", "application/x-mach-binary"),
    (b"\xce\xfa\xed\xfe", "application/x-mach-binary"),
    (b"\xcf\xfa\xed\xfe", "application/x-mach-binary"),
    (b"\xca\xfe\xba\xbe", "application/x-mach-binary"),
    (b"#!", "text/x-shellscript"),
];

/// The type `data`'s first bytes show, when they show one.
pub fn sniffed_type(data: &[u8]) -> Option<&'static str> {
    if data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    MAGIC
        .iter()
        .find(|(magic, _)| data.starts_with(magic))
        .map(|(_, content_type)| *content_type)
}

/// The container a type is carried in, as [`sniffed_type`] names it: a Word document is a ZIP.
fn family(content_type: &str) -> &str {
    match content_type {
        "image/jpg" | "image/pjpeg" => "image/jpeg",
        "application/x-pdf" => "application/pdf",
        "application/x-zip-compressed" | "application/java-archive" | "application/epub+zip" => {
            "application/zip"
        }
        zipped
            if zipped.starts_with("application/vnd.openxmlformats-officedocument.")
                || zipped.starts_with("application/vnd.oasis.opendocument.")
                || zipped.ends_with("+zip") =>
        {
            "application/zip"
        }
        "application/msword"
        | "application/vnd.ms-excel"
        | "application/vnd.ms-powerpoint"
        | "application/vnd.ms-outlook"
        | "application/x-msi"
        | "application/x-ms-installer" => "application/x-ole-storage",
        "application/x-gzip" => "application/gzip",
        "application/x-rar-compressed" => "application/vnd.rar",
        "application/x-dosexec"
        | "application/vnd.microsoft.portable-executable"
        | "application/x-msdos-program" => "application/x-msdownload",
        "application/x-executable" => "application/x-elf",
        "application/x-sh" | "text/x-sh" => "text/x-shellscript",
        other => other,
    }
}

/// Whether `data` may go as `content_type`: what its first bytes show is that type (or
/// `application/octet-stream`, which claims none), and a type with magic numbers has them.
pub fn declared_type_fits(content_type: &str, data: &[u8]) -> bool {
    let declared = content_type.trim().to_ascii_lowercase();
    let declared = family(&declared);
    match sniffed_type(data) {
        Some(sniffed) => declared == "application/octet-stream" || declared == sniffed,
        None => declared != "image/webp" && !MAGIC.iter().any(|(_, content_type)| *content_type == declared),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_told_by_its_type() {
        for (content_type, kind) in [
            ("image/svg+xml", FileKind::Image),
            ("application/zip", FileKind::Archive),
            ("application/x-compressed-tar", FileKind::Archive),
            ("text/csv", FileKind::Text),
            ("application/pdf", FileKind::Text),
            ("application/octet-stream", FileKind::Other),
        ] {
            assert_eq!(FileKind::of(content_type), kind, "{content_type}");
        }
    }

    #[test]
    fn windows_paths_become_one_file_name() {
        let names = [
            r"C:\Users\grace\report.pdf",
            r"C:report.pdf",
            r"\\server\share\report.pdf",
            r"..\..\Windows\System32\report.dll",
            "D:/Downloads/report.pdf",
        ];
        for windows in [false, true] {
            assert_eq!(
                names.map(|name| sanitize_filename(name, windows)),
                [
                    "C__Users_grace_report.pdf",
                    "C_report.pdf",
                    "__server_share_report.pdf",
                    ".._.._Windows_System32_report.dll",
                    "D__Downloads_report.pdf",
                ]
            );
        }
    }

    #[test]
    fn strips_control_and_bidi_formatting_characters() {
        assert_eq!(
            sanitize_filename("invoice\u{202E}fdp.exe", false),
            "invoicefdp.exe"
        );
        assert_eq!(sanitize_filename("a\u{0}b\nc", false), "abc");
    }

    #[test]
    fn applies_windows_rules_only_when_asked() {
        assert_eq!(sanitize_filename("what?.txt", false), "what?.txt");
        assert_eq!(sanitize_filename("what?.txt", true), "what_.txt");
        assert_eq!(sanitize_filename("virus.exe. ", true), "virus.exe");
        assert_eq!(sanitize_filename("con.txt", true), "_con.txt");
    }

    #[test]
    fn never_yields_a_directory_reference_or_an_empty_name() {
        for name in ["", ".", "..", "\u{202E}", " "] {
            assert_eq!(sanitize_filename(name, false), "attachment");
        }
    }

    #[test]
    fn flags_programs_scripts_and_macro_documents() {
        for name in [
            "setup.EXE",
            "virus.exe.",
            "a.bat",
            "a.js",
            "a.scr",
            "a.app",
            "a.sh",
            "budget.xlsm",
        ] {
            assert!(is_executable(name, "application/octet-stream"), "{name}");
        }
        for content_type in [
            "application/x-msdownload",
            "application/javascript",
            "text/javascript",
            "application/x-sh",
            "application/x-bat",
        ] {
            assert!(is_executable("noname", content_type), "{content_type}");
        }
        assert!(!is_executable("photo.jpg", "image/jpeg"));
        assert!(!is_executable("agenda.pdf", "application/pdf"));
    }

    #[test]
    fn a_portable_filename_has_no_path_or_control_character_and_follows_windows_rules() {
        assert_eq!(
            portable_filename("../reports/q1\u{7}\u{202E}.pdf"),
            ".._reports_q1.pdf"
        );
        assert_eq!(portable_filename("nul.txt"), "_nul.txt");
    }

    #[test]
    fn sniffed_types_of_common_files() {
        let files: [&[u8]; 6] = [
            b"%PDF-1.7",
            b"\x89PNG\r\n\x1a\n....",
            b"MZ\x90\x00",
            b"#!/bin/sh",
            b"RIFF....WEBPVP8 ",
            b"Hello",
        ];
        assert_eq!(
            files.map(sniffed_type),
            [
                Some("application/pdf"),
                Some("image/png"),
                Some("application/x-msdownload"),
                Some("text/x-shellscript"),
                Some("image/webp"),
                None
            ]
        );
    }

    #[test]
    fn a_declared_type_fits_unless_the_bytes_show_another() {
        let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        for (declared, bytes, fits) in [
            ("Application/PDF", &b"%PDF-1.7"[..], true),
            (docx, b"PK\x03\x04rest", true),
            ("application/octet-stream", b"%PDF-1.7", true),
            ("text/csv", b"a,b\n1,2\n", true),
            ("application/pdf", b"MZ\x90\x00", false),
            ("image/png", b"just text", false),
        ] {
            assert_eq!(declared_type_fits(declared, bytes), fits, "{declared}");
        }
    }
}
