//! Printing the message in the reader or its whole conversation, and saving the message as a PDF
//! (#828). The pages are made from the stored messages off the UI thread, then go to the system's
//! print dialog or into a file. Those of encrypted mail are readable by anyone, which the user is
//! told first.

use std::collections::HashSet;
use std::sync::Arc;

use engine::{Address, Envelope, MessageId};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{App, AppContext as _, SharedString, Window};
use jiff::tz::TimeZone;
use mail_mime::display_address;
use mail_render::{Bytes, PrintedBody, Printout, Sheet, Words};
use mail_store::StoredMessage;

use crate::attachments::{File, download_dir, sanitize_filename};
use crate::mail::Bodies;
use crate::openpgp::Readable;
use crate::reader::{Body, Parsed};
use crate::texts::paragraph;
use crate::{format, labels};

/// Where the pages go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum To {
    Printer,
    File,
}

/// What is printed.
pub(crate) struct Job {
    pub(crate) bodies: Bodies,
    /// In the order they are printed.
    pub(crate) messages: Vec<StoredMessage>,
    /// The inline images of the message the reader shows, which it may have fetched for it.
    pub(crate) shown: (MessageId, Arc<[Option<Bytes>]>),
    pub(crate) zone: TimeZone,
}

/// The PDF of a [`Job`].
#[derive(Clone)]
pub(crate) struct Pages {
    title: String,
    pub(crate) pdf: Bytes,
    /// It holds the text of mail that was encrypted.
    decrypted: bool,
    conversation: bool,
}

impl Job {
    /// Reads the messages and lays them out on `sheet`, one at a time. Call it off the UI thread.
    pub(crate) fn pages(&self, sheet: Sheet) -> Result<Pages, String> {
        if let [message] = &self.messages[..]
            && !message.body_fetched
        {
            return Err(text!("print.not_downloaded").into());
        }
        let subject = self.messages.first().map(|message| &message.envelope.subject);
        let title = labels::subject(subject.and_then(|subject| subject.as_deref()));
        let mut decrypted = false;
        let printouts = self.printouts().map(|(printout, was_encrypted)| {
            decrypted |= was_encrypted;
            printout
        });
        let (attachments, cut) = (text!("print.attachments"), text!("print.cut"));
        let words = Words {
            attachments: &attachments,
            cut: &cut,
        };
        let pdf = mail_render::print(&title, sheet, words, printouts).map_err(|error| error.to_string())?;
        Ok(Pages {
            title,
            pdf: pdf.into(),
            decrypted,
            conversation: self.messages.len() > 1,
        })
    }

    /// The messages as they are printed, each with whether it was decrypted for that. The history one quotes
    /// at its end is left out only when the message it answers was printed above it, and it surely holds no
    /// answers between the quoted lines.
    fn printouts(&self) -> impl Iterator<Item = (Printout, bool)> {
        let mut above = HashSet::new();
        self.messages.iter().map(move |message| {
            let envelope = &message.envelope;
            let answered = envelope.in_reply_to.as_ref().or(envelope.references.last());
            let quote_is_above = answered.is_some_and(|answered| above.contains(answered));
            let read = self.bodies.open(message.id);
            if let Ok(Some(readable)) = &read
                && readable.trust.undecryptable.is_none()
            {
                above.extend(envelope.message_id.as_ref());
            }
            self.printout(message, read, quote_is_above)
        })
    }

    fn printout(
        &self,
        message: &StoredMessage,
        read: Result<Option<Readable>, String>,
        quote_is_above: bool,
    ) -> (Printout, bool) {
        let (parsed, decrypted) = match read {
            Ok(Some(readable)) => (
                Body::read(&readable.raw, readable.message),
                readable.trust.encrypted && readable.trust.undecryptable.is_none(),
            ),
            Ok(None) => (Body::text(text!("print.left_out")).into(), false),
            Err(error) => (Body::text(text!("print.unreadable", error = error)).into(), false),
        };
        let Parsed {
            body,
            attachments,
            history_marked,
            ..
        } = parsed;
        let images = match self.shown.0 == message.id && !self.shown.1.is_empty() {
            true => &self.shown.1,
            false => &attachments.images,
        };
        let printout = Printout {
            subject: labels::subject(message.envelope.subject.as_deref()),
            header: header(&message.envelope, &self.zone),
            body: printed_body(body, images, quote_is_above && history_marked),
            attachments: attachments
                .files
                .iter()
                .filter(|file| file.inline.is_none())
                .map(File::name)
                .collect(),
        };
        (printout, decrypted)
    }
}

