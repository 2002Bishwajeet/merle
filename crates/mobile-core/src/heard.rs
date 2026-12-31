//! How far each Inbox was heard: the mail up to there was told of, is held for after quiet hours, was not to be told
//! of, or was here while the app was in front. What the store holds past that is still to be told of, whichever sync
//! stored it and however that ended.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

use engine::{
    AccountId, InboxChange, JunkStore as _, MailKey, MailboxId, MailboxRole, MessageId, NewMail, RuleNeeds,
    RuleScope, RuleStore as _, SyncState, Uid, UidValidity,
};
use mail_service::Report;
use mail_store::Store;

use crate::MailError;

/// Starts the line of an Inbox in what [`HeardMail::save`] writes.
const LINE: &str = "heard ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heard {
    mailbox: MailboxId,
    uid_validity: UidValidity,
    up_to: u32,
}

#[derive(Debug, Default)]
pub(crate) struct HeardMail(BTreeMap<AccountId, Heard>);

impl HeardMail {
    /// Follows the Inbox of `account`. One that wasn't heard before starts with all its mail heard, and so does one
    /// whose mail was numbered anew: it is given then, as what is known of its mail by number no longer holds.
    pub(crate) fn follow(
        &mut self,
        store: &Store,
        account: AccountId,
    ) -> Result<Option<MailboxId>, MailError> {
        let Some((mailbox, sync)) = inbox(store, account)? else {
            return Ok(None);
        };
        let before = self.0.get(&account).copied();
        if before.is_some_and(|heard| heard.is_of(mailbox, sync)) {
            return Ok(None);
        }
        self.hear_all(store, account)?;
        Ok(before.map(|heard| heard.mailbox))
    }

    /// Hears all the mail there is, also what a sync under way stored past the UIDNEXT it started from.
    pub(crate) fn hear_all(&mut self, store: &Store, account: AccountId) -> Result<(), MailError> {
        let Some((mailbox, sync)) = inbox(store, account)? else {
            return Ok(());
        };
        let newest = store.uids(mailbox)?.last().map_or(0, |uid| uid.get());
        let heard = Heard {
            mailbox,
            uid_validity: sync.uid_validity,
            up_to: newest.max(sync.uid_next.get() - 1),
        };
        self.0.insert(account, heard);
        Ok(())
    }

    /// Hears the mail that finished syncs stored.
    pub(crate) fn hear_in_step(&mut self, store: &Store, account: AccountId) -> Result<(), MailError> {
        let in_step = inbox(store, account)?.and_then(|(_, sync)| Uid::new(sync.uid_next.get() - 1));
        if let Some(newest) = in_step {
            self.hear(account, newest);
        }
        Ok(())
    }

    /// The mail of `account` still to be told of, oldest first. What a sync under way or cut short stored isn't
    /// there yet, as it stores the newest first.
    pub(crate) fn unheard(&self, store: &Store, account: AccountId) -> Result<Vec<NewMail>, MailError> {
        let (Some(heard), Some((mailbox, sync))) = (self.0.get(&account), inbox(store, account)?) else {
            return Ok(Vec::new());
        };
        let first = heard.up_to.saturating_add(1);
        if !heard.is_of(mailbox, sync) || first >= sync.uid_next.get() {
            return Ok(Vec::new());
        }
        let mut mail = Vec::new();
        for uid in store.uids(mailbox)? {
            if uid.get() < first || uid >= sync.uid_next {
                continue;
            }
            if let Some(message) = store.message_at(mailbox, uid)? {
                let key = MailKey {
                    account,
                    mailbox,
                    uid,
                };
                mail.push(NewMail::of(key, &message.envelope, message.flags.seen));
            }
        }
        Ok(mail)
    }

    pub(crate) fn hear(&mut self, account: AccountId, up_to: Uid) {
        if let Some(heard) = self.0.get_mut(&account) {
            heard.up_to = heard.up_to.max(up_to.get());
        }
    }

    pub(crate) fn forget(&mut self, account: AccountId) {
        self.0.remove(&account);
    }

    pub(crate) fn save(&self) -> String {
        let mut text = String::new();
        for (account, heard) in &self.0 {
            let (mailbox, uid_validity) = (heard.mailbox.0, heard.uid_validity.get());
            writeln!(
                text,
                "{LINE}{} {mailbox} {uid_validity} {}",
                account.0, heard.up_to
            )
            .ok();
        }
        text
    }

    /// Reads what [`HeardMail::save`] wrote, skipping every other line.
    pub(crate) fn load(text: &str) -> Self {
        Self(text.lines().filter_map(line).collect())
    }
}

impl Heard {
    fn is_of(&self, mailbox: MailboxId, sync: SyncState) -> bool {
        (self.mailbox, self.uid_validity) == (mailbox, sync.uid_validity)
    }
}

fn line(line: &str) -> Option<(AccountId, Heard)> {
    let mut fields = line.strip_prefix(LINE)?.split(' ');
    let account = AccountId(fields.next()?.parse().ok()?);
    let heard = Heard {
        mailbox: MailboxId(fields.next()?.parse().ok()?),
        uid_validity: UidValidity::new(fields.next()?.parse().ok()?)?,
        up_to: fields.next()?.parse().ok()?,
    };
    Some((account, heard))
}

/// The Inbox of `account`, once a sync has seen it.
fn inbox(store: &Store, account: AccountId) -> Result<Option<(MailboxId, SyncState)>, MailError> {
    let mut mailboxes = store.mailboxes(account)?.into_iter();
    let inbox = mailboxes.find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox));
    Ok(inbox.and_then(|(id, mailbox)| Some((id, mailbox.sync?))))
}

/// Which new mail of an account the junk filter and the rules are done with: what a sync said has arrived, also when
/// they couldn't judge it, and what the store knows they went through, in an earlier sync too.
pub(crate) struct Judged {
    account: AccountId,
    arrived: HashSet<Uid>,
}

impl Judged {
    pub(crate) fn of(account: AccountId) -> Self {
        Self {
            account,
            arrived: HashSet::new(),
        }
    }

    pub(crate) fn hear(&mut self, report: &Report) {
        if let Report::Inbox(InboxChange::Arrived(mail)) = report {
            self.arrived.extend(mail.iter().map(|mail| mail.key.uid));
        }
    }

    /// The start of `mail`, some of the account's [unheard mail](HeardMail::unheard), that they are done with.
    pub(crate) fn among<'a>(
        &mut self,
        store: &mut Store,
        mail: &'a [NewMail],
    ) -> Result<&'a [NewMail], MailError> {
        self.arrived
            .retain(|uid| mail.iter().any(|mail| mail.key.uid == *uid));
        let is_done = |mail: &NewMail| mail.seen || self.arrived.contains(&mail.key.uid);
        if mail.iter().all(is_done) {
            return Ok(mail);
        }
        let failed = |error: engine::Error| MailError::Store {
            reason: error.to_string(),
        };
        let to_rule = store.mail_to_rule(self.account, RuleScope::NewMail, None, RuleNeeds::default(), 1);
        let to_rule = to_rule.map_err(failed)?.map(|batch| batch.span.first());
        let to_filter: HashSet<MessageId> = store
            .junk_wanted(self.account)
            .map_err(failed)?
            .into_iter()
            .collect();
        for (at, new) in mail.iter().enumerate() {
            let message = store.message_at(new.key.mailbox, new.key.uid)?;
            let is_due = to_rule.is_some_and(|first| new.key.uid >= first)
                || message.is_some_and(|message| to_filter.contains(&message.id));
            if is_due && !is_done(new) {
                return Ok(&mail[..at]);
            }
        }
        Ok(mail)
    }
}
