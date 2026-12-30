//! Who mail is from, worked out once for each message when it is fetched (ADR-0008): from what the account's own
//! server says, or else from its DKIM signatures. The keys come from those kept before; the DNS is asked only for an
//! account that opted in, and for a stranger's domain only once the user opens their message, since each question
//! tells the network and that domain about the mail.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

use engine::trust::{
    AuthStatus, Authentication, Signature, aligned_signatures, judge, own_server_ids, server_results,
};
use engine::{Account, MessageId, domain_of, header_fields};
use hickory_resolver::config::{ResolverConfig, ResolverOpts};
use hickory_resolver::net::{DnsError, NetError};
use hickory_resolver::proto::op::ResponseCode;
use hickory_resolver::proto::rr::RData;
use hickory_resolver::{Resolver, TokioResolver};
use mail_auth::crypto::CryptoError;
use mail_auth::dkim::{DkimError, DomainKey, VerifySignature as _};
use mail_auth::dns::{DnsCache, NoCache, Parameters, ResolverCache, TxtRecord, TxtRecordParser as _};
use mail_auth::{AuthenticatedMessage, DkimResult, Error, MessageAuthenticator};
use mail_store::{Key, Store};
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::worker::{IDLE_STORE, Report, next_or_let_go, opened};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const CHECKED_PER_BATCH: usize = 50;

/// Where the TXT records of a domain are looked up: the DNS, but in tests.
pub(crate) trait Records: Sync {
    /// The records at `name`, each on a line, '' when there are none. `None` when nobody answers.
    fn txt(&self, name: &str) -> impl Future<Output = Option<String>> + Send;
}

/// The system's resolver, set up at the first question.
pub(crate) struct SystemDns;

impl Records for SystemDns {
    async fn txt(&self, name: &str) -> Option<String> {
        static RESOLVER: OnceLock<Option<TokioResolver>> = OnceLock::new();
        let resolver = RESOLVER
            .get_or_init(|| Resolver::builder_tokio().ok()?.build().ok())
            .as_ref()?;
        let asking = resolver.txt_lookup(format!("{name}."));
        let found = match tokio::time::timeout(LOOKUP_TIMEOUT, asking).await.ok()? {
            Ok(found) => found,
            Err(NetError::Dns(DnsError::NoRecordsFound(none)))
                if matches!(none.response_code, ResponseCode::NXDomain | ResponseCode::NoError) =>
            {
                return Some(String::new());
            }
            Err(_) => return None,
        };
        let records = found.answers().iter().filter_map(|record| match &record.data {
            RData::TXT(txt) => Some(String::from_utf8_lossy(&txt.txt_data.concat()).replace('\n', " ")),
            _ => None,
        });
        Some(records.collect::<Vec<_>>().join("\n"))
    }
}

/// Checks who the mail of `account` is from as it arrives, and each message among `opened` when the user opens it.
pub(crate) async fn check_senders(
    account: &Account,
    (database, key): (&Path, &Key),
    mut opened_messages: UnboundedReceiver<MessageId>,
    arrived: &Notify,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    let mut message = None;
    loop {
        let checking = async {
            let store = opened(&mut store, database, key)?;
            match message {
                Some(message) => check(store, &SystemDns, account, message, true).await,
                None => check_due(store, &SystemDns, account).await.map(|()| false),
            }
        };
        match (checking.await, message) {
            (Ok(true), Some(message)) => drop(reports.send(Report::Checked(message))),
            (Ok(_), _) => {}
            (Err(error), _) => log::warn!("who mail is from wasn't checked: {error}"),
        }
        let next = async {
            tokio::select! {
                Some(message) = opened_messages.recv() => Some(message),
                () = arrived.notified() => None,
            }
        };
        message = next_or_let_go(&mut store, IDLE_STORE, next).await;
    }
}

/// Checks the mail of `account` nobody has looked at yet, as it was fetched, by another process too.
pub(crate) async fn check_due(
    store: &mut Store,
    dns: &impl Records,
    account: &Account,
) -> mail_store::Result<()> {
    loop {
        let due = store.trust_due(account.id, CHECKED_PER_BATCH)?;
        if due.is_empty() {
            return Ok(());
        }
        for message in due {
            check(store, dns, account, message, false).await?;
        }
        tokio::time::sleep(crate::BATCH_PAUSE).await;
    }
}