/// The lines under the subject, those with nothing to say left out.
fn header(envelope: &Envelope, zone: &TimeZone) -> Vec<(String, String)> {
    let people = |people: &[Address]| {
        let people: Vec<String> = people.iter().map(display_address).collect();
        people.join(", ")
    };
    let lines = [
        (text!("mail.from"), people(&envelope.from)),
        (text!("mail.to"), people(&envelope.to)),
        (text!("mail.cc"), people(&envelope.cc)),
        (
            text!("mail.date"),
            envelope
                .date
                .map_or_default(|date| format::sent_in_full(date, zone)),
        ),
    ];
    lines
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (name.into(), value))
        .collect()
}

/// `body` to print, without the quoted history at its end when `cut_history`.
fn printed_body(body: Body, images: &[Option<Bytes>], cut_history: bool) -> PrintedBody {
    match body {
        Body::Html { html, unquoted } => PrintedBody::Html {
            html: unquoted.filter(|_| cut_history).unwrap_or(html),
            images: images.to_vec(),
        },
        Body::Text { text, quote_start } => PrintedBody::Text(match quote_start {
            Some(start) if cut_history => text[..start].trim_end().to_owned(),
            _ => text.to_string(),
        }),
        other => PrintedBody::Text(other.notice().map_or_default(|notice| notice.to_string())),
    }
}

/// Gives `pages` to the printer or a file, for those of encrypted mail once the user agrees.
pub(crate) fn hand_over(pages: Pages, to: To, window: &mut Window, cx: &mut App) {
    if !pages.decrypted {
        return send(pages, to, window, cx);
    }
    let (title, readable, ok) = match to {
        To::Printer => (
            text!("print.ask", subject = pages.title),
            text!("print.paper_readable"),
            text!("menu.print"),
        ),
        To::File => (
            text!("print.ask_pdf", subject = pages.title),
            text!("print.pdf_readable"),
            text!("menu.save_pdf"),
        ),
    };
    let encrypted = match pages.conversation {
        true => text!("print.conversation_encrypted"),
        false => text!("print.message_encrypted"),
    };
    let warning: SharedString = paragraph(&[encrypted, readable]).into();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let pages = pages.clone();
        alert
            .title(title.clone())
            .description(warning.clone())
            .ok_text(ok.clone())
            .cancel_text(text!("dialog.cancel"))
            .show_cancel(true)
            .on_ok(move |_, window, cx| {
                let pages = pages.clone();
                window.defer(cx, move |window, cx| send(pages, to, window, cx));
                true
            })
    });
}

fn send(pages: Pages, to: To, window: &mut Window, cx: &mut App) {
    match to {
        To::Printer => print(pages, window, cx),
        To::File => save(pages, window, cx),
    }
}

fn print(Pages { title, pdf, .. }: Pages, window: &mut Window, cx: &mut App) {
    let printing = crate::desktop::print(title, pdf, window, cx);
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = printing.await {
                cx.update(|window, cx| not_done(To::Printer, &error, window, cx))
                    .ok();
            }
        })
        .detach();
}

