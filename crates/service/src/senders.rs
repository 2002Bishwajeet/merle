//! Who mail is from, worked out once for each message when it is fetched (ADR-0008): from what the account's own
//! server says, or else from its DKIM signatures. The keys come from those kept before; the DNS is asked only for an
//! account that opted in, and for a stranger's domain only once the user opens their message, since each question
//! tells the network and that domain about the mail.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use engine::trust::{
    AuthStatus, Authentication, Profile, Signature, aligned_signatures, canonical_body, judge,
    own_server_ids, server_results, stands, tag_value,
};
use engine::{Account, MessageId, domain_of};
use hickory_resolver::config::{ResolverConfig, ResolverOpts};
use hickory_resolver::net::{DnsError, NetError};
use hickory_resolver::proto::op::ResponseCode;
use hickory_resolver::proto::rr::{Name, RData};
use mail_auth::crypto::{Algorithm, CryptoError, HashAlgorithm};
use mail_auth::dkim::{self, Canonicalization, DkimError, DomainKey, VerifySignature as _};
use mail_auth::dns::{DnsCache, NoCache, Parameters, ResolverCache, TxtRecord, TxtRecordParser as _};
use mail_auth::headers::Header;
use mail_auth::{AuthenticatedMessage, DkimOutput, DkimResult, Error, MessageAuthenticator};
use mail_parser::{DateTime, MessageParser};
use mail_store::{Key, Store};
use rsa::pkcs8::DecodePublicKey as _;
use tokio::sync::Notify;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::autoconfig::system_resolver;
use crate::worker::{BATCH_PAUSE, IDLE_STORE, Report, next_or_let_go, opened};

const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
const CHECKED_PER_BATCH: usize = 50;
/// How long after it signed a message a domain surely still has the key for it, in seconds.
const KEY_KEPT: u64 = 7 * 24 * 60 * 60;

/// How many labels the longest name has that is asked for a policy above the sender's own domain.
const LABELS_WALKED: usize = 7;

/// Where the TXT records of a domain are looked up: the DNS, but in tests.
pub(crate) trait Records: Sync {
    /// The records at `name`, each on a line, '' when there are none. `None` when nobody answers.
    fn txt(&self, name: &str) -> impl Future<Output = Option<String>> + Send;
}

/// The system's resolver.
pub(crate) struct SystemDns;

