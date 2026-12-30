//! Importing the mail another app keeps in files: mbox, Maildir and .eml (#830).

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Read as _};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use engine::{AccountId, Flags, MailboxId, MailboxRole};
use mail_mime::{Mbox, MboxEntry, SavedMessage, is_mbox};
use rusqlite::{Transaction, params};
use sha2::{Digest as _, Sha256};

use crate::messages::{copy_at, role_name};
use crate::pop3::{LOCAL_UID_VALIDITY, append};
use crate::{Result, Store};

/// Owns the folders of imported mail. It has no server, and [`Store::accounts`] leaves it out: nothing
/// syncs it, sends from it or shows it to an agent.
pub const IMPORTED: AccountId = AccountId(0);

/// A message over this is left out, so that a file of garbage isn't read into memory.
const MAX_MESSAGE: usize = 100 * 1024 * 1024;
const FILE_BUFFER: usize = 64 * 1024;
/// How many messages left out are named; the rest are only counted.
const NAMED: usize = 100;
/// Where .eml files picked one by one go.
const LOOSE: &str = "Messages";

/// The mail in the files and folders the user picked.
#[derive(Debug, Clone, Default)]
pub struct FoundMail {
    /// By name. Those without mail are left out.
    pub folders: Vec<FoundFolder>,
}

impl FoundMail {
    pub fn messages(&self) -> usize {
        self.folders.iter().map(|folder| folder.messages).sum()
    }
}

#[derive(Debug, Clone)]
pub struct FoundFolder {
    /// Its path in the source, with `/` between the names.
    pub name: String,
    pub messages: usize,
    sources: Vec<Source>,
}

#[derive(Debug, Clone)]
struct Source {
    path: PathBuf,
    kind: Kind,
    /// Some message in it says whether it is read, so one that says nothing is unread. In a source that
    /// never says, all are taken as read.
    marked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mbox,
    Maildir,
    /// One .eml file, or the ones in a folder.
    Eml,
}

/// A message that couldn't be imported. Displays as what the user reads of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub folder: String,
    pub place: Place,
    pub reason: Unimportable,
}

/// Where a message is in its folder.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Place {
    /// The file it has to itself, or the one that can't be read.
    #[error("{0}")]
    File(String),
    /// Its number in its mbox, from one.
    #[error("message {0}")]
    Numbered(usize),
    /// This number in its mbox, and all after it.
    #[error("message {0} and after")]
    From(usize),
}

/// Why a message can't be imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unimportable {
    #[error("damaged, it has no mail header")]
    NoMail,
    #[error("larger than 100 MB")]
    TooLarge,
    #[error("can\u{2019}t be read")]
    Unreadable,
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, {}: {}", self.folder, self.place, self.reason)
    }
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    /// Messages an earlier import brought.
    pub there: usize,
    /// How many couldn't be imported.
    pub skipped: usize,
    /// The first of those.
    pub named: Vec<Skipped>,
    /// It was cancelled before the end.
    pub cancelled: bool,
}

/// A message of a source: where it is, and it, or why it can't be read.
type Reached<'a> = (Place, std::result::Result<&'a SavedMessage, Unimportable>);

