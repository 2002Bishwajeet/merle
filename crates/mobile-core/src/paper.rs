//! An email as a page to print: what the reader shows of it, between who it is from and the names of its files.

use mail_mime::escape_html;

use crate::reader::{Body, OpenedMessage, PAGE_END, PAGE_START};

/// Holds beside any policy the page has, and of two only what both allow loads: no remote image gets on the paper.
const POLICY: &str = "<meta http-equiv=\"Content-Security-Policy\" \
                      content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\">";
/// Keeps an email's layers, margins and floats to itself. The sanitiser leaves no `section`, so nothing closes it.
const HOLDER: &str = "<section style=\"display:flow-root;position:relative;z-index:0\">";
/// What Merle says around the email, above anything in it.
const OURS: &str =
    "position:relative;z-index:1;background:#fff;color:#000;font:14px/1.5 system-ui,sans-serif";

/// The page `message` prints on, or `None` before its text is on this phone. The app gives the words in its own
/// language: the `subject` or what it says without one, when it was `sent`, and a line for each of its `files`.
#[uniffi::export]
pub fn paper_page(
    message: OpenedMessage,
    subject: &str,
    sent: Option<String>,
    files: &[String],
) -> Option<String> {
    let sender = match &message.sender {
        person if person.name == person.email => person.email.clone(),
        person => format!("{} <{}>", person.name, person.email),
    };
    let about = lines([Some(sender), message.recipients, sent].iter().flatten());
    let head = format!(
        "<div style=\"{OURS};margin:0 0 16px;padding:0 0 12px;border-bottom:1px solid #999\">\
         <h1 style=\"margin:0;padding:0 0 8px;font:600 22px/1.3 system-ui,sans-serif\">{}</h1>{about}</div>",
        escape_html(subject)
    );
    let foot = match files.is_empty() {
        true => String::new(),
        false => format!(
            "<div style=\"{OURS};margin:16px 0 0;padding:12px 0 0;border-top:1px solid #999\">{}</div>",
            lines(files)
        ),
    };
    match message.body {
        Body::NotDownloaded => None,
        Body::Text { paragraphs } => {
            let text: String = paragraphs
                .iter()
                .map(|paragraph| format!("<p>{}</p>", escape_html(paragraph)))
                .collect();
            Some(format!(
                "<!doctype html><html><head><meta charset=\"utf-8\">{POLICY}\
                 <style>body{{margin:0;color:#000;font:16px/1.5 system-ui,sans-serif;overflow-wrap:break-word}}\
                 p{{white-space:pre-wrap}}</style>{PAGE_START}{head}{text}{foot}{PAGE_END}"
            ))
        }
        Body::Html { page } => {
            let (its_head, its_body) = page.strip_suffix(PAGE_END)?.split_once(PAGE_START)?;
            Some(format!(
                "{its_head}{POLICY}{PAGE_START}{head}{HOLDER}{its_body}</section>{foot}{PAGE_END}"
            ))
        }
    }
}

fn lines<'a>(of: impl IntoIterator<Item = &'a String>) -> String {
    let lines: Vec<String> = of.into_iter().map(|line| escape_html(line)).collect();
    lines.join("<br>")
}

#[cfg(all(test, feature = "sample"))]
mod tests {
    use super::*;
    use crate::testing::received;

    fn printed(message: &str) -> String {
        let message = received(message).opened();
        let files: Vec<String> = message.attachments.iter().map(|file| file.name.clone()).collect();
        paper_page(message, "Paid & <done>", Some("Friday".to_owned()), &files).unwrap()
    }

    /// `parts` are on `page` in this order.
    fn shows(page: &str, parts: &[&str]) {
        let mut rest = page;
        for part in parts {
            rest = rest
                .split_once(part)
                .unwrap_or_else(|| panic!("no {part} in {rest}"))
                .1;
        }
    }

    #[test]
    fn plain_text_is_printed_under_who_wrote_it_and_nothing_a_sender_writes_is_markup() {
        let page = printed(
            "From: \"Ada <b>\" <ada@example.org>\r\nTo: Grace <grace@example.org>, bea@example.org\r\nSubject: x\r\n\r\n\
             <script>1 < 2</script>\r\n",
        );
        shows(
            &page,
            &[
                POLICY,
                PAGE_START,
                "Paid &amp; &lt;done&gt;",
                "Ada &lt;b&gt; &lt;ada@example.org&gt;<br>To Grace and you<br>Friday",
                "<p>&lt;script&gt;1 &lt; 2&lt;/script&gt;</p>",
                PAGE_END,
            ],
        );
        assert!(!page.contains("<script"), "{page}");
        assert!(!page.contains("border-top"), "files without any: {page}");
    }

    #[test]
    fn an_html_email_is_held_between_who_it_is_from_and_its_files_and_loads_nothing() {
        let message = received(
            "From: ada@example.org\r\nTo: bea@example.org\r\nSubject: x\r\nContent-Type: text/html\r\n\r\n\
             <section></body></html><p>Hello</p><img src=\"https://example.org/seen.png\"></section>\r\n",
        );
        let opened = message.store.open_message(message.message, true).unwrap();
        let Body::Html { page: shown } = &opened.body else {
            panic!("{:?}", opened.body)
        };
        assert!(
            shown.contains("img-src data: https:") && !shown.contains("section"),
            "{shown}"
        );
        let page = paper_page(opened, "x", None, &["Notes.pdf, 84 KB".to_owned()]).unwrap();
        shows(
            &page,
            &[
                POLICY,
                PAGE_START,
                ">ada@example.org</div>",
                HOLDER,
                "Hello",
                "</section>",
                "Notes.pdf, 84 KB",
                PAGE_END,
            ],
        );
        assert_eq!(page.matches("section>").count(), 1);
    }

    #[test]
    fn an_email_without_its_text_does_not_print() {
        let mut message =
            received("From: ada@example.org\r\nTo: bea@example.org\r\nSubject: x\r\n\r\nHello\r\n").opened();
        message.body = Body::NotDownloaded;
        assert_eq!(paper_page(message, "x", None, &[]), None);
    }
}