impl Records for SystemDns {
    async fn txt(&self, name: &str) -> Option<String> {
        let resolver = system_resolver()?;
        let asking = resolver.txt_lookup(dns_name(name)?);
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

/// Checks who the mail of `account` is from as it arrives, and each message among `opened_messages` when the user
/// opens it, before any that wait.
pub(crate) async fn check_senders(
    account: &Account,
    (database, key): (&Path, &Key),
    dns: &impl Records,
    mut opened_messages: UnboundedReceiver<MessageId>,
    arrived: &Notify,
    reports: &UnboundedSender<Report>,
) {
    let mut store = None;
    let mut message = None;
    let mut more = true;
    loop {
        let checking = async {
            let store = opened(&mut store, database, key)?;
            match message {
                Some(message) if check(store, dns, account, message, true).await? => {
                    drop(reports.send(Report::Checked(message)));
                }
                Some(_) => {}
                None => {
                    more = false;
                    more = check_due(store, dns, account, || !opened_messages.is_empty()).await?;
                }
            }
            Ok::<_, mail_store::Error>(())
        };
        if let Err(error) = checking.await {
            log::warn!("who mail is from wasn't checked: {error}");
        }
        let next = async {
            tokio::select! {
                biased;
                Some(message) = opened_messages.recv() => Some(message),
                () = arrived.notified() => {
                    more = true;
                    None
                }
                () = tokio::time::sleep(BATCH_PAUSE), if more => None,
            }
        };
        message = next_or_let_go(&mut store, IDLE_STORE, next).await;
    }
}

/// Checks some of the mail of `account` nobody has looked at yet, as it was fetched, by another process too,
/// until it is to `stop`. Returns whether there may be more. One that can't be checked is left as it is.
pub(crate) async fn check_due(
    store: &mut Store,
    dns: &impl Records,
    account: &Account,
    stop: impl Fn() -> bool,
) -> mail_store::Result<bool> {
    let due = store.trust_due(account.id, CHECKED_PER_BATCH)?;
    let more = !due.is_empty();
    for message in due {
        if stop() {
            break;
        }
        if let Err(error) = check(store, dns, account, message, false).await {
            log::warn!("who message {} is from wasn't checked: {error}", message.0);
            store.save_authentication(message, &Authentication::default(), SystemTime::now())?;
        }
    }
    Ok(more)
}

/// Works out who `message` is from, unless that was done before or its body isn't stored. `opened`: the user
/// opened it, which lets its sender's domain know that it arrived. Returns whether that is known now.
pub(crate) async fn check(
    store: &mut Store,
    dns: &impl Records,
    account: &Account,
    message: MessageId,
    opened: bool,
) -> mail_store::Result<bool> {
    if store.trust(message)?.authentication.status != AuthStatus::Unchecked {
        return Ok(true);
    }
    let (Some(raw), Some(stored)) = (store.body(message)?, store.message(message)?) else {
        store.save_authentication(message, &Authentication::default(), SystemTime::now())?;
        return Ok(false);
    };
    // The reader's own parser, so that the message is split into the same fields here.
    let read = MessageParser::new().parse_headers(&raw).unwrap_or_default();
    // Not strict, which would refuse a length even where it is that of the whole body.
    let signed = AuthenticatedMessage::from_parsed(&read, &raw, false);
    let fields: Vec<_> = signed
        .headers()
        .iter()
        .map(|(name, value)| (unfolded(name), unfolded(value)))
        .collect();
    // The reader takes `Reply-To :` for a Reply-To, while no signature is held to cover it.
    let is_named = signed
        .headers()
        .iter()
        .all(|(name, _)| name.iter().all(u8::is_ascii_graphic));
    let sender = match (stored.envelope.from.as_slice(), signed.from_addresses()) {
        ([shown], [signed]) if is_named && shown.email.trim().eq_ignore_ascii_case(signed) => {
            Some(signed.to_lowercase())
        }
        _ => None,
    };
    let own = account.identities.default_identity().email;
    let own = [account.host.as_str(), domain_of(&own)];
    if let Some(sender) = &sender {
        let ids = own_server_ids(&fields, &own);
        store.saw_server_ids(account.id, &ids, domain_of(sender))?;
    }
    let trust = store.account_trust(account.id)?;
    let profile = match &sender {
        Some(sender) => store.sender_profile(sender)?,
        None => Profile::default(),
    };
    // What a stranger's domains are is still to be learned.
    let known: &[String] = if profile.known { &profile.domains } else { &[] };
    let by_server = server_results(&fields, &trust.authserv_ids, &own).and_then(|results| {
        let body = stored.complete.then(|| signed.raw_body());
        let found = judge(&fields, sender.as_deref(), known, body, |signature| {
            results.verified(signature)
        });
        let sender = sender.as_deref();
        let mut open = sender.map_or_default(|sender| aligned_signatures(&fields, sender));
        open.retain(|signature| {
            let key = format!("{}._domainkey.{}", signature.selector, signature.domain);
            results.is_open(signature) && dns_name(&key).is_some()
        });
        stands(&found, known, &open).then(|| forged_if(results.rejected, found))
    });
    let found = if let Some(found) = by_server {
        found
    } else if let Some(sender) = &sender {
        let ask = trust.lookups && (opened || profile.known);
        let mut keys = Keys { store, dns, ask };
        match aligned_signatures(&fields, sender).as_slice() {
            [] => Authentication::of(AuthStatus::Unverified),
            _ if !stored.complete => Authentication::default(),
            signatures => {
                let message = (&*fields, arrived(&fields));
                verify(&mut keys, signed, signatures, message, (sender, known)).await?
            }
        }
    } else {
        Authentication::of(AuthStatus::Unverified)
    };
    store.save_authentication(message, &found, SystemTime::now())?;
    Ok(found.status != AuthStatus::Unchecked)
}

/// When the topmost server took the message in. It writes that last: any date before it may be the sender's, in
/// what they call themselves or the address they mail from.
fn arrived(fields: &[(String, String)]) -> Option<u64> {
    let (_, hop) = fields
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("Received"))?;
    let (_, date) = hop.rsplit_once(';')?;
    u64::try_from(DateTime::parse_rfc822(date)?.to_timestamp()).ok()
}

/// A name or a value of the header on one line.
fn unfolded(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `found`, or forged when no signature vouches for the sender and their domain has such mail rejected.
fn forged_if(rejected: bool, found: Authentication) -> Authentication {
    match rejected && found.status != AuthStatus::Pass {
        true => Authentication::of(AuthStatus::Forged),
        false => found,
    }
}

/// Verifies `signatures`, those of the domain of `sender`, whose mail those in `known` signed before. The message,
/// with `fields`, came in at `arrived`. Nothing comes of it when a key is missing that could have settled it, or one
/// of them could only be verified before now.
async fn verify(
    keys: &mut Keys<'_, impl Records>,
    mut message: AuthenticatedMessage<'_>,
    signatures: &[Signature],
    (fields, arrived): (&[(String, String)], Option<u64>),
    (sender, known): (&str, &[String]),
) -> mail_store::Result<Authentication> {
    // No copy of one of them is verified too, wherever it is in the header.
    let mut wanted = signatures.to_vec();
    let mut kept: Vec<bool> = Vec::new();
    for field in message.dkim_signatures() {
        let read = signature_in(field);
        let at = wanted.iter().position(|wanted| Some(wanted) == read.as_ref());
        kept.push(at.map(|at| wanted.swap_remove(at)).is_some());
    }
    let mut kept = kept.into_iter();
    message.retain_dkim_signatures(|_| match kept.next() {
        Some(true) => Ok(()),
        _ => Err(DkimError::UnsupportedAlgorithm),
    });
    let names: Vec<String> = message
        .dkim_signatures()
        .iter()
        .map(|signature| signature.header.domain_key())
        .collect();
    let mut records = Vec::with_capacity(names.len());
    for name in &names {
        records.push(keys.txt(&asked_for(name)).await?);
    }
    // Without a server to ask: every answer is in `answers`.
    static AUTHENTICATOR: OnceLock<Option<MessageAuthenticator>> = OnceLock::new();
    let Some(authenticator) = AUTHENTICATOR
        .get_or_init(|| MessageAuthenticator::new(ResolverConfig::default(), ResolverOpts::default()).ok())
    else {
        return Ok(Authentication::default());
    };
    loop {
        let answers = names.iter().zip(&records).filter_map(|(name, record)| {
            let key = key_of(&record.as_ref()?.text);
            Some((name.clone(), key))
        });
        let answers = Known(answers.collect());
        let outputs = authenticator
            .verify_dkim(Parameters::new(&message).with_cache(&answers))
            .await;
        // Those left out come first, without a signature; the others are in the order of the header.
        let outputs = outputs.iter().filter(|output| output.signature().is_some());
        let outputs: Vec<_> = outputs.zip(message.dkim_signatures()).collect();
        let good: Vec<Signature> = outputs
            .iter()
            .filter(|(output, _)| *output.result() == DkimResult::Pass)
            .filter_map(|(_, field)| signature_in(field))
            .collect();
        let body = Some(message.raw_body());
        let found = judge(fields, Some(sender), known, body, |signature| {
            good.contains(signature)
        });
        let mut open = signatures.to_vec();
        open.retain(|signature| !good.contains(signature));
        let settled = stands(&found, known, &open);
        if settled && found.domain.is_some() {
            return Ok(found);
        }
        let failures: Vec<Failure> = outputs
            .iter()
            .zip(&records)
            .map(|((output, field), record)| {
                let record = record.as_ref().map_or("", |record| record.text.as_str());
                failure(&message, (output, field), record, arrived)
            })
            .collect();
        // A key from before may have been replaced, even under its name.
        let is_kept = |record: &Option<Record>| record.as_ref().is_some_and(|record| record.kept);
        let outdated: Vec<usize> = failures
            .iter()
            .zip(&records)
            .enumerate()
            .filter(|(_, (failure, record))| **failure == Failure::Key && is_kept(record))
            .map(|(at, _)| at)
            .collect();
        if !outdated.is_empty() {
            for at in outdated {
                records[at] = keys.look_up(&asked_for(&names[at])).await?;
            }
            continue;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs());
        let long_ago = arrived.is_some_and(|arrived| now.saturating_sub(arrived) > KEY_KEPT);
        let says_nothing = |failure: &Failure| match failure {
            Failure::RanOut => true,
            Failure::Key => long_ago,
            Failure::Message => false,
        };
        if records.contains(&None) || failures.iter().any(says_nothing) {
            return Ok(if settled { found } else { Authentication::default() });
        }
        if found.domain.is_some() {
            return Ok(found);
        }
        let broken = outputs.iter().any(|(output, _)| {
            matches!(
                output.result(),
                DkimResult::Fail(Error::Crypto(CryptoError::FailedVerification))
                    | DkimResult::Neutral(Error::Dkim(DkimError::BodyHashMismatch))
            )
        });
        return Ok(forged_if(broken && keys.rejects(domain_of(sender)).await?, found));
    }
}

type SignatureField<'a> = Header<'a, dkim::Signature>;

/// The signature in `field`, unless `mail_auth`, which verifies it, reads another one there.
fn signature_in(field: &SignatureField<'_>) -> Option<Signature> {
    let verified = &field.header;
    let algorithm = match verified.a {
        Algorithm::RsaSha1 => "rsa-sha1",
        Algorithm::RsaSha256 => "rsa-sha256",
        Algorithm::Ed25519Sha256 => "ed25519-sha256",
        _ => return None,
    };
    let length = (verified.l > 0).then_some(verified.l);
    let relaxed = verified.cb == Canonicalization::Relaxed;
    Signature::parse(&unfolded(field.value)).filter(|read| {
        let names = (verified.d.as_str(), verified.s.as_str(), algorithm);
        read.is_same(names, &verified.h, length, relaxed)
    })
}

/// `name` for the DNS, unless it can't be asked for: the sender chooses it. Selectors in use have underscores.
fn dns_name(name: &str) -> Option<Name> {
    Name::from_str_relaxed(format!("{name}.")).ok()
}

/// The name of a key as the DNS is asked for it.
fn asked_for(name: &str) -> String {
    name.trim_end_matches('.').to_lowercase()
}

/// Why a signature doesn't count.
#[derive(Debug, PartialEq, Eq)]
enum Failure {
    /// It ran out only since the message came in, and was good until then (RFC 6376 §3.5).
    RanOut,
    /// The key isn't there or isn't the one it was made with, as when that was taken back or replaced since.
    Key,
    /// The message isn't what was signed.
    Message,
}

/// What is wrong with a signature of `message` by the key in `record`, when the message came in at `arrived`, if
/// that is known.
fn failure(
    message: &AuthenticatedMessage<'_>,
    (output, field): (&DkimOutput<'_>, &SignatureField<'_>),
    record: &str,
    arrived: Option<u64>,
) -> Failure {
    match output.result() {
        DkimResult::Neutral(Error::Dkim(DkimError::SignatureExpired)) => {
            let until = field.header.x;
            if until <= field.header.t || arrived.is_some_and(|arrived| until <= arrived) {
                Failure::Message
            } else if was_good(message, &field.header, record) {
                Failure::RanOut
            } else {
                Failure::Key
            }
        }
        DkimResult::PermError(_) | DkimResult::Fail(Error::Crypto(_)) => Failure::Key,
        _ => Failure::Message,
    }
}

/// Whether `signature`, which ran out, is good but for that: `mail_auth` looks no further at such a one, and anyone
/// can write one that never was.
fn was_good(message: &AuthenticatedMessage<'_>, signature: &dkim::Signature, record: &str) -> bool {
    let mut alone = message.clone();
    alone.retain_dkim_signatures(|other| match other == signature {
        true => Ok(()),
        false => Err(DkimError::SignatureExpired),
    });
    let Some(signed) = alone.canonicalized_dkim_headers() else {
        return false;
    };
    let hash = |signed: &[u8]| HashAlgorithm::Sha256.hash(signed);
    let body = canonical_body(message.raw_body(), signature.cb == Canonicalization::Relaxed);
    let is_by = |key: &[u8]| match signature.a {
        Algorithm::RsaSha256 => rsa::PublicKey::from_public_key_der(key).is_ok_and(|key| {
            let scheme = rsa::Pkcs1v15Sign::new::<rsa::sha2::Sha256>();
            key.verify(scheme, hash(&signed).as_ref(), &signature.b).is_ok()
        }),
        Algorithm::Ed25519Sha256 => {
            let key = key.try_into().map(ed25519_dalek::VerifyingKey::from_bytes);
            let made = ed25519_dalek::Signature::from_slice(&signature.b);
            matches!((key, made), (Ok(Ok(key)), Ok(made)) if key.verify_strict(hash(&signed).as_ref(), &made).is_ok())
        }
        _ => false,
    };
    let keys = record.lines().filter_map(|record| tag_value(record, "p"));
    let mut keys = keys.filter_map(|key| {
        let key: String = key.split_whitespace().collect();
        BASE64_STANDARD.decode(key).ok()
    });
    hash(&body).as_ref() == signature.bh && keys.any(|key| is_by(&key))
}

/// The records kept from before, and the DNS when it may be asked.
struct Keys<'a, D> {
    store: &'a mut Store,
    dns: &'a D,
    ask: bool,
}

/// What a name in the DNS has.
#[derive(Debug, PartialEq, Eq)]
struct Record {
    /// Each record on a line, '' when there are none.
    text: String,
    /// It is from before, and may not be what the name has now.
    kept: bool,
}

impl<D: Records> Keys<'_, D> {
    /// What `name` has, or had when it was last looked up. `None` when that isn't known.
    async fn txt(&mut self, name: &str) -> mail_store::Result<Option<Record>> {
        match self.store.txt_record(name, SystemTime::now())? {
            Some(text) => Ok(Some(Record { text, kept: true })),
            None => self.look_up(name).await,
        }
    }