/// Works out who `message` is from, unless that was done before or its body isn't stored. `opened`: the user
/// opened it, which lets its sender's domain know that it arrived. Returns whether anything came of it.
pub(crate) async fn check(
    store: &mut Store,
    dns: &impl Records,
    account: &Account,
    message: MessageId,
    opened: bool,
) -> mail_store::Result<bool> {
    if store.trust(message)?.authentication.status != AuthStatus::Unchecked {
        return Ok(false);
    }
    let (Some(raw), Some(stored)) = (store.body(message)?, store.message(message)?) else {
        return Ok(false);
    };
    let fields = header_fields(&raw);
    // Not strict, which would refuse a length even where it is that of the whole body.
    let parsed = AuthenticatedMessage::parse_with_opts(&raw, None, false);
    // What the reader shows as the sender has to be what the signature is about.
    let sender = match (
        stored.envelope.from.as_slice(),
        parsed.as_ref().map(AuthenticatedMessage::from_addresses),
    ) {
        ([shown], Some([signed])) if shown.email.trim().eq_ignore_ascii_case(signed) => {
            Some(signed.to_lowercase())
        }
        _ => None,
    };
    if let Some(sender) = &sender {
        let own = account.identities.default_identity().email;
        let ids = own_server_ids(&fields, &[&account.host, domain_of(&own)]);
        store.saw_server_ids(account.id, &ids, domain_of(sender))?;
    }
    let trust = store.account_trust(account.id)?;
    let found = if let Some(results) = server_results(&fields, &trust.authserv_ids) {
        let whole = store.source(message)?;
        let body = whole.as_deref().and_then(body_of);
        let found = judge(&fields, sender.as_deref(), body, |signature| {
            results.verified(signature)
        });
        forged_if(results.rejected, found)
    } else if let (Some(sender), Some(parsed)) = (&sender, parsed) {
        let ask = trust.lookups && (opened || store.knows(sender)?);
        let whole = store.source(message)?.is_some();
        let mut keys = Keys { store, dns, ask };
        match aligned_signatures(&fields, sender).as_slice() {
            [] => Authentication::of(AuthStatus::Unverified),
            _ if !whole => Authentication::default(),
            signatures => verify(&mut keys, parsed, signatures, &fields, sender).await?,
        }
    } else {
        Authentication::of(AuthStatus::Unverified)
    };
    store.save_authentication(message, &found, SystemTime::now())?;
    Ok(found.status != AuthStatus::Unchecked)
}

fn body_of(raw: &[u8]) -> Option<&[u8]> {
    let start = raw.windows(4).position(|end| end == b"\r\n\r\n")?;
    raw.get(start + 4..)
}

/// `found`, or forged when no signature vouches for the sender and their domain has such mail rejected.
fn forged_if(rejected: bool, found: Authentication) -> Authentication {
    match rejected && found.status != AuthStatus::Pass {
        true => Authentication::of(AuthStatus::Forged),
        false => found,
    }
}

/// Verifies `signatures`, those of the sender's own domain. Nothing comes of it when a key is missing that could
/// have settled it.
async fn verify(
    keys: &mut Keys<'_, impl Records>,
    mut message: AuthenticatedMessage<'_>,
    signatures: &[Signature],
    fields: &[(String, String)],
    sender: &str,
) -> mail_store::Result<Authentication> {
    message.retain_dkim_signatures(|parsed| {
        match signatures.iter().any(|signature| signature.is(&parsed.b)) {
            true => Ok(()),
            false => Err(DkimError::UnsupportedAlgorithm),
        }
    });
    let mut known = Known::default();
    let mut missing = false;
    for signature in message.dkim_signatures() {
        let name = signature.header.domain_key();
        match keys.txt(&name.trim_end_matches('.').to_lowercase()).await? {
            Some(record) => known.0.push((name, key_of(&record))),
            None => missing = true,
        }
    }
    // Without a server to ask: every answer is in `known`.
    static AUTHENTICATOR: OnceLock<Option<MessageAuthenticator>> = OnceLock::new();
    let Some(authenticator) = AUTHENTICATOR
        .get_or_init(|| MessageAuthenticator::new(ResolverConfig::default(), ResolverOpts::default()).ok())
    else {
        return Ok(Authentication::default());
    };
    let outputs = authenticator
        .verify_dkim(Parameters::new(&message).with_cache(&known))
        .await;
    let good = |signature: &Signature| {
        let passes = outputs
            .iter()
            .filter(|output| *output.result() == DkimResult::Pass);
        passes
            .filter_map(|output| output.signature())
            .any(|passed| signature.is(&passed.b))
    };
    let body = Some(message.raw_body());
    let found = judge(fields, Some(sender), body, good);
    if found.status == AuthStatus::Pass || found.domain.is_some() {
        return Ok(found);
    }
    let broken = outputs.iter().any(|output| {
        matches!(
            output.result(),
            DkimResult::Fail(Error::Crypto(CryptoError::FailedVerification))
                | DkimResult::Neutral(Error::Dkim(DkimError::BodyHashMismatch))
        )
    });
    if missing {
        return Ok(Authentication::default());
    }
    Ok(forged_if(broken && keys.rejects(domain_of(sender)).await?, found))
}

