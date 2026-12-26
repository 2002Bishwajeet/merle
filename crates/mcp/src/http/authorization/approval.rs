//! The page where the owner approves or rejects what agents ask to send (docs/SECURITY-SERVER.md, AGENT-4 and
//! AGENT-5). Signing in opens a short session that reads and rejects. Approving takes a passkey once more, over a
//! challenge made from everything that one send sends.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use engine::{Address, INLINE_TYPES, LocalDraft};
use hyper::header::{
    CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, COOKIE, HeaderMap, HeaderName, HeaderValue, SET_COOKIE,
};
use hyper::{Method, StatusCode};
use mail_mime::{
    Draft, build_message, image_texts, parse, sanitize_html, shown_address, with_image_sources,
    with_part_contents,
};
use mail_service::approval;
use mail_store::{AgentSendState, QueuedSend, SendDigest, Store, new_secret};
use ring::digest::{Context, SHA256};
use ring::hmac;
use serde::Deserialize;
use serde_json::Value;

use super::super::limits::Once;
use super::super::passkey::{Ceremony, Shown};
use super::super::{Answer, only, says};
use super::{
    Authorization, CHALLENGE_LASTS, HTML, NOT_SIGNED_IN, Outcome, Refused, from_page, json, lock, problem,
    sent,
};
pub(super) use crate::server::APPROVAL_PAGE as PAGE;

/// How long the owner reads and rejects after signing in, whatever they do meanwhile.
const SESSION_LASTS: Duration = Duration::from_secs(10 * 60);
pub(super) const MAIL: &str = "/approve/mail";
pub(super) const QUOTE: &str = "/approve/quote";
pub(super) const FILE: &str = "/approve/file";
const SESSION: &str = "__Host-merle-approvals";
const PAGE_TOKEN: HeaderName = HeaderName::from_static("x-merle-token");

const APPROVE: &str = include_str!("../pages/approve.html");
/// As for Merle's other pages, and it shows the mail itself in a frame.
const APPROVE_POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
     connect-src 'self'; frame-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'";
/// What the mail may do: nothing but look as it does (REQ-18).
const MAIL_POLICY: &str = "sandbox; default-src 'none'; img-src data:; style-src 'unsafe-inline'; \
     form-action 'none'; base-uri 'none'; frame-ancestors 'self'";
const FILE_POLICY: &str = "sandbox; default-src 'none'; frame-ancestors 'none'";

/// Before the HTML of a mail, which has no styles of its own for text it says nothing of.
const MAIL_START: &str =
    "<!doctype html><style>body { margin: 16px; font: 14px/1.5 system-ui, sans-serif }</style>";

const SESSION_ENDED: &str = "You signed in too long ago. Load the page again.";
const NOT_APPROVED: &str = "The passkey didn't approve this email, so it still waits. Try again.";
const CHANGED: &str =
    "This email is not what the agent asked to send any more, so it can't be approved. Reject it.";
const DECIDED: &str = "This email was answered already, or its time is over.";

pub(super) struct Approvals {
    /// The passkey that opened each session.
    sessions: Mutex<Once<u64>>,
    /// What each open challenge approves.
    challenges: Mutex<Once<(u64, SendDigest)>>,
}

impl Approvals {
    pub(super) const fn new() -> Approvals {
        Approvals {
            sessions: Mutex::new(Once::new(SESSION_LASTS)),
            challenges: Mutex::new(Once::new(CHALLENGE_LASTS)),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        lock(&self.sessions).is_empty() && lock(&self.challenges).is_empty()
    }

    pub(super) fn forget_old(&self, now: Instant) {
        lock(&self.sessions).forget_old(now);
        lock(&self.challenges).forget_old(now);
    }
}

/// The method each of the page's own paths takes.
pub(super) fn method(path: &str) -> Option<Method> {
    match path {
        PAGE | "/approve.js" | MAIL | QUOTE | FILE => Some(Method::GET),
        "/approve/sign-in" | "/approve/sign-out" | "/approve/waiting" | "/approve/challenge"
        | "/approve/decide" => Some(Method::POST),
        _ => None,
    }
}

impl Authorization {
    pub(super) fn approval_page(&self, source: &str) -> Outcome {
        self.count_stranger(source).map_err(Refused::Stranger)?;
        let page = APPROVE.replace("{challenge}", &self.challenge(source)?);
        let page = sent(HTML, page.replace("{party}", &self.party.id));
        Ok(under(APPROVE_POLICY, page))
    }

