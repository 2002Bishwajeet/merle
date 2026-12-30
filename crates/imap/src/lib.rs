//! [`engine::ImapSession`] over `io-imap` and rustls (ADR-0002).
//!
//! `io-imap` is sans-I/O: every command is a coroutine asking for tags, reads and writes.
//! [`Session`] answers them from a tokio TLS socket.

mod convert;
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzz;
#[cfg(test)]
#[path = "../../engine/tests/shared/uid.rs"]
mod shared_uid;
mod tls;
mod updates;

pub use tls::web_tls;

use std::fmt::Display;
use std::io;
use std::num::{NonZeroU32, NonZeroU64};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use engine::oauth::Grant;
use engine::{
    Account, Credential, Error, FlagUpdate, Flags, IdleEvent, ImapSession, Mailbox, MessageStructure,
    MessageSummary, Messages, ModSeq, PartBytes, Query, Result, Secret, Section, StoreMode, SyncState,
    TlsMode, Uid, UidRange, UidValidity,
};
use io_imap::client::{ImapClientAsync, ImapClientError};
use io_imap::codec::fragmentizer::Fragmentizer;
use io_imap::coroutine::{ImapCoroutine, ImapCoroutineState, ImapYield};
use io_imap::rfc2177::idle::{ImapIdle, ImapIdleError, ImapIdleOptions, ImapIdleYield};
use io_imap::rfc3501::append::ImapMessageAppendOptions;
use io_imap::rfc3501::copy::ImapMessageCopyOptions;
use io_imap::rfc3501::fetch::ImapMessageFetchOptions;
use io_imap::rfc3501::login::ImapLoginOptions;
use io_imap::rfc3501::search::ImapMessageSearchOptions;
use io_imap::rfc3501::select::ImapMailboxSelectOptions;
use io_imap::rfc3501::store::{ImapMessageStoreOptions, ImapMessageStoreSilent};
use io_imap::rfc6851::r#move::ImapMessageMoveOptions;
use io_imap::rfc7628::auth_oauthbearer::{ImapAuthOauthbearerError, ImapAuthOauthbearerOptions};
use io_imap::sasl::auth_xoauth2::{ImapAuthXoauth2Error, ImapAuthXoauth2Options};
use io_imap::send::ImapFetchPartial;
use io_imap::types::auth::AuthMechanism;
use io_imap::types::command::{FetchModifier, SelectParameter};
use io_imap::types::core::{AString, Atom, TagGenerator, Vec1};
use io_imap::types::extensions::enable::CapabilityEnable;
use io_imap::types::fetch::{
    MacroOrMessageDataItemNames, MessageDataItem, MessageDataItemName, Section as ImapSection,
};
use io_imap::types::flag::StoreType;
use io_imap::types::mailbox::Mailbox as ImapMailbox;
use io_imap::types::response::{Capability, StatusKind};
use io_imap::types::search::SearchKey;
use io_imap::types::sequence::{SeqOrUid, Sequence, SequenceSet};
use io_imap::types::status::StatusDataItemName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;

use crate::convert::{Fetched, summary_fields};
use crate::updates::Updates;

const READ_BUFFER: usize = 16 * 1024;
/// Largest single response line plus literal; bounds what a body chunk may ask for.
const MAX_RESPONSE: u32 = 100 * 1024 * 1024;
/// How long the server may stay silent in the middle of a command, or not take what is sent, before
/// the connection counts as dead: long enough to search a large mailbox.
const ANSWER: Duration = Duration::from_secs(120);
/// How long the server has to complete IDLE after DONE before the connection counts as dead.
const DONE_ANSWER: Duration = Duration::from_secs(10);

/// One IMAP connection, over implicit TLS unless built on another stream.
pub struct Session<S = TlsStream<TcpStream>> {
    conn: Connection<S>,
    capabilities: Vec<Capability<'static>>,
    selected: Option<String>,
    keywords_allowed: bool,
}

type Wake<'a> = Pin<&'a mut (dyn Future<Output = ()> + Send + 'a)>;

struct Idling<'a> {
    done: &'a AtomicBool,
    deadline: Instant,
    wake: Wake<'a>,
}

struct Connection<S> {
    stream: S,
    fragmentizer: Fragmentizer,
    tags: TagGenerator,
    updates: Updates,
}

impl Session {
    /// Connects with TLS from the first byte (port 993) and reads the greeting.
    pub async fn connect(host: &str, port: u16, tls: Arc<ClientConfig>) -> Result<Self> {
        let server_name = ServerName::try_from(host.to_owned()).map_err(|e| Error::Network(e.to_string()))?;
        let tcp = TcpStream::connect((host, port)).await.map_err(network)?;
        // A synchronising literal is written in pieces after the server's continuation; with
        // Nagle on, the last piece waits for a delayed ACK (~40 ms per APPEND on Linux).
        tcp.set_nodelay(true).map_err(network)?;
        let stream = TlsConnector::from(tls)
            .connect(server_name, tcp)
            .await
            .map_err(handshake)?;
        Self::start(stream).await
    }
}

/// How long a server gets to accept a connection and a login before [`sign_in`] gives up.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Opens a session to `account`'s server and signs in with `credential`, or fails with
/// [`Error::Network`] once `timeout` has passed without that finishing: a connection cut without
/// either end noticing stays silent forever. Only implicit TLS is supported; another
/// [`TlsMode`] is refused before connecting, also as [`Error::Network`].
pub async fn sign_in(
    account: &Account,
    credential: &Credential,
    tls: Arc<ClientConfig>,
    timeout: Duration,
) -> Result<Session> {
    if account.tls != TlsMode::Implicit {
        return Err(Error::Network(
            "only IMAP over TLS (port 993) is supported".into(),
        ));
    }
    let signing_in = async {
        let mut session = Session::connect(&account.host, account.port, tls).await?;
        session.sign_in_with(account, credential).await?;
        Ok(session)
    };
    tokio::time::timeout(timeout, signing_in)
        .await
        .unwrap_or_else(|_| Err(Error::Network(format!("no answer within {timeout:?}"))))
}