/// Looks for mail in `paths`, files or folders, and counts it, reading every file through once.
/// `counted` is told how many messages were found so far. `None` once `cancelled`.
pub fn find_mail(
    paths: &[PathBuf],
    cancelled: &AtomicBool,
    mut counted: impl FnMut(usize),
) -> Option<FoundMail> {
    let mut sources = BTreeMap::<String, Vec<(PathBuf, Kind)>>::new();
    for path in paths {
        if path.is_dir() {
            let _ = look_in(path, "", &own_name(path), &mut sources, cancelled);
        } else if path.is_file()
            && let Some(kind) = kind_of(path)
        {
            let folder = match kind {
                Kind::Eml => LOOSE.to_owned(),
                _ => own_name(path),
            };
            sources.entry(folder).or_default().push((path.clone(), kind));
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return None;
    }
    let mut all = 0;
    let mut found = FoundMail::default();
    for (name, paths) in sources {
        let mut folder = FoundFolder {
            name,
            messages: 0,
            sources: Vec::new(),
        };
        for (path, kind) in paths {
            let mut source = Source {
                path,
                kind,
                marked: kind == Kind::Maildir,
            };
            let mut marked = source.marked;
            source.each(|(_, message)| {
                marked |= message.is_ok_and(|message| message.marks.is_some());
                folder.messages += 1;
                all += 1;
                counted(all);
                stop_if(cancelled)
            });
            source.marked = marked;
            folder.sources.push(source);
        }
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        if folder.messages > 0 {
            found.folders.push(folder);
        }
    }
    Some(found)
}

impl Store {
    /// Imports `found` into folders of the same names, each message in a transaction of its own with the
    /// record that it was imported: whatever stops it, only whole messages are there, and importing the
    /// same files again goes on with the rest. `done` is told how many messages it went through.
    pub fn import(
        &mut self,
        found: &FoundMail,
        cancelled: &AtomicBool,
        mut done: impl FnMut(usize),
    ) -> Result<ImportReport> {
        self.own_imported_mail()?;
        let mut report = ImportReport::default();
        let mut failed = None;
        for folder in &found.folders {
            for source in &folder.sources {
                source.each(|(place, message)| {
                    let added =
                        message.map(|message| self.import_message(&folder.name, message, source.marked));
                    match added {
                        Ok(Ok(true)) => report.added += 1,
                        Ok(Ok(false)) => report.there += 1,
                        Ok(Err(error)) => {
                            failed = Some(error);
                            return ControlFlow::Break(());
                        }
                        Err(reason) => {
                            report.skipped += 1;
                            if report.named.len() < NAMED {
                                report.named.push(Skipped {
                                    folder: folder.name.clone(),
                                    place,
                                    reason,
                                });
                            }
                        }
                    }
                    done(report.added + report.there + report.skipped);
                    stop_if(cancelled)
                });
                if let Some(error) = failed {
                    return Err(error);
                }
                if cancelled.load(Ordering::Relaxed) {
                    report.cancelled = true;
                    return Ok(report);
                }
            }
        }
        Ok(report)
    }

    /// Makes the owner of imported mail, with the folders that archiving, deleting and marking it junk need.
    fn own_imported_mail(&mut self) -> Result<()> {
        let tx = self.write()?;
        tx.execute(
            "INSERT OR IGNORE INTO accounts (id, host, port, tls, username, protocol)
             VALUES (?1, '', 0, 'plain', '', 'import')",
            [IMPORTED.0],
        )?;
        for (name, role) in [
            ("Archive", MailboxRole::Archive),
            ("Junk", MailboxRole::Junk),
            ("Trash", MailboxRole::Trash),
        ] {
            tx.execute(
                "UPDATE mailboxes SET role = ?3 WHERE id = ?1 AND NOT EXISTS
                 (SELECT 1 FROM mailboxes WHERE account_id = ?2 AND role = ?3)",
                params![folder(&tx, name)?.0, IMPORTED.0, role_name(role)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Stores `message` in `name`, unless an import from a folder of that name brought it already.
    fn import_message(&mut self, name: &str, message: &SavedMessage, marked: bool) -> Result<bool> {
        let digest = Sha256::digest(&message.raw);
        let tx = self.write()?;
        let there = tx
            .prepare_cached("SELECT 1 FROM imported WHERE folder = ?1 AND digest = ?2")?
            .exists(params![name, digest.as_slice()])?;
        if there {
            return Ok(false);
        }
        let flags = message.marks.clone().unwrap_or(Flags {
            seen: !marked,
            ..Flags::default()
        });
        let mailbox = folder(&tx, name)?;
        let (uid, _) = append(&tx, mailbox, &message.raw, flags)?;
        tx.prepare_cached("INSERT INTO imported (folder, digest, message_id) VALUES (?1, ?2, ?3)")?
            .execute(params![name, digest.as_slice(), copy_at(&tx, mailbox, uid)?])?;
        tx.commit()?;
        Ok(true)
    }
}

/// The imported folder `name`, new when there is none.
fn folder(tx: &Transaction, name: &str) -> Result<MailboxId> {
    let id = tx
        .prepare_cached(
            "INSERT INTO mailboxes (account_id, name, delimiter, uid_validity, uid_next, message_count)
             VALUES (?1, ?2, '/', ?3, 1, 0)
             ON CONFLICT (account_id, name) DO UPDATE SET delimiter = '/' RETURNING id",
        )?
        .query_row(params![IMPORTED.0, name, LOCAL_UID_VALIDITY.get()], |row| {
            row.get(0)
        })?;
    Ok(MailboxId(id))
}

fn stop_if(cancelled: &AtomicBool) -> ControlFlow<()> {
    match cancelled.load(Ordering::Relaxed) {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    }
}

/// Adds the mail in the folder at `directory` to `sources`, as `path`, and that in the folders below it.
/// The folder picked has no `path`, and what is right in it goes under `own`, its name. Symbolic links are
/// not followed: they may lead round in a circle. Breaks off once `cancelled`.
fn look_in(
    directory: &Path,
    path: &str,
    own: &str,
    sources: &mut BTreeMap<String, Vec<(PathBuf, Kind)>>,
    cancelled: &AtomicBool,
) -> ControlFlow<()> {
    let mut entries: Vec<_> = fs::read_dir(directory)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            Some((entry.path(), entry.file_type().ok()?))
        })
        .collect();
    entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));
    let here = if path.is_empty() { own } else { path };
    // Thunderbird makes no `new`, and a copy may have lost an empty one.
    let is_maildir = directory.join("cur").is_dir();
    let mut add = |folder: &str, path: &Path, kind| {
        let folder = sources.entry(folder.to_owned()).or_default();
        folder.push((path.to_owned(), kind));
    };
    if is_maildir {
        add(here, directory, Kind::Maildir);
    }
    let mut holds_eml = false;
    let mut below = Vec::new();
    for (entry, kind) in entries {
        stop_if(cancelled)?;
        let name = own_name(&entry);
        if kind.is_dir() {
            match entry.file_name().and_then(|name| name.to_str()) {
                Some("cur" | "new" | "tmp") if is_maildir => {}
                // Maildir++ keeps every folder right in the first one, named by its whole path.
                Some(dotted) if dotted.starts_with('.') && entry.join("cur").is_dir() => {
                    let names: Vec<_> = dotted[1..].split('.').map(from_utf7).collect();
                    below.push((entry, names.join("/")));
                }
                _ => below.push((entry, name)),
            }
        } else if kind.is_file() {
            match kind_of(&entry) {
                Some(Kind::Eml) => holds_eml = true,
                // Apple Mail exports a folder `Work.mbox` with the mail in a file `mbox`.
                Some(kind) if name == "mbox" => add(here, &entry, kind),
                Some(kind) => add(&joined(path, &name), &entry, kind),
                None => {}
            }
        }
    }
    if holds_eml {
        add(here, directory, Kind::Eml);
    }
    for (directory, name) in below {
        look_in(&directory, &joined(path, &name), own, sources, cancelled)?;
    }
    ControlFlow::Continue(())
}

fn joined(path: &str, name: &str) -> String {
    match path.is_empty() {
        true => name.to_owned(),
        false => format!("{path}/{name}"),
    }
}

/// The name of the folder kept at `path`: Thunderbird keeps the folders in `Work` in `Work.sbd`, and
/// others end the name of an mbox file in .mbox.
fn own_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map_or(LOOSE.into(), |name| name.to_string_lossy());
    let plain = [".sbd", ".mbox", ".mbx"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .filter(|plain| !plain.is_empty());
    plain.unwrap_or(&name).to_owned()
}

fn is_eml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("eml"))
}