    /// The mail, the one it quotes or a file of a send that waits. Reading it changes nothing.
    pub(super) fn show_part(
        &self,
        path: &str,
        query: &str,
        headers: &HeaderMap,
        source: &str,
        admit: impl FnOnce(),
    ) -> Outcome {
        self.owner(headers)?;
        admit();
        let number = |name: &str| {
            let mut fields = form_urlencoded::parse(query.as_bytes());
            fields.find_map(|(field, value)| (field == name).then(|| value.parse::<u64>().ok())?)
        };
        let nothing = || says(StatusCode::NOT_FOUND, "There is nothing here.");
        let mut store = self.store.lock();
        let send = number("send").map(|id| waiting(&store, id));
        let Some(Waiting { send, built, .. }) = send.transpose()?.flatten() else {
            return Ok(nothing());
        };
        if path != FILE {
            let (part, outcome) = if path == MAIL {
                (without_quote(built), "ok")
            } else if quotes(&built) {
                (only_quote(built), "ok, quote")
            } else {
                return Ok(nothing());
            };
            log_read(&mut store, &send, outcome, source)?;
            let html = shown_html(part).unwrap_or_default();
            return Ok(under(MAIL_POLICY, sent(HTML, html)));
        }
        let index = number("file").and_then(|index| usize::try_from(index).ok());
        let Some((index, file)) = index.and_then(|index| Some((index, files(&built).nth(index)?))) else {
            return Ok(nothing());
        };
        log_read(&mut store, &send, &format!("ok, file {index}"), source)?;
        let mut answer = sent("application/octet-stream", file.data.to_vec());
        let name = form_urlencoded::byte_serialize(file.name.as_bytes())
            .collect::<String>()
            .replace('+', "%20");
        let disposition = HeaderValue::try_from(format!("attachment; filename*=UTF-8''{name}"));
        let disposition = disposition.unwrap_or(HeaderValue::from_static("attachment"));
        answer.headers_mut().insert(CONTENT_DISPOSITION, disposition);
        Ok(under(FILE_POLICY, answer))
    }

    /// Answers what the page asks.
    pub(super) fn approvals(
        &self,
        path: &str,
        headers: &HeaderMap,
        body: &[u8],
        source: &str,
        admit: impl FnOnce(),
    ) -> Outcome {
        if path == "/approve/sign-in" {
            return self.open_session(headers, body, source, admit);
        }
        let session = self.owner(headers)?;
        let token = only(headers, PAGE_TOKEN).and_then(|token| BASE64_URL_SAFE_NO_PAD.decode(token).ok());
        let is_the_pages = token.is_some_and(|token| {
            hmac::verify(&page_key(session), PAGE_TOKEN.as_str().as_bytes(), &token).is_ok()
        });
        if !is_the_pages {
            let refusal = says(StatusCode::FORBIDDEN, "Only a page of this server may ask this.");
            return Err(Refused::Stranger(refusal));
        }
        admit();
        match path {
            "/approve/waiting" => self.show_waiting(body, source),
            "/approve/challenge" => self.challenge_for(body, source),
            "/approve/decide" => self.answer_send(body, source),
            _ => {
                let ended = lock(&self.approvals.sessions).take(session, Instant::now());
                if let Some(passkey) = ended {
                    self.log("sign_out", None, &format!("ok, passkey {passkey}"), source);
                }
                Ok(with_session("", Duration::ZERO, json(StatusCode::OK, &json!({}))))
            }
        }
    }

    fn open_session(&self, headers: &HeaderMap, body: &[u8], source: &str, admit: impl FnOnce()) -> Outcome {
        #[derive(Deserialize)]
        struct SignIn<'a> {
            #[serde(borrow)]
            passkey: Shown<'a>,
        }
        let shown: SignIn = from_page(body)?;
        let passkey = self.signed_in(&shown.passkey)?;
        let passkey = passkey.ok_or_else(|| Refused::Wrong(problem(StatusCode::FORBIDDEN, NOT_SIGNED_IN)))?;
        admit();
        log::info!("the owner signed in with passkey {passkey} to see what agents ask to send");
        self.log("sign_in", None, &format!("ok, passkey {passkey}"), source);
        let now = Instant::now();
        let mut sessions = lock(&self.approvals.sessions);
        if let Some(before) = session_in(headers) {
            sessions.take(before, now);
        }
        let session = sessions.give(source, passkey, now)?;
        let signed = hmac::sign(&page_key(session.expose()), PAGE_TOKEN.as_str().as_bytes());
        let token = BASE64_URL_SAFE_NO_PAD.encode(signed);
        let answer = json(StatusCode::OK, &json!({ "token": token }));
        Ok(with_session(session.expose(), SESSION_LASTS, answer))
    }

