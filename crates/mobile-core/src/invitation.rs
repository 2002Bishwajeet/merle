//! An invitation to a meeting: what it says, and answering its organiser.

use std::time::SystemTime;

use engine::{Attendance, MessageId};
use mail_mime::{Attachment, Moment};
use mail_service::meeting::{self, Card, NotAnswered, last_day};
use mail_service::openpgp::Readable;
use mail_store::{Store, StoredMessage};

use crate::attachments::{AttachedFile, attached};
use crate::compose::readable;
use crate::filing::cannot;
use crate::{MailError, MailStore, account_of};

/// A meeting an email invites to, changes or cancels.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Invitation {
    pub title: String,
    pub starts: Option<MeetingTime>,
    /// Absent when it isn't said, or isn't after `starts`; the last day itself of a meeting of whole days.
    pub ends: Option<MeetingTime>,
    /// "Every 2 weeks on Monday"
    pub repeats: Option<String>,
    pub place: Option<String>,
    /// "Organised by Marek Dvořák, 3 guests"
    pub people: Option<String>,
    pub cancelled: bool,
    /// What to say under it, such as that it was cancelled, or why it can't be answered.
    pub notes: Vec<String>,
    /// What to say beside the answers, whom one goes to first of all; `None` when it can't be answered.
    pub answers: Option<String>,
    /// The answer given, which isn't offered again.
    pub answer: Option<InvitationAnswer>,
    /// The file to open in a calendar, unless a newer email changed the meeting.
    pub calendar: Option<AttachedFile>,
}

