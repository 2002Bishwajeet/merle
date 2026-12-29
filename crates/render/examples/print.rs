//! Scratch: prints .eml files to a PDF and says what it took.
#![allow(clippy::print_stdout)]
use std::sync::Arc;
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = args[0].clone();
    let sheet = mail_render::Sheet::A4;
    let printouts = args[1..].iter().map(|path| {
        let raw = std::fs::read(path).unwrap();
        let message = mail_mime::parse(&raw);
        let body = match (&message.html, &message.text) {
            (Some(html), _) => mail_render::PrintedBody::Html { html: Arc::new(mail_mime::sanitize_html(html, &message.attachments)), images: message.attachments.iter().map(|_| None).collect() },
            (None, text) => mail_render::PrintedBody::Text(text.clone().unwrap_or_default()),
        };
        mail_render::Printout {
            subject: message.envelope.subject.clone().unwrap_or_default(),
            header: vec![("From", "Ada Lovelace <ada@example.com>".into()), ("To", "Grace Hopper <grace@example.com>, Alan Turing <alan@example.com>".into()), ("Cc", "Edsger Dijkstra <edsger@example.com>".into()), ("Date", "Tuesday 29 December 2026 at 09:30".into())],
            body,
            attachments: vec!["notes.pdf (12 KB)".into()],
        }
    });
    let started = std::time::Instant::now();
    let pdf = mail_render::print("Test", sheet, printouts).unwrap();
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let peak = status.lines().find(|line| line.starts_with("VmHWM")).unwrap();
    println!("{} bytes, {:?}, {peak}", pdf.len(), started.elapsed());
    std::fs::write(out, pdf).unwrap();
}