/// What kind of mail the file at `path` holds, if any.
fn kind_of(path: &Path) -> Option<Kind> {
    if is_eml(path) {
        return Some(Kind::Eml);
    }
    let file = BufReader::new(File::open(path).ok()?);
    is_mbox(file).ok()?.then_some(Kind::Mbox)
}

/// A folder name from Maildir++, which has other letters than ASCII in modified UTF-7 (RFC 3501 §5.1.3).
/// One that isn't valid stays as it is.
fn from_utf7(name: &str) -> String {
    let decoded = || {
        let mut text = String::new();
        let mut rest = name;
        while let Some((plain, encoded)) = rest.split_once('&') {
            text.push_str(plain);
            let (letters, after) = encoded.split_once('-')?;
            rest = after;
            if letters.is_empty() {
                text.push('&');
                continue;
            }
            let bytes = STANDARD_NO_PAD.decode(letters.replace(',', "/")).ok()?;
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_be_bytes(pair))
                .collect();
            text.push_str(&String::from_utf16(&units).ok()?);
        }
        text.push_str(rest);
        Some(text)
    };
    decoded().unwrap_or_else(|| name.to_owned())
}

impl Source {
    /// Reads the messages one after another for `reach`, until it breaks off, those that were deleted left
    /// out.
    fn each(&self, mut reach: impl FnMut(Reached) -> ControlFlow<()>) {
        let _ = match self.kind {
            Kind::Mbox => self.each_in_mbox(&mut reach),
            Kind::Maildir => ["cur", "new"]
                .iter()
                .map(|name| self.path.join(name))
                .filter(|directory| directory.ends_with("cur") || directory.exists())
                .try_for_each(|directory| each_file(&directory, &mut reach, |_| true, maildir_marks)),
            Kind::Eml if self.path.is_dir() => each_file(&self.path, &mut reach, is_eml, |_| None),
            Kind::Eml => one_file(&self.path, None, &mut reach),
        };
    }