    /// What `name` has now. `None` when nobody answers or may be asked.
    async fn look_up(&mut self, name: &str) -> mail_store::Result<Option<Record>> {
        // One that can't be asked for has no record, rather than no answer.
        let found = if dns_name(name).is_none() {
            Some(String::new())
        } else if self.ask {
            self.dns.txt(name).await
        } else {
            None
        };
        if let Some(text) = &found {
            self.store.keep_txt_record(name, text, SystemTime::now())?;
        }
        Ok(found.map(|text| Record { text, kept: false }))
    }

    /// Whether `domain` asks for mail that fails to be rejected (DMARC): by its own policy, or for domains under it
    /// by the nearest one above. Asks for no more names than DMARC's own walk up the domain does: the sender chooses
    /// how many there are.
    async fn rejects(&mut self, domain: &str) -> mail_store::Result<bool> {
        let mut at = domain;
        while at.contains('.') {
            let Some(records) = self.txt(&format!("_dmarc.{at}")).await? else {
                return Ok(false);
            };
            if let Some(policy) = records
                .text
                .lines()
                .find(|record| record.trim_start().starts_with("v=DMARC1"))
            {
                let tag = |wanted: &str| tag_value(policy, wanted).map(|value| value.trim().to_lowercase());
                let own = tag("p");
                let policy = if at == domain { own } else { tag("sp").or(own) };
                return Ok(policy.as_deref() == Some("reject"));
            }
            let above = at.split_once('.').map_or("", |(_, above)| above);
            let mut dots = above.rmatch_indices('.').skip(LABELS_WALKED - 1);
            at = dots.next().map_or(above, |(dot, _)| &above[dot + 1..]);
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
