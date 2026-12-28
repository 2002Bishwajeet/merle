//! What later messages said of a meeting, and what the user answered (#825).

use engine::{Attendance, MessageId};
use mail_mime::{Invitation, Moment};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::messages::{decode_addresses, in_junk};
use crate::{Result, Store};

const ANSWERS: [(Attendance, &str); 3] = [
    (Attendance::Accepted, "accepted"),
    (Attendance::Tentative, "tentative"),
    (Attendance::Declined, "declined"),
];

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
                 ORDER BY t.occurrence = ?3 DESC, t.sequence DESC, t.stamp DESC LIMIT 1",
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
                 AND (a.draft IS NULL OR d.sending != 0) ORDER BY a.id DESC LIMIT 1",
            )?
            .query_row(params![id.0, uid, occurrence], |row| {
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
            "INSERT INTO meeting_answers (account_id, uid, occurrence, sequence, answer, draft)
             SELECT account_id, ?2, ?3, ?4, ?5, ?6 FROM messages WHERE id = ?1",
            params![
                id.0,
                invitation.uid,
                occurrence(invitation),
                invitation.sequence,
                name,
                draft
            ],
        )?;
        Ok(())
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
        let end = "SEQUENCE:1 DTSTAMP:20261204T090000Z";
        receive(&mut store, inbox, 4, &mail(marek, "CANCEL", end));
        assert_eq!(
            [cancelled(&store, whole, &all), cancelled(&store, one, &only)],
            [Some(true), Some(true)]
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