    /// The session of the owner who sent `headers`, which ends with the passkey that opened it (REQ-16).
    fn owner<'a>(&self, headers: &'a HeaderMap) -> Result<&'a str, Refused> {
        let ended = || problem(StatusCode::UNAUTHORIZED, SESSION_ENDED);
        let session = session_in(headers).ok_or_else(|| Refused::Stranger(ended()))?;
        let opened_by = lock(&self.approvals.sessions)
            .find(session, Instant::now())
            .copied();
        let passkeys = self.store.lock().passkeys()?;
        match opened_by {
            Some(opened_by) if passkeys.iter().any(|passkey| passkey.id == opened_by) => Ok(session),
            _ => Err(Refused::Wrong(ended())),
        }
    }

    /// The send the page asks for, or else the oldest that waits, and how many do.
    fn show_waiting(&self, body: &[u8], source: &str) -> Outcome {
        #[derive(Deserialize)]
        struct Asked {
            send: Option<u64>,
        }
        let asked: Asked = from_page(body)?;
        let (mut store, now) = (self.store.lock(), SystemTime::now());
        let ids = store.waiting_sends(now)?;
        let id = asked.send.filter(|id| ids.contains(id));
        let shown = id.or_else(|| ids.first().copied());
        let answered = match asked.send {
            Some(send) if id.is_none() => store.queued_send(send, now)?,
            _ => None,
        };
        let shown = shown.map(|id| waiting(&store, id)).transpose()?.flatten();
        if let Some(waiting) = &shown {
            log_read(&mut store, &waiting.send, "ok", source)?;
        }
        let shown = shown.map(|waiting| described(&store, waiting));
        Ok(json(
            StatusCode::OK,
            &json!({
                "waiting": ids,
                "send": shown.transpose()?,
                "answered": answered.map(|send| word(send.state)),
            }),
        ))
    }

    /// A challenge that approves the one send the page shows, as it shows it.
    fn challenge_for(&self, body: &[u8], source: &str) -> Outcome {
        #[derive(Deserialize)]
        struct Wanted<'a> {
            send: u64,
            digest: &'a str,
        }
        let wanted: Wanted = from_page(body)?;
        let Some(Waiting { send, digest, .. }) = waiting(&self.store.lock(), wanted.send)? else {
            return Ok(problem(StatusCode::CONFLICT, DECIDED));
        };
        if digest != send.digest || wanted.digest != BASE64_URL_SAFE_NO_PAD.encode(digest) {
            return Ok(problem(StatusCode::CONFLICT, CHANGED));
        }
        let mut bound = Context::new(&SHA256);
        bound.update(new_secret("")?.expose().as_bytes());
        bound.update(&send.id.to_le_bytes());
        bound.update(&digest);
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(bound.finish());
        lock(&self.approvals.challenges).keep(&challenge, source, (send.id, digest), Instant::now());
        let party = &self.party.id;
        Ok(json(
            StatusCode::OK,
            &json!({ "challenge": challenge, "party": party }),
        ))
    }

    fn answer_send(&self, body: &[u8], source: &str) -> Outcome {
        #[derive(Deserialize)]
        struct Decision<'a> {
            send: u64,
            approve: bool,
            #[serde(borrow)]
            passkey: Option<Shown<'a>>,
        }
        let decision: Decision = from_page(body)?;
        let now = SystemTime::now();
        let Some(send) = self.store.lock().queued_send(decision.send, now)? else {
            return Ok(problem(StatusCode::CONFLICT, DECIDED));
        };
        let id = send.id;
        if !decision.approve {
            if !self.store.lock().reject_send(id, now)? {
                return Ok(problem(StatusCode::CONFLICT, DECIDED));
            }
            log::info!("the owner rejected send {id} of the grant {}", send.grant.id);
            self.log_action(&send.client_action("send.reject", "ok", source));
            return self.still_waiting(now);
        }
        let shown = decision.passkey.as_ref();
        let Some((passkey, digest)) = shown.map(|shown| self.approves(id, shown)).transpose()?.flatten()
        else {
            log::warn!("send {id} was not approved: no passkey signed it");
            self.log_action(&send.client_action("send.approve", "refused", source));
            return Err(Refused::Wrong(problem(StatusCode::FORBIDDEN, NOT_APPROVED)));
        };
        let approved = {
            let mut store = self.store.lock();
            match waiting(&store, id)? {
                Some(still) if still.digest != digest => Err(CHANGED),
                Some(_) if store.approve_send(id, &digest, now)? => Ok(()),
                _ => Err(DECIDED),
            }
        };
        if let Err(why) = approved {
            self.log_action(&send.client_action("send.approve", "refused", source));
            return Ok(problem(StatusCode::CONFLICT, why));
        }
        log::info!(
            "the owner approved send {id} of the grant {} with passkey {passkey}",
            send.grant.id
        );
        let outcome = format!("ok, passkey {passkey}");
        self.log_action(&send.client_action("send.approve", &outcome, source));
        self.still_waiting(now)
    }

    /// The sends that wait once one was decided, with nothing of what they say.
    fn still_waiting(&self, now: SystemTime) -> Outcome {
        let waiting = self.store.lock().waiting_sends(now)?;
        Ok(json(StatusCode::OK, &json!({ "waiting": waiting })))
    }

    /// The passkey that signed a challenge made for `send`, and the digest that challenge was made from.
    fn approves(&self, send: u64, shown: &Shown) -> mail_store::Result<Option<(u64, SendDigest)>> {
        let Some(answer) = self.party.read(shown, Ceremony::SignIn) else {
            return Ok(None);
        };
        let made_for = lock(&self.approvals.challenges).take(&answer.challenge, Instant::now());
        let Some((_, digest)) = made_for.filter(|(id, _)| *id == send) else {
            return Ok(None);
        };
        Ok(self.passkey_of(&answer)?.map(|passkey| (passkey, digest)))
    }
}

