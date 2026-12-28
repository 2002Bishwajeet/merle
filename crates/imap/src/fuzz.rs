//! The fuzz target `imap` (`fuzz/`): a [`Session`] talking to a server that says whatever the input holds.

use std::future::pending;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use engine::{Flags, ImapSession, ModSeq, PartBytes, Result, Section, StoreMode, Uid, UidRange, UidValidity};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::Session;

/// Ends a reply: the server sends the next one once the client has read this one.
const END: &[u8] = b"%%\n";
/// Stands in a reply for the tag of the command it answers.
const TAG: &[u8] = b"TAG";

/// Runs a session against the server `input` describes, and returns what the greeting and each
/// call gave. The first line names the calls, a letter each as in [`call`], and may hold a number,
/// the most bytes a read returns. The server's replies follow, the greeting first.
pub fn run(input: &[u8]) -> Vec<Result<()>> {
    let (calls, replies) = split_once(input, b"\n").unwrap_or((input, b""));
    let digits = calls.iter().filter(|byte| byte.is_ascii_digit());
    let read_size = digits.fold(0_usize, |n, digit| {
        n.saturating_mul(10).saturating_add(usize::from(digit - b'0'))
    });
    let server = Server {
        replies,
        tag: Vec::new(),
        unread: Vec::new(),
        read_size: if read_size == 0 { usize::MAX } else { read_size },
    };
    let talk = async {
        let mut session = match Session::start(server).await {
            Ok(session) => session,
            Err(error) => return vec![Err(error)],
        };
        let mut results = vec![Ok(())];
        for &letter in calls {
            if let Some(result) = call(&mut session, letter).await {
                results.push(result);
            }
        }
        results
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a runtime without I/O opens nothing that can fail")
        .block_on(talk)
}

/// The call `letter` names, or `None` for no call.
async fn call(session: &mut Session<Server<'_>>, letter: u8) -> Option<Result<()>> {
    let uid = Uid::new(1)?;
    let uids = UidRange::new(uid, Uid::new(30)?)?;
    let modseq = ModSeq::new(50)?;
    Some(match letter {
        b'l' => session.login("ada", "secret").await,
        b'm' => session.list_mailboxes().await.map(drop),
        b's' => session.select("INBOX").await.map(drop),
        b't' => session.status("INBOX").await.map(drop),
        b'q' => session
            .select_qresync("INBOX", UidValidity::new(7)?, modseq)
            .await
            .map(drop),
        b'f' => session.fetch_summaries(uids).await.map(drop),
        b'u' => session.list_uids().await.map(drop),
        b'g' => session.fetch_flags(uids).await.map(drop),
        b'c' => session.fetch_flags_changed_since(modseq).await.map(drop),
        b'b' => session.fetch_body_chunk(uid, 0, 4096).await.map(drop),
        b'p' => session
            .fetch_part_chunk(uid, &[2], 0, 4096, PartBytes::Decoded)
            .await
            .map(drop),
        b'r' => session.fetch_structures(&[uid]).await.map(drop),
        b'x' => session
            .fetch_sections(
                &[uid],
                &[Section::Header, Section::Mime(vec![2]), Section::Part(vec![2])],
            )
            .await
            .map(drop),
        b'k' => {
            session
                .store_flags(&[uid], StoreMode::Add, &Flags::default())
                .await
        }
        b'v' => session.move_messages(&[uid], "Archive").await,
        b'a' => session.append("Drafts", b"a", &Flags::default()).await.map(drop),
        b'i' => session.idle(Duration::from_secs(60), pending()).await.map(drop),
        _ => return None,
    })
}

struct Server<'a> {
    /// The replies not sent yet, each but the last ended by [`END`].
    replies: &'a [u8],
    /// Of the last command received.
    tag: Vec<u8>,
    unread: Vec<u8>,
    read_size: usize,
}

impl AsyncRead for Server<'_> {
    fn poll_read(self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let server = self.get_mut();
        while server.unread.is_empty() && !server.replies.is_empty() {
            let (mut reply, rest) = split_once(server.replies, END).unwrap_or((server.replies, b""));
            server.replies = rest;
            while let Some((before, after)) = split_once(reply, TAG) {
                server.unread.extend_from_slice(before);
                server.unread.extend_from_slice(&server.tag);
                reply = after;
            }
            server.unread.extend_from_slice(reply);
        }
        let len = server.unread.len().min(server.read_size).min(buf.remaining());
        buf.put_slice(&server.unread[..len]);
        server.unread.drain(..len);
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for Server<'_> {
    /// A command starts with its tag, which starts with a digit; `DONE` and literals don't.
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, sent: &[u8]) -> Poll<io::Result<usize>> {
        if sent.first().is_some_and(u8::is_ascii_digit)
            && let Some((tag, _)) = split_once(sent, b" ")
        {
            tag.clone_into(&mut self.tag);
        }
        Poll::Ready(Ok(sent.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// `bytes` before and after the first `separator`.
fn split_once<'b>(bytes: &'b [u8], separator: &[u8]) -> Option<(&'b [u8], &'b [u8])> {
    let at = bytes
        .windows(separator.len())
        .position(|window| window == separator)?;
    Some((&bytes[..at], &bytes[at + separator.len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seed_is_a_session_whose_calls_succeed() {
        let seeds = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/seeds/imap");
        let mut called = std::collections::BTreeSet::new();
        for seed in std::fs::read_dir(seeds).unwrap() {
            let path = seed.unwrap().path();
            let input = std::fs::read(&path).unwrap();
            let results = run(&input);
            assert!(
                results.iter().all(Result::is_ok),
                "{}: {results:?}",
                path.display()
            );
            let (calls, _) = split_once(&input, b"\n").unwrap();
            called.extend(calls.iter().copied().filter(u8::is_ascii_lowercase));
        }
        assert_eq!(called, b"abcfgiklmpqrstuvx".iter().copied().collect());
    }
}