/// Asks where to save the PDF, then writes it there.
fn save(Pages { title, pdf, .. }: Pages, window: &mut Window, cx: &mut App) {
    let name = format!("{}.pdf", sanitize_filename(&title));
    let chosen = cx.prompt_for_new_path(&download_dir(), Some(&name));
    window
        .spawn(cx, async move |cx| {
            let notice = match chosen.await {
                Ok(Ok(Some(to))) => {
                    let name = to.file_name().unwrap_or_default().display().to_string();
                    let written = cx.background_spawn(async move { std::fs::write(to, pdf) });
                    match written.await {
                        Ok(()) => text!("print.saved", name = name),
                        Err(error) => text!("print.file_not_saved", name = name, error = error),
                    }
                }
                Ok(Err(error)) => text!("print.file_not_saved", name = name, error = error),
                Ok(Ok(None)) | Err(_) => return,
            };
            cx.update(|window, cx| window.push_notification(notice, cx)).ok();
        })
        .detach();
}

/// Says that the pages couldn't be made or handed over.
pub(crate) fn not_done(to: To, error: &str, window: &mut Window, cx: &mut App) {
    window.push_notification(failure(to, error), cx);
}

fn failure(to: To, error: &str) -> SharedString {
    match to {
        To::Printer => text!("print.not_printed", error = error),
        To::File => text!("print.not_saved", error = error),
    }
}

/// The countries that print on Letter; the others print on A4 (CLDR, "paperSize").
#[cfg(any(test, target_os = "linux"))]
const LETTER: [&str; 14] = [
    "BZ", "CA", "CL", "CO", "CR", "GT", "MX", "NI", "PA", "PH", "PR", "SV", "US", "VE",
];

/// The paper of `locale`, as in "en_US.UTF-8".
#[cfg(any(test, target_os = "linux"))]
pub(crate) fn paper_of(locale: &str) -> Sheet {
    let language = locale.split(['.', '@']).next().unwrap_or_default();
    match language.split_once('_') {
        Some((_, country)) if LETTER.contains(&country) => Sheet::LETTER,
        _ => Sheet::A4,
    }
}

#[cfg(test)]
mod tests {
    use engine::{MailKey, MailboxRole, Uid};
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use mail_store::Store;

    use super::*;
    use crate::desktop::Printed;
    use crate::inbox::tests::Demo;
    use crate::{demo, keys};

    /// The window on `mail`, oldest first, with the message `back` places before the newest open, and what is
    /// printed recorded.
    async fn open(cx: &mut TestAppContext, mail: &[&[u8]], back: usize) -> Demo {
        let demo = Demo::open_on(cx, |store| {
            demo::seed(store, 0).unwrap();
            for raw in mail {
                demo::deliver(store, raw).unwrap();
            }
        })
        .await;
        cx.update(|cx| cx.set_global(Printed::default()));
        show(&demo, cx, back);
        demo
    }