/// Logs that `source` reads `send`. What isn't logged isn't shown (LOG-2 and LOG-6).
fn log_read(store: &mut Store, send: &QueuedSend, outcome: &str, source: &str) -> mail_store::Result<()> {
    store.log_client_action(&send.client_action("send.read", outcome, source))
}

fn under(policy: &'static str, mut answer: Answer) -> Answer {
    let policy = HeaderValue::from_static(policy);
    answer.headers_mut().insert(CONTENT_SECURITY_POLICY, policy);
    answer
}

/// What makes the token that only a page of `session` has.
fn page_key(session: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, session.as_bytes())
}

/// The only session `headers` carry.
fn session_in(headers: &HeaderMap) -> Option<&str> {
    let lines = headers.get_all(COOKIE).iter();
    let cookies = lines.filter_map(|line| line.to_str().ok());
    let mut sessions = cookies.flat_map(|line| line.split(';')).filter_map(|cookie| {
        let (name, value) = cookie.trim().split_once('=')?;
        (name == SESSION).then_some(value)
    });
    let session = sessions.next()?;
    sessions.next().is_none().then_some(session)
}

/// `answer` with the cookie of REQ-14.
fn with_session(session: &str, lasts: Duration, mut answer: Answer) -> Answer {
    let seconds = lasts.as_secs();
    let cookie = format!("{SESSION}={session}; Path=/; Max-Age={seconds}; Secure; HttpOnly; SameSite=Strict");
    let cookie = HeaderValue::try_from(cookie).ok().map(|mut cookie| {
        cookie.set_sensitive(true);
        (SET_COOKIE, cookie)
    });
    answer.headers_mut().extend(cookie);
    answer
}

/// A send that waits for the owner, and its message as it would go out now.
struct Waiting {
    send: QueuedSend,
    draft: LocalDraft,
    built: Draft,
    digest: SendDigest,
}

fn waiting(store: &Store, id: u64) -> mail_store::Result<Option<Waiting>> {
    let send = store.queued_send(id, SystemTime::now())?;
    let Some(send) = send.filter(|send| send.state == AgentSendState::Pending) else {
        return Ok(None);
    };
    let Some(draft) = store.draft(send.draft)? else {
        return Ok(None);
    };
    let Ok(built) = approval::built(store, &draft) else {
        log::error!("the message of send {id} can't be read");
        return Ok(None);
    };
    let digest = approval::digest(&built, &draft);
    Ok(Some(Waiting {
        send,
        draft,
        built,
        digest,
    }))
}

/// A file that goes out with a message.
struct File<'a> {
    name: &'a str,
    content_type: &'a str,
    data: &'a [u8],
}

/// Every file `built` carries: what is attached, then each image it shows inline, however small it draws it.
fn files(built: &Draft) -> impl Iterator<Item = File<'_>> {
    let attached = built.attachments.iter().map(|file| File {
        name: &file.name,
        content_type: &file.content_type,
        data: &file.data,
    });
    let inline = built.shown_images().map(|image| File {
        name: &image.name,
        content_type: &image.content_type,
        data: &image.data,
    });
    attached.chain(inline)
}

