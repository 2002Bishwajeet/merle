//! What later messages said of a meeting, and what the user answered (#825).

use engine::{Attendance, MessageId};
use mail_mime::{Invitation, Moment};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::messages::{decode_addresses, in_junk, owed_after, settle_owed, still_owed, stored_body};
use crate::{Result, Store};

const ANSWERS: [(Attendance, &str); 3] = [
    (Attendance::Accepted, "accepted"),
    (Attendance::Tentative, "tentative"),
    (Attendance::Declined, "declined"),
];

/// The `settings` row naming the message after which bodies stored before invitations were read may hold one that isn't
/// noted. The migration that adds `meetings` adds it; noting the last of them removes it.
const MEETINGS_OWED: &str = "meetings_owed";

/// What is known here of the meeting an invitation is to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meeting {
    /// What a newer message made of it.
    pub changed: Option<MeetingChange>,
    /// The user's last answer, and the `sequence` of the invitation it was given to.
    pub answer: Option<(Attendance, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetingChange {
    pub cancelled: bool,
    pub starts: Option<Moment>,
    pub ends: Option<Moment>,
    pub place: Option<String>,
}

impl Store {
    /// Notes what `invitation`, which message `id` holds, says of its meeting, unless a newer one did or it is in
    /// Junk. Storing a message notes it; one that was encrypted then is noted here once opened.
    pub fn note_meeting(&mut self, id: MessageId, invitation: &Invitation) -> Result<()> {
        note(&self.conn, id, invitation)
    }

    /// Whether bodies stored before invitations were read may hold some for [`Store::note_owed_meetings`] to note.
    pub fn owes_meetings(&self) -> Result<bool> {
        still_owed(&self.conn, MEETINGS_OWED)
    }

    /// Notes the invitations in up to `limit` messages with a calendar whose bodies were stored before invitations were
    /// read, and answers how many it went through. As with [`Store::fill_owed_snippets`], call this off the UI thread
    /// until it answers fewer than `limit`, and pause between calls.
    pub fn note_owed_meetings(&mut self, limit: usize) -> Result<usize> {
        let Some(after) = owed_after(&self.conn, MEETINGS_OWED)? else {
            return Ok(0);
        };
        let ids: Vec<u64> = self
            .conn
            .prepare(
                "SELECT DISTINCT message_id FROM attachments
                 WHERE message_id > ?1 AND mime_type = 'text/calendar' COLLATE NOCASE
                 ORDER BY message_id LIMIT ?2",
            )?
            .query_map(params![after, limit], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut invitations = Vec::new();
        for &id in &ids {
            let invitation = stored_body(&self.conn, id)?.and_then(|raw| mail_mime::parse(&raw).invitation);
            invitations.extend(invitation.map(|invitation| (MessageId(id), invitation)));
        }
        let tx = self.write()?;
        for (id, invitation) in &invitations {
            note(&tx, *id, invitation)?;
        }
        settle_owed(&tx, MEETINGS_OWED, &ids, limit)?;
        tx.commit()?;
        Ok(ids.len())
    }

    /// What is known of the meeting that `invitation`, which message `id` holds, is to.
    pub fn meeting(&self, id: MessageId, invitation: &Invitation) -> Result<Meeting> {
        let uid = &invitation.uid;
        let occurrence = occurrence(invitation);
        let change = |row: &Row<'_>| {
            let moment = |text: Option<String>| text.and_then(|text| text.parse().ok());
            Ok(MeetingChange {
                cancelled: row.get(0)?,
                starts: moment(row.get(1)?),
                ends: moment(row.get(2)?),
                place: row.get(3)?,
            })
        };
        let changed = self
            .conn
            .prepare_cached(
                "SELECT t.cancelled, t.starts, t.ends, t.place FROM meetings t JOIN messages m ON m.id = ?1
                 WHERE t.account_id = m.account_id AND t.uid = ?2 AND t.organizer = ?4
                 AND t.sender IN (?4, ?5)
                 AND ((t.occurrence = ?3 AND (t.sequence > ?6
                         OR (t.cancelled AND t.sequence = ?6 AND t.stamp > ?7)))
                     OR (t.occurrence = '' AND t.cancelled AND t.stamp > ?7))
                 ORDER BY t.occurrence != ?3
                         AND t.stamp > max(t.stamp) FILTER (WHERE t.occurrence = ?3) OVER () DESC,
                     t.occurrence = ?3 DESC, t.sequence DESC, t.stamp DESC LIMIT 1",
            )?
            .query_row(
                params![
                    id.0,
                    uid,
                    occurrence,
                    organizer(invitation),
                    sender(&self.conn, id)?,
                    invitation.sequence,
                    stamp(invitation),
                ],
                change,
            )
            .optional()?;
        let answer = self
            .conn
            .prepare_cached(
                "SELECT a.answer, a.sequence FROM meeting_answers a JOIN messages m ON m.id = ?1
                 LEFT JOIN drafts d ON d.id = a.draft
                 WHERE a.account_id = m.account_id AND a.uid = ?2 AND a.occurrence = ?3
                 AND a.organizer = ?4 AND (a.draft IS NULL OR d.sending != 0) ORDER BY a.id DESC LIMIT 1",
            )?
            .query_row(params![id.0, uid, occurrence, organizer(invitation)], |row| {
                Ok((row.get::<_, String>(0)?, row.get(1)?))
            })
            .optional()?
            .and_then(|(answer, sequence)| {
                let (answer, _) = ANSWERS.into_iter().find(|(_, name)| *name == answer)?;
                Some((answer, sequence))
            });
        Ok(Meeting { changed, answer })
    }

    /// Keeps `answer` as the user's to `invitation`, which message `id` holds, for as long as `draft`, the mail that
    /// says it, is on its way or was sent.
    pub fn answer_meeting(
        &mut self,
        id: MessageId,
        invitation: &Invitation,
        answer: Attendance,
        draft: u64,
    ) -> Result<()> {
        let name = ANSWERS
            .into_iter()
            .find(|(named, _)| *named == answer)
            .map(|(_, name)| name);
        self.conn.execute(
            "INSERT INTO meeting_answers (account_id, uid, occurrence, organizer, sequence, answer, draft)
             SELECT account_id, ?2, ?3, ?4, ?5, ?6, ?7 FROM messages WHERE id = ?1",
            params![
                id.0,
                invitation.uid,
                occurrence(invitation),
                organizer(invitation),
                invitation.sequence,
                name,
                draft
            ],
        )?;
        Ok(())
    }

    /// Whether `draft`, not sent yet, says the user's answer to an invitation.
    pub fn answers_meeting(&self, draft: u64) -> Result<bool> {
        Ok(self
            .conn
            .prepare_cached("SELECT 1 FROM meeting_answers WHERE draft = ?1")?
            .exists([draft])?)
    }
}

pub(crate) fn note(conn: &Connection, id: MessageId, invitation: &Invitation) -> Result<()> {
    if in_junk(conn, id.0)? {
        return Ok(());
    }
    conn.prepare_cached(
        "INSERT INTO meetings
             (account_id, uid, occurrence, organizer, sender, sequence, stamp, cancelled, starts, ends, place)
         SELECT account_id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11 FROM messages WHERE id = ?1
         ON CONFLICT DO UPDATE SET sequence = excluded.sequence, stamp = excluded.stamp,
             cancelled = excluded.cancelled, starts = excluded.starts, ends = excluded.ends,
             place = excluded.place
         WHERE (excluded.sequence, excluded.stamp) > (sequence, stamp)",
    )?
    .execute(params![
        id.0,
        invitation.uid,
        occurrence(invitation),
        organizer(invitation),
        sender(conn, id)?,
        invitation.sequence,
        stamp(invitation),
        invitation.cancelled,
        invitation.starts.as_ref().map(Moment::to_string),
        invitation.ends.as_ref().map(Moment::to_string),
        invitation.place,
    ])?;
    Ok(())
}

/// Which of a series it is about, as its row says it.
fn occurrence(invitation: &Invitation) -> String {
    invitation
        .occurrence
        .as_ref()
        .map_or_else(String::new, Moment::to_string)
}

fn organizer(invitation: &Invitation) -> String {
    let organizer = invitation.organizer.as_ref();
    organizer.map_or_else(String::new, |organizer| organizer.email.to_lowercase())
}

fn stamp(invitation: &Invitation) -> i64 {
    let Some(stamp) = invitation.stamp else {
        return 0;
    };
    stamp.as_second()
}

fn sender(conn: &Connection, id: MessageId) -> Result<String> {
    let sender: Option<String> = conn
        .prepare_cached("SELECT sender FROM messages WHERE id = ?1")?
        .query_row([id.0], |row| row.get(0))
        .optional()?;
    let from = decode_addresses(&sender.unwrap_or_default());
    Ok(from
        .first()
        .map_or_else(String::new, |from| from.email.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use engine::{
        AccountId, Address, Envelope, Flags, LocalDraft, MailboxId, MailboxRole, MessageSummary, Uid,
    };
    use tempfile::TempDir;

    use super::*;
    use crate::drafts::tests::store;
    use crate::tests::{migrations_before, old_profile, test_key};

    /// A mail from `sender` about the meeting `event` says more of, by its organiser Marek.
    fn mail(sender: &str, method: &str, event: &str) -> Vec<u8> {
        format!(
            "From: {sender}\r\nContent-Type: text/calendar; method={method}\r\n\r\nBEGIN:VCALENDAR\r\n\
             BEGIN:VEVENT\r\nUID:tea@example.com\r\nORGANIZER:mailto:Marek@example.com\r\n{}\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n",
            event.replace(' ', "\r\n")
        )
        .into_bytes()
    }

    fn mailbox(store: &mut Store, name: &str, role: MailboxRole) -> MailboxId {
        store
            .save_mailbox(
                AccountId(1),
                &engine::Mailbox {
                    name: name.into(),
                    delimiter: None,
                    role: Some(role),
                    spare_role: None,
                    sync: None,
                },
            )
            .unwrap()
    }

    /// Stores `raw` as synced mail in `mailbox`, and gives its id with the invitation it holds.
    fn receive(store: &mut Store, mailbox: MailboxId, uid: u32, raw: &[u8]) -> (MessageId, Invitation) {
        let parsed = mail_mime::parse(raw);
        let summary = MessageSummary {
            uid: Uid::new(uid).unwrap(),
            flags: Flags::default(),
            envelope: Envelope {
                message_id: Some(format!("{uid}@{}", mailbox.0)),
                ..parsed.envelope
            },
            modseq: None,
        };
        let id = store.add_messages(mailbox, &[summary]).unwrap()[0];
        store.save_body(id, raw).unwrap();
        (id, *parsed.invitation.unwrap())
    }

    #[test]
    fn an_older_invitation_knows_of_the_update_and_the_cancellation() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", MailboxRole::Inbox);
        let junk = mailbox(&mut store, "Junk", MailboxRole::Junk);
        let marek = "Marek <marek@example.com>";
        let first = "DTSTAMP:20261201T090000Z DTSTART:20270112T140000Z DTEND:20270112T150000Z";
        let (id, asked) = receive(&mut store, inbox, 1, &mail(marek, "REQUEST", first));
        let changed = |store: &Store| store.meeting(id, &asked).unwrap().changed;

        let cancel = "SEQUENCE:9 DTSTAMP:20261209T090000Z DTSTART:20270112T140000Z";
        receive(&mut store, inbox, 2, &mail("eve@example.net", "CANCEL", cancel));
        receive(&mut store, junk, 3, &mail(marek, "CANCEL", cancel));
        assert_eq!(changed(&store), None, "neither a stranger nor junk changes it");

        let later = "SEQUENCE:1 DTSTAMP:20261202T090000Z DTSTART:20270113T140000Z DTEND:20270113T150000Z LOCATION:Attic";
        let (updated, update) = receive(&mut store, inbox, 4, &mail(marek, "REQUEST", later));
        receive(&mut store, inbox, 5, &mail(marek, "REQUEST", first));
        let moment = |text: &str| Some(text.parse().unwrap());
        assert_eq!(
            changed(&store),
            Some(MeetingChange {
                cancelled: false,
                starts: moment("2027-01-13T14:00:00Z"),
                ends: moment("2027-01-13T15:00:00Z"),
                place: Some("Attic".into()),
            })
        );
        assert_eq!(store.meeting(updated, &update).unwrap(), Meeting::default());

        let cancel = "SEQUENCE:1 DTSTAMP:20261203T090000Z";
        let (gone, cancellation) = receive(&mut store, inbox, 6, &mail(marek, "CANCEL", cancel));
        for (id, invitation) in [(id, &asked), (updated, &update)] {
            let changed = store.meeting(id, invitation).unwrap().changed;
            assert!(changed.is_some_and(|change| change.cancelled));
        }
        assert_eq!(store.meeting(gone, &cancellation).unwrap(), Meeting::default());
    }

    #[test]
    fn cancelling_a_series_cancels_each_of_its_meetings_but_not_the_reverse() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", MailboxRole::Inbox);
        let marek = "marek@example.com";
        let series = "DTSTAMP:20261201T090000Z DTSTART:20270112T140000Z RRULE:FREQ=WEEKLY";
        let (whole, all) = receive(&mut store, inbox, 1, &mail(marek, "REQUEST", series));
        let day =
            "RECURRENCE-ID:20270119T140000Z SEQUENCE:4 DTSTAMP:20261202T090000Z DTSTART:20270119T160000Z";
        let (one, only) = receive(&mut store, inbox, 2, &mail(marek, "REQUEST", day));
        let cancelled = |store: &Store, id, invitation| {
            let changed = store.meeting(id, invitation).unwrap().changed;
            changed.map(|change| change.cancelled)
        };

        let other = "RECURRENCE-ID:20270126T140000Z SEQUENCE:5 DTSTAMP:20261203T090000Z";
        receive(&mut store, inbox, 3, &mail(marek, "CANCEL", other));
        assert_eq!(
            [cancelled(&store, whole, &all), cancelled(&store, one, &only)],
            [None, None]
        );
        let moved =
            "RECURRENCE-ID:20270119T140000Z SEQUENCE:6 DTSTAMP:20261203T100000Z DTSTART:20270119T170000Z";
        let (newer, latest) = receive(&mut store, inbox, 4, &mail(marek, "REQUEST", moved));
        assert_eq!(cancelled(&store, one, &only), Some(false));
        let end = "SEQUENCE:1 DTSTAMP:20261204T090000Z";
        receive(&mut store, inbox, 5, &mail(marek, "CANCEL", end));
        for (id, invitation) in [(whole, &all), (one, &only), (newer, &latest)] {
            assert_eq!(cancelled(&store, id, invitation), Some(true), "message {}", id.0);
        }
        let again =
            "RECURRENCE-ID:20270119T140000Z SEQUENCE:7 DTSTAMP:20261205T090000Z DTSTART:20270119T170000Z";
        receive(&mut store, inbox, 6, &mail(marek, "REQUEST", again));
        assert_eq!(
            cancelled(&store, one, &only),
            Some(false),
            "it was asked for again"
        );
    }

    fn answered(store: &mut Store, id: MessageId, to: &Invitation, answer: Attendance, draft: u64) {
        let from = Address {
            name: None,
            email: "me@example.com".into(),
        };
        store
            .put_draft(&LocalDraft::new(draft, AccountId(1), from))
            .unwrap();
        store.answer_meeting(id, to, answer, draft).unwrap();
        store.hand_over(draft, None).unwrap();
    }

    #[test]
    fn an_answer_is_kept_and_a_later_one_takes_its_place() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", MailboxRole::Inbox);
        let event = "SEQUENCE:2 DTSTART:20270112T140000Z";
        let (id, asked) = receive(&mut store, inbox, 1, &mail("marek@example.com", "REQUEST", event));
        let answer = |store: &Store| store.meeting(id, &asked).unwrap().answer;
        assert_eq!(answer(&store), None);

        answered(&mut store, id, &asked, Attendance::Accepted, 7);
        assert_eq!(answer(&store), Some((Attendance::Accepted, 2)));
        store.remove_draft(7).unwrap();
        assert_eq!(answer(&store), Some((Attendance::Accepted, 2)), "it was sent");

        answered(&mut store, id, &asked, Attendance::Declined, 8);
        store.remove_draft(8).unwrap();
        assert_eq!(answer(&store), Some((Attendance::Declined, 2)));
    }

    #[test]
    fn an_answer_to_one_organiser_is_not_one_to_another() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", MailboxRole::Inbox);
        let event = "SEQUENCE:9 DTSTART:20270112T140000Z";
        let marek = mail("marek@example.com", "REQUEST", event);
        let eve = String::from_utf8(marek.clone())
            .unwrap()
            .replace("Marek@", "eve@");
        let (real, asked) = receive(&mut store, inbox, 1, &marek);
        let (forged, by_eve) = receive(&mut store, inbox, 2, eve.as_bytes());

        answered(&mut store, forged, &by_eve, Attendance::Accepted, 7);
        let answers = [(real, &asked), (forged, &by_eve)]
            .map(|(id, invitation)| store.meeting(id, invitation).unwrap().answer);
        assert_eq!(answers, [None, Some((Attendance::Accepted, 9))]);
    }

    #[test]
    fn invitations_stored_before_they_were_read_are_noted_after_the_upgrade() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("mail.db");
        let conn = old_profile(&path, migrations_before("CREATE TABLE meetings"));
        conn.execute_batch(
            "INSERT INTO accounts (id, host, port, tls, username) VALUES (1, 'h', 993, 'implicit', 'u')",
        )
        .unwrap();
        let first = "DTSTAMP:20261201T090000Z DTSTART:20270112T140000Z";
        let update = "SEQUENCE:1 DTSTAMP:20261202T090000Z DTSTART:20270113T140000Z";
        let cancel = "SEQUENCE:2 DTSTAMP:20261203T090000Z";
        let bodies = [("REQUEST", first), ("REQUEST", update), ("CANCEL", cancel)]
            .map(|(method, event)| mail("marek@example.com", method, event));
        for (id, raw) in (1..).zip(&bodies) {
            conn.execute(
                "INSERT INTO messages (id, account_id, sender, recipients, cc, refs)
                 VALUES (?1, 1, 'marek@example.com', '', '', '')",
                [id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO bodies (message_id, raw, complete) VALUES (?1, ?2, 1)",
                params![id, miniz_oxide::deflate::compress_to_vec(raw, 6)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO attachments (message_id, part, mime_type, size) VALUES (?1, '1', 'text/calendar', 9)",
                [id],
            )
            .unwrap();
        }
        drop(conn);

        let mut store = Store::open(&path, &test_key()).unwrap();
        let asked = *mail_mime::parse(&bodies[0]).invitation.unwrap();
        let cancelled = |store: &Store| {
            let changed = store.meeting(MessageId(1), &asked).unwrap().changed;
            changed.map(|change| change.cancelled)
        };
        assert_eq!((cancelled(&store), store.owes_meetings().unwrap()), (None, true));
        assert_eq!(store.note_owed_meetings(2).unwrap(), 2);
        assert_eq!(
            (cancelled(&store), store.owes_meetings().unwrap()),
            (Some(false), true)
        );
        assert_eq!(store.note_owed_meetings(2).unwrap(), 1);
        assert_eq!(
            (cancelled(&store), store.owes_meetings().unwrap()),
            (Some(true), false)
        );
        assert_eq!(store.note_owed_meetings(2).unwrap(), 0);
    }

    #[test]
    fn an_answer_taken_back_leaves_the_one_before() {
        let dir = TempDir::new().unwrap();
        let mut store = store(&dir);
        let inbox = mailbox(&mut store, "INBOX", MailboxRole::Inbox);
        let event = "DTSTART:20270112T140000Z";
        let (id, asked) = receive(&mut store, inbox, 1, &mail("marek@example.com", "REQUEST", event));
        answered(&mut store, id, &asked, Attendance::Tentative, 7);
        store.remove_draft(7).unwrap();
        answered(&mut store, id, &asked, Attendance::Declined, 8);
        assert!(store.unsend(8).unwrap());
        for removed in [false, true] {
            if removed {
                store.remove_draft(8).unwrap();
            }
            let answer = store.meeting(id, &asked).unwrap().answer;
            assert_eq!(answer, Some((Attendance::Tentative, 0)), "removed: {removed}");
        }
    }
}