/// The records kept from before, and the DNS when it may be asked.
struct Keys<'a, D> {
    store: &'a mut Store,
    dns: &'a D,
    ask: bool,
}

impl<D: Records> Keys<'_, D> {
    async fn txt(&mut self, name: &str) -> mail_store::Result<Option<String>> {
        let now = SystemTime::now();
        if let Some(kept) = self.store.txt_record(name, now)? {
            return Ok(Some(kept));
        }
        if !self.ask {
            return Ok(None);
        }
        let found = self.dns.txt(name).await;
        if let Some(record) = &found {
            self.store.keep_txt_record(name, record, now)?;
        }
        Ok(found)
    }

    /// Whether `domain` asks for mail that fails to be rejected (DMARC): by its own policy, or for domains under it
    /// by the nearest one above.
    async fn rejects(&mut self, domain: &str) -> mail_store::Result<bool> {
        let mut at = domain;
        while at.contains('.') {
            let Some(records) = self.txt(&format!("_dmarc.{at}")).await? else {
                return Ok(false);
            };
            if let Some(policy) = records
                .lines()
                .find(|record| record.trim_start().starts_with("v=DMARC1"))
            {
                let tag = |wanted: &str| {
                    policy.split(';').find_map(|tag| {
                        let (name, value) = tag.split_once('=')?;
                        (name.trim() == wanted).then(|| value.trim().to_lowercase())
                    })
                };
                let own = tag("p");
                let policy = if at == domain { own } else { tag("sp").or(own) };
                return Ok(policy.as_deref() == Some("reject"));
            }
            at = at.split_once('.').map_or("", |(_, above)| above);
        }
        Ok(false)
    }
}

fn key_of(records: &str) -> TxtRecord {
    let records: Vec<Vec<u8>> = records.lines().map(|record| record.as_bytes().to_vec()).collect();
    match DomainKey::parse_records(&records) {
        Ok(key) => TxtRecord::DomainKey(key.into()),
        Err(error) => TxtRecord::Error(error),
    }
}

/// The only answers `mail_auth` gets, by name: it would otherwise ask the DNS for a key, and for records of who else
/// may sign and where to report to.
#[derive(Default)]
struct Known(Vec<(String, TxtRecord)>);

impl DnsCache for Known {
    type Txt = Self;
    type Mx = NoCache;
    type Ipv4 = NoCache;
    type Ipv6 = NoCache;
    type Ptr = NoCache;

    fn txt(&self) -> Option<&Self> {
        Some(self)
    }
    fn mx(&self) -> Option<&NoCache> {
        None
    }
    fn ipv4(&self) -> Option<&NoCache> {
        None
    }
    fn ipv6(&self) -> Option<&NoCache> {
        None
    }
    fn ptr(&self) -> Option<&NoCache> {
        None
    }
}

impl ResolverCache<Box<str>, TxtRecord> for Known {
    fn get<Q>(&self, name: &Q) -> Option<TxtRecord>
    where
        Box<str>: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        let named = |known: &&(String, TxtRecord)| {
            let known: Box<str> = known.0.as_str().into();
            std::borrow::Borrow::<Q>::borrow(&known) == name
        };
        let found = self.0.iter().find(named).map(|(_, record)| record.clone());
        Some(found.unwrap_or(TxtRecord::Error(Error::Io("not looked up".into()))))
    }

    fn remove<Q>(&self, _: &Q) -> Option<TxtRecord>
    where
        Box<str>: std::borrow::Borrow<Q>,
        Q: std::hash::Hash + Eq + ?Sized,
    {
        None
    }

    fn insert(&self, _: Box<str>, _: TxtRecord, _: Instant) {}
}