/// `grant`'s access token, from a thread that may block while it is refreshed.
async fn access_token(grant: &Grant) -> Result<Secret> {
    let grant = grant.clone();
    tokio::task::spawn_blocking(move || grant.access_token())
        .await
        .map_err(|e| Error::Network(e.to_string()))?
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Session<S> {
    /// Signs in as `account` with its password, or with an OAuth access token (RFC 7628
    /// OAUTHBEARER where the server offers it, else Google's XOAUTH2). A token the server
    /// refuses is refreshed and tried once more.
    pub async fn sign_in_with(&mut self, account: &Account, credential: &Credential) -> Result<()> {
        let grant = match credential {
            Credential::Password(password) => {
                return self.login(&account.username, password.expose()).await;
            }
            Credential::OAuth(grant) => grant,
        };
        if self.capabilities.is_empty() {
            self.capabilities = self.conn.capability().await.map_err(error)?;
        }
        let token = access_token(grant).await?;
        match self.authenticate(account, token.expose()).await {
            Err(Error::Auth(_)) => {
                grant.refused();
                let token = access_token(grant).await?;
                self.authenticate(account, token.expose()).await
            }
            signed_in => signed_in,
        }
    }

    async fn authenticate(&mut self, account: &Account, token: &str) -> Result<()> {
        let initial_request = self.capabilities.contains(&Capability::SaslIr);
        let offered = |mechanism| self.capabilities.contains(&Capability::Auth(mechanism));
        let capabilities = if offered(AuthMechanism::OAuthBearer) {
            let opts = ImapAuthOauthbearerOptions {
                initial_request,
                ensure_capabilities: true,
                auto_id: None,
            };
            self.conn
                .auth_oauthbearer(&account.username, &account.host, account.port, token, opts)
                .await
        } else {
            let opts = ImapAuthXoauth2Options {
                initial_request,
                ensure_capabilities: true,
                auto_id: None,
            };
            self.conn.auth_xoauth2(&account.username, token, opts).await
        };
        self.signed_in(capabilities.map_err(token_error)?).await
    }

    /// Keeps the capabilities a sign-in reported, and enables QRESYNC when the server has it.
    async fn signed_in(&mut self, capabilities: Vec<Capability<'static>>) -> Result<()> {
        self.capabilities = capabilities;
        if self.capabilities.contains(&Capability::QResync) {
            let qresync = Atom::try_from("QRESYNC").map_err(invalid)?;
            let enabled = self
                .conn
                .enable(Vec1::from(CapabilityEnable::from(qresync)))
                .await
                .map_err(error)?
                .unwrap_or_default();
            if !enabled
                .iter()
                .any(|c| c.to_string().eq_ignore_ascii_case("QRESYNC"))
            {
                self.capabilities.retain(|c| *c != Capability::QResync);
            }
        }
        Ok(())
    }

    async fn start(stream: S) -> Result<Self> {
        let mut conn = Connection {
            stream,
            fragmentizer: Fragmentizer::new(MAX_RESPONSE),
            tags: TagGenerator::new(),
            updates: Updates::new(),
        };
        let greeting = conn.greeting().await.map_err(error)?;
        Ok(Self {
            conn,
            capabilities: greeting.capability,
            selected: None,
            keywords_allowed: true,
        })
    }

    /// MOVE without MOVE: `\\Deleted` is set first so a replay after a failure can tell the copy
    /// may exist already, and then copies only what `to` doesn't hold by Message-ID. The flag
    /// stays only when the failed expunge will be retried ([`Error::is_retried`]).
    async fn copy_then_expunge(&mut self, uids: &[Uid], to: &str) -> Result<()> {
        let sources = self.fetch_summaries_of(uids).await?;
        let present = self.already_in(to, &sources).await?;
        let to_copy: Vec<Uid> = sources
            .iter()
            .map(|s| s.uid)
            .filter(|uid| !present.contains(uid))
            .collect();
        let live: Vec<Uid> = sources.iter().map(|s| s.uid).collect();
        let deleted = Flags {
            deleted: true,
            ..Flags::default()
        };
        self.store_flags(&live, StoreMode::Add, &deleted).await?;
        if let Some(set) = convert::uid_set(&to_copy) {
            let opts = ImapMessageCopyOptions { uid: true };
            if let Err(e) = self.conn.copy(set, mailbox_arg(to)?, opts).await.map_err(error) {
                let fresh: Vec<Uid> = sources
                    .iter()
                    .filter(|s| !s.flags.deleted)
                    .map(|s| s.uid)
                    .collect();
                let _ = self.store_flags(&fresh, StoreMode::Remove, &deleted).await;
                return Err(e);
            }
        }
        if let Err(e) = self.expunge(&live).await {
            if !e.is_retried() {
                let _ = self.store_flags(&live, StoreMode::Remove, &deleted).await;
            }
            return Err(e);
        }
        Ok(())
    }

    /// The `sources` already marked `\\Deleted` (an earlier move got that far) whose Message-ID
    /// is in `mailbox`. Selects `mailbox` for the search and then the mailbox it was in.
    async fn already_in(&mut self, mailbox: &str, sources: &[MessageSummary]) -> Result<Vec<Uid>> {
        let marked: Vec<_> = sources
            .iter()
            .filter(|s| s.flags.deleted)
            .filter_map(|s| Some((s.uid, s.envelope.message_id.as_deref()?)))
            .collect();
        let Some(back) = self.selected.clone().filter(|_| !marked.is_empty()) else {
            return Ok(Vec::new());
        };
        let searched = match self.select(mailbox).await {
            Ok(_) => {
                let mut found = Vec::new();
                let mut failed = None;
                for (uid, id) in marked {
                    match self.uid_search(convert::header_key("Message-ID", id)?).await {
                        Ok(hits) if !hits.is_empty() => found.push(uid),
                        Ok(_) => {}
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
                failed.map_or(Ok(found), Err)
            }
            Err(Error::NotFound(_)) => Ok(Vec::new()),
            Err(e) => Err(e),
        };
        self.select(&back).await?;
        searched
    }

    /// IMAP4rev2 folds MOVE and UID EXPUNGE into the base protocol.
    fn offers(&self, capability: &Capability<'static>) -> bool {
        self.capabilities.contains(capability)
            || (matches!(capability, Capability::Move | Capability::UidPlus)
                && self
                    .capabilities
                    .iter()
                    .any(|c| c.to_string().eq_ignore_ascii_case("IMAP4rev2")))
    }

    fn condstore(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| matches!(c, Capability::CondStore | Capability::QResync))
    }

    async fn fetch(
        &mut self,
        set: SequenceSet,
        items: Vec<MessageDataItemName<'static>>,
        modifiers: Vec<FetchModifier>,
    ) -> Result<Vec<Vec1<MessageDataItem<'static>>>> {
        let (fetched, partial) = self.fetch_in_part(set, items, modifiers).await?;
        if !partial.is_empty() {
            return Err(Error::Protocol(undecoded(0, &partial)));
        }
        Ok(fetched)
    }

    /// Like [`fetch`](Self::fetch), with the responses that decoded only in part.
    async fn fetch_in_part(
        &mut self,
        set: SequenceSet,
        items: Vec<MessageDataItemName<'static>>,
        modifiers: Vec<FetchModifier>,
    ) -> Result<(Vec<Vec1<MessageDataItem<'static>>>, Vec<ImapFetchPartial>)> {
        let opts = ImapMessageFetchOptions { uid: true, modifiers };
        let items = MacroOrMessageDataItemNames::MessageDataItemNames(items);
        self.conn.updates.begin_fetch();
        let out = self.conn.fetch(set, items, opts).await.map_err(fetch_error)?;
        if !out.skipped.is_empty() {
            return Err(Error::Protocol(undecoded(out.skipped.len(), &out.partial)));
        }
        Ok((out.data.into_values().collect(), out.partial))
    }

    async fn flag_updates(
        &mut self,
        set: SequenceSet,
        modifiers: Vec<FetchModifier>,
    ) -> Result<Vec<FlagUpdate>> {
        let mut items = vec![MessageDataItemName::Uid, MessageDataItemName::Flags];
        if self.condstore() {
            items.push(MessageDataItemName::ModSeq);
        }
        let fetched = self.fetch(set, items, modifiers).await?;
        let mut updates: Vec<FlagUpdate> = fetched
            .iter()
            .filter_map(|items| Fetched::new(items.as_ref()).flag_update())
            .collect();
        updates.sort_by_key(|update| update.uid);
        Ok(updates)
    }

    /// Summaries of the messages in `set` whose UID is `wanted`, in UID order: a server may
    /// answer for more than was asked.
    async fn summaries(
        &mut self,
        set: SequenceSet,
        wanted: impl Fn(Uid) -> bool,
    ) -> Result<Vec<MessageSummary>> {
        let fields = summary_fields()
            .map(|name| AString::try_from(name).map_err(invalid))
            .collect::<Result<Vec<_>>>()?;
        let fields = Vec1::try_from(fields).map_err(invalid)?;
        let mut items = vec![
            MessageDataItemName::Uid,
            MessageDataItemName::Flags,
            MessageDataItemName::Envelope,
            MessageDataItemName::BodyExt {
                section: Some(ImapSection::HeaderFields(None, fields)),
                partial: None,
                peek: true,
            },
        ];
        if self.condstore() {
            items.push(MessageDataItemName::ModSeq);
        }
        let fetched = self.fetch(set, items, Vec::new()).await?;
        let mut summaries: Vec<MessageSummary> = fetched
            .iter()
            .filter_map(|items| Fetched::new(items.as_ref()).summary())
            .filter(|summary| wanted(summary.uid))
            .collect();
        summaries.sort_by_key(|summary| summary.uid);
        Ok(summaries)
    }

    /// UIDs of the messages matching `key` in the selected mailbox, ascending.
    async fn uid_search(&mut self, key: SearchKey<'static>) -> Result<Vec<Uid>> {
        let opts = ImapMessageSearchOptions { uid: true };
        let found = self.conn.search(Vec1::from(key), opts).await.map_err(error)?.data;
        let mut uids: Vec<Uid> = found.into_iter().filter_map(|n| Uid::new(n.get())).collect();
        uids.sort();
        Ok(uids)
    }

    /// Up to `max_len` bytes from `offset` of what `item` names given that range: a
    /// `BODY.PEEK[section]<offset.max_len>` or `BINARY.PEEK[part]<offset.max_len>`.
    async fn chunk(
        &mut self,
        uid: Uid,
        offset: u64,
        max_len: u32,
        item: impl FnOnce((u32, NonZeroU32)) -> Result<MessageDataItemName<'static>>,
    ) -> Result<Vec<u8>> {
        let offset = u32::try_from(offset)
            .map_err(|_| Error::Protocol("IMAP partial fetch offsets stop at 4 GiB".into()))?;
        let Some(len) = NonZeroU32::new(max_len) else {
            return Ok(Vec::new());
        };
        let set = convert::uid_set(&[uid]).ok_or_else(|| Error::NotFound(uid_label(uid)))?;
        let items = vec![MessageDataItemName::Uid, item((offset, len))?];
        let (fetched, partial) = self.fetch_in_part(set, items, Vec::new()).await?;
        let body = fetched
            .iter()
            .map(|items| Fetched::new(items.as_ref()))
            .find(|f| f.uid == Some(uid))
            .and_then(|f| f.body.map(<[u8]>::to_vec));
        if partial.is_empty() {
            return body.ok_or_else(|| Error::NotFound(uid_label(uid)));
        }
        // imap-codec doesn't decode the origin RFC 3516 puts after the section of a partial
        // BINARY item, `BINARY[2]<0> ~{5}`, so its literal is read here.
        let lost: Vec<_> = partial.iter().flat_map(|message| &message.failed).collect();
        let ours = partial
            .iter()
            .all(|message| message.uid.map(NonZeroU32::get) == Some(uid.get()));
        match (body, lost.as_slice()) {
            (None, [item]) if ours => binary_literal(item.raw.declassify()),
            _ => None,
        }
        .ok_or_else(|| Error::Protocol(undecoded(0, &partial)))
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> ImapSession for Session<S> {
    async fn login(&mut self, username: &str, password: &str) -> Result<()> {
        let opts = ImapLoginOptions {
            ensure_capabilities: true,
            auto_id: None,
        };
        let capabilities = self
            .conn
            .login(username, password, opts)
            .await
            .map_err(sign_in_error)?;
        self.signed_in(capabilities).await
    }

    async fn list_mailboxes(&mut self) -> Result<Vec<Mailbox>> {
        let reference = ImapMailbox::try_from("").map_err(invalid)?;
        let pattern = "*".try_into().map_err(invalid)?;
        let listing = self.conn.list(reference, pattern).await.map_err(error)?.data;
        Ok(convert::mailboxes(&listing))
    }

    async fn select(&mut self, mailbox: &str) -> Result<SyncState> {
        self.conn.updates.begin_select();
        let parameters = match self.condstore() {
            true => vec![SelectParameter::CondStore],
            false => Vec::new(),
        };
        let data = self
            .conn
            .select(mailbox_arg(mailbox)?, ImapMailboxSelectOptions { parameters })
            .await
            .map_err(|e| select_error(e, mailbox))?
            .data;
        self.selected = Some(mailbox.to_owned());
        self.keywords_allowed = convert::keywords_allowed(&data);
        convert::sync_state(&data)
    }

    fn keywords_allowed(&self) -> bool {
        self.keywords_allowed
    }

    async fn status(&mut self, mailbox: &str) -> Result<SyncState> {
        let mut items = vec![
            StatusDataItemName::UidValidity,
            StatusDataItemName::UidNext,
            StatusDataItemName::Messages,
        ];
        if self.condstore() {
            items.push(StatusDataItemName::HighestModSeq);
        }
        let data = self
            .conn
            .status(mailbox_arg(mailbox)?, items.into())
            .await
            .map_err(|e| select_error(e, mailbox))?
            .data;
        convert::status(&data)
    }

    /// Needs a prior [`login`](ImapSession::login), which enables QRESYNC when offered.
    async fn select_qresync(
        &mut self,
        mailbox: &str,
        uid_validity: UidValidity,
        modseq: ModSeq,
    ) -> Result<(SyncState, Option<Vec<UidRange>>)> {
        if !self.capabilities.contains(&Capability::QResync) {
            return Ok((self.select(mailbox).await?, None));
        }
        self.conn.updates.begin_select();
        let known = NonZeroU32::new(uid_validity.get()).unwrap_or(NonZeroU32::MIN);
        let data = self
            .conn
            .select_qresync(mailbox_arg(mailbox)?, known, modseq.get(), &self.capabilities)
            .await
            .map_err(|e| select_error(e, mailbox))?
            .data;
        self.selected = Some(mailbox.to_owned());
        self.keywords_allowed = convert::keywords_allowed(&data);
        let vanished = convert::uid_ranges(&data.vanished_earlier);
        Ok((convert::sync_state(&data)?, Some(vanished)))
    }

    async fn fetch_summaries(&mut self, uids: UidRange) -> Result<Vec<MessageSummary>> {
        self.summaries(convert::uid_range(uids), |uid| uids.contains(uid))
            .await
    }

    async fn fetch_summaries_of(&mut self, uids: &[Uid]) -> Result<Vec<MessageSummary>> {
        let Some(set) = convert::uid_set(uids) else {
            return Ok(Vec::new());
        };
        self.summaries(set, |uid| uids.contains(&uid)).await
    }

    async fn search(&mut self, query: &Query) -> Result<Vec<Uid>> {
        self.uid_search(convert::search_key(query)?).await
    }

    async fn fetch_flags(&mut self, uids: UidRange) -> Result<Vec<FlagUpdate>> {
        let mut updates = self.flag_updates(convert::uid_range(uids), Vec::new()).await?;
        updates.retain(|update| uids.contains(update.uid));
        Ok(updates)
    }

    async fn fetch_flags_changed_since(&mut self, modseq: ModSeq) -> Result<Vec<FlagUpdate>> {
        if !self.condstore() {
            return Err(Error::Protocol("server lacks CONDSTORE".into()));
        }
        let since = NonZeroU64::new(modseq.get()).unwrap_or(NonZeroU64::MIN);
        let all = Sequence::Range(SeqOrUid::Value(NonZeroU32::MIN), SeqOrUid::Asterisk).into();
        self.flag_updates(all, vec![FetchModifier::ChangedSince(since)])
            .await
    }

    async fn list_uids(&mut self) -> Result<Vec<Uid>> {
        self.uid_search(SearchKey::All).await
    }

    async fn fetch_body_chunk(&mut self, uid: Uid, offset: u64, max_len: u32) -> Result<Vec<u8>> {
        self.chunk(uid, offset, max_len, |partial| body_item(&Section::Full, partial))
            .await
    }

    async fn fetch_part_chunk(
        &mut self,
        uid: Uid,
        part: &[u32],
        offset: u64,
        max_len: u32,
        bytes: PartBytes,
    ) -> Result<Vec<u8>> {
        self.chunk(uid, offset, max_len, |partial| match bytes {
            PartBytes::Encoded => body_item(&Section::Part(part.to_vec()), partial),
            PartBytes::Decoded => Ok(MessageDataItemName::Binary {
                section: convert::part_numbers(part)?,
                partial: Some(partial),
                peek: true,
            }),
        })
        .await
    }

    fn can_decode(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| *c == Capability::Binary || c.to_string().eq_ignore_ascii_case("IMAP4rev2"))
    }

    async fn fetch_structures(&mut self, uids: &[Uid]) -> Result<Vec<MessageStructure>> {
        let Some(set) = convert::uid_set(uids) else {
            return Ok(Vec::new());
        };
        let items = vec![
            MessageDataItemName::Uid,
            MessageDataItemName::Rfc822Size,
            MessageDataItemName::BodyStructure,
        ];
        let fetched = self.fetch(set, items, Vec::new()).await?;
        Ok(fetched
            .iter()
            .filter_map(|items| Fetched::new(items.as_ref()).structure())
            .filter(|structure| uids.contains(&structure.uid))
            .collect())
    }

    async fn fetch_sections(
        &mut self,
        uids: &[Uid],
        sections: &[Section],
    ) -> Result<Vec<(Uid, Vec<Vec<u8>>)>> {
        let Some(set) = convert::uid_set(uids) else {
            return Ok(Vec::new());
        };
        let wanted = sections
            .iter()
            .map(convert::imap_section)
            .collect::<Result<Vec<_>>>()?;
        let items = [MessageDataItemName::Uid]
            .into_iter()
            .chain(wanted.iter().map(|section| MessageDataItemName::BodyExt {
                section: section.clone(),
                partial: None,
                peek: true,
            }))
            .collect();
        let fetched = self.fetch(set, items, Vec::new()).await?;
        let mut messages = Vec::new();
        for fetched in fetched.iter().map(|items| Fetched::new(items.as_ref())) {
            let Some(uid) = fetched.uid.filter(|uid| uids.contains(uid)) else {
                continue;
            };
            let parts = wanted
                .iter()
                .map(|section| fetched.section(section.as_ref()))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| Error::Protocol(format!("FETCH of {} lacks a section", uid_label(uid))))?;
            let parts = parts.into_iter().map(|part| part.map(<[u8]>::to_vec));
            if let Some(parts) = parts.collect::<Option<Vec<_>>>() {
                messages.push((uid, parts));
            }
        }
        Ok(messages)
    }

    async fn store_flags(&mut self, uids: &[Uid], mode: StoreMode, flags: &Flags) -> Result<()> {
        let Some(set) = convert::uid_set(uids) else {
            return Ok(());
        };
        let kind = match mode {
            StoreMode::Add => StoreType::Add,
            StoreMode::Remove => StoreType::Remove,
            StoreMode::Replace => StoreType::Replace,
        };
        let opts = ImapMessageStoreOptions { uid: true };
        let store = ImapMessageStoreSilent::new(set, kind, convert::imap_flags(flags)?, opts);
        self.conn.run(store).await.map_err(error)
    }

    async fn move_messages(&mut self, uids: &[Uid], to: &str) -> Result<()> {
        let Some(set) = convert::uid_set(uids) else {
            return Ok(());
        };
        if self.offers(&Capability::Move) {
            let opts = ImapMessageMoveOptions { uid: true };
            self.conn
                .r#move(set, mailbox_arg(to)?, opts)
                .await
                .map_err(error)?;
            return Ok(());
        }
        if !self.offers(&Capability::UidPlus) {
            return Err(Error::Protocol(
                "server lacks MOVE and UIDPLUS, move refused".into(),
            ));
        }
        self.copy_then_expunge(uids, to).await
    }

    async fn copy_messages(&mut self, uids: &[Uid], to: &str) -> Result<Option<Messages>> {
        let Some(set) = convert::uid_set(uids) else {
            return Ok(None);
        };
        let opts = ImapMessageCopyOptions { uid: true };
        let made = self.conn.copy(set, mailbox_arg(to)?, opts).await.map_err(error)?;
        Ok(made.and_then(|made| convert::copies(&made, uids.len(), to)))
    }

    async fn create_mailbox(&mut self, name: &str) -> Result<()> {
        self.conn.create(mailbox_arg(name)?).await.map_err(error)
    }

    async fn rename_mailbox(&mut self, from: &str, to: &str) -> Result<()> {
        self.conn
            .rename(mailbox_arg(from)?, mailbox_arg(to)?)
            .await
            .map_err(error)
    }

    async fn delete_mailbox(&mut self, name: &str) -> Result<()> {
        self.conn.delete(mailbox_arg(name)?).await.map_err(error)
    }

    async fn expunge(&mut self, uids: &[Uid]) -> Result<()> {
        if !self.offers(&Capability::UidPlus) {
            return Err(Error::Protocol(
                "server lacks UIDPLUS, UID EXPUNGE refused".into(),
            ));
        }
        let Some(set) = convert::uid_set(uids) else {
            return Ok(());
        };
        self.conn.uid_expunge(set).await.map_err(error)?;
        Ok(())
    }

    async fn append(&mut self, mailbox: &str, message: &[u8], flags: &Flags) -> Result<Option<Uid>> {
        let opts = ImapMessageAppendOptions {
            flags: convert::imap_flags(flags)?,
            date: None,
            non_sync: false,
        };
        let (_, appended) = self
            .conn
            .append(mailbox_arg(mailbox)?, message, opts)
            .await
            .map_err(|e| select_error(e, mailbox))?;
        Ok(appended.and_then(|(_, uid)| Uid::new(uid)))
    }

    fn can_idle(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| *c == Capability::Idle || c.to_string().eq_ignore_ascii_case("IMAP4rev2"))
    }

    /// `Changed` at once when an earlier command's response already reported a change.
    async fn idle(&mut self, timeout: Duration, wake: impl Future<Output = ()> + Send) -> Result<IdleEvent> {
        if self.conn.updates.take_changed() {
            return Ok(IdleEvent::Changed);
        }
        let woken = AtomicBool::new(false);
        let wake = pin!(async {
            wake.await;
            woken.store(true, Ordering::Relaxed);
        });
        let idle_data = self.conn.idle(timeout, wake).await?;
        Ok(
            match (
                idle_data | self.conn.updates.take_changed(),
                woken.load(Ordering::Relaxed),
            ) {
                (true, _) => IdleEvent::Changed,
                (false, true) => IdleEvent::Woken,
                (false, false) => IdleEvent::TimedOut,
            },
        )
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Connection<S> {
    /// Answers `coroutine`'s tag, read and write requests until it completes. With `idle`,
    /// a read still pending at the deadline or once the wake future completes, or mailbox data
    /// arriving, raises the flag so the IDLE coroutine sends DONE; the returned bool says whether
    /// mailbox data arrived. A server that has not completed IDLE [`DONE_ANSWER`] after DONE is a
    /// `TimedOut` error.
    async fn drive<C>(
        &mut self,
        mut coroutine: C,
        mut idle: Option<Idling<'_>>,
    ) -> io::Result<(C::Return, bool)>
    where
        C: ImapCoroutine + Send,
        C::Yield: Into<ImapIdleYield>,
    {
        let mut buf = vec![0; READ_BUFFER];
        let mut changed = false;
        let mut done_answer_by = None;
        let mut arg: Option<&[u8]> = None;
        let mut tag;
        loop {
            let step = match coroutine.resume(&mut self.fragmentizer, arg.take()) {
                ImapCoroutineState::Complete(output) => return Ok((output, changed)),
                ImapCoroutineState::Yielded(step) => step.into(),
            };
            match step {
                ImapIdleYield::WantsTag => {
                    tag = self.tags.generate();
                    arg = Some(tag.as_ref().as_bytes());
                }
                ImapIdleYield::WantsWrite(bytes) => {
                    for piece in bytes.chunks(READ_BUFFER) {
                        in_time(self.stream.write_all(piece)).await?;
                    }
                    in_time(self.stream.flush()).await?;
                    arg = None;
                }
                ImapIdleYield::WantsRead => {
                    let read = self.stream.read(&mut buf);
                    let n = match &mut idle {
                        None => in_time(read).await?,
                        Some(Idling { done, deadline, wake }) => {
                            let done_sent = done.load(Ordering::Relaxed);
                            let until = match done_sent {
                                true => *done_answer_by.get_or_insert_with(|| Instant::now() + DONE_ANSWER),
                                false => *deadline,
                            };
                            tokio::select! {
                                read = tokio::time::timeout_at(until, read) => match read {
                                    Ok(n) => n?,
                                    Err(_) if done_sent => return Err(io::ErrorKind::TimedOut.into()),
                                    Err(_) => {
                                        done.store(true, Ordering::Relaxed);
                                        arg = None;
                                        continue;
                                    }
                                },
                                () = wake.as_mut(), if !done_sent => {
                                    done.store(true, Ordering::Relaxed);
                                    arg = None;
                                    continue;
                                }
                            }
                        }
                    };
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    self.updates.observe(&buf[..n]);
                    arg = Some(&buf[..n]);
                }
                ImapIdleYield::Event(event) => {
                    if !event.data.is_empty() {
                        changed = true;
                        if let Some(Idling { done, .. }) = &idle {
                            done.store(true, Ordering::Relaxed);
                        }
                    }
                    arg = None;
                }
            }
        }
    }

    /// IDLE (RFC 2177) until the selected mailbox reports a change, `timeout` passes or `wake`
    /// completes.
    async fn idle(&mut self, timeout: Duration, wake: Wake<'_>) -> Result<bool> {
        let done = Arc::new(AtomicBool::new(false));
        let opts = ImapIdleOptions {
            timeout: Some(timeout),
        };
        let coroutine = ImapIdle::new(done.clone(), opts);
        let deadline = Instant::now() + timeout;
        let (output, changed) = self
            .drive(
                coroutine,
                Some(Idling {
                    done: &done,
                    deadline,
                    wake,
                }),
            )
            .await
            .map_err(network)?;
        output.map_err(|e| match e {
            ImapIdleError::Bye(_) | ImapIdleError::Eof => Error::Network(e.to_string()),
            _ => invalid(e),
        })?;
        Ok(changed)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> ImapClientAsync for Connection<S> {
    async fn run<C, T, E>(&mut self, coroutine: C) -> std::result::Result<T, ImapClientError>
    where
        C: ImapCoroutine<Yield = ImapYield, Return = std::result::Result<T, E>> + Send,
        T: Send,
        E: Send,
        ImapClientError: From<E>,
    {
        let (output, _) = self.drive(coroutine, None).await?;
        Ok(output?)
    }
}

/// `io`, or a `TimedOut` error once [`ANSWER`] has passed without it finishing.
async fn in_time<T>(io: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    tokio::time::timeout(ANSWER, io)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

fn invalid(err: impl Display) -> Error {
    Error::Protocol(err.to_string())
}

fn mailbox_arg(name: &str) -> Result<ImapMailbox<'static>> {
    ImapMailbox::try_from(name.to_owned()).map_err(|e| Error::Protocol(format!("mailbox name {name:?}: {e}")))
}

/// Names what a FETCH response lost: a summary missing its envelope, or a message missing
/// altogether, would pass for complete data.
fn undecoded(skipped_lines: usize, partial: &[ImapFetchPartial]) -> String {
    let mut text = String::from("FETCH response did not decode:");
    if skipped_lines > 0 {
        text += &format!(" {skipped_lines} untagged line(s) skipped;");
    }
    for message in partial {
        let failed: Vec<&str> = message.failed.iter().map(|item| item.name.as_str()).collect();
        let uid = message.uid.map_or_else(|| "?".to_owned(), |uid| uid.to_string());
        text += &format!(" message {} (UID {uid}) lost {};", message.seq, failed.join(", "));
    }
    text.pop();
    text
}

fn uid_label(uid: Uid) -> String {
    format!("UID {}", uid.get())
}

/// The value of a `BINARY[part]<origin>` FETCH item, `raw` being the item: its literal (or
/// literal8), or nothing for NIL or `""`, as past the end of the part.
fn binary_literal(raw: &[u8]) -> Option<Vec<u8>> {
    let (name, value) = raw.split_at(raw.iter().position(|&byte| byte == b' ')?);
    let value = &value[1..];
    if !name.to_ascii_uppercase().starts_with(b"BINARY[") {
        return None;
    }
    if value.eq_ignore_ascii_case(b"NIL") || value == b"\"\"" {
        return Some(Vec::new());
    }
    let rest = value.strip_prefix(b"~").unwrap_or(value).strip_prefix(b"{")?;
    let close = rest.iter().position(|&byte| byte == b'}')?;
    let len: usize = std::str::from_utf8(&rest[..close])
        .ok()?
        .trim_end_matches('+')
        .parse()
        .ok()?;
    let data = rest[close + 1..].strip_prefix(b"\r\n")?;
    data.get(..len).map(<[u8]>::to_vec)
}

/// `BODY.PEEK[section]<offset.len>`.
fn body_item(section: &Section, partial: (u32, NonZeroU32)) -> Result<MessageDataItemName<'static>> {
    Ok(MessageDataItemName::BodyExt {
        section: convert::imap_section(section)?,
        partial: Some(partial),
        peek: true,
    })
}

fn refused(err: &ImapClientError) -> bool {
    err.status().is_some_and(|status| status.kind == StatusKind::No)
}

fn code(err: &ImapClientError) -> Option<String> {
    let code = err.status()?.code_bytes()?;
    Some(String::from_utf8_lossy(&code).into_owned())
}

fn with_response_code(err: &ImapClientError) -> String {
    match code(err) {
        Some(code) => format!("[{code}] {err}"),
        None => err.to_string(),
    }
}

/// A refused OAuth token, which the server may explain in a challenge before its NO (RFC 7628
/// §3.2.2), or else as [`sign_in_error`] has it.
#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn token_error(err: ImapClientError) -> Error {
    let explained = matches!(
        &err,
        ImapClientError::AuthXOAuth2(ImapAuthXoauth2Error::NoWithError { .. })
            | ImapClientError::AuthOAuthBearer(ImapAuthOauthbearerError::NoWithError { .. })
    );
    match explained {
        true => engine::server_busy(&err.to_string()).unwrap_or_else(|| Error::Auth(err.to_string())),
        false => sign_in_error(err),
    }
}

/// Only a refusal that doesn't ask us to come back later blames the password (RFC 5530 §3).
fn sign_in_error(err: ImapClientError) -> Error {
    let text = with_response_code(&err);
    match engine::server_busy(&text) {
        Some(busy) => busy,
        None if refused(&err) => Error::Auth(text),
        None => error(err),
    }
}

fn select_error(err: ImapClientError, mailbox: &str) -> Error {
    let refused = refused(&err);
    match error(err) {
        Error::Protocol(text) if refused => Error::NotFound(format!("{mailbox}: {text}")),
        other => other,
    }
}

/// A server reply asking the whole account to come back later. After sign-in, `LIMIT`,
/// `UNAVAILABLE` and `INUSE` answer for one mailbox or message, such as a mailbox whose store is
/// offline or a hard limit on flags (RFC 5530 §3), so they stay an answer to that command.
fn busy(err: &ImapClientError) -> Option<Error> {
    const ONE_COMMAND: [&str; 3] = ["LIMIT", "UNAVAILABLE", "INUSE"];
    let replied = err.status().is_some() || err.is_connection_lost();
    let one_command = code(err).is_some_and(|code| ONE_COMMAND.iter().any(|c| code.eq_ignore_ascii_case(c)));
    if !replied || one_command {
        return None;
    }
    engine::server_busy(&with_response_code(err))
}

/// A tagged NO to a FETCH with a response code is the server turning it away for now, as
/// Gmail's `[THROTTLED]` does (RFC 9051 §6.4.5). One without a code, or with `[SERVERBUG]`
/// (RFC 5530 §3), is a message it can't fetch, so the caller isolates it.
fn fetch_error(err: ImapClientError) -> Error {
    let refused = refused(&err);
    let message_bug = code(&err).is_none_or(|code| code.eq_ignore_ascii_case("SERVERBUG"));
    match error(err) {
        Error::Protocol(text) if refused && !message_bug => Error::Deferred(text),
        other => other,
    }
}

/// A tagged NO with one of these codes may pass on its own: a mailbox over quota, in use or
/// offline (RFC 5530 §3), or Gmail throttling the account.
const TEMPORARY: [&str; 4] = ["OVERQUOTA", "INUSE", "UNAVAILABLE", "THROTTLED"];

#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn error(err: ImapClientError) -> Error {
    if let Some(busy) = busy(&err) {
        return busy;
    }
    if err.is_connection_lost() {
        return Error::Network(err.to_string());
    }
    let temporary = refused(&err)
        && code(&err).is_some_and(|code| {
            let name = code.split(' ').next().unwrap_or_default();
            TEMPORARY.iter().any(|t| name.eq_ignore_ascii_case(t))
        });
    match temporary {
        true => Error::Deferred(with_response_code(&err)),
        false => Error::Protocol(with_response_code(&err)),
    }
}

#[allow(clippy::needless_pass_by_value)] // guard: used as a `map_err` callback, which hands the error over
fn network(err: io::Error) -> Error {
    Error::Network(err.to_string())
}

/// Tells a certificate that didn't pass the check from a connection that broke.
fn handshake(err: io::Error) -> Error {
    let refused = err.get_ref().and_then(|err| err.downcast_ref::<rustls::Error>());
    match refused {
        Some(rustls::Error::InvalidCertificate(_)) => Error::Certificate(err.to_string()),
        _ => network(err),
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;
    use std::sync::Mutex;

    use tokio::io::{AsyncBufReadExt, BufReader, DuplexStream};

    use super::*;
    use crate::shared_uid::uid;

    const SELECTED: &str = "* 30 EXISTS\r\n* OK [UIDVALIDITY 7] v\r\n* OK [UIDNEXT 31] n\r\n\
                            * OK [HIGHESTMODSEQ 53] m\r\nTAG OK [READ-WRITE] selected\r\n";

    /// A server that answers each command line with the next reply, `TAG` replaced by the
    /// command's tag (for DONE, the IDLE's), then stays connected and silent.
    async fn scripted(replies: &[&'static str]) -> Session<DuplexStream> {
        scripted_with("IMAP4rev1 CONDSTORE QRESYNC IDLE", replies).await.0
    }

    /// Like [`scripted`] with the greeting's `capabilities`; also returns the command lines
    /// received, tag removed.
    async fn scripted_with(
        capabilities: &str,
        replies: &[&'static str],
    ) -> (Session<DuplexStream>, Arc<Mutex<Vec<String>>>) {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let replies = replies.to_vec();
        let received = Arc::new(Mutex::new(Vec::new()));
        let log = received.clone();
        let greeting = format!("* OK [CAPABILITY {capabilities}] ready\r\n");
        tokio::spawn(async move {
            let mut server = BufReader::new(server);
            server.get_mut().write_all(greeting.as_bytes()).await.unwrap();
            let mut tag = String::new();
            for reply in replies {
                let mut line = String::new();
                server.read_line(&mut line).await.unwrap();
                if line != "DONE\r\n" {
                    let sent = match line.trim_end().split_once(' ') {
                        Some((command_tag, command)) => {
                            command_tag.clone_into(&mut tag);
                            command
                        }
                        None => line.trim_end(),
                    };
                    log.lock().unwrap().push(sent.to_owned());
                }
                let reply = reply.replace("TAG", &tag);
                server.get_mut().write_all(reply.as_bytes()).await.unwrap();
            }
            std::future::pending::<()>().await;
        });
        (Session::start(client).await.unwrap(), received)
    }

    fn range(first: u32, last: u32) -> UidRange {
        UidRange::new(uid(first), uid(last)).unwrap()
    }

    fn oauth_account() -> Account {
        Account {
            id: engine::AccountId(1),
            name: None,
            protocol: engine::Protocol::Imap,
            host: "imap.example.org".into(),
            port: 993,
            tls: TlsMode::Implicit,
            username: "ada@example.org".into(),
            smtp: engine::SmtpServer::named_like("imap.example.org", "ada@example.org"),
            identities: engine::Identities::new(engine::Identity {
                name: None,
                email: "ada@example.org".into(),
                reply_to: None,
                signature: String::new(),
            }),
            oauth: Some(engine::Provider::Google),
        }
    }

    fn decoded(sent: &str) -> String {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD.decode(sent).unwrap();
        String::from_utf8(bytes).unwrap()
    }

    /// Signs in to a server offering `capabilities` and answering with `replies`, with an OAuth
    /// grant whose token endpoint answers `tokens`. Returns the outcome, the lines sent, and how
    /// many token requests were made.
    async fn oauth_sign_in(
        capabilities: &str,
        replies: &[&'static str],
        tokens: Vec<(u16, String)>,
    ) -> (Result<()>, Vec<String>, usize) {
        let endpoint = engine::testing::TokenEndpoint::start(tokens);
        let grant = Grant::new(engine::testing::test_client(&endpoint), "refresh".into());
        let (mut session, sent) = scripted_with(capabilities, replies).await;
        let result = session
            .sign_in_with(&oauth_account(), &Credential::OAuth(grant))
            .await;
        let sent = sent.lock().unwrap().clone();
        (result, sent, endpoint.requests().len())
    }

    #[tokio::test]
    async fn oauth_uses_oauthbearer_when_the_server_offers_it() {
        let token = engine::testing::TokenEndpoint::tokens("tok", None, 3600);
        let (result, sent, _) = oauth_sign_in(
            "IMAP4rev1 SASL-IR AUTH=XOAUTH2 AUTH=OAUTHBEARER",
            &["TAG OK [CAPABILITY IMAP4rev1] signed in\r\n"],
            vec![(200, token)],
        )
        .await;
        let (command, response) = sent[0].rsplit_once(' ').unwrap();
        assert_eq!(
            (result, command, decoded(response)),
            (
                Ok(()),
                "AUTHENTICATE OAUTHBEARER",
                "n,a=ada@example.org,\x01host=imap.example.org\x01port=993\x01auth=Bearer tok\x01\x01".into()
            )
        );
    }

    #[tokio::test]
    async fn oauth_uses_xoauth2_otherwise() {
        let token = engine::testing::TokenEndpoint::tokens("tok", None, 3600);
        let (result, sent, _) = oauth_sign_in(
            "IMAP4rev1 AUTH=XOAUTH2",
            &["+ \r\n", "TAG OK [CAPABILITY IMAP4rev1] signed in\r\n"],
            vec![(200, token)],
        )
        .await;
        assert_eq!(
            (result, sent[0].as_str(), decoded(&sent[1])),
            (
                Ok(()),
                "AUTHENTICATE XOAUTH2",
                "user=ada@example.org\x01auth=Bearer tok\x01\x01".into()
            )
        );
    }

    #[tokio::test]
    async fn oauth_refreshes_a_refused_token_and_tries_once_more() {
        let refusal = "+ eyJzdGF0dXMiOiI0MDAiLCJzY2hlbWVzIjoiQmVhcmVyIn0=\r\n";
        let refused = "TAG NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)\r\n";
        let tokens = |second: &str| {
            vec![
                (200, engine::testing::TokenEndpoint::tokens("stale", None, 3600)),
                (200, engine::testing::TokenEndpoint::tokens(second, None, 3600)),
            ]
        };
        let (accepted, sent, asked) = oauth_sign_in(
            "IMAP4rev1 SASL-IR AUTH=XOAUTH2",
            &[refusal, refused, "TAG OK [CAPABILITY IMAP4rev1] signed in\r\n"],
            tokens("fresh"),
        )
        .await;
        let (twice_refused, _, _) = oauth_sign_in(
            "IMAP4rev1 SASL-IR AUTH=XOAUTH2",
            &[refusal, refused, refusal, refused],
            tokens("also-stale"),
        )
        .await;
        let token_of = |line: &str| decoded(line.rsplit_once(' ').unwrap().1);
        assert_eq!(
            (
                accepted,
                token_of(&sent[0]),
                sent[1].as_str(),
                token_of(&sent[2]),
                asked
            ),
            (
                Ok(()),
                "user=ada@example.org\x01auth=Bearer stale\x01\x01".into(),
                "",
                "user=ada@example.org\x01auth=Bearer fresh\x01\x01".into(),
                2
            )
        );
        assert!(matches!(twice_refused, Err(Error::Auth(_))), "{twice_refused:?}");
    }

    #[tokio::test]
    async fn vanished_earlier_over_every_uid_stays_one_range() {
        let reply = "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] v\r\n* OK [UIDNEXT 31] n\r\n\
                     * OK [HIGHESTMODSEQ 60] m\r\n* VANISHED (EARLIER) 1:4294967295\r\n\
                     TAG OK [READ-WRITE] selected\r\n";
        let mut session = scripted(&[reply]).await;
        let (_, vanished) = session
            .select_qresync("INBOX", UidValidity::new(7).unwrap(), ModSeq::new(53).unwrap())
            .await
            .unwrap();
        assert_eq!(vanished, Some(vec![range(1, u32::MAX)]));
    }

    #[tokio::test]
    async fn status_reads_the_state_a_select_would_report() {
        let reply = "* STATUS INBOX (UIDVALIDITY 7 UIDNEXT 31 MESSAGES 30 HIGHESTMODSEQ 53)\r\n\
                     TAG OK done\r\n";
        let mut status = scripted(&[reply]).await;
        let mut select = scripted(&[SELECTED]).await;
        assert_eq!(
            status.status("INBOX").await.unwrap(),
            select.select("INBOX").await.unwrap()
        );
    }

    #[tokio::test]
    async fn status_of_a_mailbox_the_server_refuses_is_not_found() {
        let mut session = scripted(&["TAG NO [NONEXISTENT] no such mailbox\r\n"]).await;
        let result = session.status("Gone").await;
        assert!(matches!(result, Err(Error::NotFound(_))), "{result:?}");
    }

    #[tokio::test]
    async fn fetch_with_an_undecodable_envelope_is_a_protocol_error() {
        let reply = "* 1 FETCH (UID 1 FLAGS () ENVELOPE (\"date\" \"subject\"))\r\n\
                     * 2 FETCH (UID 2 FLAGS () ENVELOPE (NIL NIL NIL NIL NIL NIL NIL NIL NIL NIL))\r\n\
                     TAG OK done\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let result = session.fetch_summaries(range(1, 2)).await;
        match result {
            Err(Error::Protocol(text)) => {
                assert!(text.contains("UID 1") && text.contains("ENVELOPE"), "{text}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn fetch_with_a_skipped_line_is_a_protocol_error() {
        let reply = "* 1 FETCH (UID 1 BODY[]<0> {3}\r\nabc)\r\n* 2 FETCH \x01\r\nTAG OK done\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let result = session.fetch_body_chunk(uid(1), 0, 3).await;
        assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    }

    #[tokio::test]
    async fn message_with_a_nil_section_is_left_out() {
        let reply = "* 1 FETCH (UID 1 BODY[] NIL)\r\n* 2 FETCH (UID 2 BODY[] {3}\r\nabc)\r\nTAG OK done\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let fetched = session.fetch_sections(&[uid(1), uid(2)], &[Section::Full]).await;
        assert_eq!(fetched, Ok(vec![(uid(2), vec![b"abc".to_vec()])]));
    }

    #[tokio::test]
    async fn a_decoded_part_is_fetched_with_binary() {
        let reply = "* 1 FETCH (UID 1 BINARY[2]<0> ~{5}\r\nhello)\r\nTAG OK done\r\n";
        let (mut session, sent) = scripted_with("IMAP4rev1 BINARY", &[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let chunk = session
            .fetch_part_chunk(uid(1), &[2], 0, 16, PartBytes::Decoded)
            .await;
        assert_eq!(
            (chunk, sent.lock().unwrap().last().cloned()),
            (
                Ok(b"hello".to_vec()),
                Some("UID FETCH 1 (UID BINARY.PEEK[2]<0.16>)".to_owned())
            )
        );
    }

    #[test]
    fn a_binary_item_gives_its_literal_or_nothing_for_nil() {
        assert_eq!(
            [
                binary_literal(b"BINARY[1.2]<0> ~{3}\r\nab\0"),
                binary_literal(b"binary[1]<8> {2+}\r\nok"),
                binary_literal(b"BINARY[1]<0> NIL"),
                binary_literal(b"BODY[1]<0> {2}\r\nok"),
                binary_literal(b"BINARY[1]<0> ~{9}\r\nshort"),
            ],
            [
                Some(b"ab\0".to_vec()),
                Some(b"ok".to_vec()),
                Some(Vec::new()),
                None,
                None
            ]
        );
    }

    #[test]
    fn a_binary_item_past_the_end_of_its_part_gives_nothing() {
        assert_eq!(binary_literal(b"BINARY[1]<8> \"\""), Some(Vec::new()));
    }

    #[tokio::test]
    async fn parts_are_decoded_by_servers_offering_binary_or_imap4rev2() {
        let mut offered = Vec::new();
        for capabilities in ["IMAP4rev1 CONDSTORE", "IMAP4rev1 BINARY", "IMAP4rev2"] {
            offered.push(scripted_with(capabilities, &[]).await.0.can_decode());
        }
        assert_eq!(offered, [false, true, true]);
    }

    #[tokio::test]
    async fn refused_fetch_is_deferred() {
        let reply = "TAG NO [THROTTLED] try again later\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let result = session.fetch_sections(&[uid(1)], &[Section::Full]).await;
        assert!(matches!(result, Err(Error::Deferred(_))), "{result:?}");
    }

    #[tokio::test]
    async fn fetch_refused_without_a_usable_code_is_not_deferred() {
        for reply in [
            "TAG NO Some messages could not be FETCHed (Failure)\r\n",
            "TAG NO [SERVERBUG] Internal error\r\n",
        ] {
            let mut session = scripted(&[SELECTED, reply]).await;
            session.select("INBOX").await.unwrap();
            let result = session.fetch_sections(&[uid(1)], &[Section::Full]).await;
            assert!(matches!(result, Err(Error::Protocol(_))), "{reply}: {result:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_the_server_never_answers_times_out() {
        let mut session = scripted(&[]).await;
        let started = Instant::now();
        let error = session.select("INBOX").await.unwrap_err();
        assert!(matches!(error, Error::Network(_)), "{error:?}");
        assert_eq!(started.elapsed(), ANSWER);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_reports_a_flag_change_that_came_with_the_end_of_a_fetch() {
        let fetch = "* 5 FETCH (UID 5 FLAGS (\\Seen))\r\nTAG OK done\r\n* 4 FETCH (FLAGS (\\Seen))\r\n";
        let idle = ["+ idling\r\n", "TAG OK idle done\r\n"];
        let mut session = scripted(&[SELECTED, fetch, idle[0], idle[1]]).await;
        session.select("INBOX").await.unwrap();
        assert_eq!(session.fetch_flags(range(5, 5)).await.unwrap().len(), 1);

        let event = session.idle(Duration::from_secs(60), pending()).await.unwrap();
        assert_eq!(event, IdleEvent::Changed);
    }

    #[tokio::test(start_paused = true)]
    async fn idle_reports_an_exists_sent_with_an_earlier_fetch() {
        let fetch = "* 31 EXISTS\r\n* 5 FETCH (UID 5 FLAGS (\\Seen) MODSEQ (54))\r\nTAG OK done\r\n";
        let mut session = scripted(&[SELECTED, fetch]).await;
        session.select("INBOX").await.unwrap();
        let since = ModSeq::new(53).unwrap();
        assert_eq!(session.fetch_flags_changed_since(since).await.unwrap().len(), 1);

        let started = Instant::now();
        let event = session
            .idle(Duration::from_secs(29 * 60), pending())
            .await
            .unwrap();
        assert_eq!((event, started.elapsed()), (IdleEvent::Changed, Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_reports_an_exists_arriving_right_after_the_select_completion() {
        let reply = format!("{SELECTED}* 31 EXISTS\r\n");
        let mut session = scripted(&[&*Box::leak(reply.into_boxed_str())]).await;
        let state = session.select("INBOX").await.unwrap();
        assert_eq!(state.message_count, 31);

        let started = Instant::now();
        let event = session
            .idle(Duration::from_secs(29 * 60), pending())
            .await
            .unwrap();
        assert_eq!((event, started.elapsed()), (IdleEvent::Changed, Duration::ZERO));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_reports_an_exists_arriving_right_after_the_qresync_completion() {
        let reply = format!("{SELECTED}* 31 EXISTS\r\n");
        let mut session = scripted(&[&*Box::leak(reply.into_boxed_str())]).await;
        let (state, _) = session
            .select_qresync("INBOX", UidValidity::new(7).unwrap(), ModSeq::new(53).unwrap())
            .await
            .unwrap();
        assert_eq!(state.message_count, 31);

        let started = Instant::now();
        let event = session
            .idle(Duration::from_secs(29 * 60), pending())
            .await
            .unwrap();
        assert_eq!((event, started.elapsed()), (IdleEvent::Changed, Duration::ZERO));
    }

    #[tokio::test]
    async fn expunge_without_uidplus_is_refused_before_anything_is_sent() {
        let mut session = scripted(&[]).await;
        let result = session.expunge(&[uid(1)]).await;
        assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    }

    /// Moves UID 1 from a selected INBOX to Trash; the commands sent after the SELECT.
    async fn moved(capabilities: &str, replies: &[&'static str]) -> (Result<()>, Vec<String>) {
        let mut all = vec![SELECTED];
        all.extend_from_slice(replies);
        let (mut session, received) = scripted_with(capabilities, &all).await;
        session.select("INBOX").await.unwrap();
        let result = session.move_messages(&[uid(1)], "Trash").await;
        let received = received.lock().unwrap()[1..].to_vec();
        (result, received)
    }

    fn fetched(flags: &str) -> String {
        format!(
            "* 1 FETCH (UID 1 FLAGS ({flags}) ENVELOPE (NIL NIL NIL NIL NIL NIL NIL NIL NIL \"<a@x>\"))\r\nTAG OK done\r\n"
        )
    }

    fn kinds(sent: &[String], words: usize) -> Vec<String> {
        sent.iter()
            .map(|c| c.split(' ').take(words).collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[tokio::test]
    async fn copy_leaves_the_source_alone() {
        let replies = [
            SELECTED,
            "TAG OK [COPYUID 7 1:2 8:9] copied\r\n",
            "TAG OK [COPYUID 7 1:4294967295 1:4294967295] copied\r\n",
            "TAG OK copied\r\n",
        ];
        let (mut session, received) = scripted_with("IMAP4rev1", &replies).await;
        session.select("INBOX").await.unwrap();
        let named = session.copy_messages(&[uid(1), uid(2)], "Archive").await.unwrap();
        let too_many = session.copy_messages(&[uid(1)], "Archive").await.unwrap();
        let unnamed = session.copy_messages(&[uid(1)], "Archive").await.unwrap();
        let copies = Messages {
            mailbox: "Archive".into(),
            uid_validity: UidValidity::new(7).unwrap(),
            uids: vec![uid(8), uid(9)],
        };
        assert_eq!((named, too_many, unnamed), (Some(copies), None, None));
        assert_eq!(
            received.lock().unwrap()[1..3],
            ["UID COPY 1:2 Archive", "UID COPY 1 Archive"]
        );
    }

    #[tokio::test]
    async fn move_uses_move_when_offered() {
        let (result, sent) = moved("IMAP4rev1 MOVE", &["TAG OK moved\r\n"]).await;
        assert_eq!(
            (result.is_ok(), sent),
            (true, vec!["UID MOVE 1 Trash".to_owned()])
        );
    }

    #[tokio::test]
    async fn move_is_offered_and_expunge_allowed_by_imap4rev2() {
        let (result, sent) = moved("IMAP4rev2", &["TAG OK moved\r\n"]).await;
        let (mut session, _) = scripted_with("IMAP4rev2", &["TAG OK expunged\r\n"]).await;
        let expunged = session.expunge(&[uid(1)]).await;
        assert_eq!(
            (result.is_ok(), sent, expunged.is_ok()),
            (true, vec!["UID MOVE 1 Trash".to_owned()], true)
        );
    }

    #[tokio::test]
    async fn move_marks_deleted_copies_and_expunges_with_uidplus_only() {
        let fetch: &'static str = fetched("").leak();
        let replies = [
            fetch,
            "TAG OK stored\r\n",
            "TAG OK copied\r\n",
            "TAG OK expunged\r\n",
        ];
        let (result, sent) = moved("IMAP4rev1 UIDPLUS", &replies).await;
        assert_eq!(
            (result.is_ok(), kinds(&sent, 2)),
            (
                true,
                ["UID FETCH", "UID STORE", "UID COPY", "UID EXPUNGE"]
                    .map(str::to_owned)
                    .to_vec()
            )
        );
    }

    #[tokio::test]
    async fn move_without_move_or_uidplus_is_refused_before_anything_is_sent() {
        let (result, sent) = moved("IMAP4rev1", &[]).await;
        assert_eq!((matches!(result, Err(Error::Protocol(_))), sent), (true, vec![]));
    }

    #[tokio::test]
    async fn move_whose_expunge_is_deferred_keeps_deleted_so_a_replay_knows_the_copy_exists() {
        let fetch: &'static str = fetched("").leak();
        let replies = [
            fetch,
            "TAG OK stored\r\n",
            "TAG OK copied\r\n",
            "TAG NO [UNAVAILABLE] try later\r\n",
        ];
        let (result, sent) = moved("IMAP4rev1 UIDPLUS", &replies).await;
        assert_eq!(
            (matches!(result, Err(Error::Deferred(_))), kinds(&sent, 2)),
            (
                true,
                ["UID FETCH", "UID STORE", "UID COPY", "UID EXPUNGE"]
                    .map(str::to_owned)
                    .to_vec()
            )
        );
    }

    #[tokio::test]
    async fn move_whose_expunge_is_refused_clears_deleted_again() {
        let fetch: &'static str = fetched("").leak();
        let replies = [
            fetch,
            "TAG OK stored\r\n",
            "TAG OK copied\r\n",
            "TAG NO expunge failed\r\n",
            "TAG OK stored\r\n",
        ];
        let (result, sent) = moved("IMAP4rev1 UIDPLUS", &replies).await;
        assert_eq!(
            (
                matches!(result, Err(Error::Protocol(_))),
                kinds(&sent, 4).last().cloned()
            ),
            (true, Some("UID STORE 1 -FLAGS.SILENT".to_owned()))
        );
    }

    #[tokio::test]
    async fn move_replayed_after_the_copy_does_not_copy_again() {
        let fetch: &'static str = fetched("\\Deleted").leak();
        let replies = [
            fetch,
            SELECTED,
            "* SEARCH 5\r\nTAG OK found\r\n",
            SELECTED,
            "TAG OK stored\r\n",
            "TAG OK expunged\r\n",
        ];
        let (result, sent) = moved("IMAP4rev1 UIDPLUS", &replies).await;
        assert_eq!(
            (result.is_ok(), kinds(&sent, 2)),
            (
                true,
                [
                    "UID FETCH",
                    "SELECT Trash",
                    "UID SEARCH",
                    "SELECT INBOX",
                    "UID STORE",
                    "UID EXPUNGE"
                ]
                .map(str::to_owned)
                .to_vec()
            )
        );
    }

    #[tokio::test]
    async fn move_replayed_before_the_copy_copies() {
        let fetch: &'static str = fetched("\\Deleted").leak();
        let replies = [
            fetch,
            SELECTED,
            "* SEARCH\r\nTAG OK found\r\n",
            SELECTED,
            "TAG OK stored\r\n",
            "TAG OK copied\r\n",
            "TAG OK expunged\r\n",
        ];
        let (result, sent) = moved("IMAP4rev1 UIDPLUS", &replies).await;
        assert!(
            result.is_ok() && kinds(&sent, 2).contains(&"UID COPY".to_owned()),
            "{sent:?}"
        );
    }

    #[tokio::test]
    async fn move_whose_copy_is_refused_clears_deleted_again() {
        let fetch: &'static str = fetched("").leak();
        let replies = [
            fetch,
            "TAG OK stored\r\n",
            "TAG NO no such mailbox\r\n",
            "TAG OK stored\r\n",
        ];
        let (result, sent) = moved("IMAP4rev1 UIDPLUS", &replies).await;
        assert_eq!(
            (result.is_err(), kinds(&sent, 4).last().cloned()),
            (true, Some("UID STORE 1 -FLAGS.SILENT".to_owned()))
        );
    }

    #[tokio::test]
    async fn idle_is_offered_by_the_idle_capability_or_imap4rev2() {
        let mut after_login = Vec::new();
        for capabilities in ["IMAP4rev1 CONDSTORE", "IMAP4rev2"] {
            let reply = format!("TAG OK [CAPABILITY {capabilities}] logged in\r\n");
            let mut session = scripted(&[&*Box::leak(reply.into_boxed_str())]).await;
            session.login("ada", "secret").await.unwrap();
            after_login.push(session.can_idle());
        }
        let greeted = scripted(&[]).await.can_idle();
        assert_eq!((greeted, after_login), (true, vec![false, true]));
    }

    async fn sign_in_refused_with(reply: &'static str) -> Result<()> {
        scripted(&[reply]).await.login("ada", "secret").await
    }

    #[tokio::test]
    async fn sign_in_refused_without_a_code_is_a_wrong_password() {
        let result = sign_in_refused_with("TAG NO [AUTHENTICATIONFAILED] invalid credentials\r\n").await;
        assert!(matches!(result, Err(Error::Auth(_))), "{result:?}");
    }

    #[tokio::test]
    async fn sign_in_refused_as_unavailable_asks_to_come_back_later() {
        let result = sign_in_refused_with("TAG NO [UNAVAILABLE] backend offline\r\n").await;
        assert!(
            matches!(result, Err(Error::Busy { wait: None, .. })),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn sign_in_refused_by_gmail_throttling_asks_to_come_back_later() {
        let reply = "TAG NO [ALERT] Account exceeded command or bandwidth limits. (Failure)\r\n";
        let result = sign_in_refused_with(reply).await;
        assert!(
            matches!(result, Err(Error::Busy { wait: None, .. })),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn sign_in_refused_with_a_suggested_backoff_names_the_wait() {
        let reply = "TAG NO Request is throttled. Suggested Backoff Time: 60000 milliseconds\r\n";
        let result = sign_in_refused_with(reply).await;
        let wait = Some(Duration::from_secs(60));
        assert!(
            matches!(result, Err(Error::Busy { wait: w, .. }) if w == wait),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn sign_in_refused_for_too_many_connections_is_not_a_wrong_password() {
        let result = sign_in_refused_with("TAG NO Too many simultaneous connections\r\n").await;
        assert!(matches!(result, Err(Error::TooManyConnections(_))), "{result:?}");
    }

    #[tokio::test]
    async fn sign_in_cut_off_for_too_many_connections_is_not_a_lost_network() {
        let reply = "* BYE Maximum number of connections from user+IP exceeded\r\n";
        let result = sign_in_refused_with(reply).await;
        assert!(matches!(result, Err(Error::TooManyConnections(_))), "{result:?}");
    }

    #[tokio::test]
    async fn fetch_throttled_by_gmail_asks_to_come_back_later() {
        let reply = "TAG NO [ALERT] Account exceeded command or bandwidth limits. (Failure)\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let result = session.fetch_summaries(range(1, 2)).await;
        assert!(
            matches!(result, Err(Error::Busy { wait: None, .. })),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn select_refused_as_unavailable_is_deferred_for_that_mailbox_only() {
        let replies = ["TAG NO [UNAVAILABLE] Mailbox store offline\r\n", SELECTED];
        let mut session = scripted(&replies).await;
        let offline = session.select("Shared/Team").await;
        let inbox = session.select("INBOX").await;
        assert!(
            matches!(offline, Err(Error::Deferred(_))) && inbox.is_ok(),
            "{offline:?} {inbox:?}"
        );
    }

    #[tokio::test]
    async fn select_throttled_by_gmail_asks_to_come_back_later() {
        let reply = "TAG NO [ALERT] Account exceeded command or bandwidth limits. (Failure)\r\n";
        let result = scripted(&[reply]).await.select("INBOX").await;
        assert!(
            matches!(result, Err(Error::Busy { wait: None, .. })),
            "{result:?}"
        );
    }

    #[tokio::test]
    async fn actions_refused_as_in_use_or_unavailable_are_deferred_not_a_busy_server() {
        let mut session = scripted_with(
            "IMAP4rev1 MOVE",
            &[
                SELECTED,
                "TAG NO [INUSE] Mailbox in use\r\n",
                "TAG NO [UNAVAILABLE] Mailbox store offline\r\n",
                "TAG NO [INUSE] Mailbox in use\r\n",
            ],
        )
        .await
        .0;
        session.select("INBOX").await.unwrap();
        let seen = Flags {
            seen: true,
            ..Flags::default()
        };
        let store = session.store_flags(&[uid(1)], StoreMode::Add, &seen).await;
        let moved = session.move_messages(&[uid(1)], "Archive").await;
        let appended = session
            .append("Sent", b"Subject: a\r\n\r\nb\r\n", &Flags::default())
            .await;
        assert!(
            matches!(store, Err(Error::Deferred(_)))
                && matches!(moved, Err(Error::Deferred(_)))
                && matches!(appended, Err(Error::Deferred(_))),
            "{store:?} {moved:?} {appended:?}"
        );
    }

    #[tokio::test]
    async fn append_to_a_mailbox_over_quota_is_deferred() {
        let mut session = scripted(&["TAG NO [OVERQUOTA] Mailbox is full\r\n"]).await;
        let appended = session
            .append("Drafts", b"Subject: a\r\n\r\nb\r\n", &Flags::default())
            .await;
        assert!(
            matches!(&appended, Err(Error::Deferred(text)) if text.starts_with("[OVERQUOTA]")),
            "{appended:?}"
        );
    }

    #[tokio::test]
    async fn move_refused_for_good_is_a_protocol_error_naming_its_code() {
        let (mut session, _) = scripted_with(
            "IMAP4rev1 MOVE",
            &[SELECTED, "TAG NO [NOPERM] Read-only mailbox\r\n"],
        )
        .await;
        session.select("INBOX").await.unwrap();
        let moved = session.move_messages(&[uid(1)], "Archive").await;
        assert!(
            matches!(&moved, Err(Error::Protocol(text)) if text.starts_with("[NOPERM]")),
            "{moved:?}"
        );
    }

    #[tokio::test]
    async fn select_refused_otherwise_is_not_found() {
        let mut session = scripted(&["TAG NO [NONEXISTENT] no such mailbox\r\n"]).await;
        let result = session.select("Gone").await;
        assert!(matches!(result, Err(Error::NotFound(_))), "{result:?}");
    }

    #[tokio::test]
    async fn fetch_cut_off_for_too_many_connections_is_not_a_lost_network() {
        let reply = "* BYE Too many simultaneous connections\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let result = session.fetch_summaries(range(1, 2)).await;
        assert!(matches!(result, Err(Error::TooManyConnections(_))), "{result:?}");
    }

    #[tokio::test]
    async fn fetch_over_a_limit_is_deferred_not_busy() {
        let reply = "TAG NO [LIMIT] response too large\r\n";
        let mut session = scripted(&[SELECTED, reply]).await;
        session.select("INBOX").await.unwrap();
        let result = session.fetch_summaries(range(1, 2)).await;
        assert!(matches!(result, Err(Error::Deferred(_))), "{result:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn idle_times_out_when_the_fetch_brought_no_news() {
        let fetch = "* 30 EXISTS\r\n* 5 FETCH (UID 5 FLAGS (\\Seen) MODSEQ (54))\r\nTAG OK done\r\n";
        let mut session = scripted(&[SELECTED, fetch, "+ idling\r\n", "TAG OK idle done\r\n"]).await;
        session.select("INBOX").await.unwrap();
        session
            .fetch_flags_changed_since(ModSeq::new(53).unwrap())
            .await
            .unwrap();
        let event = session.idle(Duration::from_secs(60), pending()).await.unwrap();
        assert_eq!(event, IdleEvent::TimedOut);
    }

    #[tokio::test(start_paused = true)]
    async fn woken_idle_sends_done_and_leaves_the_connection_usable() {
        let search = "* SEARCH 4\r\nTAG OK done\r\n";
        let mut session = scripted(&[SELECTED, "+ idling\r\n", "TAG OK idle done\r\n", search]).await;
        session.select("INBOX").await.unwrap();
        let started = Instant::now();
        let wake = tokio::time::sleep(Duration::from_secs(5));
        let event = session.idle(Duration::from_secs(29 * 60), wake).await.unwrap();
        assert_eq!(
            (event, started.elapsed(), session.list_uids().await.unwrap()),
            (IdleEvent::Woken, Duration::from_secs(5), vec![uid(4)])
        );
    }

    #[tokio::test(start_paused = true)]
    async fn idle_without_an_answer_to_done_is_a_network_error() {
        let mut session = scripted(&[SELECTED, "+ idling\r\n"]).await;
        session.select("INBOX").await.unwrap();
        let started = Instant::now();
        let result = session.idle(Duration::from_secs(60), pending()).await;
        assert!(matches!(result, Err(Error::Network(_))), "{result:?}");
        assert_eq!(started.elapsed(), Duration::from_secs(60) + DONE_ANSWER);
    }
}