    fn show(demo: &Demo, cx: &mut TestAppContext, back: usize) {
        let key = cx.update(|cx| {
            let mail = demo.mail.read(cx);
            let account = mail.accounts()[0].account.id;
            let mailboxes = mail.store().mailboxes(account).unwrap();
            let inbox = |(_, mailbox): &&(_, engine::Mailbox)| mailbox.role == Some(MailboxRole::Inbox);
            let mailbox = mailboxes.iter().find(inbox).unwrap().0;
            let uids: Vec<Uid> = mail.store().uids(mailbox).unwrap();
            MailKey {
                account,
                mailbox,
                uid: uids[uids.len() - 1 - back],
            }
        });
        cx.update_window(demo.window, |_, window, cx| {
            demo.inbox
                .update(cx, |inbox, cx| inbox.open_message(key, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Picks the item `down` places down in the reader's menu.
    fn pick(demo: &Demo, cx: &mut TestAppContext, down: usize) {
        cx.update_window(demo.window, |_, window, cx| {
            window.render_frame(cx);
            window.click("message-options", cx);
        })
        .unwrap();
        cx.run_until_parked();
        for _ in 0..down {
            demo.press(cx, "down");
        }
        demo.press(cx, "enter");
    }

    fn job(demo: &Demo, cx: &mut TestAppContext, conversation: bool) -> Job {
        let job = cx.update(|cx| demo.inbox.read(cx).print_job(conversation, cx));
        Job {
            zone: TimeZone::UTC,
            ..job.unwrap()
        }
    }

    fn printed(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            let printed = &cx.global::<Printed>().0;
            assert!(printed.iter().all(|(_, pdf)| pdf.starts_with(b"%PDF")));
            printed.iter().map(|(title, _)| title.clone()).collect()
        })
    }

    fn text(printout: &Printout) -> &str {
        match &printout.body {
            PrintedBody::Text(text) => text,
            PrintedBody::Html { .. } => panic!("an HTML body"),
        }
    }

    /// The text of each message `job` prints.
    fn said(job: &Job) -> Vec<String> {
        let printouts = job.printouts();
        printouts
            .map(|(printout, _)| text(&printout).trim().replace("\r\n", "\n"))
            .collect()
    }

    #[gpui_kit::test]
    async fn print_is_in_the_readers_menu_the_palette_and_on_ctrl_p(cx: &mut TestAppContext) {
        let demo = open(cx, &[demo::PHOTOS], 0).await;
        demo.press(cx, keys::PRINT);
        let by_key = printed(cx).len();
        pick(&demo, cx, 1);
        let by_menu = printed(cx).len();
        demo.press(cx, keys::PALETTE);
        cx.update_window(demo.window, |_, window, cx| window.input("print…", cx))
            .unwrap();
        cx.run_until_parked();
        demo.press(cx, "enter");
        assert_eq!((by_key, by_menu), (1, 2));
        assert_eq!(printed(cx), ["Photos from Lisbon"; 3]);
    }

    #[gpui_kit::test]
    async fn save_as_pdf_writes_the_message_where_the_user_says(cx: &mut TestAppContext) {
        let demo = open(cx, &[demo::PHOTOS], 0).await;
        let directory = tempfile::tempdir().unwrap();
        let chosen = directory.path().join("photos.pdf");
        pick(&demo, cx, 2);
        let to = chosen.clone();
        cx.simulate_new_path_selection(move |_| Some(to));
        cx.run_until_parked();
        assert!(std::fs::read(chosen).unwrap().starts_with(b"%PDF"));
        assert_eq!(printed(cx), [""; 0]);
    }

    #[gpui_kit::test]
    async fn a_printed_message_carries_its_header_and_attachments(cx: &mut TestAppContext) {
        let demo = open(cx, &[demo::PHOTOS], 0).await;
        let mut job = job(&demo, cx, false);
        // The demo mailbox gives a message the time it is delivered at.
        job.messages[0].envelope.date = mail_mime::parse(demo::PHOTOS).envelope.date;
        let (printout, decrypted) = job.printouts().next().unwrap();
        assert!(!decrypted);
        assert_eq!(printout.subject, "Photos from Lisbon");
        assert_eq!(
            printout.header,
            [
                ("From".to_owned(), "Grace Hopper <grace@example.org>".to_owned()),
                ("To".to_owned(), "Ada Lovelace <ada@example.org>".to_owned()),
                ("Date".to_owned(), "Tuesday 16 December 2025, 13:00".to_owned()),
            ]
        );
        assert_eq!(
            printout.attachments,
            [
                "lisbon-sunset.jpg",
                "harbour.png",
                "weekend-plan.csv",
                "agenda.pdf",
                "sync-photos.sh"
            ]
        );
        let PrintedBody::Html { images, .. } = &printout.body else {
            panic!("a plain text body");
        };
        assert!(
            images.iter().any(Option::is_some),
            "the banner in the message is printed"
        );
    }

    #[gpui_kit::test]
    async fn print_prints_the_open_message_and_print_conversation_all_of_them(cx: &mut TestAppContext) {
        let first = b"From: Grace Hopper <grace@example.org>\r\nTo: demo1@example.org\r\n\
            Cc: Alan Turing <alan@example.org>\r\nSubject: Dinner\r\nMessage-ID: <1@example.org>\r\n\
            Date: Tue, 16 Dec 2025 13:00:00 +0000\r\n\r\nShall we eat at eight?\r\n";
        let second = b"From: Alan Turing <alan@example.org>\r\nTo: demo1@example.org\r\n\
            Subject: Re: Dinner\r\nMessage-ID: <2@example.org>\r\nIn-Reply-To: <1@example.org>\r\n\
            References: <1@example.org>\r\nDate: Tue, 16 Dec 2025 14:00:00 +0000\r\n\r\n\
            Eight is fine.\r\n\r\nOn Tue, Grace Hopper wrote:\r\n> Shall we eat at eight?\r\n";
        let demo = open(cx, &[first, second], 1).await;
        let one = job(&demo, cx, false);
        let all = job(&demo, cx, true);
        assert_eq!(said(&one), ["Shall we eat at eight?"]);
        assert_eq!(said(&all), ["Shall we eat at eight?", "Eight is fine."]);
        assert_eq!(
            all.printouts().next().unwrap().0.header[2],
            ("Cc".to_owned(), "Alan Turing <alan@example.org>".to_owned())
        );

        show(&demo, cx, 0);
        let quoted = &said(&job(&demo, cx, false))[0];
        assert!(quoted.ends_with("> Shall we eat at eight?"), "{quoted:?}");
        pick(&demo, cx, 2);
        assert_eq!(
            printed(cx),
            ["Dinner"],
            "the conversation is called after its first"
        );
    }

    /// The window on a thread whose messages each lie in a mailbox and answer an earlier one by its place,
    /// with the newest in the Inbox open.
    async fn open_thread(cx: &mut TestAppContext, mail: &[(MailboxRole, usize, &str)]) -> Demo {
        let demo = Demo::open_on(cx, |store| {
            demo::seed(store, 0).unwrap();
            for (at, (role, answers, body)) in mail.iter().enumerate() {
                let kind = if body.starts_with('<') { "html" } else { "plain" };
                let raw = format!(
                    "From: grace@example.org\r\nSubject: Re: Dinner\r\nMessage-ID: <{}@example.org>\r\n\
                     In-Reply-To: <{answers}@example.org>\r\nContent-Type: text/{kind}\r\n\r\n{body}\r\n",
                    at + 1
                );
                demo::deliver_in(store, *role, raw.as_bytes()).unwrap();
            }
        })
        .await;
        cx.update(|cx| cx.set_global(Printed::default()));
        show(&demo, cx, 0);
        demo
    }

    #[gpui_kit::test]
    async fn a_conversation_is_printed_from_every_mailbox_and_loses_no_text(cx: &mut TestAppContext) {
        let first = "At eight?\n\nAda wrote:\n> Dinner tomorrow?";
        let answers_a_deleted_one = "A pity.\n\nAlan wrote:\n> I can't come.";
        let mail = [
            (MailboxRole::Inbox, 0, first),
            (
                MailboxRole::Sent,
                1,
                "Eight is fine.\n\nGrace wrote:\n> At eight?",
            ),
            (MailboxRole::Trash, 1, "I can't come."),
            (MailboxRole::Drafts, 1, "Or nine?"),
            (MailboxRole::Inbox, 2, "See you.\n\nAda wrote:\n> Eight is fine."),
            (MailboxRole::Inbox, 3, answers_a_deleted_one),
        ];
        let demo = open_thread(cx, &mail).await;
        assert_eq!(
            said(&job(&demo, cx, true)),
            [first, "Eight is fine.", "See you.", answers_a_deleted_one]
        );
    }

    #[gpui_kit::test]
    async fn answers_between_the_lines_outlook_quotes_are_printed(cx: &mut TestAppContext) {
        let text = "See below.\n\n-----Original Message-----\nFrom: Ada\n\nWho cooks?\nI do.";
        let html = "<p>See below.</p><div id=divRplyFwdMsg><b>From:</b> Grace</div>\
            <p>Who cooks?</p><p>We both do.</p>";
        let marked = "<p>Good.</p><blockquote type=cite><p>We both do.</p></blockquote>";
        let mail = [
            (MailboxRole::Inbox, 0, "Who cooks?"),
            (MailboxRole::Inbox, 1, text),
            (MailboxRole::Inbox, 2, html),
            (MailboxRole::Inbox, 3, marked),
        ];
        let demo = open_thread(cx, &mail).await;
        let job = job(&demo, cx, true);
        let said: Vec<String> = job
            .printouts()
            .map(|(printout, _)| match printout.body {
                PrintedBody::Text(text) => text.trim().replace("\r\n", "\n"),
                PrintedBody::Html { html, .. } => mail_mime::html_to_text(&html.html),
            })
            .collect();
        assert_eq!(said[1], text);
        assert!(said[2].contains("We both do."), "{:?}", said[2]);
        assert_eq!(said[3].trim(), "Good.", "a marked quote is still left out");
    }

    #[gpui_kit::test]
    async fn a_reply_in_sent_makes_a_conversation_to_print(cx: &mut TestAppContext) {
        let mail = [
            (MailboxRole::Inbox, 0, "At eight?"),
            (MailboxRole::Sent, 1, "Eight is fine."),
        ];
        let demo = open_thread(cx, &mail).await;
        pick(&demo, cx, 2);
        assert_eq!(printed(cx).len(), 1, "the menu has Print conversation…");
    }

    #[gpui_kit::test]
    async fn a_message_that_is_not_downloaded_is_not_printed(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store| {
            demo::seed(store, 0).unwrap();
            demo::announce(store, demo::UNDOWNLOADED).unwrap();
        })
        .await;
        cx.update(|cx| cx.set_global(Printed::default()));
        show(&demo, cx, 0);
        demo.press(cx, keys::PRINT);
        assert_eq!(printed(cx), [""; 0]);
        assert!(job(&demo, cx, false).pages(Sheet::A4).is_err());
    }

    #[gpui_kit::test]
    async fn printing_a_decrypted_message_asks_first(cx: &mut TestAppContext) {
        let demo = Demo::open_on(cx, |store: &mut Store| {
            demo::seed(store, 0).unwrap();
            for raw in crate::openpgp::tests::encrypted_with_picture(store, "https://example.org/a.png") {
                demo::deliver(store, &raw).unwrap();
            }
        })
        .await;
        cx.update(|cx| cx.set_global(Printed::default()));
        for (back, answer, expected) in [(1, "cancel", 0), (1, "ok", 1), (0, "ok", 2)] {
            show(&demo, cx, back);
            let before = printed(cx).len();
            demo.press(cx, keys::PRINT);
            let asked = cx
                .update_window(demo.window, |_, window, cx| window.has_active_dialog(cx))
                .unwrap();
            assert!(asked && printed(cx).len() == before, "message {back} back");
            cx.update_window(demo.window, |_, window, cx| {
                window.render_frame(cx);
                window.click(answer, cx);
            })
            .unwrap();
            cx.run_until_parked();
            assert_eq!(printed(cx).len(), expected, "{answer} for message {back} back");
        }
    }

    #[test]
    fn a_failure_says_whether_it_was_to_be_printed_or_saved() {
        assert_eq!(
            [To::Printer, To::File].map(|to| failure(to, "it isn't downloaded yet")),
            [
                "The message wasn't printed: it isn't downloaded yet.",
                "The message wasn't saved: it isn't downloaded yet."
            ]
        );
    }

    #[test]
    fn the_paper_follows_the_locale() {
        for (locale, sheet) in [
            ("en_US.UTF-8", Sheet::LETTER),
            ("es_MX", Sheet::LETTER),
            ("fr_CA.UTF-8@euro", Sheet::LETTER),
            ("en_IN.UTF-8", Sheet::A4),
            ("de_DE@euro", Sheet::A4),
            ("C.UTF-8", Sheet::A4),
            ("", Sheet::A4),
        ] {
            assert_eq!(paper_of(locale), sheet, "{locale}");
        }
    }
}