/// The apps write it out in the phone's language and clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MeetingTime {
    /// Of a meeting of whole days, wherever the phone is.
    Day {
        year: i16,
        month: u8,
        day: u8,
    },
    At {
        at: SystemTime,
    },
    /// What the clock shows there, in a time zone that isn't given or that nobody here knows.
    Local {
        year: i16,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum InvitationAnswer {
    Accepted,
    Maybe,
    Declined,
}

impl From<InvitationAnswer> for Attendance {
    fn from(answer: InvitationAnswer) -> Self {
        match answer {
            InvitationAnswer::Accepted => Self::Accepted,
            InvitationAnswer::Maybe => Self::Tentative,
            InvitationAnswer::Declined => Self::Declined,
        }
    }
}

impl From<Attendance> for InvitationAnswer {
    fn from(answer: Attendance) -> Self {
        match answer {
            Attendance::Accepted => Self::Accepted,
            Attendance::Tentative => Self::Maybe,
            Attendance::Declined => Self::Declined,
        }
    }
}

#[uniffi::export]
impl MailStore {
    /// Answers the invitation in `message`: hands a mail to its organiser over to be sent, as the running sync
    /// does once it is woken, and gives its id, which [`SyncNews`](crate::SyncNews) names it by.
    pub fn answer_invitation(&self, message: u64, answer: InvitationAnswer) -> Result<u64, MailError> {
        let message = MessageId(message);
        let mut store = self.lock();
        let read = readable(&mut store, message)?;
        let stored = store.message(message)?.ok_or(MailError::Gone)?;
        let card = card(&mut store, &stored, &read)?;
        let (Some(invitation), Some(card)) = (&read.message.invitation, card) else {
            return Err(cannot("This email holds no invitation."));
        };
        if card.answers.is_none() || card.answer == Some(answer.into()) {
            return Err(cannot("This invitation can't be answered that way now."));
        }
        let account = account_of(&store, stored.mailbox)?;
        let draft = meeting::answer(
            &mut store,
            (account.id, &account.identities),
            (message, invitation),
            read.trust.encrypted,
            answer.into(),
        )
        .map_err(|error| match error {
            NotAnswered::Store(error) => error.into(),
            error => cannot(&format!("Your answer wasn't sent: {error}.")),
        })?;
        store.put_draft(&draft)?;
        store.hand_over(draft.id, None)?;
        Ok(draft.id)
    }
}

/// The card of the invitation `stored` holds, if any.
fn card(store: &mut Store, stored: &StoredMessage, read: &Readable) -> Result<Option<Card>, MailError> {
    let Some(invitation) = &read.message.invitation else {
        return Ok(None);
    };
    let account = account_of(store, stored.mailbox)?;
    // An encrypted one could only be read now. What can't be noted is when it is next opened.
    store.note_meeting(stored.id, invitation).ok();
    let known = store.meeting(stored.id, invitation)?;
    Ok(Some(Card::new(
        invitation,
        &stored.envelope,
        &account.identities,
        &known,
    )))
}

/// The invitation `stored` holds, and which of its attachments are only the calendar it was read from.
pub(crate) fn invitation(
    store: &mut Store,
    stored: &StoredMessage,
    read: &Readable,
) -> Result<(Option<Invitation>, Vec<usize>), MailError> {
    let Some(card) = card(store, stored, read)? else {
        return Ok((None, Vec::new()));
    };
    let parts = mail_mime::invitation_parts(&read.raw, &read.message);
    let files = read.message.attachments.iter().enumerate();
    let calendars: Vec<usize> = files
        .filter(|(_, file)| parts.contains(&file.part.as_slice()))
        .map(|(index, _)| index)
        .collect();
    let invitation = Invitation {
        title: card.title.to_string(),
        ends: ends(card.starts.as_ref(), card.ends.as_ref()),
        starts: card.starts.as_ref().and_then(time),
        repeats: card.repeats.map(|repeats| repeats.to_string()),
        place: card.place,
        people: card.people.map(|people| people.to_string()),
        cancelled: card.cancelled,
        notes: card.notes.iter().map(ToString::to_string).collect(),
        answers: card.answers.map(|answers| answers.to_string()),
        answer: card.answer.map(Into::into),
        calendar: match calendars.first().filter(|_| card.current) {
            Some(&index) => {
                // Senders often leave it without a name, and an app is chosen by the ending.
                let file = Attachment {
                    name: Some("Invitation.ics".to_owned()),
                    ..read.message.attachments[index].clone()
                };
                Some(attached(store, stored.id, index, &file)?)
            }
            None => None,
        },
    };
    Ok((Some(invitation), calendars))
}

fn time(moment: &Moment) -> Option<MeetingTime> {
    Some(match moment {
        Moment::Day(day) => MeetingTime::Day {
            year: day.year(),
            month: day.month().unsigned_abs(),
            day: day.day().unsigned_abs(),
        },
        Moment::At(at) => MeetingTime::At {
            at: SystemTime::try_from(*at).ok()?,
        },
        Moment::Local { at, .. } => MeetingTime::Local {
            year: at.year(),
            month: at.month().unsigned_abs(),
            day: at.day().unsigned_abs(),
            hour: at.hour().unsigned_abs(),
            minute: at.minute().unsigned_abs(),
        },
    })
}

fn ends(starts: Option<&Moment>, ends: Option<&Moment>) -> Option<MeetingTime> {
    match (starts?, ends?) {
        (Moment::Day(first), ends) => last_day(*first, Some(ends)).and_then(|last| time(&Moment::Day(last))),
        (Moment::At(from), Moment::At(to)) if to <= from => None,
        (Moment::Local { at: from, .. }, Moment::Local { at: to, .. }) if to <= from => None,
        (_, Moment::Day(_)) => None,
        (_, ends) => time(ends),
    }
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;
    use crate::FileKind;
    use crate::testing::{Received, received};

    /// An invitation to `guest`, with a file beside it.
    fn invited(guest: &str) -> Received {
        meeting(guest, "REQUEST")
    }

    fn meeting(guest: &str, method: &str) -> Received {
        received(&format!(
            "From: Marek <marek@choir.example>\r\nTo: {guest}\r\nSubject: Rehearsal\r\n\
             Message-ID: <rehearsal@choir.example>\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=b\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nWe run through both halves.\r\n\
             --b\r\nContent-Type: text/calendar; charset=UTF-8; method={method}\r\n\r\n\
             BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:{method}\r\nBEGIN:VEVENT\r\n\
             UID:rehearsal@choir.example\r\nDTSTAMP:20261228T093000Z\r\nSEQUENCE:0\r\n\
             DTSTART:20270112T140000Z\r\nDTEND:20270112T150000Z\r\nSUMMARY:Rehearsal\r\n\
             LOCATION:Studio 2\r\nORGANIZER;CN=Marek:mailto:marek@choir.example\r\n\
             ATTENDEE;RSVP=TRUE:mailto:{guest}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n\
             --b\r\nContent-Type: application/pdf\r\n\
             Content-Disposition: attachment; filename=\"Score.pdf\"\r\n\r\n%PDF\r\n--b--\r\n"
        ))
    }

    #[test]
    fn an_invitation_is_plain_data_and_its_calendar_is_no_attachment() {
        let mail = invited("bea@example.org");
        let opened = mail.opened();
        let calendar = opened.invitation.as_ref().and_then(|its| its.calendar.as_ref());
        let size = calendar.unwrap().size;
        let at = |seconds| MeetingTime::At {
            at: UNIX_EPOCH + Duration::from_secs(seconds),
        };
        assert_eq!(
            opened.invitation,
            Some(Invitation {
                title: "Rehearsal".into(),
                starts: Some(at(1_799_762_400)),
                ends: Some(at(1_799_766_000)),
                repeats: None,
                place: Some("Studio 2".into()),
                people: Some("Organised by Marek, 1 guest".into()),
                cancelled: false,
                notes: Vec::new(),
                answers: Some("Your answer goes to marek@choir.example".into()),
                answer: None,
                calendar: Some(AttachedFile {
                    id: 0,
                    name: "Invitation.ics".into(),
                    size,
                    kind: FileKind::Document,
                    content_type: "text/calendar".into(),
                    here: true,
                    opens: true,
                }),
            })
        );
        let files: Vec<_> = opened
            .attachments
            .iter()
            .map(|file| (file.id, &*file.name))
            .collect();
        assert_eq!(files, [(1, "Score.pdf")]);
        let path = mail.directory.path().join("invite.ics");
        mail.store
            .save_attachment(
                mail.message,
                0,
                &path.to_string_lossy(),
                None,
                &crate::FileDownload::new(),
            )
            .unwrap();
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .starts_with("BEGIN:VCALENDAR")
        );
    }

    #[test]
    fn an_answer_goes_to_the_organiser_through_the_outbox_and_is_remembered() {
        for (answer, says, line) in [
            (InvitationAnswer::Accepted, "PARTSTAT=ACCEPTED", "You accepted."),
            (
                InvitationAnswer::Maybe,
                "PARTSTAT=TENTATIVE",
                "You answered maybe.",
            ),
            (InvitationAnswer::Declined, "PARTSTAT=DECLINED", "You declined."),
        ] {
            let mail = invited("bea@example.org");
            let id = mail.store.answer_invitation(mail.message, answer).unwrap();

            let store = mail.store.lock();
            let account = store.accounts().unwrap()[0].id;
            let drafts = store.drafts_to_send(account).unwrap();
            let [draft] = &*drafts else { panic!("{drafts:?}") };
            assert_eq!((draft.id, draft.from.email.as_str()), (id, "bea@example.org"));
            assert_eq!(draft.to[0].email, "marek@choir.example");
            let kept = draft.attachments[0].kept.unwrap();
            let (_, calendar) = store.kept_file(kept).unwrap().unwrap();
            drop(store);
            let calendar = String::from_utf8(calendar).unwrap().replace("\r\n ", "");
            assert!(
                calendar.contains("METHOD:REPLY") && calendar.contains(says),
                "{calendar}"
            );

            let shown = mail.opened().invitation.unwrap();
            assert_eq!(shown.answer, Some(answer));
            assert!(shown.answers.unwrap().starts_with(line));
            // The same again isn't offered; another is.
            let again = mail.store.answer_invitation(mail.message, answer);
            assert!(matches!(again, Err(MailError::CannotDo { .. })));
        }
    }

    #[test]
    fn only_a_guest_answers_and_only_a_meeting_that_goes_ahead() {
        for mail in [invited("ada@example.org"), meeting("bea@example.org", "CANCEL")] {
            let shown = mail.opened().invitation.unwrap();
            assert_eq!((shown.answers, shown.notes.len()), (None, 1));
            let refused = mail
                .store
                .answer_invitation(mail.message, InvitationAnswer::Accepted);
            assert!(matches!(refused, Err(MailError::CannotDo { .. })));
            let account = mail.store.lock().accounts().unwrap()[0].id;
            assert!(mail.store.lock().drafts_to_send(account).unwrap().is_empty());
        }
    }

    #[test]
    fn a_meeting_ends_only_after_it_starts_and_on_its_last_day() {
        let end = |starts: &str, last: &str| {
            let moment = |text: &str| text.parse::<Moment>().unwrap();
            ends(Some(&moment(starts)), Some(&moment(last)))
        };
        let day = MeetingTime::Day {
            year: 2027,
            month: 1,
            day: 1,
        };
        assert_eq!(end("2026-12-30", "2027-01-02"), Some(day));
        assert_eq!(end("2026-12-30", "2026-12-31"), None);
        assert_eq!(end("2026-12-30T13:00:00Z", "2026-12-30T12:00:00Z"), None);
        assert_eq!(
            end("2026-12-30T13:00:00", "2026-12-30T14:30:00 Mars Standard Time"),
            Some(MeetingTime::Local {
                year: 2026,
                month: 12,
                day: 30,
                hour: 14,
                minute: 30
            })
        );
    }
}