    fn each_in_mbox(&self, reach: &mut impl FnMut(Reached) -> ControlFlow<()>) -> ControlFlow<()> {
        let Ok(file) = File::open(&self.path) else {
            return reach((shown_name(&self.path), Err(Unimportable::Unreadable)));
        };
        let mut mbox = Mbox::new(BufReader::with_capacity(FILE_BUFFER, file), MAX_MESSAGE);
        let mut raw = Vec::new();
        let mut number = 0;
        loop {
            number += 1;
            let entry = mbox.next(&mut raw);
            let place = Place::Numbered(number);
            match entry {
                Ok(None) => return ControlFlow::Continue(()),
                Ok(Some(MboxEntry::TooLarge)) => reach((place, Err(Unimportable::TooLarge)))?,
                Ok(Some(MboxEntry::Message)) => reach_message(place, &raw, None, reach)?,
                Err(_) => return reach((Place::From(number), Err(Unimportable::Unreadable))),
            }
        }
    }
}

/// Reads the files right in `directory` that are `wanted`, in no order.
fn each_file(
    directory: &Path,
    reach: &mut impl FnMut(Reached) -> ControlFlow<()>,
    wanted: impl Fn(&Path) -> bool,
    marks: impl Fn(&str) -> Option<FileMarks>,
) -> ControlFlow<()> {
    let Ok(entries) = fs::read_dir(directory) else {
        return reach((shown_name(directory), Err(Unimportable::Unreadable)));
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_file()) && wanted(&path) {
            let marks = marks(&entry.file_name().to_string_lossy());
            one_file(&path, marks, reach)?;
        }
    }
    ControlFlow::Continue(())
}

fn one_file(
    path: &Path,
    marks: Option<FileMarks>,
    reach: &mut impl FnMut(Reached) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let place = shown_name(path);
    let read = || {
        let file = File::open(path)?;
        let most = u64::try_from(MAX_MESSAGE).unwrap_or(u64::MAX);
        let mut raw = Vec::new();
        file.take(most.saturating_add(1)).read_to_end(&mut raw)?;
        Ok::<_, io::Error>(raw)
    };
    match read() {
        Ok(raw) if raw.len() > MAX_MESSAGE => reach((place, Err(Unimportable::TooLarge))),
        Ok(raw) => reach_message(place, &raw, marks, reach),
        Err(_) => reach((place, Err(Unimportable::Unreadable))),
    }
}

fn reach_message(
    place: Place,
    raw: &[u8],
    marks: Option<FileMarks>,
    reach: &mut impl FnMut(Reached) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut message = SavedMessage::read(raw);
    if let Some(FileMarks { flags, deleted }) = marks {
        let mine = message.marks.get_or_insert_default();
        mine.seen |= flags.seen;
        mine.flagged |= flags.flagged;
        mine.answered |= flags.answered;
        message.deleted |= deleted;
    }
    match (message.deleted, message.is_mail) {
        (true, _) => ControlFlow::Continue(()),
        (false, true) => reach((place, Ok(&message))),
        (false, false) => reach((place, Err(Unimportable::NoMail))),
    }
}

fn shown_name(path: &Path) -> Place {
    let name = path.file_name().unwrap_or(path.as_os_str());
    Place::File(name.to_string_lossy().into_owned())
}

struct FileMarks {
    flags: Flags,
    deleted: bool,
}

/// The marks a Maildir keeps after `2,` at the end of a file's name
/// (<https://cr.yp.to/proto/maildir.html>). The character before it differs where a colon can't be in one.
fn maildir_marks(name: &str) -> Option<FileMarks> {
    let (_, letters) = name
        .rsplit_once("2,")
        .filter(|(unique, _)| unique.ends_with([':', ';', '!']))?;
    Some(FileMarks {
        flags: Flags {
            seen: letters.contains('S'),
            flagged: letters.contains('F'),
            answered: letters.contains('R'),
            ..Flags::default()
        },
        deleted: letters.contains('T'),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_through_folders_stops_once_cancelled() {
        let picked = tempfile::tempdir().unwrap();
        fs::create_dir(picked.path().join("Boats")).unwrap();
        for file in ["anchor.eml", "Boats/buoy.eml"] {
            fs::write(picked.path().join(file), "Subject: Hi\n\nHello\n").unwrap();
        }
        for (cancelled, folders) in [(false, 2), (true, 0)] {
            let mut sources = BTreeMap::new();
            let looked = look_in(
                picked.path(),
                "",
                "Saved",
                &mut sources,
                &AtomicBool::new(cancelled),
            );
            assert_eq!((looked.is_break(), sources.len()), (cancelled, folders));
        }
    }
}