/// What `built` says as it goes out, without its attachments.
fn written(built: Draft) -> Vec<u8> {
    build_message(&Draft {
        attachments: Vec::new(),
        ..built
    })
}

/// Whether the HTML of `built` ends in another mail.
fn quotes(built: &Draft) -> bool {
    built.rich && !(built.quoted.is_empty() && built.quoted_html.is_empty())
}

/// What the agent wrote. The mail it quotes keeps the styles of its sender, which could cover these words, so the
/// page shows the two in separate frames.
fn without_quote(built: Draft) -> Draft {
    Draft {
        quoted: String::new(),
        quoted_html: String::new(),
        ..built
    }
}

fn only_quote(built: Draft) -> Draft {
    Draft {
        text: String::new(),
        written_html: String::new(),
        signature: String::new(),
        ..built
    }
}

/// The HTML of `built` with its own images in it. Their sources are made of nothing the mail says, since its sender
/// names their types. Each is shown once, and again until the repeats are as long as the whole message.
fn shown_html(built: Draft) -> Option<String> {
    let raw = written(built);
    let message = parse(&raw);
    let clean = sanitize_html(message.html.as_deref()?, &message.attachments);
    let own = clean.inline.iter().filter_map(|&index| {
        let image = message.attachments.get(index)?;
        let known = INLINE_TYPES
            .into_iter()
            .find(|known| *known == image.content_type)?;
        Some((index, known, image.part.as_slice()))
    });
    let own: Vec<_> = own.collect();
    let paths: Vec<&[u32]> = own.iter().map(|(.., part)| *part).collect();
    let mut sources = HashMap::new();
    let mut places = own.iter();
    with_part_contents(&raw, &paths, |data| {
        if let (Some((index, known, _)), Some(data)) = (places.next(), data) {
            let source = format!("data:{known};base64,{}", BASE64_STANDARD.encode(data));
            sources.insert(*index, source);
        }
    });
    let (mut shown, mut room) = (HashSet::new(), raw.len());
    let html = with_image_sources(&clean.html, |index| {
        let source = sources.get(&index)?;
        if !shown.insert(index) {
            room = room.checked_sub(source.len())?;
        }
        Some(source)
    });
    Some(format!("{MAIL_START}{html}"))
}

/// Everything of a send that the owner decides on (AGENT-5).
fn described(store: &Store, waiting: Waiting) -> mail_store::Result<Value> {
    let Waiting {
        send,
        draft,
        built,
        digest,
    } = waiting;
    let people = |people: &[Address]| people.iter().map(shown_address).collect::<Vec<_>>();
    let seconds = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let account = store.identities(send.account)?.default_identity().email;
    let account = shown_address(&Address {
        name: None,
        email: account,
    });
    let files = files(&built)
        .map(|file| json!({ "name": file.name, "type": file.content_type, "size": file.data.len() }));
    let mut described = json!({
        "id": send.id,
        "digest": BASE64_URL_SAFE_NO_PAD.encode(digest),
        "changed": digest != send.digest,
        "agent": send.grant.label,
        "client": send.client,
        "source": send.source,
        "asked_at": seconds(send.asked_at),
        "expires_at": seconds(send.expires_at),
        "account": account,
        "from": shown_address(&built.from),
        "reply_to": built.reply_to.as_ref().map(shown_address),
        "to": people(&built.to),
        "cc": people(&built.cc),
        "bcc": people(&draft.bcc),
        "subject": built.subject,
        "image_texts": image_texts(&built.written_html),
        "sign": draft.sign,
        "encrypt": draft.encrypt,
        "files": files.collect::<Vec<_>>(),
        "quotes": quotes(&built),
    });
    let message = parse(&written(built));
    let html = message.html.as_deref();
    // How much of the web's its HTML would load, which is left out.
    let remote = html.map_or(0, |html| {
        sanitize_html(html, &message.attachments).remote_resources.len()
    });
    described["text"] = message.plain_text().into();
    described["has_html"] = html.is_some().into();
    described["remote"] = remote.into();
    Ok(described)
}

/// A send that waits no more, in a word for the page.
const fn word(state: AgentSendState) -> &'static str {
    match state {
        AgentSendState::Pending | AgentSendState::Approved | AgentSendState::Unconfirmed => "approved",
        AgentSendState::Sent => "sent",
        AgentSendState::Rejected => "rejected",
        AgentSendState::Expired => "expired",
        AgentSendState::Returned => "not sent",
    }
}
